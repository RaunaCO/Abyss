# YouTube Music (optional source)

Abyss supports YouTube Music as an **optional, off-by-default** source, equal to TIDAL and local files.
Abyss remains a 100% native Iced/wgpu application (no Electron); YouTube Music runs in a hidden, on-demand Microsoft Edge WebView2 session that is created only when you use a YouTube Music feature and destroyed automatically after idle.

> **Unofficial integration warning:** YouTube Music support uses an embedded web session and undocumented InnerTube web endpoints. It is not affiliated with or approved by Google/YouTube and may breach YouTube's Terms of Service. **Use a secondary Google account** if you choose to sign in, and use it at your own risk. See [LEGAL.md](LEGAL.md) (R9).

## Architecture

| File | Responsibility |
| --- | --- |
| `src/ytmusic/webview_win.rs` | Dedicated STA thread hosting Win32 + WebView2 COM (`webview2-com 0.33`, `windows 0.58`). **All `unsafe` COM/Win32 code is isolated in this single module** behind a safe handle API. |
| `src/ytmusic/webview_stub.rs` | Safe no-op stub for non-Windows targets. |
| `src/ytmusic/bridge.js` | Versioned (`v: 1`) JS bridge injected at document start on `music.youtube.com`: drives `movie_player` playback, suppresses YT autoplay/stray tracks, detects ads, and exposes an authenticated InnerTube `fetch()` proxy (`SAPISIDHASH`). |
| `src/ytmusic/mod.rs` | Thread-safe `YtMusic` manager: lazy on-demand startup, idle suspend and auto-destroy, state snapshot mapped to `audio::Snapshot`, structured error classification (auth expired, offline, unplayable, markup drift). |
| `src/ytmusic/api.rs` | Typed InnerTube API layer: parallel Search (Top result, Songs, Videos, Albums, Artists, Featured & Community Playlists), Album, Artist, Playlist, Track Radio (`next` / `RDAMVM`), Library (Songs/Likes, Albums, Artists, Playlists with continuation pagination & incremental stop), track likes (`like/like`, `like/removelike`), separate library membership (`feedback` tokens), album save & artist follow, and full playlist CRUD (`playlist/create`, `browse/edit_playlist` add/remove/rename, `playlist/delete`, save others' playlists). |
| `src/ytmusic/cache.rs` | Per-account DPAPI-encrypted stale-while-revalidate disk cache (`ytm-cache/`) for album, artist, and playlist pages plus library snapshots, with targeted invalidation on mutations. |
| `src/mixed_playlists.rs` | Abyss-owned mixed playlists persisted atomically to `%APPDATA%\abyss\mixed-playlists.json`, holding TIDAL, local, and YouTube Music tracks with per-track source metadata. |

## Session lifecycle & zero-cost idle

- **Off by default** (`ytmusic_enabled = false`): WebView2 is never initialized and spawns zero processes.
- **Enabled but unused**: WebView2 is still not initialized until you search, open a YT page, sync your YT library, or play a YT track (`0` WebView2 processes).
- **While playing**: WebView2 compositor visibility stays active during track load so playback transitions cleanly out of buffering, then switches to `SetIsVisible(false)` once audio is playing to reduce resource usage; non-essential visual assets (images/fonts/CSS) are blocked in hidden playback mode.
- **Media keys (SMTC)**: Chromium's built-in hardware media-key & MediaSession hooks are disabled via `--disable-features=CalculateNativeWinOcclusion,HardwareMediaKeyHandling,MediaSessionService` so Abyss owns Windows SMTC and media keys exclusively.
- **Suspend, then destroy**: after 15 s stopped or 45 s paused the WebView2 is put in low-memory suspension; after 60 s stopped or 180 s paused (or at once when YouTube Music is disabled, signed out or cleared) it is shut down and all its `msedgewebview2.exe` processes exit.
- **Keep YouTube Music ready** (Settings > Accounts, off by default): keep it suspended instead of destroying it, so the next track starts faster, at the cost of memory.

## Audio, volume & WASAPI exclusive hand-off

- YouTube Music audio plays through WebView2 / Windows shared-mode audio (typically ~128–256 kbps Opus/AAC as served by YouTube Music). It does **not** pass through Abyss's Rust WASAPI exclusive engine or parametric equalizer.
- **Volume curve & normalization**:
  - YouTube Music's `#movie_player.setVolume()` clamps values below `5` to `5` (preventing silence at low slider positions) and quantizes to integer percentages. To match Abyss's cubic slider (`audio::gain_for(v) = v³`), `bridge.js` keeps `#movie_player` at `100` and drives the HTML5 `<video>.volume` directly as a continuous floating-point gain from `0.00000` (muted at `0%`) to `1.00000`, re-asserting it across track loads and state transitions.
  - **Normalization (`normalize`)**: when Settings > Audio > Normalization is **off**, `<video>.volume` equals `gain_for(v)` exactly (`error < 0.00001`). When **on**, `bridge.js` applies YouTube's reported positive `loudnessDb` attenuation (`10^(-loudnessDb / 20)`). Note two browser-engine limits that cannot match TIDAL/local bit-for-bit: YouTube's `loudnessDb` is referenced to **-14 LUFS** (and attenuates loud tracks only, never boosting quiet tracks), whereas Abyss's ReplayGain for TIDAL/local targets **-18 LUFS** (roughly a 4 dB reference difference when normalization is on); and WASAPI exclusive **"Force 100% volume"** (`force_volume`) does not apply to WebView2 shared-mode playback.
- **Automatic hand-off**:
  - **TIDAL/Local (WASAPI exclusive) -> YouTube Music**: Abyss sends `Cmd::ReleaseOutput` to the audio engine and waits for acknowledgement so the exclusive WASAPI device handle is closed before WebView2 starts playback.
  - **YouTube Music -> TIDAL/Local (WASAPI exclusive)**: Abyss stops WebView2 first, and `output::open_exclusive()` performs a bounded retry (`5 × 75 ms`) on `AUDCLNT_E_DEVICE_IN_USE` while Windows releases the shared session. Measured exclusive retake time: **~40 ms**.

## Privacy & local data

- Persistent WebView2 profile folder: `%LOCALAPPDATA%\abyss\ytm-webview\` (or under `ABYSS_CACHE_DIR` / portable `data\cache\`).
- Abyss **never** asks for, reads, or stores your Google password — sign-in happens directly inside the official Google/YouTube Music web page in the WebView2 window.
- **Settings > Accounts > YouTube Music** lets you enable/disable the integration, sign in, sync your library, sign out (clears WebView2 cookies and shuts down WebView2), or **Clear data** (shuts down WebView2 and deletes `%LOCALAPPDATA%\abyss\ytm-webview\`).
- No telemetry is sent. No YouTube Music audio is cached or written to disk by Abyss.

## Measured resource usage

Measured on Windows 11 x64 (`Abyss.exe` release build, isolated config/cache):

| State | Abyss threads CPU (of 1 core) | RAM (Private) | WebView2 processes |
| --- | --- | --- | --- |
| YT disabled (idle, settled) | `0.26%–1.30%` (UI: `0.2 frames/s`, `0.03 ms` draw) | ~165–172 MB | `0` |
| YT enabled, unused (idle, settled) | `0.26%` (UI: `0.2 frames/s`, `0.03 ms` draw) | ~159 MB | `0` |
| YT playing (Mode E, hidden compositor) | `3.65%` (WebView2 tree) | ~646 MB (WebView2 tree) | Active only while used |
| After WebView2 destroy (`9 ms`) | `0.00%` (WebView2) | `0 MB` (WebView2) | `0` |

*(Cold start to ready: ~1.14 s; warm track start: ~422 ms; play/pause/seek control latency: 13–47 ms.)*

## Feature parity

### Covered in Abyss (through `src/providers/ytmusic.rs`)
- **Search:** Top result card, Songs (official audio preferred), **Videos** (music videos, live performances, covers — marked with a subtle `Video` badge, played as audio through the hidden WebView2 path without fabricating bogus albums/artists), Albums, Artists (automatically joined with TIDAL/local twins through `src/identity.rs`), and Featured/Community Playlists.
- **Playback & Radio:** Play, pause, seek, continuous cubic volume (with prototype-level anti-spike guard), queue, Windows media keys (SMTC), Discord Rich Presence, Last.fm scrobbling, synced lyrics, and **Start radio** (`next` / `RDAMVM<videoId>`).
- **Profiles:** public playlists of a channel, opened from a playlist's author or a pasted link.
- **Library management:** Distinct handling of YouTube Music's three collection concepts plus Abyss's local overlay:
  - **Likes** (`like/like` & `like/removelike` — heart icon / "Remove like")
  - **Library membership** (`feedback` endpoint via `feedbackTokens` — "Add to library" / "Remove from library", or "Remove album from library" when a track is only in the library because its album is saved)
  - **Saved albums & followed artists** (add/remove albums and follow/unfollow artists directly from pages, menus, and the player bar)
  - **Save to Abyss & metadata overlay (core feature, all providers):** because YouTube Music does not let you add video-only uploads to your library or edit their metadata, Abyss lets you save any track locally (`saved-tracks.json`), edit its title/artist/album/album artist/track#/disc#/year/cover (`metadata-overrides.json`) with a non-silent **Clean title** preview helper and **Reset**, and group 2+ saved tracks (or multi-selected tracks via **Make album…**) into virtual albums that participate in cross-source merging while playback keeps using the original source id.
- **Playlists:** Create YouTube Music playlists, add YT tracks/albums to existing YT playlists (listed alongside TIDAL and Abyss mixed playlists), remove individual items (`setVideoId`), rename/edit description, delete owned playlists, and save/remove other users' playlists to your library.

### Intentionally out of scope
- **User uploads (Music Locker):** requires separate `FEmusic_library_privately_owned_*` endpoints and upload-management flows; Abyss already has a native, bit-perfect local files library (`src/local.rs`) with tag editing and WASAPI exclusive playback.
- **Podcasts & episodes:** Abyss is a music player; podcast/episode renderers are filtered out of search and library views to keep music queues and cross-source merging clean.
- **Explore moods / charts / personalized home shelves ("Listen again"):** Abyss's Home/Discover views are designed around TIDAL editorial rows and local listening stats (`Replay`); duplicating YouTube Music's algorithmic home feed would create a fragmented "two apps in one" experience.
- **Video playback UI & playlist drag-reordering on remote YT playlists:** WebView2 stays hidden for audio-only playback to stay within Abyss's CPU/GPU budget; mixed playlists support local drag-to-reorder, while remote YT playlist reordering is deferred until needed.

## Limitations

- Requires **Microsoft Edge WebView2 Runtime** (preinstalled on Windows 11 and most Windows 10 systems; Settings shows a direct download link if missing).
- Audio quality is limited to YouTube Music's web streams (~128–256 kbps Opus/AAC, shared-mode Windows audio); Abyss's EQ and ReplayGain do not process YouTube Music audio.
- Free (non-Premium) YouTube Music accounts may hear ads. During an ad, Abyss displays an `Ad` badge, disables seeking, and prevents false track-end skips.
- Because `music.youtube.com` is an undocumented web surface, Google layout or InnerTube changes can break playback or parsing; the bridge fails soft with a clear error message and never crashes Abyss.
