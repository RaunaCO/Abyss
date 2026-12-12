//! Who is who across sources: the same artist can come from TIDAL, YouTube Music and
//! the user's own files. This module decides which of them are one artist, so the
//! Library shows one entry and the artist page joins what every source knows.
//!
//! Nothing here touches the network, the files' tags or the user's accounts: merging is
//! only a view. The user can undo it (`separate`) or force it (`join`), and both are
//! remembered in `artist-links.json`.

use std::collections::HashMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::tidal::{Album, Artist, ArtistPage, Source, Track};

/// Apply Abyss's local metadata overlay to `track` in place.
/// Called at the single choke point where provider data enters Abyss so lists,
/// the player bar, queue, history, Discord, and lyrics all see edited fields
/// while playback keeps using the original source id.
pub fn apply_overrides(track: &mut Track, overrides: &crate::overlay::MetadataOverrides) {
    overrides.apply(track);
}

/// Apply Abyss's album-level metadata overlay to `album` in place without touching its playback ids.
pub fn apply_album_overrides(album: &mut Album, overrides: &crate::overlay::MetadataOverrides) {
    overrides.apply_album(album);
}

/// Name used for matching: no case, accents or punctuation, full-width forms made plain,
/// `&` read as "and", no leading "the" and no YouTube "- Topic" suffix.
/// An empty key means "nothing to compare"; such artists never merge.
pub fn key(name: &str) -> String {
    let mut plain = String::with_capacity(name.len());
    for c in name.chars() {
        let c = match c {
            '\u{ff01}'..='\u{ff5e}' => char::from_u32(c as u32 - 0xfee0).unwrap_or(c),
            _ => c,
        };
        match c {
            '\u{3000}' => plain.push(' '),
            '&' => plain.push_str(" and "),
            _ => plain.push(c),
        }
    }
    let mut folded = crate::local::fold(&plain);
    for suffix in [" - topic", " – topic"] {
        if let Some(stripped) = folded.strip_suffix(suffix) {
            folded = stripped.to_string();
        }
    }
    let folded = folded.strip_prefix("the ").map(str::to_string).unwrap_or(folded);
    folded.chars().filter(|c| c.is_alphanumeric()).collect()
}

/// Names shared by many unrelated artists: never merged by name alone and never turned into custom artists.
pub fn is_generic(key: &str) -> bool {
    matches!(
        key,
        "variousartists"
            | "various"
            | "va"
            | "variosartistas"
            | "variosinterpretes"
            | "unknown"
            | "unknownartist"
            | "desconocido"
            | "artistadesconocido"
            | "soundtrack"
            | "originalsoundtrack"
            | "ost"
            | "originalcast"
            | "traditional"
            | "anonymous"
            | "anonimo"
    )
}

/// Whether a search "Top result" item reasonably matches `query` after [`key`] folding
/// (by prefix or containment on the item's name/title, or on an artist name for tracks).
/// Punctuation-only or empty queries never match a Top result.
pub fn top_result_matches(query: &str, item: &crate::tidal::Item) -> bool {
    if !query.chars().any(char::is_alphanumeric) {
        return false;
    }
    let q = key(query);
    let q_no_amp = key(&query.replace(['&', '＆'], " "));
    if q.is_empty() && q_no_amp.is_empty() {
        return false;
    }
    let matches_text = |s: &str| {
        let k = key(s);
        if k.is_empty() {
            return false;
        }
        (!q.is_empty() && (k.starts_with(&q) || k.contains(&q)))
            || (!q_no_amp.is_empty() && q_no_amp != q && (k.starts_with(&q_no_amp) || k.contains(&q_no_amp)))
    };
    match item {
        crate::tidal::Item::Track(t) => {
            matches_text(&t.title)
                || t.artists.iter().any(|a| matches_text(&a.name))
                || matches_text(&format!("{} {}", t.artist_names(), t.title))
                || matches_text(&format!("{} {}", t.title, t.artist_names()))
        }
        crate::tidal::Item::Album(a) => matches_text(&a.title),
        crate::tidal::Item::Artist(a) => matches_text(&a.name),
        crate::tidal::Item::Playlist(p) => matches_text(&p.title),
        crate::tidal::Item::Mix(m) => matches_text(&m.title),
        crate::tidal::Item::Link(l) => matches_text(&l.title),
        crate::tidal::Item::Promo(p) => matches_text(&p.title),
    }
}

/// What the user decided by hand, saved next to the settings.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Links {
    /// Pairs of name keys to treat as the same artist (for names written differently).
    #[serde(default)]
    pub joins: Vec<(String, String)>,
    /// Artists (by id) that must never be merged automatically.
    #[serde(default)]
    pub apart: Vec<u64>,
    /// Albums (by id) the user said are the same record, whatever their title or length.
    #[serde(default)]
    pub album_joins: Vec<(u64, u64)>,
    /// Albums (by id) that must never be merged automatically.
    #[serde(default)]
    pub album_apart: Vec<u64>,
    /// Tracks whose preferred playback source the user picked via "Play from <source>":
    /// normalized `(artist_key:title_key)` -> source id (`"tidal"`, `"ytmusic"`, `"local"`).
    #[serde(default)]
    pub preferred_tracks: HashMap<String, String>,
}

impl Links {
    /// What the user decided about two albums: `Some(true)` joined, `Some(false)` kept apart.
    pub fn album_pair(&self, a: u64, b: u64) -> Option<bool> {
        if self.album_joins.iter().any(|(x, y)| (*x == a && *y == b) || (*x == b && *y == a)) {
            Some(true)
        } else if self.album_apart.contains(&a) || self.album_apart.contains(&b) {
            Some(false)
        } else {
            None
        }
    }

    /// Treat two albums as one. Returns false when nothing changed.
    pub fn merge_albums(&mut self, a: u64, b: u64) -> bool {
        let before = self.clone();
        self.album_apart.retain(|id| *id != a && *id != b);
        if a != b && self.album_pair(a, b) != Some(true) {
            self.album_joins.push((a, b));
        }
        *self != before
    }

    /// Stop merging these albums: forget joins that involve them and keep them out of automatic merges.
    pub fn separate_albums(&mut self, ids: impl IntoIterator<Item = u64>) {
        for id in ids {
            self.album_joins.retain(|(x, y)| *x != id && *y != id);
            if !self.album_apart.contains(&id) {
                self.album_apart.push(id);
            }
        }
    }

    /// Treat the artists named `a` and `b` as one. Returns false when nothing changed.
    pub fn join(&mut self, a: &str, b: &str) -> bool {
        let (a, b) = (key(a), key(b));
        if a.is_empty() || b.is_empty() || a == b || self.joins.iter().any(|(x, y)| (x == &a && y == &b) || (x == &b && y == &a)) {
            return false;
        }
        self.joins.push((a, b));
        true
    }

    /// Merge two artists by hand: lift any "keep apart" on them and join their names.
    /// Returns false when nothing changed.
    pub fn merge(&mut self, a: &Artist, b: &Artist) -> bool {
        let before = self.clone();
        self.apart.retain(|id| *id != a.id && *id != b.id);
        self.join(&a.name, &b.name);
        *self != before
    }

    /// Stop merging these artists: forget the hand joins that involve their names and
    /// keep each of them out of automatic merges.
    pub fn separate<'a>(&mut self, artists: impl IntoIterator<Item = &'a Artist>) {
        for artist in artists {
            let k = key(&artist.name);
            self.joins.retain(|(x, y)| x != &k && y != &k);
            if !self.apart.contains(&artist.id) {
                self.apart.push(artist.id);
            }
        }
    }

    /// Remember that the user chose `track`'s source as the preferred copy for this song.
    /// Returns `true` when the saved preference changed.
    pub fn set_preferred_track(&mut self, track: &Track, classes: &HashMap<String, String>) -> bool {
        let Some(k) = track_pref_key(track, classes) else { return false };
        let src = source_id_str(track.effective_source());
        if self.preferred_tracks.get(&k).map(String::as_str) == Some(src) {
            return false;
        }
        self.preferred_tracks.insert(k, src.to_string());
        true
    }

    /// The user's remembered preferred source for `track`, if any.
    pub fn preferred_source_for_track(&self, track: &Track, classes: &HashMap<String, String>) -> Option<Source> {
        let k = track_pref_key(track, classes)?;
        parse_source_id(self.preferred_tracks.get(&k)?)
    }

    pub fn path() -> PathBuf {
        crate::config::config_dir().join("artist-links.json")
    }

    pub fn load() -> Self {
        std::fs::read(Self::path()).ok().and_then(|d| serde_json::from_slice(&d).ok()).unwrap_or_default()
    }

    pub fn save(&self) {
        if let Ok(json) = serde_json::to_vec_pretty(self) {
            let _ = std::fs::create_dir_all(crate::config::config_dir());
            let _ = crate::storage::atomic_write(&Self::path(), &json);
        }
    }
}

/// An artist as saved in `artist-twins.json` (the pairs found by searching the other source).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StoredArtist {
    pub id: u64,
    pub name: String,
    #[serde(default)]
    pub picture: Option<String>,
    pub source: Source,
    #[serde(default)]
    pub source_id: Option<String>,
}

impl From<&Artist> for StoredArtist {
    fn from(a: &Artist) -> Self {
        Self { id: a.id, name: a.name.clone(), picture: a.picture.clone(), source: a.source, source_id: a.source_id.clone() }
    }
}

impl From<StoredArtist> for Artist {
    fn from(s: StoredArtist) -> Self {
        Self { id: s.id, name: s.name, picture: s.picture, source: s.source, source_id: s.source_id }
    }
}

/// Twins as JSON: each group once.
pub fn twins_to_json(twins: &HashMap<u64, Vec<Artist>>) -> Vec<u8> {
    let mut groups: Vec<Vec<StoredArtist>> = Vec::new();
    let mut seen: Vec<u64> = Vec::new();
    let mut ids: Vec<&u64> = twins.keys().collect();
    ids.sort();
    for id in ids {
        if seen.contains(id) {
            continue;
        }
        let members = &twins[id];
        seen.extend(members.iter().map(|m| m.id));
        groups.push(members.iter().map(StoredArtist::from).collect());
    }
    serde_json::to_vec_pretty(&groups).unwrap_or_default()
}

/// Twins from JSON, keeping only the groups the current rules still agree with.
pub fn twins_from_json(data: &[u8], links: &Links) -> HashMap<u64, Vec<Artist>> {
    let groups: Vec<Vec<StoredArtist>> = serde_json::from_slice(data).unwrap_or_default();
    let mut out = HashMap::new();
    for group in groups {
        let members: Vec<Artist> = group.into_iter().map(Artist::from).collect();
        if members.len() > 1 && merge_artists(members.clone(), links).len() == 1 {
            for m in &members {
                out.insert(m.id, members.clone());
            }
        }
    }
    out
}

pub fn load_twins(links: &Links) -> HashMap<u64, Vec<Artist>> {
    std::fs::read(config_path("artist-twins.json")).map(|d| twins_from_json(&d, links)).unwrap_or_default()
}

pub fn save_twins(twins: &HashMap<u64, Vec<Artist>>) {
    let _ = std::fs::create_dir_all(crate::config::config_dir());
    let _ = crate::storage::atomic_write(&config_path("artist-twins.json"), &twins_to_json(twins));
}

fn config_path(name: &str) -> PathBuf {
    crate::config::config_dir().join(name)
}

/// One artist as the Library shows it: the member that represents it plus the same
/// artist as the other sources know it.
#[derive(Debug, Clone, PartialEq)]
pub struct Group {
    pub primary: Artist,
    pub others: Vec<Artist>,
}

impl Group {
    pub fn members(&self) -> impl Iterator<Item = &Artist> {
        std::iter::once(&self.primary).chain(self.others.iter())
    }
}

/// Which member stands for the group: TIDAL has the best pictures and pages, then
/// YouTube Music, then local files.
/// Which source leads when the same thing is in several (0 TIDAL, 1 YT Music, 2 local files).
static PRIORITY: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

/// Choose the leading source from a setting value ("tidal", "ytmusic" or "local").
pub fn set_priority(code: &str) {
    let n = match code {
        "ytmusic" => 1,
        "local" => 2,
        _ => 0,
    };
    PRIORITY.store(n, std::sync::atomic::Ordering::Relaxed);
}

/// Position of a source in display order: the chosen one first, then TIDAL, YT Music, local.
fn source_rank(source: Source) -> u8 {
    rank_with(PRIORITY.load(std::sync::atomic::Ordering::Relaxed), source)
}

fn rank_with(lead: u8, source: Source) -> u8 {
    let (natural, index) = match source {
        Source::Tidal => (1, 0),
        Source::YtMusic => (2, 1),
        Source::Local => (3, 2),
    };
    if index == lead {
        0
    } else {
        natural
    }
}

fn rank(artist: &Artist) -> (u8, bool) {
    (source_rank(artist.effective_source()), crate::overlay::is_virtual_artist_id(artist.id))
}

fn find(parent: &mut HashMap<String, String>, k: &str) -> String {
    let mut root = k.to_string();
    while let Some(p) = parent.get(&root) {
        if p == &root {
            break;
        }
        root = p.clone();
    }
    root
}

/// Merge `artists` (every source, in display order) into one entry per person.
pub fn merge_artists(artists: Vec<Artist>, links: &Links) -> Vec<Group> {
    // Name keys the user joined by hand share one root.
    let mut parent: HashMap<String, String> = HashMap::new();
    for (a, b) in &links.joins {
        parent.entry(a.clone()).or_insert_with(|| a.clone());
        parent.entry(b.clone()).or_insert_with(|| b.clone());
        let (ra, rb) = (find(&mut parent, a), find(&mut parent, b));
        if ra != rb {
            parent.insert(rb, ra);
        }
    }

    let mut order: Vec<String> = Vec::new();
    let mut buckets: HashMap<String, Vec<Artist>> = HashMap::new();
    for (n, artist) in artists.into_iter().enumerate() {
        let k = key(&artist.name);
        let by_hand = parent.contains_key(&k);
        let bucket = if k.is_empty() || (is_generic(&k) && !by_hand) || links.apart.contains(&artist.id) {
            // Alone: nothing to compare, a name too common to trust, or the user asked to keep it apart.
            format!("\u{0}alone{n}")
        } else {
            find(&mut parent, &k)
        };
        if !buckets.contains_key(&bucket) {
            order.push(bucket.clone());
        }
        let members = buckets.entry(bucket).or_default();
        if !members.iter().any(|m| m.id == artist.id) {
            members.push(artist);
        }
    }

    order
        .into_iter()
        .filter_map(|b| buckets.remove(&b))
        .filter(|members| !members.is_empty())
        .map(|mut members| {
            // `sort_by_key` is stable: inside a source the incoming order stays.
            members.sort_by_key(rank);
            let primary = members.remove(0);
            Group { primary, others: members }
        })
        .collect()
}

/// Put one artist's versions in display order (the leading source first).
pub fn order(mut members: Vec<Artist>) -> Vec<Artist> {
    members.sort_by_key(rank);
    members
}

/// The same artist as another source calls them, among `candidates` (search results):
/// the first one of a different source that [`merge_artists`] would put in `artist`'s group.
pub fn counterpart(artist: &Artist, candidates: &[Artist], links: &Links) -> Option<Artist> {
    candidates
        .iter()
        .filter(|c| c.id != artist.id && c.effective_source() != artist.effective_source())
        .find(|c| merge_artists(vec![artist.clone(), (*c).clone()], links).len() == 1)
        .cloned()
}

fn same_title(a: &str, b: &str) -> bool {
    let (a, b) = (key(a), key(b));
    !a.is_empty() && a == b
}

fn add_albums(into: &mut Vec<Album>, from: &[Album]) {
    for album in from {
        // The same record under another script's title is spotted by its shape (the artist is the
        // same page's, so it is not compared).
        if !into.iter().any(|a| same_title(&a.title, &album.title) || same_shape(a, album)) {
            into.push(album.clone());
        }
    }
}

fn add_tracks(into: &mut Vec<Track>, from: &[Track]) {
    for track in from {
        if !into.iter().any(|t| same_title(&t.title, &track.title)) {
            into.push(track.clone());
        }
    }
}

/// The artist page that joins what each source says: the first page leads, the rest add
/// what it lacks (tracks and albums with the same title count as the same one).
pub fn merge_pages(pages: &[&ArtistPage]) -> Option<ArtistPage> {
    let (first, rest) = pages.split_first()?;
    let mut merged = (*first).clone();
    for page in rest {
        add_tracks(&mut merged.top_tracks, &page.top_tracks);
        add_albums(&mut merged.albums, &page.albums);
        add_albums(&mut merged.singles, &page.singles);
        add_albums(&mut merged.appears_on, &page.appears_on);
        if merged.similar.is_empty() {
            merged.similar = page.similar.clone();
        }
        if merged.bio.as_deref().is_none_or(|b| b.trim().is_empty()) {
            merged.bio = page.bio.clone();
        }
        if merged.artist.picture.is_none() {
            merged.artist.picture = page.artist.picture.clone();
        }
    }
    Some(merged)
}

// ------------------------------------------------------------------ albums

/// One album as the Library shows it: the leading source's copy, plus the same album elsewhere.
#[derive(Debug, Clone, PartialEq)]
pub struct AlbumGroup {
    pub primary: Album,
    pub others: Vec<Album>,
}

impl AlbumGroup {
    pub fn members(&self) -> impl Iterator<Item = &Album> {
        std::iter::once(&self.primary).chain(self.others.iter())
    }
}

fn album_rank(album: &Album) -> u8 {
    source_rank(album.effective_source())
}

/// Name keys that mean the same person: each artist group's members share their leader's key.
pub fn artist_classes(groups: &[Group]) -> HashMap<String, String> {
    let mut classes = HashMap::new();
    for g in groups {
        let lead = key(&g.primary.name);
        for m in g.members() {
            classes.insert(key(&m.name), lead.clone());
        }
    }
    classes
}

fn album_artist_set(album: &Album, classes: &HashMap<String, String>) -> Vec<String> {
    album.artists.iter().map(|a| key(&a.name)).filter(|k| !k.is_empty()).map(|k| classes.get(&k).cloned().unwrap_or(k)).collect()
}

/// Whether two albums from different sources are the same record. The title is no use for this
/// (one source may write it in Japanese and the other in romaji), so it goes by the artist, the
/// number of tracks and how long they run, which survive any change of script.
pub fn same_album(a: &Album, b: &Album, classes: &HashMap<String, String>) -> bool {
    let (ka, kb) = (album_artist_set(a, classes), album_artist_set(b, classes));
    !ka.is_empty() && ka.iter().any(|k| kb.contains(k)) && same_shape(a, b)
}

/// The shape test of [`same_album`]: different sources, same track count, year and running time.
fn same_shape(a: &Album, b: &Album) -> bool {
    if a.effective_source() == b.effective_source() || a.number_of_tracks == 0 || a.number_of_tracks != b.number_of_tracks {
        return false;
    }
    // A year that is clearly different is a different release (a reissue, a remaster).
    if let (Ok(ya), Ok(yb)) = (a.year().parse::<i32>(), b.year().parse::<i32>()) {
        if (ya - yb).abs() > 1 {
            return false;
        }
    }
    if a.duration > 0 && b.duration > 0 {
        // Sources trim silence differently: allow a few seconds, more on long albums.
        let tolerance = a.number_of_tracks.max(3);
        a.duration.abs_diff(b.duration) <= tolerance
    } else {
        // No lengths to compare: the same title is the only proof left.
        let (ta, tb) = (key(&a.title), key(&b.title));
        !ta.is_empty() && ta == tb
    }
}

/// Merge `albums` (every source, in display order) into one entry per record. Two copies from the
/// same source never merge, so a real reissue next to its original stays visible.
pub fn merge_albums(albums: Vec<Album>, classes: &HashMap<String, String>, links: &Links) -> Vec<AlbumGroup> {
    let mut groups: Vec<Vec<Album>> = Vec::new();
    for album in albums {
        let source = album.effective_source();
        let home = groups.iter().position(|g| {
            if g.iter().any(|m| links.album_pair(m.id, album.id) == Some(false)) {
                return false;
            }
            if g.iter().any(|m| links.album_pair(m.id, album.id) == Some(true)) {
                return true;
            }
            !g.iter().any(|m| m.effective_source() == source) && g.iter().any(|m| same_album(m, &album, classes))
        });
        match home {
            Some(i) => groups[i].push(album),
            None => groups.push(vec![album]),
        }
    }
    groups
        .into_iter()
        .map(|mut members| {
            members.sort_by_key(album_rank);
            let primary = members.remove(0);
            AlbumGroup { primary, others: members }
        })
        .collect()
}

// ------------------------------------------------------------------ tracks

/// One song as the Library shows it: the leading source's copy, plus the same song elsewhere.
#[derive(Debug, Clone, PartialEq)]
pub struct TrackGroup {
    pub primary: Track,
    pub others: Vec<Track>,
}

fn track_artist_set(track: &Track, classes: &HashMap<String, String>) -> Vec<String> {
    track.artists.iter().map(|a| key(&a.name)).filter(|k| !k.is_empty()).map(|k| classes.get(&k).cloned().unwrap_or(k)).collect()
}

/// Whether two tracks from different sources are the same recording: the artist, almost the
/// same length, and either the same title or the same place in albums known to be the same.
pub fn same_track(a: &Track, b: &Track, classes: &HashMap<String, String>, twin_albums: &std::collections::HashSet<(u64, u64)>) -> bool {
    if a.effective_source() == b.effective_source() {
        return false;
    }
    let (ka, kb) = (track_artist_set(a, classes), track_artist_set(b, classes));
    if ka.is_empty() || !ka.iter().any(|k| kb.contains(k)) {
        return false;
    }
    let close = a.duration > 0 && b.duration > 0 && a.duration.abs_diff(b.duration) <= 2;
    let (ta, tb) = (key(&a.title), key(&b.title));
    if !ta.is_empty() && ta == tb && (close || a.duration == 0 || b.duration == 0) {
        return true;
    }
    let place = a.track_number > 0 && a.track_number == b.track_number && a.volume_number == b.volume_number;
    let albums = match (&a.album, &b.album) {
        (Some(x), Some(y)) => twin_albums.contains(&(x.id, y.id)) || twin_albums.contains(&(y.id, x.id)),
        _ => false,
    };
    close && place && albums
}

fn source_id_str(source: Source) -> &'static str {
    match source {
        Source::Tidal => "tidal",
        Source::YtMusic => "ytmusic",
        Source::Local => "local",
    }
}

fn parse_source_id(id: &str) -> Option<Source> {
    match id {
        "tidal" => Some(Source::Tidal),
        "ytmusic" => Some(Source::YtMusic),
        "local" => Some(Source::Local),
        _ => None,
    }
}

/// Stable cross-source key for a song's preferred-source memory (`artist_class:title_key`).
pub fn track_pref_key(track: &Track, classes: &HashMap<String, String>) -> Option<String> {
    let artist = track_artist_set(track, classes).into_iter().next()?;
    let title = key(&track.title);
    if title.is_empty() {
        return None;
    }
    Some(format!("{artist}:{title}"))
}

/// Merge `tracks` (every source, in display order) into one entry per recording.
#[cfg(test)]
pub fn merge_tracks(
    tracks: Vec<Track>,
    classes: &HashMap<String, String>,
    twin_albums: &std::collections::HashSet<(u64, u64)>,
) -> Vec<TrackGroup> {
    merge_tracks_with_links(tracks, classes, twin_albums, &Links::default())
}

/// Merge `tracks` into one entry per recording, honoring per-item preferred sources in `links`
/// ahead of the global leading-source priority.
pub fn merge_tracks_with_links(
    tracks: Vec<Track>,
    classes: &HashMap<String, String>,
    twin_albums: &std::collections::HashSet<(u64, u64)>,
    links: &Links,
) -> Vec<TrackGroup> {
    let mut groups: Vec<Vec<Track>> = Vec::new();
    // Only tracks that share an artist can match: look up by artist instead of comparing all pairs.
    let mut by_artist: HashMap<String, Vec<usize>> = HashMap::new();
    for track in tracks {
        let artists = track_artist_set(&track, classes);
        let source = track.effective_source();
        let home = artists.iter().filter_map(|k| by_artist.get(k)).flatten().copied().find(|&g| {
            !groups[g].iter().any(|m| m.effective_source() == source)
                && groups[g].iter().any(|m| same_track(m, &track, classes, twin_albums))
        });
        let index = match home {
            Some(g) => {
                groups[g].push(track);
                g
            }
            None => {
                groups.push(vec![track]);
                groups.len() - 1
            }
        };
        for k in artists {
            let list = by_artist.entry(k).or_default();
            if !list.contains(&index) {
                list.push(index);
            }
        }
    }
    groups
        .into_iter()
        .map(|mut members| {
            let preferred = members.iter().find_map(|m| links.preferred_source_for_track(m, classes));
            members.sort_by_key(|t| {
                let s = t.effective_source();
                (preferred.is_some_and(|p| s != p), source_rank(s))
            });
            let primary = members.remove(0);
            TrackGroup { primary, others: members }
        })
        .collect()
}

/// Track count and running time of YouTube Music albums (its lists don't carry them), kept in
/// `album-shapes.json` so each album's page is fetched once, ever.
pub type Shapes = HashMap<u64, (u32, u32)>;

pub fn shapes_to_json(shapes: &Shapes) -> Vec<u8> {
    let mut rows: Vec<(u64, u32, u32)> = shapes.iter().map(|(id, (n, d))| (*id, *n, *d)).collect();
    rows.sort();
    serde_json::to_vec(&rows).unwrap_or_default()
}

pub fn shapes_from_json(data: &[u8]) -> Shapes {
    let rows: Vec<(u64, u32, u32)> = serde_json::from_slice(data).unwrap_or_default();
    rows.into_iter().filter(|(_, n, _)| *n > 0).map(|(id, n, d)| (id, (n, d))).collect()
}

pub fn load_shapes() -> Shapes {
    std::fs::read(config_path("album-shapes.json")).map(|d| shapes_from_json(&d)).unwrap_or_default()
}

pub fn save_shapes(shapes: &Shapes) {
    let _ = std::fs::create_dir_all(crate::config::config_dir());
    let _ = crate::storage::atomic_write(&config_path("album-shapes.json"), &shapes_to_json(shapes));
}

/// Fill in the track count and length that a list left empty.
pub fn with_shape(mut album: Album, shapes: &Shapes) -> Album {
    if album.number_of_tracks == 0 {
        if let Some((n, d)) = shapes.get(&album.id) {
            album.number_of_tracks = *n;
            album.duration = *d;
        }
    }
    album
}

/// The same album in another source, among `candidates`.
pub fn album_twin(album: &Album, candidates: &[Album], classes: &HashMap<String, String>, links: &Links) -> Vec<Album> {
    let mut found: Vec<Album> = Vec::new();
    for c in candidates {
        if c.id == album.id {
            continue;
        }
        let same = match links.album_pair(album.id, c.id) {
            Some(decided) => decided,
            None => same_album(album, c, classes) && !found.iter().any(|f| f.effective_source() == c.effective_source()),
        };
        if same && !found.iter().any(|f| f.id == c.id) {
            found.push(c.clone());
        }
    }
    found.sort_by_key(album_rank);
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn artist(id: u64, name: &str, source: Source) -> Artist {
        Artist { id, name: name.into(), picture: None, source, source_id: (source == Source::YtMusic).then(|| format!("UC{id}")) }
    }

    fn album(title: &str) -> Album {
        Album { title: title.into(), ..Default::default() }
    }

    fn track(title: &str) -> Track {
        Track { title: title.into(), ..Default::default() }
    }

    fn page(artist: Artist) -> ArtistPage {
        ArtistPage {
            artist,
            top_tracks: Vec::new(),
            albums: Vec::new(),
            singles: Vec::new(),
            appears_on: Vec::new(),
            similar: Vec::new(),
            bio: None,
        }
    }

    #[test]
    fn keys_ignore_case_accents_punctuation_and_width() {
        assert_eq!(key("Sigur Rós"), key("SIGUR ROS"));
        assert_eq!(key("The Beatles"), key("Beatles"));
        assert_eq!(key("MYTH & ROID"), key("MYTH＆ROID"));
        assert_eq!(key("MYTH & ROID"), key("Myth and Roid"));
        assert_eq!(key("AC/DC"), key("ACDC"));
        assert_eq!(key("Yorushika - Topic"), key("yorushika"));
        assert_eq!(key("ヨルシカ"), key("ヨルシカ"));
        assert_ne!(key("Oasis"), key("Blur"));
    }

    #[test]
    fn symbol_only_names_have_no_key() {
        assert_eq!(key("???"), "");
        assert_eq!(key(""), "");
    }

    #[test]
    fn same_artist_in_three_sources_becomes_one_group() {
        let list = vec![
            artist(1 | crate::local::LOCAL_BIT, "Beyoncé", Source::Local),
            artist(2, "Beyonce", Source::Tidal),
            artist(3 | (1 << 62), "BEYONCÉ", Source::YtMusic),
            artist(4, "Radiohead", Source::Tidal),
        ];
        let groups = merge_artists(list, &Links::default());
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].primary.id, 2, "TIDAL leads");
        assert_eq!(groups[0].others.len(), 2);
        assert_eq!(groups[0].others[0].effective_source(), Source::YtMusic, "then YouTube Music, then local");
        assert_eq!(groups[1].primary.name, "Radiohead");
    }

    #[test]
    fn group_without_tidal_is_led_by_youtube_music() {
        let list = vec![artist(1 | crate::local::LOCAL_BIT, "Mili", Source::Local), artist(2 | (1 << 62), "Mili", Source::YtMusic)];
        let groups = merge_artists(list, &Links::default());
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].primary.effective_source(), Source::YtMusic);
    }

    #[test]
    fn duplicate_ids_and_empty_keys_do_not_merge_wrongly() {
        let list = vec![
            artist(1, "Abba", Source::Tidal),
            artist(1, "Abba", Source::Tidal),
            artist(2, "???", Source::Tidal),
            artist(3, "???", Source::Tidal),
        ];
        let groups = merge_artists(list, &Links::default());
        assert_eq!(groups.len(), 3);
        assert!(groups[0].others.is_empty());
    }

    #[test]
    fn apart_keeps_an_artist_out_of_the_automatic_merge() {
        let list = vec![artist(1, "Nirvana", Source::Tidal), artist(2 | (1 << 62), "Nirvana", Source::YtMusic)];
        let mut links = Links::default();
        links.separate([&list[1]]);
        let groups = merge_artists(list, &links);
        assert_eq!(groups.len(), 2);
    }

    #[test]
    fn joins_merge_names_written_differently_and_chain() {
        let list = vec![
            artist(1, "Yorushika", Source::Tidal),
            artist(2 | (1 << 62), "ヨルシカ", Source::YtMusic),
            artist(3 | crate::local::LOCAL_BIT, "YORUSHIKA (JP)", Source::Local),
        ];
        let mut links = Links::default();
        assert!(links.join("Yorushika", "ヨルシカ"));
        assert!(!links.join("ヨルシカ", "yorushika"), "already joined");
        assert!(links.join("ヨルシカ", "YORUSHIKA (JP)"));
        let groups = merge_artists(list.clone(), &links);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].others.len(), 2);

        // Separating one of them drops the joins that name it.
        links.separate([&list[1]]);
        let groups = merge_artists(list, &links);
        assert_eq!(groups.len(), 3, "{groups:?}");
    }

    #[test]
    fn merging_again_lifts_a_separation() {
        let list = vec![artist(1, "Nirvana", Source::Tidal), artist(2 | (1 << 62), "Nirvana", Source::YtMusic)];
        let mut links = Links::default();
        links.separate(list.iter());
        assert_eq!(merge_artists(list.clone(), &links).len(), 2);
        assert!(links.merge(&list[0], &list[1]));
        assert_eq!(merge_artists(list.clone(), &links).len(), 1);
        assert!(!links.merge(&list[0], &list[1]), "nothing left to change");

        // Names that differ are joined by hand.
        let other = artist(3, "Nirvana (US)", Source::Tidal);
        assert!(links.merge(&list[0], &other));
        let all = vec![list[0].clone(), list[1].clone(), other];
        assert_eq!(merge_artists(all, &links).len(), 1);
    }

    #[test]
    fn counterpart_is_the_same_name_in_the_other_source() {
        let tidal = artist(1, "UNLUCK MORPHEUS", Source::Tidal);
        let results = vec![
            artist(2 | (1 << 62), "Unluck Morpheus Tribute", Source::YtMusic),
            artist(3, "Unluck Morpheus", Source::Tidal),
            artist(4 | (1 << 62), "Unluck Morpheus", Source::YtMusic),
        ];
        let found = counterpart(&tidal, &results, &Links::default()).unwrap();
        assert_eq!(found.id, 4 | (1 << 62), "other source, same name");
        assert!(counterpart(&tidal, &results[..2], &Links::default()).is_none());

        let mut links = Links::default();
        links.separate([&results[2]]);
        assert!(counterpart(&tidal, &results, &links).is_none(), "kept apart by the user");
        assert_eq!(order(vec![results[2].clone(), tidal.clone()])[0].id, 1, "TIDAL leads");
    }

    fn album_of(id: u64, title: &str, artist: &str, source: Source, tracks: u32, secs: u32, date: &str) -> Album {
        Album {
            id,
            title: title.into(),
            cover: None,
            artists: vec![crate::tidal::ArtistRef { id: 0, name: artist.into(), source_id: None }],
            release_date: date.into(),
            number_of_tracks: tracks,
            duration: secs,
            kind: String::new(),
            explicit: false,
            tags: vec![],
            copyright: String::new(),
            source,
            source_id: None,
        }
    }

    #[test]
    fn same_album_survives_a_change_of_script() {
        let none = HashMap::new();
        let jp = album_of(1, "\u{6bcd}\u{5019}\u{7e8f}", "Imperial Circus Dead Decadence", Source::Tidal, 13, 4337, "2022-03-01");
        let ro = album_of(2 | (1 << 62), "MOGARI - Shi E Fukeru", "Imperial Circus Dead Decadence", Source::YtMusic, 13, 4337, "2022");
        assert!(same_album(&jp, &ro, &none));
        let groups = merge_albums(vec![jp.clone(), ro.clone()], &none, &Links::default());
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].primary.id, 1);
        assert_eq!(groups[0].others[0].id, ro.id);
    }

    #[test]
    fn different_albums_do_not_merge() {
        let none = HashMap::new();
        let a = album_of(1, "A", "Band", Source::Tidal, 13, 4337, "2022");
        let yt = |tracks, secs, date, who: &str| album_of(2 | (1 << 62), "B", who, Source::YtMusic, tracks, secs, date);
        assert!(!same_album(&a, &yt(12, 4337, "2022", "Band"), &none), "other track count");
        assert!(!same_album(&a, &yt(13, 4900, "2022", "Band"), &none), "other length");
        assert!(!same_album(&a, &yt(13, 4337, "2015", "Band"), &none), "other year");
        assert!(!same_album(&a, &yt(13, 4337, "2022", "Someone Else"), &none), "other artist");
        // Two copies from one source stay apart (original and reissue).
        let twin = album_of(3, "A (Remaster)", "Band", Source::Tidal, 13, 4337, "2022");
        assert_eq!(merge_albums(vec![a.clone(), twin], &none, &Links::default()).len(), 2);
    }

    #[test]
    fn album_artists_follow_the_artist_groups() {
        let t = artist(1, "Ado", Source::Tidal);
        let y = artist(2 | (1 << 62), "\u{30a2}\u{30c9}", Source::YtMusic);
        let mut links = Links::default();
        links.join(&t.name, &y.name);
        let classes = artist_classes(&merge_artists(vec![t, y], &links));
        let a = album_of(1, "Kyogen", "Ado", Source::Tidal, 10, 2000, "2022");
        let b = album_of(2 | (1 << 62), "\u{72c2}\u{8a00}", "\u{30a2}\u{30c9}", Source::YtMusic, 10, 2001, "2022");
        assert!(same_album(&a, &b, &classes));
        assert!(!same_album(&a, &b, &HashMap::new()));
        assert_eq!(album_twin(&a, &[a.clone(), b.clone()], &classes, &Links::default()).len(), 1);
    }

    #[test]
    fn shapes_round_trip_and_fill_empty_lists() {
        let mut shapes = Shapes::new();
        shapes.insert(7, (13, 4337));
        let back = shapes_from_json(&shapes_to_json(&shapes));
        assert_eq!(back, shapes);
        assert!(shapes_from_json(b"nonsense").is_empty());
        let bare = album_of(7, "x", "Band", Source::YtMusic, 0, 0, "");
        let full = with_shape(bare.clone(), &back);
        assert_eq!((full.number_of_tracks, full.duration), (13, 4337));
        assert_eq!(with_shape(album_of(8, "y", "Band", Source::YtMusic, 0, 0, ""), &back).number_of_tracks, 0);
    }

    #[test]
    fn hand_decisions_on_albums_win_over_the_shape() {
        let none = HashMap::new();
        let a = album_of(1, "A", "Band", Source::Tidal, 13, 4337, "2022");
        let b = album_of(2 | (1 << 62), "B", "Band", Source::YtMusic, 13, 4337, "2022");
        let odd = album_of(3 | (1 << 62), "Deluxe", "Band", Source::YtMusic, 20, 6000, "2022");
        let mut links = Links::default();
        assert_eq!(merge_albums(vec![a.clone(), b.clone()], &none, &links).len(), 1);
        links.separate_albums([a.id]);
        assert_eq!(merge_albums(vec![a.clone(), b.clone()], &none, &links).len(), 2, "kept apart");
        assert!(album_twin(&a, std::slice::from_ref(&b), &none, &links).is_empty());
        assert!(links.merge_albums(a.id, odd.id), "joining lifts the separation");
        let groups = merge_albums(vec![a.clone(), odd.clone()], &none, &links);
        assert_eq!(groups.len(), 1, "joined by hand despite a different shape");
        assert_eq!(album_twin(&a, std::slice::from_ref(&odd), &none, &links).len(), 1);
        assert!(!links.merge_albums(a.id, odd.id), "twice changes nothing");
    }

    fn track_of(id: u64, title: &str, artist: &str, source: Source, secs: u32, n: u32, album: u64) -> Track {
        Track {
            id,
            title: title.into(),
            version: None,
            duration: secs,
            artists: vec![crate::tidal::ArtistRef { id: 0, name: artist.into(), source_id: None }],
            album: Some(crate::tidal::AlbumRef { id: album, title: String::new(), cover: None, source_id: None }),
            explicit: false,
            track_number: n,
            volume_number: 1,
            audio_quality: String::new(),
            tags: vec![],
            streamable: true,
            added: None,
            bpm: None,
            local_path: None,
            source,
            source_id: None,
            source_meta: None,
        }
    }

    #[test]
    fn tracks_match_by_title_or_by_place_in_twin_albums() {
        let none = HashMap::new();
        let mut pairs = std::collections::HashSet::new();
        let t = track_of(1, "Same Song", "Band", Source::Tidal, 300, 4, 10);
        let y = track_of(2 | (1 << 62), "same song", "Band", Source::YtMusic, 301, 4, 20);
        assert!(same_track(&t, &y, &none, &pairs));
        let jp = track_of(3, "\u{7344}", "Band", Source::Tidal, 285, 4, 10);
        let ro = track_of(4 | (1 << 62), "Goku", "Band", Source::YtMusic, 285, 4, 20);
        assert!(!same_track(&jp, &ro, &none, &pairs), "different script, albums not known to be twins");
        pairs.insert((10, 20));
        assert!(same_track(&jp, &ro, &none, &pairs));
        let far = track_of(5 | (1 << 62), "Goku", "Band", Source::YtMusic, 400, 4, 20);
        assert!(!same_track(&jp, &far, &none, &pairs), "length too different");
        let groups = merge_tracks(vec![jp.clone(), ro.clone(), t.clone(), y.clone()], &none, &pairs);
        assert_eq!(groups.len(), 2);
        assert!(groups.iter().all(|g| g.primary.source == Source::Tidal && g.others.len() == 1));
    }

    #[test]
    fn leading_source_can_be_chosen() {
        let order = |lead: u8| {
            let mut all = [Source::Tidal, Source::YtMusic, Source::Local];
            all.sort_by_key(|s| rank_with(lead, *s));
            all
        };
        assert_eq!(order(0), [Source::Tidal, Source::YtMusic, Source::Local]);
        assert_eq!(order(1), [Source::YtMusic, Source::Tidal, Source::Local]);
        assert_eq!(order(2), [Source::Local, Source::Tidal, Source::YtMusic]);
    }

    #[test]
    fn no_lengths_falls_back_to_the_title() {
        let none = HashMap::new();
        let a = album_of(1, "Same Title", "Band", Source::Tidal, 5, 0, "");
        let b = album_of(2 | (1 << 62), "SAME TITLE", "Band", Source::YtMusic, 5, 0, "");
        let c = album_of(3 | (1 << 62), "Other", "Band", Source::YtMusic, 5, 0, "");
        assert!(same_album(&a, &b, &none));
        assert!(!same_album(&a, &c, &none));
    }

    #[test]
    fn generic_names_are_not_merged_by_name_alone() {
        let list = vec![
            artist(1, "Various Artists", Source::Tidal),
            artist(2 | (1 << 62), "Various Artists", Source::YtMusic),
            artist(3, "Ado", Source::Tidal),
            artist(4 | (1 << 62), "Ado", Source::YtMusic),
        ];
        let groups = merge_artists(list.clone(), &Links::default());
        assert_eq!(groups.len(), 3, "only Ado merges");
    }

    #[test]
    fn twins_round_trip_and_drop_groups_the_rules_reject() {
        let a = artist(1, "Unluck Morpheus", Source::Tidal);
        let b = artist(2 | (1 << 62), "UNLUCK MORPHEUS", Source::YtMusic);
        let mut twins = HashMap::new();
        for m in [&a, &b] {
            twins.insert(m.id, order(vec![a.clone(), b.clone()]));
        }
        let json = twins_to_json(&twins);
        let back = twins_from_json(&json, &Links::default());
        assert_eq!(back.len(), 2);
        assert_eq!(back[&b.id][0].id, a.id);
        // Separated by the user since: the saved pair is dropped.
        let mut links = Links::default();
        links.separate([&b]);
        assert!(twins_from_json(&json, &links).is_empty());
        assert!(twins_from_json(b"not json", &Links::default()).is_empty());
    }

    #[test]
    fn links_round_trip_through_json() {
        let mut links = Links::default();
        links.join("a", "b");
        links.apart.push(7);
        let json = serde_json::to_string(&links).unwrap();
        assert_eq!(serde_json::from_str::<Links>(&json).unwrap(), links);
        assert_eq!(serde_json::from_str::<Links>("{}").unwrap(), Links::default(), "old or empty files load");
    }

    #[test]
    fn merged_page_adds_what_the_first_lacks_without_repeats() {
        let mut tidal = page(artist(1, "Mili", Source::Tidal));
        tidal.albums = vec![album("Miracle Milk"), album("Millennium Mother")];
        tidal.top_tracks = vec![track("Rubia")];
        let mut yt = page(artist(2 | (1 << 62), "Mili", Source::YtMusic));
        yt.albums = vec![album("MIRACLE MILK"), album("Sharp Edges")];
        yt.top_tracks = vec![track("rubia"), track("Ga1ahad and Scientific Witchery")];
        yt.bio = Some("About".into());
        let merged = merge_pages(&[&tidal, &yt]).unwrap();
        let titles: Vec<_> = merged.albums.iter().map(|a| a.title.as_str()).collect();
        assert_eq!(titles, ["Miracle Milk", "Millennium Mother", "Sharp Edges"]);
        assert_eq!(merged.top_tracks.len(), 2);
        assert_eq!(merged.top_tracks[0].title, "Rubia");
        assert_eq!(merged.bio.as_deref(), Some("About"));
        assert!(merge_pages(&[]).is_none());
    }

    #[test]
    fn preferred_track_source_overrides_global_priority_and_round_trips() {
        let classes = HashMap::new();
        let twins = std::collections::HashSet::new();
        let mut t_tidal = track("Rubia");
        t_tidal.id = 10;
        t_tidal.duration = 210;
        t_tidal.source = Source::Tidal;
        t_tidal.artists = vec![crate::tidal::ArtistRef { id: 1, name: "Mili".into(), source_id: None }];

        let mut t_yt = track("Rubia");
        t_yt.id = 20 | (1 << 62);
        t_yt.duration = 211;
        t_yt.source = Source::YtMusic;
        t_yt.source_id = Some("vidRubia123".into());
        t_yt.artists = vec![crate::tidal::ArtistRef { id: 2 | (1 << 62), name: "Mili".into(), source_id: Some("UC2".into()) }];

        // Without a per-item preference, default order puts TIDAL first.
        let mut links = Links::default();
        let groups = merge_tracks_with_links(vec![t_yt.clone(), t_tidal.clone()], &classes, &twins, &links);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].primary.effective_source(), Source::Tidal);

        // Choosing "Play from YouTube Music" promotes the YT copy for this song only.
        assert!(links.set_preferred_track(&t_yt, &classes));
        assert!(!links.set_preferred_track(&t_yt, &classes), "repeat choice is a no-op");
        let groups = merge_tracks_with_links(vec![t_tidal.clone(), t_yt.clone()], &classes, &twins, &links);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].primary.effective_source(), Source::YtMusic);
        assert_eq!(groups[0].others.len(), 1);
        assert_eq!(groups[0].others[0].effective_source(), Source::Tidal);

        // Persists through JSON and remains backwards-compatible with older files.
        let json = serde_json::to_string(&links).unwrap();
        let back: Links = serde_json::from_str(&json).unwrap();
        assert_eq!(back.preferred_source_for_track(&t_tidal, &classes), Some(Source::YtMusic));
        let legacy: Links = serde_json::from_str(r#"{"joins":[],"apart":[]}"#).unwrap();
        assert!(legacy.preferred_tracks.is_empty());
    }

    #[test]
    fn top_result_matches_requires_folded_prefix_or_containment() {
        use crate::tidal::{ArtistRef, Item, Playlist};

        let billie_album = Item::Album(Album {
            id: 1,
            title: "HIT ME HARD AND SOFT".into(),
            artists: vec![ArtistRef { id: 10, name: "Billie Eilish".into(), source_id: None }],
            ..Default::default()
        });
        let touhou_album = Item::Album(Album { id: 2, title: "東方風神録".into(), ..Default::default() });
        let demetori_track = Item::Track(Track {
            id: 3,
            title: "Necrofantasia".into(),
            artists: vec![ArtistRef { id: 11, name: "Demetori".into(), source_id: None }],
            ..Default::default()
        });
        let bjork_artist = Item::Artist(Artist { id: 4, name: "Björk".into(), ..Default::default() });
        let playlist = Item::Playlist(Playlist { uuid: "p1".into(), title: "Prog Metal Essentials".into(), ..Default::default() });

        // F-07 exact repro: symbols + 東方 must reject Billie Eilish and accept 東方風神録.
        assert!(!top_result_matches("%\"'\\<>&東方", &billie_album));
        assert!(top_result_matches("%\"'\\<>&東方", &touhou_album));

        // Punctuation-only or blank queries match no top result.
        assert!(!top_result_matches("%\"'\\<>&", &billie_album));
        assert!(!top_result_matches("   ", &bjork_artist));

        // Prefix, containment, accent/width folding, and track artist matching.
        assert!(top_result_matches("hit me", &billie_album));
        assert!(top_result_matches("hard and", &billie_album));
        assert!(top_result_matches("Bjork", &bjork_artist));
        assert!(top_result_matches("Ｄｅｍｅｔｏｒｉ", &demetori_track));
        assert!(top_result_matches("necro", &demetori_track));
        assert!(top_result_matches("demetori necro", &demetori_track));
        assert!(top_result_matches("prog metal", &playlist));
        assert!(!top_result_matches("billie", &billie_album), "albums match on title, not unrelated text");
    }
}
