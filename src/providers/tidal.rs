//! TIDAL provider implementation wrapping `crate::tidal::Tidal`.

use anyhow::{anyhow, Result};

use super::{Capabilities, PlaybackPlan, Provider, ProviderAccountInfo};
use crate::config::Settings;
use crate::shared::Page;
use crate::tidal::{Album, Artist, ArtistPage, ItemId, Playlist, SearchResults, Source, Tidal, Track, UserProfile};

pub struct TidalProvider {
    tidal: Tidal,
}

impl TidalProvider {
    pub fn new(tidal: Tidal) -> Self {
        Self { tidal }
    }
}

impl Provider for TidalProvider {
    fn source(&self) -> Source {
        Source::Tidal
    }

    fn id(&self) -> &'static str {
        "tidal"
    }

    fn display_name(&self) -> &'static str {
        crate::i18n::t("tidal")
    }

    fn badge_label(&self) -> Option<&'static str> {
        None
    }

    fn is_enabled(&self, settings: &Settings) -> bool {
        settings.signed_in() && settings.preferred_service != "local"
    }

    fn is_signed_in(&self, settings: &Settings) -> bool {
        settings.signed_in() && settings.preferred_service != "local"
    }

    fn account_info(&self, settings: &Settings) -> ProviderAccountInfo {
        let signed = self.is_signed_in(settings);
        let account_name = signed.then(|| settings.username.clone()).flatten().filter(|n| !n.trim().is_empty());
        let account_subtitle = if signed {
            settings
                .user_email
                .clone()
                .filter(|e| !e.trim().is_empty() && Some(e) != account_name.as_ref())
                .or_else(|| settings.user_id.map(|id| crate::i18n::text("id", &[id.to_string()])))
        } else {
            None
        };
        let avatar_url = if signed { settings.user_picture.as_deref().map(|p| crate::tidal::image_url(p, 160)) } else { None };
        ProviderAccountInfo {
            source: Source::Tidal,
            id: self.id(),
            display_name: self.display_name(),
            enabled: signed,
            signed_in: signed,
            account_name,
            account_subtitle,
            avatar_url,
            manage_url: Some("https://account.tidal.com"),
            terms_url: Some("https://tidal.com/terms"),
            privacy_url: Some("https://tidal.com/privacy"),
        }
    }

    fn capabilities(&self, settings: &Settings) -> Capabilities {
        let signed = self.is_signed_in(settings);
        Capabilities {
            search: signed,
            videos_search: false,
            library: signed,
            radio: signed,
            like_track: signed,
            add_to_library: false,
            remove_from_library: false,
            save_album: signed,
            follow_artist: signed,
            playlists_crud: signed,
            save_playlist: signed,
            user_profiles: signed,
            tech_info: true,
            share_url: true,
            editable_metadata: false,
            local_overlay: true,
            external_player: false,
        }
    }

    fn playback_plan(&self, track: &Track) -> Option<PlaybackPlan> {
        (track.id != 0).then_some(PlaybackPlan::ResolveStream { track_id: track.id })
    }

    fn fetch_album(&self, id: &ItemId) -> Result<(Album, Vec<Track>)> {
        let num = id.tidal_id().ok_or_else(|| anyhow!("invalid TIDAL album id"))?;
        self.tidal.album(num)
    }

    fn fetch_artist(&self, id: &ItemId) -> Result<ArtistPage> {
        let num = id.tidal_id().ok_or_else(|| anyhow!("invalid TIDAL artist id"))?;
        self.tidal.artist(num)
    }

    fn fetch_playlist(&self, uuid: &str) -> Result<(Playlist, Vec<Track>)> {
        self.tidal.playlist(uuid)
    }

    fn fetch_profile(&self, id: &ItemId) -> Result<UserProfile> {
        let uid = id.tidal_id().ok_or_else(|| anyhow!("invalid TIDAL user id"))?;
        self.tidal.user_profile(uid)
    }

    fn search(&self, query: &str) -> Result<SearchResults> {
        self.tidal.search(query)
    }

    fn parse_url(&self, url: &str) -> Option<Page> {
        parse_tidal_url(url)
    }

    fn set_favorite_track(&self, track: &Track, fav: bool) -> Result<()> {
        self.tidal.set_favorite_track(track.id, fav)
    }

    fn set_favorite_album(&self, album: &Album, fav: bool) -> Result<()> {
        self.tidal.set_favorite_album(album.id, fav)
    }

    fn set_favorite_artist(&self, artist: &Artist, fav: bool) -> Result<()> {
        self.tidal.set_favorite_artist(artist.id, fav)
    }

    fn track_radio(&self, track: &Track) -> Result<Vec<Track>> {
        self.tidal.track_radio(track.id)
    }

    fn create_playlist(&self, title: &str, desc: &str, tracks: &[Track]) -> Result<Playlist> {
        let pl = self.tidal.create_playlist(title, desc)?;
        let ids: Vec<u64> = tracks.iter().map(|t| t.id).collect();
        if !ids.is_empty() {
            self.tidal.add_to_playlist(&pl.uuid, &ids)?;
        }
        Ok(pl)
    }

    fn edit_playlist(&self, uuid: &str, title: &str, desc: &str) -> Result<()> {
        self.tidal.edit_playlist(uuid, title, desc)
    }

    fn delete_playlist(&self, uuid: &str) -> Result<()> {
        self.tidal.delete_playlist(uuid)
    }

    fn add_tracks_to_playlist(&self, uuid: &str, tracks: &[Track]) -> Result<()> {
        let ids: Vec<u64> = tracks.iter().map(|t| t.id).collect();
        self.tidal.add_to_playlist(uuid, &ids)
    }

    fn remove_track_from_playlist(&self, uuid: &str, index: usize, _track: Option<&Track>) -> Result<()> {
        self.tidal.remove_from_playlist(uuid, index)
    }

    fn set_saved_playlist(&self, uuid: &str, save: bool) -> Result<()> {
        self.tidal.set_favorite_playlist(uuid, save)
    }
}

fn parse_tidal_url(raw: &str) -> Option<Page> {
    let s = raw.trim().strip_prefix("https://").or_else(|| raw.trim().strip_prefix("http://")).unwrap_or(raw.trim());
    let (host, rest) = s.split_once('/')?;
    let host_l = host.to_ascii_lowercase();
    if !(host_l == "tidal.com" || host_l.ends_with(".tidal.com")) {
        return None;
    }
    let path = rest.split(['?', '#']).next().unwrap_or("");
    let segs: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
    let segs = if segs.first().is_some_and(|p| p.eq_ignore_ascii_case("browse")) { &segs[1..] } else { &segs[..] };
    match segs {
        [kind, id, ..] if kind.eq_ignore_ascii_case("playlist") && !id.is_empty() => Some(Page::Playlist((*id).to_string())),
        [kind, id, ..] if kind.eq_ignore_ascii_case("user") || kind.eq_ignore_ascii_case("u") || kind.eq_ignore_ascii_case("profile") => {
            id.parse::<u64>().ok().filter(|&n| n != 0).map(|n| Page::Profile(ItemId::Tidal(n)))
        }
        _ => None,
    }
}
