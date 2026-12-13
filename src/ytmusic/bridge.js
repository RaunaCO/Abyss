(() => {
  // Never execute on Google sign-in pages (accounts.google.com) or nested iframes:
  // Abyss's bridge only controls the top-level music.youtube.com document.
  if (window.top !== window || window.location.hostname !== "music.youtube.com") return;
  if (window.__ABYSS_YTM__ && window.__ABYSS_YTM__.version === 1) return;

  const VERSION = 1;
  let boundPlayer = null;
  let boundVideo = null;
  let adObserver = null;
  let tickTimer = null;

  let expectedVideoId = null;
  let playbackNonce = 0;
  let endedEmittedNonce = -1;
  let isAd = false;
  let wasAd = false;
  let lastAuthJson = "";
  let lastCapsJson = "";
  let readyEmitted = false;
  let bootHooksInstalled = false;
  // Desired audio state owned by Abyss (continuous linear gain 0..1 from audio::gain_for).
  let desiredGain = 0.512;
  let desiredMuted = false;
  let desiredNormalize = true;
  let hasDesiredVolume = false;
  let applyingVolume = false;

  // Lightweight diagnostic ring buffer for native volume/muted writes (gated behind enableVolLog).
  const VOL_LOG_MAX = 128;
  const volLog = [];
  let volLogEnabled = false;
  function logVol(who, oldVol, newVol, oldMuted, newMuted, v, extra) {
    if (!volLogEnabled) return;
    const entry = {
      t: Number(performance.now().toFixed(2)),
      who,
      oldVol: oldVol === undefined ? null : Number(oldVol),
      newVol: newVol === undefined ? null : Number(newVol),
      oldMuted: oldMuted === undefined ? null : Boolean(oldMuted),
      newMuted: newMuted === undefined ? null : Boolean(newMuted),
      rs: v ? v.readyState : -1,
      ct: v && Number.isFinite(v.currentTime) ? Number(v.currentTime.toFixed(3)) : -1,
      paused: v ? Boolean(v.paused) : null,
      extra: extra || null,
    };
    volLog.push(entry);
    if (volLog.length > VOL_LOG_MAX) volLog.shift();
  }

  // Native descriptors captured before YouTube's player scripts run.
  const origVolDesc = Object.getOwnPropertyDescriptor(HTMLMediaElement.prototype, "volume");
  const origMutedDesc = Object.getOwnPropertyDescriptor(HTMLMediaElement.prototype, "muted");

  function nativeGetVolume(el) {
    return origVolDesc && origVolDesc.get ? origVolDesc.get.call(el) : 1;
  }
  function nativeSetVolume(el, val) {
    if (origVolDesc && origVolDesc.set) origVolDesc.set.call(el, val);
  }
  function nativeGetMuted(el) {
    return origMutedDesc && origMutedDesc.get ? Boolean(origMutedDesc.get.call(el)) : false;
  }
  function nativeSetMuted(el, val) {
    if (origMutedDesc && origMutedDesc.set) origMutedDesc.set.call(el, Boolean(val));
  }

  // Compute the clamped target for any media element right now.
  // Before Abyss sends its first volume, keep media elements silent (0 + muted)
  // so freshly created <video> elements can never emit a full-volume burst.
  function targetForElement() {
    if (!hasDesiredVolume) return { vol: 0, muted: true };
    return computeTargetVideoVolume(findPlayer());
  }

  // Clamp a single media element directly via native setters (never spikes above target).
  function enforceElementVolume(el, sourceTag) {
    if (!el) return;
    const { vol, muted } = targetForElement();
    const prevV = nativeGetVolume(el);
    const prevM = nativeGetMuted(el);
    applyingVolume = true;
    try {
      if (muted) {
        if (!prevM) {
          logVol(sourceTag + ":mute", prevV, 0, prevM, true, el, null);
          nativeSetMuted(el, true);
        }
        if (Math.abs(prevV - 0) > 1e-5) {
          nativeSetVolume(el, 0);
        }
      } else {
        // Always write target volume BEFORE unmuting so no full-scale frame can escape.
        if (Math.abs(prevV - vol) > 1e-5) {
          logVol(sourceTag + ":vol", prevV, vol, prevM, prevM, el, null);
          nativeSetVolume(el, vol);
        }
        if (prevM) {
          logVol(sourceTag + ":unmute", vol, vol, prevM, false, el, null);
          nativeSetMuted(el, false);
        }
      }
    } finally {
      applyingVolume = false;
    }
  }

  // Prototype-level guard on HTMLMediaElement.prototype.volume and .muted:
  // Foreign writes from YouTube's player (e.g. base.js g.bN.setVolume setting 1.0
  // on track load, ad boundary, or quality change) are clamped synchronously to
  // Abyss's exact target before hitting the native media element.
  if (origVolDesc && origVolDesc.configurable && origVolDesc.set && origVolDesc.get) {
    Object.defineProperty(HTMLMediaElement.prototype, "volume", {
      configurable: true,
      enumerable: origVolDesc.enumerable,
      get() {
        return origVolDesc.get.call(this);
      },
      set(val) {
        if (applyingVolume) {
          return origVolDesc.set.call(this, val);
        }
        const { vol, muted } = targetForElement();
        const prevV = origVolDesc.get.call(this);
        const clamped = muted ? 0 : vol;
        if (Math.abs(Number(val) - clamped) > 1e-4) {
          logVol("guard:clampVol", prevV, clamped, nativeGetMuted(this), muted, this, "requested=" + val);
        }
        if (muted && !nativeGetMuted(this)) {
          nativeSetMuted(this, true);
        }
        if (Math.abs(prevV - clamped) > 1e-5) {
          return origVolDesc.set.call(this, clamped);
        }
        return clamped;
      },
    });
  }
  if (origMutedDesc && origMutedDesc.configurable && origMutedDesc.set && origMutedDesc.get) {
    Object.defineProperty(HTMLMediaElement.prototype, "muted", {
      configurable: true,
      enumerable: origMutedDesc.enumerable,
      get() {
        return origMutedDesc.get.call(this);
      },
      set(val) {
        if (applyingVolume) {
          return origMutedDesc.set.call(this, val);
        }
        const { vol, muted } = targetForElement();
        const prevM = Boolean(origMutedDesc.get.call(this));
        const curV = nativeGetVolume(this);
        if (muted) {
          // Abyss wants silence: reject any foreign unmute attempt.
          if (!Boolean(val)) {
            logVol("guard:blockUnmute", curV, 0, prevM, true, this, "requested=false");
          }
          if (curV > 1e-5) nativeSetVolume(this, 0);
          if (!prevM) return origMutedDesc.set.call(this, true);
          return true;
        }
        // Abyss wants audible playback at `vol`: always clamp volume BEFORE allowing unmute.
        if (Math.abs(curV - vol) > 1e-5) {
          logVol("guard:preUnmuteVol", curV, vol, prevM, Boolean(val), this, null);
          nativeSetVolume(this, vol);
        }
        if (prevM !== Boolean(val)) {
          return origMutedDesc.set.call(this, Boolean(val));
        }
        return Boolean(val);
      },
    });
  }

  // Silence/clamp any newly inserted <video>/<audio> element immediately upon DOM insertion.
  let mediaObserver = null;
  function installMediaObserver() {
    if (mediaObserver) return;
    try {
      const target = document.documentElement || document;
      mediaObserver = new MutationObserver((mutations) => {
        for (const m of mutations) {
          for (const node of m.addedNodes) {
            if (!node || node.nodeType !== 1) continue;
            if (node.tagName === "VIDEO" || node.tagName === "AUDIO") {
              enforceElementVolume(node, "observer");
            } else if (typeof node.querySelectorAll === "function") {
              const els = node.querySelectorAll("video,audio");
              for (const el of els) enforceElementVolume(el, "observer");
            }
          }
        }
      });
      mediaObserver.observe(target, { childList: true, subtree: true });
    } catch (_) {}
  }
  installMediaObserver();

  function nowMs() {
    return Date.now();
  }

  function post(msg) {
    try {
      if (window.chrome && window.chrome.webview && window.chrome.webview.postMessage) {
        window.chrome.webview.postMessage(JSON.stringify({ v: VERSION, ts: nowMs(), ...msg }));
      }
    } catch (_) {}
  }

  function postEvt(event, fields) {
    post({ kind: "evt", event, ...(fields || {}) });
  }

  function postResOk(reqId, data) {
    post({ kind: "res", reqId, ok: true, data });
  }

  function postResErr(reqId, code, message, recoverable = true, detail = undefined) {
    post({
      kind: "res",
      reqId,
      ok: false,
      error: { code, message: String(message || code), recoverable, detail },
    });
  }

  function getYtcfg(key) {
    try {
      if (window.ytcfg) {
        if (typeof window.ytcfg.get === "function") {
          const v = window.ytcfg.get(key);
          if (v !== undefined) return v;
        }
        if (window.ytcfg.data_ && key in window.ytcfg.data_) {
          return window.ytcfg.data_[key];
        }
      }
    } catch (_) {}
    return undefined;
  }

  function readCookies() {
    const out = {};
    try {
      const raw = document.cookie || "";
      for (const part of raw.split(";")) {
        const idx = part.indexOf("=");
        if (idx > 0) {
          const k = part.slice(0, idx).trim();
          const v = part.slice(idx + 1).trim();
          out[k] = v;
        }
      }
    } catch (_) {}
    return out;
  }

  function getAuthInfo() {
    const cookies = readCookies();
    const sapisid = cookies["SAPISID"] || cookies["__Secure-3PAPISID"] || cookies["__Secure-1PAPISID"] || "";
    const loggedIn = Boolean(getYtcfg("LOGGED_IN"));
    const sessionIndex = String(getYtcfg("SESSION_INDEX") ?? "0");
    const delegatedPageId = getYtcfg("DELEGATED_SESSION_ID") || null;
    return {
      loggedIn,
      sessionIndex,
      hasSapisid: sapisid.length > 0,
      delegatedPageId,
    };
  }

  function findPlayer() {
    const p = document.getElementById("movie_player");
    if (p && typeof p.getPlayerState === "function") return p;
    return null;
  }

  function findVideo() {
    const p = document.getElementById("movie_player");
    if (p) {
      const v = p.querySelector("video.html5-main-video") || p.querySelector("video");
      if (v) return v;
    }
    return document.querySelector("video");
  }

  function getCapabilities() {
    const player = findPlayer();
    const video = findVideo();
    const apiKey = getYtcfg("INNERTUBE_API_KEY");
    const ctx = getYtcfg("INNERTUBE_CONTEXT");
    const auth = getAuthInfo();
    return {
      bridgeVersion: VERSION,
      url: location.href,
      ytcfg: Boolean(window.ytcfg),
      innertube: Boolean(apiKey && ctx),
      sapisid: auth.hasSapisid,
      loggedIn: auth.loggedIn,
      moviePlayer: Boolean(player),
      loadVideoById: Boolean(player && typeof player.loadVideoById === "function"),
      videoElement: Boolean(video),
      mediaSession: Boolean(navigator.mediaSession),
    };
  }

  function detectAd(player) {
    if (!player) return false;
    try {
      if (typeof player.getAdState === "function" && player.getAdState() === 1) return true;
    } catch (_) {}
    try {
      if (player.classList && (player.classList.contains("ad-showing") || player.classList.contains("ad-interrupting"))) {
        return true;
      }
    } catch (_) {}
    return false;
  }

  function readState() {
    const player = findPlayer();
    const video = findVideo();
    const adNow = detectAd(player);
    isAd = adNow;

    let playerState = -1;
    let videoId = null;
    let position = 0;
    let duration = 0;
    let volume = 100;
    let muted = false;
    let videoVolume = video && Number.isFinite(video.volume) ? video.volume : null;
    let videoMuted = video ? Boolean(video.muted) : null;
    let loudnessDb = null;
    let audioFormat = null;
    let meta = null;

    if (player) {
      try {
        playerState = Number(player.getPlayerState());
      } catch (_) {}
      try {
        const vd = player.getVideoData && player.getVideoData();
        if (vd && vd.video_id) {
          videoId = vd.video_id;
          meta = {
            title: vd.title || "",
            artist: vd.author || "",
            album: null,
            artworkUrl: null,
          };
        }
      } catch (_) {}
      try {
        const ct = Number(player.getCurrentTime && player.getCurrentTime());
        if (Number.isFinite(ct) && ct >= 0) position = ct;
      } catch (_) {}
      try {
        const dur = Number(player.getDuration && player.getDuration());
        if (Number.isFinite(dur) && dur > 0) duration = dur;
      } catch (_) {}
      try {
        const vol = Number(player.getVolume && player.getVolume());
        if (Number.isFinite(vol)) volume = vol;
      } catch (_) {}
      try {
        muted = Boolean(player.isMuted && player.isMuted());
      } catch (_) {}
      try {
        const stats = player.getVideoStats && player.getVideoStats();
        if (stats && (stats.afmt || stats.fmt)) {
          audioFormat = String(stats.afmt || stats.fmt);
        }
      } catch (_) {}
      try {
        const resp = player.getPlayerResponse && player.getPlayerResponse();
        const ldb = resp && resp.playerConfig && resp.playerConfig.audioConfig && resp.playerConfig.audioConfig.loudnessDb;
        if (typeof ldb === "number" && Number.isFinite(ldb)) loudnessDb = ldb;
      } catch (_) {}
    } else if (video) {
      playerState = video.ended ? 0 : video.paused ? 2 : 1;
      if (Number.isFinite(video.currentTime)) position = video.currentTime;
      if (Number.isFinite(video.duration) && video.duration > 0) duration = video.duration;
      volume = Math.round((video.volume ?? 1) * 100);
      muted = Boolean(video.muted);
    }

    try {
      const ms = navigator.mediaSession && navigator.mediaSession.metadata;
      if (ms) {
        const artworkUrl =
          Array.isArray(ms.artwork) && ms.artwork.length > 0
            ? ms.artwork[ms.artwork.length - 1].src || ms.artwork[0].src || null
            : null;
        meta = {
          title: ms.title || (meta && meta.title) || "",
          artist: ms.artist || (meta && meta.artist) || "",
          album: ms.album || null,
          artworkUrl,
        };
      }
    } catch (_) {}

    return {
      playerState,
      videoId,
      expectedVideoId,
      nonce: playbackNonce,
      position,
      duration,
      volume,
      muted,
      videoVolume,
      videoMuted,
      loudnessDb,
      isAd: adNow,
      audioFormat,
      meta,
    };
  }

  function getLoudnessDb(player) {
    try {
      const resp = player && typeof player.getPlayerResponse === "function" ? player.getPlayerResponse() : null;
      const ldb = resp && resp.playerConfig && resp.playerConfig.audioConfig && resp.playerConfig.audioConfig.loudnessDb;
      if (typeof ldb === "number" && Number.isFinite(ldb)) return ldb;
    } catch (_) {}
    return null;
  }

  function computeTargetVideoVolume(player) {
    const effMuted = desiredMuted || desiredGain <= 1e-6;
    if (effMuted) return { vol: 0, muted: true };
    let normScale = 1.0;
    if (desiredNormalize) {
      const ldb = getLoudnessDb(player);
      if (ldb !== null && ldb > 0) {
        normScale = Math.pow(10, -ldb / 20);
      }
    }
    const vol = Math.max(0, Math.min(1, desiredGain * normScale));
    return { vol, muted: false };
  }

  // Bypass YouTube's #movie_player.setVolume() 5% hard floor and integer stepping
  // by keeping player volume at 100 while the prototype guard synchronously clamps
  // <video>.volume to Abyss's exact float target (so p.setVolume(100) never spikes).
  function applyDesiredVolume() {
    if (!hasDesiredVolume || applyingVolume) return;
    const p = findPlayer();
    const v = findVideo();
    const { muted } = computeTargetVideoVolume(p);
    // Keep #movie_player's internal state unmuted & at 100 WITHOUT setting applyingVolume,
    // so any write YouTube makes to <video>.volume/.muted is clamped by our prototype guard.
    if (p) {
      try {
        if (muted) {
          if (typeof p.isMuted === "function" && !p.isMuted() && typeof p.mute === "function") p.mute();
        } else {
          if (typeof p.isMuted === "function" && p.isMuted() && typeof p.unMute === "function") p.unMute();
          if (typeof p.getVolume === "function" && p.getVolume() !== 100 && typeof p.setVolume === "function") {
            p.setVolume(100);
          }
        }
      } catch (_) {}
    }
    if (v) {
      enforceElementVolume(v, "apply");
    }
  }

  function shouldSuppressState(st) {
    if (endedEmittedNonce === playbackNonce) return true;
    if (expectedVideoId && st.videoId && st.videoId !== expectedVideoId) return true;
    return false;
  }

  function updateTickTimer(state) {
    const active = state.playerState === 1 || state.isAd;
    if (active && !tickTimer) {
      tickTimer = setInterval(() => {
        try {
          const st = readState();
          if (shouldSuppressState(st)) {
            clearInterval(tickTimer);
            tickTimer = null;
            return;
          }
          postEvt("state", { state: st });
          if (st.playerState !== 1 && !st.isAd) {
            clearInterval(tickTimer);
            tickTimer = null;
          }
        } catch (_) {}
      }, 250);
    } else if (!active && tickTimer) {
      clearInterval(tickTimer);
      tickTimer = null;
    }
  }

  function emitState() {
    const st = readState();
    if (shouldSuppressState(st)) {
      updateTickTimer({ playerState: 2, isAd: false });
      return st;
    }
    updateTickTimer(st);
    postEvt("state", { state: st });
    return st;
  }

  function checkPlayability(player, videoId, nonce) {
    try {
      const resp = player && typeof player.getPlayerResponse === "function" ? player.getPlayerResponse() : null;
      const ps = resp && resp.playabilityStatus;
      if (ps && ps.status && ps.status !== "OK") {
        const reason = ps.reason || ps.status;
        const status = String(ps.status);
        const code =
          status === "LOGIN_REQUIRED"
            ? "PLAYABILITY_LOGIN_REQUIRED"
            : status === "UNPLAYABLE"
            ? "PLAYABILITY_UNPLAYABLE"
            : "PLAYABILITY_ERROR";
        postEvt("playbackError", {
          videoId,
          nonce,
          error: { code, message: String(reason), recoverable: true, detail: { status } },
        });
      }
    } catch (_) {}
  }

  function handleTrackEnd(sourceTag) {
    const st = readState();
    if (st.isAd || wasAd) {
      wasAd = false;
      return;
    }
    if (expectedVideoId && st.videoId && st.videoId !== expectedVideoId) {
      return;
    }
    if (endedEmittedNonce === playbackNonce) return;
    endedEmittedNonce = playbackNonce;
    try {
      const p = findPlayer();
      if (p && typeof p.pauseVideo === "function") p.pauseVideo();
    } catch (_) {}
    postEvt("trackEnded", { videoId: expectedVideoId || st.videoId || "", nonce: playbackNonce, source: sourceTag });
  }

  function checkStrayTrack(st) {
    if (st.isAd) {
      wasAd = true;
      return;
    }
    if (
      expectedVideoId &&
      st.videoId &&
      st.videoId !== expectedVideoId &&
      (st.playerState === 1 || st.playerState === 3)
    ) {
      try {
        const p = findPlayer();
        if (p && typeof p.pauseVideo === "function") p.pauseVideo();
      } catch (_) {}
      postEvt("unexpectedTrack", { actual: st.videoId, expected: expectedVideoId });
    }
  }

  function bindPlayerHooks() {
    const player = findPlayer();
    const video = findVideo();

    if (player && player !== boundPlayer) {
      boundPlayer = player;
      try {
        player.addEventListener("onStateChange", (code) => {
          try {
            applyDesiredVolume();
            const st = emitState();
            if (st.isAd) {
              wasAd = true;
            } else if (code === 0) {
              handleTrackEnd("onStateChange");
            } else {
              if (code === 1 && !st.isAd) wasAd = false;
              checkStrayTrack(st);
            }
          } catch (_) {}
        });
      } catch (_) {}
      try {
        player.addEventListener("onError", (code) => {
          postEvt("playbackError", {
            videoId: expectedVideoId,
            nonce: playbackNonce,
            error: {
              code: "PLAYER_ERROR",
              message: "YouTube player error " + code,
              recoverable: true,
              detail: { ytErrorCode: code },
            },
          });
        });
      } catch (_) {}

      if (adObserver) {
        try {
          adObserver.disconnect();
        } catch (_) {}
      }
      try {
        adObserver = new MutationObserver(() => {
          const adNow = detectAd(player);
          if (adNow !== isAd) {
            if (adNow) wasAd = true;
            emitState();
          }
        });
        adObserver.observe(player, { attributes: true, attributeFilter: ["class"] });
      } catch (_) {}
    }

    if (video && video !== boundVideo) {
      boundVideo = video;
      enforceElementVolume(video, "bind");
      for (const ev of ["loadstart", "emptied", "loadedmetadata", "canplay", "play", "playing", "pause", "seeked", "durationchange"]) {
        video.addEventListener(ev, () => {
          try {
            if (ev === "loadstart" || ev === "emptied" || ev === "loadedmetadata" || ev === "canplay" || ev === "play" || ev === "playing") {
              enforceElementVolume(video, "ev:" + ev);
            }
            emitState();
          } catch (_) {}
        });
      }
      video.addEventListener("volumechange", () => {
        try {
          if (!applyingVolume) {
            const { vol, muted } = targetForElement();
            if (nativeGetMuted(video) !== muted || Math.abs(nativeGetVolume(video) - vol) > 5e-4) {
              enforceElementVolume(video, "ev:volumechange");
            }
          }
          emitState();
        } catch (_) {}
      });
      video.addEventListener("ended", () => {
        try {
          handleTrackEnd("video.ended");
        } catch (_) {}
      });
      video.addEventListener("error", () => {
        const code = video.error ? video.error.code : 0;
        postEvt("playbackError", {
          videoId: expectedVideoId,
          nonce: playbackNonce,
          error: {
            code: "PLAYER_ERROR",
            message: "HTML5 video error " + code,
            recoverable: true,
            detail: { mediaErrorCode: code },
          },
        });
      });
    }

    const caps = getCapabilities();
    const auth = getAuthInfo();
    const capsJson = JSON.stringify(caps);
    const authJson = JSON.stringify(auth);

    if (!readyEmitted && caps.innertube) {
      readyEmitted = true;
      lastCapsJson = capsJson;
      lastAuthJson = authJson;
      postEvt("ready", { capabilities: caps, auth });
    } else if (readyEmitted) {
      if (capsJson !== lastCapsJson) {
        lastCapsJson = capsJson;
        postEvt("capabilitiesChanged", { capabilities: caps, auth });
      }
      if (authJson !== lastAuthJson) {
        lastAuthJson = authJson;
        postEvt("authChanged", { auth });
      }
    }
  }

  async function sha1Hex(str) {
    const buf = new TextEncoder().encode(str);
    const digest = await crypto.subtle.digest("SHA-1", buf);
    return Array.from(new Uint8Array(digest))
      .map((b) => b.toString(16).padStart(2, "0"))
      .join("");
  }

  async function buildAuthHeader() {
    const cookies = readCookies();
    const origin = location.origin;
    const ts = Math.floor(Date.now() / 1000);
    const parts = [];
    const primary = cookies["SAPISID"] || cookies["__Secure-3PAPISID"];
    if (primary) {
      parts.push(`SAPISIDHASH ${ts}_${await sha1Hex(`${ts} ${primary} ${origin}`)}`);
    }
    if (cookies["__Secure-1PAPISID"]) {
      parts.push(`SAPISID1PHASH ${ts}_${await sha1Hex(`${ts} ${cookies["__Secure-1PAPISID"]} ${origin}`)}`);
    }
    if (cookies["__Secure-3PAPISID"]) {
      parts.push(`SAPISID3PHASH ${ts}_${await sha1Hex(`${ts} ${cookies["__Secure-3PAPISID"]} ${origin}`)}`);
    }
    return parts.join(" ");
  }

  async function callInnertube(endpoint, body, requireAuth) {
    const apiKey = getYtcfg("INNERTUBE_API_KEY");
    const context = getYtcfg("INNERTUBE_CONTEXT");
    if (!apiKey || !context) {
      throw { code: "YTCFG_MISSING", message: "ytcfg InnerTube config missing", recoverable: true };
    }
    const auth = getAuthInfo();
    if (requireAuth && !auth.loggedIn) {
      throw { code: "AUTH_REQUIRED", message: "Not signed in to YouTube Music", recoverable: true };
    }
    const authHeader = await buildAuthHeader();
    if (requireAuth && !authHeader) {
      throw { code: "AUTH_COOKIE_MISSING", message: "SAPISID cookie not available", recoverable: true };
    }

    const headers = {
      "Content-Type": "application/json",
      "X-Origin": location.origin,
      "X-Goog-AuthUser": auth.sessionIndex,
      "X-Youtube-Client-Name": String(getYtcfg("INNERTUBE_CONTEXT_CLIENT_NAME") ?? 67),
      "X-Youtube-Bootstrap-Logged-In": String(auth.loggedIn),
    };
    const clientVersion = getYtcfg("INNERTUBE_CONTEXT_CLIENT_VERSION");
    if (clientVersion) headers["X-Youtube-Client-Version"] = String(clientVersion);
    const visitorData = context.client && context.client.visitorData;
    if (visitorData) headers["X-Goog-Visitor-Id"] = String(visitorData);
    if (auth.delegatedPageId) headers["X-Goog-PageId"] = String(auth.delegatedPageId);
    if (authHeader) headers["Authorization"] = authHeader;

    const url = `/youtubei/v1/${endpoint}?key=${encodeURIComponent(apiKey)}&prettyPrint=false`;
    let resp;
    try {
      resp = await fetch(url, {
        method: "POST",
        credentials: "include",
        headers,
        body: JSON.stringify({ context, ...(body || {}) }),
      });
    } catch (e) {
      throw { code: "INNERTUBE_NETWORK", message: String(e), recoverable: true };
    }
    if (!resp.ok) {
      const txt = await resp.text().catch(() => "");
      throw {
        code: "INNERTUBE_HTTP_ERROR",
        message: `HTTP ${resp.status}`,
        recoverable: resp.status >= 500,
        detail: { httpStatus: resp.status, snippet: txt.slice(0, 300) },
      };
    }
    return await resp.json();
  }

  async function ensurePlayerReady(videoId) {
    bindPlayerHooks();
    let player = findPlayer();
    if (player && typeof player.loadVideoById === "function") {
      return player;
    }
    try {
      const app = document.querySelector("ytmusic-app");
      if (app && typeof app.fire === "function") {
        app.fire("yt-navigate", { endpoint: { watchEndpoint: { videoId } } });
      } else {
        const navEvt = new CustomEvent("yt-navigate", {
          bubbles: true,
          composed: true,
          detail: { endpoint: { watchEndpoint: { videoId } } },
        });
        document.dispatchEvent(navEvt);
      }
    } catch (_) {}

    const deadline = nowMs() + 5000;
    while (nowMs() < deadline) {
      await new Promise((r) => setTimeout(r, 25));
      bindPlayerHooks();
      player = findPlayer();
      if (player && typeof player.loadVideoById === "function") {
        return player;
      }
    }
    return null;
  }

  async function dispatch(cmd) {
    const reqId = cmd && cmd.reqId ? String(cmd.reqId) : "";
    try {
      if (!cmd || typeof cmd.cmd !== "string") {
        return postResErr(reqId, "INVALID_COMMAND", "Missing cmd", true);
      }
      bindPlayerHooks();
      switch (cmd.cmd) {
        case "ping":
          return postResOk(reqId, { pong: true, version: VERSION });
        case "getCapabilities":
          return postResOk(reqId, { capabilities: getCapabilities(), auth: getAuthInfo() });
        case "getState":
          return postResOk(reqId, readState());
        case "enableVolLog":
          volLogEnabled = Boolean(cmd.enabled !== false);
          if (cmd.clear) volLog.length = 0;
          return postResOk(reqId, { enabled: volLogEnabled });
        case "getVolLog":
          return postResOk(reqId, { log: volLog.slice(), desiredGain, desiredMuted, desiredNormalize, hasDesiredVolume });
        case "prefetch": {
          // Removed: POST /youtubei/v1/player responses are not cached by Chromium or
          // #movie_player.loadVideoById, so fetching and discarding /player wasted a full
          // round-trip without speeding up the next track.
          return postResOk(reqId, { prefetched: null });
        }
        case "playTrack": {
          const videoId = String(cmd.videoId || "");
          if (!videoId) return postResErr(reqId, "INVALID_COMMAND", "Missing videoId", true);
          expectedVideoId = videoId;
          playbackNonce = Number(cmd.nonce ?? playbackNonce + 1);
          endedEmittedNonce = -1;
          wasAd = false;
          const startSeconds = Number(cmd.startSeconds ?? 0);
          const paused = Boolean(cmd.paused);
          // Apply Abyss's desired gain/muted BEFORE ensurePlayerReady so any video
          // element created during yt-navigate is clamped from its first millisecond.
          if (typeof cmd.gain === "number") {
            desiredGain = Math.max(0, Math.min(1, cmd.gain));
            hasDesiredVolume = true;
          } else if (typeof cmd.volume === "number") {
            desiredGain = Math.max(0, Math.min(1, cmd.volume / 100));
            hasDesiredVolume = true;
          }
          if (typeof cmd.muted === "boolean") {
            desiredMuted = cmd.muted;
            hasDesiredVolume = true;
          }
          if (typeof cmd.normalize === "boolean") {
            desiredNormalize = cmd.normalize;
          }
          const player = await ensurePlayerReady(videoId);
          if (!player) {
            return postResErr(reqId, "HOOK_MISSING", "#movie_player.loadVideoById not available", true);
          }
          applyDesiredVolume();
          if (paused && typeof player.cueVideoById === "function") {
            player.cueVideoById({ videoId, startSeconds });
          } else {
            player.loadVideoById({ videoId, startSeconds });
            applyDesiredVolume();
            const curNonce = playbackNonce;
            setTimeout(() => {
              try {
                if (playbackNonce !== curNonce) return;
                applyDesiredVolume();
                const p = findPlayer();
                if (p) {
                  checkPlayability(p, videoId, curNonce);
                  if (p.getPlayerState && (p.getPlayerState() === 5 || p.getPlayerState() === -1)) {
                    p.playVideo();
                  }
                }
              } catch (_) {}
            }, 350);
          }
          return postResOk(reqId, { loading: videoId, nonce: playbackNonce });
        }
        case "play": {
          const p = findPlayer();
          const v = findVideo();
          if (p && typeof p.playVideo === "function") p.playVideo();
          else if (v) await v.play();
          else return postResErr(reqId, "HOOK_MISSING", "No player/video element", true);
          return postResOk(reqId, emitState());
        }
        case "pause": {
          const p = findPlayer();
          const v = findVideo();
          if (p && typeof p.pauseVideo === "function") p.pauseVideo();
          else if (v) v.pause();
          else return postResErr(reqId, "HOOK_MISSING", "No player/video element", true);
          return postResOk(reqId, emitState());
        }
        case "stop": {
          expectedVideoId = null;
          if (tickTimer) {
            clearInterval(tickTimer);
            tickTimer = null;
          }
          const p = findPlayer();
          const v = findVideo();
          if (p && typeof p.stopVideo === "function") p.stopVideo();
          else if (p && typeof p.pauseVideo === "function") p.pauseVideo();
          else if (v) v.pause();
          return postResOk(reqId, emitState());
        }
        case "seek": {
          const secs = Number(cmd.seconds ?? 0);
          const p = findPlayer();
          const v = findVideo();
          if (p && typeof p.seekTo === "function") p.seekTo(secs, true);
          else if (v) v.currentTime = secs;
          else return postResErr(reqId, "HOOK_MISSING", "No player/video element", true);
          return postResOk(reqId, emitState());
        }
        case "setVolume": {
          if (typeof cmd.gain === "number") {
            desiredGain = Math.max(0, Math.min(1, cmd.gain));
          } else {
            desiredGain = Math.max(0, Math.min(1, Number(cmd.volume ?? 100) / 100));
          }
          if (typeof cmd.muted === "boolean") desiredMuted = cmd.muted;
          if (typeof cmd.normalize === "boolean") desiredNormalize = cmd.normalize;
          hasDesiredVolume = true;
          applyDesiredVolume();
          return postResOk(reqId, emitState());
        }
        case "setMuted": {
          desiredMuted = Boolean(cmd.muted);
          hasDesiredVolume = true;
          applyDesiredVolume();
          return postResOk(reqId, emitState());
        }
        case "setNormalize": {
          desiredNormalize = Boolean(cmd.normalize);
          applyDesiredVolume();
          return postResOk(reqId, emitState());
        }
        case "innertube": {
          const data = await callInnertube(String(cmd.endpoint || ""), cmd.body || {}, Boolean(cmd.requireAuth));
          return postResOk(reqId, data);
        }
        default:
          return postResErr(reqId, "INVALID_COMMAND", "Unknown cmd: " + cmd.cmd, true);
      }
    } catch (e) {
      if (e && typeof e === "object" && e.code) {
        return postResErr(reqId, e.code, e.message, e.recoverable !== false, e.detail);
      }
      return postResErr(reqId, "INTERNAL_EXCEPTION", String(e), true);
    }
  }

  window.__ABYSS_YTM__ = {
    version: VERSION,
    dispatch,
    capabilities: getCapabilities,
    state: readState,
  };

  function boot() {
    if (bootHooksInstalled) return;
    bootHooksInstalled = true;
    bindPlayerHooks();
    window.addEventListener("yt-navigate-finish", () => {
      setTimeout(bindPlayerHooks, 150);
    });
    let attempts = 0;
    const probe = setInterval(() => {
      attempts++;
      bindPlayerHooks();
      const caps = getCapabilities();
      if ((caps.innertube && caps.moviePlayer) || attempts >= 40) {
        clearInterval(probe);
      }
    }, 250);
  }

  if (document.readyState === "loading") {
    document.addEventListener("DOMContentLoaded", boot, { once: true });
  } else {
    boot();
  }
})();
