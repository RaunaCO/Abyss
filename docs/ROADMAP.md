# Roadmap

## Done (1.9.1)
One-click updater with checksum verification, delete virtual albums, a source selector
on artist profiles, two-step onboarding, YouTube Music sign-in reset, album tracks kept
out of the song list and closing when an installer or Windows asks.

## Done (1.9.0)
Several sources as equals: optional YouTube Music (search, library, playlists, radio),
merged artists and albums, mixed playlists, per-source accounts, public profiles,
metadata overlay and virtual albums, statistics for every source with deletion, sleep
timer, start with Windows, new logo.

## Done (1.0.0)
Playback engine, Hi-Res DASH, library (TIDAL and local files together),
playlist editing, lyrics from several providers, Now Playing and a clean
fullscreen view, Replay, context menus and Song Info, six languages, guided
introduction, local file tag editing, Windows media controls.

## Done (1.5.0)
Interface polish (AA contrast, gliding volume, track-change entrance), persistent queue,
AIFF / Ogg Vorbis / ALAC and local ReplayGain, privacy-first defaults (Discord and
third-party lyrics opt-in), data export, portable mode, help and update check in About,
reliability fixes (unplugged drives, large libraries, backward seeks in AAC streams).

## Done (1.4.0)
Equaliser v3: level meters and gain faders per channel, aligned response graph,
draggable nodes on the graph and a customisable graphic bars mode.

## Done (1.3.0)
Equaliser v2: no clipping inside the chain, filters per channel, automatic
pre-amp with a peak meter, dither for processed 16-bit output, frequency
response graph and an APO-style filter list.

## Done (1.2.0)
Parametric equaliser (chain of filters and pre-amp, bit-perfect when idle).

## Done (1.1.0)
Last.fm scrobbling and history sync, plain-language install and account-risk
notices (README and welcome guide), automatic draft releases from a tag.

## Before or after 1.0 (open)
- Remove the unused Android/PKCE login code (LEGAL.md R1).
- Remove the remaining dead code that clippy reports in the audio engine.
- Code signing for binaries.
- "View all" pages for home rows.
- Discord: register an Abyss application and ship its ID.
- Visual comparison of artist and search pages with TIDAL.

## Improvements beyond TIDAL (not planned for 1.0)
- Parametric EQ / DSP chain, loudness-aware crossfade.
- Linux / macOS output backends.
- Offline cache: not planned without explicit permission from TIDAL (see LEGAL.md).
- Abyss's own OAuth client from TIDAL (LEGAL.md R1).

## Security and compliance
- [x] Tokens encrypted at rest (DPAPI); single token refresh under concurrency.
- [x] Signed URLs and bearer tokens kept out of logs and `crash.log` (rotated).
- [x] DASH limits, HTTPS-only streams, bounded audio buffer, byte-limited caches.
- [x] Third-party notices (`THIRD_PARTY_NOTICES.md`) and licence texts ship with binaries.
- [ ] Revoke tokens on sign-out.
- [x] Third-party lyrics off by default (1.5.0). Discord Rich Presence too.
