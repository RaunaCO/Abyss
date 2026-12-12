# Architecture

Abyss is a single native Rust binary (`src/main.rs`) built around a **multi-source core**: the audio engine, queue, unified Library, cross-source identity merge, mixed playlists, and Iced 0.14 + wgpu UI belong to the core, while each music source (**TIDAL**, **YouTube Music**, **Local files**) plugs in through `src/providers/`.

The UI runs on a single UI thread (`src/iced_ui/`). Network calls, disk caches, decoding, scrobbling, Discord IPC, and the optional on-demand YouTube Music WebView2 host run on background threads.

```mermaid
flowchart LR
    subgraph UI["UI thread (Iced 0.14 / wgpu)"]
        APP["App<br/>src/iced_ui/mod.rs"]
        PAGES["pages / library / menus / playback<br/>now_playing / player_bar / settings"]
        IMG["images.rs<br/>cover cache & palette"]
    end
    subgraph CORE["Multi-source Core"]
        REG["ProviderRegistry<br/>src/providers/mod.rs"]
        ID["Cross-source identity & merge<br/>src/identity.rs"]
        MPL["Mixed playlists & stores<br/>mixed_playlists / queue_store / history / ratings"]
    end
    subgraph PROV["Source Integrations (Providers)"]
        TP["TidalProvider<br/>src/tidal/"]
        YP["YtMusicProvider<br/>src/ytmusic/"]
        LP["LocalProvider<br/>src/local.rs"]
    end
    subgraph PLAY["Playback Backends"]
        E["Audio Engine<br/>audio/mod.rs + stream + decode + dsp"]
        O["Output<br/>cpal / WASAPI exclusive"]
        WV["Optional hidden WebView2<br/>ytmusic/webview_win.rs + bridge.js"]
    end
    subgraph BG["Auxiliary Workers"]
        LYR["Lyrics providers<br/>LRCLIB / TIDAL / NetEase / lyrics.ovh"]
        DIS["Discord IPC & Last.fm scrobbler"]
    end

    APP --> PAGES
    APP --> REG
    APP --> ID
    APP --> MPL
    REG --> TP --> API[(api.tidal.com)]
    REG --> YP --> YTM[(music.youtube.com<br/>InnerTube + SWR cache)]
    REG --> LP --> FS[(Local folders)]
    APP -- "PlaybackPlan::Engine / ResolveStream" --> E --> O
    APP -- "PlaybackPlan::ExternalYt<br/>(releases WASAPI exclusive)" --> WV
    APP --> LYR
    APP --> DIS
    IMG --> ART[(Cover art CDN / disk cache)]
```

## Modules

### Multi-source core
- `src/providers/`: unified source abstraction and registry.
  - `mod.rs`: `Provider` trait (`source`, `id`, `display_name`, `filter_label`, `badge_label`, `is_enabled`, `is_signed_in`, `capabilities`, `playback_plan`, share URLs, content fetchers, favorite/follow mutations, separate library track membership `set_library_track`, `track_radio`, and full remote playlist CRUD: `create_playlist`, `edit_playlist`, `delete_playlist`, `add_tracks_to_playlist`, `remove_track_from_playlist`, `set_saved_playlist`), `Capabilities` (including `local_overlay`, enabled for every provider), `PlaybackPlan` (`Engine`, `ResolveStream`, `ExternalYt`), and `ProviderRegistry` (including `for_playlist_uuid`). Adding a new source is one submodule + one entry in `ProviderRegistry::new` + i18n strings.
  - `tidal.rs`, `ytmusic.rs`, `local.rs`: concrete `Provider` implementations delegating to `src/tidal/`, `src/ytmusic/`, and `src/local.rs`.
- `src/identity.rs`: provider-agnostic cross-source merge engine.
  - Normalizes artist names (`key()`), rejects generic names (`is_generic()`), groups artists/albums/tracks across sources without touching remote accounts or local tags, orders groups by global `source_priority` and per-track user choices (`Links.preferred_tracks`), applies Abyss's local metadata overlay (`apply_overrides`, `apply_album_overrides`), and persists manual rules (`artist-links.json`), discovered twins (`artist-twins.json`), and album shapes (`album-shapes.json`).
- `src/overlay.rs`: core provider-agnostic metadata overlay (`saved-tracks.json`, `metadata-overrides.json` for both per-track and per-album overrides, and `custom-artists.json`, all with atomic writes and `.bad` backup recovery on corrupt JSON), smart `clean_title` helper, `build_virtual_albums` (`VIRTUAL_ALBUM_BIT`, including registered empty virtual albums and bulk edit with rename-merge guard), `build_custom_artists` (`VIRTUAL_ARTIST_BIT`, deriving custom artist pages with aliases, Albums + Tracks without album shelves, and full participation in `identity::merge_artists` / merged "In Abyss" shelves), and `resolve_artist_target` (prioritizing custom overridden artists for "View artist" while preserving "View original artist").
- `src/mixed_playlists.rs`, `src/queue_store.rs`, `src/recents.rs`, `src/history.rs`, `src/ratings.rs`: source-aware local JSON/SQLite stores that preserve `Source` + `source_id` across restarts.
- `src/config.rs`, `src/secure.rs`, `src/storage.rs`: atomic settings persistence, Windows DPAPI secret encryption (`AYD1` / token protection), and single-instance / autostart helpers (`single_instance.rs`, `autostart.rs`, `updates.rs`, `export.rs`).

### Source integrations
- `src/tidal/`: TIDAL client and core domain models (`models.rs`: `Source`, `ItemId`, `Track`, optional `TrackSourceMeta` for provider-native action tokens/video flag, `Album`, `Artist`, `ArtistPage`, `Playlist` with `editable`, `Mix`, `SearchResults` with `videos`, `StreamInfo`), `dash.rs` (minimal MPD parser), `lyrics.rs` (multi-provider synced lyrics + `romanize.rs`), `probe.rs` (FLAC/MP4 header inspection), `keep.rs`.
- `src/ytmusic/`: optional YouTube Music source (see [YTMUSIC.md](YTMUSIC.md)).
  - `mod.rs`: `YtMusic` session lifecycle (on-demand hidden WebView2 creation, non-blocking warm-up, next-track prefetch, idle teardown: 60 s stopped / 180 s paused).
  - `api.rs`: InnerTube client (parallel search, parallel 6-feed library sync with incremental early-stop, 4-wide parallel album-shape learning, likes/saves/follows, playlists).
  - `cache.rs`: per-account DPAPI-encrypted stale-while-revalidate disk cache (`ytm-cache/`) for album/artist/playlist pages and library snapshots.
  - `bridge.js`: document-creation script with prototype-level `HTMLMediaElement.prototype.volume`/`muted` guards (preventing transient full-volume spikes while preserving Abyss's cubic curve below 5 %), playback control, and InnerTube fetch bridge.
  - `webview_win.rs` / `webview_stub.rs`: isolated unsafe COM WebView2 host (`webview2-com` + `windows`) behind a safe command/event channel.
- `src/local.rs`: local audio library scanner, folder watcher, tag reader/editor (`lofty`), and text folding (`fold`).

### `src/audio/` — native playback engine
See [AUDIO.md](AUDIO.md). Covers `mod.rs` (`Player` + `Cmd::ReleaseOutput` exclusive-mode hand-off), `stream.rs` (parallel segment downloader + `SegmentWindow`), `decode.rs` (`symphonia` + `rubato`), `dsp.rs` / `graphic.rs` (parametric + graphic EQ), and `output.rs` (`cpal` shared + `wasapi` exclusive).

### `src/iced_ui/` — native interface (Iced 0.14 on wgpu)
- `mod.rs`: `App` state (holds `ProviderRegistry`, `Player`, `Tidal`, `YtMusic`, library/page caches, identity merge state), `Message`, `boot()`, subscription/tick loop, and root `view()`.
- `actions.rs`: message dispatch (navigation, playback, `"Play from <source>"` per-item preference persistence, YT sign-in/sync/clear-data, merge/separate controls).
- `playback.rs`: queue, `PlaybackPlan`-driven `play_index` and `queue_next`, WASAPI exclusive release/retake around external playback, sleep timer, SMTC (`souvlaki`), and provider-routed favorite/save/follow toggles.
- `library.rs`: unified Library rebuild (`identity::merge_artists/albums/tracks_with_links`), incremental/SWR YT sync, 4-wide album-shape learning, search, and inline album expansion.
- `pages.rs`, `home.rs`, `menus.rs`, `rows.rs`, `player_bar.rs`, `now_playing.rs`, `queue.rs`, `lyrics.rs`, `replay.rs`, `settings.rs`, `equalizer.rs`, `info.rs`, `sidebar.rs`, `chrome.rs`, `local.rs`.
- Visual & GPU helpers: `theme.rs`, `widgets.rs`, `icons.rs`, `images.rs`, `artwork.rs`, `liquid_glass.rs`, `gpu/{mod,backdrop,glass,lyrics}.rs`, `motion.rs`, `panel_motion.rs`, `wash.rs`, `glide.rs`, `sheen.rs`, `dark_draw.rs`, `ellipsis.rs`, `winhit.rs`, `perf.rs`.

### `src/shared/` & `src/scrobble/` & `src/i18n/`
- `src/shared/`: pure UI-independent helpers (`queue.rs`, `lyrics.rs`, `replay.rs`, `activity.rs`, `eqgraph.rs`, `eqmeter.rs`, `zoom.rs`, `Load<T>`, `Page`).
- `src/scrobble/`: Last.fm scrobbling tracker, persistent retry queue, and background worker; `src/discord.rs`: Discord Rich Presence IPC worker.
- `src/i18n/`: six-language localization (`en`, `es`, `pt`, `fr`, `de`, `ja`).

## Data flow: playing a track

```mermaid
sequenceDiagram
    participant UI as App (iced_ui/playback.rs)
    participant REG as ProviderRegistry
    participant E as Audio Engine / WASAPI
    participant WV as WebView2 Host (YT Music)
    UI->>REG: playback_plan(&track)
    alt Engine(Local) or ResolveStream(TIDAL)
        UI->>WV: stop() if running
        UI->>E: Cmd::Play (local file or resolved StreamInfo)
        E-->>UI: Snapshot (position / levels / events)
    else ExternalYt(video_id)
        UI->>E: Cmd::ReleaseOutput { ack }
        E-->>UI: WASAPI exclusive released
        UI->>WV: play_track(key, video_id, start, paused, vol, muted)
        WV-->>UI: YtEvent::State (position / duration / ad / playing)
    end
```

## Threads

| Thread | Created by | Work |
| --- | --- | --- |
| UI | Iced / winit | Update, layout, paint, input handling. Never blocks on I/O. |
| Background jobs | `App::fetch` / `blocking` | Provider fetches, parallel InnerTube calls, SWR cache I/O, image decoding/resampling |
| Audio engine | `audio::Player` | Queue, gapless hand-over, seeking, resampling, exclusive release/retake |
| Decode worker (per track) | engine | `symphonia` decoding |
| Downloader(s) | `stream::start` | Parallel HTTP downloads of files / DASH segments |
| Output | `cpal` or `wasapi` | Drains the lock-free `rtrb` ring buffer |
| WebView2 host (optional) | `ytmusic::YtMusic` | Hidden STA thread + WebView2 COM loop; created on demand, destroyed when idle |
| Discord / Last.fm | `discord.rs` / `scrobble` | Named-pipe IPC and HTTP scrobbling |
| `image-cache-prune` | `images::init` | One-off artwork disk cache trim |

## Conventions
- All UI sizes are design pixels: Iced's scale factor applies the zoom.
- Never block the UI thread: use `App::fetch` or `Task::perform(blocking(..))`.
- Keep the widget tree's shape stable (`widgets::layered`): Iced drops widget state when it changes.
- Do not send a message per frame: each one rebuilds the view. Shader widgets request their own redraws.
- Animate paint-only properties (colour, opacity, shadow). Layout snaps to whole pixels.
- `settings.lock()` must not be held twice in one expression (`parking_lot::Mutex` is not re-entrant).
- Keep `src/identity.rs` strictly provider-agnostic: it operates only on core models, never importing `crate::ytmusic` or provider clients.
