<p align="center"><img src="assets/logo.png" width="112" alt="Abyss logo"></p>

<h1 align="center">Abyss</h1>

<p align="center"><b>A fast, native music player for Windows: your TIDAL account and your own files, in Hi-Res.</b><br>
Bit-perfect output, synced lyrics and a calm, glassy interface. One small app written in Rust. No Electron, no web view.</p>

<p align="center">
  <a href="https://github.com/RaunaCO/Abyss/releases/latest"><img alt="Download for Windows" src="https://img.shields.io/badge/Download-for%20Windows-33FFEE?style=for-the-badge&logo=windows&logoColor=0A0F1A&labelColor=0A0F1A&color=33FFEE"></a>
</p>

<p align="center">
  <a href="https://github.com/RaunaCO/Abyss/releases/latest"><img alt="Latest release" src="https://img.shields.io/github/v/release/RaunaCO/Abyss?labelColor=0A0F1A&color=1FB4C4&label=release"></a>
  <img alt="Windows 10 and 11" src="https://img.shields.io/badge/Windows-10%20%7C%2011-1FB4C4?labelColor=0A0F1A">
  <img alt="Built with Rust" src="https://img.shields.io/badge/built%20with-Rust-1FB4C4?labelColor=0A0F1A">
  <img alt="Six languages" src="https://img.shields.io/badge/languages-6-1FB4C4?labelColor=0A0F1A">
  <a href="LICENSE"><img alt="MIT licence" src="https://img.shields.io/badge/licence-MIT-1FB4C4?labelColor=0A0F1A"></a>
</p>

<p align="center"><img src="docs/screenshots/now-playing.jpg" width="92%" alt="Abyss full-screen player with synced lyrics over the cover's colours"></p>

## Why Abyss

| | |
|---|---|
| **Sound first** | Hi-Res FLAC up to 24-bit / 192 kHz, gapless playback, ReplayGain, sinc resampling and WASAPI exclusive (bit-perfect) output. A parametric and graphic equaliser that leaves the audio untouched when it is flat. |
| **Light and quick** | One native binary on the GPU. Idle uses under 0.5 % of one CPU core; the animated full-screen view about 6 %. |
| **Your music, together** | TIDAL favourites and the music files on your PC in one Library, with tag and artwork editing for your own files. |
| **Lyrics that follow** | Synced lyrics that glide with the song, click a line to jump there, with romanization for Japanese, Chinese and Korean. |
| **Made to be lived in** | Half-star ratings, a listening history (Replay), sleep timer, start with Windows, Last.fm scrobbling, Discord presence, Windows media keys. |
| **Yours to read** | Free and open source (MIT). No telemetry. Sign-in tokens are encrypted on your PC. |

<table>
  <tr>
    <td><img src="docs/screenshots/home.jpg" alt="Home"></td>
    <td><img src="docs/screenshots/album.jpg" alt="Album"></td>
  </tr>
  <tr>
    <td><img src="docs/screenshots/artist.jpg" alt="Artist"></td>
    <td><img src="docs/screenshots/album-light.jpg" alt="Album in the light theme"></td>
  </tr>
  <tr>
    <td><img src="docs/screenshots/queue.jpg" alt="Full-screen player with the queue"></td>
    <td><img src="docs/screenshots/settings.jpg" alt="Settings: appearance"></td>
  </tr>
</table>

<sub>Screenshots use demo artwork and made-up names, drawn by `scripts/demo-covers.py`.</sub>

## Install

**What is Abyss?** A music player for Windows. It plays music from your own
[TIDAL](https://tidal.com) account (TIDAL is a paid music streaming service) and from
music files on your PC. You can also use it with files only, with no account at all.

1. Download **Abyss-&lt;version&gt;-win-x64-setup.exe** from the
   [latest release](https://github.com/RaunaCO/Abyss/releases/latest). Only download it
   from that page. A portable `.zip` is also available.
2. Check the download (see below). It takes a minute.
3. Run the installer. It installs for your user only, needs no administrator rights,
   and keeps your settings if you uninstall.

<details>
<summary><b>Windows says "Windows protected your PC"</b></summary>

This blue screen (Microsoft Defender SmartScreen) appears because Abyss is a small free
project and its files are **not code-signed**. Windows warns about any program it does
not recognise. It does not mean that a virus was found.

If you downloaded the file from the release page above and the checksum matches, click
**More info**, then **Run anyway**. If you are not sure where the file came from, or the
checksum does not match, do not run it.
</details>

<details>
<summary><b>Verify the download</b></summary>

Every release lists a SHA-256 checksum for each file in its notes (and in the attached
`SHA256SUMS.txt`). It is a fingerprint: if even one byte of the file changes, the
fingerprint changes.

1. Open **PowerShell** in the folder where you saved the file. Browsers usually save to
   `Downloads`: open that folder in File Explorer, click the address bar, type
   `powershell` and press Enter. (Or type `cd "$HOME\Downloads"` in any PowerShell
   window.)
2. Run (with the name of the file you downloaded):

   ```powershell
   Get-FileHash -Algorithm SHA256 .\Abyss-<version>-win-x64-setup.exe
   ```

3. Compare the `Hash` it prints with the one in the release notes. They must be
   identical (capital or small letters do not matter). If they differ, delete the file and
   download it again.
</details>

## Is it safe for my TIDAL account?

Read this before you sign in with TIDAL.

- Abyss is an **independent project**. TIDAL did not make it, does not support it and
  has not approved it. "TIDAL" is a trademark of its owner. You need your own TIDAL
  subscription.
- Abyss has no permission of its own to talk to TIDAL. It signs in using the
  identifiers that belong to TIDAL's official apps and uses parts of TIDAL's service
  that are not public. This may break TIDAL's terms of use.
- **TIDAL could suspend your account** or block Abyss at any time. Nobody can promise
  that this will not happen. Use Abyss with TIDAL at your own risk.
- If you only play your own files, none of this applies to you: no account is used.
- Abyss refuses protected (DRM) streams and never saves TIDAL audio to disk.

[docs/LEGAL.md](docs/LEGAL.md) lists the known legal risks (R1 and R2 describe the
identifiers and the non-public endpoints). It is not legal advice.

## Features

- **Playback**: Hi-Res FLAC (up to 24-bit) via DASH (CD-quality tracks come as AAC or
  FLAC depending on the sign-in, see [docs/AUDIO.md](docs/AUDIO.md)), gapless queue,
  fast seeking, shuffle and repeat, ReplayGain normalization, a sleep timer (after
  15 to 90 minutes, or at the end of the track).
- **Audio engine**: symphonia decoding, rubato sinc resampling, shared (cpal) or WASAPI
  exclusive output, lock-free ring buffer.
- **Equalizer**: a parametric filter chain like Equalizer APO (peaking, shelves, high and
  low pass, pre-amp) or graphic bars, applied in the output so it works in exclusive mode
  too. With no filters, or filters that do nothing, the audio is not processed at all.
- **Library**: Home, Explore, genres, mixes, playlists (create, edit, reorder), albums,
  tracks and artists, sorting everywhere, albums that unfold inline in the collection.
- **Now Playing**: a full-window view over the cover's own colours, synced lyrics that
  glide (click to seek, sync offset; TIDAL first, optionally LRCLIB / NetEase /
  lyrics.ovh), romaji / pinyin / Korean romanization, and tabs for credits, similar
  tracks and the queue.
- **Ratings and Replay**: 0 to 5 stars in half steps for tracks and albums, and a
  listening history with your top tracks, albums and artists. Both stay on your PC.
- **Local files**: FLAC, MP3, WAV, AIFF, Ogg Vorbis and M4A (AAC or ALAC), with tag and
  artwork editing ([docs/LOCAL-FILES.md](docs/LOCAL-FILES.md)).
- **Settings**: dark and light themes, any accent colour, interface zoom, animations
  (follow Windows, reduced or full), start with Windows, artwork cache size and clearing,
  data export, and the list of keyboard shortcuts.
- **Integrations**: optional Last.fm scrobbling and history sync, optional Discord Rich
  Presence, Windows media controls. Both integrations are off until you turn them on
  ([docs/PRIVACY.md](docs/PRIVACY.md)).
- **Languages**: English, Spanish, Portuguese, French, German and Japanese. Follows the
  system by default.

## Keyboard shortcuts

| Action | Shortcut |
| --- | --- |
| Play / pause | `Space` |
| Next / previous track | `Ctrl + →` / `Ctrl + ←` |
| Forward / back 10 seconds | `→` / `←` |
| Volume up / down | `Ctrl + ↑` / `Ctrl + ↓` (or the wheel over the volume) |
| Mute | `M` |
| Shuffle | `Ctrl + S` |
| Search | `Ctrl + F` |
| Back / forward | `Alt + ←` / `Alt + →`, mouse side buttons |
| Home / Settings | `Ctrl + H` / `Ctrl + P` |
| Zoom in / out / reset | `Ctrl + =` / `Ctrl + -` / `Ctrl + 0`, `Ctrl + wheel` |
| Close a menu, panel or full screen | `Esc` |

## Performance

Measured on the release build with an isolated profile of 1,503 local tracks (method and
raw numbers in [docs/MIGRATION-ICED.md](docs/MIGRATION-ICED.md)).

| Measure | Goal | Measured |
|---|---|---|
| Idle CPU (Library) | under 1 % of one core | 0.1 % to 0.5 % |
| Full screen with animated background | under 10 % of one core | 5.7 % |
| Memory (full screen, local FLAC) | under 800 MB | 188 MB working set |
| Memory growth | bounded | byte-limited image caches, bounded audio buffer |

## Build from source

Requirements: Windows 10/11, Rust (stable, MSVC toolchain) and the Visual Studio Build
Tools with the C++ workload.

```bash
git clone https://github.com/RaunaCO/Abyss.git
cd Abyss
cargo run --release
```

The interface is [Iced](https://iced.rs) on wgpu (DirectX 12; set `WGPU_BACKEND` to
choose another). Build without the ~46 MiB Japanese dictionary (kanji then stay
unromanized): `cargo build --release --no-default-features --features ui-iced`.
`scripts/package.ps1 -Installer` builds the installer (Inno Setup 6).

On first launch choose *Log in*: Abyss uses TIDAL's device-code flow and you authorise
it in your browser. Tokens are stored in `%APPDATA%\abyss\settings.json`, encrypted with
Windows DPAPI for your user account ([docs/SECURITY.md](docs/SECURITY.md)). Every host
Abyss contacts is listed in [docs/PRIVACY.md](docs/PRIVACY.md).

## Documentation

- [Architecture](docs/ARCHITECTURE.md) · [Audio pipeline](docs/AUDIO.md) · [Lyrics](docs/LYRICS.md)
- [Configuration and diagnostics](docs/CONFIGURATION.md) · [Development guide](docs/DEVELOPMENT.md)
- [Security](docs/SECURITY.md) · [Privacy](docs/PRIVACY.md) · [Performance](docs/PERFORMANCE.md)
- [Dependencies and licences](docs/DEPENDENCIES.md) · [Legal notes and risks](docs/LEGAL.md)
- [Roadmap](docs/ROADMAP.md) · [Changelog](CHANGELOG.md)

## Licence

MIT, see [LICENSE](LICENSE). Abyss is free; it is not sold and must not be bundled with
a paid offering. The bundled Inter font is under the SIL OFL
(`assets/fonts/Inter-LICENSE.txt`), the embedded IPADIC dictionary under its own licence
(`assets/licenses/IPADIC-COPYING.txt`). Third-party crate licences are summarised in
[docs/DEPENDENCIES.md](docs/DEPENDENCIES.md). Formerly `tidal-gpui`; settings from older
names are migrated on first run.
