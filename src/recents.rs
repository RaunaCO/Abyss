//! Albums played in Abyss, newest first. TIDAL only learns what was played
//! through its own playback reports, so the home shortcuts would never change
//! after listening here; this local list feeds "Escuchado recientemente".

use serde::{Deserialize, Serialize};

use crate::config::config_dir;
use crate::tidal::{Album, ArtistRef, Source, Track};

const MAX: usize = 24;

#[derive(Clone, Serialize, Deserialize, PartialEq, Debug, Default)]
#[serde(default)]
pub struct RecentAlbum {
    pub id: u64,
    pub title: String,
    pub cover: Option<String>,
    pub artist_id: u64,
    pub artist: String,
    #[serde(default, skip_serializing_if = "Source::is_tidal")]
    pub source: Source,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artist_source_id: Option<String>,
}

fn path() -> std::path::PathBuf {
    config_dir().join("recent.json")
}

pub fn load() -> Vec<RecentAlbum> {
    std::fs::read_to_string(path()).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

fn save(list: &[RecentAlbum]) {
    if let Ok(json) = serde_json::to_vec(list) {
        if let Err(error) = crate::storage::atomic_write(&path(), &json) {
            log::warn!("could not save recent albums: {error}");
        }
    }
}

/// Put the track's album at the front. Returns true when the list changed.
pub fn record(list: &mut Vec<RecentAlbum>, track: &Track) -> bool {
    let Some(album) = &track.album else { return false };
    if list.first().map(|r| r.id) == Some(album.id) {
        return false;
    }
    list.retain(|r| r.id != album.id);
    list.insert(
        0,
        RecentAlbum {
            id: album.id,
            title: album.title.clone(),
            cover: album.cover.clone(),
            artist_id: track.artists.first().map(|a| a.id).unwrap_or(0),
            artist: track.artists.first().map(|a| a.name.clone()).unwrap_or_default(),
            source: track.effective_source(),
            source_id: album.source_id.clone(),
            artist_source_id: track.artists.first().and_then(|a| a.source_id.clone()),
        },
    );
    list.truncate(MAX);
    save(list);
    true
}

/// Clear the recently-played albums list in memory and on disk.
pub fn clear(list: &mut Vec<RecentAlbum>) {
    list.clear();
    save(list);
}

impl RecentAlbum {
    pub fn effective_source(&self) -> Source {
        if crate::local::is_local_id(self.id) {
            Source::Local
        } else if self.source == Source::YtMusic || self.source_id.is_some() || crate::tidal::is_yt_id(self.id) {
            Source::YtMusic
        } else {
            self.source
        }
    }

    pub fn to_album(&self) -> Album {
        let source = self.effective_source();
        Album {
            id: self.id,
            title: self.title.clone(),
            cover: self.cover.clone(),
            artists: vec![ArtistRef { id: self.artist_id, name: self.artist.clone(), source_id: self.artist_source_id.clone() }],
            release_date: String::new(),
            number_of_tracks: 0,
            duration: 0,
            kind: if source.is_local() { "LOCAL".into() } else { "ALBUM".into() },
            explicit: false,
            tags: Vec::new(),
            copyright: String::new(),
            source,
            source_id: self.source_id.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_recent_json_loads_unchanged_and_yt_round_trips() {
        let legacy = r#"[{"id":123,"title":"Legacy Album","cover":"abc","artist_id":45,"artist":"Fairuz"}]"#;
        let list: Vec<RecentAlbum> = serde_json::from_str(legacy).unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].effective_source(), Source::Tidal);
        assert_eq!(list[0].to_album().item_id(), crate::tidal::ItemId::Tidal(123));

        let yt = RecentAlbum {
            id: crate::tidal::yt_hash_id("MPREb_K8qWMWVqXGi"),
            title: "Random Access Memories".into(),
            cover: Some("https://lh3.googleusercontent.com/cover".into()),
            artist_id: crate::tidal::yt_hash_id("UC_daft"),
            artist: "Daft Punk".into(),
            source: Source::YtMusic,
            source_id: Some("MPREb_K8qWMWVqXGi".into()),
            artist_source_id: Some("UC_daft".into()),
        };
        let back: RecentAlbum = serde_json::from_slice(&serde_json::to_vec(&yt).unwrap()).unwrap();
        assert_eq!(back, yt);
        assert_eq!(back.to_album().item_id(), crate::tidal::ItemId::yt("MPREb_K8qWMWVqXGi"));
    }
}
