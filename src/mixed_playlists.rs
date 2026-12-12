//! Abyss-owned mixed playlists: hold TIDAL, local, and YouTube Music tracks
//! together with each track's source preserved across restarts.
//! Stored atomically in `%APPDATA%\abyss\mixed-playlists.json`.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::config::config_dir;
use crate::tidal::{Playlist, Source, Track};

const FILE: &str = "mixed-playlists.json";
const VERSION: u32 = 1;
pub const PREFIX: &str = "abyss:";

static NEXT_SEQ: AtomicU64 = AtomicU64::new(1);

pub fn is_mixed_id(uuid: &str) -> bool {
    uuid.starts_with(PREFIX)
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MixedPlaylist {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub tracks: Vec<Track>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub yt_playlist_id: Option<String>,
    #[serde(default)]
    pub created_at: u64,
}

impl MixedPlaylist {
    pub fn new(title: String, description: String, tracks: Vec<Track>) -> Self {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0);
        let seq = NEXT_SEQ.fetch_add(1, Ordering::Relaxed);
        Self { id: format!("{PREFIX}{now}-{seq}"), title, description, tracks, yt_playlist_id: None, created_at: now / 1000 }
    }

    pub fn to_playlist(&self) -> Playlist {
        let duration: u32 = self.tracks.iter().map(|t| t.duration).sum();
        let image = self.tracks.iter().find_map(|t| t.cover(320));
        Playlist {
            uuid: self.id.clone(),
            title: self.title.clone(),
            description: self.description.clone(),
            image: image.clone(),
            square_image: image,
            number_of_tracks: self.tracks.len() as u32,
            duration,
            creator: "Abyss".to_string(),
            creator_id: 0,
            creator_source_id: None,
            kind: "ABYSS".to_string(),
            source: Source::Local,
            editable: true,
        }
    }

    pub fn yt_video_ids(&self) -> Vec<String> {
        self.tracks.iter().filter(|t| t.is_yt()).filter_map(|t| t.source_id.clone()).filter(|s| !s.is_empty()).collect()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StoreFile {
    #[serde(default = "default_version")]
    version: u32,
    #[serde(default)]
    playlists: Vec<MixedPlaylist>,
}

fn default_version() -> u32 {
    VERSION
}

fn path() -> PathBuf {
    config_dir().join(FILE)
}

pub fn load() -> Vec<MixedPlaylist> {
    load_from(&path())
}

pub fn load_from(p: &Path) -> Vec<MixedPlaylist> {
    let Ok(bytes) = std::fs::read(p) else { return Vec::new() };
    let Ok(mut store) = serde_json::from_slice::<StoreFile>(&bytes) else {
        log::warn!("mixed-playlists.json could not be parsed; starting with empty list");
        return Vec::new();
    };
    for pl in &mut store.playlists {
        if !pl.id.starts_with(PREFIX) {
            pl.id = format!("{PREFIX}{}", pl.id);
        }
        // Normalize effective source on every track after reload.
        for t in &mut pl.tracks {
            t.source = t.effective_source();
        }
    }
    store.playlists
}

pub fn save(playlists: &[MixedPlaylist]) -> anyhow::Result<()> {
    save_to(&path(), playlists)
}

pub fn save_to(p: &Path, playlists: &[MixedPlaylist]) -> anyhow::Result<()> {
    let store = StoreFile { version: VERSION, playlists: playlists.to_vec() };
    let json = serde_json::to_vec_pretty(&store)?;
    crate::storage::atomic_write(p, &json)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tidal::{yt_hash_id, AlbumRef, ArtistRef};

    fn sample_tracks() -> Vec<Track> {
        let tidal = Track {
            id: 424242,
            title: "Tidal Song".into(),
            duration: 210,
            artists: vec![ArtistRef { id: 1, name: "Tidal Artist".into(), source_id: None }],
            album: Some(AlbumRef { id: 99, title: "Tidal Album".into(), cover: Some("abcd-1234".into()), source_id: None }),
            source: Source::Tidal,
            ..Default::default()
        };
        let local = Track {
            id: crate::local::LOCAL_BIT | 777,
            title: "Local Flac".into(),
            duration: 185,
            local_path: Some(PathBuf::from(r"C:\Music\local.flac")),
            source: Source::Local,
            ..Default::default()
        };
        let yt = Track {
            id: yt_hash_id("dQw4w9WgXcQ"),
            title: "YT Song".into(),
            duration: 212,
            source: Source::YtMusic,
            source_id: Some("dQw4w9WgXcQ".into()),
            artists: vec![ArtistRef {
                id: yt_hash_id("UCuAXFkgsw1L7xaCfnd5JJOw"),
                name: "YT Artist".into(),
                source_id: Some("UCuAXFkgsw1L7xaCfnd5JJOw".into()),
            }],
            album: Some(AlbumRef {
                id: yt_hash_id("MPREb_123"),
                title: "YT Album".into(),
                cover: Some("https://lh3.googleusercontent.com/cover".into()),
                source_id: Some("MPREb_123".into()),
            }),
            ..Default::default()
        };
        vec![tidal, local, yt]
    }

    #[test]
    fn mixed_playlist_round_trips_all_three_sources() {
        let dir = std::env::temp_dir().join(format!("abyss-mixed-test-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let file = dir.join("mixed-playlists.json");

        let mut pl = MixedPlaylist::new("Road Trip".into(), "All sources".into(), sample_tracks());
        pl.yt_playlist_id = Some("PLtest123".into());
        save_to(&file, std::slice::from_ref(&pl)).expect("save mixed playlists");

        let loaded = load_from(&file);
        assert_eq!(loaded.len(), 1);
        let got = &loaded[0];
        assert!(is_mixed_id(&got.id));
        assert_eq!(got.title, "Road Trip");
        assert_eq!(got.description, "All sources");
        assert_eq!(got.yt_playlist_id.as_deref(), Some("PLtest123"));
        assert_eq!(got.tracks.len(), 3);
        assert_eq!(got.tracks[0].effective_source(), Source::Tidal);
        assert_eq!(got.tracks[0].id, 424242);
        assert_eq!(got.tracks[1].effective_source(), Source::Local);
        assert_eq!(got.tracks[1].local_path.as_deref(), Some(Path::new(r"C:\Music\local.flac")));
        assert_eq!(got.tracks[2].effective_source(), Source::YtMusic);
        assert_eq!(got.tracks[2].source_id.as_deref(), Some("dQw4w9WgXcQ"));
        assert_eq!(got.yt_video_ids(), vec!["dQw4w9WgXcQ".to_string()]);

        let view = got.to_playlist();
        assert_eq!(view.uuid, got.id);
        assert_eq!(view.number_of_tracks, 3);
        assert_eq!(view.duration, 210 + 185 + 212);
        assert_eq!(view.kind, "ABYSS");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn corrupt_file_recovers_to_empty_list() {
        let dir = std::env::temp_dir().join(format!("abyss-mixed-corrupt-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let file = dir.join("mixed-playlists.json");
        std::fs::write(&file, b"{not json").unwrap();
        assert!(load_from(&file).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
