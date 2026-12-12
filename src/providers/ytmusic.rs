//! YouTube Music provider implementation wrapping `crate::ytmusic`.

use anyhow::{anyhow, Result};

use super::{Capabilities, PlaybackPlan, Provider, ProviderAccountInfo};
use crate::config::Settings;
use crate::shared::Page;
use crate::tidal::{Album, Artist, ArtistPage, ItemId, Playlist, SearchResults, Source, Track, UserProfile};
use crate::ytmusic::YtMusic;

pub struct YtMusicProvider {
    yt: YtMusic,
}

impl YtMusicProvider {
    pub fn new(yt: YtMusic) -> Self {
        Self { yt }
    }
}

impl Provider for YtMusicProvider {
    fn source(&self) -> Source {
        Source::YtMusic
    }

    fn id(&self) -> &'static str {
        "ytmusic"
    }

    fn display_name(&self) -> &'static str {
        crate::i18n::t("ytmusic.badge")
    }

    fn badge_label(&self) -> Option<&'static str> {
        Some(crate::i18n::t("ytmusic.badge"))
    }

    fn is_enabled(&self, settings: &Settings) -> bool {
        settings.ytmusic_enabled
    }

    fn is_signed_in(&self, settings: &Settings) -> bool {
        settings.ytmusic_enabled && settings.ytmusic_signed_in
    }

    fn account_info(&self, settings: &Settings) -> ProviderAccountInfo {
        let signed = self.is_signed_in(settings);
        ProviderAccountInfo {
            source: Source::YtMusic,
            id: self.id(),
            display_name: self.display_name(),
            enabled: settings.ytmusic_enabled,
            signed_in: signed,
            account_name: signed.then(|| settings.ytmusic_account.clone()).flatten().filter(|n| !n.trim().is_empty()),
            account_subtitle: None,
            avatar_url: signed.then(|| settings.ytmusic_picture.clone()).flatten().filter(|u| !u.trim().is_empty()),
            manage_url: Some("https://myaccount.google.com"),
            terms_url: Some("https://www.youtube.com/t/terms"),
            privacy_url: Some("https://policies.google.com/privacy"),
        }
    }

    fn capabilities(&self, settings: &Settings) -> Capabilities {
        let on = settings.ytmusic_enabled;
        let signed = on && settings.ytmusic_signed_in;
        Capabilities {
            search: on,
            videos_search: signed,
            library: signed,
            radio: on,
            like_track: signed,
            add_to_library: signed,
            remove_from_library: signed,
            save_album: signed,
            follow_artist: signed,
            playlists_crud: signed,
            save_playlist: signed,
            user_profiles: on,
            tech_info: false,
            share_url: true,
            editable_metadata: false,
            local_overlay: true,
            external_player: true,
        }
    }

    fn playback_plan(&self, track: &Track) -> Option<PlaybackPlan> {
        track.yt_video_id().map(|vid| PlaybackPlan::ExternalYt { video_id: vid.to_string() })
    }

    fn fetch_album(&self, id: &ItemId) -> Result<(Album, Vec<Track>)> {
        let bid = id.yt_id().ok_or_else(|| anyhow!("missing YouTube Music album browse id"))?;
        crate::ytmusic::api::album(&self.yt, bid)
    }

    fn fetch_artist(&self, id: &ItemId) -> Result<ArtistPage> {
        let cid = id.yt_id().ok_or_else(|| anyhow!("missing YouTube Music artist channel id"))?;
        crate::ytmusic::api::artist(&self.yt, cid)
    }

    fn fetch_playlist(&self, uuid: &str) -> Result<(Playlist, Vec<Track>)> {
        crate::ytmusic::api::playlist(&self.yt, uuid)
    }

    fn fetch_profile(&self, id: &ItemId) -> Result<UserProfile> {
        let cid = id.yt_id().ok_or_else(|| anyhow!("missing YouTube Music channel id"))?;
        crate::ytmusic::api::user_profile(&self.yt, cid)
    }

    fn search(&self, query: &str) -> Result<SearchResults> {
        crate::ytmusic::api::search(&self.yt, query)
    }

    fn parse_url(&self, url: &str) -> Option<Page> {
        parse_yt_url(url)
    }

    fn set_favorite_track(&self, track: &Track, fav: bool) -> Result<()> {
        let vid = track.yt_video_id().ok_or_else(|| anyhow!("missing YouTube Music video id"))?;
        crate::ytmusic::api::set_like_track(&self.yt, vid, fav)
    }

    fn set_favorite_album(&self, album: &Album, fav: bool) -> Result<()> {
        let bid = album.source_id.as_deref().ok_or_else(|| anyhow!("missing YouTube Music album id"))?;
        crate::ytmusic::api::set_save_album(&self.yt, bid, fav)
    }

    fn set_favorite_artist(&self, artist: &Artist, fav: bool) -> Result<()> {
        let cid = artist.source_id.as_deref().ok_or_else(|| anyhow!("missing YouTube Music artist id"))?;
        crate::ytmusic::api::set_subscribe_artist(&self.yt, cid, fav)
    }

    fn set_library_track(&self, track: &Track, in_library: bool) -> Result<()> {
        crate::ytmusic::api::set_library_track(&self.yt, track, in_library)
    }

    fn track_radio(&self, track: &Track) -> Result<Vec<Track>> {
        let vid = track.yt_video_id().ok_or_else(|| anyhow!("missing YouTube Music video id"))?;
        crate::ytmusic::api::track_radio(&self.yt, vid)
    }

    fn create_playlist(&self, title: &str, desc: &str, tracks: &[Track]) -> Result<Playlist> {
        let vids: Vec<String> = tracks.iter().filter_map(|t| t.yt_video_id().map(str::to_string)).collect();
        let pid = crate::ytmusic::api::create_playlist(&self.yt, title, desc, &vids)?;
        let uuid = format!("yt:VL{}", pid.strip_prefix("VL").unwrap_or(&pid));
        Ok(Playlist {
            uuid,
            title: title.to_string(),
            description: desc.to_string(),
            image: tracks.first().and_then(|t| t.cover(640)),
            square_image: None,
            number_of_tracks: vids.len() as u32,
            duration: tracks.iter().map(|t| t.duration).sum(),
            creator: crate::i18n::t("ytmusic.badge").to_string(),
            creator_id: 0,
            creator_source_id: None,
            kind: "YTMUSIC_OWN".into(),
            source: Source::YtMusic,
            editable: true,
        })
    }

    fn edit_playlist(&self, uuid: &str, title: &str, desc: &str) -> Result<()> {
        crate::ytmusic::api::edit_playlist(&self.yt, uuid, title, desc)
    }

    fn delete_playlist(&self, uuid: &str) -> Result<()> {
        crate::ytmusic::api::delete_playlist(&self.yt, uuid)
    }

    fn add_tracks_to_playlist(&self, uuid: &str, tracks: &[Track]) -> Result<()> {
        let vids: Vec<String> = tracks.iter().filter_map(|t| t.yt_video_id().map(str::to_string)).collect();
        if vids.is_empty() {
            return Err(anyhow!("No YouTube Music tracks to add"));
        }
        crate::ytmusic::api::add_videos_to_playlist(&self.yt, uuid, &vids)
    }

    fn remove_track_from_playlist(&self, uuid: &str, index: usize, track: Option<&Track>) -> Result<()> {
        let track = track.ok_or_else(|| anyhow!("Missing track metadata for YouTube Music playlist removal"))?;
        let vid = track.yt_video_id().ok_or_else(|| anyhow!("Missing YouTube Music video id"))?;
        let sid = match track.playlist_item_id() {
            Some(s) => s.to_string(),
            None => {
                // Fallback when a cached row lacked `setVideoId`: re-fetch the live playlist once.
                let (_, fresh) = crate::ytmusic::api::playlist(&self.yt, uuid)?;
                resolve_playlist_set_video_id(&fresh, index, vid)
                    .ok_or_else(|| anyhow!("Missing setVideoId for this playlist row — reload the playlist and try again"))?
            }
        };
        crate::ytmusic::api::remove_video_from_playlist(&self.yt, uuid, vid, &sid)
    }

    fn set_saved_playlist(&self, uuid: &str, save: bool) -> Result<()> {
        crate::ytmusic::api::set_save_playlist(&self.yt, uuid, save)
    }
}

fn parse_yt_url(raw: &str) -> Option<Page> {
    let s = raw.trim().strip_prefix("https://").or_else(|| raw.trim().strip_prefix("http://")).unwrap_or(raw.trim());
    let (host, rest) = s.split_once('/')?;
    let host_l = host.to_ascii_lowercase();
    if !(host_l == "music.youtube.com" || host_l == "youtube.com" || host_l == "www.youtube.com" || host_l == "m.youtube.com") {
        return None;
    }
    let rest_no_frag = rest.split('#').next().unwrap_or(rest);
    let (path, query) = rest_no_frag.split_once('?').unwrap_or((rest_no_frag, ""));
    let segs: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
    if segs.first().is_some_and(|p| p.eq_ignore_ascii_case("channel")) {
        if let Some(cid) = segs.get(1).copied().filter(|c| c.starts_with("UC") && c.len() > 2) {
            return Some(Page::Profile(ItemId::yt(cid)));
        }
    }
    if segs.first().is_some_and(|p| p.eq_ignore_ascii_case("playlist")) {
        for kv in query.split('&') {
            if let Some((k, v)) = kv.split_once('=') {
                if k == "list" && !v.is_empty() {
                    let clean = v.strip_prefix("VL").unwrap_or(v);
                    return Some(Page::Playlist(format!("yt:VL{clean}")));
                }
            }
        }
    }
    None
}

fn resolve_playlist_set_video_id(tracks: &[Track], index: usize, video_id: &str) -> Option<String> {
    if let Some(at_idx) = tracks.get(index) {
        if at_idx.yt_video_id() == Some(video_id) {
            if let Some(sid) = at_idx.playlist_item_id() {
                return Some(sid.to_string());
            }
        }
    }
    tracks.iter().find(|t| t.yt_video_id() == Some(video_id)).and_then(|t| t.playlist_item_id().map(str::to_string))
}

#[cfg(test)]
mod tests {
    use super::resolve_playlist_set_video_id;
    use crate::tidal::{Source, Track, TrackSourceMeta};

    fn yt_row(vid: &str, sid: Option<&str>) -> Track {
        Track {
            id: crate::tidal::yt_hash_id(vid),
            title: vid.into(),
            version: None,
            duration: 180,
            artists: vec![],
            album: None,
            explicit: false,
            track_number: 0,
            volume_number: 1,
            audio_quality: "YTMUSIC".into(),
            tags: vec![],
            streamable: true,
            added: None,
            bpm: None,
            local_path: None,
            source: Source::YtMusic,
            source_id: Some(vid.into()),
            source_meta: sid.map(|s| TrackSourceMeta { playlist_item_id: Some(s.into()), ..Default::default() }),
        }
    }

    #[test]
    fn resolve_set_video_id_prefers_exact_row_index_then_falls_back_by_video_id() {
        let rows = vec![yt_row("vid_a", Some("SET_A_0")), yt_row("vid_b", Some("SET_B_1")), yt_row("vid_a", Some("SET_A_2"))];
        assert_eq!(resolve_playlist_set_video_id(&rows, 2, "vid_a").as_deref(), Some("SET_A_2"));
        assert_eq!(resolve_playlist_set_video_id(&rows, 0, "vid_b").as_deref(), Some("SET_B_1"));
        assert_eq!(resolve_playlist_set_video_id(&rows, 0, "vid_missing"), None);
    }
}
