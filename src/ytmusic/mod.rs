//! Safe on-demand YouTube Music controller backed by a hidden WebView2 host.
//!
//! Zero cost when unused: the WebView2 host is only created when YouTube Music
//! playback, search, or sign-in is requested, and is automatically destroyed
//! after an idle period when inactive.

pub mod api;
pub mod cache;

#[cfg(windows)]
mod webview_win;
#[cfg(windows)]
use webview_win as host;

#[cfg(not(windows))]
mod webview_stub;
#[cfg(not(windows))]
use webview_stub as host;

use std::path::PathBuf;
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Result};
use serde_json::{json, Value};

use crate::audio;
use host::{HostConfig, HostEvent, WebViewHost};

/// Lower memory & suspend the hidden WebView2 host after this long when stopped/inactive.
const IDLE_SUSPEND_STOPPED: Duration = Duration::from_secs(15);
/// Lower memory & suspend the hidden WebView2 host after this long when paused.
const IDLE_SUSPEND_PAUSED: Duration = Duration::from_secs(45);
/// Destroy the hidden WebView2 host after this long when stopped/inactive (unless `keep_ready` is on).
const IDLE_SHUTDOWN_STOPPED: Duration = Duration::from_secs(60);
/// Destroy the hidden WebView2 host after this long when paused on a YT track (unless `keep_ready` is on).
const IDLE_SHUTDOWN_PAUSED: Duration = Duration::from_secs(180);

/// Public Evergreen WebView2 Runtime installer URL (shown when missing on Windows 10).
#[allow(dead_code)]
pub const WEBVIEW2_DOWNLOAD_URL: &str = "https://go.microsoft.com/fwlink/p/?LinkId=2124703";

/// Profile folder under Abyss's cache directory (respects portable mode & `ABYSS_CACHE_DIR`).
pub fn profile_dir() -> PathBuf {
    crate::config::cache_dir().join("ytm-webview")
}

/// Returns the installed Edge WebView2 Runtime version, or `None` if unavailable.
pub fn runtime_version() -> Option<String> {
    host::runtime_version()
}

#[derive(Debug, Clone, Default)]
pub struct YtSnapshot {
    pub key: Option<u64>,
    pub video_id: Option<String>,
    pub position: f64,
    pub duration: f64,
    pub paused: bool,
    pub buffering: bool,
    pub is_ad: bool,
    pub audio_format: Option<String>,
    pub logged_in: bool,
    pub has_sapisid: bool,
}

impl YtSnapshot {
    /// Convert into Abyss's standard `audio::Snapshot` so player bar, SMTC,
    /// Discord, Last.fm, Replay, and seek-hold work uniformly.
    pub fn to_audio_snapshot(&self) -> audio::Snapshot {
        audio::Snapshot {
            key: self.key,
            position: self.position,
            duration: self.duration,
            paused: self.paused,
            buffering: self.buffering,
            source: None,
            output: crate::i18n::t("ytmusic.badge").to_string(),
            output_rate: 0,
            #[cfg(feature = "ui-iced")]
            output_exclusive: false,
            downloaded: 0.0,
        }
    }
}

#[derive(Debug, Clone)]
pub enum YtEvent {
    Finished { key: u64 },
    Error { key: Option<u64>, message: String },
    AuthChanged { logged_in: bool, has_sapisid: bool },
    WindowHidden,
}

struct PendingPlay {
    video_id: String,
    start: f64,
    paused: bool,
    gain: f32,
    muted: bool,
    normalize: bool,
}

struct Inner {
    host: Option<Arc<WebViewHost>>,
    ready: bool,
    sign_in_visible: bool,
    active_key: Option<u64>,
    active_nonce: u64,
    pending_play: Option<PendingPlay>,
    snap: YtSnapshot,
    snap_updated_at: Instant,
    desired_gain: f32,
    desired_muted: bool,
    normalize: bool,
    events: Vec<YtEvent>,
    last_activity: Instant,
    /// Consecutive authentication failures with no successful call in between.
    auth_fail_streak: u8,
    /// Hide the WebView2 compositor once audio starts playing for lean RAM.
    hid_compositor_for_nonce: u64,
    /// True once `TrySuspend` + low memory mode has been requested while idle.
    suspended: bool,
    /// User setting: keep the hidden WebView2 host suspended instead of destroying it after idle.
    keep_ready: bool,
    /// Debug timing instants (no telemetry — local debug log only).
    host_spawn_at: Option<Instant>,
    play_clicked_at: Option<Instant>,
    play_dispatched_at: Option<Instant>,
    first_audio_logged_nonce: u64,
}

impl Default for Inner {
    fn default() -> Self {
        Self {
            host: None,
            ready: false,
            sign_in_visible: false,
            active_key: None,
            active_nonce: 0,
            pending_play: None,
            snap: YtSnapshot::default(),
            snap_updated_at: Instant::now(),
            desired_gain: crate::audio::gain_for(0.8),
            desired_muted: false,
            normalize: true,
            events: Vec::new(),
            last_activity: Instant::now(),
            auth_fail_streak: 0,
            hid_compositor_for_nonce: 0,
            suspended: false,
            keep_ready: false,
            host_spawn_at: None,
            play_clicked_at: None,
            play_dispatched_at: None,
            first_audio_logged_nonce: 0,
        }
    }
}

/// Thread-safe handle to the optional on-demand YouTube Music WebView2 host.
#[derive(Clone)]
pub struct YtMusic {
    inner: Arc<Mutex<Inner>>,
    ready_cv: Arc<Condvar>,
    on_wake: Arc<dyn Fn() + Send + Sync>,
}

impl YtMusic {
    pub fn new(on_wake: impl Fn() + Send + Sync + 'static) -> Self {
        Self { inner: Arc::new(Mutex::new(Inner::default())), ready_cv: Arc::new(Condvar::new()), on_wake: Arc::new(on_wake) }
    }

    pub fn is_running(&self) -> bool {
        self.inner.lock().map(|g| g.host.is_some()).unwrap_or(false)
    }

    /// True while a YouTube Music track is waiting for the host or buffering its first audio.
    pub fn is_playback_starting(&self) -> bool {
        self.inner
            .lock()
            .map(|g| g.pending_play.is_some() || (g.active_key.is_some() && !g.snap.paused && g.snap.buffering))
            .unwrap_or(false)
    }

    /// Configure whether the WebView2 host stays suspended in low-memory mode after idle
    /// instead of shutting down completely. Applies immediately.
    pub fn set_keep_ready(&self, keep: bool) {
        if let Ok(mut g) = self.inner.lock() {
            g.keep_ready = keep;
        }
    }

    pub fn snapshot(&self) -> YtSnapshot {
        self.inner
            .lock()
            .map(|g| {
                let mut s = g.snap.clone();
                if s.key.is_some() && !s.paused && !s.buffering && !s.is_ad {
                    let elapsed = g.snap_updated_at.elapsed().as_secs_f64().clamp(0.0, 2.0);
                    s.position += elapsed;
                    if s.duration > 0.0 {
                        s.position = s.position.min(s.duration);
                    }
                }
                s
            })
            .unwrap_or_default()
    }

    pub fn take_events(&self) -> Vec<YtEvent> {
        self.inner.lock().map(|mut g| std::mem::take(&mut g.events)).unwrap_or_default()
    }

    /// Spawn the WebView2 host on demand if not already running.
    fn ensure_started(&self, start_visible: bool) -> Result<Arc<WebViewHost>> {
        {
            let mut g = self.inner.lock().map_err(|_| anyhow!("ytmusic lock poisoned"))?;
            g.last_activity = Instant::now();
            if let Some(h) = g.host.clone() {
                if g.suspended {
                    g.suspended = false;
                    let _ = h.resume_from_suspend();
                }
                if start_visible {
                    g.sign_in_visible = true;
                    let _ = h.show();
                }
                return Ok(h);
            }
        }

        if runtime_version().is_none() {
            bail!("{}", crate::i18n::t("ytmusic.runtime_missing"));
        }

        let spawn_started = Instant::now();
        let cfg = HostConfig { profile_dir: profile_dir(), start_visible, lean_mode: true };
        let (h, rx) = WebViewHost::spawn(cfg, self.on_wake.clone())?;
        let h = Arc::new(h);

        {
            let mut g = self.inner.lock().map_err(|_| anyhow!("ytmusic lock poisoned"))?;
            g.host = Some(h.clone());
            g.ready = false;
            g.suspended = false;
            g.host_spawn_at = Some(spawn_started);
            g.sign_in_visible = start_visible;
            g.last_activity = Instant::now();
        }

        let inner_bg = self.inner.clone();
        let cv_bg = self.ready_cv.clone();
        let wake_bg = self.on_wake.clone();
        let host_weak = Arc::downgrade(&h);
        std::thread::Builder::new()
            .name("abyss-ytm-events".into())
            .spawn(move || pump_host_events(rx, inner_bg, cv_bg, wake_bg, host_weak))
            .ok();

        Ok(h)
    }

    /// Wait up to `timeout` for the bridge to emit `ready`. Must be called off the UI thread.
    fn wait_ready(&self, timeout: Duration) -> Result<Arc<WebViewHost>> {
        let h = self.ensure_started(false)?;
        let deadline = Instant::now() + timeout;
        let mut g = self.inner.lock().map_err(|_| anyhow!("ytmusic lock poisoned"))?;
        while !g.ready && g.host.is_some() {
            let rem = deadline.saturating_duration_since(Instant::now());
            if rem.is_zero() {
                bail!("YouTube Music bridge did not become ready in time");
            }
            let (guard, _) = self.ready_cv.wait_timeout(g, rem).map_err(|_| anyhow!("ytmusic lock poisoned"))?;
            g = guard;
        }
        if !g.ready {
            bail!("YouTube Music host stopped before becoming ready");
        }
        g.last_activity = Instant::now();
        Ok(h)
    }

    /// Non-blocking warm start of the hidden WebView2 host when the user shows
    /// YT Music intent (opens a YT page, switches to the YT filter, or searches).
    /// Keeps zero cost when YouTube Music is disabled or never touched.
    pub fn warm_up(&self) {
        if self.is_running() {
            return;
        }
        let _ = self.ensure_started(false);
    }

    /// Start playing a YouTube Music track (non-blocking; spawns WebView2 on demand).
    pub fn play_track(&self, key: u64, video_id: String, start: f64, paused: bool, volume_0_1: f32, muted: bool) -> Result<()> {
        let clicked_at = Instant::now();
        let gain = crate::audio::gain_for(volume_0_1.clamp(0.0, 1.0));
        let h = self.ensure_started(false)?;
        let (send_now, normalize) = {
            let mut g = self.inner.lock().map_err(|_| anyhow!("ytmusic lock poisoned"))?;
            g.last_activity = Instant::now();
            g.active_key = Some(key);
            g.active_nonce = g.active_nonce.wrapping_add(1).max(1);
            let nonce = g.active_nonce;
            g.play_clicked_at = Some(clicked_at);
            g.play_dispatched_at = None;
            g.desired_gain = gain;
            g.desired_muted = muted;
            let normalize = g.normalize;
            g.snap.key = Some(key);
            g.snap.video_id = Some(video_id.clone());
            g.snap.position = start;
            g.snap.duration = 0.0;
            g.snap.paused = paused;
            g.snap.buffering = !paused;
            g.snap.is_ad = false;
            g.snap_updated_at = Instant::now();
            if g.ready {
                g.pending_play = None;
                g.play_dispatched_at = Some(Instant::now());
                log::debug!("ytmusic timing: host already ready (click_to_ready={} ms) for {}", clicked_at.elapsed().as_millis(), video_id);
                (Some(nonce), normalize)
            } else {
                g.pending_play = Some(PendingPlay { video_id: video_id.clone(), start, paused, gain, muted, normalize });
                (None, normalize)
            }
        };
        if let Some(nonce) = send_now {
            // Keep WebView2 compositor active while loading so media transitions out of buffering.
            let _ = h.set_webview_visible(true);
            let _ = h.fire(json!({
                "cmd": "playTrack",
                "videoId": video_id,
                "startSeconds": start,
                "paused": paused,
                "nonce": nonce,
                "gain": gain,
                "muted": muted,
                "normalize": normalize,
            }));
        }
        Ok(())
    }

    pub fn pause(&self) {
        if let Ok(mut g) = self.inner.lock() {
            g.last_activity = Instant::now();
            g.snap.paused = true;
            if let Some(h) = g.host.clone() {
                drop(g);
                let _ = h.fire(json!({ "cmd": "pause" }));
            }
        }
    }

    pub fn resume(&self) {
        if let Ok(mut g) = self.inner.lock() {
            g.last_activity = Instant::now();
            g.snap.paused = false;
            let was_suspended = g.suspended;
            g.suspended = false;
            if let Some(h) = g.host.clone() {
                drop(g);
                if was_suspended {
                    let _ = h.resume_from_suspend();
                }
                let _ = h.set_webview_visible(true);
                let _ = h.fire(json!({ "cmd": "play" }));
            }
        }
    }

    pub fn stop(&self) {
        if let Ok(mut g) = self.inner.lock() {
            g.active_key = None;
            g.pending_play = None;
            g.snap.key = None;
            g.snap.video_id = None;
            g.snap.position = 0.0;
            g.snap.duration = 0.0;
            g.snap.paused = true;
            g.snap.buffering = false;
            g.snap.is_ad = false;
            g.last_activity = Instant::now();
            if let Some(h) = g.host.clone() {
                drop(g);
                let _ = h.fire(json!({ "cmd": "stop" }));
                // Release hidden compositor memory immediately when playback moves away from YT Music.
                let _ = h.set_webview_visible(false);
            }
        }
    }

    pub fn seek(&self, secs: f64) {
        if let Ok(mut g) = self.inner.lock() {
            if g.snap.is_ad {
                return;
            }
            g.last_activity = Instant::now();
            g.snap.position = secs.max(0.0);
            g.snap_updated_at = Instant::now();
            if let Some(h) = g.host.clone() {
                drop(g);
                let _ = h.fire(json!({ "cmd": "seek", "seconds": secs.max(0.0) }));
            }
        }
    }

    pub fn set_volume(&self, volume_0_1: f32, muted: bool) {
        let gain = crate::audio::gain_for(volume_0_1.clamp(0.0, 1.0));
        if let Ok(mut g) = self.inner.lock() {
            g.desired_gain = gain;
            g.desired_muted = muted;
            let normalize = g.normalize;
            if let Some(pp) = g.pending_play.as_mut() {
                pp.gain = gain;
                pp.muted = muted;
                pp.normalize = normalize;
            }
            if let Some(h) = g.host.clone() {
                drop(g);
                let _ = h.fire(json!({ "cmd": "setVolume", "gain": gain, "muted": muted, "normalize": normalize }));
            }
        }
    }

    pub fn set_normalize(&self, normalize: bool) {
        if let Ok(mut g) = self.inner.lock() {
            g.normalize = normalize;
            if let Some(pp) = g.pending_play.as_mut() {
                pp.normalize = normalize;
            }
            if let Some(h) = g.host.clone() {
                drop(g);
                let _ = h.fire(json!({ "cmd": "setNormalize", "normalize": normalize }));
            }
        }
    }

    #[allow(dead_code)]
    pub fn show_sign_in(&self) -> Result<()> {
        let h = self.ensure_started(true)?;
        h.show()
    }

    #[allow(dead_code)]
    pub fn hide_sign_in(&self) {
        if let Ok(mut g) = self.inner.lock() {
            g.sign_in_visible = false;
            if let Some(h) = g.host.clone() {
                drop(g);
                let _ = h.hide();
            }
        }
    }

    /// Blocking InnerTube call through the authenticated `music.youtube.com` page.
    /// Must be called from a background thread (e.g. `blocking(...)`), never the UI thread.
    #[allow(dead_code)]
    pub fn innertube(&self, endpoint: &str, body: Value, require_auth: bool) -> Result<Value> {
        let h = self.wait_ready(Duration::from_secs(20))?;
        let res = h.call(
            json!({
                "cmd": "innertube",
                "endpoint": endpoint,
                "body": body,
                "requireAuth": require_auth,
            }),
            Duration::from_secs(18),
        );
        if let Ok(mut g) = self.inner.lock() {
            g.last_activity = Instant::now();
            match res {
                Ok(_) => g.auth_fail_streak = 0,
                Err(ref e) => {
                    let raw = format!("{e:#}");
                    if classify_error(&raw) == ErrorKind::AuthExpired {
                        // One 401/403 (a private page, a flaky edge, a parallel call) must not sign
                        // the user out and persist it: only a run of failures with no success does.
                        g.auth_fail_streak = g.auth_fail_streak.saturating_add(1);
                        if g.auth_fail_streak >= AUTH_FAILS_TO_SIGN_OUT && (g.snap.logged_in || g.snap.has_sapisid) {
                            g.snap.logged_in = false;
                            g.snap.has_sapisid = false;
                            g.events.push(YtEvent::AuthChanged { logged_in: false, has_sapisid: false });
                        }
                    }
                }
            }
        }
        res.map_err(|e| anyhow!("{}", friendly_error(&format!("{e:#}"))))
    }

    #[cfg(test)]
    pub(crate) fn raw_state(&self) -> Result<Value> {
        let h = self.wait_ready(Duration::from_secs(20))?;
        h.call(json!({ "cmd": "getState" }), Duration::from_secs(5))
    }

    #[cfg(test)]
    pub(crate) fn enable_vol_log(&self, enabled: bool) -> Result<Value> {
        let h = self.wait_ready(Duration::from_secs(20))?;
        h.call(json!({ "cmd": "enableVolLog", "enabled": enabled, "clear": true }), Duration::from_secs(5))
    }

    #[cfg(test)]
    pub(crate) fn raw_vol_log(&self) -> Result<Value> {
        let h = self.wait_ready(Duration::from_secs(20))?;
        h.call(json!({ "cmd": "getVolLog" }), Duration::from_secs(5))
    }

    /// Sign out (clears WebView2 cookies and encrypted page cache) and shuts down the WebView2 host.
    #[allow(dead_code)]
    pub fn sign_out(&self) {
        if let Ok(g) = self.inner.lock() {
            if let Some(h) = g.host.clone() {
                drop(g);
                let _ = h.clear_cookies();
                std::thread::sleep(Duration::from_millis(120));
            }
        }
        cache::clear();
        self.shutdown();
    }

    /// Tear down WebView2 and delete the persistent profile folder & encrypted cache on disk.
    /// Retries briefly if `msedgewebview2.exe` child processes are still releasing locks on Windows.
    #[allow(dead_code)]
    pub fn clear_data(&self) -> Result<()> {
        self.shutdown();
        cache::clear();
        let dir = profile_dir();
        if dir.exists() {
            let mut last_err = None;
            for attempt in 0..10 {
                match std::fs::remove_dir_all(&dir) {
                    Ok(()) => {
                        last_err = None;
                        break;
                    }
                    Err(e) => {
                        last_err = Some(e);
                        if attempt < 9 {
                            std::thread::sleep(Duration::from_millis(150));
                        }
                    }
                }
            }
            if let Some(e) = last_err {
                return Err(e.into());
            }
        }
        Ok(())
    }

    /// Called periodically from `App::tick()` to suspend (low-memory) or destroy the WebView2 host after idle.
    pub fn tick_idle(&self) {
        let mut suspend_host: Option<Arc<WebViewHost>> = None;
        let mut should_shutdown = false;
        if let Ok(mut g) = self.inner.lock() {
            if g.host.is_some() && !g.sign_in_visible {
                let elapsed = g.last_activity.elapsed();
                let (suspend_after, shutdown_after) = if g.active_key.is_none() {
                    (IDLE_SUSPEND_STOPPED, IDLE_SHUTDOWN_STOPPED)
                } else if g.snap.paused {
                    (IDLE_SUSPEND_PAUSED, IDLE_SHUTDOWN_PAUSED)
                } else {
                    (Duration::MAX, Duration::MAX)
                };
                if !g.keep_ready && elapsed >= shutdown_after {
                    should_shutdown = true;
                } else if !g.suspended && elapsed >= suspend_after {
                    g.suspended = true;
                    suspend_host = g.host.clone();
                }
            }
        }
        if let Some(h) = suspend_host {
            log::debug!("ytmusic: entering low-memory suspended state while idle");
            let _ = h.suspend_low_memory();
        }
        if should_shutdown {
            log::info!("ytmusic: idle timeout reached, shutting down WebView2 host");
            self.shutdown();
        }
    }

    /// Immediately tear down the WebView2 host and release all child processes.
    pub fn shutdown(&self) {
        let taken = self.inner.lock().ok().and_then(|mut g| {
            g.ready = false;
            g.sign_in_visible = false;
            g.active_key = None;
            g.pending_play = None;
            g.snap.key = None;
            g.snap.paused = true;
            g.snap.buffering = false;
            g.snap.is_ad = false;
            g.host.take()
        });
        self.ready_cv.notify_all();
        if let Some(h) = taken {
            h.shutdown();
        }
    }
}

fn pump_host_events(
    rx: Receiver<HostEvent>,
    inner: Arc<Mutex<Inner>>,
    ready_cv: Arc<Condvar>,
    on_wake: Arc<dyn Fn() + Send + Sync>,
    host_weak: std::sync::Weak<WebViewHost>,
) {
    while let Ok(ev) = rx.recv() {
        let mut play_to_dispatch: Option<(Arc<WebViewHost>, PendingPlay, u64)> = None;
        let mut init_vol_to_dispatch: Option<(Arc<WebViewHost>, f32, bool, bool)> = None;
        let mut hide_compositor: Option<Arc<WebViewHost>> = None;

        if let Ok(mut g) = inner.lock() {
            match ev {
                HostEvent::Ready { auth } => {
                    g.ready = true;
                    g.last_activity = Instant::now();
                    if let Some(spawned) = g.host_spawn_at.take() {
                        let click_ms = g.play_clicked_at.map(|t| t.elapsed().as_millis());
                        log::debug!(
                            "ytmusic timing: host ready in {} ms (click_to_ready={:?} ms)",
                            spawned.elapsed().as_millis(),
                            click_ms
                        );
                    }
                    apply_auth(&mut g, &auth);
                    if let (Some(pp), Some(h)) = (g.pending_play.take(), host_weak.upgrade()) {
                        let nonce = g.active_nonce;
                        g.play_dispatched_at = Some(Instant::now());
                        play_to_dispatch = Some((h, pp, nonce));
                    } else if let Some(h) = host_weak.upgrade() {
                        init_vol_to_dispatch = Some((h, g.desired_gain, g.desired_muted, g.normalize));
                    }
                    ready_cv.notify_all();
                }
                HostEvent::CapabilitiesChanged { auth } | HostEvent::AuthChanged { auth } => {
                    apply_auth(&mut g, &auth);
                }
                HostEvent::State(st) => {
                    if apply_host_state(&mut g, &st) {
                        hide_compositor = host_weak.upgrade();
                    }
                }
                HostEvent::TrackEnded { nonce } => {
                    apply_track_ended(&mut g, nonce);
                }
                HostEvent::UnexpectedTrack { actual, expected } => {
                    log::debug!("ytmusic: blocked stray track {actual} (expected {expected})");
                }
                HostEvent::PlaybackError(val) => {
                    let msg = format_playback_error(&val);
                    let key = g.active_key;
                    g.events.push(YtEvent::Error { key, message: msg });
                }
                HostEvent::WindowHiddenByUser => {
                    g.sign_in_visible = false;
                    g.events.push(YtEvent::WindowHidden);
                }
                HostEvent::InitFailed(msg) => {
                    g.ready = false;
                    let key = g.active_key;
                    g.events.push(YtEvent::Error { key, message: friendly_error(&msg) });
                    ready_cv.notify_all();
                }
            }
        }

        if let Some((h, pp, nonce)) = play_to_dispatch {
            let _ = h.set_webview_visible(true);
            let _ = h.fire(json!({
                "cmd": "playTrack",
                "videoId": pp.video_id,
                "startSeconds": pp.start,
                "paused": pp.paused,
                "nonce": nonce,
                "gain": pp.gain,
                "muted": pp.muted,
                "normalize": pp.normalize,
            }));
        }
        if let Some((h, gain, muted, normalize)) = init_vol_to_dispatch {
            let _ = h.fire(json!({
                "cmd": "setVolume",
                "gain": gain,
                "muted": muted,
                "normalize": normalize,
            }));
        }
        if let Some(h) = hide_compositor {
            let _ = h.set_webview_visible(false);
        }
        on_wake();
    }
    ready_cv.notify_all();
}

fn apply_host_state(g: &mut Inner, st: &Value) -> bool {
    if g.active_key.is_none() {
        return false;
    }
    // Reject state snapshots from an earlier play command or a stray YouTube autoplay track
    // so they can never overwrite the current track's position or duration (F-04).
    if let Some(nonce) = st.get("nonce").and_then(Value::as_u64).filter(|&n| n > 0) {
        if nonce != g.active_nonce {
            return false;
        }
    }
    if let (Some(expected), Some(actual)) =
        (g.snap.video_id.as_deref().filter(|s| !s.is_empty()), st.get("videoId").and_then(Value::as_str).filter(|s| !s.is_empty()))
    {
        if actual != expected {
            return false;
        }
    }
    let player_state = st.get("playerState").and_then(Value::as_i64).unwrap_or(-1);
    let is_ad = st.get("isAd").and_then(Value::as_bool).unwrap_or(false);
    let pos = st.get("position").and_then(Value::as_f64).unwrap_or(g.snap.position);
    let dur = st.get("duration").and_then(Value::as_f64).unwrap_or(g.snap.duration);
    if let Some(afmt) = st.get("audioFormat").and_then(Value::as_str) {
        g.snap.audio_format = Some(afmt.to_string());
    }
    g.snap.is_ad = is_ad;
    g.snap.key = g.active_key;
    if !is_ad {
        g.snap.position = pos.max(0.0);
        g.snap_updated_at = Instant::now();
        if dur > 0.0 {
            g.snap.duration = dur;
        }
    }
    g.snap.paused = player_state == 2 || player_state == 5 || player_state == 0;
    g.snap.buffering = player_state == 3 || (player_state == -1 && !g.snap.paused);
    if player_state == 1 {
        g.last_activity = Instant::now();
        if !is_ad && g.first_audio_logged_nonce != g.active_nonce {
            g.first_audio_logged_nonce = g.active_nonce;
            let ready_ms = g.play_dispatched_at.map(|t| t.elapsed().as_millis());
            let click_ms = g.play_clicked_at.map(|t| t.elapsed().as_millis());
            log::debug!(
                "ytmusic timing: first audio for {} (ready_to_audio={:?} ms, click_to_audio={:?} ms)",
                g.snap.video_id.as_deref().unwrap_or("?"),
                ready_ms,
                click_ms
            );
        }
        // Once audio is playing in hidden mode, drop compositor visibility to save RAM/CPU.
        if !g.sign_in_visible && !is_ad && g.hid_compositor_for_nonce != g.active_nonce {
            g.hid_compositor_for_nonce = g.active_nonce;
            return true;
        }
    }
    false
}

fn apply_track_ended(g: &mut Inner, nonce: u64) {
    if let Some(key) = g.active_key {
        if nonce == g.active_nonce || nonce == 0 {
            // Clear active_key so post-end YouTube autoplay events cannot overwrite snap.duration
            // and idle shutdown can reclaim WebView2 after the queue stops.
            g.active_key = None;
            g.snap.paused = true;
            g.snap.buffering = false;
            g.events.push(YtEvent::Finished { key });
        }
    }
}

fn apply_auth(g: &mut Inner, auth: &Value) {
    let logged_in = auth.get("loggedIn").and_then(Value::as_bool).unwrap_or(false);
    let has_sapisid = auth.get("hasSapisid").and_then(Value::as_bool).unwrap_or(false);
    if logged_in != g.snap.logged_in || has_sapisid != g.snap.has_sapisid {
        g.snap.logged_in = logged_in;
        g.snap.has_sapisid = has_sapisid;
        g.events.push(YtEvent::AuthChanged { logged_in, has_sapisid });
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ErrorKind {
    AuthExpired,
    Offline,
    BridgeDrift,
    Unplayable,
    Other,
}

/// Authentication failures in a row (no successful call between) before the account is
/// considered signed out.
const AUTH_FAILS_TO_SIGN_OUT: u8 = 4;

pub(crate) fn classify_error(raw: &str) -> ErrorKind {
    let low = raw.to_ascii_lowercase();
    if low.contains("auth_required")
        || low.contains("login_required")
        || low.contains("http 401")
        || low.contains("http 403")
        || low.contains("sapisid")
        || low.contains("not signed in")
    {
        ErrorKind::AuthExpired
    } else if low.contains("failed to fetch")
        || low.contains("networkerror")
        || low.contains("err_internet_disconnected")
        || low.contains("err_name_not_resolved")
        || low.contains("timed out")
        || low.contains("offline")
    {
        ErrorKind::Offline
    } else if low.contains("ytcfg")
        || low.contains("innertube_unavailable")
        || low.contains("no_player")
        || low.contains("bridge")
        || low.contains("markup")
    {
        ErrorKind::BridgeDrift
    } else if low.contains("unplayable") || low.contains("player_error") || low.contains("playability") {
        ErrorKind::Unplayable
    } else {
        ErrorKind::Other
    }
}

pub(crate) fn friendly_error(raw: &str) -> String {
    match classify_error(raw) {
        ErrorKind::AuthExpired => crate::i18n::t("ytmusic.auth_expired").to_string(),
        ErrorKind::Offline => crate::i18n::t("ytmusic.error_offline").to_string(),
        ErrorKind::BridgeDrift => crate::i18n::t("ytmusic.error_bridge").to_string(),
        ErrorKind::Unplayable => crate::i18n::t("ytmusic.error_unplayable").to_string(),
        ErrorKind::Other => raw.to_string(),
    }
}

pub(crate) fn format_playback_error(val: &Value) -> String {
    let code = val.pointer("/error/code").and_then(Value::as_str).unwrap_or("");
    let raw = val.pointer("/error/message").and_then(Value::as_str).unwrap_or("");
    match code {
        "PLAYABILITY_LOGIN_REQUIRED" => crate::i18n::t("ytmusic.error_login_required").to_string(),
        "PLAYABILITY_UNPLAYABLE" | "PLAYABILITY_ERROR" | "PLAYER_ERROR" => crate::i18n::t("ytmusic.error_unplayable").to_string(),
        "NO_PLAYER" | "BRIDGE_UNAVAILABLE" => crate::i18n::t("ytmusic.error_bridge").to_string(),
        _ if !raw.is_empty() => friendly_error(raw),
        _ => crate::i18n::t("ytmusic.error_unplayable").to_string(),
    }
}

/// Decide whether a hidden-mode image/font request may be short-circuited with
/// HTTP 204 to save RAM. Explicitly allows only YouTube Music / media artwork
/// hosts and NEVER touches Google sign-in domains (`accounts.google.com`,
/// `*.google.com`, `*.gstatic.com`, `accounts.youtube.com`).
pub(crate) fn should_block_hidden_uri(uri: &str) -> bool {
    let rest = uri.strip_prefix("https://").or_else(|| uri.strip_prefix("http://")).unwrap_or(uri);
    let host = rest.split(['/', ':', '?', '#']).next().unwrap_or("").to_ascii_lowercase();
    if host.is_empty()
        || host == "accounts.google.com"
        || host == "accounts.youtube.com"
        || host.ends_with(".google.com")
        || host == "google.com"
        || host.ends_with(".gstatic.com")
        || host == "gstatic.com"
        || host.ends_with(".googleapis.com")
    {
        return false;
    }
    host == "music.youtube.com"
        || host == "lh3.googleusercontent.com"
        || host.ends_with(".ytimg.com")
        || host == "ytimg.com"
        || host.ends_with(".ggpht.com")
        || host == "ggpht.com"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn yt_music_starts_idle_with_zero_cost() {
        let yt = YtMusic::new(|| {});
        assert!(!yt.is_running());
        assert_eq!(yt.snapshot().key, None);
        assert!(yt.take_events().is_empty());
        // Calling tick_idle/stop/shutdown when never started is a clean no-op.
        yt.tick_idle();
        yt.stop();
        yt.shutdown();
        assert!(!yt.is_running());
    }

    #[test]
    fn yt_snapshot_maps_to_audio_snapshot_non_exclusive() {
        let ys = YtSnapshot {
            key: Some(42),
            video_id: Some("IluRBvnYMoY".into()),
            position: 12.5,
            duration: 283.0,
            paused: false,
            buffering: false,
            is_ad: false,
            audio_format: Some("251".into()),
            logged_in: false,
            has_sapisid: false,
        };
        let snap = ys.to_audio_snapshot();
        assert_eq!(snap.key, Some(42));
        assert_eq!(snap.position, 12.5);
        assert_eq!(snap.duration, 283.0);
        assert!(!snap.paused && !snap.buffering);
        assert_eq!(snap.output_rate, 0);
        #[cfg(feature = "ui-iced")]
        assert!(!snap.output_exclusive);
    }

    #[test]
    fn ad_state_blocks_seek_and_preserves_position() {
        let yt = YtMusic::new(|| {});
        {
            let mut g = yt.inner.lock().unwrap();
            g.snap.position = 42.0;
            g.snap.is_ad = true;
        }
        yt.seek(120.0);
        assert_eq!(yt.snapshot().position, 42.0, "seek must be ignored while an ad is playing");
        {
            let mut g = yt.inner.lock().unwrap();
            g.snap.is_ad = false;
        }
        yt.seek(120.0);
        assert_eq!(yt.snapshot().position, 120.0);
    }

    #[test]
    fn error_classifier_handles_auth_offline_drift_and_unplayable() {
        assert_eq!(classify_error("AUTH_REQUIRED: missing SAPISID"), ErrorKind::AuthExpired);
        assert_eq!(classify_error("HTTP 401 Unauthorized"), ErrorKind::AuthExpired);
        assert_eq!(classify_error("TypeError: Failed to fetch"), ErrorKind::Offline);
        assert_eq!(classify_error("WebView2 bridge timed out"), ErrorKind::Offline);
        assert_eq!(classify_error("INNERTUBE_UNAVAILABLE: missing ytcfg"), ErrorKind::BridgeDrift);
        assert_eq!(classify_error("PLAYER_ERROR: 150"), ErrorKind::Unplayable);

        let login = format_playback_error(&json!({ "error": { "code": "PLAYABILITY_LOGIN_REQUIRED", "message": "Sign in" } }));
        assert!(!login.is_empty());
        let drift = format_playback_error(&json!({ "error": { "code": "NO_PLAYER", "message": "missing" } }));
        assert!(!drift.is_empty());
        let malformed = format_playback_error(&json!({ "unexpected": 123 }));
        assert!(!malformed.is_empty());
    }

    /// Live hardware gate test: Local (WASAPI exclusive) -> YT Music -> Local (WASAPI exclusive) -> YT Music -> Destroy.
    #[test]
    #[ignore = "requires live audio device, WebView2 runtime, and network"]
    fn mixed_queue_exclusive_handoff_live() {
        let dir = tempfile::tempdir().unwrap();
        let wav_path = dir.path().join("silence.wav");
        // Write a 3-second 48 kHz 16-bit stereo silent WAV file for Abyss's real audio engine.
        {
            let samples = 48_000u32 * 3 * 2;
            let data_bytes = samples * 2;
            let mut buf = Vec::with_capacity(44 + data_bytes as usize);
            buf.extend_from_slice(b"RIFF");
            buf.extend_from_slice(&(36 + data_bytes).to_le_bytes());
            buf.extend_from_slice(b"WAVEfmt ");
            buf.extend_from_slice(&16u32.to_le_bytes());
            buf.extend_from_slice(&1u16.to_le_bytes()); // PCM
            buf.extend_from_slice(&2u16.to_le_bytes()); // stereo
            buf.extend_from_slice(&48_000u32.to_le_bytes());
            buf.extend_from_slice(&(48_000u32 * 4).to_le_bytes());
            buf.extend_from_slice(&4u16.to_le_bytes());
            buf.extend_from_slice(&16u16.to_le_bytes());
            buf.extend_from_slice(b"data");
            buf.extend_from_slice(&data_bytes.to_le_bytes());
            buf.resize(44 + data_bytes as usize, 0);
            std::fs::write(&wav_path, buf).unwrap();
        }

        let prefs = audio::OutputPrefs { device: None, exclusive: true, force_volume: false, normalize: false };
        let (player, _ev) = audio::Player::new(reqwest::blocking::Client::new(), 0.2, prefs);
        let yt = YtMusic::new(|| {});

        // 1) Local in WASAPI exclusive
        player.send(audio::Cmd::Play { key: 1, source: audio::Source::Local(wav_path.clone()), start: 0.0, paused: false });
        let t0 = Instant::now();
        while t0.elapsed() < Duration::from_secs(5) && !player.snapshot().output_exclusive {
            std::thread::sleep(Duration::from_millis(40));
        }
        let s1 = player.snapshot();
        println!("Step 1 (Local): exclusive={} output={:?}", s1.output_exclusive, s1.output);
        assert!(s1.output_exclusive, "Local should acquire WASAPI exclusive");

        // 2) Hand-off Local -> YT Music
        let (ack_tx, ack_rx) = std::sync::mpsc::channel();
        player.send(audio::Cmd::ReleaseOutput { ack: Some(ack_tx) });
        ack_rx.recv_timeout(Duration::from_secs(2)).expect("ReleaseOutput ack");
        assert!(!player.snapshot().output_exclusive);
        yt.play_track(2, "IluRBvnYMoY".into(), 0.0, false, 0.2, false).expect("play YT track 1");
        let t1 = Instant::now();
        while t1.elapsed() < Duration::from_secs(25) {
            let ys = yt.snapshot();
            if !ys.paused && !ys.buffering && !ys.is_ad && ys.position > 0.5 {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        let y1 = yt.snapshot();
        println!("Step 2 (YT 1): pos={:.2}s dur={:.1}s paused={} ad={}", y1.position, y1.duration, y1.paused, y1.is_ad);
        assert!(!y1.paused && y1.position > 0.2, "YT track 1 should play after exclusive release");

        // 3) Hand-off YT Music -> Local (WASAPI exclusive re-acquire)
        yt.stop();
        player.send(audio::Cmd::Play { key: 3, source: audio::Source::Local(wav_path.clone()), start: 0.0, paused: false });
        let t2 = Instant::now();
        while t2.elapsed() < Duration::from_secs(5) && !player.snapshot().output_exclusive {
            std::thread::sleep(Duration::from_millis(40));
        }
        let s3 = player.snapshot();
        println!("Step 3 (Local retake): exclusive={} output={:?} elapsed={}ms", s3.output_exclusive, s3.output, t2.elapsed().as_millis());
        assert!(s3.output_exclusive, "Local should re-acquire WASAPI exclusive after YT stop");

        // 4) Hand-off Local -> YT Music track 2
        let (ack_tx2, ack_rx2) = std::sync::mpsc::channel();
        player.send(audio::Cmd::ReleaseOutput { ack: Some(ack_tx2) });
        ack_rx2.recv_timeout(Duration::from_secs(2)).expect("ReleaseOutput ack 2");
        yt.play_track(4, "ajGKWk0auOc".into(), 0.0, false, 0.2, false).expect("play YT track 2");
        let t3 = Instant::now();
        while t3.elapsed() < Duration::from_secs(20) {
            let ys = yt.snapshot();
            if ys.key == Some(4) && !ys.paused && !ys.buffering && !ys.is_ad && ys.position > 0.5 {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        let y2 = yt.snapshot();
        println!("Step 4 (YT 2): pos={:.2}s dur={:.1}s paused={}", y2.position, y2.duration, y2.paused);
        assert!(!y2.paused && y2.position > 0.2, "YT track 2 should play cleanly");

        // 5) Clean shutdown
        yt.shutdown();
        assert!(!yt.is_running());
    }

    #[test]
    fn bridge_volume_guard_invariants() {
        let js = include_str!("bridge.js");
        assert!(js.contains("Object.defineProperty(HTMLMediaElement.prototype, \"volume\""));
        assert!(js.contains("Object.defineProperty(HTMLMediaElement.prototype, \"muted\""));
        assert!(js.contains("new MutationObserver"));
        for ev in ["\"loadstart\"", "\"emptied\"", "\"loadedmetadata\"", "\"canplay\"", "\"playing\""] {
            assert!(js.contains(ev), "bridge.js must guard media event {ev}");
        }
        // Regression check: p.setVolume(100) must run WITHOUT applyingVolume=true so the
        // prototype guard intercepts YouTube's internal 1.0 write synchronously.
        let apply_idx = js.find("function applyDesiredVolume()").expect("applyDesiredVolume");
        let apply_body = &js[apply_idx..apply_idx + 1200];
        assert!(!apply_body.contains("applyingVolume = true;"), "applyDesiredVolume must delegate native writes to enforceElementVolume");
    }

    #[test]
    fn keep_ready_and_playback_starting_state_work_without_spawning_webview() {
        let yt = YtMusic::new(|| {});
        assert!(!yt.is_running());
        assert!(!yt.is_playback_starting());
        yt.set_keep_ready(true);
        assert!(yt.inner.lock().unwrap().keep_ready);
        assert!(!yt.is_running(), "setting keep_ready must never spawn WebView2 eagerly");
        yt.set_keep_ready(false);
        assert!(!yt.inner.lock().unwrap().keep_ready);
    }

    #[test]
    #[ignore = "live volume spike & baseline latency measurement on isolated temp profile"]
    fn live_probe_volume_spikes() {
        let tmp = tempfile::tempdir().expect("tempdir");
        std::env::set_var("ABYSS_CACHE_DIR", tmp.path());

        let yt = YtMusic::new(|| {});
        let slider = 0.25_f32; // gain = 0.015625
        let expected_gain = crate::audio::gain_for(slider);
        let t_cold = Instant::now();
        yt.warm_up();
        yt.enable_vol_log(true).expect("enable_vol_log");
        yt.play_track(1, "IluRBvnYMoY".into(), 0.0, false, slider, false).expect("play 1");
        while t_cold.elapsed() < Duration::from_secs(25) {
            let s = yt.snapshot();
            if !s.paused && !s.buffering && !s.is_ad && s.position > 0.3 {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let cold_ttfs_ms = t_cold.elapsed().as_millis();
        println!("COLD_TTFS_MS={cold_ttfs_ms} expected_gain={expected_gain:.6}");

        // Let playback run, seek, toggle normalize, adjust volume, and switch tracks.
        std::thread::sleep(Duration::from_millis(1500));
        yt.seek(35.0);
        std::thread::sleep(Duration::from_millis(1200));
        yt.set_normalize(false);
        std::thread::sleep(Duration::from_millis(600));
        yt.set_normalize(true);
        std::thread::sleep(Duration::from_millis(600));
        yt.set_volume(0.15, false);
        std::thread::sleep(Duration::from_millis(600));

        // Warm track switch timing.
        let t_warm = Instant::now();
        yt.play_track(2, "ajGKWk0auOc".into(), 0.0, false, 0.20, false).expect("play 2");
        while t_warm.elapsed() < Duration::from_secs(20) {
            let s = yt.snapshot();
            if s.key == Some(2) && !s.paused && !s.buffering && !s.is_ad && s.position > 0.3 {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let warm_ttfs_ms = t_warm.elapsed().as_millis();
        println!("WARM_TTFS_MS={warm_ttfs_ms}");
        std::thread::sleep(Duration::from_millis(1500));

        // Measure parallel search, uncached vs cached album page, and 4-wide batched album shapes (Job 2 after).
        let t_sr = Instant::now();
        let sr = crate::ytmusic::api::search(&yt, "Daft Punk Random Access Memories");
        println!("PARALLEL_SEARCH_MS={} ok={}", t_sr.elapsed().as_millis(), sr.is_ok());
        if let Ok(sr) = sr {
            if let Some(bid) = sr.albums.first().and_then(|a| a.source_id.as_deref()) {
                let t_al = Instant::now();
                let al = crate::ytmusic::api::album_and_cache(&yt, bid, "anon", false);
                println!("ALBUM_UNCACHED_MS={} ok={}", t_al.elapsed().as_millis(), al.is_ok());
                let t_cached = Instant::now();
                let hit = crate::ytmusic::cache::get::<(crate::tidal::Album, Vec<crate::tidal::Track>)>("anon", "album", bid);
                println!(
                    "ALBUM_CACHED_US={} hit={}",
                    t_cached.elapsed().as_micros(),
                    matches!(hit, crate::ytmusic::cache::CacheHit::Fresh(_))
                );
            }
            let batch_items: Vec<(u64, String)> =
                sr.albums.iter().skip(1).take(4).filter_map(|a| a.source_id.clone().map(|b| (a.id, b))).collect();
            if !batch_items.is_empty() {
                let t_seq = Instant::now();
                let batch_res = crate::ytmusic::api::album_shapes_batch(&yt, &batch_items, "anon", false);
                println!(
                    "SHAPES_BATCH_4_MS={} count={} ok={}",
                    t_seq.elapsed().as_millis(),
                    batch_items.len(),
                    batch_res.iter().filter(|(_, s)| s.is_some()).count()
                );
            }
        }

        let vlog = yt.raw_vol_log().expect("raw_vol_log");
        println!("=== VOL_LOG ===");
        let mut spikes = 0usize;
        if let Some(arr) = vlog.get("log").and_then(Value::as_array) {
            for e in arr {
                let nv = e.get("newVol").and_then(Value::as_f64).unwrap_or(0.0);
                let nm = e.get("newMuted").and_then(Value::as_bool).unwrap_or(false);
                let who = e.get("who").and_then(Value::as_str).unwrap_or("");
                let spike = !nm && nv > 0.05 && who != "evt:volumechange";
                if spike {
                    spikes += 1;
                }
                println!("  {} {}", if spike { "[SPIKE!]" } else { "        " }, e);
            }
        }
        println!("TOTAL_SPIKES={spikes}");
        assert_eq!(spikes, 0, "no unmuted volume write may spike above Abyss's target");
        yt.shutdown();
    }

    #[test]
    fn stray_track_and_post_end_state_cannot_overwrite_duration() {
        let mut g = Inner {
            active_key: Some(42),
            active_nonce: 7,
            snap: YtSnapshot { key: Some(42), video_id: Some("vidAngreifer".into()), ..Default::default() },
            ..Default::default()
        };

        // Legitimate playing update for Angreifer (7:06 = 426 s).
        apply_host_state(
            &mut g,
            &json!({
                "playerState": 1,
                "videoId": "vidAngreifer",
                "nonce": 7,
                "position": 420.0,
                "duration": 426.0,
                "isAd": false
            }),
        );
        assert_eq!(g.snap.duration, 426.0);
        assert_eq!(g.snap.position, 420.0);

        // Mid-playback stray videoId (different track) is rejected.
        apply_host_state(
            &mut g,
            &json!({
                "playerState": 1,
                "videoId": "vidStray335",
                "nonce": 7,
                "position": 0.0,
                "duration": 215.0,
                "isAd": false
            }),
        );
        assert_eq!(g.snap.duration, 426.0);
        assert_eq!(g.snap.position, 420.0);

        // Stale nonce from an earlier track is rejected.
        apply_host_state(
            &mut g,
            &json!({
                "playerState": 1,
                "videoId": "vidAngreifer",
                "nonce": 6,
                "position": 0.0,
                "duration": 215.0,
                "isAd": false
            }),
        );
        assert_eq!(g.snap.duration, 426.0);

        // Track ends (last track in queue); subsequent YouTube autoplay state (0:00 / 3:35) is ignored.
        apply_track_ended(&mut g, 7);
        assert!(g.active_key.is_none());
        assert_eq!(g.events.len(), 1);
        apply_host_state(
            &mut g,
            &json!({
                "playerState": 1,
                "videoId": "vidStray335",
                "nonce": 7,
                "position": 0.0,
                "duration": 215.0,
                "isAd": false
            }),
        );
        assert_eq!(g.snap.duration, 426.0, "ended track duration must not be replaced by a stray autoplay track");
    }

    #[test]
    fn hidden_asset_blocker_never_touches_google_sign_in_domains() {
        assert!(!should_block_hidden_uri("https://accounts.google.com/v3/signin/identifier"));
        assert!(!should_block_hidden_uri("https://accounts.google.com/ServiceLogin"));
        assert!(!should_block_hidden_uri("https://ssl.gstatic.com/accounts/static/_/ss/main.css"));
        assert!(!should_block_hidden_uri("https://fonts.gstatic.com/s/roboto/v30/font.woff2"));
        assert!(!should_block_hidden_uri("https://accounts.youtube.com/RotateCookiesPage"));
        assert!(should_block_hidden_uri("https://lh3.googleusercontent.com/cover-art=w544-h544"));
        assert!(should_block_hidden_uri("https://i.ytimg.com/vi/abc12345678/hqdefault.jpg"));
        assert!(should_block_hidden_uri("https://yt3.ggpht.com/avatar=s176"));
        assert!(should_block_hidden_uri("https://music.youtube.com/img/favicon.png"));
    }

    #[test]
    fn bridge_script_guards_against_non_ytm_hosts_and_iframes() {
        let js = include_str!("bridge.js");
        let guard_pos = js.find("window.location.hostname !== \"music.youtube.com\"").expect("hostname guard");
        let top_pos = js.find("window.top !== window").expect("top-frame guard");
        let proto_pos = js.find("HTMLMediaElement.prototype").expect("prototype guard");
        assert!(top_pos < proto_pos && guard_pos < proto_pos, "origin/top-frame guard must execute before touching any prototype");
    }

    #[test]
    #[ignore = "requires an isolated profile (ABYSS_CONFIG_DIR, ABYSS_CACHE_DIR)"]
    fn reset_sign_in_clears_isolated_profile_directory() {
        assert!(std::env::var_os("ABYSS_CACHE_DIR").is_some(), "must run with isolated ABYSS_CACHE_DIR");
        let yt = YtMusic::new(|| {});
        let dir = profile_dir();
        std::fs::create_dir_all(&dir).unwrap();
        let sentinel = dir.join("stale-cookie-sentinel.txt");
        std::fs::write(&sentinel, b"old-session").unwrap();
        assert!(sentinel.exists());

        yt.clear_data().expect("clear_data removes isolated profile");
        assert!(!sentinel.exists(), "sentinel file must be deleted on reset");
        assert!(!dir.exists(), "profile directory must be removed on reset");
    }
}
