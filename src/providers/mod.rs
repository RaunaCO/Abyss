//! Multi-source provider abstraction and registry.
//!
//! Abyss's core (audio engine, queue, Library, cross-source identity merge in
//! `crate::identity`, and UI views) talks to music sources through [`Provider`]
//! and [`ProviderRegistry`] rather than branching on concrete sources.
//!
//! Adding a new source requires implementing [`Provider`] in a new submodule,
//! registering one entry in [`ProviderRegistry::new`], and adding i18n keys.

pub mod local;
pub mod tidal;
pub mod ytmusic;

use std::sync::Arc;

use anyhow::Result;

use crate::config::Settings;
use crate::shared::Page;
use crate::tidal::{Album, Artist, ArtistPage, ItemId, Playlist, SearchResults, Source, Track, UserProfile};

/// Capabilities a provider supports given the user's current settings/session.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Capabilities {
    pub search: bool,
    pub videos_search: bool,
    pub library: bool,
    pub radio: bool,
    pub like_track: bool,
    pub add_to_library: bool,
    pub remove_from_library: bool,
    pub save_album: bool,
    pub follow_artist: bool,
    pub playlists_crud: bool,
    pub save_playlist: bool,
    pub user_profiles: bool,
    pub tech_info: bool,
    pub share_url: bool,
    pub editable_metadata: bool,
    /// Core Abyss local overlay (Save to Abyss, Edit info…, Make album…): enabled for every provider.
    pub local_overlay: bool,
    /// True when playback runs outside Abyss's WASAPI/cpal audio engine (e.g. WebView2)
    /// and therefore needs exclusive output released first.
    pub external_player: bool,
}

/// How the core turns a [`Track`] into audio without branching on provider types.
#[derive(Clone)]
pub enum PlaybackPlan {
    /// Local file or pre-resolved stream fed directly into Abyss's audio engine.
    Engine(crate::audio::Source),
    /// Async stream resolution via the provider (e.g. TIDAL `playbackinfo` → `StreamInfo`).
    ResolveStream { track_id: u64 },
    /// Played by the external YouTube Music WebView2 host (releases WASAPI exclusive first).
    ExternalYt { video_id: String },
}

/// Neutral account/status metadata exposed by each provider for Settings > Accounts and the sidebar footer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProviderAccountInfo {
    pub source: Source,
    pub id: &'static str,
    pub display_name: &'static str,
    pub enabled: bool,
    pub signed_in: bool,
    pub account_name: Option<String>,
    pub account_subtitle: Option<String>,
    pub avatar_url: Option<String>,
    pub manage_url: Option<&'static str>,
    pub terms_url: Option<&'static str>,
    pub privacy_url: Option<&'static str>,
}

/// Unified interface implemented by every music source integration (Local, TIDAL, YouTube Music).
pub trait Provider: Send + Sync {
    /// Canonical source enum variant.
    fn source(&self) -> Source;

    /// Stable machine key used in settings, filters, and priority ordering (`"local"`, `"tidal"`, `"ytmusic"`).
    fn id(&self) -> &'static str;

    /// Localized user-facing source name (e.g. `"TIDAL"`, `"YouTube Music"`, `"Local files"`).
    fn display_name(&self) -> &'static str;

    /// Compact label used in the Library source filter pill bar.
    fn filter_label(&self) -> &'static str {
        self.display_name()
    }

    /// Short badge label shown on cards/rows/headers (`None` for the default primary stream when quiet).
    fn badge_label(&self) -> Option<&'static str>;

    /// Whether this integration is currently enabled in settings.
    fn is_enabled(&self, settings: &Settings) -> bool;

    /// Whether the user has an active session for this integration (always `true` for local).
    fn is_signed_in(&self, settings: &Settings) -> bool;

    /// Neutral account summary for Settings > Accounts and the sidebar footer.
    fn account_info(&self, settings: &Settings) -> ProviderAccountInfo;

    /// Capabilities available right now for the given settings.
    fn capabilities(&self, settings: &Settings) -> Capabilities;

    /// Describe how to play `track`. Returns `None` if the track lacks required playable identifiers.
    fn playback_plan(&self, track: &Track) -> Option<PlaybackPlan>;

    /// Shareable external URLs when supported by the provider.
    fn track_share_url(&self, track: &Track) -> Option<String> {
        track.share_url()
    }
    fn album_share_url(&self, album: &Album) -> Option<String> {
        album.share_url()
    }
    fn artist_share_url(&self, artist: &Artist) -> Option<String> {
        artist.share_url()
    }

    /// Blocking content fetchers (always invoked off the UI thread).
    fn fetch_album(&self, id: &ItemId) -> Result<(Album, Vec<Track>)>;
    fn fetch_artist(&self, id: &ItemId) -> Result<ArtistPage>;
    fn fetch_playlist(&self, uuid: &str) -> Result<(Playlist, Vec<Track>)>;
    fn fetch_profile(&self, _id: &ItemId) -> Result<UserProfile> {
        anyhow::bail!("{} does not support user profiles", self.display_name())
    }
    fn search(&self, query: &str) -> Result<SearchResults>;

    /// Parse a pasted external URL (playlist, user profile, etc.) belonging to this provider.
    fn parse_url(&self, _url: &str) -> Option<Page> {
        None
    }

    /// Blocking collection mutations (always invoked off the UI thread).
    fn set_favorite_track(&self, track: &Track, fav: bool) -> Result<()>;
    fn set_favorite_album(&self, album: &Album, fav: bool) -> Result<()>;
    fn set_favorite_artist(&self, artist: &Artist, fav: bool) -> Result<()>;

    /// Separate library membership (distinct from liking, e.g. YouTube Music "Add/Remove from library").
    fn set_library_track(&self, _track: &Track, _in_library: bool) -> Result<()> {
        anyhow::bail!("{} does not support separate library track membership", self.display_name())
    }

    /// Track radio / related queue seed.
    fn track_radio(&self, _track: &Track) -> Result<Vec<Track>> {
        anyhow::bail!("{} does not support track radio", self.display_name())
    }

    /// Remote playlist lifecycle mutations.
    fn create_playlist(&self, _title: &str, _desc: &str, _tracks: &[Track]) -> Result<Playlist> {
        anyhow::bail!("{} does not support creating remote playlists", self.display_name())
    }
    fn edit_playlist(&self, _uuid: &str, _title: &str, _desc: &str) -> Result<()> {
        anyhow::bail!("{} does not support editing remote playlists", self.display_name())
    }
    fn delete_playlist(&self, _uuid: &str) -> Result<()> {
        anyhow::bail!("{} does not support deleting remote playlists", self.display_name())
    }
    fn add_tracks_to_playlist(&self, _uuid: &str, _tracks: &[Track]) -> Result<()> {
        anyhow::bail!("{} does not support adding tracks to remote playlists", self.display_name())
    }
    fn remove_track_from_playlist(&self, _uuid: &str, _index: usize, _track: Option<&Track>) -> Result<()> {
        anyhow::bail!("{} does not support removing tracks from remote playlists", self.display_name())
    }
    fn set_saved_playlist(&self, _uuid: &str, _save: bool) -> Result<()> {
        anyhow::bail!("{} does not support saving remote playlists", self.display_name())
    }
}

/// Registry of all compiled music providers.
#[derive(Clone)]
pub struct ProviderRegistry {
    providers: Vec<Arc<dyn Provider>>,
}

impl ProviderRegistry {
    /// Build the default registry from Abyss's active provider handles.
    pub fn new(tidal_client: crate::tidal::Tidal, ytmusic_host: crate::ytmusic::YtMusic) -> Self {
        Self {
            providers: vec![
                Arc::new(tidal::TidalProvider::new(tidal_client)),
                Arc::new(ytmusic::YtMusicProvider::new(ytmusic_host)),
                Arc::new(local::LocalProvider::new()),
            ],
        }
    }

    pub fn account_infos(&self, settings: &Settings) -> Vec<ProviderAccountInfo> {
        self.providers.iter().map(|p| p.account_info(settings)).collect()
    }

    pub fn parse_url(&self, raw: &str) -> Option<Page> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return None;
        }
        self.providers.iter().find_map(|p| p.parse_url(trimmed))
    }

    pub fn get(&self, source: Source) -> Arc<dyn Provider> {
        self.providers.iter().find(|p| p.source() == source).cloned().unwrap_or_else(|| Arc::clone(&self.providers[0]))
    }

    pub fn by_id(&self, id: &str) -> Option<Arc<dyn Provider>> {
        self.providers.iter().find(|p| p.id() == id).cloned()
    }

    pub fn for_track(&self, track: &Track) -> Arc<dyn Provider> {
        self.get(track.effective_source())
    }

    pub fn for_album(&self, album: &Album) -> Arc<dyn Provider> {
        self.get(album.effective_source())
    }

    pub fn for_artist(&self, artist: &Artist) -> Arc<dyn Provider> {
        self.get(artist.effective_source())
    }

    /// Provider that owns a remote playlist uuid (`None` for Abyss-owned mixed playlists).
    pub fn for_playlist_uuid(&self, uuid: &str) -> Option<Arc<dyn Provider>> {
        if crate::mixed_playlists::is_mixed_id(uuid) {
            None
        } else if uuid.starts_with("yt:") {
            Some(self.get(Source::YtMusic))
        } else {
            Some(self.get(Source::Tidal))
        }
    }

    pub fn capabilities_for(&self, source: Source, settings: &Settings) -> Capabilities {
        self.get(source).capabilities(settings)
    }

    pub fn playback_plan(&self, track: &Track) -> Option<PlaybackPlan> {
        self.for_track(track).playback_plan(track)
    }

    pub fn display_name_for(&self, source: Source) -> &'static str {
        self.get(source).display_name()
    }

    /// Options for the Settings > Leading source picker (`(id, localized_label)`).
    pub fn priority_options(&self) -> Vec<(&'static str, &'static str)> {
        self.providers.iter().map(|p| (p.id(), p.display_name())).collect()
    }

    /// Enabled source filter pills for the unified Library bar (`("", All)` + enabled providers).
    pub fn library_filter_options(&self, settings: &Settings) -> Vec<(&'static str, &'static str)> {
        let mut out = vec![("", crate::i18n::t("library.source_all"))];
        for p in &self.providers {
            if p.is_enabled(settings) {
                out.push((p.id(), p.filter_label()));
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn local_provider_capabilities_and_playback_plan() {
        let lp = local::LocalProvider::new();
        let settings = Settings::default();
        assert_eq!(lp.source(), Source::Local);
        assert_eq!(lp.id(), "local");
        assert!(lp.is_enabled(&settings));
        assert!(lp.is_signed_in(&settings));

        let caps = lp.capabilities(&settings);
        assert!(caps.library);
        assert!(caps.editable_metadata);
        assert!(caps.local_overlay);
        assert!(!caps.like_track);
        assert!(!caps.save_album);
        assert!(!caps.follow_artist);
        assert!(!caps.external_player);

        let track = Track {
            id: crate::local::LOCAL_BIT | 1,
            title: "Local Song".into(),
            source: Source::Local,
            local_path: Some(PathBuf::from(r"C:\Music\song.flac")),
            ..Default::default()
        };
        match lp.playback_plan(&track) {
            Some(PlaybackPlan::Engine(crate::audio::Source::Local(p))) => assert_eq!(p, PathBuf::from(r"C:\Music\song.flac")),
            _ => panic!("expected Engine(Local) playback plan"),
        }
    }

    #[test]
    fn registry_routes_tracks_and_capabilities_across_all_three_sources() {
        let settings = Settings { ytmusic_enabled: true, ytmusic_signed_in: true, ..Default::default() };
        let tidal = crate::tidal::Tidal::new(Arc::new(parking_lot::Mutex::new(settings.clone())));
        let yt = crate::ytmusic::YtMusic::new(|| {});
        let reg = ProviderRegistry::new(tidal, yt);

        assert_eq!(reg.priority_options().len(), 3);
        assert_eq!(reg.by_id("local").unwrap().source(), Source::Local);
        assert_eq!(reg.by_id("tidal").unwrap().source(), Source::Tidal);
        assert_eq!(reg.by_id("ytmusic").unwrap().source(), Source::YtMusic);
        assert!(reg.by_id("ytmusic").unwrap().badge_label().is_some());
        assert!(reg.by_id("local").unwrap().badge_label().is_none());
        assert_eq!(reg.library_filter_options(&settings)[0].0, "");

        // YT capabilities respect enabled + signed_in.
        let yt_on = reg.capabilities_for(Source::YtMusic, &settings);
        assert!(
            yt_on.search
                && yt_on.videos_search
                && yt_on.radio
                && yt_on.like_track
                && yt_on.add_to_library
                && yt_on.remove_from_library
                && yt_on.save_album
                && yt_on.follow_artist
                && yt_on.playlists_crud
                && yt_on.save_playlist
                && yt_on.external_player
        );
        let yt_off_settings = Settings { ytmusic_enabled: false, ytmusic_signed_in: true, ..Default::default() };
        let yt_off = reg.capabilities_for(Source::YtMusic, &yt_off_settings);
        assert!(
            !yt_off.search
                && !yt_off.videos_search
                && !yt_off.radio
                && !yt_off.like_track
                && !yt_off.remove_from_library
                && !yt_off.save_album
                && !yt_off.follow_artist
                && !yt_off.playlists_crud
                && !yt_off.save_playlist
        );
        assert!(reg.for_playlist_uuid("abyss:mix-1").is_none());
        assert_eq!(reg.for_playlist_uuid("yt:VLPL123").unwrap().source(), Source::YtMusic);
        assert_eq!(reg.for_playlist_uuid("uuid-tidal-1").unwrap().source(), Source::Tidal);

        // Playback plan dispatch for all three sources.
        let t_tidal = Track { id: 42, source: Source::Tidal, ..Default::default() };
        assert!(matches!(reg.playback_plan(&t_tidal), Some(PlaybackPlan::ResolveStream { track_id: 42 })));

        let t_yt = Track {
            id: crate::tidal::yt_hash_id("abc12345678"),
            source: Source::YtMusic,
            source_id: Some("abc12345678".into()),
            ..Default::default()
        };
        assert!(matches!(reg.playback_plan(&t_yt), Some(PlaybackPlan::ExternalYt { ref video_id }) if video_id == "abc12345678"));

        // URL parsing for TIDAL and YouTube Music profiles and playlists.
        assert_eq!(reg.parse_url("https://tidal.com/browse/user/123456"), Some(Page::Profile(ItemId::Tidal(123456))));
        assert_eq!(reg.parse_url("https://listen.tidal.com/user/7890?u"), Some(Page::Profile(ItemId::Tidal(7890))));
        assert_eq!(
            reg.parse_url("https://tidal.com/browse/playlist/11111111-2222-3333-4444-555555555555"),
            Some(Page::Playlist("11111111-2222-3333-4444-555555555555".into()))
        );
        assert_eq!(reg.parse_url("https://music.youtube.com/channel/UCkenji12345"), Some(Page::Profile(ItemId::yt("UCkenji12345"))));
        assert_eq!(
            reg.parse_url("https://music.youtube.com/playlist?list=PLabcdef12345&si=xyz"),
            Some(Page::Playlist("yt:VLPLabcdef12345".into()))
        );
        assert_eq!(
            reg.parse_url("https://www.youtube.com/playlist?list=VLPLabcdef12345"),
            Some(Page::Playlist("yt:VLPLabcdef12345".into()))
        );
        assert_eq!(reg.parse_url("daft punk discovery"), None);

        // Provider account infos are built dynamically for every registered source.
        let infos = reg.account_infos(&settings);
        assert_eq!(infos.len(), 3);
        assert_eq!(infos[0].id, "tidal");
        assert_eq!(infos[0].terms_url, Some("https://tidal.com/terms"));
        assert_eq!(infos[0].privacy_url, Some("https://tidal.com/privacy"));
        assert_eq!(infos[1].id, "ytmusic");
        assert!(infos[1].signed_in);
        assert_eq!(infos[1].terms_url, Some("https://www.youtube.com/t/terms"));
        assert_eq!(infos[1].privacy_url, Some("https://policies.google.com/privacy"));
        assert_eq!(infos[2].id, "local");
        assert!(infos[2].enabled);
    }
}
