# Privacy

Abyss has **no telemetry, no analytics, no crash upload and no server of its
own**. Everything below is either stored on your computer or sent to a
service as a direct consequence of something you use.

## Network destinations

| Destination | When | What is sent |
| --- | --- | --- |
| `auth.tidal.com`, `login.tidal.com` | Signing in, refreshing the session | OAuth client ID/secret, device code or authorisation code, refresh token |
| `api.tidal.com` (`/v1`, `/v2`) | Browsing, searching, playing, editing the library | Access token, your user ID, country code, search text, track/album/playlist IDs, library changes |
| TIDAL's audio CDN (hosts come from the stream manifest) | Playing | Requests for the signed stream / segment URLs |
| `resources.tidal.com` | Showing artwork | Image IDs (no token) |
| `music.youtube.com` and the Google/YouTube hosts its page loads, inside WebView2 | Only with YouTube Music enabled: sign-in, search, browsing, playing, library changes | Your Google session cookies, search text, video/album/playlist IDs, library changes; whatever Google's own page sends |
| `lh3.googleusercontent.com`, `yt3.ggpht.com`, `i.ytimg.com` | Showing YouTube Music artwork | Image addresses (no cookies from Abyss) |
| `lrclib.net` | Lyrics chain, only while external providers are enabled, including local music | Track title, first artist, album, duration |
| `music.163.com` (NetEase, China) | External lyrics enabled; before LRCLIB for CJK metadata, otherwise after TIDAL | Track title and first artist |
| `api.lyrics.ovh` | Same condition, last fallback | First artist and track title |
| `ws.audioscrobbler.com` (Last.fm) | Only after you connect a Last.fm account and while scrobbling is on; the history sync is manual | Your Last.fm session key, and for each listen the artist, title, album, length and start time. "Now playing" is sent when a track starts. Local music is included. |
| `api.github.com`, `github.com` (and GitHub's release asset CDN) | Only when you click *Check for updates* in Settings > About, and again if you click to download an update | Nothing but the request itself (User-Agent and IP address); downloading fetches the release installer and `SHA256SUMS.txt` |
| Discord desktop app (local pipe `\\.\pipe\discord-ipc-N`) | While playing, if the Discord setting is on and Discord is running | Title, artist, album, artwork URL, start/end time, a link to the track on TIDAL or YouTube Music (none for local files) |

Every request carries the User-Agent `Abyss/<version>
(https://github.com/RaunaCO/Abyss)` and your IP address, as any HTTP request
does. Nothing is sent to the Abyss project.

Opening links from the menu (*Buscar actualizaciones*, *Soporte*, TIDAL
account and terms pages) hands the URL to your default browser.

## Disclosures to review

- **Discord Rich Presence is off until you turn it on** (`discord: false`). Once
  on, while Discord runs, your friends and servers can see what you are listening
  to. Switch it in Settings → Privacy.
- **YouTube Music is off until you enable it** (`ytmusic_enabled: false`). Once used,
  Google sees it as a browser session of the account you signed in with.
- **Last.fm is off until you connect an account** (`lastfm_enabled: false`). Once
  connected, every track you play, from any source, is sent to your Last.fm
  profile after half of it (or 4 minutes) has been heard. Last.fm shows it on your
  profile according to your Last.fm privacy settings. *Sync history* sends the
  saved Replay history.
  Disconnect in Settings → Integrations.
- **Third-party lyrics lookups are off until you turn them on** (`external_lyrics: false`).
  Once on, they tell LRCLIB, NetEase and lyrics.ovh which tracks you play, including
  local music, in the order described in [lyrics](LYRICS.md). Switch them in Settings →
  Library and lyrics, or with *Turn on other providers* when a track has no lyrics.
- **Upgrading from 1.4.0 or earlier**: both used to be on by default. The first launch
  of 1.5.0 turns both off once (`privacy_defaults` in `settings.json`) and says so in a
  notice; turning them back on afterwards is kept.

Local tag edits keep a one-time full original under `local-originals` for
restoration. `lyrics-missing.json` keeps unsuccessful lookup hashes for 15 minutes.
See [local files](LOCAL-FILES.md) and [lyrics](LYRICS.md).

## Data stored locally

| Path | Content | Sensitivity |
| --- | --- | --- |
| `%APPDATA%\abyss\settings.json` | Session tokens (DPAPI-encrypted on Windows), user ID, user name, picture URL, country, preferences, the last 12 searches | **Sensitive**: account access, search history |
| `%APPDATA%\abyss\saved-tracks.json`, `metadata-overrides.json`, `custom-artists.json`, `mixed-playlists.json` | Tracks you saved into Abyss, your metadata edits, artists and playlists | Your library |
| `%LOCALAPPDATA%\abyss\ytm-webview\` | The WebView2 profile of the YouTube Music session (Google cookies) | **Sensitive**: account access |
| `%LOCALAPPDATA%\abyss\ytm-cache\` | Copies of YouTube Music pages and library, encrypted with DPAPI | Reveals your library |
| `%APPDATA%\abyss\listening.sqlite3` | Replay timestamps and seconds listened, track metadata and your star ratings. Stored locally | Listening history and ratings |
| `%APPDATA%\abyss\recent.json` | Albums played in Abyss (home shortcuts) | Listening history |
| `%APPDATA%\abyss\history.json`, `ratings.json` | Legacy Replay and ratings files kept after the one-time import | Listening history and ratings |
| `%APPDATA%\abyss\crash.log` | Last panic message and backtrace (only after a crash) | Local paths |
| `%LOCALAPPDATA%\abyss\images\` | Cached artwork, trimmed to ~512 MB | Reveals what you browsed |
| `%APPDATA%\abyss\queue.json` | The play queue and position | What you were listening to |

In portable mode (a `data` folder next to `Abyss.exe`) these files live in
`data\config` and `data\cache` instead. *Export my data* (Settings > About) writes
your listening history and ratings as CSV, and your settings without the session,
the Last.fm key or the e-mail, to a new folder in Documents. Uninstalling asks
whether to delete the data folders too (No by default).

Signing out of TIDAL removes its tokens and profile fields. Signing out of YouTube
Music deletes the WebView2 cookies and its cache; *Clear data* also deletes the
`ytm-webview` profile. Ratings, recents, searches and the image cache stay until you
delete them. *Ayuda → Solución de problemas* opens both folders. Deleting
`%APPDATA%\abyss` and `%LOCALAPPDATA%\abyss` removes everything Abyss stores.

Audio is never written to disk.

To delete listening statistics, use **Replay → Delete statistics** (or Settings →
Privacy): last 30 days, this year, or everything. Ratings are not affected. **Record
listening history** turns recording off.
