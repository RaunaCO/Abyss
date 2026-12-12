//! Typed InnerTube API client & lenient JSON parsers for YouTube Music.
//!
//! All requests execute inside the hidden `music.youtube.com` page context via
//! `YtMusic::innertube(...)`, keeping JS thin and all parsing unit-tested in Rust.

use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, OnceLock};

use anyhow::{anyhow, Result};
use serde_json::{json, Value};

use crate::tidal::{
    yt_hash_id, Album, AlbumRef, Artist, ArtistPage, ArtistRef, Item, ItemId, Playlist, SearchResults, Source, Track, TrackSourceMeta,
    UserProfile,
};
use crate::ytmusic::YtMusic;

const SEARCH_SONGS_PARAMS: &str = "EgWKAQIIAWoSEAUQCRAEEAMQERAOEAoQEBAV";
const SEARCH_VIDEOS_PARAMS: &str = "EgWKAQIQAWoSEAUQCRAEEAMQERAOEAoQEBAV";
const SEARCH_ALBUMS_PARAMS: &str = "EgWKAQIYAWoSEAUQCRAEEAMQERAOEAoQEBAV";
const SEARCH_ARTISTS_PARAMS: &str = "EgWKAQIgAWoSEAUQCRAEEAMQERAOEAoQEBAV";
const SEARCH_FEATURED_PLAYLISTS_PARAMS: &str = "EgeKAQQoADgBahIQBRAJEAQQAxAREA4QChAQEBU%3D";
const SEARCH_COMMUNITY_PLAYLISTS_PARAMS: &str = "EgeKAQQoAEABahIQBRAJEAQQAxAREA4QChAQEBU%3D";
const MAX_CONTINUATION_PAGES: usize = 8;

/// Cache mapping YouTube Music album browse ids (`MPREb_...`) to their audio
/// playlist ids (`OLAK5uy_...`), which InnerTube's `like/like` and
/// `like/removelike` endpoints require as `target.playlistId`.
fn album_playlist_cache() -> &'static Mutex<HashMap<String, String>> {
    static CACHE: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

pub(crate) fn remember_album_playlist(browse_id: &str, audio_playlist_id: &str) {
    if browse_id.starts_with("MPREb_") && audio_playlist_id.starts_with("OLAK5uy_") {
        if let Ok(mut map) = album_playlist_cache().lock() {
            map.insert(browse_id.to_string(), audio_playlist_id.to_string());
        }
    }
}

pub(crate) fn cached_album_playlist(browse_id: &str) -> Option<String> {
    album_playlist_cache().lock().ok().and_then(|map| map.get(browse_id).cloned())
}

/// Merge a progressive YouTube Music search chunk into an accumulating [`SearchResults`].
pub fn merge_search_partial(dst: &mut SearchResults, part: SearchResults) {
    if dst.top.is_none() && part.top.is_some() {
        dst.top = part.top;
    }
    if !part.tracks.is_empty() {
        dst.tracks = part.tracks;
    }
    if !part.videos.is_empty() {
        dst.videos = part.videos;
    }
    if !part.albums.is_empty() {
        dst.albums = part.albums;
    }
    if !part.artists.is_empty() {
        dst.artists = part.artists;
    }
    if !part.playlists.is_empty() {
        let mut seen: HashSet<String> = dst.playlists.iter().map(|p| p.uuid.clone()).collect();
        for pl in part.playlists {
            if seen.insert(pl.uuid.clone()) && dst.playlists.len() < 24 {
                dst.playlists.push(pl);
            }
        }
    }
}

/// Progressive chunk 1: Top result + Songs (runs the 2 fastest primary requests in parallel).
pub fn search_top_and_songs(yt: &YtMusic, query: &str) -> Result<SearchResults> {
    let q = query.trim();
    if q.is_empty() {
        return Ok(SearchResults::default());
    }
    let t0 = std::time::Instant::now();
    let (top_res, songs_res) = std::thread::scope(|s| {
        let h_top = s.spawn(|| yt.innertube("search", json!({ "query": q }), false));
        let h_songs = s.spawn(|| yt.innertube("search", json!({ "query": q, "params": SEARCH_SONGS_PARAMS }), false));
        (
            h_top.join().unwrap_or_else(|_| Err(anyhow!("search top panicked"))),
            h_songs.join().unwrap_or_else(|_| Err(anyhow!("search songs panicked"))),
        )
    });
    let songs_json = songs_res?;
    let top = top_res.ok().as_ref().and_then(parse_search_top_result);
    let tracks = parse_search_songs(&songs_json);
    log::debug!(
        "ytmusic timing: search(top+songs) for {:?} in {} ms (top={}, tracks={})",
        q,
        t0.elapsed().as_millis(),
        top.is_some(),
        tracks.len()
    );
    Ok(SearchResults { top, tracks, ..Default::default() })
}

pub fn search_albums(yt: &YtMusic, query: &str) -> Result<SearchResults> {
    let q = query.trim();
    if q.is_empty() {
        return Ok(SearchResults::default());
    }
    let t0 = std::time::Instant::now();
    let raw = yt.innertube("search", json!({ "query": q, "params": SEARCH_ALBUMS_PARAMS }), false)?;
    let albums = parse_search_albums(&raw);
    log::debug!("ytmusic timing: search(albums) for {:?} in {} ms (count={})", q, t0.elapsed().as_millis(), albums.len());
    Ok(SearchResults { albums, ..Default::default() })
}

pub fn search_artists(yt: &YtMusic, query: &str) -> Result<SearchResults> {
    let q = query.trim();
    if q.is_empty() {
        return Ok(SearchResults::default());
    }
    let t0 = std::time::Instant::now();
    let raw = yt.innertube("search", json!({ "query": q, "params": SEARCH_ARTISTS_PARAMS }), false)?;
    let artists = parse_search_artists(&raw);
    log::debug!("ytmusic timing: search(artists) for {:?} in {} ms (count={})", q, t0.elapsed().as_millis(), artists.len());
    Ok(SearchResults { artists, ..Default::default() })
}

pub fn search_videos(yt: &YtMusic, query: &str) -> Result<SearchResults> {
    let q = query.trim();
    if q.is_empty() {
        return Ok(SearchResults::default());
    }
    let t0 = std::time::Instant::now();
    let raw = yt.innertube("search", json!({ "query": q, "params": SEARCH_VIDEOS_PARAMS }), false)?;
    let videos = parse_search_videos(&raw);
    log::debug!("ytmusic timing: search(videos) for {:?} in {} ms (count={})", q, t0.elapsed().as_millis(), videos.len());
    Ok(SearchResults { videos, ..Default::default() })
}

/// Interleave featured and community playlist search results so neither kind crowds out
/// the other, keeping up to `max_per_kind` unique playlists from each side.
pub(crate) fn combine_search_playlists(featured: Vec<Playlist>, community: Vec<Playlist>, max_per_kind: usize) -> Vec<Playlist> {
    let mut seen = HashSet::new();
    let mut feat = Vec::with_capacity(max_per_kind.min(featured.len()));
    for pl in featured {
        if feat.len() >= max_per_kind {
            break;
        }
        if seen.insert(pl.uuid.clone()) {
            feat.push(pl);
        }
    }
    let mut comm = Vec::with_capacity(max_per_kind.min(community.len()));
    for pl in community {
        if comm.len() >= max_per_kind {
            break;
        }
        if seen.insert(pl.uuid.clone()) {
            comm.push(pl);
        }
    }
    let mut out = Vec::with_capacity(feat.len() + comm.len());
    let mut fi = feat.into_iter();
    let mut ci = comm.into_iter();
    loop {
        let a = fi.next();
        let b = ci.next();
        if a.is_none() && b.is_none() {
            break;
        }
        if let Some(p) = a {
            out.push(p);
        }
        if let Some(p) = b {
            out.push(p);
        }
    }
    out
}

pub fn search_playlists(yt: &YtMusic, query: &str) -> Result<SearchResults> {
    let q = query.trim();
    if q.is_empty() {
        return Ok(SearchResults::default());
    }
    let t0 = std::time::Instant::now();
    let (feat_res, comm_res) = std::thread::scope(|s| {
        let h_feat = s.spawn(|| yt.innertube("search", json!({ "query": q, "params": SEARCH_FEATURED_PLAYLISTS_PARAMS }), false));
        let h_comm = s.spawn(|| yt.innertube("search", json!({ "query": q, "params": SEARCH_COMMUNITY_PLAYLISTS_PARAMS }), false));
        (
            h_feat.join().unwrap_or_else(|_| Err(anyhow!("search featured playlists panicked"))),
            h_comm.join().unwrap_or_else(|_| Err(anyhow!("search community playlists panicked"))),
        )
    });
    let featured = feat_res.ok().map(|raw| parse_search_playlists(&raw)).unwrap_or_default();
    let community = comm_res.ok().map(|raw| parse_search_playlists(&raw)).unwrap_or_default();
    let playlists = combine_search_playlists(featured, community, 12);
    log::debug!("ytmusic timing: search(playlists) for {:?} in {} ms (count={})", q, t0.elapsed().as_millis(), playlists.len());
    Ok(SearchResults { playlists, ..Default::default() })
}

/// Search YouTube Music for top result, songs, videos, albums, artists, and playlists
/// in parallel (keeps ~1 RTT wall time; works without signing in).
pub fn search(yt: &YtMusic, query: &str) -> Result<SearchResults> {
    let q = query.trim();
    if q.is_empty() {
        return Ok(SearchResults::default());
    }
    let t0 = std::time::Instant::now();
    let (primary, albums, artists, videos, playlists) = std::thread::scope(|s| {
        let h_primary = s.spawn(|| search_top_and_songs(yt, q));
        let h_albums = s.spawn(|| search_albums(yt, q));
        let h_artists = s.spawn(|| search_artists(yt, q));
        let h_videos = s.spawn(|| search_videos(yt, q));
        let h_playlists = s.spawn(|| search_playlists(yt, q));
        (
            h_primary.join().unwrap_or_else(|_| Err(anyhow!("search primary panicked"))),
            h_albums.join().unwrap_or_else(|_| Err(anyhow!("search albums panicked"))),
            h_artists.join().unwrap_or_else(|_| Err(anyhow!("search artists panicked"))),
            h_videos.join().unwrap_or_else(|_| Err(anyhow!("search videos panicked"))),
            h_playlists.join().unwrap_or_else(|_| Err(anyhow!("search playlists panicked"))),
        )
    });
    let mut out = primary?;
    for part in [albums, artists, videos, playlists].into_iter().flatten() {
        merge_search_partial(&mut out, part);
    }
    log::debug!("ytmusic timing: search(all) for {:?} in {} ms", q, t0.elapsed().as_millis());
    Ok(out)
}

/// Fetch a YouTube Music album page (`browseId` like `"MPREb_..."`).
pub fn album(yt: &YtMusic, browse_id: &str) -> Result<(Album, Vec<Track>)> {
    let t0 = std::time::Instant::now();
    let raw = yt.innertube("browse", json!({ "browseId": browse_id }), false)?;
    let parsed = parse_album_page(browse_id, &raw).ok_or_else(|| anyhow!("Could not parse YouTube Music album {browse_id}"))?;
    log::debug!("ytmusic timing: album {} loaded in {} ms ({} tracks)", browse_id, t0.elapsed().as_millis(), parsed.1.len());
    Ok(parsed)
}

/// Fetch a YouTube Music album page and store it in the per-account SWR disk cache.
pub fn album_and_cache(yt: &YtMusic, browse_id: &str, scope: &str, encrypt: bool) -> Result<(Album, Vec<Track>)> {
    let page = album(yt, browse_id)?;
    crate::ytmusic::cache::put(scope, "album", browse_id, &page, encrypt);
    Ok(page)
}

/// Fetch a YouTube Music artist page (`browseId` like `"UC..."`).
pub fn artist(yt: &YtMusic, channel_id: &str) -> Result<ArtistPage> {
    let t0 = std::time::Instant::now();
    let raw = yt.innertube("browse", json!({ "browseId": channel_id }), false)?;
    let parsed = parse_artist_page(channel_id, &raw).ok_or_else(|| anyhow!("Could not parse YouTube Music artist {channel_id}"))?;
    log::debug!("ytmusic timing: artist {} loaded in {} ms", channel_id, t0.elapsed().as_millis());
    Ok(parsed)
}

/// Fetch a YouTube Music artist page and store it in the per-account SWR disk cache.
pub fn artist_and_cache(yt: &YtMusic, channel_id: &str, scope: &str, encrypt: bool) -> Result<ArtistPage> {
    let page = artist(yt, channel_id)?;
    crate::ytmusic::cache::put(scope, "artist", channel_id, &page, encrypt);
    Ok(page)
}

/// Signed-in YouTube Music account profile details (from InnerTube `account/account_menu`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct YtAccountInfo {
    pub name: String,
    pub picture: Option<String>,
    pub handle: Option<String>,
}

/// Fetch signed-in YouTube Music account name and photo (InnerTube `account/account_menu`, unverified).
pub fn account_menu(yt: &YtMusic) -> Result<YtAccountInfo> {
    let raw = yt.innertube("account/account_menu", json!({ "deviceTheme": "DEVICE_THEME_SUPPORTED" }), true)?;
    parse_account_menu(&raw).ok_or_else(|| anyhow!("Could not parse YouTube Music account menu"))
}

pub fn parse_account_menu(raw: &Value) -> Option<YtAccountInfo> {
    let mut headers = Vec::new();
    collect_renderers(raw, "activeAccountHeaderRenderer", &mut headers);
    let h = headers.first().copied()?;
    let name = h.get("accountName").map(runs_text).unwrap_or_default().trim().to_string();
    let handle = h.get("channelHandle").or_else(|| h.get("email")).map(runs_text).map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    let picture = h.get("accountPhoto").and_then(best_thumbnail);
    if name.is_empty() && handle.is_none() {
        return None;
    }
    Some(YtAccountInfo { name: if name.is_empty() { handle.clone().unwrap_or_default() } else { name }, picture, handle })
}

/// Fetch a YouTube Music user/channel profile and its public playlists (`browseId` like `"UC..."`, unverified).
pub fn user_profile(yt: &YtMusic, channel_id: &str) -> Result<UserProfile> {
    let t0 = std::time::Instant::now();
    let raw = yt.innertube("browse", json!({ "browseId": channel_id }), false)?;
    let parsed = parse_user_profile(channel_id, &raw).ok_or_else(|| anyhow!("Could not parse YouTube Music profile {channel_id}"))?;
    log::debug!("ytmusic timing: profile {} loaded in {} ms ({} playlists)", channel_id, t0.elapsed().as_millis(), parsed.playlists.len());
    Ok(parsed)
}

/// Fetch a YouTube Music user/channel profile and store it in the per-account SWR disk cache.
pub fn user_profile_and_cache(yt: &YtMusic, channel_id: &str, scope: &str, encrypt: bool) -> Result<UserProfile> {
    let prof = user_profile(yt, channel_id)?;
    crate::ytmusic::cache::put(scope, "profile", channel_id, &prof, encrypt);
    Ok(prof)
}

/// Fetch a YouTube Music playlist (`yt_uuid` is `"yt:VL..."` or `"VL..."` or `"PL..."`).
pub fn playlist(yt: &YtMusic, yt_uuid: &str) -> Result<(Playlist, Vec<Track>)> {
    let t0 = std::time::Instant::now();
    let raw_id = yt_uuid.strip_prefix("yt:").unwrap_or(yt_uuid);
    let browse_id = if raw_id.starts_with("VL") { raw_id.to_string() } else { format!("VL{raw_id}") };
    let pages = browse_playlist_paginated(yt, &browse_id, MAX_CONTINUATION_PAGES)?;
    let first = pages.first().ok_or_else(|| anyhow!("Empty playlist response"))?;
    let parsed =
        parse_playlist_pages(yt_uuid, first, &pages).ok_or_else(|| anyhow!("Could not parse YouTube Music playlist {browse_id}"))?;
    log::debug!(
        "ytmusic timing: playlist {} loaded in {} ms ({} pages, {} tracks)",
        browse_id,
        t0.elapsed().as_millis(),
        pages.len(),
        parsed.1.len()
    );
    Ok(parsed)
}

/// Fetch a YouTube Music playlist and store it in the per-account SWR disk cache.
pub fn playlist_and_cache(yt: &YtMusic, yt_uuid: &str, scope: &str, encrypt: bool) -> Result<(Playlist, Vec<Track>)> {
    let page = playlist(yt, yt_uuid)?;
    crate::ytmusic::cache::put(scope, "playlist", yt_uuid, &page, encrypt);
    Ok(page)
}

/// Batch-fetch shapes `(track_count, total_secs)` for up to 4 YT Music albums in
/// parallel, checking the SWR disk cache first and populating it on every fetch.
pub fn album_shapes_batch(yt: &YtMusic, items: &[(u64, String)], scope: &str, encrypt: bool) -> Vec<(u64, Option<(u32, u32)>)> {
    std::thread::scope(|s| {
        let handles: Vec<_> = items
            .iter()
            .map(|(id, bid)| {
                let id = *id;
                let bid = bid.as_str();
                s.spawn(move || {
                    if let Some((_, tracks)) = crate::ytmusic::cache::get::<(Album, Vec<Track>)>(scope, "album", bid).into_value() {
                        if !tracks.is_empty() {
                            let secs: u32 = tracks.iter().map(|t| t.duration).sum();
                            return (id, Some((tracks.len() as u32, secs)));
                        }
                    }
                    match album_and_cache(yt, bid, scope, encrypt) {
                        Ok((_, tracks)) if !tracks.is_empty() => {
                            let secs: u32 = tracks.iter().map(|t| t.duration).sum();
                            (id, Some((tracks.len() as u32, secs)))
                        }
                        _ => (id, None),
                    }
                })
            })
            .collect();
        handles.into_iter().filter_map(|h| h.join().ok()).collect()
    })
}

/// Load the signed-in user's YouTube Music tracks by merging Library Songs
/// (`FEmusic_liked_videos`) and the Liked Songs playlist (`VLLM`).
#[allow(dead_code)]
pub fn library_tracks(yt: &YtMusic) -> Result<Vec<Track>> {
    library_tracks_with_likes(yt).map(|(tracks, _)| tracks)
}

/// Merge parsed Library Songs pages (`FEmusic_liked_videos`) and Liked Songs
/// playlist pages (`VLLM`) into `(all_library_tracks, liked_track_ids)`.
///
/// Library Songs contains every song of every saved album, liked or not;
/// only `VLLM` identifies which tracks truly have a heart.
pub(crate) fn merge_library_and_liked_pages(library_pages: &[Value], liked_pages: &[Value]) -> (Vec<Track>, HashSet<u64>) {
    let mut tracks = Vec::new();
    let mut liked = HashSet::new();
    let mut seen = HashSet::new();
    for page in library_pages {
        for t in parse_library_track_rows(page) {
            if let Some(vid) = t.yt_video_id() {
                if seen.insert(vid.to_string()) {
                    tracks.push(t);
                }
            }
        }
    }
    for page in liked_pages {
        for t in parse_library_track_rows(page) {
            liked.insert(t.id);
            if let Some(vid) = t.yt_video_id() {
                if seen.insert(vid.to_string()) {
                    tracks.push(t);
                }
            }
        }
    }
    (tracks, liked)
}

/// Like [`library_tracks`], plus the ids of the tracks the user really liked.
///
/// Runs `FEmusic_liked_videos` and `VLLM` in parallel.
/// Returns `Some(liked_ids)` whenever `VLLM` succeeded (even if empty), or
/// `None` if `VLLM` failed transiently so callers do not wipe existing hearts.
/// Returns `Err` if both `FEmusic_liked_videos` and `VLLM` fail.
pub fn library_tracks_with_likes(yt: &YtMusic) -> Result<(Vec<Track>, Option<HashSet<u64>>)> {
    library_tracks_with_likes_incremental(yt, &[], &HashSet::new())
}

pub fn library_tracks_with_likes_incremental(
    yt: &YtMusic,
    known_tracks: &[Track],
    known_liked: &HashSet<u64>,
) -> Result<(Vec<Track>, Option<HashSet<u64>>)> {
    let known_track_ids: HashSet<u64> = known_tracks.iter().map(|t| t.id).collect();
    let (lib_res, liked_res) = std::thread::scope(|s| {
        let h_lib = s.spawn(|| {
            browse_paginated_until(yt, "FEmusic_liked_videos", true, MAX_CONTINUATION_PAGES, &known_track_ids, |p| {
                parse_library_track_rows(p).into_iter().map(|t| t.id).collect()
            })
        });
        let h_liked = s.spawn(|| {
            browse_paginated_until(yt, "VLLM", true, MAX_CONTINUATION_PAGES, known_liked, |p| {
                parse_library_track_rows(p).into_iter().map(|t| t.id).collect()
            })
        });
        (
            h_lib.join().unwrap_or_else(|_| Err(anyhow!("FEmusic_liked_videos panicked"))),
            h_liked.join().unwrap_or_else(|_| Err(anyhow!("VLLM panicked"))),
        )
    });
    match (lib_res, liked_res) {
        (Err(e_lib), Err(e_liked)) => {
            log::warn!("ytmusic: browse FEmusic_liked_videos ({e_lib:#}) and VLLM ({e_liked:#}) both failed");
            Err(e_lib)
        }
        (Ok((lib_pages, lib_stopped)), Ok((liked_pages, liked_stopped))) => {
            let (mut tracks, mut liked) = merge_library_and_liked_pages(&lib_pages, &liked_pages);
            // YouTube Music's "Songs" feed now lists songs that are neither liked nor saved
            // (no heart, no library toggle: its menu only offers "pin to shortcuts"), so they
            // cannot be removed from anywhere. They are not part of the collection: keep only
            // liked songs and those YT lets the user remove from the library.
            tracks.retain(|t| liked.contains(&t.id) || t.library_remove_token().is_some());
            if lib_stopped || liked_stopped {
                let mut seen: HashSet<u64> = tracks.iter().map(|t| t.id).collect();
                for t in known_tracks {
                    if seen.insert(t.id) {
                        tracks.push(t.clone());
                    }
                }
            }
            if liked_stopped {
                liked.extend(known_liked.iter().copied());
            }
            Ok((tracks, Some(liked)))
        }
        (Ok((lib_pages, lib_stopped)), Err(e)) => {
            log::warn!("ytmusic: browse VLLM failed: {e:#}");
            let (mut tracks, _) = merge_library_and_liked_pages(&lib_pages, &[]);
            if lib_stopped {
                let mut seen: HashSet<u64> = tracks.iter().map(|t| t.id).collect();
                for t in known_tracks {
                    if seen.insert(t.id) {
                        tracks.push(t.clone());
                    }
                }
            }
            Ok((tracks, None))
        }
        (Err(e), Ok((liked_pages, liked_stopped))) => {
            log::warn!("ytmusic: browse FEmusic_liked_videos failed: {e:#}");
            let (mut tracks, mut liked) = merge_library_and_liked_pages(&[], &liked_pages);
            if liked_stopped {
                let mut seen: HashSet<u64> = tracks.iter().map(|t| t.id).collect();
                for t in known_tracks {
                    if seen.insert(t.id) {
                        tracks.push(t.clone());
                    }
                }
                liked.extend(known_liked.iter().copied());
            }
            Ok((tracks, Some(liked)))
        }
    }
}

/// Load the signed-in user's saved YouTube Music albums (`FEmusic_liked_albums`).
#[cfg(test)]
pub fn library_albums(yt: &YtMusic) -> Result<Vec<Album>> {
    library_albums_incremental(yt, &[])
}

pub fn library_albums_incremental(yt: &YtMusic, known_albums: &[Album]) -> Result<Vec<Album>> {
    let known_ids: HashSet<u64> = known_albums.iter().map(|a| a.id).collect();
    let (pages, stopped) = browse_paginated_until(yt, "FEmusic_liked_albums", true, MAX_CONTINUATION_PAGES, &known_ids, |p| {
        parse_library_albums_page(p).into_iter().map(|a| a.id).collect()
    })?;
    let mut albums = Vec::new();
    let mut seen = HashSet::new();
    for page in &pages {
        for a in parse_library_albums_page(page) {
            if seen.insert(a.id) {
                albums.push(a);
            }
        }
    }
    if stopped {
        for a in known_albums {
            if seen.insert(a.id) {
                albums.push(a.clone());
            }
        }
    }
    Ok(albums)
}

/// Load the signed-in user's YouTube Music artists (merging saved-track artists + subscriptions).
#[allow(dead_code)]
pub fn library_artists(yt: &YtMusic) -> Result<Vec<Artist>> {
    library_artists_with_subs(yt).map(|(artists, _)| artists)
}

/// Merge parsed saved-track artist pages (`FEmusic_library_corpus_track_artists`)
/// and subscribed artist pages (`FEmusic_library_corpus_artists`) into
/// `(all_library_artists, subscribed_artist_ids)`.
///
/// Only `FEmusic_library_corpus_artists` reflects artists the user explicitly
/// followed/subscribed to; `FEmusic_library_corpus_track_artists` includes every
/// artist whose album or song is in the library.
pub(crate) fn merge_library_and_subscribed_artists(corpus_pages: &[Value], sub_pages: &[Value]) -> (Vec<Artist>, HashSet<u64>) {
    let mut artists = Vec::new();
    let mut subscribed = HashSet::new();
    let mut seen = HashSet::new();
    for page in sub_pages {
        for a in parse_library_artists_page(page) {
            subscribed.insert(a.id);
            if seen.insert(a.id) {
                artists.push(a);
            }
        }
    }
    for page in corpus_pages {
        for a in parse_library_artists_page(page) {
            if seen.insert(a.id) {
                artists.push(a);
            }
        }
    }
    (artists, subscribed)
}

/// Like [`library_artists`], plus the ids of artists the user explicitly subscribed to.
///
/// Returns `Some(sub_ids)` whenever `FEmusic_library_corpus_artists` succeeded
/// (even if empty), or `None` if it failed transiently so callers keep existing state.
pub fn library_artists_with_subs(yt: &YtMusic) -> Result<(Vec<Artist>, Option<HashSet<u64>>)> {
    let (corpus_res, sub_res) = std::thread::scope(|s| {
        let h_corpus = s.spawn(|| browse_paginated(yt, "FEmusic_library_corpus_track_artists", true, MAX_CONTINUATION_PAGES));
        let h_sub = s.spawn(|| browse_paginated(yt, "FEmusic_library_corpus_artists", true, MAX_CONTINUATION_PAGES));
        (
            h_corpus.join().unwrap_or_else(|_| Err(anyhow!("corpus artists panicked"))),
            h_sub.join().unwrap_or_else(|_| Err(anyhow!("subscribed artists panicked"))),
        )
    });
    match (corpus_res, sub_res) {
        (Err(e_corpus), Err(e_sub)) => {
            log::warn!("ytmusic: browse FEmusic_library_corpus_track_artists ({e_corpus:#}) and FEmusic_library_corpus_artists ({e_sub:#}) both failed");
            Err(e_corpus)
        }
        (Ok(corpus_pages), Ok(sub_pages)) => {
            let (artists, subs) = merge_library_and_subscribed_artists(&corpus_pages, &sub_pages);
            Ok((artists, Some(subs)))
        }
        (Ok(corpus_pages), Err(e)) => {
            log::warn!("ytmusic: browse FEmusic_library_corpus_artists failed: {e:#}");
            let (artists, _) = merge_library_and_subscribed_artists(&corpus_pages, &[]);
            Ok((artists, None))
        }
        (Err(e), Ok(sub_pages)) => {
            log::warn!("ytmusic: browse FEmusic_library_corpus_track_artists failed: {e:#}");
            let (artists, subs) = merge_library_and_subscribed_artists(&[], &sub_pages);
            Ok((artists, Some(subs)))
        }
    }
}

/// Load the signed-in user's YouTube Music playlists (`FEmusic_liked_playlists`).
pub fn library_playlists(yt: &YtMusic) -> Result<Vec<Playlist>> {
    let pages = browse_paginated(yt, "FEmusic_liked_playlists", true, MAX_CONTINUATION_PAGES)?;
    let mut playlists = Vec::new();
    let mut seen = HashSet::new();
    for page in &pages {
        for p in parse_library_playlists_page(page) {
            if seen.insert(p.uuid.clone()) {
                playlists.push(p);
            }
        }
    }
    Ok(playlists)
}

/// Snapshot persisted in the per-account DPAPI-encrypted cache for instant
/// stale-while-revalidate startup of the YouTube Music library.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct LibrarySnapshot {
    pub tracks: Vec<Track>,
    pub liked_ids: Vec<u64>,
    pub albums: Vec<Album>,
    pub artists: Vec<Artist>,
    pub sub_ids: Vec<u64>,
    pub playlists: Vec<Playlist>,
}

/// Complete library fetch result (all 6 InnerTube feeds fetched concurrently).
#[allow(clippy::type_complexity)]
pub struct LibraryLoadResult {
    pub tracks: Result<(Vec<Track>, Option<HashSet<u64>>)>,
    pub albums: Result<Vec<Album>>,
    pub artists: Result<(Vec<Artist>, Option<HashSet<u64>>)>,
    pub playlists: Result<Vec<Playlist>>,
}

/// Fetch tracks (+ likes), albums, artists (+ subscriptions), and playlists
/// concurrently across all 6 InnerTube feeds. When `known` is `Some` and
/// `!force_full`, recency-ordered feeds stop pagination early once they hit
/// already-known items.
pub fn library_all(yt: &YtMusic, known: Option<&LibrarySnapshot>, force_full: bool) -> LibraryLoadResult {
    let t0 = std::time::Instant::now();
    let empty_tracks: &[Track] = &[];
    let empty_albums: &[Album] = &[];
    let empty_set: HashSet<u64> = HashSet::new();
    let known_liked: HashSet<u64> =
        if force_full { HashSet::new() } else { known.map(|k| k.liked_ids.iter().copied().collect()).unwrap_or_default() };
    let known_tracks = if force_full { empty_tracks } else { known.map_or(empty_tracks, |k| k.tracks.as_slice()) };
    let known_albums = if force_full { empty_albums } else { known.map_or(empty_albums, |k| k.albums.as_slice()) };
    let _ = &empty_set;

    let res = std::thread::scope(|s| {
        let h_tracks = s.spawn(|| library_tracks_with_likes_incremental(yt, known_tracks, &known_liked));
        let h_albums = s.spawn(|| library_albums_incremental(yt, known_albums));
        let h_artists = s.spawn(|| library_artists_with_subs(yt));
        let h_playlists = s.spawn(|| library_playlists(yt));
        LibraryLoadResult {
            tracks: h_tracks.join().unwrap_or_else(|_| Err(anyhow!("library tracks panicked"))),
            albums: h_albums.join().unwrap_or_else(|_| Err(anyhow!("library albums panicked"))),
            artists: h_artists.join().unwrap_or_else(|_| Err(anyhow!("library artists panicked"))),
            playlists: h_playlists.join().unwrap_or_else(|_| Err(anyhow!("library playlists panicked"))),
        }
    });
    log::debug!(
        "ytmusic timing: library_all(force_full={}) in {} ms (tracks={:?}, albums={:?}, artists={:?}, playlists={:?})",
        force_full,
        t0.elapsed().as_millis(),
        res.tracks.as_ref().map(|(v, _)| v.len()).ok(),
        res.albums.as_ref().map(Vec::len).ok(),
        res.artists.as_ref().map(|(v, _)| v.len()).ok(),
        res.playlists.as_ref().map(Vec::len).ok()
    );
    res
}

/// Like or unlike a YouTube Music track (`like/like` or `like/removelike`).
pub fn set_like_track(yt: &YtMusic, video_id: &str, like: bool) -> Result<()> {
    let endpoint = if like { "like/like" } else { "like/removelike" };
    let _ = yt.innertube(endpoint, json!({ "target": { "videoId": video_id } }), true)?;
    Ok(())
}

/// Build the InnerTube `feedback` request body for adding/removing a song from the user's library.
pub(crate) fn feedback_body(token: &str) -> Value {
    json!({ "feedbackTokens": [token] })
}

/// Add or remove a track from the user's YouTube Music library using its InnerTube feedback token.
pub fn set_library_track(yt: &YtMusic, track: &Track, in_library: bool) -> Result<()> {
    let token = if in_library { track.library_add_token() } else { track.library_remove_token() }.ok_or_else(|| {
        anyhow!(if in_library {
            "Missing YouTube Music library add token for this track"
        } else {
            "Missing YouTube Music library remove token for this track (it may belong to a saved album)"
        })
    })?;
    let _ = yt.innertube("feedback", feedback_body(token), true)?;
    Ok(())
}

/// Fetch radio tracks seeded from a YouTube Music video id (`next` with `RDAMVM<videoId>`).
pub fn track_radio(yt: &YtMusic, video_id: &str) -> Result<Vec<Track>> {
    let playlist_id = format!("RDAMVM{video_id}");
    let raw = yt.innertube("next", json!({ "videoId": video_id, "playlistId": playlist_id, "isAudioOnly": true }), false)?;
    Ok(parse_radio_tracks(&raw))
}

/// Build the InnerTube request body for saving or removing an album from the
/// YouTube Music library (`like/like` or `like/removelike` with the album's
/// `OLAK5uy_...` audio playlist id).
pub(crate) fn save_album_body(audio_playlist_id: &str) -> Value {
    json!({ "target": { "playlistId": audio_playlist_id } })
}

/// Save or remove a YouTube Music album in the signed-in user's library.
///
/// InnerTube saves albums via `like/like` and removes them via `like/removelike`
/// targeting the album's audio playlist id (`OLAK5uy_...`), not its `MPREb_...`
/// browse id. The id is cached whenever album pages or cards are parsed, and
/// fetched via `browse` on a cache miss.
pub fn set_save_album(yt: &YtMusic, album_browse_id: &str, save: bool) -> Result<()> {
    let audio_playlist_id = if album_browse_id.starts_with("OLAK5uy_") {
        album_browse_id.to_string()
    } else if let Some(cached) = cached_album_playlist(album_browse_id) {
        cached
    } else {
        let raw = yt.innertube("browse", json!({ "browseId": album_browse_id }), true)?;
        let pid = extract_album_audio_playlist_id(&raw)
            .ok_or_else(|| anyhow!("Could not resolve YouTube Music audio playlist id for album {album_browse_id}"))?;
        remember_album_playlist(album_browse_id, &pid);
        pid
    };
    let endpoint = if save { "like/like" } else { "like/removelike" };
    let _ = yt.innertube(endpoint, save_album_body(&audio_playlist_id), true)?;
    Ok(())
}

/// Build the InnerTube request body for following or unfollowing an artist
/// (`subscription/subscribe` or `subscription/unsubscribe`).
pub(crate) fn subscribe_artist_body(channel_id: &str) -> Value {
    let clean = channel_id.strip_prefix("MPLA").unwrap_or(channel_id);
    json!({ "channelIds": [clean] })
}

/// Follow or unfollow a YouTube Music artist channel (`UC...`).
pub fn set_subscribe_artist(yt: &YtMusic, channel_id: &str, subscribe: bool) -> Result<()> {
    let clean = channel_id.strip_prefix("MPLA").unwrap_or(channel_id);
    if !clean.starts_with("UC") {
        return Err(anyhow!("Invalid YouTube Music artist channel id: {channel_id}"));
    }
    let endpoint = if subscribe { "subscription/subscribe" } else { "subscription/unsubscribe" };
    let _ = yt.innertube(endpoint, subscribe_artist_body(clean), true)?;
    Ok(())
}

/// Extract the `OLAK5uy_...` audio playlist id from a YouTube Music album
/// `browse` response or album card/row renderer.
pub(crate) fn extract_album_audio_playlist_id(root: &Value) -> Option<String> {
    // Prefer an explicit `likeEndpoint.target.playlistId` first.
    let mut stack = vec![root];
    let mut fallback: Option<String> = None;
    while let Some(cur) = stack.pop() {
        match cur {
            Value::Object(map) => {
                if let Some(pid) = cur.pointer("/likeEndpoint/target/playlistId").and_then(Value::as_str) {
                    if pid.starts_with("OLAK5uy_") {
                        return Some(pid.to_string());
                    }
                }
                if fallback.is_none() {
                    if let Some(pid) = map.get("playlistId").and_then(Value::as_str) {
                        if pid.starts_with("OLAK5uy_") {
                            fallback = Some(pid.to_string());
                        }
                    }
                }
                for (k, v) in map {
                    if k != "responseContext" && k != "trackingParams" {
                        stack.push(v);
                    }
                }
            }
            Value::Array(arr) => {
                for v in arr.iter().rev() {
                    stack.push(v);
                }
            }
            _ => {}
        }
    }
    fallback
}

/// Extract whether an authenticated album `browse` response reports the album as
/// already saved in the user's library (`toggleButtonRenderer.isToggled` on the
/// bookmark/save toggle button).
#[cfg(test)]
pub(crate) fn extract_album_saved_state(root: &Value) -> Option<bool> {
    let mut buttons = Vec::new();
    collect_renderers(root, "toggleButtonRenderer", &mut buttons);
    for btn in buttons {
        let is_album_bookmark = btn
            .pointer("/defaultServiceEndpoint/likeEndpoint/target/playlistId")
            .or_else(|| btn.pointer("/toggledServiceEndpoint/likeEndpoint/target/playlistId"))
            .and_then(Value::as_str)
            .is_some_and(|p| p.starts_with("OLAK5uy_"));
        if is_album_bookmark {
            if let Some(toggled) = btn.get("isToggled").and_then(Value::as_bool) {
                return Some(toggled);
            }
        }
    }
    None
}

fn browse_paginated(yt: &YtMusic, browse_id: &str, require_auth: bool, max_pages: usize) -> Result<Vec<Value>> {
    let empty = HashSet::new();
    browse_paginated_until(yt, browse_id, require_auth, max_pages, &empty, |_| Vec::new()).map(|(pages, _)| pages)
}

/// Paginate a YouTube Music playlist `browse` call following ONLY playlist-shelf
/// continuations (`musicPlaylistShelfRenderer` / `musicPlaylistShelfContinuation` /
/// `appendContinuationItemsAction`), never `sectionListRenderer` continuations that
/// lazy-load the "Suggestions" shelf below empty or short playlists.
fn browse_playlist_paginated(yt: &YtMusic, browse_id: &str, max_pages: usize) -> Result<Vec<Value>> {
    let mut pages = Vec::new();
    let first = yt.innertube("browse", json!({ "browseId": browse_id }), false)?;
    let mut next = extract_playlist_continuation(&first, true);
    pages.push(first);
    while let Some(token) = next {
        if pages.len() >= max_pages {
            break;
        }
        match yt.innertube("browse", json!({ "continuation": token }), false) {
            Ok(page) => {
                next = extract_playlist_continuation(&page, false);
                pages.push(page);
            }
            Err(e) => {
                log::debug!("ytmusic: playlist continuation for {browse_id} stopped: {e:#}");
                break;
            }
        }
    }
    Ok(pages)
}

pub(crate) fn extract_playlist_continuation(page: &Value, is_first_page: bool) -> Option<String> {
    if is_first_page {
        let mut shelves = Vec::new();
        collect_renderers(page, "musicPlaylistShelfRenderer", &mut shelves);
        for shelf in shelves {
            if let Some(tok) = extract_continuation(shelf) {
                return Some(tok);
            }
        }
        return None;
    }
    if let Some(cont) = page.pointer("/continuationContents/musicPlaylistShelfContinuation") {
        if let Some(tok) = extract_continuation(cont) {
            return Some(tok);
        }
    }
    if let Some(actions) = page.get("onResponseReceivedActions").and_then(Value::as_array) {
        for action in actions {
            if let Some(items) = action.pointer("/appendContinuationItemsAction/continuationItems") {
                if let Some(tok) = extract_continuation(items) {
                    return Some(tok);
                }
            }
        }
    }
    let mut shelves = Vec::new();
    collect_renderers(page, "musicPlaylistShelfRenderer", &mut shelves);
    for shelf in shelves {
        if let Some(tok) = extract_continuation(shelf) {
            return Some(tok);
        }
    }
    None
}

/// Returns `true` when an incremental recency-ordered feed page overlaps with
/// already-known ids (every item on the page is known, or the trailing item is
/// already known so remaining continuation pages only repeat older entries).
pub(crate) fn page_reached_known_tail(page_ids: &[u64], known: &HashSet<u64>) -> bool {
    if known.is_empty() || page_ids.is_empty() {
        return false;
    }
    let known_count = page_ids.iter().filter(|id| known.contains(id)).count();
    known_count == page_ids.len() || (known_count >= 2 && page_ids.last().is_some_and(|id| known.contains(id)))
}

/// Paginate an InnerTube browse feed, stopping early when `known` is non-empty
/// and a page overlaps the known tail of the recency-ordered list.
/// Returns `(pages, stopped_early)`.
fn browse_paginated_until(
    yt: &YtMusic,
    browse_id: &str,
    require_auth: bool,
    max_pages: usize,
    known: &HashSet<u64>,
    extract_ids: impl Fn(&Value) -> Vec<u64>,
) -> Result<(Vec<Value>, bool)> {
    let mut pages = Vec::new();
    let first = yt.innertube("browse", json!({ "browseId": browse_id }), require_auth)?;
    let mut next = extract_continuation(&first);
    let mut stopped_early = false;
    if !known.is_empty() && next.is_some() && page_reached_known_tail(&extract_ids(&first), known) {
        stopped_early = true;
        next = None;
    }
    pages.push(first);
    while let Some(token) = next {
        if pages.len() >= max_pages {
            break;
        }
        match yt.innertube("browse", json!({ "continuation": token }), require_auth) {
            Ok(page) => {
                next = extract_continuation(&page);
                if !known.is_empty() && next.is_some() && page_reached_known_tail(&extract_ids(&page), known) {
                    stopped_early = true;
                    next = None;
                }
                pages.push(page);
            }
            Err(e) => {
                log::debug!("ytmusic: continuation for {browse_id} stopped: {e:#}");
                break;
            }
        }
    }
    Ok((pages, stopped_early))
}

pub(crate) fn extract_continuation(val: &Value) -> Option<String> {
    let mut stack = vec![val];
    while let Some(cur) = stack.pop() {
        if let Some(obj) = cur.as_object() {
            if let Some(tok) = cur
                .pointer("/continuationItemRenderer/continuationEndpoint/continuationCommand/token")
                .or_else(|| cur.pointer("/nextContinuationData/continuation"))
                .and_then(Value::as_str)
            {
                if !tok.is_empty() {
                    return Some(tok.to_string());
                }
            }
            for (k, v) in obj {
                if k != "responseContext" && k != "trackingParams" {
                    stack.push(v);
                }
            }
        } else if let Some(arr) = cur.as_array() {
            for v in arr.iter().rev() {
                stack.push(v);
            }
        }
    }
    None
}

// ------------------------------------------------------------------ helpers

fn runs_text(v: &Value) -> String {
    v.get("runs")
        .and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(|r| r.get("text").and_then(Value::as_str)).collect::<Vec<_>>().join(""))
        .or_else(|| v.get("simpleText").and_then(Value::as_str).map(str::to_string))
        .unwrap_or_default()
}

fn best_thumbnail(v: &Value) -> Option<String> {
    let thumbs = v
        .pointer("/musicThumbnailRenderer/thumbnail/thumbnails")
        .or_else(|| v.pointer("/croppedSquareThumbnailRenderer/thumbnail/thumbnails"))
        .or_else(|| v.pointer("/thumbnail/thumbnails"))
        .or_else(|| v.get("thumbnails"))
        .and_then(Value::as_array)?;
    let url = thumbs.last().and_then(|t| t.get("url")).and_then(Value::as_str)?;
    if url.is_empty() {
        return None;
    }
    Some(upscale_thumb(url))
}

fn upscale_thumb(url: &str) -> String {
    if let Some(idx) = url.find("=w") {
        if url.contains("googleusercontent.com") || url.contains("ggpht.com") {
            return format!("{}=w544-h544-l90-rj", &url[..idx]);
        }
    }
    url.to_string()
}

/// Parse `"3:45"` or `"1:02:15"` into seconds.
pub(crate) fn parse_duration_secs(text: &str) -> Option<u32> {
    let t = text.trim();
    if t.is_empty() || !t.contains(':') {
        return None;
    }
    let parts: Option<Vec<u32>> = t.split(':').map(|p| p.trim().parse::<u32>().ok()).collect();
    let parts = parts?;
    match parts.as_slice() {
        [m, s] => Some(m * 60 + s),
        [h, m, s] => Some(h * 3600 + m * 60 + s),
        _ => None,
    }
}

fn is_explicit(renderer: &Value) -> bool {
    renderer.get("badges").and_then(Value::as_array).is_some_and(|badges| {
        badges.iter().any(|b| {
            let icon = b.pointer("/musicInlineBadgeRenderer/icon/iconType").and_then(Value::as_str).unwrap_or("");
            icon == "MUSIC_EXPLICIT_BADGE"
        })
    })
}

fn video_type(renderer: &Value) -> Option<&str> {
    renderer
        .pointer("/overlay/musicItemThumbnailOverlayRenderer/content/musicPlayButtonRenderer/playNavigationEndpoint/watchEndpoint/watchEndpointMusicSupportedConfigs/watchEndpointMusicConfig/musicVideoType")
        .or_else(|| renderer.pointer("/flexColumns/0/musicResponsiveListItemFlexColumnRenderer/text/runs/0/navigationEndpoint/watchEndpoint/watchEndpointMusicSupportedConfigs/watchEndpointMusicConfig/musicVideoType"))
        .and_then(Value::as_str)
}

fn extract_video_id(renderer: &Value) -> Option<&str> {
    renderer
        .pointer("/playlistItemData/videoId")
        .or_else(|| {
            renderer.pointer(
                "/overlay/musicItemThumbnailOverlayRenderer/content/musicPlayButtonRenderer/playNavigationEndpoint/watchEndpoint/videoId",
            )
        })
        .or_else(|| {
            renderer
                .pointer("/flexColumns/0/musicResponsiveListItemFlexColumnRenderer/text/runs/0/navigationEndpoint/watchEndpoint/videoId")
        })
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
}

fn is_separator_run(t: &str) -> bool {
    let t = t.trim();
    t.is_empty() || t == "•" || t == "·" || t == "," || t == "&"
}

fn looks_like_year(t: &str) -> bool {
    let t = t.trim();
    t.len() == 4 && t.bytes().all(|b| b.is_ascii_digit()) && (t.starts_with("19") || t.starts_with("20"))
}

fn looks_like_plays_or_type(t: &str) -> bool {
    // Collapse all Unicode whitespace (including NBSP \u{a0} and narrow NBSP \u{202f})
    // because YouTube Music formats Spanish/French/German play counts like "443\u{a0}k\u{a0}reproducciones".
    let l: String = t.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase();
    if l.is_empty() {
        return true;
    }
    matches!(
        l.as_str(),
        "song"
            | "songs"
            | "album"
            | "álbum"
            | "ep"
            | "single"
            | "sencillo"
            | "video"
            | "vídeo"
            | "playlist"
            | "artist"
            | "artista"
            | "artiste"
            | "künstler"
            | "podcast"
            | "episode"
            | "episodio"
            | "canción"
            | "faixa"
            | "titre"
            | "titel"
            | "曲"
            | "アルバム"
            | "シングル"
            | "アーティスト"
    ) || l.ends_with(" plays")
        || l.ends_with(" play")
        || l.ends_with(" views")
        || l.ends_with(" view")
        || l.ends_with(" reproducciones")
        || l.ends_with(" reproducción")
        || l.ends_with(" vistas")
        || l.ends_with(" visualizações")
        || l.ends_with(" reproduções")
        || l.ends_with(" écoutes")
        || l.ends_with(" vues")
        || l.ends_with(" wiedergaben")
        || l.ends_with(" aufrufe")
        || l.ends_with("回再生")
        || l.ends_with("回視聴")
        || l.contains(" monthly audience")
        || l.contains(" oyentes mensuales")
        || l.contains(" ouvintes mensais")
        || l.contains(" auditeurs mensuels")
        || l.contains(" monatliche hörer")
}

/// Extract artists, optional album, and optional duration from a `musicResponsiveListItemRenderer`.
fn parse_item_runs(renderer: &Value, cover: Option<String>) -> (Vec<ArtistRef>, Option<AlbumRef>, u32) {
    let mut artists = Vec::new();
    let mut album: Option<AlbumRef> = None;
    let mut duration = 0u32;

    // Check fixedColumns for duration first (album/playlist rows place duration here).
    if let Some(fixed) = renderer.get("fixedColumns").and_then(Value::as_array) {
        for col in fixed {
            let txt = col.pointer("/musicResponsiveListItemFixedColumnRenderer/text").map(runs_text).unwrap_or_default();
            if let Some(d) = parse_duration_secs(&txt) {
                duration = d;
            }
        }
    }

    let Some(cols) = renderer.get("flexColumns").and_then(Value::as_array) else {
        return (artists, album, duration);
    };

    let mut fallback_artist_texts: Vec<String> = Vec::new();
    for col in cols.iter().skip(1) {
        let Some(runs) = col.pointer("/musicResponsiveListItemFlexColumnRenderer/text/runs").and_then(Value::as_array) else {
            continue;
        };
        for run in runs {
            let txt = run.get("text").and_then(Value::as_str).unwrap_or("").trim();
            if is_separator_run(txt) {
                continue;
            }
            if let Some(d) = parse_duration_secs(txt) {
                if duration == 0 {
                    duration = d;
                }
                continue;
            }
            if looks_like_year(txt) || looks_like_plays_or_type(txt) {
                continue;
            }
            if let Some(bid) = run.pointer("/navigationEndpoint/browseEndpoint/browseId").and_then(Value::as_str) {
                let page_type = run
                    .pointer("/navigationEndpoint/browseEndpoint/browseEndpointContextSupportedConfigs/browseEndpointContextMusicConfig/pageType")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                if bid.starts_with("MPREb_") || page_type == "MUSIC_PAGE_TYPE_ALBUM" {
                    if album.is_none() {
                        album = Some(AlbumRef::yt(Some(bid.to_string()), txt.to_string(), cover.clone()));
                    }
                    continue;
                }
                if bid.starts_with("UC") || bid.starts_with("MPLAUC") || page_type == "MUSIC_PAGE_TYPE_ARTIST" {
                    let clean_id = bid.strip_prefix("MPLA").unwrap_or(bid);
                    artists.push(ArtistRef::yt(Some(clean_id.to_string()), txt.to_string()));
                    continue;
                }
            }
            fallback_artist_texts.push(txt.to_string());
        }
    }

    if artists.is_empty() {
        if let Some(name) = fallback_artist_texts.into_iter().next() {
            artists.push(ArtistRef::yt(None, name));
        }
    }

    (artists, album, duration)
}

fn collect_renderers<'a>(root: &'a Value, key: &str, out: &mut Vec<&'a Value>) {
    let mut stack = vec![root];
    while let Some(cur) = stack.pop() {
        if let Some(obj) = cur.as_object() {
            if let Some(r) = obj.get(key) {
                out.push(r);
            }
            for v in obj.values() {
                stack.push(v);
            }
        } else if let Some(arr) = cur.as_array() {
            for v in arr.iter().rev() {
                stack.push(v);
            }
        }
    }
}

/// Normalize `(title, primary_artist)` for deduplication.
fn dedupe_key(title: &str, artist: &str) -> (String, String) {
    (crate::local::fold(title), crate::local::fold(artist))
}

// ------------------------------------------------------------------ search

/// Parse songs from an InnerTube `/search` response, filtering out video-only/podcast
/// results and deduplicating (preferring official `ATV` audio tracks over `OMV` videos).
pub fn parse_search_songs(raw: &Value) -> Vec<Track> {
    let mut renderers = Vec::new();
    collect_renderers(raw, "musicResponsiveListItemRenderer", &mut renderers);

    let mut by_key: HashMap<(String, String), (usize, bool)> = HashMap::new();
    let mut seen_ids: HashSet<String> = HashSet::new();
    let mut tracks: Vec<Track> = Vec::new();

    for r in renderers {
        let Some(video_id) = extract_video_id(r) else { continue };
        if !seen_ids.insert(video_id.to_string()) {
            continue;
        }
        let vtype = video_type(r);
        // Filter out non-music UGC videos and podcast episodes when type is reported.
        if let Some(vt) = vtype {
            if vt == "MUSIC_VIDEO_TYPE_UGC" || vt == "MUSIC_VIDEO_TYPE_PODCAST_EPISODE" || vt == "MUSIC_VIDEO_TYPE_PRIVATELY_OWNED_TRACK" {
                continue;
            }
        }
        let is_atv = vtype == Some("MUSIC_VIDEO_TYPE_ATV");

        let title = r
            .pointer("/flexColumns/0/musicResponsiveListItemFlexColumnRenderer/text")
            .map(runs_text)
            .unwrap_or_default()
            .trim()
            .to_string();
        if title.is_empty() {
            continue;
        }
        let cover = r.get("thumbnail").and_then(best_thumbnail);
        let (artists, mut album, duration) = parse_item_runs(r, cover.clone());
        // Skip entries with neither duration nor album/artist (typically broken/live/video stubs).
        if duration == 0 && artists.is_empty() {
            continue;
        }
        if album.is_none() {
            if let Some(c) = cover {
                album = Some(AlbumRef { id: 0, title: String::new(), cover: Some(c), source_id: None });
            }
        }
        let primary_artist = artists.first().map(|a| a.name.as_str()).unwrap_or("");
        let dk = dedupe_key(&title, primary_artist);

        let track = Track {
            id: yt_hash_id(video_id),
            title,
            version: None,
            duration,
            artists,
            album,
            explicit: is_explicit(r),
            track_number: 0,
            volume_number: 1,
            audio_quality: "YTMUSIC".into(),
            tags: Vec::new(),
            streamable: true,
            added: None,
            bpm: None,
            local_path: None,
            source: Source::YtMusic,
            source_id: Some(video_id.to_string()),
            source_meta: clear_playlist_item_id(extract_track_source_meta(r, false)),
        };

        if let Some(&(existing_idx, existing_atv)) = by_key.get(&dk) {
            // Prefer official audio track (ATV) over music video (OMV) for the same song.
            if is_atv && !existing_atv {
                tracks[existing_idx] = track;
                by_key.insert(dk, (existing_idx, true));
            }
            continue;
        }
        let idx = tracks.len();
        by_key.insert(dk, (idx, is_atv));
        tracks.push(track);
        if tracks.len() >= 15 {
            break;
        }
    }
    tracks
}

/// Parse albums from an InnerTube `/search` response, deduplicating by browseId and `(title, artist)`.
pub fn parse_search_albums(raw: &Value) -> Vec<Album> {
    let mut renderers = Vec::new();
    collect_renderers(raw, "musicResponsiveListItemRenderer", &mut renderers);

    let mut seen_ids = HashSet::new();
    let mut seen_keys = HashSet::new();
    let mut albums = Vec::new();

    for r in renderers {
        let Some(bid) = r.pointer("/navigationEndpoint/browseEndpoint/browseId").and_then(Value::as_str) else {
            continue;
        };
        if !bid.starts_with("MPREb_") || !seen_ids.insert(bid.to_string()) {
            continue;
        }
        let title = r
            .pointer("/flexColumns/0/musicResponsiveListItemFlexColumnRenderer/text")
            .map(runs_text)
            .unwrap_or_default()
            .trim()
            .to_string();
        if title.is_empty() {
            continue;
        }
        let cover = r.get("thumbnail").and_then(best_thumbnail);
        let (artists, _, _) = parse_item_runs(r, cover.clone());
        let mut year = String::new();
        let mut kind = "ALBUM".to_string();
        if let Some(runs) = r.pointer("/flexColumns/1/musicResponsiveListItemFlexColumnRenderer/text/runs").and_then(Value::as_array) {
            for run in runs {
                let t = run.get("text").and_then(Value::as_str).unwrap_or("").trim();
                if looks_like_year(t) {
                    year = t.to_string();
                } else if matches!(t.to_ascii_uppercase().as_str(), "ALBUM" | "EP" | "SINGLE") {
                    kind = t.to_ascii_uppercase();
                }
            }
        }
        let primary = artists.first().map(|a| a.name.as_str()).unwrap_or("");
        if !seen_keys.insert(dedupe_key(&title, primary)) {
            continue;
        }
        if let Some(pid) = extract_album_audio_playlist_id(r) {
            remember_album_playlist(bid, &pid);
        }
        albums.push(Album {
            id: yt_hash_id(bid),
            title,
            cover,
            artists,
            release_date: year,
            number_of_tracks: 0,
            duration: 0,
            kind,
            explicit: is_explicit(r),
            tags: Vec::new(),
            copyright: String::new(),
            source: Source::YtMusic,
            source_id: Some(bid.to_string()),
        });
        if albums.len() >= 12 {
            break;
        }
    }
    albums
}

// ------------------------------------------------------------------ album page

pub fn parse_album_page(browse_id: &str, raw: &Value) -> Option<(Album, Vec<Track>)> {
    // Support both the newer musicResponsiveHeaderRenderer and legacy musicDetailHeaderRenderer.
    let mut headers = Vec::new();
    collect_renderers(raw, "musicResponsiveHeaderRenderer", &mut headers);
    let legacy_header = if headers.is_empty() {
        collect_renderers(raw, "musicDetailHeaderRenderer", &mut headers);
        true
    } else {
        false
    };
    let header = headers.first().copied();

    let title = header.and_then(|h| h.get("title")).map(runs_text).unwrap_or_default().trim().to_string();
    let cover = header.and_then(|h| h.get("thumbnail")).and_then(best_thumbnail);

    let mut artists = Vec::new();
    let mut year = String::new();
    let mut kind = "ALBUM".to_string();

    if let Some(h) = header {
        // Newer header puts artist in straplineTextOne, subtitle holds type + year.
        let artist_sources = if legacy_header { vec![h.get("subtitle")] } else { vec![h.get("straplineTextOne"), h.get("subtitle")] };
        for src in artist_sources.into_iter().flatten() {
            if let Some(runs) = src.get("runs").and_then(Value::as_array) {
                for run in runs {
                    let t = run.get("text").and_then(Value::as_str).unwrap_or("").trim();
                    if is_separator_run(t) {
                        continue;
                    }
                    if looks_like_year(t) {
                        year = t.to_string();
                        continue;
                    }
                    if matches!(t.to_ascii_uppercase().as_str(), "ALBUM" | "EP" | "SINGLE") {
                        kind = t.to_ascii_uppercase();
                        continue;
                    }
                    if let Some(bid) = run.pointer("/navigationEndpoint/browseEndpoint/browseId").and_then(Value::as_str) {
                        if bid.starts_with("UC") || bid.starts_with("MPLAUC") {
                            let clean = bid.strip_prefix("MPLA").unwrap_or(bid);
                            if !artists.iter().any(|a: &ArtistRef| a.source_id.as_deref() == Some(clean)) {
                                artists.push(ArtistRef::yt(Some(clean.to_string()), t.to_string()));
                            }
                            continue;
                        }
                    }
                    if artists.is_empty() && !looks_like_plays_or_type(t) {
                        artists.push(ArtistRef::yt(None, t.to_string()));
                    }
                }
            }
        }
    }

    let album_ref = AlbumRef::yt(Some(browse_id.to_string()), title.clone(), cover.clone());
    let mut row_renderers = Vec::new();
    collect_renderers(raw, "musicResponsiveListItemRenderer", &mut row_renderers);

    let mut tracks = Vec::new();
    let mut seen_vids = HashSet::new();
    for (idx, r) in row_renderers.into_iter().enumerate() {
        let Some(video_id) = extract_video_id(r) else { continue };
        if !seen_vids.insert(video_id.to_string()) {
            continue;
        }
        let t_title = r
            .pointer("/flexColumns/0/musicResponsiveListItemFlexColumnRenderer/text")
            .map(runs_text)
            .unwrap_or_default()
            .trim()
            .to_string();
        if t_title.is_empty() {
            continue;
        }
        let (mut t_artists, _, duration) = parse_item_runs(r, cover.clone());
        if t_artists.is_empty() {
            t_artists = artists.clone();
        }
        let track_num =
            r.pointer("/index/runs/0/text").and_then(Value::as_str).and_then(|s| s.trim().parse::<u32>().ok()).unwrap_or((idx + 1) as u32);
        tracks.push(Track {
            id: yt_hash_id(video_id),
            title: t_title,
            version: None,
            duration,
            artists: t_artists,
            album: Some(album_ref.clone()),
            explicit: is_explicit(r),
            track_number: track_num,
            volume_number: 1,
            audio_quality: "YTMUSIC".into(),
            tags: Vec::new(),
            streamable: true,
            added: None,
            bpm: None,
            local_path: None,
            source: Source::YtMusic,
            source_id: Some(video_id.to_string()),
            source_meta: clear_playlist_item_id(extract_track_source_meta(r, false)),
        });
    }

    if title.is_empty() && tracks.is_empty() {
        return None;
    }

    if let Some(pid) = extract_album_audio_playlist_id(raw) {
        remember_album_playlist(browse_id, &pid);
    }

    let total_dur: u32 = tracks.iter().map(|t| t.duration).sum();
    let album = Album {
        id: yt_hash_id(browse_id),
        title,
        cover,
        artists,
        release_date: year,
        number_of_tracks: tracks.len() as u32,
        duration: total_dur,
        kind,
        explicit: header.is_some_and(is_explicit) || tracks.iter().any(|t| t.explicit),
        tags: Vec::new(),
        copyright: String::new(),
        source: Source::YtMusic,
        source_id: Some(browse_id.to_string()),
    };
    Some((album, tracks))
}

// ------------------------------------------------------------------ artist page

fn parse_two_row_album(r: &Value, default_artist: &ArtistRef) -> Option<Album> {
    let bid = r.pointer("/navigationEndpoint/browseEndpoint/browseId").and_then(Value::as_str)?;
    if !bid.starts_with("MPREb_") {
        return None;
    }
    let title = r.get("title").map(runs_text).unwrap_or_default().trim().to_string();
    if title.is_empty() {
        return None;
    }
    let cover = r.get("thumbnailRenderer").and_then(best_thumbnail);
    let mut year = String::new();
    let mut kind = "ALBUM".to_string();
    if let Some(runs) = r.pointer("/subtitle/runs").and_then(Value::as_array) {
        for run in runs {
            let t = run.get("text").and_then(Value::as_str).unwrap_or("").trim();
            if looks_like_year(t) {
                year = t.to_string();
            } else if matches!(t.to_ascii_uppercase().as_str(), "ALBUM" | "EP" | "SINGLE") {
                kind = t.to_ascii_uppercase();
            }
        }
    }
    if let Some(pid) = extract_album_audio_playlist_id(r) {
        remember_album_playlist(bid, &pid);
    }
    Some(Album {
        id: yt_hash_id(bid),
        title,
        cover,
        artists: vec![default_artist.clone()],
        release_date: year,
        number_of_tracks: 0,
        duration: 0,
        kind,
        explicit: is_explicit(r),
        tags: Vec::new(),
        copyright: String::new(),
        source: Source::YtMusic,
        source_id: Some(bid.to_string()),
    })
}

fn parse_two_row_artist(r: &Value) -> Option<Artist> {
    let bid = r.pointer("/navigationEndpoint/browseEndpoint/browseId").and_then(Value::as_str)?;
    if !bid.starts_with("UC") {
        return None;
    }
    let name = r.get("title").map(runs_text).unwrap_or_default().trim().to_string();
    if name.is_empty() {
        return None;
    }
    let picture = r.get("thumbnailRenderer").and_then(best_thumbnail);
    Some(Artist { id: yt_hash_id(bid), name, picture, source: Source::YtMusic, source_id: Some(bid.to_string()) })
}

pub fn parse_artist_page(channel_id: &str, raw: &Value) -> Option<ArtistPage> {
    let mut headers = Vec::new();
    collect_renderers(raw, "musicImmersiveHeaderRenderer", &mut headers);
    if headers.is_empty() {
        collect_renderers(raw, "musicVisualHeaderRenderer", &mut headers);
    }
    let header = headers.first().copied();
    let name = header.and_then(|h| h.get("title")).map(runs_text).unwrap_or_default().trim().to_string();
    if name.is_empty() {
        return None;
    }
    let picture = header.and_then(|h| h.get("thumbnail")).and_then(best_thumbnail);
    let bio = header.and_then(|h| h.get("description")).map(runs_text).filter(|s| !s.trim().is_empty());

    let clean_id = channel_id.strip_prefix("MPLA").unwrap_or(channel_id);
    let artist =
        Artist { id: yt_hash_id(clean_id), name: name.clone(), picture, source: Source::YtMusic, source_id: Some(clean_id.to_string()) };
    let artist_ref = ArtistRef::yt(Some(clean_id.to_string()), name);

    // Top tracks from musicShelfRenderer rows.
    let mut top_tracks = Vec::new();
    let mut seen_vids = HashSet::new();
    let mut shelves = Vec::new();
    collect_renderers(raw, "musicShelfRenderer", &mut shelves);
    for shelf in shelves {
        let mut rows = Vec::new();
        collect_renderers(shelf, "musicResponsiveListItemRenderer", &mut rows);
        for r in rows {
            let Some(vid) = extract_video_id(r) else { continue };
            if !seen_vids.insert(vid.to_string()) {
                continue;
            }
            let title = r
                .pointer("/flexColumns/0/musicResponsiveListItemFlexColumnRenderer/text")
                .map(runs_text)
                .unwrap_or_default()
                .trim()
                .to_string();
            if title.is_empty() {
                continue;
            }
            let cover = r.get("thumbnail").and_then(best_thumbnail);
            let (mut artists, mut album, duration) = parse_item_runs(r, cover.clone());
            if artists.is_empty() {
                artists.push(artist_ref.clone());
            }
            if album.is_none() {
                if let Some(c) = cover {
                    album = Some(AlbumRef { id: 0, title: String::new(), cover: Some(c), source_id: None });
                }
            }
            top_tracks.push(Track {
                id: yt_hash_id(vid),
                title,
                version: None,
                duration,
                artists,
                album,
                explicit: is_explicit(r),
                track_number: 0,
                volume_number: 1,
                audio_quality: "YTMUSIC".into(),
                tags: Vec::new(),
                streamable: true,
                added: None,
                bpm: None,
                local_path: None,
                source: Source::YtMusic,
                source_id: Some(vid.to_string()),
                source_meta: clear_playlist_item_id(extract_track_source_meta(r, false)),
            });
        }
    }

    // Albums, singles, and similar artists from musicCarouselShelfRenderer.
    let mut albums = Vec::new();
    let mut singles = Vec::new();
    let mut similar = Vec::new();
    let mut seen_albums = HashSet::new();
    let mut seen_artists = HashSet::new();

    let mut carousels = Vec::new();
    collect_renderers(raw, "musicCarouselShelfRenderer", &mut carousels);
    for c in carousels {
        let heading =
            c.pointer("/header/musicCarouselShelfBasicHeaderRenderer/title").map(runs_text).unwrap_or_default().to_ascii_lowercase();
        let is_singles = heading.contains("single") || heading.contains("sencillo") || heading.contains("ep");

        let mut cards = Vec::new();
        collect_renderers(c, "musicTwoRowItemRenderer", &mut cards);
        for card in cards {
            if let Some(al) = parse_two_row_album(card, &artist_ref) {
                if seen_albums.insert(al.id) {
                    if is_singles || al.kind == "SINGLE" || al.kind == "EP" {
                        singles.push(al);
                    } else {
                        albums.push(al);
                    }
                }
            } else if let Some(ar) = parse_two_row_artist(card) {
                if ar.id != artist.id && seen_artists.insert(ar.id) {
                    similar.push(ar);
                }
            }
        }
    }

    Some(ArtistPage { artist, top_tracks, albums, singles, appears_on: Vec::new(), similar, bio })
}

// ------------------------------------------------------------------ library & playlists

pub fn parse_library_track_rows(raw: &Value) -> Vec<Track> {
    let mut rows = Vec::new();
    collect_renderers(raw, "musicResponsiveListItemRenderer", &mut rows);
    parse_responsive_track_rows(&rows, false)
}

fn parse_playlist_shelf_rows(page: &Value, is_first_page: bool) -> Vec<Track> {
    let mut containers: Vec<&Value> = Vec::new();
    if is_first_page {
        collect_renderers(page, "musicPlaylistShelfRenderer", &mut containers);
    } else {
        if let Some(cont) = page.pointer("/continuationContents/musicPlaylistShelfContinuation") {
            containers.push(cont);
        }
        if let Some(actions) = page.get("onResponseReceivedActions").and_then(Value::as_array) {
            for action in actions {
                if let Some(items) = action.pointer("/appendContinuationItemsAction/continuationItems") {
                    containers.push(items);
                }
            }
        }
        collect_renderers(page, "musicPlaylistShelfRenderer", &mut containers);
    }
    let mut rows = Vec::new();
    for container in containers {
        collect_renderers(container, "musicResponsiveListItemRenderer", &mut rows);
    }
    parse_responsive_track_rows(&rows, true)
}

fn parse_responsive_track_rows(rows: &[&Value], keep_playlist_item_id: bool) -> Vec<Track> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for &r in rows {
        let Some(vid) = extract_video_id(r) else { continue };
        let raw_meta = extract_track_source_meta(r, false);
        let source_meta = if keep_playlist_item_id { raw_meta } else { clear_playlist_item_id(raw_meta) };
        let dedupe_key = if keep_playlist_item_id {
            match source_meta.as_ref().and_then(|m| m.playlist_item_id.as_deref()) {
                Some(sid) => format!("{vid}:{sid}"),
                None => vid.to_string(),
            }
        } else {
            vid.to_string()
        };
        if !seen.insert(dedupe_key) {
            continue;
        }
        let title = r
            .pointer("/flexColumns/0/musicResponsiveListItemFlexColumnRenderer/text")
            .map(runs_text)
            .unwrap_or_default()
            .trim()
            .to_string();
        if title.is_empty() {
            continue;
        }
        let cover = r.get("thumbnail").and_then(best_thumbnail);
        let (artists, mut album, duration) = parse_item_runs(r, cover.clone());
        if album.is_none() {
            if let Some(c) = cover {
                album = Some(AlbumRef { id: 0, title: String::new(), cover: Some(c), source_id: None });
            }
        }
        out.push(Track {
            id: yt_hash_id(vid),
            title,
            version: None,
            duration,
            artists,
            album,
            explicit: is_explicit(r),
            track_number: 0,
            volume_number: 1,
            audio_quality: "YTMUSIC".into(),
            tags: Vec::new(),
            streamable: true,
            added: None,
            bpm: None,
            local_path: None,
            source: Source::YtMusic,
            source_id: Some(vid.to_string()),
            source_meta,
        });
    }
    out
}

pub fn parse_library_albums_page(raw: &Value) -> Vec<Album> {
    let mut cards = Vec::new();
    collect_renderers(raw, "musicTwoRowItemRenderer", &mut cards);
    let mut albums = Vec::new();
    let mut seen = HashSet::new();
    for card in cards {
        let Some(bid) = card.pointer("/navigationEndpoint/browseEndpoint/browseId").and_then(Value::as_str) else {
            continue;
        };
        if !bid.starts_with("MPREb_") || !seen.insert(bid.to_string()) {
            continue;
        }
        let title = card.get("title").map(runs_text).unwrap_or_default().trim().to_string();
        if title.is_empty() {
            continue;
        }
        let cover = card.get("thumbnailRenderer").and_then(best_thumbnail);
        let mut artists = Vec::new();
        let mut year = String::new();
        let mut kind = "ALBUM".to_string();
        if let Some(runs) = card.pointer("/subtitle/runs").and_then(Value::as_array) {
            for run in runs {
                let t = run.get("text").and_then(Value::as_str).unwrap_or("").trim();
                if is_separator_run(t) {
                    continue;
                }
                if looks_like_year(t) {
                    year = t.to_string();
                    continue;
                }
                let upper = t.to_ascii_uppercase();
                if matches!(upper.as_str(), "ALBUM" | "ÁLBUM" | "EP" | "SINGLE" | "SENCILLO") {
                    kind = if upper == "EP" || upper == "SINGLE" || upper == "SENCILLO" { upper } else { "ALBUM".into() };
                    continue;
                }
                if let Some(cid) = run.pointer("/navigationEndpoint/browseEndpoint/browseId").and_then(Value::as_str) {
                    let clean = cid.strip_prefix("MPLA").unwrap_or(cid);
                    artists.push(ArtistRef::yt(Some(clean.to_string()), t.to_string()));
                } else if artists.is_empty() && !looks_like_plays_or_type(t) {
                    artists.push(ArtistRef::yt(None, t.to_string()));
                }
            }
        }
        if let Some(pid) = extract_album_audio_playlist_id(card) {
            remember_album_playlist(bid, &pid);
        }
        albums.push(Album {
            id: yt_hash_id(bid),
            title,
            cover,
            artists,
            release_date: year,
            number_of_tracks: 0,
            duration: 0,
            kind,
            explicit: is_explicit(card),
            tags: Vec::new(),
            copyright: String::new(),
            source: Source::YtMusic,
            source_id: Some(bid.to_string()),
        });
    }
    albums
}

pub fn parse_library_artists_page(raw: &Value) -> Vec<Artist> {
    let mut rows = Vec::new();
    collect_renderers(raw, "musicResponsiveListItemRenderer", &mut rows);
    let mut artists = Vec::new();
    let mut seen = HashSet::new();
    for r in rows {
        let Some(bid) = r.pointer("/navigationEndpoint/browseEndpoint/browseId").and_then(Value::as_str) else {
            continue;
        };
        if !(bid.starts_with("UC") || bid.starts_with("MPLAUC")) {
            continue;
        }
        let clean = bid.strip_prefix("MPLA").unwrap_or(bid);
        if !seen.insert(clean.to_string()) {
            continue;
        }
        let name = r
            .pointer("/flexColumns/0/musicResponsiveListItemFlexColumnRenderer/text")
            .map(runs_text)
            .unwrap_or_default()
            .trim()
            .to_string();
        if name.is_empty() {
            continue;
        }
        let picture = r.get("thumbnail").and_then(best_thumbnail);
        artists.push(Artist { id: yt_hash_id(clean), name, picture, source: Source::YtMusic, source_id: Some(clean.to_string()) });
    }
    artists
}

fn looks_like_playlist_meta_run(t: &str) -> bool {
    let l: String = t.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase();
    if matches!(
        l.as_str(),
        "community playlist"
            | "featured playlist"
            | "lista de reproducción"
            | "lista"
            | "lista de la comunidad"
            | "playlist da comunidade"
            | "playlist de la communauté"
            | "community-playlist"
            | "プレイリスト"
    ) {
        return true;
    }
    let starts_digit = l.chars().next().is_some_and(|c| c.is_ascii_digit());
    starts_digit
        && (l.ends_with(" songs")
            || l.ends_with(" song")
            || l.ends_with(" tracks")
            || l.ends_with(" track")
            || l.ends_with(" canciones")
            || l.ends_with(" canción")
            || l.ends_with(" músicas")
            || l.ends_with(" música")
            || l.ends_with(" titres")
            || l.ends_with(" titre")
            || l.ends_with(" titel")
            || l.ends_with("曲"))
}

fn extract_playlist_author_fallback(runs: Option<&Value>) -> Option<String> {
    let arr = runs.and_then(|v| v.get("runs")).and_then(Value::as_array)?;
    for run in arr {
        let t = run.get("text").and_then(Value::as_str).unwrap_or("").trim();
        if t.is_empty() || is_separator_run(t) || looks_like_plays_or_type(t) || looks_like_playlist_meta_run(t) {
            continue;
        }
        return Some(t.to_string());
    }
    None
}

fn extract_creator_from_runs(runs: Option<&Value>) -> (Option<String>, Option<String>) {
    let Some(arr) = runs.and_then(|v| v.get("runs")).and_then(Value::as_array) else {
        return (None, None);
    };
    for run in arr {
        let Some(bid) = run.pointer("/navigationEndpoint/browseEndpoint/browseId").and_then(Value::as_str) else {
            continue;
        };
        let clean = bid.strip_prefix("MPLA").unwrap_or(bid);
        if clean.starts_with("UC") {
            let name = run.get("text").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
            return (name, Some(clean.to_string()));
        }
    }
    (None, None)
}

fn extract_playlist_creator(header: Option<&Value>, subtitle: Option<&Value>) -> (String, Option<String>) {
    if let Some(h) = header {
        let (n, cid) = extract_creator_from_runs(h.get("straplineTextOne"));
        if cid.is_some() || n.is_some() {
            return (n.unwrap_or_else(|| crate::i18n::t("ytmusic.badge").to_string()), cid);
        }
        let strap = h.get("straplineTextOne").map(runs_text).map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
        let (n2, cid2) = extract_creator_from_runs(h.get("subtitle"));
        if cid2.is_some() {
            return (n2.or(strap).unwrap_or_else(|| crate::i18n::t("ytmusic.badge").to_string()), cid2);
        }
        if let Some(s) = strap {
            return (s, None);
        }
    }
    let (n, cid) = extract_creator_from_runs(subtitle);
    if cid.is_some() || n.is_some() {
        return (n.unwrap_or_else(|| crate::i18n::t("ytmusic.badge").to_string()), cid);
    }
    (crate::i18n::t("ytmusic.badge").to_string(), None)
}

pub fn parse_user_profile(channel_id: &str, raw: &Value) -> Option<UserProfile> {
    let mut headers = Vec::new();
    for kind in [
        "musicImmersiveHeaderRenderer",
        "musicVisualHeaderRenderer",
        "musicResponsiveHeaderRenderer",
        "musicDetailHeaderRenderer",
        "c4TabbedHeaderRenderer",
    ] {
        collect_renderers(raw, kind, &mut headers);
        if !headers.is_empty() {
            break;
        }
    }
    let header = headers.first().copied();
    let microformat = raw.pointer("/microformat/microformatDataRenderer");
    let name = header
        .and_then(|h| h.get("title"))
        .map(runs_text)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| {
            microformat.and_then(|m| m.get("title")).and_then(Value::as_str).map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
        })
        .unwrap_or_default();
    let picture = header
        .and_then(|h| h.get("thumbnail").or_else(|| h.get("foregroundThumbnail")).or_else(|| h.get("avatar")))
        .and_then(best_thumbnail)
        .or_else(|| microformat.and_then(|m| m.get("thumbnail")).and_then(best_thumbnail));

    let mut playlists = Vec::new();
    let mut seen = HashSet::new();
    let mut cards = Vec::new();
    collect_renderers(raw, "musicTwoRowItemRenderer", &mut cards);
    for card in cards {
        let Some(bid) = card.pointer("/navigationEndpoint/browseEndpoint/browseId").and_then(Value::as_str) else {
            continue;
        };
        if !(bid.starts_with("VL") || bid.starts_with("PL")) || is_yt_system_playlist(bid) {
            continue;
        }
        let browse_id = if bid.starts_with("VL") { bid.to_string() } else { format!("VL{bid}") };
        let uuid = format!("yt:{browse_id}");
        if !seen.insert(uuid.clone()) {
            continue;
        }
        let title = card.get("title").map(runs_text).unwrap_or_default().trim().to_string();
        if title.is_empty() {
            continue;
        }
        let image = card.get("thumbnailRenderer").and_then(best_thumbnail);
        let subtitle = card.get("subtitle").map(runs_text).unwrap_or_default();
        let editable = has_playlist_edit_menu(card);
        playlists.push(Playlist {
            uuid,
            title,
            description: subtitle,
            image,
            square_image: None,
            number_of_tracks: 0,
            duration: 0,
            creator: if name.is_empty() { crate::i18n::t("ytmusic.badge").to_string() } else { name.clone() },
            creator_id: 0,
            creator_source_id: Some(channel_id.to_string()),
            kind: if editable { "YTMUSIC_OWN".into() } else { "YTMUSIC".into() },
            source: Source::YtMusic,
            editable,
        });
    }
    let mut rows = Vec::new();
    collect_renderers(raw, "musicResponsiveListItemRenderer", &mut rows);
    for r in rows {
        let Some(bid) = r.pointer("/navigationEndpoint/browseEndpoint/browseId").and_then(Value::as_str) else {
            continue;
        };
        if !(bid.starts_with("VL") || bid.starts_with("PL")) || is_yt_system_playlist(bid) {
            continue;
        }
        let browse_id = if bid.starts_with("VL") { bid.to_string() } else { format!("VL{bid}") };
        let uuid = format!("yt:{browse_id}");
        if !seen.insert(uuid.clone()) {
            continue;
        }
        let title = r
            .pointer("/flexColumns/0/musicResponsiveListItemFlexColumnRenderer/text")
            .map(runs_text)
            .unwrap_or_default()
            .trim()
            .to_string();
        if title.is_empty() {
            continue;
        }
        let subtitle = r
            .pointer("/flexColumns/1/musicResponsiveListItemFlexColumnRenderer/text")
            .map(runs_text)
            .unwrap_or_default()
            .trim()
            .to_string();
        let image = r.get("thumbnail").and_then(best_thumbnail);
        let editable = has_playlist_edit_menu(r);
        playlists.push(Playlist {
            uuid,
            title,
            description: subtitle,
            image,
            square_image: None,
            number_of_tracks: 0,
            duration: 0,
            creator: if name.is_empty() { crate::i18n::t("ytmusic.badge").to_string() } else { name.clone() },
            creator_id: 0,
            creator_source_id: Some(channel_id.to_string()),
            kind: if editable { "YTMUSIC_OWN".into() } else { "YTMUSIC".into() },
            source: Source::YtMusic,
            editable,
        });
    }
    if name.is_empty() && playlists.is_empty() {
        return None;
    }
    Some(UserProfile {
        id: ItemId::yt(channel_id),
        source: Source::YtMusic,
        name: if name.is_empty() { channel_id.to_string() } else { name },
        picture,
        playlists,
    })
}

pub fn parse_library_playlists_page(raw: &Value) -> Vec<Playlist> {
    let mut cards = Vec::new();
    collect_renderers(raw, "musicTwoRowItemRenderer", &mut cards);
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for card in cards {
        let Some(bid) = card.pointer("/navigationEndpoint/browseEndpoint/browseId").and_then(Value::as_str) else {
            continue;
        };
        if !(bid.starts_with("VL") || bid.starts_with("PL")) {
            continue;
        }
        let uuid = format!("yt:{bid}");
        if !seen.insert(uuid.clone()) {
            continue;
        }
        let title = card.get("title").map(runs_text).unwrap_or_default().trim().to_string();
        if title.is_empty() {
            continue;
        }
        let image = card.get("thumbnailRenderer").and_then(best_thumbnail);
        let subtitle = card.get("subtitle").map(runs_text).unwrap_or_default();
        let (creator, creator_source_id) = extract_playlist_creator(None, card.get("subtitle"));
        // Only mark editable when YouTube Music exposes edit/delete actions on the card;
        // saved public playlists created by other users also use `VLPL...` browse ids.
        let editable = !is_yt_system_playlist(bid) && has_playlist_edit_menu(card);
        out.push(Playlist {
            uuid,
            title,
            description: subtitle,
            image,
            square_image: None,
            number_of_tracks: 0,
            duration: 0,
            creator,
            creator_id: 0,
            creator_source_id,
            kind: if editable { "YTMUSIC_OWN".into() } else { "YTMUSIC".into() },
            source: Source::YtMusic,
            editable,
        });
    }
    out
}

pub fn parse_playlist_pages(yt_uuid: &str, first: &Value, pages: &[Value]) -> Option<(Playlist, Vec<Track>)> {
    let mut editable_headers = Vec::new();
    collect_renderers(first, "musicEditablePlaylistDetailHeaderRenderer", &mut editable_headers);
    let has_editable_header = !editable_headers.is_empty();

    let mut headers = Vec::new();
    collect_renderers(first, "musicResponsiveHeaderRenderer", &mut headers);
    if headers.is_empty() {
        collect_renderers(first, "musicDetailHeaderRenderer", &mut headers);
    }
    let mut edit_headers = Vec::new();
    collect_renderers(first, "musicPlaylistEditHeaderRenderer", &mut edit_headers);

    let mut playlist_shelves = Vec::new();
    collect_renderers(first, "musicPlaylistShelfRenderer", &mut playlist_shelves);
    let has_playlist_structure = has_editable_header || !headers.is_empty() || !edit_headers.is_empty() || !playlist_shelves.is_empty();

    let header = headers.first().copied();
    let edit_header = edit_headers.first().copied();
    let microformat = first.pointer("/microformat/microformatDataRenderer");

    let title = header
        .and_then(|h| h.get("title"))
        .map(runs_text)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| edit_header.and_then(|h| h.get("title")).map(runs_text).map(|s| s.trim().to_string()).filter(|s| !s.is_empty()))
        .or_else(|| {
            microformat.and_then(|m| m.get("title")).and_then(Value::as_str).map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
        })
        .unwrap_or_default();

    let description = header
        .and_then(|h| h.pointer("/description/musicDescriptionShelfRenderer/description").or_else(|| h.get("description")))
        .map(runs_text)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| edit_header.and_then(|h| h.get("description")).map(runs_text).map(|s| s.trim().to_string()).filter(|s| !s.is_empty()))
        .unwrap_or_default();

    let image = header
        .and_then(|h| h.get("thumbnail"))
        .and_then(best_thumbnail)
        .or_else(|| microformat.and_then(|m| m.get("thumbnail")).and_then(best_thumbnail));

    let mut tracks = Vec::new();
    let mut seen = HashSet::new();
    for (idx, page) in pages.iter().enumerate() {
        for t in parse_playlist_shelf_rows(page, idx == 0) {
            if let Some(vid) = t.yt_video_id() {
                let row_key = match t.playlist_item_id() {
                    Some(sid) => format!("{vid}:{sid}"),
                    None => vid.to_string(),
                };
                if seen.insert(row_key) {
                    tracks.push(t);
                }
            }
        }
    }
    if !has_playlist_structure && title.is_empty() && tracks.is_empty() {
        return None;
    }
    let raw_id = yt_uuid.strip_prefix("yt:").unwrap_or(yt_uuid);
    let header_has_edit = header.is_some_and(has_playlist_edit_menu)
        || editable_headers.iter().any(|h| has_playlist_edit_menu(h))
        || playlist_shelves.iter().any(|s| has_playlist_edit_menu(s));
    let editable = !is_yt_system_playlist(raw_id) && (has_editable_header || header_has_edit);
    let (creator, creator_source_id) = extract_playlist_creator(header, header.and_then(|h| h.get("subtitle")));
    let total_dur: u32 = tracks.iter().map(|t| t.duration).sum();
    let playlist = Playlist {
        uuid: yt_uuid.to_string(),
        title: if title.is_empty() { crate::i18n::t("playlist").to_string() } else { title },
        description,
        image,
        square_image: None,
        number_of_tracks: tracks.len() as u32,
        duration: total_dur,
        creator,
        creator_id: 0,
        creator_source_id,
        kind: if editable { "YTMUSIC_OWN".into() } else { "YTMUSIC".into() },
        source: Source::YtMusic,
        editable,
    };
    Some((playlist, tracks))
}

fn clean_playlist_id(playlist_id: &str) -> &str {
    let s = playlist_id.strip_prefix("yt:").unwrap_or(playlist_id);
    s.strip_prefix("VL").unwrap_or(s)
}

fn is_yt_system_playlist(id: &str) -> bool {
    let clean = clean_playlist_id(id);
    matches!(clean, "LM" | "SE" | "LL" | "WL")
        || clean.starts_with("RDCLAK")
        || clean.starts_with("RDAM")
        || clean.starts_with("RDEM")
        || clean.starts_with("OLAK5uy_")
}

fn has_playlist_edit_menu(root: &Value) -> bool {
    let mut items = Vec::new();
    collect_renderers(root, "menuNavigationItemRenderer", &mut items);
    collect_renderers(root, "menuServiceItemRenderer", &mut items);
    for item in items {
        let icon = item.pointer("/icon/iconType").and_then(Value::as_str).unwrap_or("");
        if matches!(icon, "DELETE" | "EDIT" | "REMOVE_FROM_PLAYLIST") {
            return true;
        }
        if item.pointer("/navigationEndpoint/confirmDialogEndpoint").is_some()
            || item.pointer("/serviceEndpoint/deletePlaylistEndpoint").is_some()
            || item.pointer("/serviceEndpoint/playlistEditEndpoint").is_some()
        {
            return true;
        }
    }
    false
}

fn clear_playlist_item_id(meta: Option<TrackSourceMeta>) -> Option<TrackSourceMeta> {
    let mut meta = meta?;
    meta.playlist_item_id = None;
    (!meta.is_empty()).then_some(meta)
}

fn extract_remove_set_video_id(val: &Value) -> Option<String> {
    let mut stack = vec![val];
    while let Some(cur) = stack.pop() {
        match cur {
            Value::Object(map) => {
                if let Some(actions) = cur.pointer("/playlistEditEndpoint/actions").and_then(Value::as_array) {
                    for a in actions {
                        if a.get("action").and_then(Value::as_str) == Some("ACTION_REMOVE_VIDEO") {
                            if let Some(sid) = a.get("setVideoId").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                                return Some(sid.to_string());
                            }
                        }
                    }
                }
                for (k, v) in map {
                    if k != "responseContext" && k != "trackingParams" {
                        stack.push(v);
                    }
                }
            }
            Value::Array(arr) => {
                for v in arr.iter().rev() {
                    stack.push(v);
                }
            }
            _ => {}
        }
    }
    None
}

/// Extract provider-native action metadata from a `musicResponsiveListItemRenderer`:
/// library add/remove feedback tokens, playlist `setVideoId`, liked status, and video flag.
pub(crate) fn extract_track_source_meta(r: &Value, is_video: bool) -> Option<TrackSourceMeta> {
    let mut meta = TrackSourceMeta { is_video, ..Default::default() };

    if let Some(sid) = r
        .pointer("/playlistItemData/playlistSetVideoId")
        .or_else(|| r.pointer("/playlistItemData/setVideoId"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    {
        meta.playlist_item_id = Some(sid.to_string());
    }

    if let Some(status) = r.pointer("/menu/menuRenderer/likeStatus").and_then(Value::as_str) {
        match status {
            "LIKE" => meta.is_liked = Some(true),
            "INDIFFERENT" | "DISLIKE" => meta.is_liked = Some(false),
            _ => {}
        }
    }

    if let Some(items) = r.pointer("/menu/menuRenderer/items").and_then(Value::as_array) {
        for item in items {
            if let Some(toggle) = item.get("toggleMenuServiceItemRenderer") {
                let default_icon = toggle.pointer("/defaultIcon/iconType").and_then(Value::as_str).unwrap_or("");
                let default_tok = toggle
                    .pointer("/defaultServiceEndpoint/feedbackEndpoint/feedbackToken")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty());
                let toggled_tok = toggle
                    .pointer("/toggledServiceEndpoint/feedbackEndpoint/feedbackToken")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty());
                match default_icon {
                    "LIBRARY_ADD" => {
                        if let Some(t) = default_tok {
                            meta.library_add_token = Some(t.to_string());
                        }
                        if let Some(t) = toggled_tok {
                            meta.library_remove_token = Some(t.to_string());
                        }
                    }
                    "LIBRARY_SAVED" | "LIBRARY_REMOVE" | "CHECK" => {
                        if let Some(t) = default_tok {
                            meta.library_remove_token = Some(t.to_string());
                        }
                        if let Some(t) = toggled_tok {
                            meta.library_add_token = Some(t.to_string());
                        }
                    }
                    _ => {}
                }
            }
            if meta.playlist_item_id.is_none() {
                meta.playlist_item_id = extract_remove_set_video_id(item);
            }
        }
    }

    (!meta.is_empty()).then_some(meta)
}

/// Parse video search results (`SEARCH_VIDEOS_PARAMS`), allowing OMV and UGC music videos,
/// live performances, and covers. Never fabricates bogus albums or artist pages.
pub fn parse_search_videos(raw: &Value) -> Vec<Track> {
    let mut renderers = Vec::new();
    collect_renderers(raw, "musicResponsiveListItemRenderer", &mut renderers);
    let mut videos = Vec::new();
    let mut seen = HashSet::new();
    for r in renderers {
        let Some(vid) = extract_video_id(r) else { continue };
        if !seen.insert(vid.to_string()) {
            continue;
        }
        let vtype = video_type(r);
        if matches!(vtype, Some("MUSIC_VIDEO_TYPE_PODCAST_EPISODE")) {
            continue;
        }
        let title = r
            .pointer("/flexColumns/0/musicResponsiveListItemFlexColumnRenderer/text")
            .map(runs_text)
            .unwrap_or_default()
            .trim()
            .to_string();
        if title.is_empty() {
            continue;
        }
        let cover = r.get("thumbnail").and_then(best_thumbnail);
        let mut artists = Vec::new();
        let mut duration = 0u32;
        if let Some(runs) = r.pointer("/flexColumns/1/musicResponsiveListItemFlexColumnRenderer/text/runs").and_then(Value::as_array) {
            for run in runs {
                let t = run.get("text").and_then(Value::as_str).unwrap_or("").trim();
                if is_separator_run(t) {
                    continue;
                }
                if let Some(secs) = parse_duration_secs(t) {
                    duration = secs;
                    continue;
                }
                if looks_like_plays_or_type(t) || looks_like_year(t) {
                    continue;
                }
                if let Some(bid) = run.pointer("/navigationEndpoint/browseEndpoint/browseId").and_then(Value::as_str) {
                    let clean = bid.strip_prefix("MPLA").unwrap_or(bid);
                    if clean.starts_with("UC") {
                        artists.push(ArtistRef::yt(Some(clean.to_string()), t.to_string()));
                        continue;
                    }
                }
                if artists.is_empty() {
                    artists.push(ArtistRef::yt(None, t.to_string()));
                }
            }
        }
        // Cover-only AlbumRef (id=0, title="", source_id=None) so artwork renders without creating a bogus album link.
        let album = cover.map(|c| AlbumRef { id: 0, title: String::new(), cover: Some(c), source_id: None });
        videos.push(Track {
            id: yt_hash_id(vid),
            title,
            version: None,
            duration,
            artists,
            album,
            explicit: is_explicit(r),
            track_number: 0,
            volume_number: 1,
            audio_quality: "YTMUSIC".into(),
            tags: Vec::new(),
            streamable: true,
            added: None,
            bpm: None,
            local_path: None,
            source: Source::YtMusic,
            source_id: Some(vid.to_string()),
            source_meta: clear_playlist_item_id(extract_track_source_meta(r, true)),
        });
        if videos.len() >= 15 {
            break;
        }
    }
    videos
}

/// Parse artists from an InnerTube `/search` response (`SEARCH_ARTISTS_PARAMS`).
pub fn parse_search_artists(raw: &Value) -> Vec<Artist> {
    let mut rows = Vec::new();
    collect_renderers(raw, "musicResponsiveListItemRenderer", &mut rows);
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for r in rows {
        let Some(bid) = r.pointer("/navigationEndpoint/browseEndpoint/browseId").and_then(Value::as_str) else {
            continue;
        };
        let clean = bid.strip_prefix("MPLA").unwrap_or(bid);
        if !clean.starts_with("UC") || !seen.insert(clean.to_string()) {
            continue;
        }
        let name = r
            .pointer("/flexColumns/0/musicResponsiveListItemFlexColumnRenderer/text")
            .map(runs_text)
            .unwrap_or_default()
            .trim()
            .to_string();
        if name.is_empty() {
            continue;
        }
        let picture = r.get("thumbnail").and_then(best_thumbnail);
        out.push(Artist { id: yt_hash_id(clean), name, picture, source: Source::YtMusic, source_id: Some(clean.to_string()) });
        if out.len() >= 12 {
            break;
        }
    }
    out
}

/// Parse playlists from an InnerTube `/search` response (`SEARCH_FEATURED_PLAYLISTS_PARAMS` / `SEARCH_COMMUNITY_PLAYLISTS_PARAMS`).
pub fn parse_search_playlists(raw: &Value) -> Vec<Playlist> {
    let mut rows = Vec::new();
    collect_renderers(raw, "musicResponsiveListItemRenderer", &mut rows);
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for r in rows {
        let bid = r.pointer("/navigationEndpoint/browseEndpoint/browseId").and_then(Value::as_str).or_else(|| {
            r.pointer("/menu/menuRenderer/items/0/menuNavigationItemRenderer/navigationEndpoint/watchPlaylistEndpoint/playlistId")
                .and_then(Value::as_str)
        });
        let Some(bid) = bid else { continue };
        let clean = clean_playlist_id(bid);
        if clean.is_empty() {
            continue;
        }
        let browse_id = if bid.starts_with("VL") { bid.to_string() } else { format!("VL{clean}") };
        let uuid = format!("yt:{browse_id}");
        if !seen.insert(uuid.clone()) {
            continue;
        }
        let title = r
            .pointer("/flexColumns/0/musicResponsiveListItemFlexColumnRenderer/text")
            .map(runs_text)
            .unwrap_or_default()
            .trim()
            .to_string();
        if title.is_empty() {
            continue;
        }
        let subtitle = r
            .pointer("/flexColumns/1/musicResponsiveListItemFlexColumnRenderer/text")
            .map(runs_text)
            .unwrap_or_default()
            .trim()
            .to_string();
        let sub_val = r.pointer("/flexColumns/1/musicResponsiveListItemFlexColumnRenderer/text");
        let (run_creator, creator_source_id) = extract_creator_from_runs(sub_val);
        let creator = run_creator
            .or_else(|| extract_playlist_author_fallback(sub_val))
            .unwrap_or_else(|| crate::i18n::t("ytmusic.badge").to_string());
        let image = r.get("thumbnail").and_then(best_thumbnail);
        out.push(Playlist {
            uuid,
            title,
            description: subtitle,
            image,
            square_image: None,
            number_of_tracks: 0,
            duration: 0,
            creator,
            creator_id: 0,
            creator_source_id,
            kind: "YTMUSIC".into(),
            source: Source::YtMusic,
            editable: false,
        });
        if out.len() >= 12 {
            break;
        }
    }
    out
}

/// Parse the "Top result" card (`musicCardShelfRenderer`) from an unfiltered `/search` response.
pub fn parse_search_top_result(raw: &Value) -> Option<Item> {
    let mut cards = Vec::new();
    collect_renderers(raw, "musicCardShelfRenderer", &mut cards);
    let card = cards.first().copied()?;
    let title = card.get("title").map(runs_text).unwrap_or_default().trim().to_string();
    if title.is_empty() {
        return None;
    }
    let cover = card.get("thumbnail").and_then(best_thumbnail);

    if let Some(vid) = card
        .pointer("/title/runs/0/navigationEndpoint/watchEndpoint/videoId")
        .or_else(|| card.pointer("/onTap/watchEndpoint/videoId"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    {
        let vtype = card
            .pointer(
                "/title/runs/0/navigationEndpoint/watchEndpoint/watchEndpointMusicSupportedConfigs/watchEndpointMusicConfig/musicVideoType",
            )
            .or_else(|| card.pointer("/onTap/watchEndpoint/watchEndpointMusicSupportedConfigs/watchEndpointMusicConfig/musicVideoType"))
            .and_then(Value::as_str);
        let is_video = matches!(vtype, Some("MUSIC_VIDEO_TYPE_OMV" | "MUSIC_VIDEO_TYPE_UGC"));
        let mut artists = Vec::new();
        let mut duration = 0u32;
        if let Some(runs) = card.pointer("/subtitle/runs").and_then(Value::as_array) {
            for run in runs {
                let t = run.get("text").and_then(Value::as_str).unwrap_or("").trim();
                if is_separator_run(t) || looks_like_plays_or_type(t) {
                    continue;
                }
                if let Some(secs) = parse_duration_secs(t) {
                    duration = secs;
                    continue;
                }
                if let Some(cid) = run.pointer("/navigationEndpoint/browseEndpoint/browseId").and_then(Value::as_str) {
                    let clean = cid.strip_prefix("MPLA").unwrap_or(cid);
                    if clean.starts_with("UC") {
                        artists.push(ArtistRef::yt(Some(clean.to_string()), t.to_string()));
                    }
                }
            }
        }
        let album = cover.map(|c| AlbumRef { id: 0, title: String::new(), cover: Some(c), source_id: None });
        return Some(Item::Track(Track {
            id: yt_hash_id(vid),
            title,
            version: None,
            duration,
            artists,
            album,
            explicit: is_explicit(card),
            track_number: 0,
            volume_number: 1,
            audio_quality: "YTMUSIC".into(),
            tags: Vec::new(),
            streamable: true,
            added: None,
            bpm: None,
            local_path: None,
            source: Source::YtMusic,
            source_id: Some(vid.to_string()),
            source_meta: is_video.then_some(TrackSourceMeta { is_video: true, ..Default::default() }),
        }));
    }

    let bid = card
        .pointer("/title/runs/0/navigationEndpoint/browseEndpoint/browseId")
        .or_else(|| card.pointer("/onTap/browseEndpoint/browseId"))
        .and_then(Value::as_str)?;
    let clean = bid.strip_prefix("MPLA").unwrap_or(bid);
    if clean.starts_with("UC") {
        return Some(Item::Artist(Artist {
            id: yt_hash_id(clean),
            name: title,
            picture: cover,
            source: Source::YtMusic,
            source_id: Some(clean.to_string()),
        }));
    }
    if bid.starts_with("MPREb_") {
        return Some(Item::Album(Album {
            id: yt_hash_id(bid),
            title,
            cover,
            artists: Vec::new(),
            release_date: String::new(),
            number_of_tracks: 0,
            duration: 0,
            kind: "ALBUM".into(),
            explicit: is_explicit(card),
            tags: Vec::new(),
            copyright: String::new(),
            source: Source::YtMusic,
            source_id: Some(bid.to_string()),
        }));
    }
    if bid.starts_with("VL") || bid.starts_with("PL") {
        let browse_id = if bid.starts_with("VL") { bid.to_string() } else { format!("VL{bid}") };
        let (creator, creator_source_id) = extract_playlist_creator(None, card.get("subtitle"));
        return Some(Item::Playlist(Playlist {
            uuid: format!("yt:{browse_id}"),
            title,
            description: card.get("subtitle").map(runs_text).unwrap_or_default(),
            image: cover,
            square_image: None,
            number_of_tracks: 0,
            duration: 0,
            creator,
            creator_id: 0,
            creator_source_id,
            kind: "YTMUSIC".into(),
            source: Source::YtMusic,
            editable: false,
        }));
    }
    None
}

/// Parse `playlistPanelVideoRenderer` items from an InnerTube `/next` radio response.
pub fn parse_radio_tracks(raw: &Value) -> Vec<Track> {
    let mut items = Vec::new();
    collect_renderers(raw, "playlistPanelVideoRenderer", &mut items);
    let mut tracks = Vec::new();
    let mut seen = HashSet::new();
    for item in items {
        let Some(vid) = item.get("videoId").and_then(Value::as_str).filter(|s| !s.is_empty()) else { continue };
        if !seen.insert(vid.to_string()) {
            continue;
        }
        let title = item.get("title").map(runs_text).unwrap_or_default().trim().to_string();
        if title.is_empty() {
            continue;
        }
        let duration = item.get("lengthText").map(runs_text).and_then(|s| parse_duration_secs(&s)).unwrap_or(0);
        let cover = item.get("thumbnail").and_then(best_thumbnail);
        let mut artists = Vec::new();
        let mut album_ref = None;
        if let Some(runs) = item.pointer("/longBylineText/runs").and_then(Value::as_array) {
            for run in runs {
                let t = run.get("text").and_then(Value::as_str).unwrap_or("").trim();
                if is_separator_run(t) || looks_like_plays_or_type(t) || looks_like_year(t) {
                    continue;
                }
                if let Some(bid) = run.pointer("/navigationEndpoint/browseEndpoint/browseId").and_then(Value::as_str) {
                    let clean = bid.strip_prefix("MPLA").unwrap_or(bid);
                    if clean.starts_with("UC") {
                        artists.push(ArtistRef::yt(Some(clean.to_string()), t.to_string()));
                    } else if bid.starts_with("MPREb_") && album_ref.is_none() {
                        album_ref = Some(AlbumRef::yt(Some(bid.to_string()), t.to_string(), cover.clone()));
                    }
                } else if artists.is_empty() {
                    artists.push(ArtistRef::yt(None, t.to_string()));
                }
            }
        }
        if album_ref.is_none() {
            if let Some(c) = cover {
                album_ref = Some(AlbumRef { id: 0, title: String::new(), cover: Some(c), source_id: None });
            }
        }
        tracks.push(Track {
            id: yt_hash_id(vid),
            title,
            version: None,
            duration,
            artists,
            album: album_ref,
            explicit: is_explicit(item),
            track_number: 0,
            volume_number: 1,
            audio_quality: "YTMUSIC".into(),
            tags: Vec::new(),
            streamable: true,
            added: None,
            bpm: None,
            local_path: None,
            source: Source::YtMusic,
            source_id: Some(vid.to_string()),
            source_meta: clear_playlist_item_id(extract_track_source_meta(item, false)),
        });
        if tracks.len() >= 25 {
            break;
        }
    }
    tracks
}

pub(crate) fn create_playlist_body(title: &str, description: &str, video_ids: &[String]) -> Value {
    let mut body = json!({
        "title": title,
        "description": description,
        "privacyStatus": "PRIVATE",
    });
    if !video_ids.is_empty() {
        body["videoIds"] = json!(video_ids);
    }
    body
}

pub(crate) fn add_videos_body(playlist_id: &str, video_ids: &[String]) -> Value {
    let pid = clean_playlist_id(playlist_id);
    let actions: Vec<Value> = video_ids.iter().map(|vid| json!({ "action": "ACTION_ADD_VIDEO", "addedVideoId": vid })).collect();
    json!({
        "playlistId": pid,
        "actions": actions,
    })
}

pub(crate) fn remove_video_from_playlist_body(playlist_id: &str, video_id: &str, set_video_id: &str) -> Value {
    let pid = clean_playlist_id(playlist_id);
    json!({
        "playlistId": pid,
        "actions": [{
            "action": "ACTION_REMOVE_VIDEO",
            "removedVideoId": video_id,
            "setVideoId": set_video_id,
        }]
    })
}

pub(crate) fn edit_playlist_body(playlist_id: &str, title: &str, description: &str) -> Value {
    let pid = clean_playlist_id(playlist_id);
    json!({
        "playlistId": pid,
        "actions": [
            { "action": "ACTION_SET_PLAYLIST_NAME", "playlistName": title },
            { "action": "ACTION_SET_PLAYLIST_DESCRIPTION", "playlistDescription": description },
        ]
    })
}

pub(crate) fn delete_playlist_body(playlist_id: &str) -> Value {
    let pid = clean_playlist_id(playlist_id);
    json!({ "playlistId": pid })
}

/// Returns `true` when an InnerTube error message indicates the target resource
/// (such as a deleted YouTube Music playlist) no longer exists.
/// Auth, network/timeout, HTTP 400, and 5xx errors return `false`.
pub fn is_not_found_error(msg: &str) -> bool {
    if crate::ytmusic::classify_error(msg) != crate::ytmusic::ErrorKind::Other {
        return false;
    }
    let low = msg.to_ascii_lowercase();
    low.contains("http 404") || low.contains("not_found") || low.contains("not found")
}

/// Create a private YouTube Music playlist and return its raw `playlistId`.
pub fn create_playlist(yt: &YtMusic, title: &str, description: &str, video_ids: &[String]) -> Result<String> {
    let body = create_playlist_body(title, description, video_ids);
    let raw = yt.innertube("playlist/create", body, true)?;
    let pid = raw
        .get("playlistId")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| anyhow!("YouTube Music did not return a playlistId"))?;
    Ok(pid.to_string())
}

/// Append video IDs to an existing YouTube Music playlist.
pub fn add_videos_to_playlist(yt: &YtMusic, playlist_id: &str, video_ids: &[String]) -> Result<()> {
    if video_ids.is_empty() {
        return Ok(());
    }
    let body = add_videos_body(playlist_id, video_ids);
    yt.innertube("browse/edit_playlist", body, true).map(|_| ())
}

/// Remove a single video item from an owned YouTube Music playlist (requires its `setVideoId`).
pub fn remove_video_from_playlist(yt: &YtMusic, playlist_id: &str, video_id: &str, set_video_id: &str) -> Result<()> {
    let pid = clean_playlist_id(playlist_id);
    if pid.is_empty() || video_id.is_empty() || set_video_id.is_empty() {
        return Err(anyhow!("Missing playlistId, videoId, or setVideoId for playlist removal"));
    }
    let body = remove_video_from_playlist_body(pid, video_id, set_video_id);
    yt.innertube("browse/edit_playlist", body, true).map(|_| ())
}

/// Rename / update description of an owned YouTube Music playlist.
pub fn edit_playlist(yt: &YtMusic, playlist_id: &str, title: &str, description: &str) -> Result<()> {
    let body = edit_playlist_body(playlist_id, title, description);
    yt.innertube("browse/edit_playlist", body, true).map(|_| ())
}

/// Delete an owned YouTube Music playlist.
pub fn delete_playlist(yt: &YtMusic, playlist_id: &str) -> Result<()> {
    let body = delete_playlist_body(playlist_id);
    yt.innertube("playlist/delete", body, true).map(|_| ())
}

/// Save or remove another user's YouTube Music playlist in the signed-in user's library.
pub fn set_save_playlist(yt: &YtMusic, playlist_id: &str, save: bool) -> Result<()> {
    let pid = clean_playlist_id(playlist_id);
    let endpoint = if save { "like/like" } else { "like/removelike" };
    yt.innertube(endpoint, save_album_body(pid), true).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_duration_handles_mm_ss_and_hh_mm_ss() {
        assert_eq!(parse_duration_secs("3:45"), Some(225));
        assert_eq!(parse_duration_secs("1:02:15"), Some(3735));
        assert_eq!(parse_duration_secs("not a time"), None);
    }

    #[test]
    fn search_songs_filters_ugc_and_prefers_atv_over_omv() {
        let raw = json!({
            "contents": [
                {
                    "musicResponsiveListItemRenderer": {
                        "playlistItemData": { "videoId": "omv_id_1" },
                        "overlay": { "musicItemThumbnailOverlayRenderer": { "content": { "musicPlayButtonRenderer": {
                            "playNavigationEndpoint": { "watchEndpoint": {
                                "videoId": "omv_id_1",
                                "watchEndpointMusicSupportedConfigs": { "watchEndpointMusicConfig": { "musicVideoType": "MUSIC_VIDEO_TYPE_OMV" } }
                            }}
                        }}}},
                        "flexColumns": [
                            { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Instant Crush" }] } } },
                            { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [
                                { "text": "Daft Punk", "navigationEndpoint": { "browseEndpoint": { "browseId": "UC_daft" } } },
                                { "text": " • " },
                                { "text": "Random Access Memories", "navigationEndpoint": { "browseEndpoint": { "browseId": "MPREb_ram" } } },
                                { "text": " • " },
                                { "text": "5:37" }
                            ] } } }
                        ]
                    }
                },
                {
                    "musicResponsiveListItemRenderer": {
                        "playlistItemData": { "videoId": "atv_id_1" },
                        "overlay": { "musicItemThumbnailOverlayRenderer": { "content": { "musicPlayButtonRenderer": {
                            "playNavigationEndpoint": { "watchEndpoint": {
                                "videoId": "atv_id_1",
                                "watchEndpointMusicSupportedConfigs": { "watchEndpointMusicConfig": { "musicVideoType": "MUSIC_VIDEO_TYPE_ATV" } }
                            }}
                        }}}},
                        "flexColumns": [
                            { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Instant Crush" }] } } },
                            { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [
                                { "text": "Daft Punk", "navigationEndpoint": { "browseEndpoint": { "browseId": "UC_daft" } } },
                                { "text": " • " },
                                { "text": "Random Access Memories", "navigationEndpoint": { "browseEndpoint": { "browseId": "MPREb_ram" } } },
                                { "text": " • " },
                                { "text": "5:37" }
                            ] } } }
                        ]
                    }
                },
                {
                    "musicResponsiveListItemRenderer": {
                        "playlistItemData": { "videoId": "ugc_vid" },
                        "overlay": { "musicItemThumbnailOverlayRenderer": { "content": { "musicPlayButtonRenderer": {
                            "playNavigationEndpoint": { "watchEndpoint": {
                                "videoId": "ugc_vid",
                                "watchEndpointMusicSupportedConfigs": { "watchEndpointMusicConfig": { "musicVideoType": "MUSIC_VIDEO_TYPE_UGC" } }
                            }}
                        }}}},
                        "flexColumns": [
                            { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Fan Cover Video" }] } } },
                            { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Random Channel" }, { "text": "4:00" }] } } }
                        ]
                    }
                }
            ]
        });

        let tracks = parse_search_songs(&raw);
        assert_eq!(tracks.len(), 1, "UGC dropped and OMV replaced by ATV");
        assert_eq!(tracks[0].yt_video_id(), Some("atv_id_1"));
        assert_eq!(tracks[0].duration, 337);
        assert_eq!(tracks[0].album.as_ref().and_then(|a| a.source_id.as_deref()), Some("MPREb_ram"));
        assert_eq!(tracks[0].artists[0].source_id.as_deref(), Some("UC_daft"));
    }

    #[test]
    fn parse_album_and_artist_pages_from_innertube_shapes() {
        let album_raw = json!({
            "header": {
                "musicResponsiveHeaderRenderer": {
                    "title": { "runs": [{ "text": "Discovery" }] },
                    "straplineTextOne": { "runs": [{ "text": "Daft Punk", "navigationEndpoint": { "browseEndpoint": { "browseId": "UC_daft" } } }] },
                    "subtitle": { "runs": [{ "text": "Album" }, { "text": " • " }, { "text": "2001" }] },
                    "thumbnail": { "musicThumbnailRenderer": { "thumbnail": { "thumbnails": [{ "url": "https://lh3.googleusercontent.com/abc=w120-h120" }] } } }
                }
            },
            "contents": [
                {
                    "musicResponsiveListItemRenderer": {
                        "index": { "runs": [{ "text": "1" }] },
                        "playlistItemData": { "videoId": "vid_one_more_time" },
                        "flexColumns": [
                            { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "One More Time" }] } } }
                        ],
                        "fixedColumns": [
                            { "musicResponsiveListItemFixedColumnRenderer": { "text": { "runs": [{ "text": "5:20" }] } } }
                        ]
                    }
                }
            ]
        });
        let (album, tracks) = parse_album_page("MPREb_disc", &album_raw).unwrap();
        assert_eq!(album.title, "Discovery");
        assert_eq!(album.year(), "2001");
        assert_eq!(album.source, Source::YtMusic);
        assert_eq!(album.cover.as_deref(), Some("https://lh3.googleusercontent.com/abc=w544-h544-l90-rj"));
        assert_eq!(tracks.len(), 1);
        assert_eq!(tracks[0].title, "One More Time");
        assert_eq!(tracks[0].duration, 320);
        assert_eq!(tracks[0].track_number, 1);
        assert_eq!(tracks[0].artists[0].name, "Daft Punk");

        let artist_raw = json!({
            "header": {
                "musicImmersiveHeaderRenderer": {
                    "title": { "runs": [{ "text": "Daft Punk" }] },
                    "description": { "runs": [{ "text": "French electronic duo." }] }
                }
            },
            "contents": {
                "musicShelfRenderer": {
                    "contents": [{
                        "musicResponsiveListItemRenderer": {
                            "playlistItemData": { "videoId": "vid_1" },
                            "flexColumns": [
                                { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Harder, Better, Faster, Stronger" }] } } },
                                { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "3:44" }] } } }
                            ]
                        }
                    }]
                },
                "musicCarouselShelfRenderer": {
                    "header": { "musicCarouselShelfBasicHeaderRenderer": { "title": { "runs": [{ "text": "Albums" }] } } },
                    "contents": [{
                        "musicTwoRowItemRenderer": {
                            "title": { "runs": [{ "text": "Homework" }] },
                            "subtitle": { "runs": [{ "text": "Album" }, { "text": " • " }, { "text": "1997" }] },
                            "navigationEndpoint": { "browseEndpoint": { "browseId": "MPREb_hw" } }
                        }
                    }]
                }
            }
        });
        let page = parse_artist_page("UC_daft", &artist_raw).unwrap();
        assert_eq!(page.artist.name, "Daft Punk");
        assert_eq!(page.bio.as_deref(), Some("French electronic duo."));
        assert_eq!(page.top_tracks.len(), 1);
        assert_eq!(page.albums.len(), 1);
        assert_eq!(page.albums[0].title, "Homework");
    }

    #[test]
    #[ignore = "requires live WebView2 runtime and network"]
    fn live_search_album_and_artist_smoke() {
        let yt = YtMusic::new(|| {});
        let res = search(&yt, "Random Access Memories Daft Punk").expect("live search");
        println!("Live search: {} songs, {} albums", res.tracks.len(), res.albums.len());
        assert!(!res.tracks.is_empty(), "should return songs");
        assert!(!res.albums.is_empty(), "should return albums");
        let bid = res.albums[0].source_id.as_deref().expect("album browseId");
        let (al, tracks) = album(&yt, bid).expect("live album");
        println!("Live album '{}' ({bid}): {} tracks", al.title, tracks.len());
        assert!(!tracks.is_empty());
        if let Some(cid) = al.artists.first().and_then(|a| a.source_id.as_deref()) {
            let ap = artist(&yt, cid).expect("live artist");
            println!("Live artist '{}' ({cid}): {} top tracks, {} albums", ap.artist.name, ap.top_tracks.len(), ap.albums.len());
            assert!(!ap.top_tracks.is_empty() || !ap.albums.is_empty());
        }
        yt.shutdown();
    }

    #[test]
    fn library_parsers_handle_albums_artists_and_playlists() {
        let albums_raw = json!({
            "contents": {
                "gridRenderer": {
                    "items": [{
                        "musicTwoRowItemRenderer": {
                            "title": { "runs": [{ "text": "Inspiration is DEAD" }] },
                            "subtitle": { "runs": [
                                { "text": "Álbum" }, { "text": " • " },
                                { "text": "LING TOSITE SIGURE", "navigationEndpoint": { "browseEndpoint": { "browseId": "MPLAUC_lts" } } },
                                { "text": " • " }, { "text": "2018" }
                            ] },
                            "navigationEndpoint": { "browseEndpoint": { "browseId": "MPREb_lts" } },
                            "thumbnailRenderer": { "musicThumbnailRenderer": { "thumbnail": { "thumbnails": [{ "url": "https://lh3.googleusercontent.com/x=w120-h120" }] } } }
                        }
                    }]
                }
            }
        });
        let albums = parse_library_albums_page(&albums_raw);
        assert_eq!(albums.len(), 1);
        assert_eq!(albums[0].title, "Inspiration is DEAD");
        assert_eq!(albums[0].year(), "2018");
        assert_eq!(albums[0].artists[0].name, "LING TOSITE SIGURE");
        assert_eq!(albums[0].artists[0].source_id.as_deref(), Some("UC_lts"));

        let artists_raw = json!({
            "contents": [{
                "musicResponsiveListItemRenderer": {
                    "navigationEndpoint": { "browseEndpoint": { "browseId": "MPLAUC_myth" } },
                    "flexColumns": [
                        { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "MYTH & ROID" }] } } },
                        { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "16 canciones" }] } } }
                    ]
                }
            }]
        });
        let artists = parse_library_artists_page(&artists_raw);
        assert_eq!(artists.len(), 1);
        assert_eq!(artists[0].name, "MYTH & ROID");
        assert_eq!(artists[0].source_id.as_deref(), Some("UC_myth"));

        let playlists_raw = json!({
            "contents": {
                "gridRenderer": {
                    "items": [
                        { "musicTwoRowItemRenderer": { "title": { "runs": [{ "text": "Nueva playlist" }] } } },
                        { "musicTwoRowItemRenderer": {
                            "title": { "runs": [{ "text": "My Mix" }] },
                            "navigationEndpoint": { "browseEndpoint": { "browseId": "VLPL12345" } }
                        }}
                    ]
                }
            }
        });
        let playlists = parse_library_playlists_page(&playlists_raw);
        assert_eq!(playlists.len(), 1);
        assert_eq!(playlists[0].uuid, "yt:VLPL12345");
        assert_eq!(playlists[0].title, "My Mix");
    }

    #[test]
    #[ignore = "requires signed-in WebView2 profile and network"]
    fn live_library_read_on_signed_in_profile() {
        let yt = YtMusic::new(|| {});
        let tracks = library_tracks(&yt).expect("library_tracks");
        let albums = library_albums(&yt).expect("library_albums");
        let artists = library_artists(&yt).expect("library_artists");
        let playlists = library_playlists(&yt).expect("library_playlists");
        println!(
            "Live signed-in library: {} tracks, {} albums, {} artists, {} playlists",
            tracks.len(),
            albums.len(),
            artists.len(),
            playlists.len()
        );
        for t in tracks.iter().take(3) {
            println!("  track: '{}' - '{}' (vid={:?}, dur={}s)", t.title, t.artist_names(), t.yt_video_id(), t.duration);
        }
        for a in albums.iter().take(3) {
            println!("  album: '{}' - '{}' (bid={:?}, year={})", a.title, a.artist_names(), a.source_id, a.year());
        }
        for ar in artists.iter().take(3) {
            println!("  artist: '{}' (cid={:?})", ar.name, ar.source_id);
        }
        assert!(!tracks.is_empty(), "expected real tracks from signed-in library");
        assert!(!albums.is_empty(), "expected real albums from signed-in library");
        assert!(!artists.is_empty(), "expected real artists from signed-in library");
        yt.shutdown();
    }

    #[test]
    fn write_back_payloads_match_innertube_schema() {
        let vids = vec!["vidA".to_string(), "vidB".to_string()];
        let create = create_playlist_body("Road Trip", "Mixed", &vids);
        assert_eq!(create["title"], "Road Trip");
        assert_eq!(create["privacyStatus"], "PRIVATE");
        assert_eq!(create["videoIds"][0], "vidA");
        assert_eq!(create["videoIds"][1], "vidB");

        let edit = add_videos_body("VLPL123", &vids);
        assert_eq!(edit["playlistId"], "PL123");
        assert_eq!(edit["actions"].as_array().unwrap().len(), 2);
        assert_eq!(edit["actions"][0]["action"], "ACTION_ADD_VIDEO");
        assert_eq!(edit["actions"][0]["addedVideoId"], "vidA");
    }

    #[test]
    fn merge_library_and_liked_pages_only_marks_vllm_as_liked() {
        let mk_row = |vid: &str, title: &str| {
            json!({
                "musicResponsiveListItemRenderer": {
                    "playlistItemData": { "videoId": vid },
                    "flexColumns": [
                        { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": title }] } } },
                        { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Artist" }, { "text": " • " }, { "text": "3:20" }] } } }
                    ]
                }
            })
        };
        let lib_page = json!({ "contents": [mk_row("saved_only_1", "Album Track 1"), mk_row("both_vid_2", "Liked Album Track")] });
        let vllm_page = json!({ "contents": [mk_row("both_vid_2", "Liked Album Track"), mk_row("vllm_only_3", "Standalone Like")] });

        let (tracks, liked) = merge_library_and_liked_pages(&[lib_page], &[vllm_page]);
        assert_eq!(tracks.len(), 3, "deduped union of library songs and liked songs");
        assert_eq!(liked.len(), 2, "only VLLM rows count as liked");
        assert!(!liked.contains(&yt_hash_id("saved_only_1")), "saved album track must NOT be liked");
        assert!(liked.contains(&yt_hash_id("both_vid_2")), "track in both FEmusic_liked_videos and VLLM must be liked");
        assert!(liked.contains(&yt_hash_id("vllm_only_3")), "track only in VLLM must be liked and present in library tracks");
    }

    #[test]
    fn album_page_ignores_nbsp_localized_play_counts_and_keeps_album_artist() {
        let raw = json!({
            "header": {
                "musicResponsiveHeaderRenderer": {
                    "title": { "runs": [{ "text": "Inspiration is DEAD" }] },
                    "straplineTextOne": { "runs": [{ "text": "LING TOSITE SIGURE", "navigationEndpoint": { "browseEndpoint": { "browseId": "UCrnwh2L8Umgyn1wBQS_ig1Q" } } }] },
                    "subtitle": { "runs": [{ "text": "Álbum" }, { "text": " • " }, { "text": "2018" }] }
                }
            },
            "contents": [{
                "musicResponsiveListItemRenderer": {
                    "playlistItemData": { "videoId": "vid_disco" },
                    "fixedColumns": [
                        { "musicResponsiveListItemFixedColumnRenderer": { "text": { "runs": [{ "text": "4:30" }] } } }
                    ],
                    "flexColumns": [
                        { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "DISCO FLIGHT" }] } } },
                        { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "2.9\u{00a0}M\u{00a0}reproducciones" }] } } }
                    ]
                }
            }]
        });
        let (album, tracks) = parse_album_page("MPREb_test", &raw).expect("parse album");
        assert_eq!(album.artists[0].name, "LING TOSITE SIGURE");
        assert_eq!(tracks.len(), 1);
        assert_eq!(tracks[0].title, "DISCO FLIGHT");
        assert_eq!(tracks[0].artist_names(), "LING TOSITE SIGURE", "NBSP play count must not become artist");
        assert_eq!(tracks[0].duration, 270);
    }

    #[test]
    #[ignore = "live diagnostic against signed-in profile for Defects 1, 2, 3"]
    fn live_diagnose_defects() {
        let yt = YtMusic::new(|| {});

        // --- DEFECT 1: Library Songs vs VLLM Liked Songs + Saved Albums ---
        let (lib_tracks, liked_opt) = library_tracks_with_likes(&yt).expect("library_tracks_with_likes");
        let liked = liked_opt.unwrap_or_default();
        let albums = library_albums(&yt).expect("library_albums");
        println!("=== DEFECT 1 ===");
        println!("Library tracks: {}, VLLM liked ids: {}, Saved albums: {}", lib_tracks.len(), liked.len(), albums.len());
        let mut sample_tracks: Vec<Track> = Vec::new();
        for a in albums.iter().take(3) {
            if let Some(bid) = a.source_id.as_deref() {
                if let Ok((al, trs)) = album(&yt, bid) {
                    let liked_in_album = trs.iter().filter(|t| liked.contains(&t.id)).count();
                    println!("Saved album '{}' ({bid}): {} tracks, {} liked in VLLM", al.title, trs.len(), liked_in_album);
                    for t in trs.iter().take(4) {
                        println!(
                            "  album track: '{}' | artists='{}' | dur={}s | liked={}",
                            t.title,
                            t.artist_names(),
                            t.duration,
                            liked.contains(&t.id)
                        );
                        sample_tracks.push(t.clone());
                    }
                }
            }
        }
        // Non-destructive live like/unlike round-trip on the first unliked saved-album track.
        if let Some(target) = sample_tracks.iter().find(|t| !liked.contains(&t.id)).cloned() {
            if let Some(vid) = target.yt_video_id() {
                set_like_track(&yt, vid, true).expect("live like track");
                std::thread::sleep(std::time::Duration::from_millis(800));
                let (_, after_like) = library_tracks_with_likes(&yt).expect("reload after like");
                let after_like = after_like.expect("VLLM after like");
                let other_unliked = sample_tracks.iter().filter(|t| t.id != target.id).all(|t| !after_like.contains(&t.id));
                println!(
                    "  like round-trip on '{}' ({vid}): liked_in_vllm={} other_album_tracks_still_unliked={}",
                    target.title,
                    after_like.contains(&target.id),
                    other_unliked
                );
                // Always restore original state even before asserting.
                let rm_resp = yt.innertube("like/removelike", json!({ "target": { "videoId": vid } }), true).expect("live unlike restore");
                println!("  removelike resp keys: {:?}", rm_resp.as_object().map(|m| m.keys().collect::<Vec<_>>()));
                let mut still_liked = true;
                let mut still_in_lib = false;
                for attempt in 0..5 {
                    std::thread::sleep(std::time::Duration::from_millis(1200));
                    let (tracks_after_unlike, after_unlike) = library_tracks_with_likes(&yt).expect("reload after unlike");
                    let after_unlike = after_unlike.expect("VLLM after unlike");
                    still_liked = after_unlike.contains(&target.id);
                    still_in_lib = tracks_after_unlike.iter().any(|t| t.id == target.id);
                    println!("  unlike check #{attempt}: liked_in_vllm={still_liked} still_in_library_songs={still_in_lib}");
                    if !still_liked {
                        break;
                    }
                }
                assert!(after_like.contains(&target.id), "liked track must appear in VLLM");
                assert!(other_unliked, "sibling saved-album tracks must remain unliked");
                assert!(!still_liked, "unliked track must leave VLLM");
                assert!(still_in_lib, "unliking a saved-album track must keep it in Library Songs");
            }
        }
        for t in lib_tracks.iter().filter(|t| liked.contains(&t.id)).take(4) {
            println!("  VLLM liked track: '{}' | artists='{}' | dur={}s", t.title, t.artist_names(), t.duration);
            if sample_tracks.len() < 8 {
                sample_tracks.push(t.clone());
            }
        }

        // --- DEFECT 2: Volume curve, normalize on/off, mute & track switch ---
        println!("=== DEFECT 2 (normalize=false -> exact gain_for match) ===");
        let vid1 = sample_tracks.first().and_then(|t| t.yt_video_id()).unwrap_or("IluRBvnYMoY").to_string();
        let vid2 = sample_tracks.get(1).and_then(|t| t.yt_video_id()).unwrap_or("ajGKWk0auOc").to_string();
        yt.set_normalize(false);
        yt.play_track(1, vid1.clone(), 0.0, false, 0.5, false).expect("play_track 1");
        let t0 = std::time::Instant::now();
        while t0.elapsed() < std::time::Duration::from_secs(20) {
            let s = yt.snapshot();
            if !s.paused && !s.buffering && !s.is_ad && s.position > 0.3 {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        for &slider in &[0.0_f32, 0.05, 0.10, 0.15, 0.20, 0.30, 0.50, 0.70, 0.80, 1.00] {
            let expected_gain = crate::audio::gain_for(slider);
            yt.set_volume(slider, false);
            std::thread::sleep(std::time::Duration::from_millis(200));
            let st = yt.raw_state().expect("raw_state vol");
            let vvol = st["videoVolume"].as_f64().unwrap_or(-1.0);
            let vmuted = st["videoMuted"].as_bool().unwrap_or(false);
            let err = (vvol - expected_gain as f64).abs();
            println!(
                "  norm=OFF slider={:.2} | expected={:.5} | video.volume={:.5} | err={:.5} | muted={}",
                slider, expected_gain, vvol, err, vmuted
            );
            if slider <= 0.001 {
                assert!(vmuted || vvol <= 1e-4, "slider=0 must silence YT");
            } else {
                assert!(err < 0.002, "slider={slider}: expected {expected_gain}, got {vvol}");
            }
        }
        // Check normalize=true applies YT loudnessDb attenuation cleanly.
        yt.set_normalize(true);
        yt.set_volume(0.80, false);
        std::thread::sleep(std::time::Duration::from_millis(200));
        let st_norm = yt.raw_state().expect("raw_state norm");
        let ldb = st_norm["loudnessDb"].as_f64().unwrap_or(0.0);
        let expected_norm = crate::audio::gain_for(0.80) as f64 * if ldb > 0.0 { 10.0_f64.powf(-ldb / 20.0) } else { 1.0 };
        println!(
            "  norm=ON  slider=0.80 | loudnessDb={:.2} | expected={:.5} | video.volume={:.5}",
            ldb, expected_norm, st_norm["videoVolume"]
        );
        // Check mute toggle.
        yt.set_volume(0.80, true);
        std::thread::sleep(std::time::Duration::from_millis(150));
        let st_mute = yt.raw_state().expect("raw_state mute");
        println!("  mute=ON  videoMuted={} videoVolume={}", st_mute["videoMuted"], st_mute["videoVolume"]);
        assert_eq!(st_mute["videoMuted"].as_bool(), Some(true));

        // Check volume survives track switch with normalize=false.
        yt.set_normalize(false);
        yt.set_volume(0.20, false);
        std::thread::sleep(std::time::Duration::from_millis(150));
        yt.play_track(2, vid2.clone(), 0.0, false, 0.20, false).expect("play_track 2");
        let t1 = std::time::Instant::now();
        while t1.elapsed() < std::time::Duration::from_secs(20) {
            let s = yt.snapshot();
            if s.key == Some(2) && !s.paused && !s.buffering && !s.is_ad && s.position > 0.3 {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        let st_after = yt.raw_state().expect("raw_state after switch");
        let v_after = st_after["videoVolume"].as_f64().unwrap_or(-1.0);
        println!(
            "  track_switch slider=0.20 (expected={:.5}): video.volume={:.5} muted={}",
            crate::audio::gain_for(0.20),
            v_after,
            st_after["videoMuted"]
        );
        assert!((v_after - crate::audio::gain_for(0.20) as f64).abs() < 0.002, "volume must hold across track switch");

        // Check smooth playback clock & seek re-sync for lyrics.
        yt.seek(30.0);
        let p_imm = yt.snapshot().position;
        std::thread::sleep(std::time::Duration::from_millis(600));
        let p_later = yt.snapshot().position;
        println!("  seek(30.0) clock: immediate={:.2}s, +600ms={:.2}s", p_imm, p_later);
        assert!((p_imm - 30.0).abs() < 0.5 && p_later > p_imm, "lyrics clock must jump on seek and advance smoothly");

        // --- DEFECT 3: Lyrics lookup on real saved-album & search tracks ---
        println!("=== DEFECT 3 ===");
        if let Ok(sr) = search(&yt, "Daft Punk Instant Crush") {
            for t in sr.tracks.iter().take(2) {
                sample_tracks.push(t.clone());
            }
        }
        if let Ok(sr) = search(&yt, "Bohemian Rhapsody Queen") {
            for t in sr.tracks.iter().take(2) {
                sample_tracks.push(t.clone());
            }
        }
        let s = crate::config::Settings { external_lyrics: true, ..Default::default() };
        let tidal = crate::tidal::Tidal::new(std::sync::Arc::new(parking_lot::Mutex::new(s)));
        for t in &sample_tracks {
            crate::tidal::lyrics::forget_missing(t);
            let res = tidal.lyrics_any(t);
            match res {
                Ok(l) => println!(
                    "  LYRICS OK  : '{}' - '{}' (dur={}s) => provider='{}' synced={} plain_len={}",
                    t.title,
                    t.artist_names(),
                    t.duration,
                    l.provider,
                    l.synced.len(),
                    l.text.len()
                ),
                Err(e) => println!("  LYRICS FAIL: '{}' - '{}' (dur={}s) => {e:#}", t.title, t.artist_names(), t.duration),
            }
        }
        yt.shutdown();
    }

    #[test]
    fn extract_album_audio_playlist_id_and_saved_state_from_recorded_headers() {
        // Recorded shape from a real saved YT Music album (`MPREb_mA4HnP97N02`).
        let saved_raw = json!({
            "contents": {
                "twoColumnBrowseResultsRenderer": {
                    "tabs": [{
                        "tabRenderer": {
                            "content": {
                                "sectionListRenderer": {
                                    "contents": [{
                                        "musicResponsiveHeaderRenderer": {
                                            "title": { "runs": [{ "text": "Inspiration is DEAD" }] },
                                            "buttons": [{
                                                "toggleButtonRenderer": {
                                                    "isToggled": true,
                                                    "defaultIcon": { "iconType": "BOOKMARK_BORDER" },
                                                    "toggledIcon": { "iconType": "BOOKMARK" },
                                                    "defaultServiceEndpoint": {
                                                        "likeEndpoint": {
                                                            "status": "LIKE",
                                                            "target": { "playlistId": "OLAK5uy_nSavedAlbumPlaylistId123" }
                                                        }
                                                    },
                                                    "toggledServiceEndpoint": {
                                                        "likeEndpoint": {
                                                            "status": "INDIFFERENT",
                                                            "target": { "playlistId": "OLAK5uy_nSavedAlbumPlaylistId123" }
                                                        }
                                                    }
                                                }
                                            }]
                                        }
                                    }]
                                }
                            }
                        }
                    }]
                }
            }
        });
        assert_eq!(extract_album_audio_playlist_id(&saved_raw).as_deref(), Some("OLAK5uy_nSavedAlbumPlaylistId123"));
        assert_eq!(extract_album_saved_state(&saved_raw), Some(true));

        // Recorded shape from a real unsaved YT Music album (`MPREb_K8qWMWVqXGi`).
        let unsaved_raw = json!({
            "contents": {
                "twoColumnBrowseResultsRenderer": {
                    "tabs": [{
                        "tabRenderer": {
                            "content": {
                                "sectionListRenderer": {
                                    "contents": [{
                                        "musicResponsiveHeaderRenderer": {
                                            "title": { "runs": [{ "text": "Random Access Memories" }] },
                                            "buttons": [{
                                                "toggleButtonRenderer": {
                                                    "isToggled": false,
                                                    "defaultIcon": { "iconType": "BOOKMARK_BORDER" },
                                                    "toggledIcon": { "iconType": "BOOKMARK" },
                                                    "defaultServiceEndpoint": {
                                                        "likeEndpoint": {
                                                            "status": "LIKE",
                                                            "target": { "playlistId": "OLAK5uy_nUnsavedAlbumPlaylist456" }
                                                        }
                                                    },
                                                    "toggledServiceEndpoint": {
                                                        "likeEndpoint": {
                                                            "status": "INDIFFERENT",
                                                            "target": { "playlistId": "OLAK5uy_nUnsavedAlbumPlaylist456" }
                                                        }
                                                    }
                                                }
                                            }]
                                        }
                                    }]
                                }
                            }
                        }
                    }]
                }
            }
        });
        assert_eq!(extract_album_audio_playlist_id(&unsaved_raw).as_deref(), Some("OLAK5uy_nUnsavedAlbumPlaylist456"));
        assert_eq!(extract_album_saved_state(&unsaved_raw), Some(false));

        // Parsing an album page also populates the browseId -> OLAK5uy_ cache.
        let parsed = parse_album_page("MPREb_K8qWMWVqXGi", &unsaved_raw);
        assert!(parsed.is_some());
        assert_eq!(cached_album_playlist("MPREb_K8qWMWVqXGi").as_deref(), Some("OLAK5uy_nUnsavedAlbumPlaylist456"));
    }

    #[test]
    fn save_album_and_subscribe_artist_payloads_match_innertube_schema() {
        let album_body = save_album_body("OLAK5uy_kTestPlaylistId");
        assert_eq!(album_body, json!({ "target": { "playlistId": "OLAK5uy_kTestPlaylistId" } }));

        let artist_body = subscribe_artist_body("UCrnwh2L8Umgyn1wBQS_ig1Q");
        assert_eq!(artist_body, json!({ "channelIds": ["UCrnwh2L8Umgyn1wBQS_ig1Q"] }));

        // Library corpus artist ids carry an "MPLA" prefix; subscribe payload must strip it.
        let prefixed = subscribe_artist_body("MPLAUCrnwh2L8Umgyn1wBQS_ig1Q");
        assert_eq!(prefixed, json!({ "channelIds": ["UCrnwh2L8Umgyn1wBQS_ig1Q"] }));
    }

    #[test]
    fn merge_library_and_subscribed_artists_only_marks_subscriptions() {
        let corpus_page = json!({
            "contents": [{
                "musicResponsiveListItemRenderer": {
                    "navigationEndpoint": { "browseEndpoint": { "browseId": "MPLAUCsavedAlbumArtist111" } },
                    "flexColumns": [{ "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Saved Album Artist" }] } } }]
                }
            }, {
                "musicResponsiveListItemRenderer": {
                    "navigationEndpoint": { "browseEndpoint": { "browseId": "MPLAUCfollowedArtist22222" } },
                    "flexColumns": [{ "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Followed Artist" }] } } }]
                }
            }]
        });
        let sub_page = json!({
            "contents": [{
                "musicResponsiveListItemRenderer": {
                    "navigationEndpoint": { "browseEndpoint": { "browseId": "UCfollowedArtist22222" } },
                    "flexColumns": [{ "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Followed Artist" }] } } }]
                }
            }]
        });

        let (artists, subs) = merge_library_and_subscribed_artists(&[corpus_page], &[sub_page]);
        assert_eq!(artists.len(), 2, "merged library should contain both corpus and subscribed artists without duplicates");
        let saved_only_id = yt_hash_id("UCsavedAlbumArtist111");
        let followed_id = yt_hash_id("UCfollowedArtist22222");
        assert!(!subs.contains(&saved_only_id), "artist from saved album only must NOT be marked as followed");
        assert!(subs.contains(&followed_id), "artist from FEmusic_library_corpus_artists must be marked as followed");
    }

    #[test]
    fn incremental_stop_triggers_when_page_hits_known_ids() {
        let known: HashSet<u64> = [10, 20, 30].into_iter().collect();
        // Brand-new page: keep paginating.
        assert!(!page_reached_known_tail(&[1, 2, 3], &known));
        // Page with 1 new head item followed by known tail: stop after this page.
        assert!(page_reached_known_tail(&[1, 10, 20], &known));
        // Page where every item is already known: stop immediately.
        assert!(page_reached_known_tail(&[10, 20], &known));
        // Empty known set (full sync): never stop early.
        assert!(!page_reached_known_tail(&[10, 20], &HashSet::new()));
    }

    #[test]
    fn extract_source_meta_captures_feedback_tokens_set_video_id_and_like_status() {
        let row_saved = json!({
            "playlistItemData": { "videoId": "vidA", "playlistSetVideoId": "SET_VID_123" },
            "menu": { "menuRenderer": {
                "likeStatus": "LIKE",
                "items": [{
                    "toggleMenuServiceItemRenderer": {
                        "defaultIcon": { "iconType": "LIBRARY_SAVED" },
                        "defaultServiceEndpoint": { "feedbackEndpoint": { "feedbackToken": "REM_TOK_1" } },
                        "toggledServiceEndpoint": { "feedbackEndpoint": { "feedbackToken": "ADD_TOK_1" } }
                    }
                }]
            }}
        });
        let meta = extract_track_source_meta(&row_saved, false).unwrap();
        assert!(!meta.is_video);
        assert_eq!(meta.library_remove_token.as_deref(), Some("REM_TOK_1"));
        assert_eq!(meta.library_add_token.as_deref(), Some("ADD_TOK_1"));
        assert_eq!(meta.playlist_item_id.as_deref(), Some("SET_VID_123"));
        assert_eq!(meta.is_liked, Some(true));

        let row_unsaved = json!({
            "menu": { "menuRenderer": {
                "likeStatus": "INDIFFERENT",
                "items": [
                    {
                        "toggleMenuServiceItemRenderer": {
                            "defaultIcon": { "iconType": "LIBRARY_ADD" },
                            "defaultServiceEndpoint": { "feedbackEndpoint": { "feedbackToken": "ADD_TOK_2" } },
                            "toggledServiceEndpoint": { "feedbackEndpoint": { "feedbackToken": "REM_TOK_2" } }
                        }
                    },
                    {
                        "menuServiceItemRenderer": {
                            "serviceEndpoint": {
                                "playlistEditEndpoint": {
                                    "actions": [{ "action": "ACTION_REMOVE_VIDEO", "setVideoId": "SET_FALLBACK_9" }]
                                }
                            }
                        }
                    }
                ]
            }}
        });
        let meta2 = extract_track_source_meta(&row_unsaved, true).unwrap();
        assert!(meta2.is_video);
        assert_eq!(meta2.library_add_token.as_deref(), Some("ADD_TOK_2"));
        assert_eq!(meta2.library_remove_token.as_deref(), Some("REM_TOK_2"));
        assert_eq!(meta2.playlist_item_id.as_deref(), Some("SET_FALLBACK_9"));
        assert_eq!(meta2.is_liked, Some(false));
    }

    #[test]
    fn playlist_crud_and_feedback_payloads_match_innertube_schema() {
        assert_eq!(feedback_body("TOK_XYZ"), json!({ "feedbackTokens": ["TOK_XYZ"] }));
        assert_eq!(
            remove_video_from_playlist_body("yt:VLPLtest123", "vidA", "SET_99"),
            json!({
                "playlistId": "PLtest123",
                "actions": [{
                    "action": "ACTION_REMOVE_VIDEO",
                    "removedVideoId": "vidA",
                    "setVideoId": "SET_99",
                }]
            })
        );
        assert_eq!(
            edit_playlist_body("yt:VLPLtest123", "Renamed", "New desc"),
            json!({
                "playlistId": "PLtest123",
                "actions": [
                    { "action": "ACTION_SET_PLAYLIST_NAME", "playlistName": "Renamed" },
                    { "action": "ACTION_SET_PLAYLIST_DESCRIPTION", "playlistDescription": "New desc" },
                ]
            })
        );
        assert_eq!(delete_playlist_body("yt:VLPLtest123"), json!({ "playlistId": "PLtest123" }));
        assert_eq!(
            add_videos_body("yt:VLPLtest123", &["vid1".into()]),
            json!({
                "playlistId": "PLtest123",
                "actions": [{ "action": "ACTION_ADD_VIDEO", "addedVideoId": "vid1" }]
            })
        );
    }

    #[test]
    fn parse_search_videos_handles_omv_ugc_channels_and_avoids_bogus_albums() {
        let raw = json!({
            "contents": [
                {
                    "musicResponsiveListItemRenderer": {
                        "thumbnail": { "musicThumbnailRenderer": { "thumbnail": { "thumbnails": [{ "url": "https://i.ytimg.com/vi/x84m3YyO2oU/hqdefault.jpg", "width": 480, "height": 360 }] } } },
                        "flexColumns": [
                            { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{
                                "text": "Harder, Better, Faster, Stronger (Live)",
                                "navigationEndpoint": { "watchEndpoint": {
                                    "videoId": "x84m3YyO2oU",
                                    "watchEndpointMusicSupportedConfigs": { "watchEndpointMusicConfig": { "musicVideoType": "MUSIC_VIDEO_TYPE_OMV" } }
                                }}
                            }]}}},
                            { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [
                                { "text": "Daft Punk", "navigationEndpoint": { "browseEndpoint": { "browseId": "UCRr1xG_2WIDs18a6cIiCxeA" } } },
                                { "text": " • " },
                                { "text": "36M views" },
                                { "text": " • " },
                                { "text": "3:27" }
                            ]}}}
                        ]
                    }
                },
                {
                    "musicResponsiveListItemRenderer": {
                        "flexColumns": [
                            { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{
                                "text": "Acoustic Cover",
                                "navigationEndpoint": { "watchEndpoint": {
                                    "videoId": "MkjUWE6Wv9Y",
                                    "watchEndpointMusicSupportedConfigs": { "watchEndpointMusicConfig": { "musicVideoType": "MUSIC_VIDEO_TYPE_UGC" } }
                                }}
                            }]}}},
                            { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [
                                { "text": "Plain Uploader" }
                            ]}}}
                        ]
                    }
                },
                {
                    "musicResponsiveListItemRenderer": {
                        "flexColumns": [
                            { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{
                                "text": "Some Podcast Episode",
                                "navigationEndpoint": { "watchEndpoint": {
                                    "videoId": "pod_skip_1",
                                    "watchEndpointMusicSupportedConfigs": { "watchEndpointMusicConfig": { "musicVideoType": "MUSIC_VIDEO_TYPE_PODCAST_EPISODE" } }
                                }}
                            }]}}}
                        ]
                    }
                }
            ]
        });
        let videos = parse_search_videos(&raw);
        assert_eq!(videos.len(), 2, "OMV and UGC kept; podcast episode skipped");
        assert!(videos[0].is_video());
        assert_eq!(videos[0].duration, 207);
        assert_eq!(videos[0].artists[0].source_id.as_deref(), Some("UCRr1xG_2WIDs18a6cIiCxeA"));
        assert!(videos[0].album.as_ref().unwrap().item_id().is_empty(), "video cover must not fabricate an album link");
        assert!(videos[0].cover(320).is_some());

        // UGC video with plain-text uploader and missing duration.
        assert!(videos[1].is_video());
        assert_eq!(videos[1].duration, 0);
        assert_eq!(videos[1].artists[0].name, "Plain Uploader");
        assert!(videos[1].artists[0].item_id().is_empty(), "plain uploader must not create a bogus artist page");
    }

    #[test]
    fn parse_search_artists_playlists_top_result_and_radio() {
        let artists_raw = json!({
            "contents": [{
                "musicResponsiveListItemRenderer": {
                    "navigationEndpoint": { "browseEndpoint": { "browseId": "UCRr1xG_2WIDs18a6cIiCxeA" } },
                    "flexColumns": [{ "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Daft Punk" }] } } }]
                }
            }]
        });
        let artists = parse_search_artists(&artists_raw);
        assert_eq!(artists.len(), 1);
        assert_eq!(artists[0].name, "Daft Punk");
        assert_eq!(artists[0].source_id.as_deref(), Some("UCRr1xG_2WIDs18a6cIiCxeA"));

        let pl_raw = json!({
            "contents": [{
                "musicResponsiveListItemRenderer": {
                    "navigationEndpoint": { "browseEndpoint": { "browseId": "VLRDCLAK5uy_n20FRYQXNt1p1wS55Nj2r14IouO5weaYU" } },
                    "flexColumns": [
                        { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Presenting Daft Punk" }] } } },
                        { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "YouTube Music" }, { "text": " • " }, { "text": "35 songs" }] } } }
                    ]
                }
            }]
        });
        let pls = parse_search_playlists(&pl_raw);
        assert_eq!(pls.len(), 1);
        assert_eq!(pls[0].uuid, "yt:VLRDCLAK5uy_n20FRYQXNt1p1wS55Nj2r14IouO5weaYU");
        assert!(!pls[0].editable);

        let top_raw = json!({
            "contents": [{
                "musicCardShelfRenderer": {
                    "title": { "runs": [{ "text": "Daft Punk", "navigationEndpoint": { "browseEndpoint": { "browseId": "UCRr1xG_2WIDs18a6cIiCxeA" } } }] }
                }
            }]
        });
        assert!(matches!(parse_search_top_result(&top_raw), Some(Item::Artist(a)) if a.name == "Daft Punk"));

        let radio_raw = json!({
            "contents": [{
                "playlistPanelVideoRenderer": {
                    "videoId": "FGBhQbmPwH8",
                    "title": { "runs": [{ "text": "One More Time" }] },
                    "lengthText": { "runs": [{ "text": "5:22" }] },
                    "longBylineText": { "runs": [{ "text": "Daft Punk", "navigationEndpoint": { "browseEndpoint": { "browseId": "UCRr1xG_2WIDs18a6cIiCxeA" } } }] }
                }
            }]
        });
        let radio = parse_radio_tracks(&radio_raw);
        assert_eq!(radio.len(), 1);
        assert_eq!(radio[0].title, "One More Time");
        assert_eq!(radio[0].duration, 322);

        // Owned vs non-editable YT playlist page detection.
        let owned_page = json!({
            "header": {
                "musicEditablePlaylistDetailHeaderRenderer": {
                    "header": { "musicResponsiveHeaderRenderer": { "title": { "runs": [{ "text": "My YT Mix" }] } } }
                }
            },
            "contents": []
        });
        let (owned_pl, _) = parse_playlist_pages("yt:VLPLmy123", &owned_page, std::slice::from_ref(&owned_page)).unwrap();
        assert!(owned_pl.editable);

        let liked_page = json!({
            "header": { "musicResponsiveHeaderRenderer": { "title": { "runs": [{ "text": "Liked Music" }] } } },
            "contents": []
        });
        let (liked_pl, _) = parse_playlist_pages("yt:VLLM", &liked_page, std::slice::from_ref(&liked_page)).unwrap();
        assert!(!liked_pl.editable, "system VLLM playlist must never be marked editable");
    }

    fn fixture_playlist_row(vid: &str, title: &str, artist: &str, dur: &str, set_video_id: Option<&str>) -> Value {
        let mut item_data = json!({ "videoId": vid });
        if let Some(sid) = set_video_id {
            item_data["playlistSetVideoId"] = json!(sid);
        }
        json!({
            "musicResponsiveListItemRenderer": {
                "playlistItemData": item_data,
                "flexColumns": [
                    { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": title }] } } },
                    { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": artist }] } } }
                ],
                "fixedColumns": [
                    { "musicResponsiveListItemFixedColumnRenderer": { "text": { "runs": [{ "text": dur }] } } }
                ]
            }
        })
    }

    #[test]
    fn parse_empty_yt_playlist_ignores_suggestions_shelf() {
        // Real YT Music shape for a freshly created empty playlist:
        // empty `musicPlaylistShelfRenderer` + sibling `musicShelfRenderer` ("Suggestions")
        // + a `sectionListRenderer` continuation that lazy-loads more suggestions.
        let empty_page = json!({
            "contents": {
                "twoColumnBrowseResultsRenderer": {
                    "tabs": [{
                        "tabRenderer": {
                            "content": {
                                "sectionListRenderer": {
                                    "contents": [{
                                        "musicEditablePlaylistDetailHeaderRenderer": {
                                            "header": {
                                                "musicResponsiveHeaderRenderer": {
                                                    "title": { "runs": [{ "text": "abyss-test-1211" }] },
                                                    "description": {
                                                        "musicDescriptionShelfRenderer": {
                                                            "description": { "runs": [{ "text": "QA scratch list" }] }
                                                        }
                                                    }
                                                }
                                            },
                                            "editHeader": {
                                                "musicPlaylistEditHeaderRenderer": {
                                                    "title": { "runs": [{ "text": "abyss-test-1211" }] },
                                                    "privacy": "PRIVATE"
                                                }
                                            }
                                        }
                                    }]
                                }
                            }
                        }
                    }],
                    "secondaryContents": {
                        "sectionListRenderer": {
                            "contents": [
                                {
                                    "musicPlaylistShelfRenderer": {
                                        "playlistId": "PLempty123",
                                        "collapsedItemCount": 0
                                    }
                                },
                                {
                                    "musicShelfRenderer": {
                                        "title": { "runs": [{ "text": "Suggestions" }] },
                                        "contents": [
                                            fixture_playlist_row("sug_1", "Suggested One", "Artist A", "3:30", None),
                                            fixture_playlist_row("sug_2", "Suggested Two", "Artist B", "4:15", None),
                                            fixture_playlist_row("sug_3", "Suggested Three", "Artist C", "2:50", None)
                                        ]
                                    }
                                }
                            ],
                            "continuations": [{
                                "nextContinuationData": { "continuation": "SUGGESTIONS_SECTION_CONT" }
                            }]
                        }
                    }
                }
            }
        });

        let (pl, tracks) = parse_playlist_pages("yt:VLPLempty123", &empty_page, std::slice::from_ref(&empty_page))
            .expect("empty playlist must parse cleanly as 0 tracks");
        assert_eq!(pl.title, "abyss-test-1211");
        assert_eq!(pl.description, "QA scratch list");
        assert!(pl.editable);
        assert!(tracks.is_empty(), "suggestions shelf must never leak into playlist tracks");
        assert_eq!(pl.number_of_tracks, 0);
        assert_eq!(pl.duration, 0);
        assert_eq!(
            extract_playlist_continuation(&empty_page, true),
            None,
            "sectionListRenderer suggestions continuation must not be followed"
        );

        // Empty playlist where only `musicPlaylistEditHeaderRenderer` / `musicPlaylistShelfRenderer` are present.
        let minimal_empty = json!({
            "contents": {
                "twoColumnBrowseResultsRenderer": {
                    "tabs": [{ "tabRenderer": { "content": { "sectionListRenderer": { "contents": [{
                        "musicEditablePlaylistDetailHeaderRenderer": {
                            "editHeader": { "musicPlaylistEditHeaderRenderer": { "title": { "runs": [{ "text": "Minimal Empty" }] } } }
                        }
                    }] } } } }],
                    "secondaryContents": { "sectionListRenderer": { "contents": [{ "musicPlaylistShelfRenderer": { "contents": [] } }] } }
                }
            }
        });
        let (min_pl, min_tracks) = parse_playlist_pages("yt:VLPLmin", &minimal_empty, std::slice::from_ref(&minimal_empty)).unwrap();
        assert_eq!(min_pl.title, "Minimal Empty");
        assert_eq!(min_pl.number_of_tracks, 0);
        assert!(min_tracks.is_empty());

        // Completely non-playlist payload still returns None.
        let invalid = json!({});
        assert!(parse_playlist_pages("yt:VLPLbad", &invalid, std::slice::from_ref(&invalid)).is_none());
    }

    #[test]
    fn parse_yt_playlist_with_tracks_and_suggestions_keeps_only_real_rows_and_set_video_ids() {
        let menu_only_row = json!({
            "musicResponsiveListItemRenderer": {
                "playlistItemData": { "videoId": "vid_menu" },
                "flexColumns": [
                    { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Menu SetVideo Track" }] } } },
                    { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Artist Two" }] } } }
                ],
                "fixedColumns": [
                    { "musicResponsiveListItemFixedColumnRenderer": { "text": { "runs": [{ "text": "4:10" }] } } }
                ],
                "menu": {
                    "menuRenderer": {
                        "items": [{
                            "menuServiceItemRenderer": {
                                "serviceEndpoint": {
                                    "playlistEditEndpoint": {
                                        "playlistId": "PLreal456",
                                        "actions": [{
                                            "action": "ACTION_REMOVE_VIDEO",
                                            "removedVideoId": "vid_menu",
                                            "setVideoId": "SET_FROM_MENU_2"
                                        }]
                                    }
                                }
                            }
                        }]
                    }
                }
            }
        });
        let confirm_dialog_row = json!({
            "musicResponsiveListItemRenderer": {
                "playlistItemData": { "videoId": "vid_confirm" },
                "flexColumns": [
                    { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Confirm Dialog Track" }] } } },
                    { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Artist Three" }] } } }
                ],
                "fixedColumns": [
                    { "musicResponsiveListItemFixedColumnRenderer": { "text": { "runs": [{ "text": "2:05" }] } } }
                ],
                "menu": {
                    "menuRenderer": {
                        "items": [{
                            "menuNavigationItemRenderer": {
                                "navigationEndpoint": {
                                    "confirmDialogEndpoint": {
                                        "content": {
                                            "confirmDialogRenderer": {
                                                "confirmButton": {
                                                    "buttonRenderer": {
                                                        "command": {
                                                            "playlistEditEndpoint": {
                                                                "actions": [{
                                                                    "action": "ACTION_REMOVE_VIDEO",
                                                                    "setVideoId": "SET_CONFIRM_3"
                                                                }]
                                                            }
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }]
                    }
                }
            }
        });
        let page = json!({
            "header": {
                "musicEditablePlaylistDetailHeaderRenderer": {
                    "header": { "musicResponsiveHeaderRenderer": { "title": { "runs": [{ "text": "Short List" }] } } }
                }
            },
            "contents": {
                "twoColumnBrowseResultsRenderer": {
                    "secondaryContents": {
                        "sectionListRenderer": {
                            "contents": [
                                {
                                    "musicPlaylistShelfRenderer": {
                                        "playlistId": "PLreal456",
                                        "contents": [
                                            fixture_playlist_row("vid_direct", "Direct Track", "Artist One", "3:45", Some("SET_DIRECT_1")),
                                            fixture_playlist_row("vid_direct", "Direct Track", "Artist One", "3:45", Some("SET_DIRECT_DUP")),
                                            menu_only_row,
                                            confirm_dialog_row
                                        ]
                                    }
                                },
                                {
                                    "musicShelfRenderer": {
                                        "title": { "runs": [{ "text": "Suggestions" }] },
                                        "contents": [
                                            fixture_playlist_row("sug_a", "Ignore Me A", "Other", "5:00", None),
                                            fixture_playlist_row("sug_b", "Ignore Me B", "Other", "6:00", None)
                                        ]
                                    }
                                }
                            ]
                        }
                    }
                }
            }
        });

        let (pl, tracks) = parse_playlist_pages("yt:VLPLreal456", &page, std::slice::from_ref(&page)).unwrap();
        assert_eq!(tracks.len(), 4, "all real rows including duplicate with distinct setVideoId kept; suggestions dropped");
        assert_eq!(pl.number_of_tracks, 4);
        assert_eq!(pl.duration, 225 + 225 + 250 + 125);
        assert_eq!(tracks[0].playlist_item_id(), Some("SET_DIRECT_1"));
        assert_eq!(tracks[1].playlist_item_id(), Some("SET_DIRECT_DUP"));
        assert_eq!(tracks[2].playlist_item_id(), Some("SET_FROM_MENU_2"));
        assert_eq!(tracks[3].playlist_item_id(), Some("SET_CONFIRM_3"));

        // Verify ACTION_REMOVE_VIDEO body built from parsed row strips `yt:` and `VL` prefixes.
        let body = remove_video_from_playlist_body(&pl.uuid, tracks[2].yt_video_id().unwrap(), tracks[2].playlist_item_id().unwrap());
        assert_eq!(
            body,
            json!({
                "playlistId": "PLreal456",
                "actions": [{
                    "action": "ACTION_REMOVE_VIDEO",
                    "removedVideoId": "vid_menu",
                    "setVideoId": "SET_FROM_MENU_2"
                }]
            })
        );
    }

    #[test]
    fn parse_yt_playlist_with_continuation_appends_only_playlist_continuation_items() {
        let page0 = json!({
            "header": {
                "musicEditablePlaylistDetailHeaderRenderer": {
                    "header": { "musicResponsiveHeaderRenderer": { "title": { "runs": [{ "text": "Long Playlist" }] } } }
                }
            },
            "contents": {
                "twoColumnBrowseResultsRenderer": {
                    "secondaryContents": {
                        "sectionListRenderer": {
                            "contents": [
                                {
                                    "musicPlaylistShelfRenderer": {
                                        "playlistId": "PLlong789",
                                        "contents": [
                                            fixture_playlist_row("vid_p0", "Page 0 Song", "Artist 0", "3:00", Some("SET_P0")),
                                            {
                                                "continuationItemRenderer": {
                                                    "continuationEndpoint": {
                                                        "continuationCommand": { "token": "TOK_PLAYLIST_PAGE_1" }
                                                    }
                                                }
                                            }
                                        ]
                                    }
                                },
                                {
                                    "musicShelfRenderer": {
                                        "title": { "runs": [{ "text": "Suggestions" }] },
                                        "contents": [
                                            fixture_playlist_row("vid_sug", "Suggestion Song", "Nope", "9:59", None)
                                        ]
                                    }
                                }
                            ],
                            "continuations": [{
                                "nextContinuationData": { "continuation": "TOK_SUGGESTIONS_MUST_IGNORE" }
                            }]
                        }
                    }
                }
            }
        });
        let page1 = json!({
            "continuationContents": {
                "musicPlaylistShelfContinuation": {
                    "contents": [
                        fixture_playlist_row("vid_p1", "Page 1 Song", "Artist 1", "4:00", Some("SET_P1"))
                    ],
                    "continuations": [{
                        "nextContinuationData": { "continuation": "TOK_PLAYLIST_PAGE_2" }
                    }]
                }
            }
        });
        let page2 = json!({
            "onResponseReceivedActions": [{
                "appendContinuationItemsAction": {
                    "continuationItems": [
                        fixture_playlist_row("vid_p2", "Page 2 Song", "Artist 2", "2:30", Some("SET_P2"))
                    ]
                }
            }]
        });
        let ignored_section_cont = json!({
            "continuationContents": {
                "sectionListContinuation": {
                    "contents": [{
                        "musicShelfRenderer": {
                            "contents": [fixture_playlist_row("vid_sug_cont", "Lazy Suggestion", "Nope", "8:00", None)]
                        }
                    }]
                }
            }
        });

        assert_eq!(extract_playlist_continuation(&page0, true).as_deref(), Some("TOK_PLAYLIST_PAGE_1"));
        assert_eq!(extract_playlist_continuation(&page1, false).as_deref(), Some("TOK_PLAYLIST_PAGE_2"));
        assert_eq!(extract_playlist_continuation(&page2, false), None);
        assert_eq!(extract_playlist_continuation(&ignored_section_cont, false), None);

        let pages = vec![page0, page1, page2, ignored_section_cont];
        let (pl, tracks) = parse_playlist_pages("yt:VLPLlong789", &pages[0], &pages).unwrap();
        let vids: Vec<Option<&str>> = tracks.iter().map(Track::yt_video_id).collect();
        let sids: Vec<Option<&str>> = tracks.iter().map(Track::playlist_item_id).collect();
        assert_eq!(vids, vec![Some("vid_p0"), Some("vid_p1"), Some("vid_p2")]);
        assert_eq!(sids, vec![Some("SET_P0"), Some("SET_P1"), Some("SET_P2")]);
        assert_eq!(pl.number_of_tracks, 3);
        assert_eq!(pl.duration, 180 + 240 + 150);
    }

    #[test]
    fn library_track_rows_do_not_leak_vllm_set_video_id() {
        // VLLM (Liked Songs) rows carry VLLM's own `playlistSetVideoId`.
        // Library track parsing must strip it so adding a liked track to another playlist
        // never sends VLLM's foreign `setVideoId` on removal (which triggers HTTP 400).
        let vllm_page = json!({
            "contents": [{
                "musicResponsiveListItemRenderer": {
                    "playlistItemData": { "videoId": "vid_liked", "playlistSetVideoId": "VLLM_FOREIGN_SET_ID" },
                    "flexColumns": [
                        { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Liked Song" }] } } },
                        { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Artist" }, { "text": " • " }, { "text": "3:10" }] } } }
                    ],
                    "menu": {
                        "menuRenderer": {
                            "likeStatus": "LIKE",
                            "items": [{
                                "toggleMenuServiceItemRenderer": {
                                    "defaultIcon": { "iconType": "LIBRARY_SAVED" },
                                    "defaultServiceEndpoint": { "feedbackEndpoint": { "feedbackToken": "REM_LIB_TOK" } }
                                }
                            }]
                        }
                    }
                }
            }]
        });

        let rows = parse_library_track_rows(&vllm_page);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].playlist_item_id(), None, "library track must never carry a foreign VLLM setVideoId");
        assert_eq!(rows[0].library_remove_token(), Some("REM_LIB_TOK"));
        assert_eq!(rows[0].source_meta.as_ref().and_then(|m| m.is_liked), Some(true));
    }

    #[test]
    fn not_found_error_classifier_matches_404_only() {
        assert!(is_not_found_error("INNERTUBE_HTTP_ERROR: HTTP 404"));
        assert!(is_not_found_error("HTTP 404 Not Found"));
        assert!(is_not_found_error("Requested entity was not found."));
        assert!(is_not_found_error("INNERTUBE_ERROR: NOT_FOUND"));

        assert!(!is_not_found_error("INNERTUBE_HTTP_ERROR: HTTP 400"));
        assert!(!is_not_found_error("INNERTUBE_HTTP_ERROR: HTTP 500"));
        assert!(!is_not_found_error("WebView2 bridge timed out"));
        assert!(!is_not_found_error("INNERTUBE_NETWORK: TypeError: Failed to fetch"));
        assert!(!is_not_found_error("AUTH_REQUIRED: missing SAPISID"));
        assert!(!is_not_found_error("INNERTUBE_HTTP_ERROR: HTTP 401"));
        assert!(!is_not_found_error("HTTP 403 Forbidden"));
        assert!(!is_not_found_error(""));
    }

    #[test]
    fn yt_playlist_ownership_distinguishes_own_saved_other_and_editorial() {
        let lib_raw = json!({
            "contents": {
                "gridRenderer": {
                    "items": [
                        {
                            "musicTwoRowItemRenderer": {
                                "title": { "runs": [{ "text": "My Own List" }] },
                                "subtitle": { "runs": [{ "text": "Playlist" }] },
                                "navigationEndpoint": { "browseEndpoint": { "browseId": "VLPL_OWN_1" } },
                                "menu": {
                                    "menuRenderer": {
                                        "items": [
                                            { "menuNavigationItemRenderer": { "icon": { "iconType": "DELETE" } } }
                                        ]
                                    }
                                }
                            }
                        },
                        {
                            "musicTwoRowItemRenderer": {
                                "title": { "runs": [{ "text": "Friend's Saved List" }] },
                                "subtitle": { "runs": [{ "text": "Playlist • " }, { "text": "Kenji", "navigationEndpoint": { "browseEndpoint": { "browseId": "UCkenji123" } } }] },
                                "navigationEndpoint": { "browseEndpoint": { "browseId": "VLPL_OTHER_2" } },
                                "menu": {
                                    "menuRenderer": {
                                        "items": [
                                            { "menuServiceItemRenderer": { "icon": { "iconType": "LIBRARY_REMOVE" } } }
                                        ]
                                    }
                                }
                            }
                        },
                        {
                            "musicTwoRowItemRenderer": {
                                "title": { "runs": [{ "text": "Synthwave Radio" }] },
                                "subtitle": { "runs": [{ "text": "YouTube Music" }] },
                                "navigationEndpoint": { "browseEndpoint": { "browseId": "VLRDCLAK5uy_editorial" } }
                            }
                        }
                    ]
                }
            }
        });
        let pls = parse_library_playlists_page(&lib_raw);
        assert_eq!(pls.len(), 3);
        assert!(pls[0].editable, "own YT playlist with DELETE menu must be editable");
        assert!(!pls[1].editable, "saved YT playlist from another user must NOT be editable");
        assert_eq!(pls[1].creator, "Kenji");
        assert_eq!(pls[1].creator_source_id.as_deref(), Some("UCkenji123"));
        assert!(!pls[2].editable, "editorial YT playlist must NOT be editable");

        // Public playlist page of another user (even if tracks carry a playlistSetVideoId) is NOT editable.
        let other_page = json!({
            "contents": {
                "twoColumnBrowseResultsRenderer": {
                    "tabs": [{
                        "tabRenderer": {
                            "content": {
                                "sectionListRenderer": {
                                    "contents": [{
                                        "musicResponsiveHeaderRenderer": {
                                            "title": { "runs": [{ "text": "Kenji's Picks" }] },
                                            "straplineTextOne": {
                                                "runs": [{
                                                    "text": "Kenji",
                                                    "navigationEndpoint": { "browseEndpoint": { "browseId": "UCkenji123" } }
                                                }]
                                            }
                                        }
                                    }]
                                }
                            }
                        }
                    }],
                    "secondaryContents": {
                        "sectionListRenderer": {
                            "contents": [{
                                "musicPlaylistShelfRenderer": {
                                    "contents": [
                                        fixture_playlist_row("vid_x", "Track X", "Artist X", "3:10", Some("SET_X"))
                                    ]
                                }
                            }]
                        }
                    }
                }
            }
        });
        let (other_pl, rows) = parse_playlist_pages("yt:VLPL_OTHER_2", &other_page, std::slice::from_ref(&other_page)).unwrap();
        assert_eq!(rows.len(), 1);
        assert!(!other_pl.editable, "another user's public YT playlist must not be marked editable");
        assert_eq!(other_pl.creator, "Kenji");
        assert_eq!(other_pl.creator_profile_id(), Some(ItemId::yt("UCkenji123")));
    }

    #[test]
    fn parse_yt_user_profile_extracts_name_avatar_and_public_playlists() {
        let raw = json!({
            "header": {
                "musicVisualHeaderRenderer": {
                    "title": { "runs": [{ "text": "Kenji" }] },
                    "foregroundThumbnail": {
                        "musicThumbnailRenderer": {
                            "thumbnail": { "thumbnails": [{ "url": "https://yt3.ggpht.com/kenji=s400", "width": 400, "height": 400 }] }
                        }
                    }
                }
            },
            "contents": {
                "singleColumnBrowseResultsRenderer": {
                    "tabs": [{
                        "tabRenderer": {
                            "content": {
                                "sectionListRenderer": {
                                    "contents": [{
                                        "musicCarouselShelfRenderer": {
                                            "contents": [
                                                {
                                                    "musicTwoRowItemRenderer": {
                                                        "title": { "runs": [{ "text": "Night Drive" }] },
                                                        "subtitle": { "runs": [{ "text": "Playlist • 24 songs" }] },
                                                        "navigationEndpoint": { "browseEndpoint": { "browseId": "VLPLnight123" } }
                                                    }
                                                },
                                                {
                                                    "musicTwoRowItemRenderer": {
                                                        "title": { "runs": [{ "text": "Liked Music" }] },
                                                        "navigationEndpoint": { "browseEndpoint": { "browseId": "VLLM" } }
                                                    }
                                                }
                                            ]
                                        }
                                    }]
                                }
                            }
                        }
                    }]
                }
            }
        });
        let prof = parse_user_profile("UCkenji123", &raw).unwrap();
        assert_eq!(prof.id, ItemId::yt("UCkenji123"));
        assert_eq!(prof.name, "Kenji");
        assert_eq!(prof.picture.as_deref(), Some("https://yt3.ggpht.com/kenji=s400"));
        assert_eq!(prof.playlists.len(), 1, "system VLLM playlist should be excluded");
        assert_eq!(prof.playlists[0].uuid, "yt:VLPLnight123");
        assert_eq!(prof.playlists[0].creator, "Kenji");
        assert_eq!(prof.playlists[0].creator_source_id.as_deref(), Some("UCkenji123"));
        assert!(!prof.playlists[0].editable);
    }

    #[test]
    fn parse_account_menu_extracts_name_handle_and_photo() {
        let raw = json!({
            "actions": [{
                "openPopupAction": {
                    "popup": {
                        "multiPageMenuRenderer": {
                            "header": {
                                "activeAccountHeaderRenderer": {
                                    "accountName": { "runs": [{ "text": "Rauna" }] },
                                    "channelHandle": { "runs": [{ "text": "@rauna" }] },
                                    "accountPhoto": {
                                        "thumbnails": [
                                            { "url": "https://lh3.googleusercontent.com/a/avatar=s88", "width": 88, "height": 88 },
                                            { "url": "https://lh3.googleusercontent.com/a/avatar=s176", "width": 176, "height": 176 }
                                        ]
                                    }
                                }
                            }
                        }
                    }
                }
            }]
        });
        let info = parse_account_menu(&raw).unwrap();
        assert_eq!(info.name, "Rauna");
        assert_eq!(info.handle.as_deref(), Some("@rauna"));
        assert_eq!(info.picture.as_deref(), Some("https://lh3.googleusercontent.com/a/avatar=s176"));
    }

    #[test]
    fn progressive_search_chunks_merge_incrementally_and_dedupe_playlists() {
        let mut acc = SearchResults::default();
        merge_search_partial(
            &mut acc,
            SearchResults {
                tracks: vec![Track { id: yt_hash_id("v1"), title: "Song 1".into(), source: Source::YtMusic, ..Default::default() }],
                ..Default::default()
            },
        );
        assert_eq!(acc.tracks.len(), 1);
        assert!(acc.albums.is_empty());

        merge_search_partial(
            &mut acc,
            SearchResults {
                albums: vec![Album { id: yt_hash_id("MPREb_1"), title: "Album 1".into(), source: Source::YtMusic, ..Default::default() }],
                playlists: vec![Playlist { uuid: "yt:VLPL1".into(), title: "Mix 1".into(), source: Source::YtMusic, ..Default::default() }],
                ..Default::default()
            },
        );
        // Duplicate playlist in a later chunk is ignored.
        merge_search_partial(
            &mut acc,
            SearchResults {
                playlists: vec![
                    Playlist { uuid: "yt:VLPL1".into(), title: "Mix 1".into(), source: Source::YtMusic, ..Default::default() },
                    Playlist { uuid: "yt:VLPL2".into(), title: "Mix 2".into(), source: Source::YtMusic, ..Default::default() },
                ],
                ..Default::default()
            },
        );
        assert_eq!(acc.tracks.len(), 1);
        assert_eq!(acc.albums.len(), 1);
        assert_eq!(acc.playlists.len(), 2);
    }

    #[test]
    fn search_playlists_gives_both_featured_and_community_a_share_with_authors() {
        let make_row = |id: &str, title: &str, runs: Value| {
            json!({
                "musicResponsiveListItemRenderer": {
                    "navigationEndpoint": { "browseEndpoint": { "browseId": format!("VL{id}") } },
                    "flexColumns": [
                        { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": title }] } } },
                        { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": runs } } }
                    ]
                }
            })
        };

        // 15 featured playlists (all by YouTube Music) + 15 community playlists (with real users + UC channel ids).
        let feat_items: Vec<Value> = (0..15)
            .map(|i| {
                make_row(
                    &format!("RDCLAK5uy_feat_{i:02}"),
                    &format!("Featured Mix {i}"),
                    json!([{ "text": "Playlist" }, { "text": " • " }, { "text": "YouTube Music" }, { "text": " • " }, { "text": "50 songs" }]),
                )
            })
            .collect();
        let comm_items: Vec<Value> = (0..15)
            .map(|i| {
                make_row(
                    &format!("PLcomm_{i:02}"),
                    &format!("Community Mix {i}"),
                    json!([
                        { "text": "Playlist" },
                        { "text": " • " },
                        {
                            "text": format!("User {i}"),
                            "navigationEndpoint": { "browseEndpoint": { "browseId": format!("UCuser_{i:02}") } }
                        },
                        { "text": " • " },
                        { "text": "12K views" }
                    ]),
                )
            })
            .collect();

        let feat_parsed = parse_search_playlists(&json!({ "contents": feat_items }));
        let comm_parsed = parse_search_playlists(&json!({ "contents": comm_items }));
        assert_eq!(feat_parsed.len(), 12);
        assert_eq!(comm_parsed.len(), 12);

        // Featured playlists skip the "Playlist" type label and extract "YouTube Music".
        assert_eq!(feat_parsed[0].creator, "YouTube Music");
        assert!(feat_parsed[0].creator_profile_id().is_none());

        // Community playlists carry both their author name and navigable UC profile id.
        assert_eq!(comm_parsed[0].creator, "User 0");
        assert_eq!(comm_parsed[0].creator_source_id.as_deref(), Some("UCuser_00"));
        assert_eq!(comm_parsed[0].creator_profile_id(), Some(ItemId::yt("UCuser_00")));

        // Combining interleaves both kinds up to 12 each (24 total) instead of dropping community playlists.
        let combined = combine_search_playlists(feat_parsed, comm_parsed, 12);
        assert_eq!(combined.len(), 24);
        assert_eq!(combined[0].title, "Featured Mix 0");
        assert_eq!(combined[1].title, "Community Mix 0");
        assert_eq!(combined[1].creator, "User 0");
        assert_eq!(combined[1].creator_profile_id(), Some(ItemId::yt("UCuser_00")));
        let comm_count = combined.iter().filter(|p| p.creator_source_id.is_some()).count();
        assert_eq!(comm_count, 12);

        // merge_search_partial preserves all 24 playlists without truncating at 12.
        let mut acc = SearchResults::default();
        merge_search_partial(&mut acc, SearchResults { playlists: combined, ..Default::default() });
        assert_eq!(acc.playlists.len(), 24);
        assert_eq!(acc.playlists.iter().filter(|p| p.creator_source_id.is_some()).count(), 12);
    }

    #[test]
    #[ignore = "read-only live probe on isolated temp profile for full YT search parity & radio"]
    fn live_probe_search_parity_and_radio() {
        let tmp = tempfile::tempdir().unwrap();
        std::env::set_var("ABYSS_CACHE_DIR", tmp.path());
        let yt = YtMusic::new(|| {});
        let t0 = std::time::Instant::now();
        let res = search(&yt, "daft punk").expect("search");
        let elapsed = t0.elapsed().as_millis();
        println!(
            "SEARCH_PARITY_MS={elapsed} top={} tracks={} videos={} albums={} artists={} playlists={}",
            res.top.is_some(),
            res.tracks.len(),
            res.videos.len(),
            res.albums.len(),
            res.artists.len(),
            res.playlists.len()
        );
        assert!(!res.tracks.is_empty());
        assert!(!res.videos.is_empty());
        assert!(!res.albums.is_empty());
        assert!(!res.artists.is_empty());
        assert!(!res.playlists.is_empty());
        assert!(res.videos.iter().all(|v| v.is_video()));

        let radio = track_radio(&yt, "FGBhQbmPwH8").expect("radio");
        println!("RADIO_COUNT={}", radio.len());
        assert!(!radio.is_empty());
        yt.shutdown();
    }
}
