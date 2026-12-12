//! Local audio files provider implementation.

use anyhow::{bail, Result};

use super::{Capabilities, PlaybackPlan, Provider, ProviderAccountInfo};
use crate::config::Settings;
use crate::tidal::{Album, Artist, ArtistPage, ItemId, Playlist, SearchResults, Source, Track};

#[derive(Default)]
pub struct LocalProvider;

impl LocalProvider {
    pub fn new() -> Self {
        Self
    }
}

impl Provider for LocalProvider {
    fn source(&self) -> Source {
        Source::Local
    }

    fn id(&self) -> &'static str {
        "local"
    }

    fn display_name(&self) -> &'static str {
        crate::i18n::t("local_files")
    }

    fn filter_label(&self) -> &'static str {
        crate::i18n::t("library.source_local")
    }

    fn badge_label(&self) -> Option<&'static str> {
        None
    }

    fn is_enabled(&self, _settings: &Settings) -> bool {
        true
    }

    fn is_signed_in(&self, _settings: &Settings) -> bool {
        true
    }

    fn account_info(&self, _settings: &Settings) -> ProviderAccountInfo {
        ProviderAccountInfo {
            source: Source::Local,
            id: self.id(),
            display_name: self.display_name(),
            enabled: true,
            signed_in: true,
            account_name: None,
            account_subtitle: None,
            avatar_url: None,
            manage_url: None,
            terms_url: None,
            privacy_url: None,
        }
    }

    fn capabilities(&self, _settings: &Settings) -> Capabilities {
        Capabilities {
            search: true,
            videos_search: false,
            library: true,
            radio: false,
            like_track: false,
            add_to_library: false,
            remove_from_library: false,
            save_album: false,
            follow_artist: false,
            playlists_crud: false,
            save_playlist: false,
            user_profiles: false,
            tech_info: false,
            share_url: false,
            editable_metadata: true,
            local_overlay: true,
            external_player: false,
        }
    }

    fn playback_plan(&self, track: &Track) -> Option<PlaybackPlan> {
        track.local_path.clone().map(|p| PlaybackPlan::Engine(crate::audio::Source::Local(p)))
    }

    fn fetch_album(&self, _id: &ItemId) -> Result<(Album, Vec<Track>)> {
        bail!("Local albums are built from the local index")
    }

    fn fetch_artist(&self, _id: &ItemId) -> Result<ArtistPage> {
        bail!("Local artists are built from the local index")
    }

    fn fetch_playlist(&self, _uuid: &str) -> Result<(Playlist, Vec<Track>)> {
        bail!("Local files do not host remote playlists")
    }

    fn search(&self, _query: &str) -> Result<SearchResults> {
        Ok(SearchResults::default())
    }

    fn set_favorite_track(&self, _track: &Track, _fav: bool) -> Result<()> {
        Ok(())
    }

    fn set_favorite_album(&self, _album: &Album, _fav: bool) -> Result<()> {
        Ok(())
    }

    fn set_favorite_artist(&self, _artist: &Artist, _fav: bool) -> Result<()> {
        Ok(())
    }
}
