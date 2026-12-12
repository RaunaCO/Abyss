# Configuration and diagnostics

## Files

| Path | Content |
| --- | --- |
| `%APPDATA%\abyss\settings.json` | Session (tokens DPAPI-encrypted as `protected_tokens`), profile, preferences |
| `%APPDATA%\abyss\listening.sqlite3` | Replay history and star ratings for tracks and albums |
| `%APPDATA%\abyss\recent.json` | Albums played in Abyss |
| `%APPDATA%\abyss\history.json`, `ratings.json` | Legacy files, imported once per database and kept as they were |
| `%APPDATA%\abyss\crash.log` | Last panic, if any |
| `%APPDATA%\abyss\queue.json` | The play queue, the track and position, restored paused at the next start |
| `%APPDATA%\abyss\mixed-playlists.json` | Abyss-owned mixed playlists (TIDAL, local, and YouTube Music tracks with per-track source) |
| `%APPDATA%\abyss\settings.broken-<time>.json` | A `settings.json` that could not be read, kept aside before starting with defaults |
| `%APPDATA%\abyss\local-library.json`, `local-folders.json` | Imported music metadata and watched folders |
| `%APPDATA%\abyss\local-originals\` | One-time originals for restoring edited tags, including full audio copies |
| `%APPDATA%\abyss\local-covers\` | Extracted and edited covers keyed by content |
| `%APPDATA%\abyss\lyrics-missing.json` | Bounded 15-minute cache of unsuccessful lyric lookups |
| `%LOCALAPPDATA%\abyss\images\` | Artwork cache (trimmed to ~512 MB at start-up, oldest first) |
| `%LOCALAPPDATA%\abyss\ytm-webview\` | Optional WebView2 profile folder for YouTube Music (created only if used; deleted by "Clear data") |

On first start, Abyss copies the complete `%APPDATA%\tide` tree to
`%APPDATA%\abyss`, including backups, local artwork, encrypted settings and
SQLite data. If tide is absent, it also accepts the older tidal-gpui folder.
Close older players before the first launch. The original tree is never moved
or deleted. A complete staging copy is renamed into place only when copying
succeeds. Existing Abyss data is never overwritten. A failed copy stops startup
and leaves both the original and the staging directory for recovery. Do not
run the old and new versions together during migration.

`ABYSS_CONFIG_DIR` and `ABYSS_CACHE_DIR` isolate data and bypass migration.
The legacy TIDE overrides still work, with ABYSS overrides taking precedence.
The old DPAPI entropy is retained so copied sessions remain decryptable on the
same Windows account. Copied local-library artwork resolves in the new configuration tree; paths to
your original audio files are unchanged. Artwork cache is rebuilt in the new
cache directory.
`settings.json` is written atomically with a temporary file and rename.
Unknown or missing fields take defaults. Edit it only while Abyss is closed.

To back up Replay and ratings, copy `listening.sqlite3` with Abyss closed.
Older builds still use the legacy JSON files, which contain the data from
before the import.

### `settings.json` fields

| Field | Default | Meaning |
| --- | --- | --- |
| `protected_tokens` | - | Encrypted session, see [SECURITY.md](SECURITY.md). Do not edit. |
| `expires_at`, `user_id`, `country_code`, `username`, `user_picture` | - | Session / profile |
| `language` | `null` | Follow Windows UI language; overrides: `en`, `es`, `pt`, `fr`, `de`, `ja`. Settings > Appearance > Language applies immediately. |
| `quality` | `Max` | `Low` (AAC 320), `High` (FLAC 16/44.1), `Max` (up to 24/192) |
| `exclusive_mode` | `false` | WASAPI exclusive output |
| `force_volume` | `false` | With exclusive mode: fixed 100 % volume, no ReplayGain (bit-perfect) |
| `normalize` | `true` | ReplayGain normalisation |
| `autoplay` | `true` | Continue with track radio after the queue |
| `output_device` | `null` | Device name; `null` = system default |
| `volume`, `shuffle`, `repeat` | `0.8`, `false`, `Off` | Player state |
| `zoom`, `sorts` | `1.0`, `{}` | UI state |
| `sidebar_collapsed` | - | No longer used since 0.9.4c (the sidebar is always a rail that unfolds on hover); kept so older files load |
| `recent_searches` | `[]` | Last 12 searches |
| `discord` | `true` | Discord Rich Presence |
| `discord_client_id` | `""` | Application ID supplied by the owner, empty means no activity is published |
| `eq_enabled`, `eq_preamp` | `false`, `0.0` | Parametric equaliser on / off and pre-amp (dB). Off or flat means the audio is not processed. |
| `eq_trim` | `[0.0, 0.0]` | Extra gain (dB, -12 to +12) of the left and right channel, added to the pre-amp. |
| `eq_mode`, `eq_bands` | `"parametric"`, 10 bars | `"parametric"` (the filter chain) or `"graphic"` (the bars). Each bar is `{ "freq": Hz, "gain_db": dB }`; the bars are sorted by frequency, at most 32. The filters that implement them are derived at start-up and not saved. |
| `eq_auto_preamp` | `true` | Set `eq_preamp` from the chain's loudest point whenever the chain changes (the number is then written by the app). |
| `eq_filters` | `[]` | The filter chain in order: `{enabled, kind, channels, freq, gain_db, q}`, with `kind` one of `peaking`, `low_shelf`, `high_shelf`, `high_pass`, `low_pass` and `channels` one of `both` (default when missing), `left`, `right`. Values are clamped on load; an unknown entry is dropped without touching the rest of the file. |
| `lastfm_enabled` | `false` | Send listens to Last.fm (turns on when you connect; Settings → Integrations) |
| `lastfm_user` | - | Connected Last.fm user name, shown in Settings |
| `lastfm_protected_session` | - | Last.fm session key, DPAPI-encrypted, base64. Never stored in plaintext (`lastfm_session` is only read from older plaintext files). |
| `external_lyrics` | `true` | Ask LRCLIB / NetEase / lyrics.ovh when TIDAL has no lyrics |
| `lyrics_romanize` | `true` | Romaji / pinyin / Korean romanization under lyrics |
| `np_blur`, `audio_metadata`, `show_ratings`, `hide_uploads` | `true`, `true`, `true`, `false` | Display options |
| `light_theme` | `false` | Light interface theme (Ajustes → Pantalla → Tema). Now Playing keeps its dark look over the artwork. |
| `lib_last` | `"tracks"` | Library category shown when Library is opened (`tracks`, `albums`, `artists`) |
| `lib_grid` | `{}` | List (`false`) or grid (`true`) per Library category; albums and artists default to grid, tracks to list |
| `lib_source_filter` | `""` | Unified Library source filter (`""` = All, `"tidal"`, `"local"`, `"ytmusic"`) |
| `ytmusic_enabled` | `false` | Optional YouTube Music source enabled (off by default; zero cost when disabled) |
| `ytmusic_keep_ready` | `false` | Keep the hidden YouTube Music WebView2 host suspended in low-memory mode after idle instead of destroying it (~150–400 MB RAM while suspended, ~0 % CPU, faster next play) |
| `record_history` | `true` | Record local Replay listening statistics (Settings → Privacy) |
| `ytmusic_signed_in` | `false` | Whether the YouTube Music WebView2 profile has an active signed-in session |
| `ytmusic_account` | `null` | Optional display label for the connected YouTube Music account (cleared on sign-out) |
| `ytmusic_picture` | `null` | Cached avatar URL for the connected YouTube Music account (cleared on sign-out) |
| `user_email` | - | Account e-mail as TIDAL reports it, shown in the sidebar's account panel (removed on sign-out) |
| `accent` | `3407854` (`0x33FFEE`) | Accent colour as a 0xRRGGBB number (Ajustes → Pantalla → Color de acento). Abyss's own colour, independent of Windows; the light theme darkens it as needed for contrast. |
| `client_id`, `client_secret` | TV client | OAuth client of the session. See [LEGAL.md](LEGAL.md). |

## Settings × Source audit

Every setting takes effect immediately without restarting Abyss. Settings that operate inside Abyss's native audio engine cannot alter audio played inside YouTube Music's WebView2 process; this is stated directly in their UI help text.

| Setting | TIDAL | Local files | YouTube Music (WebView2) | Immediate? |
| --- | --- | --- | --- | --- |
| **Audio quality** (`Low / High / Max`) | Selects stream tier (AAC 320 / 16-bit FLAC / Hi-Res FLAC) and restarts current track at same position | N/A — plays native file format directly | N/A — WebView2 streams YouTube Music's adaptive format | Yes |
| **Output device** (`output_device`) | Routes Abyss engine to chosen WASAPI/cpal device | Routes Abyss engine to chosen WASAPI/cpal device | N/A — plays through Windows' default shared output | Yes |
| **Exclusive mode (WASAPI)** (`exclusive_mode`) | Bit-perfect exclusive output; auto-released when switching to YT Music | Bit-perfect exclusive output; auto-released when switching to YT Music | N/A — WebView2 requires shared audio | Yes |
| **Force volume** (`force_volume`) | Fixed 100 % bit-perfect output in exclusive mode | Fixed 100 % bit-perfect output in exclusive mode | N/A — WebView2 uses software volume control | Yes |
| **Volume normalisation** (`normalize`) | Applies TIDAL ReplayGain track gain | Applies file ReplayGain tags when present | Applies WebView2 loudness attenuation curve | Yes |
| **Equaliser** (`eq_enabled`, filters, preamp, trim) | Applied in Abyss DSP chain (lock-free swap) | Applied in Abyss DSP chain (lock-free swap) | N/A — audio bypasses Abyss DSP inside WebView2 | Yes |
| **Gapless playback** | Native pre-buffered gapless transitions (`Cmd::QueueNext`) | Native pre-buffered gapless transitions (`Cmd::QueueNext`) | Not gapless — WebView2 loads next video via JS bridge | Always on |
| **Star ratings** (`show_ratings`) | Stored in `listening.sqlite3`, synced across merged sources | Stored in `listening.sqlite3`, synced across merged sources | Stored in `listening.sqlite3`, synced across merged sources | Yes |
| **Lyrics** (`external_lyrics`, `lyrics_romanize`) | TIDAL lyrics + optional LRCLIB / NetEase / lyrics.ovh | Embedded lyrics + optional LRCLIB / NetEase / lyrics.ovh | Optional LRCLIB / NetEase / lyrics.ovh (clears cache on toggle) | Yes |
| **Discord Rich Presence** (`discord`, `discord_client_id`) | Supported | Supported | Supported | Yes |
| **Last.fm scrobbling** (`lastfm_enabled`) | Supported | Supported | Supported | Yes |
| **Media keys / SMTC** | Supported (play, pause, seek, next, previous) | Supported (play, pause, seek, next, previous) | Supported (play, pause, seek, next, previous) | Always on |

### Portable mode

When a folder named `data` sits next to `Abyss.exe`, Abyss keeps everything in it:
`data\config` replaces `%APPDATA%\abyss` and `data\cache` replaces
`%LOCALAPPDATA%\abyss`. Nothing is written to the user profile and no legacy
`tide` settings are imported. Use it from a USB stick, on a shared PC, or to run a
second copy next to an installed one (the *Abyss Preview* installer creates the
folder). `ABYSS_CONFIG_DIR` / `ABYSS_CACHE_DIR` still take precedence.

A `settings.json` saved with a UTF-8 BOM (Notepad) is read normally. A file that
does not parse is copied to `settings.broken-<time>.json` first and Abyss says so.

## Environment variables

| Variable | Effect |
| --- | --- |
| `ABYSS_LASTFM_API_KEY`, `ABYSS_LASTFM_API_SECRET` | **Build time**: Last.fm application credentials compiled into the binary. Without them, Connect says Last.fm is not available in this build. |
| `RUST_LOG` | Log filter, default `Abyss=info,tide=info` (e.g. `Abyss=debug,tide=debug`) |
| `ABYSS_DISCORD_ID` | Use the owner’s Abyss Discord application ID; `TIDE_DISCORD_ID` remains a fallback |
| `WGPU_BACKEND` | Graphics backend of the Iced interface (`dx12` unless set; e.g. `vulkan`) |
| `TIDE_ZOOM` | Override UI zoom (e.g. `1.25`) |
| `TIDE_PAGE` | Development: open on a page (`home`, `explore`, `genre`, `tracks`, `albums`, `albums-open`, `artists`, `playlists`, `mixes`, `settings`, `settings-<n>` (its n-th section), `menu`, `quicksearch`, `playlist`, `album`, `nowplaying`, `nowplaying-lyrics`, `nowplaying-credits`, `nowplaying-queue`) |
| `TIDE_DEMO_PLAY`, `TIDE_DEMO_TRACK` | Development: start silent playback on Now Playing pages |
| `TIDE_TILT=x,y` | Development: pin the cover light (pointer position, 0..1) for screenshots |
| `TIDE_ICON_SHEET=1` | Development: show every icon at 14, 18 and 24 px over the app |
| `TIDE_NP_FORCE=1` | Development: show Now Playing in the window as it is, without real full screen (portrait layouts) |
| `TIDE_AUTO_ZOOM=<factor>` | Development: force the automatic scale for the window size (e.g. `1.5`) |
| `TIDE_GLASS_FORCE=<text>` | Development: hold the glass surfaces whose id contains `<text>` in their hovered state |
| `TIDE_LYRICS_UNFOLLOW=1` | Development: leave lyrics following after load (shows the floating "Sincronizar") |
| `TIDE_SHOW_KNOBS=1` | Development: show slider knobs without hovering |
| `TIDE_PERF` | Development: log frames per second, render time, busy animations and image cache usage (every 5 s) |
| `ABYSS_CONFIG_DIR`, `ABYSS_CACHE_DIR` (legacy `TIDE_CONFIG_DIR`, `TIDE_CACHE_DIR`) | Use another folder for settings/ratings/recents and for caches (isolated tests, side-by-side runs) |
| `TIDE_DEMO_NP_CLOSED=1` | Development: demo playback without opening Now Playing |
| `TIDE_DEMO_IDS=1,2,3` | Development: with a `nowplaying*` page, play these track ids instead of the favourites |
| `TIDE_PROBE_EXPIRE=1` | Development: `--probe` breaks every link's signature first, to test link renewal against the CDN |

## Command line

```
Abyss --probe [track id | search text]
```

Prints what TIDAL offers for a track (codec, rate, depth, ReplayGain,
credits, lyrics, home rows) and runs a download/decode/seek/resample test.
Signed URLs are replaced by `<url>` in the manifest dump. See
[AUDIO.md](AUDIO.md#checking-the-pipeline). The seek test also goes back (to 30 s
and 5 s), as dragging the progress bar to the left does.

```
Abyss --seekprobe [track id]
```

Plays a track (your first favourite by default) through the real audio engine at
volume 0, in your quality and output settings, seeks forward and back, and prints
the position twice a second and any engine error.

## Cargo features

| Feature | Default | Effect |
| --- | --- | --- |
| `ui-iced` | on | The Iced + wgpu interface. |
| `kanji-romaji` | on | Embeds the IPADIC dictionary (~46 MiB of the binary) for kanji readings. Without it, kana are still romanized and kanji pass through unchanged. |
