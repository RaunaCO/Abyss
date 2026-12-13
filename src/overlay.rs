//! Core provider-agnostic track overlay:
//!
//! 1. [`SavedTracks`] (`saved-tracks.json`): lets the user keep any track (especially
//!    YouTube Music video results that YouTube's API cannot add to a library) inside
//!    Abyss's Library → Tracks and cross-source identity merge.
//! 2. [`MetadataOverrides`] (`metadata-overrides.json`): per-track user edits stored
//!    locally by Abyss on top of whatever any provider returns, never mutating remote
//!    accounts or local file tags. Playback always uses the original source id.
//! 3. [`clean_title`]: smart title cleaner that strips noise tags (`(Official Video)`,
//!    `[HD]`, `Remastered`, …) and splits `Artist - Title` / `Artist「Title」`.
//! 4. [`build_virtual_albums`]: groups 2+ saved tracks that share an overridden album
//!    title and album artist into a virtual album in Library → Albums, ordered by disc
//!    and track number, ready to participate in [`crate::identity::merge_albums`].

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::tidal::{Album, AlbumRef, Artist, ArtistPage, ArtistRef, ItemId, Source, Track};

/// High bit reserved for virtual albums built from metadata overrides (`bit 61`),
/// disjoint from `LOCAL_BIT` (bit 63), `YT_BIT` (bit 62), and TIDAL numeric ids.
pub const VIRTUAL_ALBUM_BIT: u64 = 1 << 61;

/// High bit reserved for custom (virtual) artists derived from overlay data (`bit 60`),
/// disjoint from `LOCAL_BIT` (63), `YT_BIT` (62), `VIRTUAL_ALBUM_BIT` (61), and TIDAL ids.
pub const VIRTUAL_ARTIST_BIT: u64 = 1 << 60;

/// True when `id` belongs to a virtual album created by [`build_virtual_albums`].
pub fn is_virtual_album_id(id: u64) -> bool {
    (id & (crate::local::LOCAL_BIT | crate::tidal::YT_BIT | VIRTUAL_ALBUM_BIT)) == VIRTUAL_ALBUM_BIT
}

/// True when `id` belongs to a custom (virtual) artist derived by [`build_custom_artists`].
pub fn is_virtual_artist_id(id: u64) -> bool {
    (id & (crate::local::LOCAL_BIT | crate::tidal::YT_BIT | VIRTUAL_ALBUM_BIT | VIRTUAL_ARTIST_BIT)) == VIRTUAL_ARTIST_BIT
}

/// Deterministic 64-bit id for a virtual album from its normalized `(album_key, artist_key)`.
pub fn virtual_album_id(album_key: &str, artist_key: &str) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for &b in b"abyss-virtual-album|".iter().chain(album_key.as_bytes()).chain(b"|").chain(artist_key.as_bytes()) {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x100000001b3);
    }
    (h & ((1u64 << 60) - 1)) | VIRTUAL_ALBUM_BIT
}

/// Deterministic 64-bit id for a custom (virtual) artist from its normalized `artist_key`.
pub fn virtual_artist_id(artist_key: &str) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for &b in b"abyss-virtual-artist|".iter().chain(artist_key.as_bytes()) {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x100000001b3);
    }
    (h & ((1u64 << 60) - 1)) | VIRTUAL_ARTIST_BIT
}

/// Normalize a user-supplied cover string: HTTP(S) URLs and `local:` URIs pass
/// through; local filesystem paths get prefixed with `local:` so `images.rs` loads them.
pub fn normalize_cover(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if trimmed.strip_prefix("local:").is_some_and(|rest| rest.trim().is_empty()) {
        // "local:" with no path names nothing: keep it empty so no bogus cover is stored.
        return String::new();
    }
    if trimmed.starts_with("http://") || trimmed.starts_with("https://") || trimmed.starts_with("local:") {
        trimmed.to_string()
    } else {
        format!("local:{trimmed}")
    }
}

/// Strip the internal `local:` prefix when showing a cover value inside an edit box.
pub fn display_cover(stored: &str) -> String {
    stored.strip_prefix("local:").unwrap_or(stored).to_string()
}

// ------------------------------------------------------------------ persistence helpers

fn load_json_tolerant<T: for<'de> Deserialize<'de> + Default>(path: &Path, label: &str) -> T {
    let bytes = match std::fs::read(path) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return T::default(),
        Err(e) => {
            log::warn!("could not read {label} ({}): {e}", path.display());
            return T::default();
        }
    };
    match serde_json::from_slice::<T>(&bytes) {
        Ok(v) => v,
        Err(e) => {
            let mut bad_name = path.as_os_str().to_os_string();
            bad_name.push(".bad");
            let bad_path = PathBuf::from(bad_name);
            let _ = std::fs::copy(path, &bad_path);
            log::warn!("corrupt {label} at {} ({e}); backed up to {} and starting empty", path.display(), bad_path.display());
            T::default()
        }
    }
}

fn save_json_atomic<T: Serialize>(path: &Path, value: &T, label: &str) {
    match serde_json::to_vec_pretty(value) {
        Ok(json) => {
            if let Some(parent) = path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            if let Err(e) = crate::storage::atomic_write(path, &json) {
                log::warn!("could not save {label} ({}): {e}", path.display());
            }
        }
        Err(e) => log::warn!("could not serialize {label}: {e}"),
    }
}

// ------------------------------------------------------------------ saved-tracks.json

/// Tracks saved explicitly into Abyss (`saved-tracks.json`), keyed by track id.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SavedTracks {
    pub tracks: BTreeMap<u64, Track>,
    /// Ids kept only because a virtual album needs them: they show inside the album, not in the
    /// library's song list. `None` in files written before this was tracked.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub album_only: Option<BTreeSet<u64>>,
}

impl SavedTracks {
    pub fn path() -> PathBuf {
        crate::config::config_dir().join("saved-tracks.json")
    }

    pub fn load() -> Self {
        Self::load_from(&Self::path())
    }

    pub fn load_from(path: &Path) -> Self {
        load_json_tolerant(path, "saved-tracks.json")
    }

    pub fn save(&self) {
        self.save_to(&Self::path());
    }

    pub fn save_to(&self, path: &Path) {
        save_json_atomic(path, self, "saved-tracks.json");
    }

    pub fn contains(&self, id: u64) -> bool {
        self.tracks.contains_key(&id)
    }

    /// Save a snapshot of `track` into Abyss. Returns `true` if added or updated.
    pub fn insert(&mut self, track: Track) -> bool {
        let promoted = self.keep(track.id);
        self.store(track) || promoted
    }

    /// Store `track` as a member of a virtual album. A track the user had already saved stays saved.
    pub fn insert_for_album(&mut self, track: Track) {
        if track.id != 0 && !self.contains(track.id) {
            self.album_only.get_or_insert_default().insert(track.id);
        }
        self.store(track);
    }

    pub fn is_album_only(&self, id: u64) -> bool {
        self.album_only.as_ref().is_some_and(|s| s.contains(&id))
    }

    /// Treat `id` as saved by the user. Returns `true` if it was there only for an album.
    pub fn keep(&mut self, id: u64) -> bool {
        self.album_only.as_mut().is_some_and(|s| s.remove(&id))
    }

    /// Files written before `album_only` existed: take the current album members as album-only.
    pub fn adopt_album_members(&mut self, members: &HashMap<u64, u64>) {
        if self.album_only.is_none() {
            self.album_only = Some(self.tracks.keys().copied().filter(|id| members.contains_key(id)).collect());
        }
    }

    fn store(&mut self, mut track: Track) -> bool {
        if track.id == 0 {
            return false;
        }
        if track.added.is_none() {
            track.added = Some(crate::local::now_stamp());
        }
        let changed = self.tracks.get(&track.id) != Some(&track);
        self.tracks.insert(track.id, track);
        changed
    }

    /// Remove a saved track from Abyss. Returns `true` if it was present.
    pub fn remove(&mut self, id: u64) -> bool {
        self.keep(id);
        self.tracks.remove(&id).is_some()
    }

    /// All saved track snapshots in deterministic order (newest `added` first, then id).
    pub fn list(&self) -> Vec<Track> {
        let mut out: Vec<Track> = self.tracks.values().cloned().collect();
        out.sort_by(|a, b| b.added.cmp(&a.added).then(a.id.cmp(&b.id)));
        out
    }
}

// ------------------------------------------------------------------ metadata-overrides.json

/// Per-track metadata overlay stored by Abyss. Only fields changed by the user are `Some`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TrackOverride {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artist: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub album: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub album_artist: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub track_number: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disc_number: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub year: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cover: Option<String>,
}

impl TrackOverride {
    pub fn is_empty(&self) -> bool {
        self.title.is_none()
            && self.artist.is_none()
            && self.album.is_none()
            && self.album_artist.is_none()
            && self.track_number.is_none()
            && self.disc_number.is_none()
            && self.year.is_none()
            && self.cover.is_none()
    }
}

/// Editable fields shown in the "Edit info…" dialog.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OverrideDraft {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub album_artist: String,
    pub track_number: String,
    pub disc_number: String,
    pub year: String,
    pub cover: String,
}

impl OverrideDraft {
    /// Prefill the edit dialog from the track (already overlaid) and any stored override.
    pub fn from_track(track: &Track, existing: Option<&TrackOverride>) -> Self {
        let cover = existing
            .and_then(|o| o.cover.as_deref())
            .map(display_cover)
            .or_else(|| track.album.as_ref().and_then(|a| a.cover.as_deref()).map(display_cover))
            .unwrap_or_default();
        let album_artist = existing
            .and_then(|o| o.album_artist.clone())
            .unwrap_or_else(|| track.artists.first().map(|a| a.name.clone()).unwrap_or_default());
        Self {
            title: track.display_title(),
            artist: track.artist_names(),
            album: track.album.as_ref().map(|a| a.title.clone()).unwrap_or_default(),
            album_artist,
            track_number: if track.track_number > 0 { track.track_number.to_string() } else { String::new() },
            disc_number: if track.volume_number > 0 { track.volume_number.to_string() } else { String::new() },
            year: existing.and_then(|o| o.year.clone()).unwrap_or_default(),
            cover,
        }
    }

    /// Compute the minimal [`TrackOverride`] containing only fields that differ from `base`
    /// (the track's un-overridden source data) or that are explicitly set (album_artist, year).
    pub fn diff_against(&self, base: &Track, existing: Option<&TrackOverride>) -> TrackOverride {
        let mut ov = TrackOverride::default();

        let title = self.title.trim();
        if !title.is_empty() && title != base.display_title().trim() {
            ov.title = Some(title.to_string());
        }

        let artists: Vec<String> = self.artist.split(',').map(str::trim).filter(|s| !s.is_empty()).map(str::to_string).collect();
        let base_artists: Vec<&str> = base.artists.iter().map(|a| a.name.trim()).filter(|s| !s.is_empty()).collect();
        let artists_differ = artists.len() != base_artists.len() || artists.iter().zip(&base_artists).any(|(a, b)| a != b);
        if !artists.is_empty() && artists_differ {
            ov.artist = Some(artists);
        }

        let album = self.album.trim();
        let base_album = base.album.as_ref().map(|a| a.title.trim()).unwrap_or("");
        if !album.is_empty() && (album != base_album || existing.and_then(|o| o.album.as_deref()).is_some()) {
            ov.album = Some(album.to_string());
        }

        let album_artist = self.album_artist.trim();
        let default_album_artist = ov
            .artist
            .as_ref()
            .and_then(|v| v.first())
            .map(String::as_str)
            .or_else(|| base.artists.first().map(|a| a.name.as_str()))
            .unwrap_or("")
            .trim();
        if !album_artist.is_empty() && (album_artist != default_album_artist || ov.album.is_some()) {
            ov.album_artist = Some(album_artist.to_string());
        }

        if let Ok(n) = self.track_number.trim().parse::<u32>() {
            if n > 0 && n != base.track_number {
                ov.track_number = Some(n);
            }
        }

        if let Ok(d) = self.disc_number.trim().parse::<u32>() {
            if d > 0 && d != base.volume_number {
                ov.disc_number = Some(d);
            }
        }

        let year = self.year.trim();
        if !year.is_empty() {
            ov.year = Some(year.to_string());
        }

        let cover_norm = normalize_cover(&self.cover);
        let base_cover = base.album.as_ref().and_then(|a| a.cover.as_deref()).unwrap_or("");
        if !cover_norm.is_empty() && cover_norm != base_cover {
            ov.cover = Some(cover_norm);
        }

        ov
    }
}

/// Per-album metadata override for real albums (TIDAL / YT / Local) in `metadata-overrides.json`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AlbumOverride {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub album_artist: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub year: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cover: Option<String>,
}

impl AlbumOverride {
    pub fn is_empty(&self) -> bool {
        self.title.is_none() && self.album_artist.is_none() && self.year.is_none() && self.cover.is_none()
    }
}

/// Editable fields shown in the "Edit album…" dialog.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AlbumOverrideDraft {
    pub title: String,
    pub album_artist: String,
    pub year: String,
    pub cover: String,
}

impl AlbumOverrideDraft {
    pub fn from_album(album: &Album, existing: Option<&AlbumOverride>) -> Self {
        let cover = existing
            .and_then(|o| o.cover.as_deref())
            .map(display_cover)
            .or_else(|| album.cover.as_deref().map(display_cover))
            .unwrap_or_default();
        let album_artist = existing.and_then(|o| o.album_artist.clone()).unwrap_or_else(|| album.artist_names());
        let year = existing.and_then(|o| o.year.clone()).unwrap_or_else(|| album.year().to_string());
        Self { title: album.title.clone(), album_artist, year, cover }
    }

    /// Minimal [`AlbumOverride`] containing only fields changed relative to `base` (un-overridden album).
    pub fn diff_against(&self, base: &Album) -> AlbumOverride {
        let mut ov = AlbumOverride::default();
        let title = self.title.trim();
        if !title.is_empty() && title != base.title.trim() {
            ov.title = Some(title.to_string());
        }
        let artist = self.album_artist.trim();
        if !artist.is_empty() && artist != base.artist_names().trim() {
            ov.album_artist = Some(artist.to_string());
        }
        let year = self.year.trim();
        if !year.is_empty() && year != base.year().trim() && year != base.release_date.trim() {
            ov.year = Some(year.to_string());
        }
        let cover_norm = normalize_cover(&self.cover);
        let base_cover = base.cover.as_deref().unwrap_or("");
        if !cover_norm.is_empty() && cover_norm != base_cover {
            ov.cover = Some(cover_norm);
        }
        ov
    }
}

/// Persisted map of per-track and per-album overrides (`metadata-overrides.json`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MetadataOverrides {
    pub tracks: BTreeMap<u64, TrackOverride>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub albums: BTreeMap<u64, AlbumOverride>,
}

impl MetadataOverrides {
    pub fn path() -> PathBuf {
        crate::config::config_dir().join("metadata-overrides.json")
    }

    pub fn load() -> Self {
        Self::load_from(&Self::path())
    }

    pub fn load_from(path: &Path) -> Self {
        load_json_tolerant(path, "metadata-overrides.json")
    }

    pub fn save(&self) {
        self.save_to(&Self::path());
    }

    pub fn save_to(&self, path: &Path) {
        save_json_atomic(path, self, "metadata-overrides.json");
    }

    pub fn get(&self, id: u64) -> Option<&TrackOverride> {
        self.tracks.get(&id)
    }

    pub fn set(&mut self, id: u64, ov: TrackOverride) -> bool {
        if ov.is_empty() {
            return self.reset(id);
        }
        let changed = self.tracks.get(&id) != Some(&ov);
        self.tracks.insert(id, ov);
        changed
    }

    pub fn reset(&mut self, id: u64) -> bool {
        self.tracks.remove(&id).is_some()
    }

    pub fn get_album(&self, id: u64) -> Option<&AlbumOverride> {
        self.albums.get(&id)
    }

    pub fn set_album(&mut self, id: u64, ov: AlbumOverride) -> bool {
        if ov.is_empty() {
            return self.reset_album(id);
        }
        let changed = self.albums.get(&id) != Some(&ov);
        self.albums.insert(id, ov);
        changed
    }

    pub fn reset_album(&mut self, id: u64) -> bool {
        self.albums.remove(&id).is_some()
    }

    /// Apply album-level overrides to `album` in place without touching its playback ids.
    pub fn apply_album(&self, album: &mut Album) {
        let Some(ov) = self.albums.get(&album.id) else {
            return;
        };
        if let Some(title) = ov.title.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            album.title = title.to_string();
        }
        if let Some(artist) = ov.album_artist.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            let nk = crate::identity::key(artist);
            let existing = std::mem::take(&mut album.artists);
            let matched = existing.into_iter().find(|a| !nk.is_empty() && crate::identity::key(&a.name) == nk);
            album.artists = vec![match matched {
                Some(orig) => ArtistRef { id: orig.id, name: artist.to_string(), source_id: orig.source_id },
                None => ArtistRef { id: 0, name: artist.to_string(), source_id: None },
            }];
        }
        if let Some(year) = ov.year.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            album.release_date = year.to_string();
        }
        if let Some(cover) = ov.cover.as_deref().map(normalize_cover).filter(|s| !s.is_empty()) {
            album.cover = Some(cover);
        }
    }

    /// Apply this overlay map to a single track in place (track override + album-level override
    /// on `track.album` when present). Playback identifiers are never touched.
    pub fn apply(&self, track: &mut Track) {
        let track_ov = self.tracks.get(&track.id);
        // Apply album-level override first so explicit per-track album/cover overrides still win.
        if let Some(album_ref) = &mut track.album {
            if album_ref.id != 0 {
                if let Some(aov) = self.albums.get(&album_ref.id) {
                    if track_ov.and_then(|o| o.album.as_deref()).is_none() {
                        if let Some(title) = aov.title.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                            album_ref.title = title.to_string();
                        }
                    }
                    if track_ov.and_then(|o| o.cover.as_deref()).is_none() {
                        if let Some(cover) = aov.cover.as_deref().map(normalize_cover).filter(|s| !s.is_empty()) {
                            album_ref.cover = Some(cover);
                        }
                    }
                }
            }
        }
        let Some(ov) = track_ov else {
            return;
        };
        if let Some(title) = ov.title.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            track.title = title.to_string();
            track.version = None;
        }
        if let Some(names) = ov.artist.as_ref().filter(|v| !v.is_empty()) {
            let existing = std::mem::take(&mut track.artists);
            track.artists = names
                .iter()
                .map(|name| {
                    let nk = crate::identity::key(name);
                    if let Some(orig) = existing.iter().find(|a| !nk.is_empty() && crate::identity::key(&a.name) == nk) {
                        ArtistRef { id: orig.id, name: name.clone(), source_id: orig.source_id.clone() }
                    } else {
                        ArtistRef { id: 0, name: name.clone(), source_id: None }
                    }
                })
                .collect();
        }
        if ov.album.is_some() || ov.cover.is_some() {
            let album = track.album.get_or_insert_with(|| AlbumRef { id: 0, title: String::new(), cover: None, source_id: None });
            if let Some(title) = ov.album.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                if album.title != title {
                    // Clear provider album id when renamed so clicking does not jump to an unrelated remote album.
                    album.id = 0;
                    album.source_id = None;
                }
                album.title = title.to_string();
            }
            if let Some(cover) = ov.cover.as_deref().map(normalize_cover).filter(|s| !s.is_empty()) {
                album.cover = Some(cover);
            }
        }
        if let Some(n) = ov.track_number.filter(|&n| n > 0) {
            track.track_number = n;
        }
        if let Some(d) = ov.disc_number.filter(|&d| d > 0) {
            track.volume_number = d;
        }
    }
}

// ------------------------------------------------------------------ custom-artists.json

/// An empty (or under-construction) virtual album attached to a custom artist so users
/// can create an album first and add tracks to it later.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct EmptyVirtualAlbum {
    pub title: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub year: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cover: Option<String>,
}

/// Optional user-configured metadata for a custom (virtual) artist (`custom-artists.json`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CustomArtistEntry {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub aliases: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub empty_albums: Vec<EmptyVirtualAlbum>,
}

/// Persisted custom artist extras (`custom-artists.json`), keyed by `identity::key(&name)`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CustomArtists {
    pub artists: BTreeMap<String, CustomArtistEntry>,
}

impl CustomArtists {
    pub fn path() -> PathBuf {
        crate::config::config_dir().join("custom-artists.json")
    }

    pub fn load() -> Self {
        Self::load_from(&Self::path())
    }

    pub fn load_from(path: &Path) -> Self {
        load_json_tolerant(path, "custom-artists.json")
    }

    pub fn save(&self) {
        self.save_to(&Self::path());
    }

    pub fn save_to(&self, path: &Path) {
        save_json_atomic(path, self, "custom-artists.json");
    }

    /// True if `name` is valid for a custom artist (non-empty and not generic like "Various Artists").
    pub fn is_valid_name(name: &str) -> bool {
        let k = crate::identity::key(name);
        !k.is_empty() && !crate::identity::is_generic(&k)
    }

    /// Look up a custom artist entry by canonical name or any of its aliases (`identity::key`).
    pub fn resolve(&self, raw_name: &str) -> Option<(&str, &CustomArtistEntry)> {
        let k = crate::identity::key(raw_name);
        if k.is_empty() {
            return None;
        }
        if let Some((key, entry)) = self.artists.get_key_value(&k) {
            return Some((key.as_str(), entry));
        }
        for (key, entry) in &self.artists {
            if entry.aliases.iter().any(|a| crate::identity::key(a) == k) {
                return Some((key.as_str(), entry));
            }
        }
        None
    }

    /// Map any raw name/alias to `(canonical_key, canonical_display_name)`.
    pub fn canonical_key_and_name(&self, raw_name: &str) -> Option<(String, String)> {
        if let Some((k, entry)) = self.resolve(raw_name) {
            return Some((k.to_string(), entry.name.clone()));
        }
        let k = crate::identity::key(raw_name);
        if k.is_empty() || crate::identity::is_generic(&k) {
            return None;
        }
        Some((k, raw_name.trim().to_string()))
    }

    /// Upsert custom artist extras (name, optional image, aliases). Returns `false` if name is invalid.
    pub fn upsert(&mut self, name: &str, image: Option<String>, aliases: Vec<String>) -> bool {
        let trimmed = name.trim();
        if !Self::is_valid_name(trimmed) {
            return false;
        }
        let k = crate::identity::key(trimmed);
        let norm_img = image.as_deref().map(normalize_cover).filter(|s| !s.is_empty());
        let clean_aliases: Vec<String> = aliases
            .into_iter()
            .map(|a| a.trim().to_string())
            .filter(|a| {
                let ak = crate::identity::key(a);
                !ak.is_empty() && ak != k && !crate::identity::is_generic(&ak)
            })
            .collect();
        let entry = self.artists.entry(k).or_insert_with(|| CustomArtistEntry { name: trimmed.to_string(), ..Default::default() });
        entry.name = trimmed.to_string();
        entry.image = norm_img;
        entry.aliases = clean_aliases;
        true
    }

    /// Add an empty virtual album to `artist_name` (creating the custom artist entry if needed).
    /// Returns `Some(virtual_album_id)` on success.
    pub fn add_empty_album(&mut self, artist_name: &str, title: &str, year: &str, cover: Option<String>) -> Option<u64> {
        let title_t = title.trim();
        let ak = crate::identity::key(title_t);
        if ak.is_empty() {
            return None;
        }
        let (artist_key, canonical_name) = self.canonical_key_and_name(artist_name)?;
        let norm_cover = cover.as_deref().map(normalize_cover).filter(|s| !s.is_empty());
        let entry =
            self.artists.entry(artist_key.clone()).or_insert_with(|| CustomArtistEntry { name: canonical_name, ..Default::default() });
        if let Some(existing) = entry.empty_albums.iter_mut().find(|e| crate::identity::key(&e.title) == ak) {
            existing.title = title_t.to_string();
            if !year.trim().is_empty() {
                existing.year = year.trim().to_string();
            }
            if norm_cover.is_some() {
                existing.cover = norm_cover;
            }
        } else {
            entry.empty_albums.push(EmptyVirtualAlbum { title: title_t.to_string(), year: year.trim().to_string(), cover: norm_cover });
        }
        Some(virtual_album_id(&ak, &artist_key))
    }
}

// ------------------------------------------------------------------ smart clean_title

/// Proposed clean result from [`clean_title`]. Never applied without user confirmation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CleanedTitle {
    pub title: String,
    pub artist: Option<String>,
}

/// Strip YouTube/upload noise suffixes (`(Official Video)`, `[HD]`, `(Remastered 2023)`, `- Topic`, …)
/// and split `Artist - Title` or `Artist「Title」` into a proposed `(artist, title)`.
///
/// Idempotent on its own output: cleaning `result.title` again produces the exact same title
/// and never reduces a title to a bare noise word like `Topic`.
pub fn clean_title(raw_title: &str, current_artist: &str) -> CleanedTitle {
    let mut work = strip_all_noise(raw_title);
    let mut artist: Option<String> = None;

    // 1. Try Japanese quote pattern: `Artist「Title」` or `Artist『Title』`
    if let Some((a, t)) = split_jp_quotes(&work) {
        let cleaned_t = strip_all_noise(&t);
        if !cleaned_t.is_empty() && !is_noise_text(&cleaned_t) && !can_split_further(&cleaned_t) {
            artist = Some(clean_artist_name(&a));
            work = cleaned_t;
        }
    } else if let Some((a, t)) = split_artist_dash_title(&work) {
        // 2. Try unambiguous `Artist - Title` / `Artist – Title` / `Artist — Title`
        let cleaned_t = strip_all_noise(&t);
        if !cleaned_t.is_empty() && !is_noise_text(&cleaned_t) && !can_split_further(&cleaned_t) {
            artist = Some(clean_artist_name(&a));
            work = cleaned_t;
        }
    }

    work = strip_all_noise(&work);

    // If no split artist was found, still clean `" - Topic"` off the existing artist if present.
    if artist.is_none() {
        let cleaned_cur = clean_artist_name(current_artist);
        if !cleaned_cur.is_empty() && cleaned_cur != current_artist.trim() {
            artist = Some(cleaned_cur);
        }
    }

    CleanedTitle { title: if work.is_empty() { raw_title.trim().to_string() } else { work }, artist }
}

/// Strip noise brackets, trailing bare noise (including `- Topic`), outer quotes, and dangling
/// separators in a fixed-point loop so repeated runs change nothing.
fn strip_all_noise(s: &str) -> String {
    let mut cur = collapse_spaces(s);
    for _ in 0..8 {
        let next = {
            let mut w = strip_noise_brackets(&cur);
            w = strip_trailing_bare_noise(&w);
            w = strip_dangling_trailing_sep(&w);
            w = collapse_spaces(&w);
            w = strip_outer_quotes(&w);
            collapse_spaces(&w)
        };
        if next == cur {
            break;
        }
        cur = next;
    }
    cur
}

fn strip_dangling_trailing_sep(s: &str) -> String {
    let mut cur = s.trim().to_string();
    loop {
        let mut changed = false;
        for sep in [" |", " //", " -", " –", " —", " ―"] {
            if let Some(left) = cur.strip_suffix(sep) {
                let left_t = left.trim();
                if !left_t.is_empty() {
                    cur = left_t.to_string();
                    changed = true;
                    break;
                }
            }
        }
        if !changed {
            break;
        }
    }
    cur
}

fn can_split_further(s: &str) -> bool {
    split_jp_quotes(s).is_some() || split_artist_dash_title(s).is_some()
}

fn clean_artist_name(raw: &str) -> String {
    let mut s = raw.trim().to_string();
    for suffix in [" - Topic", " – Topic", " — Topic", " - topic", " – topic"] {
        if let Some(stripped) = s.strip_suffix(suffix) {
            s = stripped.trim().to_string();
        }
    }
    s
}

fn collapse_spaces(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn strip_outer_quotes(s: &str) -> String {
    let t = s.trim();
    for (open, close) in [('"', '"'), ('「', '」'), ('『', '』')] {
        if let Some(inner) = t.strip_prefix(open).and_then(|x| x.strip_suffix(close)) {
            let inner = inner.trim();
            if !inner.is_empty() && !inner.contains(close) {
                return inner.to_string();
            }
        }
    }
    t.to_string()
}

fn split_jp_quotes(s: &str) -> Option<(String, String)> {
    for (open, close) in [('「', '」'), ('『', '』')] {
        let start = s.find(open)?;
        let rest = &s[start + open.len_utf8()..];
        let end = rest.find(close)?;
        let left = s[..start].trim().trim_end_matches(['/', '／', '-', '–', '—', ':']).trim();
        let inner = rest[..end].trim();
        let after = rest[end + close.len_utf8()..].trim();
        if !left.is_empty() && !inner.is_empty() && (after.is_empty() || is_noise_text(after)) {
            return Some((left.to_string(), inner.to_string()));
        }
    }
    None
}

fn count_dash_seps(s: &str) -> usize {
    [" - ", " – ", " — ", " ― "].iter().map(|sep| s.matches(sep).count()).sum()
}

fn split_artist_dash_title(s: &str) -> Option<(String, String)> {
    // Only split when there is a single unambiguous separator so multi-dash titles are not
    // successively chipped away on repeated runs.
    if count_dash_seps(s) != 1 {
        return None;
    }
    for sep in [" - ", " – ", " — ", " ― "] {
        if let Some((left, right)) = s.split_once(sep) {
            let left = left.trim();
            let right = right.trim();
            if left.is_empty() || right.is_empty() {
                continue;
            }
            if is_noise_text(right) {
                continue;
            }
            return Some((left.to_string(), right.to_string()));
        }
    }
    None
}

fn strip_trailing_bare_noise(s: &str) -> String {
    let mut cur = s.trim().to_string();
    loop {
        let mut changed = false;
        for sep in [" | ", " // ", " - ", " – ", " — "] {
            if let Some((left, right)) = cur.rsplit_once(sep) {
                let left_t = left.trim();
                let right_t = right.trim();
                if !left_t.is_empty() && is_noise_text(right_t) {
                    cur = left_t.to_string();
                    changed = true;
                    break;
                }
            }
        }
        if !changed {
            break;
        }
    }
    cur
}

fn strip_noise_brackets(s: &str) -> String {
    let pairs = [('(', ')'), ('[', ']'), ('（', '）'), ('【', '】'), ('［', '］')];
    let mut out = String::with_capacity(s.len());
    let mut chars = s.char_indices().peekable();
    while let Some((idx, ch)) = chars.next() {
        if let Some(&(_, close)) = pairs.iter().find(|&&(o, _)| o == ch) {
            // Find matching closing bracket on the same nesting level.
            let mut depth = 1usize;
            let mut end_idx = None;
            let content_start = idx + ch.len_utf8();
            for (rel, sc) in s[content_start..].char_indices() {
                if sc == ch {
                    depth += 1;
                } else if sc == close {
                    depth -= 1;
                    if depth == 0 {
                        end_idx = Some(content_start + rel);
                        break;
                    }
                }
            }
            if let Some(close_at) = end_idx {
                let inner = &s[content_start..close_at];
                if is_noise_text(inner) {
                    // Advance outer iterator past `close_at`.
                    let skip_until = close_at + close.len_utf8();
                    while chars.peek().is_some_and(|&(i, _)| i < skip_until) {
                        chars.next();
                    }
                    continue;
                }
            }
        }
        out.push(ch);
    }
    out
}

fn is_noise_text(raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return true;
    }
    let lower = trimmed.to_ascii_lowercase();
    // Never strip featuring credits, acoustic/live versions, or remixes.
    if lower.starts_with("feat") || lower.starts_with("ft.") || lower.starts_with("ft ") || lower.starts_with("with ") {
        return false;
    }
    const EXACT: &[&str] = &[
        "official",
        "official audio",
        "official video",
        "official music video",
        "official lyric video",
        "official lyrics",
        "official visualizer",
        "official visualiser",
        "official mv",
        "official pv",
        "official hd video",
        "official 4k video",
        "music video",
        "lyric video",
        "lyrics",
        "lyrics video",
        "with lyrics",
        "audio",
        "audio only",
        "full audio",
        "full version",
        "visualizer",
        "visualiser",
        "mv",
        "m/v",
        "pv",
        "hd",
        "hq",
        "4k",
        "uhd",
        "1080p",
        "720p",
        "60fps",
        "explicit",
        "clean",
        "clean version",
        "remaster",
        "remastered",
        "topic",
        "auto-generated by youtube",
        "video oficial",
        "audio oficial",
        "letra",
        "con letra",
        "公式",
        "ミュージックビデオ",
        "公式mv",
    ];
    if EXACT.contains(&lower.as_str()) {
        return true;
    }
    // Pure noise / resolution / remaster tag combos like "HD 1080p", "2024 Remaster", "2020 Digital Remaster".
    let tokens: Vec<&str> = lower.split(|c: char| c.is_whitespace() || matches!(c, '/' | '|' | '-')).filter(|t| !t.is_empty()).collect();
    !tokens.is_empty()
        && tokens.iter().all(|t| {
            matches!(
                *t,
                "official"
                    | "music"
                    | "video"
                    | "audio"
                    | "lyric"
                    | "lyrics"
                    | "visualizer"
                    | "visualiser"
                    | "mv"
                    | "pv"
                    | "hd"
                    | "hq"
                    | "4k"
                    | "uhd"
                    | "1080p"
                    | "720p"
                    | "60fps"
                    | "remaster"
                    | "remastered"
                    | "digital"
                    | "oficial"
                    | "full"
                    | "only"
                    | "version"
                    | "topic"
            ) || (t.len() == 4 && t.chars().all(|c| c.is_ascii_digit()))
        })
}

// ------------------------------------------------------------------ virtual albums

/// Output of [`build_virtual_albums`]: virtual albums, their ordered pages, and track -> album map.
#[derive(Debug, Clone, Default)]
pub struct VirtualAlbums {
    pub albums: Vec<Album>,
    pub pages: HashMap<u64, (Album, Vec<Track>)>,
    pub track_to_album: HashMap<u64, u64>,
}

/// Group 2+ saved tracks (plus any empty virtual albums registered in `custom_artists`)
/// that share an overridden album title and album artist into virtual albums ready for
/// Library → Albums and [`crate::identity::merge_albums`].
pub fn build_virtual_albums(saved_overlaid: &[Track], overrides: &MetadataOverrides, custom_artists: &CustomArtists) -> VirtualAlbums {
    let mut buckets: BTreeMap<(String, String), Vec<Track>> = BTreeMap::new();
    let mut display_names: HashMap<(String, String), (String, String)> = HashMap::new();
    let mut registered_meta: HashMap<(String, String), EmptyVirtualAlbum> = HashMap::new();

    // Seed registered empty virtual albums (so 0-track and 1-track albums persist on the artist page).
    for (artist_key, entry) in &custom_artists.artists {
        for ea in &entry.empty_albums {
            let ak = crate::identity::key(&ea.title);
            if ak.is_empty() {
                continue;
            }
            let gk = (ak, artist_key.clone());
            display_names.entry(gk.clone()).or_insert_with(|| (ea.title.clone(), entry.name.clone()));
            registered_meta.entry(gk.clone()).or_insert_with(|| ea.clone());
            buckets.entry(gk).or_default();
        }
    }

    for track in saved_overlaid {
        let Some(ov) = overrides.get(track.id) else {
            continue;
        };
        let Some(album_title) = ov.album.as_deref().map(str::trim).filter(|s| !s.is_empty()) else {
            continue;
        };
        let album_key = crate::identity::key(album_title);
        if album_key.is_empty() {
            continue;
        }
        let raw_artist = ov
            .album_artist
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or_else(|| track.artists.first().map(|a| a.name.trim()).filter(|s| !s.is_empty()))
            .unwrap_or("");
        let (artist_key, album_artist) = match custom_artists.canonical_key_and_name(raw_artist) {
            Some((k, name)) => (k, name),
            None => (crate::identity::key(raw_artist), raw_artist.to_string()),
        };
        let group_key = (album_key, artist_key);
        display_names.entry(group_key.clone()).or_insert_with(|| (album_title.to_string(), album_artist));
        buckets.entry(group_key).or_default().push(track.clone());
    }

    let mut albums = Vec::new();
    let mut pages = HashMap::new();
    let mut track_to_album = HashMap::new();

    for (group_key, mut members) in buckets {
        let reg = registered_meta.get(&group_key);
        if members.len() < 2 && reg.is_none() {
            continue;
        }
        // Order tracks by disc, track_number (0 goes last), then title and id for stability.
        members.sort_by(|a, b| {
            let na = if a.track_number == 0 { u32::MAX } else { a.track_number };
            let nb = if b.track_number == 0 { u32::MAX } else { b.track_number };
            a.volume_number
                .cmp(&b.volume_number)
                .then(na.cmp(&nb))
                .then(crate::identity::key(&a.title).cmp(&crate::identity::key(&b.title)))
                .then(a.id.cmp(&b.id))
        });

        let (title, artist_name) = display_names.remove(&group_key).unwrap_or_default();
        let id = virtual_album_id(&group_key.0, &group_key.1);

        // Source is the shared source of its tracks, or Local when empty or spanning multiple sources.
        let source = match members.first() {
            Some(first) => {
                let first_src = first.effective_source();
                if members.iter().all(|t| t.effective_source() == first_src) {
                    first_src
                } else {
                    Source::Local
                }
            }
            None => Source::Local,
        };

        // Cover: first explicit override cover, else registered empty-album cover, else first track's cover.
        let cover = members
            .iter()
            .find_map(|t| overrides.get(t.id).and_then(|o| o.cover.as_deref()).map(normalize_cover).filter(|s| !s.is_empty()))
            .or_else(|| reg.and_then(|r| r.cover.clone()).filter(|s| !s.is_empty()))
            .or_else(|| members.iter().find_map(|t| t.album.as_ref().and_then(|a| a.cover.clone()).filter(|s| !s.is_empty())));

        // Year: first explicit override year among the tracks, else registered empty-album year.
        let release_date = members
            .iter()
            .find_map(|t| overrides.get(t.id).and_then(|o| o.year.as_deref()).map(str::trim).filter(|s| !s.is_empty()))
            .or_else(|| reg.map(|r| r.year.as_str()).filter(|s| !s.is_empty()))
            .unwrap_or("")
            .to_string();

        // Link artist ref to the custom virtual artist id when valid, preserving any real matching id if present.
        let artists = if !artist_name.is_empty() {
            let ak = &group_key.1;
            let matched = members
                .iter()
                .flat_map(|t| &t.artists)
                .find(|a| !ak.is_empty() && crate::identity::key(&a.name) == *ak && a.id != 0)
                .cloned();
            let linked = match matched {
                Some(orig) => orig,
                None if !ak.is_empty() && !crate::identity::is_generic(ak) => {
                    ArtistRef { id: virtual_artist_id(ak), name: artist_name, source_id: None }
                }
                None => ArtistRef { id: 0, name: artist_name, source_id: None },
            };
            vec![linked]
        } else {
            members.first().map(|t| t.artists.clone()).unwrap_or_default()
        };

        let duration: u32 = members.iter().map(|t| t.duration).sum();
        let explicit = members.iter().any(|t| t.explicit);
        let album_ref = AlbumRef { id, title: title.clone(), cover: cover.clone(), source_id: None };
        for t in &mut members {
            t.album = Some(album_ref.clone());
            track_to_album.insert(t.id, id);
        }

        let album = Album {
            id,
            title,
            cover,
            artists,
            release_date,
            number_of_tracks: members.len() as u32,
            duration,
            kind: "ALBUM".into(),
            explicit,
            tags: Vec::new(),
            copyright: String::new(),
            source,
            source_id: None,
        };
        albums.push(album.clone());
        pages.insert(id, (album, members));
    }

    VirtualAlbums { albums, pages, track_to_album }
}

// ------------------------------------------------------------------ custom (virtual) artists

/// Output of [`build_custom_artists`]: virtual artists, their pages, and normalized key -> id map.
#[derive(Debug, Clone, Default)]
pub struct VirtualArtists {
    pub artists: Vec<Artist>,
    pub pages: HashMap<u64, ArtistPage>,
    pub key_to_id: HashMap<String, u64>,
}

/// Derive custom (virtual) artists from saved/overridden tracks, virtual albums, and
/// `custom-artists.json`. Generic/empty names are ignored.
///
/// Every derived custom artist gets a deterministic `VIRTUAL_ARTIST_BIT` id so it appears in
/// Library → Artists and merges automatically with any real artist sharing the same
/// `identity::key` inside [`crate::identity::merge_artists`].
pub fn build_custom_artists(
    saved_overlaid: &[Track],
    virtual_albums: &VirtualAlbums,
    overrides: &MetadataOverrides,
    custom_artists: &CustomArtists,
) -> VirtualArtists {
    let mut names: BTreeMap<String, String> = BTreeMap::new();
    let mut albums_by_artist: HashMap<String, Vec<Album>> = HashMap::new();
    let mut loose_by_artist: HashMap<String, Vec<Track>> = HashMap::new();
    let mut sources_by_artist: HashMap<String, Vec<Source>> = HashMap::new();

    // 1. Seed persisted custom artists (only valid non-generic names).
    for (k, entry) in &custom_artists.artists {
        if !k.is_empty() && !crate::identity::is_generic(k) {
            names.insert(k.clone(), entry.name.clone());
        }
    }

    // 2. Collect virtual albums under their canonical album artist.
    for al in &virtual_albums.albums {
        let Some(raw_name) = al.artists.first().map(|a| a.name.as_str()) else {
            continue;
        };
        let Some((k, display)) = custom_artists.canonical_key_and_name(raw_name) else {
            continue;
        };
        names.entry(k.clone()).or_insert(display);
        albums_by_artist.entry(k.clone()).or_default().push(al.clone());
        sources_by_artist.entry(k).or_default().push(al.effective_source());
    }

    // 3. Collect saved tracks (and tracks with explicit artist/album_artist overrides) without a virtual album.
    let mut seen_loose: HashMap<String, std::collections::HashSet<u64>> = HashMap::new();
    for track in saved_overlaid {
        let in_va = virtual_albums.track_to_album.contains_key(&track.id);
        let ov = overrides.get(track.id);
        let mut candidate_names: Vec<&str> = Vec::new();
        if let Some(ov) = ov {
            if let Some(aa) = ov.album_artist.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                candidate_names.push(aa);
            }
            if let Some(list) = &ov.artist {
                for a in list {
                    let t = a.trim();
                    if !t.is_empty() {
                        candidate_names.push(t);
                    }
                }
            }
        }
        // Only derive a custom artist from a track when its artist or album_artist was explicitly
        // overridden (or matches an existing custom artist / alias), avoiding bogus uploader pages.
        if candidate_names.is_empty() {
            for a in &track.artists {
                if custom_artists.resolve(&a.name).is_some() {
                    candidate_names.push(&a.name);
                }
            }
        }
        for raw_name in candidate_names {
            let Some((k, display)) = custom_artists.canonical_key_and_name(raw_name) else {
                continue;
            };
            names.entry(k.clone()).or_insert(display);
            sources_by_artist.entry(k.clone()).or_default().push(track.effective_source());
            if !in_va && seen_loose.entry(k.clone()).or_default().insert(track.id) {
                loose_by_artist.entry(k).or_default().push(track.clone());
            }
        }
    }

    let mut artists = Vec::new();
    let mut pages = HashMap::new();
    let mut key_to_id = HashMap::new();

    for (k, display_name) in names {
        let id = virtual_artist_id(&k);
        let mut albums = albums_by_artist.remove(&k).unwrap_or_default();
        albums
            .sort_by(|a, b| b.release_date.cmp(&a.release_date).then(crate::identity::key(&a.title).cmp(&crate::identity::key(&b.title))));
        let mut loose = loose_by_artist.remove(&k).unwrap_or_default();
        loose.sort_by(|a, b| crate::identity::key(&a.title).cmp(&crate::identity::key(&b.title)).then(a.id.cmp(&b.id)));

        let srcs = sources_by_artist.remove(&k).unwrap_or_default();
        let source = match srcs.first().copied() {
            Some(first) if srcs.iter().all(|&s| s == first) => first,
            _ => Source::Local,
        };

        let picture = custom_artists
            .artists
            .get(&k)
            .and_then(|e| e.image.as_deref())
            .map(normalize_cover)
            .filter(|s| !s.is_empty())
            .or_else(|| albums.iter().find_map(|a| a.cover.clone()).filter(|s| !s.is_empty()))
            .or_else(|| loose.iter().find_map(|t| t.cover(640)).filter(|s| !s.is_empty()));

        let artist = Artist { id, name: display_name, picture, source, source_id: None };
        let page = ArtistPage {
            artist: artist.clone(),
            top_tracks: loose,
            albums,
            singles: Vec::new(),
            appears_on: Vec::new(),
            similar: Vec::new(),
            bio: None,
        };
        key_to_id.insert(k, id);
        artists.push(artist);
        pages.insert(id, page);
    }

    VirtualArtists { artists, pages, key_to_id }
}

// ------------------------------------------------------------------ navigation resolution

/// Resolution result for "View artist" on a track:
/// - `primary`: where "View artist" navigates (custom artist page when overridden, else real artist).
/// - `original`: optional secondary entry `"View original artist (<name>)"` when the track's artist
///   was overridden and the raw track had a distinct real artist id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtistNavTargets {
    pub primary: Option<ItemId>,
    pub original: Option<(String, ItemId)>,
}

pub fn resolve_artist_target(
    track: &Track,
    raw: &Track,
    overrides: &MetadataOverrides,
    custom_artists: &CustomArtists,
    virtual_key_to_id: &HashMap<String, u64>,
) -> ArtistNavTargets {
    let ov = overrides.get(track.id);
    let was_overridden = ov.is_some_and(|o| o.artist.is_some() || o.album_artist.is_some());

    // Resolve primary target: prefer explicit artist / album_artist override -> custom artist page.
    let mut primary: Option<ItemId> = None;
    let override_name = ov
        .and_then(|o| o.artist.as_ref().and_then(|v| v.first()).map(String::as_str))
        .or_else(|| ov.and_then(|o| o.album_artist.as_deref()))
        .map(str::trim)
        .filter(|s| !s.is_empty());

    if let Some(name) = override_name {
        if let Some((canon_key, _)) = custom_artists.canonical_key_and_name(name) {
            if let Some(&va_id) = virtual_key_to_id.get(&canon_key) {
                primary = Some(ItemId::Virtual(va_id));
            }
        }
    }
    if primary.is_none() {
        if let Some(first) = track.artists.first() {
            if let Some((canon_key, _)) = custom_artists.canonical_key_and_name(&first.name) {
                if let Some(&va_id) = virtual_key_to_id.get(&canon_key) {
                    if first.item_id().is_empty() || is_virtual_artist_id(first.id) {
                        primary = Some(ItemId::Virtual(va_id));
                    }
                }
            }
        }
    }
    if primary.is_none() {
        primary = track.artists.first().map(ArtistRef::item_id).filter(|id| !id.is_empty());
    }

    // Secondary entry: "View original artist (<uploader>)" when overridden and raw track had a distinct real artist.
    let original = if was_overridden {
        raw.artists.first().and_then(|orig| {
            let orig_id = orig.item_id();
            if orig_id.is_empty() || Some(&orig_id) == primary.as_ref() {
                None
            } else {
                Some((orig.name.clone(), orig_id))
            }
        })
    } else {
        None
    };

    ArtistNavTargets { primary, original }
}

// ------------------------------------------------------------------ mutations (rename, delete, bulk edit)

/// Returned by [`bulk_edit_virtual_album`] when renaming a virtual album collides with
/// another existing virtual album of the same artist and `confirm_merge` is `false`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenameCollision {
    pub existing_title: String,
    pub existing_tracks: usize,
    pub target_album_id: u64,
}

/// Bulk-edit a virtual album's title, album artist, year, and cover across all of its member
/// tracks in one step, enforcing a rename-merge guard when `confirm_merge` is false.
/// Returns `Ok(new_virtual_album_id)` or `Err(RenameCollision)`.
#[allow(clippy::too_many_arguments)]
pub fn bulk_edit_virtual_album(
    old_album_id: u64,
    member_ids: &[u64],
    old_title: &str,
    old_artist: &str,
    new_title: &str,
    new_artist: &str,
    new_year: &str,
    new_cover: &str,
    confirm_merge: bool,
    existing_pages: &HashMap<u64, (Album, Vec<Track>)>,
    overrides: &mut MetadataOverrides,
    custom_artists: &mut CustomArtists,
) -> Result<u64, RenameCollision> {
    let new_title_t = new_title.trim();
    let new_artist_t = new_artist.trim();
    let new_ak = crate::identity::key(new_title_t);
    let (new_artist_key, canonical_artist) = match custom_artists.canonical_key_and_name(new_artist_t) {
        Some((k, n)) => (k, n),
        None => (crate::identity::key(new_artist_t), new_artist_t.to_string()),
    };
    let target_id = virtual_album_id(&new_ak, &new_artist_key);

    if target_id != old_album_id && !confirm_merge {
        if let Some((existing, tracks)) = existing_pages.get(&target_id) {
            return Err(RenameCollision {
                existing_title: existing.title.clone(),
                existing_tracks: tracks.len(),
                target_album_id: target_id,
            });
        }
    }

    let norm_cover = normalize_cover(new_cover);
    let year_t = new_year.trim();

    // If merging into an existing virtual album, append track numbers after its existing tracks.
    let track_offset: u32 = if target_id != old_album_id {
        existing_pages.get(&target_id).map(|(_, ts)| ts.iter().map(|t| t.track_number).max().unwrap_or(ts.len() as u32)).unwrap_or(0)
    } else {
        0
    };

    for (idx, &tid) in member_ids.iter().enumerate() {
        let mut ov = overrides.get(tid).cloned().unwrap_or_default();
        ov.album = Some(new_title_t.to_string());
        if !canonical_artist.is_empty() {
            ov.album_artist = Some(canonical_artist.clone());
        } else {
            ov.album_artist = None;
        }
        ov.year = (!year_t.is_empty()).then(|| year_t.to_string());
        ov.cover = (!norm_cover.is_empty()).then(|| norm_cover.clone());
        if track_offset > 0 {
            ov.track_number = Some(track_offset + idx as u32 + 1);
        }
        overrides.set(tid, ov);
    }

    // Update any matching registered empty album entry.
    let old_ak = crate::identity::key(old_title);
    let old_artist_key =
        custom_artists.canonical_key_and_name(old_artist).map(|(k, _)| k).unwrap_or_else(|| crate::identity::key(old_artist));
    let mut had_registered = false;
    if let Some(entry) = custom_artists.artists.get_mut(&old_artist_key) {
        let before = entry.empty_albums.len();
        entry.empty_albums.retain(|e| crate::identity::key(&e.title) != old_ak);
        had_registered = entry.empty_albums.len() != before;
    }
    if had_registered || member_ids.len() < 2 {
        let _ = custom_artists.add_empty_album(&canonical_artist, new_title_t, year_t, (!norm_cover.is_empty()).then_some(norm_cover));
    }

    Ok(target_id)
}

/// Remove a single track from its virtual album by dropping only its `album` and `track_number`
/// overrides (the track remains saved in `saved-tracks.json` with its title/artist intact).
pub fn remove_track_from_virtual_album(track_id: u64, overrides: &mut MetadataOverrides) -> bool {
    let Some(mut ov) = overrides.get(track_id).cloned() else {
        return false;
    };
    if ov.album.is_none() && ov.track_number.is_none() {
        return false;
    }
    ov.album = None;
    ov.track_number = None;
    overrides.set(track_id, ov);
    true
}

/// Delete a virtual album from Abyss's local overlay without touching any remote
/// service account.
///
/// - When `also_delete_tracks` is `false` ("album only"): strips `album`,
///   `album_artist`, `track_number`, and `disc_number` from every member track's
///   override while preserving title/artist/year/cover edits, keeps the tracks
///   saved in `saved`, and removes the album from `custom_artists.empty_albums`.
/// - When `also_delete_tracks` is `true` ("album and tracks"): also removes
///   member tracks from `saved` and deletes their overrides completely.
///
/// Returns the deduplicated list of affected track IDs.
#[allow(clippy::too_many_arguments)]
pub fn delete_virtual_album(
    album_id: u64,
    album_title: &str,
    album_artist: &str,
    member_ids: &[u64],
    also_delete_tracks: bool,
    saved: &mut SavedTracks,
    overrides: &mut MetadataOverrides,
    custom_artists: &mut CustomArtists,
) -> Vec<u64> {
    let album_key = crate::identity::key(album_title);
    let artist_key =
        custom_artists.canonical_key_and_name(album_artist).map(|(k, _)| k).unwrap_or_else(|| crate::identity::key(album_artist));

    let mut affected: Vec<u64> = member_ids.to_vec();
    if !album_key.is_empty() {
        for (&tid, track) in &saved.tracks {
            if affected.contains(&tid) {
                continue;
            }
            let Some(ov) = overrides.get(tid) else {
                continue;
            };
            let Some(ov_album) = ov.album.as_deref().map(str::trim).filter(|s| !s.is_empty()) else {
                continue;
            };
            if crate::identity::key(ov_album) != album_key {
                continue;
            }
            let raw_artist = ov
                .album_artist
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .or_else(|| ov.artist.as_ref().and_then(|v| v.first()).map(|s| s.trim()).filter(|s| !s.is_empty()))
                .or_else(|| track.artists.first().map(|a| a.name.trim()).filter(|s| !s.is_empty()))
                .unwrap_or("");
            let track_artist_key =
                custom_artists.canonical_key_and_name(raw_artist).map(|(k, _)| k).unwrap_or_else(|| crate::identity::key(raw_artist));
            if track_artist_key == artist_key {
                affected.push(tid);
            }
        }
    }
    affected.sort_unstable();
    affected.dedup();

    for &tid in &affected {
        if also_delete_tracks {
            saved.remove(tid);
            overrides.tracks.remove(&tid);
        } else if let Some(mut ov) = overrides.get(tid).cloned() {
            // "Album only" keeps the songs, so from here on they are ordinary saved tracks.
            saved.keep(tid);
            ov.album = None;
            ov.album_artist = None;
            ov.track_number = None;
            ov.disc_number = None;
            overrides.set(tid, ov);
        }
    }

    if !album_key.is_empty() {
        let raw_artist_key = crate::identity::key(album_artist);
        for key in [artist_key, raw_artist_key] {
            if let Some(entry) = custom_artists.artists.get_mut(&key) {
                entry.empty_albums.retain(|e| crate::identity::key(&e.title) != album_key);
            }
        }
    }
    overrides.reset_album(album_id);

    affected
}

/// Swap track order inside a virtual album by reassigning sequential `track_number` overrides.
pub fn reorder_virtual_album_tracks(ordered_ids: &[u64], from: usize, to: usize, overrides: &mut MetadataOverrides) -> bool {
    if from >= ordered_ids.len() || to >= ordered_ids.len() || from == to {
        return false;
    }
    let mut ids = ordered_ids.to_vec();
    let moved = ids.remove(from);
    ids.insert(to, moved);
    for (idx, tid) in ids.into_iter().enumerate() {
        let mut ov = overrides.get(tid).cloned().unwrap_or_default();
        ov.track_number = Some((idx + 1) as u32);
        overrides.set(tid, ov);
    }
    true
}

/// Rename a custom artist across `custom-artists.json` and re-key every track/album override
/// referencing the old artist name (or its aliases). Rejects empty or generic names.
/// Returns `Some((new_virtual_artist_id, affected_track_ids))`.
pub fn rename_custom_artist(
    old_name: &str,
    new_name: &str,
    image: Option<String>,
    aliases: Vec<String>,
    overrides: &mut MetadataOverrides,
    custom_artists: &mut CustomArtists,
) -> Option<(u64, Vec<u64>)> {
    let new_trimmed = new_name.trim();
    if !CustomArtists::is_valid_name(new_trimmed) {
        return None;
    }
    let old_key = custom_artists.canonical_key_and_name(old_name).map(|(k, _)| k).unwrap_or_else(|| crate::identity::key(old_name));
    let new_key = crate::identity::key(new_trimmed);

    // Collect old keys (canonical + old aliases) so overrides written under an alias also re-key cleanly.
    let mut old_keys: std::collections::HashSet<String> = std::collections::HashSet::new();
    if !old_key.is_empty() {
        old_keys.insert(old_key.clone());
    }
    let prev_entry = custom_artists.artists.remove(&old_key);
    if let Some(prev) = &prev_entry {
        for a in &prev.aliases {
            let ak = crate::identity::key(a);
            if !ak.is_empty() {
                old_keys.insert(ak);
            }
        }
    }

    // Re-key track overrides.
    let mut affected = Vec::new();
    for (&tid, ov) in &mut overrides.tracks {
        let mut changed = false;
        if let Some(aa) = &mut ov.album_artist {
            if old_keys.contains(&crate::identity::key(aa)) {
                *aa = new_trimmed.to_string();
                changed = true;
            }
        }
        if let Some(artists) = &mut ov.artist {
            for a in artists.iter_mut() {
                if old_keys.contains(&crate::identity::key(a)) {
                    *a = new_trimmed.to_string();
                    changed = true;
                }
            }
        }
        if changed {
            affected.push(tid);
        }
    }

    // Re-key real album overrides too.
    for aov in overrides.albums.values_mut() {
        if let Some(aa) = &mut aov.album_artist {
            if old_keys.contains(&crate::identity::key(aa)) {
                *aa = new_trimmed.to_string();
            }
        }
    }

    // Preserve empty albums when moving/updating the custom artist entry.
    let carried_empty = prev_entry.map(|e| e.empty_albums).unwrap_or_default();
    custom_artists.upsert(new_trimmed, image, aliases);
    if let Some(entry) = custom_artists.artists.get_mut(&new_key) {
        for ea in carried_empty {
            let ek = crate::identity::key(&ea.title);
            if !entry.empty_albums.iter().any(|x| crate::identity::key(&x.title) == ek) {
                entry.empty_albums.push(ea);
            }
        }
    }

    Some((virtual_artist_id(&new_key), affected))
}

/// Delete a custom artist page: removes its entry from `custom-artists.json` and clears ONLY the
/// artist/album grouping overrides belonging to this artist. Tracks remain saved in `saved-tracks.json`
/// and non-grouping overrides on unrelated artists are untouched.
/// Returns affected track ids.
pub fn delete_custom_artist(artist_name: &str, overrides: &mut MetadataOverrides, custom_artists: &mut CustomArtists) -> Vec<u64> {
    let key = custom_artists.canonical_key_and_name(artist_name).map(|(k, _)| k).unwrap_or_else(|| crate::identity::key(artist_name));
    let mut keys: std::collections::HashSet<String> = std::collections::HashSet::new();
    if !key.is_empty() {
        keys.insert(key.clone());
    }
    if let Some(removed) = custom_artists.artists.remove(&key) {
        for a in removed.aliases {
            let ak = crate::identity::key(&a);
            if !ak.is_empty() {
                keys.insert(ak);
            }
        }
    }

    let mut affected = Vec::new();
    let track_ids: Vec<u64> = overrides.tracks.keys().copied().collect();
    for tid in track_ids {
        let Some(mut ov) = overrides.tracks.get(&tid).cloned() else {
            continue;
        };
        let aa_matches = ov.album_artist.as_deref().is_some_and(|aa| keys.contains(&crate::identity::key(aa)));
        let artist_matches = ov.artist.as_ref().is_some_and(|list| list.iter().any(|a| keys.contains(&crate::identity::key(a))));
        if aa_matches || artist_matches {
            if aa_matches {
                ov.album_artist = None;
                ov.album = None;
                ov.track_number = None;
                ov.disc_number = None;
            }
            if artist_matches {
                ov.artist = None;
            }
            overrides.set(tid, ov);
            affected.push(tid);
        }
    }
    affected
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tidal::{yt_hash_id, TrackSourceMeta};

    fn yt_video(vid: &str, title: &str, channel: &str, dur: u32) -> Track {
        Track {
            id: yt_hash_id(vid),
            title: title.into(),
            duration: dur,
            artists: vec![ArtistRef::yt(Some("UCuploader1".into()), channel.into())],
            album: Some(AlbumRef {
                id: 0,
                title: String::new(),
                cover: Some(format!("https://i.ytimg.com/vi/{vid}/hq.jpg")),
                source_id: None,
            }),
            streamable: true,
            source: Source::YtMusic,
            source_id: Some(vid.into()),
            source_meta: Some(TrackSourceMeta { is_video: true, ..Default::default() }),
            ..Default::default()
        }
    }

    #[test]
    fn clean_title_handles_official_video_japanese_and_feat() {
        let r1 = clean_title("Daft Punk - Instant Crush (Official Video)", "DaftPunkVEVO");
        assert_eq!(r1.artist.as_deref(), Some("Daft Punk"));
        assert_eq!(r1.title, "Instant Crush");

        let r2 = clean_title("YOASOBI「アイドル」 Official Music Video", "Ayase / YOASOBI");
        assert_eq!(r2.artist.as_deref(), Some("YOASOBI"));
        assert_eq!(r2.title, "アイドル");

        let r3 = clean_title("米津玄師 - Lemon [MV] (Official Audio)", "Kenshi Yonezu - Topic");
        assert_eq!(r3.artist.as_deref(), Some("米津玄師"));
        assert_eq!(r3.title, "Lemon");

        // Preserves (feat. ...) while stripping noise tags.
        let r4 = clean_title("Get Lucky (feat. Pharrell Williams) (Official Audio) [HD]", "Daft Punk - Topic");
        assert_eq!(r4.title, "Get Lucky (feat. Pharrell Williams)");
        assert_eq!(r4.artist.as_deref(), Some("Daft Punk"));

        // Preserves meaningful subtitles like (Acoustic), strips Remastered year.
        let r5 = clean_title("Ado - うっせぇわ (Acoustic) (2024 Remaster) [4K]", "Ado");
        assert_eq!(r5.artist.as_deref(), Some("Ado"));
        assert_eq!(r5.title, "うっせぇわ (Acoustic)");
    }

    #[test]
    fn overlay_apply_and_reset_keep_original_source_id_intact() {
        let orig = yt_video("vidClean001", "Mili - Rubia (Official Video)", "ProjectMili", 210);
        let mut overrides = MetadataOverrides::default();
        overrides.set(
            orig.id,
            TrackOverride {
                title: Some("Rubia".into()),
                artist: Some(vec!["Mili".into()]),
                album: Some("Honkai OST".into()),
                album_artist: Some("Mili".into()),
                track_number: Some(3),
                disc_number: Some(2),
                year: Some("2021".into()),
                cover: Some(r"C:\Covers\rubia.jpg".into()),
            },
        );

        let mut overlaid = orig.clone();
        overrides.apply(&mut overlaid);
        assert_eq!(overlaid.title, "Rubia");
        assert_eq!(overlaid.artist_names(), "Mili");
        assert_eq!(overlaid.album.as_ref().unwrap().title, "Honkai OST");
        assert_eq!(overlaid.album.as_ref().unwrap().cover.as_deref(), Some(r"local:C:\Covers\rubia.jpg"));
        assert_eq!(overlaid.track_number, 3);
        assert_eq!(overlaid.volume_number, 2);
        // Playback identifiers remain untouched.
        assert_eq!(overlaid.id, orig.id);
        assert_eq!(overlaid.source, Source::YtMusic);
        assert_eq!(overlaid.yt_video_id(), Some("vidClean001"));

        // Reset drops override cleanly.
        assert!(overrides.reset(orig.id));
        let mut fresh = orig.clone();
        overrides.apply(&mut fresh);
        assert_eq!(fresh.title, orig.title);
    }

    #[test]
    fn virtual_album_grouping_orders_tracks_and_merges_with_official_identity() {
        let mut t2 = yt_video("ostVid00002", "OST Track 2", "Uploader", 180);
        let mut t1 = yt_video("ostVid00001", "OST Track 1", "Uploader", 200);
        let mut solo = yt_video("soloVid0001", "Solo Track", "Uploader", 150);

        let mut overrides = MetadataOverrides::default();
        overrides.set(
            t2.id,
            TrackOverride {
                title: Some("Second Song".into()),
                artist: Some(vec!["Mili".into()]),
                album: Some("Miracle Milk".into()),
                album_artist: Some("Mili".into()),
                track_number: Some(2),
                year: Some("2016".into()),
                ..Default::default()
            },
        );
        overrides.set(
            t1.id,
            TrackOverride {
                title: Some("First Song".into()),
                artist: Some(vec!["Mili".into()]),
                album: Some("Miracle Milk".into()),
                album_artist: Some("Mili".into()),
                track_number: Some(1),
                year: Some("2016".into()),
                cover: Some("https://example.com/cover.jpg".into()),
                ..Default::default()
            },
        );
        overrides.set(
            solo.id,
            TrackOverride { album: Some("Single Only Album".into()), album_artist: Some("Mili".into()), ..Default::default() },
        );

        overrides.apply(&mut t2);
        overrides.apply(&mut t1);
        overrides.apply(&mut solo);

        let va_out = build_virtual_albums(&[t2.clone(), t1.clone(), solo], &overrides, &CustomArtists::default());
        let (albums, pages, map) = (va_out.albums, va_out.pages, va_out.track_to_album);
        assert_eq!(albums.len(), 1, "only groups with >= 2 tracks form a virtual album");
        let va = &albums[0];
        assert!(is_virtual_album_id(va.id));
        assert_eq!(va.title, "Miracle Milk");
        assert_eq!(va.source, Source::YtMusic);
        assert_eq!(va.release_date, "2016");
        assert_eq!(va.number_of_tracks, 2);
        assert_eq!(va.duration, 380);
        assert_eq!(va.cover.as_deref(), Some("https://example.com/cover.jpg"));

        let (_, ordered) = &pages[&va.id];
        assert_eq!(ordered[0].title, "First Song");
        assert_eq!(ordered[1].title, "Second Song");
        assert_eq!(map.get(&t1.id), Some(&va.id));
        assert_eq!(map.get(&t2.id), Some(&va.id));

        // Cross-source identity: virtual YT album merges with an official TIDAL album of the same shape,
        // and the saved video track merges with the official TIDAL track of the same song.
        let tidal_album = Album {
            id: 9001,
            title: "Miracle Milk".into(),
            artists: vec![ArtistRef { id: 1, name: "Mili".into(), source_id: None }],
            release_date: "2016-10-12".into(),
            number_of_tracks: 2,
            duration: 381,
            source: Source::Tidal,
            ..Default::default()
        };
        let classes = HashMap::new();
        let links = crate::identity::Links::default();
        let album_groups = crate::identity::merge_albums(vec![tidal_album, va.clone()], &classes, &links);
        assert_eq!(album_groups.len(), 1, "virtual YT album merges with matching TIDAL album");
        assert_eq!(album_groups[0].others.len(), 1);

        let tidal_track = Track {
            id: 5001,
            title: "First Song".into(),
            duration: 201,
            artists: vec![ArtistRef { id: 1, name: "Mili".into(), source_id: None }],
            source: Source::Tidal,
            ..Default::default()
        };
        let twin_albums = std::collections::HashSet::new();
        let track_groups = crate::identity::merge_tracks_with_links(vec![tidal_track, ordered[0].clone()], &classes, &twin_albums, &links);
        assert_eq!(track_groups.len(), 1, "saved overlaid video merges with official TIDAL track");
        assert_eq!(track_groups[0].primary.effective_source(), Source::Tidal);
        assert_eq!(track_groups[0].others[0].effective_source(), Source::YtMusic);
    }

    #[test]
    fn persistence_round_trips_and_recovers_from_corrupt_files() {
        let tmp = tempfile::tempdir().unwrap();
        let saved_path = tmp.path().join("saved-tracks.json");
        let ov_path = tmp.path().join("metadata-overrides.json");

        let mut saved = SavedTracks::default();
        let v = yt_video("persistVid1", "Artist - Song (Official Video)", "Ch", 190);
        assert!(saved.insert(v.clone()));
        saved.save_to(&saved_path);
        let back_saved = SavedTracks::load_from(&saved_path);
        assert_eq!(back_saved.list().len(), 1);
        assert_eq!(back_saved.tracks[&v.id].yt_video_id(), Some("persistVid1"));

        let mut ov = MetadataOverrides::default();
        ov.set(v.id, TrackOverride { title: Some("Song".into()), ..Default::default() });
        ov.save_to(&ov_path);
        let back_ov = MetadataOverrides::load_from(&ov_path);
        assert_eq!(back_ov, ov);

        // Corrupt JSON: starts empty, writes a `.bad` backup, never panics.
        std::fs::write(&saved_path, b"{not valid json!!!").unwrap();
        let recovered = SavedTracks::load_from(&saved_path);
        assert!(recovered.tracks.is_empty());
        assert!(tmp.path().join("saved-tracks.json.bad").exists());

        std::fs::write(&ov_path, b"corrupt").unwrap();
        let recovered_ov = MetadataOverrides::load_from(&ov_path);
        assert!(recovered_ov.tracks.is_empty());
        assert!(recovered_ov.albums.is_empty());
        assert!(tmp.path().join("metadata-overrides.json.bad").exists());

        // CustomArtists + album overrides persistence round-trip & corrupt recovery.
        let ca_path = tmp.path().join("custom-artists.json");
        let mut ca = CustomArtists::default();
        assert!(ca.upsert("Demetori", Some("https://img/d.jpg".into()), vec!["デメトリ".into()]));
        assert!(ca.add_empty_album("Demetori", "Il Mondo Dove e Finito il Tempo", "2008", None).is_some());
        ca.save_to(&ca_path);
        let back_ca = CustomArtists::load_from(&ca_path);
        assert_eq!(back_ca, ca);

        let mut ov2 = MetadataOverrides::default();
        ov2.set_album(
            777,
            AlbumOverride {
                title: Some("Fixed Title".into()),
                album_artist: Some("Demetori".into()),
                year: Some("2009".into()),
                cover: Some(r"C:\Covers\d.png".into()),
            },
        );
        ov2.save_to(&ov_path);
        let back_ov2 = MetadataOverrides::load_from(&ov_path);
        assert_eq!(back_ov2, ov2);

        std::fs::write(&ca_path, b"[broken").unwrap();
        let recovered_ca = CustomArtists::load_from(&ca_path);
        assert!(recovered_ca.artists.is_empty());
        assert!(tmp.path().join("custom-artists.json.bad").exists());
    }

    #[test]
    fn custom_artist_derived_from_overlay_data_and_alias_matching() {
        let mut t1 = yt_video("demVid00001", "Track 1", "Uploader", 210);
        let mut t2 = yt_video("demVid00002", "Track 2", "Uploader", 240);
        let mut loose = yt_video("demVid00003", "Loose Track", "Uploader", 190);

        let mut overrides = MetadataOverrides::default();
        overrides.set(
            t1.id,
            TrackOverride {
                title: Some("Silent Voyage".into()),
                artist: Some(vec!["Demetori".into()]),
                album: Some("曼衍珠汝華".into()),
                album_artist: Some("Demetori".into()),
                track_number: Some(1),
                year: Some("2009".into()),
                ..Default::default()
            },
        );
        overrides.set(
            t2.id,
            TrackOverride {
                title: Some("Crimson Belvedere".into()),
                artist: Some(vec!["デメトリ".into()]),
                album: Some("曼衍珠汝華".into()),
                album_artist: Some("デメトリ".into()),
                track_number: Some(2),
                year: Some("2009".into()),
                ..Default::default()
            },
        );
        overrides.set(
            loose.id,
            TrackOverride { title: Some("Necrofantasia".into()), artist: Some(vec!["デメトリ".into()]), ..Default::default() },
        );

        let mut ca = CustomArtists::default();
        assert!(ca.upsert("Demetori", None, vec!["デメトリ".into()]));

        overrides.apply(&mut t1);
        overrides.apply(&mut t2);
        overrides.apply(&mut loose);

        let saved = vec![t1.clone(), t2.clone(), loose.clone()];
        let va = build_virtual_albums(&saved, &overrides, &ca);
        assert_eq!(va.albums.len(), 1, "alias collapses both tracks into one virtual album");
        assert_eq!(va.albums[0].number_of_tracks, 2);
        assert_eq!(va.albums[0].artists[0].name, "Demetori");
        assert!(is_virtual_artist_id(va.albums[0].artists[0].id));

        let artists = build_custom_artists(&saved, &va, &overrides, &ca);
        assert_eq!(artists.artists.len(), 1, "alias resolves to single canonical custom artist");
        let dem = &artists.artists[0];
        assert_eq!(dem.name, "Demetori");
        assert!(is_virtual_artist_id(dem.id));
        let page = &artists.pages[&dem.id];
        assert_eq!(page.albums.len(), 1);
        assert_eq!(page.top_tracks.len(), 1);
        assert_eq!(page.top_tracks[0].title, "Necrofantasia");
    }

    #[test]
    fn custom_artist_empty_and_generic_names_are_rejected() {
        let mut ca = CustomArtists::default();
        assert!(!ca.upsert("", None, vec![]));
        assert!(!ca.upsert("   ", None, vec![]));
        assert!(!ca.upsert("Various Artists", None, vec![]));
        assert!(!ca.upsert("Unknown Artist", None, vec![]));
        assert!(ca.artists.is_empty());

        let mut t = yt_video("genVid00001", "Song", "Uploader", 120);
        let mut overrides = MetadataOverrides::default();
        overrides.set(
            t.id,
            TrackOverride { artist: Some(vec!["Various Artists".into()]), album_artist: Some("   ".into()), ..Default::default() },
        );
        overrides.apply(&mut t);
        let va = build_virtual_albums(&[t.clone()], &overrides, &ca);
        let derived = build_custom_artists(&[t], &va, &overrides, &ca);
        assert!(derived.artists.is_empty(), "generic or empty names never create custom artist pages");
    }

    #[test]
    fn custom_artist_rename_rekeys_overrides_and_delete_clears_only_grouping() {
        let mut t1 = yt_video("renVid00001", "Raw 1", "Uploader", 200);
        let mut t2 = yt_video("renVid00002", "Raw 2", "Uploader", 210);
        let mut other = yt_video("othVid00001", "Other", "OtherCh", 180);

        let mut saved = SavedTracks::default();
        saved.insert(t1.clone());
        saved.insert(t2.clone());
        saved.insert(other.clone());

        let mut overrides = MetadataOverrides::default();
        overrides.set(
            t1.id,
            TrackOverride {
                title: Some("Song 1".into()),
                artist: Some(vec!["Demetori Old".into()]),
                album: Some("Demo Album".into()),
                album_artist: Some("Demetori Old".into()),
                track_number: Some(1),
                ..Default::default()
            },
        );
        overrides.set(
            t2.id,
            TrackOverride {
                title: Some("Song 2".into()),
                artist: Some(vec!["Demetori Old".into()]),
                album: Some("Demo Album".into()),
                album_artist: Some("Demetori Old".into()),
                track_number: Some(2),
                ..Default::default()
            },
        );
        overrides.set(
            other.id,
            TrackOverride {
                title: Some("Untouched".into()),
                artist: Some(vec!["Other Artist".into()]),
                album: Some("Other Album".into()),
                album_artist: Some("Other Artist".into()),
                ..Default::default()
            },
        );

        let mut ca = CustomArtists::default();
        ca.upsert("Demetori Old", None, vec![]);
        ca.add_empty_album("Demetori Old", "Planned EP", "2025", None);

        // Empty or generic rename must be rejected.
        assert!(rename_custom_artist("Demetori Old", "   ", None, vec![], &mut overrides, &mut ca).is_none());
        assert!(rename_custom_artist("Demetori Old", "Various Artists", None, vec![], &mut overrides, &mut ca).is_none());

        // Valid rename re-keys track overrides, album overrides, and carries empty albums.
        let (new_id, affected) = rename_custom_artist(
            "Demetori Old",
            "Demetori",
            Some("https://img/dem.jpg".into()),
            vec!["デメトリ".into()],
            &mut overrides,
            &mut ca,
        )
        .expect("valid rename");
        assert!(is_virtual_artist_id(new_id));
        assert_eq!(affected.len(), 2);
        assert_eq!(overrides.get(t1.id).unwrap().album_artist.as_deref(), Some("Demetori"));
        assert_eq!(overrides.get(t1.id).unwrap().artist.as_deref(), Some(&["Demetori".to_string()][..]));
        assert_eq!(overrides.get(other.id).unwrap().album_artist.as_deref(), Some("Other Artist"));
        assert!(ca.resolve("Demetori Old").is_none());
        assert_eq!(ca.resolve("デメトリ").unwrap().1.empty_albums.len(), 1);

        // Delete clears ONLY grouping overrides for Demetori; tracks stay saved, title stays, other artist untouched.
        let del_affected = delete_custom_artist("Demetori", &mut overrides, &mut ca);
        assert_eq!(del_affected.len(), 2);
        assert!(ca.resolve("Demetori").is_none());
        assert!(saved.contains(t1.id), "saved tracks stay in saved-tracks.json");
        assert!(saved.contains(t2.id));
        let ov1 = overrides.get(t1.id).unwrap();
        assert_eq!(ov1.title.as_deref(), Some("Song 1"), "track title override preserved");
        assert!(ov1.artist.is_none() && ov1.album_artist.is_none() && ov1.album.is_none() && ov1.track_number.is_none());
        let ov_other = overrides.get(other.id).unwrap();
        assert_eq!(ov_other.album_artist.as_deref(), Some("Other Artist"));
        assert_eq!(ov_other.album.as_deref(), Some("Other Album"));

        overrides.apply(&mut t1);
        overrides.apply(&mut t2);
        overrides.apply(&mut other);
        let va = build_virtual_albums(&[t1, t2, other], &overrides, &ca);
        assert!(va.albums.is_empty());
    }

    #[test]
    fn custom_artist_merges_with_real_artist_of_same_key() {
        let mut t1 = yt_video("miliVid0001", "Song A", "Uploader", 180);
        let mut t2 = yt_video("miliVid0002", "Song B", "Uploader", 190);
        let mut overrides = MetadataOverrides::default();
        for (i, t) in [&mut t1, &mut t2].into_iter().enumerate() {
            overrides.set(
                t.id,
                TrackOverride {
                    artist: Some(vec!["Mili".into()]),
                    album: Some("Unofficial Live".into()),
                    album_artist: Some("Mili".into()),
                    track_number: Some((i + 1) as u32),
                    ..Default::default()
                },
            );
            overrides.apply(t);
        }
        let ca = CustomArtists::default();
        let va = build_virtual_albums(&[t1.clone(), t2.clone()], &overrides, &ca);
        let derived = build_custom_artists(&[t1, t2], &va, &overrides, &ca);
        assert_eq!(derived.artists.len(), 1);
        let custom_mili = derived.artists[0].clone();
        assert!(is_virtual_artist_id(custom_mili.id));

        let real_tidal_mili = Artist { id: 12345, name: "Mili".into(), picture: None, source: Source::Tidal, source_id: None };
        let groups = crate::identity::merge_artists(vec![custom_mili.clone(), real_tidal_mili.clone()], &crate::identity::Links::default());
        assert_eq!(groups.len(), 1, "custom artist merges with real artist of same identity key");
        assert_eq!(groups[0].primary.id, 12345, "real artist leads over virtual artist");
        assert_eq!(groups[0].others.len(), 1);
        assert_eq!(groups[0].others[0].id, custom_mili.id);

        // Even when same source (both YtMusic), real artist leads over virtual artist.
        let real_yt_mili = Artist {
            id: yt_hash_id("UCmiliReal"),
            name: "Mili".into(),
            picture: None,
            source: Source::YtMusic,
            source_id: Some("UCmiliReal".into()),
        };
        let same_src_groups = crate::identity::merge_artists(vec![custom_mili, real_yt_mili.clone()], &crate::identity::Links::default());
        assert_eq!(same_src_groups.len(), 1);
        assert_eq!(same_src_groups[0].primary.id, real_yt_mili.id);
    }

    #[test]
    fn album_override_apply_reset_and_merges_albums_in_identity() {
        let mut overrides = MetadataOverrides::default();
        let orig_yt_album = Album {
            id: yt_hash_id("MPREb_badtitle"),
            title: "Wrong Romaji Title".into(),
            artists: vec![ArtistRef::yt(Some("UCa1".into()), "Mili".into())],
            release_date: "2010".into(),
            number_of_tracks: 10,
            duration: 2400,
            source: Source::YtMusic,
            source_id: Some("MPREb_badtitle".into()),
            ..Default::default()
        };
        let tidal_album = Album {
            id: 4242,
            title: "Miracle Milk".into(),
            artists: vec![ArtistRef { id: 1, name: "Mili".into(), source_id: None }],
            release_date: "2016".into(),
            number_of_tracks: 10,
            duration: 2401,
            source: Source::Tidal,
            ..Default::default()
        };

        overrides.set_album(
            orig_yt_album.id,
            AlbumOverride {
                title: Some("Miracle Milk".into()),
                album_artist: Some("Mili".into()),
                year: Some("2016".into()),
                cover: Some("https://img/mm.jpg".into()),
            },
        );

        let mut edited = orig_yt_album.clone();
        crate::identity::apply_album_overrides(&mut edited, &overrides);
        assert_eq!(edited.title, "Miracle Milk");
        assert_eq!(edited.release_date, "2016");
        assert_eq!(edited.cover.as_deref(), Some("https://img/mm.jpg"));
        // Playback / source identity preserved.
        assert_eq!(edited.id, orig_yt_album.id);
        assert_eq!(edited.source_id, orig_yt_album.source_id);

        // Fixing year via album override allows identity::merge_albums to merge YT + TIDAL!
        let classes = HashMap::new();
        let links = crate::identity::Links::default();
        let before_groups = crate::identity::merge_albums(vec![tidal_album.clone(), orig_yt_album.clone()], &classes, &links);
        assert_eq!(before_groups.len(), 2, "year 2010 vs 2016 does not merge before override");
        let after_groups = crate::identity::merge_albums(vec![tidal_album, edited], &classes, &links);
        assert_eq!(after_groups.len(), 1, "album override feeds identity matching");

        // Reset restores original album cleanly.
        assert!(overrides.reset_album(orig_yt_album.id));
        let mut reset_al = orig_yt_album.clone();
        overrides.apply_album(&mut reset_al);
        assert_eq!(reset_al.title, "Wrong Romaji Title");
        assert_eq!(reset_al.release_date, "2010");
    }

    #[test]
    fn virtual_album_bulk_edit_and_rename_merge_guard() {
        let mut a1 = yt_video("vaEdit0001", "A1", "Ch", 180);
        let mut a2 = yt_video("vaEdit0002", "A2", "Ch", 190);
        let mut b1 = yt_video("vaEdit0003", "B1", "Ch", 200);
        let mut b2 = yt_video("vaEdit0004", "B2", "Ch", 210);

        let mut overrides = MetadataOverrides::default();
        for (i, t) in [&mut a1, &mut a2].into_iter().enumerate() {
            overrides.set(
                t.id,
                TrackOverride {
                    album: Some("Album A".into()),
                    album_artist: Some("Demetori".into()),
                    track_number: Some((i + 1) as u32),
                    ..Default::default()
                },
            );
            overrides.apply(t);
        }
        for (i, t) in [&mut b1, &mut b2].into_iter().enumerate() {
            overrides.set(
                t.id,
                TrackOverride {
                    album: Some("Album B".into()),
                    album_artist: Some("Demetori".into()),
                    track_number: Some((i + 1) as u32),
                    ..Default::default()
                },
            );
            overrides.apply(t);
        }

        let mut ca = CustomArtists::default();
        let va = build_virtual_albums(&[a1.clone(), a2.clone(), b1.clone(), b2.clone()], &overrides, &ca);
        assert_eq!(va.albums.len(), 2);
        let album_a_id = va.track_to_album[&a1.id];
        let album_b_id = va.track_to_album[&b1.id];

        // Renaming Album A -> "Album B" without confirm_merge triggers RenameCollision guard!
        let err = bulk_edit_virtual_album(
            album_a_id,
            &[a1.id, a2.id],
            "Album A",
            "Demetori",
            "Album B",
            "Demetori",
            "2010",
            "",
            false,
            &va.pages,
            &mut overrides,
            &mut ca,
        )
        .unwrap_err();
        assert_eq!(err.existing_title, "Album B");
        assert_eq!(err.existing_tracks, 2);
        assert_eq!(err.target_album_id, album_b_id);
        // No tracks mutated on guard rejection.
        assert_eq!(overrides.get(a1.id).unwrap().album.as_deref(), Some("Album A"));

        // Confirming merge applies bulk edit to all member tracks and appends track numbers.
        let merged_id = bulk_edit_virtual_album(
            album_a_id,
            &[a1.id, a2.id],
            "Album A",
            "Demetori",
            "Album B",
            "Demetori",
            "2010",
            "https://img/b.jpg",
            true,
            &va.pages,
            &mut overrides,
            &mut ca,
        )
        .expect("confirmed merge succeeds");
        assert_eq!(merged_id, album_b_id);
        assert_eq!(overrides.get(a1.id).unwrap().album.as_deref(), Some("Album B"));
        assert_eq!(overrides.get(a1.id).unwrap().track_number, Some(3));
        assert_eq!(overrides.get(a2.id).unwrap().track_number, Some(4));

        // Remove single track from virtual album drops only album + track_number.
        assert!(remove_track_from_virtual_album(a2.id, &mut overrides));
        assert!(overrides.get(a2.id).unwrap().album.is_none());
        assert!(overrides.get(a2.id).unwrap().track_number.is_none());
        assert_eq!(overrides.get(a2.id).unwrap().album_artist.as_deref(), Some("Demetori"));

        // Reorder reassigns sequential track numbers.
        assert!(reorder_virtual_album_tracks(&[b1.id, b2.id, a1.id], 2, 0, &mut overrides));
        assert_eq!(overrides.get(a1.id).unwrap().track_number, Some(1));
        assert_eq!(overrides.get(b1.id).unwrap().track_number, Some(2));
        assert_eq!(overrides.get(b2.id).unwrap().track_number, Some(3));
    }

    #[test]
    fn view_artist_resolution_prefers_custom_overridden_artist_with_original_secondary() {
        let raw = yt_video("navVid00001", "Demetori - Track", "SomeUploader", 220);
        let mut overrides = MetadataOverrides::default();
        let mut ca = CustomArtists::default();
        ca.upsert("Demetori", None, vec![]);

        let mut virtual_key_to_id = HashMap::new();
        let dem_id = virtual_artist_id(&crate::identity::key("Demetori"));
        virtual_key_to_id.insert(crate::identity::key("Demetori"), dem_id);

        // Before override: opens original channel, no secondary entry.
        let before = resolve_artist_target(&raw, &raw, &overrides, &ca, &virtual_key_to_id);
        assert_eq!(before.primary, Some(raw.artists[0].item_id()));
        assert!(before.original.is_none());

        // With album_artist override (e.g. via Make Album): opens custom Demetori page, secondary = SomeUploader.
        overrides.set(raw.id, TrackOverride { album_artist: Some("Demetori".into()), ..Default::default() });
        let mut overlaid = raw.clone();
        overrides.apply(&mut overlaid);
        let after_aa = resolve_artist_target(&overlaid, &raw, &overrides, &ca, &virtual_key_to_id);
        assert_eq!(after_aa.primary, Some(ItemId::Virtual(dem_id)));
        assert_eq!(after_aa.original, Some(("SomeUploader".into(), raw.artists[0].item_id())));

        // With explicit artist override: opens custom Demetori page, secondary = SomeUploader.
        overrides.set(raw.id, TrackOverride { artist: Some(vec!["Demetori".into()]), ..Default::default() });
        let mut overlaid2 = raw.clone();
        overrides.apply(&mut overlaid2);
        let after_ar = resolve_artist_target(&overlaid2, &raw, &overrides, &ca, &virtual_key_to_id);
        assert_eq!(after_ar.primary, Some(ItemId::Virtual(dem_id)));
        assert_eq!(after_ar.original, Some(("SomeUploader".into(), raw.artists[0].item_id())));
    }

    #[test]
    fn delete_virtual_album_album_only_keeps_tracks_and_title_artist_edits_and_clears_empty_album() {
        let mut saved = SavedTracks::default();
        let mut overrides = MetadataOverrides::default();
        let mut ca = CustomArtists::default();

        let t1 = yt_video("delAlb00001", "Demetori - Track 1 (Official Video)", "Uploader", 210);
        let t2 = yt_video("delAlb00002", "Demetori - Track 2 (Official Video)", "Uploader", 240);
        saved.insert(t1.clone());
        saved.insert(t2.clone());
        overrides.set(
            t1.id,
            TrackOverride {
                title: Some("Track 1".into()),
                artist: Some(vec!["Demetori".into()]),
                album: Some("Il Mondo Dove e Finito il Tempo".into()),
                album_artist: Some("Demetori".into()),
                track_number: Some(1),
                disc_number: Some(1),
                ..Default::default()
            },
        );
        overrides.set(
            t2.id,
            TrackOverride {
                title: Some("Track 2".into()),
                artist: Some(vec!["Demetori".into()]),
                album: Some("Il Mondo Dove e Finito il Tempo".into()),
                album_artist: Some("Demetori".into()),
                track_number: Some(2),
                disc_number: Some(1),
                ..Default::default()
            },
        );
        ca.add_empty_album("Demetori", "Il Mondo Dove e Finito il Tempo", "2008", None);

        let overlaid = |saved: &SavedTracks, overrides: &MetadataOverrides| -> Vec<Track> {
            saved
                .tracks
                .values()
                .map(|t| {
                    let mut c = t.clone();
                    overrides.apply(&mut c);
                    c
                })
                .collect()
        };

        let before = build_virtual_albums(&overlaid(&saved, &overrides), &overrides, &ca);
        assert_eq!(before.albums.len(), 1);
        let va = &before.albums[0];

        let affected = delete_virtual_album(va.id, &va.title, "Demetori", &[t1.id, t2.id], false, &mut saved, &mut overrides, &mut ca);
        assert_eq!(affected.len(), 2);
        // Tracks remain saved in Abyss.
        assert!(saved.contains(t1.id));
        assert!(saved.contains(t2.id));
        // Title and artist edits are preserved; album/album_artist/track_number/disc_number are cleared.
        for (id, expected_title) in [(t1.id, "Track 1"), (t2.id, "Track 2")] {
            let ov = overrides.get(id).expect("title/artist edits kept");
            assert_eq!(ov.title.as_deref(), Some(expected_title));
            assert_eq!(ov.artist.as_deref(), Some(&["Demetori".to_string()][..]));
            assert!(ov.album.is_none());
            assert!(ov.album_artist.is_none());
            assert!(ov.track_number.is_none());
            assert!(ov.disc_number.is_none());
        }
        // Empty album registration is also removed so the album does not reappear.
        let after = build_virtual_albums(&overlaid(&saved, &overrides), &overrides, &ca);
        assert!(after.albums.is_empty(), "deleted album must not reappear");
        assert!(ca.resolve("Demetori").map(|(_, e)| e.empty_albums.is_empty()).unwrap_or(true));
    }

    #[test]
    fn delete_virtual_album_with_tracks_removes_saved_tracks_and_overrides() {
        let mut saved = SavedTracks::default();
        let mut overrides = MetadataOverrides::default();
        let mut ca = CustomArtists::default();

        let t1 = yt_video("delAlb00003", "Demetori - Track A", "Uploader", 190);
        let t2 = yt_video("delAlb00004", "Demetori - Track B", "Uploader", 205);
        let other = yt_video("delAlb00005", "Other Song", "Other", 180);
        saved.insert(t1.clone());
        saved.insert(t2.clone());
        saved.insert(other.clone());
        for (i, id) in [t1.id, t2.id].into_iter().enumerate() {
            overrides.set(
                id,
                TrackOverride {
                    title: Some(format!("Track {}", i + 1)),
                    artist: Some(vec!["Demetori".into()]),
                    album: Some("BEGIERDE DES ZAUBERER".into()),
                    album_artist: Some("Demetori".into()),
                    track_number: Some((i + 1) as u32),
                    ..Default::default()
                },
            );
        }
        ca.add_empty_album("Demetori", "BEGIERDE DES ZAUBERER", "2011", None);

        let overlaid = |saved: &SavedTracks, overrides: &MetadataOverrides| -> Vec<Track> {
            saved
                .tracks
                .values()
                .map(|t| {
                    let mut c = t.clone();
                    overrides.apply(&mut c);
                    c
                })
                .collect()
        };

        let before = build_virtual_albums(&overlaid(&saved, &overrides), &overrides, &ca);
        assert_eq!(before.albums.len(), 1);
        let va = &before.albums[0];

        let affected = delete_virtual_album(va.id, &va.title, "Demetori", &[t1.id, t2.id], true, &mut saved, &mut overrides, &mut ca);
        assert_eq!(affected.len(), 2);
        assert!(!saved.contains(t1.id));
        assert!(!saved.contains(t2.id));
        assert!(saved.contains(other.id), "unrelated saved track must remain");
        assert!(overrides.get(t1.id).is_none());
        assert!(overrides.get(t2.id).is_none());

        let after = build_virtual_albums(&overlaid(&saved, &overrides), &overrides, &ca);
        assert!(after.albums.is_empty(), "deleted album must not reappear");
    }
}
