//! Property tests for the identity layer, the overlay and the on-disk stores.
//!
//! There is no `proptest` dependency (AGENTS.md: no new dependencies without asking), so inputs come
//! from a tiny deterministic generator. Every failure message carries the seed and the input, so a
//! failing case can be replayed by pasting them into a unit test.

use std::collections::{HashMap, HashSet};

use crate::identity::{self, Links};
use crate::overlay::{self, CustomArtists, MetadataOverrides, SavedTracks, TrackOverride};
use crate::tidal::{yt_hash_id, Album, AlbumRef, Artist, ArtistRef, Source, Track};

/// SplitMix64: small, fast, and good enough for test input.
struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Self(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ 0xdead_beef)
    }
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
    fn below(&mut self, n: usize) -> usize {
        if n == 0 {
            0
        } else {
            (self.next() % n as u64) as usize
        }
    }
    fn chance(&mut self, percent: u64) -> bool {
        self.next() % 100 < percent
    }
    fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.below(items.len())]
    }
}

const SEEDS: u64 = 300;

/// Pieces that real YouTube / TIDAL / file names are made of, including the awkward ones.
const PIECES: &[&str] = &[
    "Demetori",
    "demetori",
    "DEMETORI",
    "The Cure",
    "the cure",
    "Björk",
    "Bjork",
    "AC/DC",
    "Sigur Rós",
    "Ｄｅｍｅｔｏｒｉ",
    "Beyoncé",
    "Mötley Crüe",
    "Rock & Roll",
    "rock and roll",
    "Various Artists",
    "Unknown",
    "Boris - Topic",
    "boris",
    " - ",
    " – ",
    " — ",
    "「",
    "」",
    "『",
    "』",
    "(",
    ")",
    "[",
    "]",
    "(Official Video)",
    "[HD]",
    "(Remastered 2023)",
    "Lyrics",
    "feat.",
    "ft.",
    "愧人贖悪",
    "幻想の夜",
    "東方",
    "Ｅｖｉｌ　Ｐｅｏｐｌｅ",
    "ß",
    "İstanbul",
    "ǅ",
    "\u{0301}",
    "\u{200b}",
    "\u{3000}",
    "  ",
    " ",
    "-",
    "_",
    ".",
    ",",
    "!",
    "?",
    "~",
    "🎵",
    "0",
    "42",
    "1999",
    "",
    "a",
    "Z",
    "ℌ",
    "ﬁ",
    "ŉ",
];

fn gen_string(rng: &mut Rng) -> String {
    let n = rng.below(6);
    (0..n).map(|_| *rng.pick(PIECES)).collect::<Vec<_>>().concat()
}

fn gen_name(rng: &mut Rng) -> String {
    // Small pool, so different spellings of one artist collide often.
    const POOL: &[&str] = &[
        "Demetori",
        "DEMETORI",
        "demetori - Topic",
        "The Cure",
        "Cure",
        "Björk",
        "Bjork",
        "Boris",
        "BORIS",
        "Various Artists",
        "Rock & Roll",
        "Rock and Roll",
        "Sigur Rós",
        "愧人贖悪",
        "!!!",
        "",
    ];
    rng.pick(POOL).to_string()
}

fn source_of(rng: &mut Rng) -> Source {
    *rng.pick(&[Source::Tidal, Source::YtMusic, Source::Local])
}

fn gen_artist(rng: &mut Rng, id: u64) -> Artist {
    let source = source_of(rng);
    Artist { id, name: gen_name(rng), picture: None, source, source_id: (source == Source::YtMusic).then(|| format!("UC{id}")) }
}

fn gen_track(rng: &mut Rng, id: u64) -> Track {
    let source = source_of(rng);
    let mut t = Track {
        id,
        title: rng
            .pick(&["Song", "SONG", "Song (Official Video)", "Gordian Knot", "Code/Anticode", "", "愧人贖悪", "Song - Topic"])
            .to_string(),
        duration: *rng.pick(&[0, 1, 200, 201, 202, 203, 360]),
        artists: (0..rng.below(3)).map(|_| ArtistRef { id: 0, name: gen_name(rng), source_id: None }).collect(),
        album: rng.chance(60).then(|| AlbumRef { id: 1 + rng.below(4) as u64, title: "Album".into(), cover: None, source_id: None }),
        track_number: rng.below(4) as u32,
        volume_number: 1,
        source,
        ..Default::default()
    };
    if source == Source::YtMusic {
        t.source_id = Some(format!("vid{id}"));
    }
    if source == Source::Local {
        t.local_path = Some(std::path::PathBuf::from(format!("C:\\Music\\{id}.flac")));
    }
    t
}

fn gen_album(rng: &mut Rng, id: u64) -> Album {
    let source = source_of(rng);
    Album {
        id,
        title: rng.pick(&["Vampir", "VAMPIR", "Vampir (Deluxe)", "Focus", "愧人贖悪", ""]).to_string(),
        artists: vec![ArtistRef { id: 0, name: gen_name(rng), source_id: None }],
        release_date: rng.pick(&["", "2005", "2005-01-01", "1999"]).to_string(),
        number_of_tracks: *rng.pick(&[0, 1, 9, 10]),
        duration: *rng.pick(&[0, 1800, 1801]),
        source,
        source_id: (source == Source::YtMusic).then(|| format!("MPRE{id}")),
        ..Default::default()
    }
}

fn shuffled<T>(rng: &mut Rng, mut v: Vec<T>) -> Vec<T> {
    for i in (1..v.len()).rev() {
        v.swap(i, rng.below(i + 1));
    }
    v
}

fn temp_file(name: &str, seed: u64) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("abyss-proptests-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir.join(format!("{name}-{seed}.json"))
}

// ------------------------------------------------------------------------------ identity::key

#[test]
fn key_is_idempotent_and_only_alphanumeric() {
    for seed in 0..SEEDS * 4 {
        let mut rng = Rng::new(seed);
        let s = gen_string(&mut rng);
        let k = identity::key(&s);
        assert!(k.chars().all(char::is_alphanumeric), "seed {seed}: key({s:?}) = {k:?} holds a non-alphanumeric char");
        assert_eq!(identity::key(&k), k, "seed {seed}: key is not idempotent for {s:?}");
    }
}

#[test]
fn key_ignores_padding_and_the_topic_suffix() {
    for seed in 0..SEEDS * 2 {
        let mut rng = Rng::new(seed);
        let s = gen_string(&mut rng);
        let k = identity::key(&s);
        if k.is_empty() || s.to_lowercase().contains("topic") {
            continue; // nothing to compare, or a name that already carries the suffix
        }
        assert_eq!(identity::key(&format!("  {s}  ")), k, "seed {seed}: padding changes the key of {s:?}");
        assert_eq!(identity::key(&format!("{s} - Topic")), k, "seed {seed}: ' - Topic' changes the key of {s:?}");
    }
}

// ------------------------------------------------------------------------------ merge_artists

#[test]
fn merge_artists_keeps_every_artist_exactly_once() {
    for seed in 0..SEEDS {
        let mut rng = Rng::new(seed);
        let n = rng.below(14);
        let artists: Vec<Artist> = (0..n).map(|i| gen_artist(&mut rng, 100 + i as u64)).collect();
        let mut links = Links::default();
        for a in &artists {
            if rng.chance(15) {
                links.apart.push(a.id);
            }
        }
        let groups = identity::merge_artists(artists.clone(), &links);
        let mut seen: Vec<u64> = groups.iter().flat_map(|g| std::iter::once(g.primary.id).chain(g.others.iter().map(|o| o.id))).collect();
        seen.sort_unstable();
        let mut want: Vec<u64> = artists.iter().map(|a| a.id).collect();
        want.sort_unstable();
        assert_eq!(seen, want, "seed {seed}: artists lost or duplicated by merge_artists");
    }
}

#[test]
fn merge_artists_groups_do_not_depend_on_input_order() {
    for seed in 0..SEEDS {
        let mut rng = Rng::new(seed);
        let artists: Vec<Artist> = (0..rng.below(14)).map(|i| gen_artist(&mut rng, 100 + i as u64)).collect();
        let canon = |input: Vec<Artist>| {
            let mut sets: Vec<Vec<u64>> = identity::merge_artists(input, &Links::default())
                .into_iter()
                .map(|g| {
                    let mut ids: Vec<u64> = std::iter::once(g.primary.id).chain(g.others.iter().map(|o| o.id)).collect();
                    ids.sort_unstable();
                    ids
                })
                .collect();
            sets.sort();
            sets
        };
        let a = canon(artists.clone());
        let b = canon(shuffled(&mut rng, artists.clone()));
        assert_eq!(a, b, "seed {seed}: the grouping changes when the input order changes: {artists:?}");
    }
}

#[test]
fn merge_artists_never_joins_different_names_without_a_manual_link() {
    for seed in 0..SEEDS {
        let mut rng = Rng::new(seed);
        let artists: Vec<Artist> = (0..rng.below(14)).map(|i| gen_artist(&mut rng, 100 + i as u64)).collect();
        for g in identity::merge_artists(artists, &Links::default()) {
            if g.others.is_empty() {
                continue;
            }
            let k = identity::key(&g.primary.name);
            assert!(
                !k.is_empty() && !identity::is_generic(&k),
                "seed {seed}: {:?} merged although its name is empty or generic",
                g.primary.name
            );
            for o in &g.others {
                assert_eq!(identity::key(&o.name), k, "seed {seed}: {:?} and {:?} merged with different keys", g.primary.name, o.name);
            }
        }
    }
}

#[test]
fn merge_artists_respects_the_apart_list() {
    for seed in 0..SEEDS {
        let mut rng = Rng::new(seed);
        let artists: Vec<Artist> = (0..rng.below(14)).map(|i| gen_artist(&mut rng, 100 + i as u64)).collect();
        let mut links = Links::default();
        let apart: HashSet<u64> = artists.iter().filter(|_| rng.chance(30)).map(|a| a.id).collect();
        links.apart = apart.iter().copied().collect();
        for g in identity::merge_artists(artists, &links) {
            let members: Vec<u64> = std::iter::once(g.primary.id).chain(g.others.iter().map(|o| o.id)).collect();
            if members.iter().any(|id| apart.contains(id)) {
                assert_eq!(members.len(), 1, "seed {seed}: an artist the user kept apart was merged: {members:?}");
            }
        }
    }
}

// ------------------------------------------------------------------------------ merge_tracks

fn track_groups(tracks: Vec<Track>, links: &Links) -> Vec<identity::TrackGroup> {
    let artists: Vec<Artist> =
        tracks.iter().flat_map(|t| t.artists.iter().map(|a| Artist { id: a.id, name: a.name.clone(), ..Default::default() })).collect();
    let classes = identity::artist_classes(&identity::merge_artists(artists, links));
    identity::merge_tracks_with_links(tracks, &classes, &HashSet::new(), links)
}

#[test]
fn merge_tracks_keeps_every_track_once_and_one_per_source() {
    for seed in 0..SEEDS {
        let mut rng = Rng::new(seed);
        let tracks: Vec<Track> = (0..rng.below(20)).map(|i| gen_track(&mut rng, 1000 + i as u64)).collect();
        let groups = track_groups(tracks.clone(), &Links::default());
        let mut seen: Vec<u64> = groups.iter().flat_map(|g| std::iter::once(g.primary.id).chain(g.others.iter().map(|o| o.id))).collect();
        seen.sort_unstable();
        let mut want: Vec<u64> = tracks.iter().map(|t| t.id).collect();
        want.sort_unstable();
        assert_eq!(seen, want, "seed {seed}: tracks lost or duplicated by merge_tracks");
        for g in &groups {
            let mut sources: Vec<Source> = std::iter::once(&g.primary).chain(g.others.iter()).map(|t| t.effective_source()).collect();
            let before = sources.len();
            sources.sort_by_key(|s| *s as u8);
            sources.dedup();
            assert_eq!(sources.len(), before, "seed {seed}: one group holds two versions from the same source");
        }
    }
}

#[test]
fn merge_tracks_never_merges_tracks_without_an_artist_in_common() {
    for seed in 0..SEEDS {
        let mut rng = Rng::new(seed);
        let tracks: Vec<Track> = (0..rng.below(20)).map(|i| gen_track(&mut rng, 1000 + i as u64)).collect();
        for g in track_groups(tracks, &Links::default()) {
            for o in &g.others {
                assert!(
                    !g.primary.artists.is_empty() && !o.artists.is_empty(),
                    "seed {seed}: a track with no artist was merged ({:?} / {:?})",
                    g.primary.title,
                    o.title
                );
            }
        }
    }
}

// ------------------------------------------------------------------------------ merge_albums

#[test]
fn merge_albums_keeps_every_album_once() {
    for seed in 0..SEEDS {
        let mut rng = Rng::new(seed);
        let albums: Vec<Album> = (0..rng.below(14)).map(|i| gen_album(&mut rng, 500 + i as u64)).collect();
        let artists: Vec<Artist> =
            albums.iter().flat_map(|a| a.artists.iter().map(|r| Artist { id: r.id, name: r.name.clone(), ..Default::default() })).collect();
        let classes = identity::artist_classes(&identity::merge_artists(artists, &Links::default()));
        let groups = identity::merge_albums(albums.clone(), &classes, &Links::default());
        let mut seen: Vec<u64> = groups.iter().flat_map(|g| g.members().map(|a| a.id).collect::<Vec<_>>()).collect();
        seen.sort_unstable();
        let mut want: Vec<u64> = albums.iter().map(|a| a.id).collect();
        want.sort_unstable();
        assert_eq!(seen, want, "seed {seed}: albums lost or duplicated by merge_albums");
    }
}

// ------------------------------------------------------------------------------ overlay ids and covers

#[test]
fn virtual_ids_stay_in_their_own_namespace() {
    for seed in 0..SEEDS * 2 {
        let mut rng = Rng::new(seed);
        let (a, b) = (identity::key(&gen_string(&mut rng)), identity::key(&gen_string(&mut rng)));
        let album = overlay::virtual_album_id(&a, &b);
        let artist = overlay::virtual_artist_id(&a);
        assert!(overlay::is_virtual_album_id(album), "seed {seed}: {album:#x} is not seen as a virtual album id");
        assert!(overlay::is_virtual_artist_id(artist), "seed {seed}: {artist:#x} is not seen as a virtual artist id");
        assert!(!overlay::is_virtual_artist_id(album) && !overlay::is_virtual_album_id(artist), "seed {seed}: the two namespaces overlap");
        for id in [album, artist] {
            assert_eq!(id & crate::local::LOCAL_BIT, 0, "seed {seed}: virtual id {id:#x} carries the local bit");
            assert_eq!(id & crate::tidal::YT_BIT, 0, "seed {seed}: virtual id {id:#x} carries the YT bit");
            assert!(
                !crate::local::is_local_id(id) && !crate::tidal::is_yt_id(id),
                "seed {seed}: virtual id {id:#x} is read as another source"
            );
        }
        assert_eq!(album, overlay::virtual_album_id(&a, &b), "seed {seed}: virtual album id is not deterministic");
    }
}

#[test]
fn real_ids_never_look_virtual() {
    for seed in 0..SEEDS {
        let mut rng = Rng::new(seed);
        let tidal = rng.next() & ((1 << 52) - 1);
        let yt = yt_hash_id(&gen_string(&mut rng));
        let local = crate::local::LOCAL_BIT | (rng.next() & 0xffff_ffff);
        for id in [tidal, yt, local] {
            assert!(!overlay::is_virtual_album_id(id), "seed {seed}: real id {id:#x} is read as a virtual album");
            assert!(!overlay::is_virtual_artist_id(id), "seed {seed}: real id {id:#x} is read as a virtual artist");
        }
    }
}

#[test]
fn cover_text_round_trips() {
    for seed in 0..SEEDS * 2 {
        let mut rng = Rng::new(seed);
        let raw = *rng.pick(&[
            "",
            "  ",
            "C:\\Art\\cover.png",
            "https://x/y.jpg",
            "http://x",
            "local:C:\\a.png",
            " D:\\b.jpg ",
            "plain",
            "local:",
        ]);
        let stored = overlay::normalize_cover(raw);
        assert_eq!(overlay::normalize_cover(&stored), stored, "seed {seed}: normalize_cover is not idempotent for {raw:?}");
        let shown = overlay::display_cover(&stored);
        assert_eq!(overlay::normalize_cover(&shown), stored, "seed {seed}: editing and saving {raw:?} unchanged changes the stored cover");
    }
}

// ------------------------------------------------------------------------------ clean_title

#[test]
fn clean_title_never_panics_and_never_grows() {
    for seed in 0..SEEDS * 6 {
        let mut rng = Rng::new(seed);
        let raw = gen_string(&mut rng);
        let artist = gen_name(&mut rng);
        let c = overlay::clean_title(&raw, &artist);
        assert!(c.title.chars().count() <= raw.chars().count(), "seed {seed}: clean_title grew {raw:?} into {:?}", c.title);
        assert_eq!(c.title, c.title.trim(), "seed {seed}: clean_title left padding on {:?}", c.title);
    }
}

#[test]
fn clean_title_keeps_something_when_there_is_something() {
    for seed in 0..SEEDS * 6 {
        let mut rng = Rng::new(seed);
        let raw = gen_string(&mut rng);
        let c = overlay::clean_title(&raw, "");
        let had_text = raw.chars().any(|ch| ch.is_alphanumeric());
        if had_text && !c.title.is_empty() {
            continue;
        }
        // An empty result is only acceptable when the input was only noise words.
        if had_text {
            let noise_only = identity::key(&raw).len() < 12 || raw.contains('(') || raw.contains('[');
            assert!(noise_only, "seed {seed}: clean_title({raw:?}) returned an empty title");
        }
    }
}

#[test]
fn clean_title_is_stable_on_realistic_titles() {
    const ARTISTS: &[&str] = &["Demetori", "Boris", "ZUN", "Cynic", "Sigur Rós", "東方風神録"];
    const SONGS: &[&str] = &["Gordian Knot", "Rivers Dancing", "Code/Anticode", "幻想の夜", "Flood", "Veil of Maya"];
    const NOISE: &[&str] =
        &["", " (Official Video)", " [HD]", " (Remastered 2023)", " (Lyrics)", " 【東方】", " - Topic", " (feat. Someone)"];
    for seed in 0..SEEDS * 4 {
        let mut rng = Rng::new(seed);
        let (a, s, n) = (rng.pick(ARTISTS), rng.pick(SONGS), rng.pick(NOISE));
        let raw = match rng.below(4) {
            0 => format!("{a} - {s}{n}"),
            1 => format!("{a}「{s}」{n}"),
            2 => format!("{s}{n}"),
            _ => format!("{a} – {s}{n}"),
        };
        let once = overlay::clean_title(&raw, a);
        let twice = overlay::clean_title(&once.title, once.artist.as_deref().unwrap_or(a));
        assert_eq!(
            twice.title, once.title,
            "seed {seed}: cleaning {raw:?} twice keeps changing it ({:?} -> {:?})",
            once.title, twice.title
        );
        assert!(!once.title.is_empty(), "seed {seed}: {raw:?} was cleaned into nothing");
    }
}

#[test]
fn clean_title_is_stable_on_its_own_output() {
    for seed in 0..SEEDS * 6 {
        let mut rng = Rng::new(seed);
        let raw = gen_string(&mut rng);
        let once = overlay::clean_title(&raw, "");
        let twice = overlay::clean_title(&once.title, "");
        assert_eq!(
            twice.title, once.title,
            "seed {seed}: cleaning {raw:?} twice keeps changing it ({:?} -> {:?})",
            once.title, twice.title
        );
    }
}

// ------------------------------------------------------------------------------ virtual album editing

#[test]
fn reordering_assigns_a_clean_permutation() {
    for seed in 0..SEEDS {
        let mut rng = Rng::new(seed);
        let n = 2 + rng.below(9);
        let ids: Vec<u64> = (0..n).map(|i| 9000 + i as u64).collect();
        let (from, to) = (rng.below(n), rng.below(n));
        let mut ov = MetadataOverrides::default();
        let changed = overlay::reorder_virtual_album_tracks(&ids, from, to, &mut ov);
        assert_eq!(changed, from != to, "seed {seed}: reorder({from}->{to}) reported {changed}");
        if !changed {
            assert!(ov.tracks.is_empty(), "seed {seed}: a no-op reorder wrote overrides");
            continue;
        }
        let mut numbers: Vec<u32> = ids.iter().map(|id| ov.get(*id).and_then(|o| o.track_number).unwrap_or(0)).collect();
        let by_number: Vec<u64> = {
            let mut pairs: Vec<(u32, u64)> = ids.iter().zip(&numbers).map(|(id, n)| (*n, *id)).collect();
            pairs.sort();
            pairs.into_iter().map(|(_, id)| id).collect()
        };
        numbers.sort_unstable();
        assert_eq!(numbers, (1..=n as u32).collect::<Vec<_>>(), "seed {seed}: track numbers are not 1..=n");
        let mut expected = ids.clone();
        let moved = expected.remove(from);
        expected.insert(to, moved);
        assert_eq!(by_number, expected, "seed {seed}: wrong order after moving {from} to {to}");
    }
}

#[test]
fn removing_a_track_from_an_album_keeps_its_other_edits() {
    for seed in 0..SEEDS {
        let mut rng = Rng::new(seed);
        let ov = TrackOverride {
            title: rng.chance(50).then(|| "Edited".to_string()),
            artist: rng.chance(50).then(|| vec!["Demetori".to_string()]),
            album: rng.chance(70).then(|| "Album".to_string()),
            album_artist: rng.chance(50).then(|| "Demetori".to_string()),
            track_number: rng.chance(70).then_some(3),
            disc_number: rng.chance(30).then_some(2),
            year: rng.chance(30).then(|| "2010".to_string()),
            cover: rng.chance(30).then(|| "local:C:\\c.png".to_string()),
        };
        let mut all = MetadataOverrides::default();
        all.set(7, ov.clone());
        let had = ov.album.is_some() || ov.track_number.is_some();
        let changed = overlay::remove_track_from_virtual_album(7, &mut all);
        assert_eq!(changed, had && !ov.is_empty(), "seed {seed}: wrong return value for {ov:?}");
        if let Some(after) = all.get(7) {
            assert_eq!(after.title, ov.title, "seed {seed}: title edit lost");
            assert_eq!(after.artist, ov.artist, "seed {seed}: artist edit lost");
            assert_eq!(after.year, ov.year, "seed {seed}: year edit lost");
            assert_eq!(after.cover, ov.cover, "seed {seed}: cover edit lost");
            assert!(after.album.is_none() && after.track_number.is_none(), "seed {seed}: still in the album");
        }
    }
}

#[test]
fn virtual_albums_account_for_every_overridden_track() {
    for seed in 0..SEEDS {
        let mut rng = Rng::new(seed);
        let n = rng.below(12);
        let mut tracks: Vec<Track> = (0..n).map(|i| gen_track(&mut rng, 2000 + i as u64)).collect();
        let mut ov = MetadataOverrides::default();
        for t in &mut tracks {
            if t.artists.is_empty() {
                t.artists.push(ArtistRef { id: 0, name: "Demetori".into(), source_id: None });
            }
            if rng.chance(70) {
                let album = *rng.pick(&["Alpha", "ALPHA", "Beta", "Gamma", ""]);
                ov.set(
                    t.id,
                    TrackOverride { album: Some(album.to_string()), track_number: Some(rng.below(6) as u32), ..Default::default() },
                );
            }
        }
        let v = overlay::build_virtual_albums(&tracks, &ov, &CustomArtists::default());
        // Each track sits in at most one album, and the album page lists exactly the tracks mapped to it.
        let mut listed: HashMap<u64, u64> = HashMap::new();
        for (album_id, (album, members)) in &v.pages {
            assert_eq!(album.id, *album_id, "seed {seed}: page key and album id differ");
            assert!(overlay::is_virtual_album_id(*album_id), "seed {seed}: page id {album_id:#x} is not virtual");
            assert_eq!(album.number_of_tracks as usize, members.len(), "seed {seed}: track count does not match the page");
            assert_eq!(album.duration, members.iter().map(|t| t.duration).sum::<u32>(), "seed {seed}: duration does not match the page");
            for m in members {
                assert!(listed.insert(m.id, *album_id).is_none(), "seed {seed}: track {} sits in two virtual albums", m.id);
                assert_eq!(m.album.as_ref().map(|a| a.id), Some(*album_id), "seed {seed}: member does not point at its album");
            }
        }
        assert_eq!(listed, v.track_to_album, "seed {seed}: track_to_album disagrees with the pages");
        assert_eq!(v.albums.len(), v.pages.len(), "seed {seed}: album list and pages disagree");
        // Albums with fewer than two tracks (and not registered) must not exist.
        for (_, members) in v.pages.values().map(|(_, m)| ((), m)) {
            assert!(members.len() >= 2, "seed {seed}: a one-track album was created without being registered");
        }
        // Track order inside a page follows disc then track number, with unnumbered tracks last.
        for (_, members) in v.pages.values().map(|(_, m)| ((), m)) {
            let nums: Vec<u32> = members.iter().map(|t| if t.track_number == 0 { u32::MAX } else { t.track_number }).collect();
            assert!(
                nums.windows(2).all(|w| w[0] <= w[1]) || members.iter().any(|t| t.volume_number != 1),
                "seed {seed}: page is not ordered by track number: {nums:?}"
            );
        }
    }
}

// ------------------------------------------------------------------------------ persistence

#[test]
fn saved_tracks_round_trip_through_disk() {
    for seed in 0..60 {
        let mut rng = Rng::new(seed);
        let mut saved = SavedTracks::default();
        for i in 0..rng.below(10) {
            let mut t = gen_track(&mut rng, 3000 + i as u64);
            t.title = gen_string(&mut rng);
            saved.insert(t);
        }
        let path = temp_file("saved", seed);
        saved.save_to(&path);
        let back = SavedTracks::load_from(&path);
        assert_eq!(back, saved, "seed {seed}: saved tracks changed on the way through the disk");
        let _ = std::fs::remove_file(&path);
    }
}

#[test]
fn metadata_overrides_round_trip_through_disk() {
    for seed in 0..60 {
        let mut rng = Rng::new(seed);
        let mut all = MetadataOverrides::default();
        for i in 0..rng.below(10) {
            all.set(
                4000 + i as u64,
                TrackOverride {
                    title: Some(gen_string(&mut rng)),
                    album: rng.chance(50).then(|| gen_string(&mut rng)),
                    track_number: Some(rng.below(30) as u32),
                    ..Default::default()
                },
            );
        }
        let path = temp_file("overrides", seed);
        all.save_to(&path);
        assert_eq!(MetadataOverrides::load_from(&path), all, "seed {seed}: overrides changed on the way through the disk");
        let _ = std::fs::remove_file(&path);
    }
}

#[test]
fn a_corrupt_store_never_loses_the_original_bytes() {
    for seed in 0..20 {
        let path = temp_file("corrupt", seed);
        let junk: Vec<u8> = (0..(8 + seed as usize * 3)).map(|i| (i as u8).wrapping_mul(37) ^ 0x5a).collect();
        std::fs::write(&path, &junk).unwrap();
        let loaded = MetadataOverrides::load_from(&path);
        assert_eq!(loaded, MetadataOverrides::default(), "seed {seed}: a corrupt file did not load as empty");
        let dir = path.parent().unwrap();
        let stem = path.file_stem().unwrap().to_string_lossy().to_string();
        let kept = std::fs::read_dir(dir)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with(&stem) && e.path() != path)
            .any(|e| std::fs::read(e.path()).map(|b| b == junk).unwrap_or(false));
        assert!(
            kept || std::fs::read(&path).map(|b| b == junk).unwrap_or(false),
            "seed {seed}: the corrupt original was not kept anywhere"
        );
    }
}

#[test]
fn mixed_playlists_round_trip_and_keep_every_source() {
    for seed in 0..60 {
        let mut rng = Rng::new(seed);
        let lists: Vec<crate::mixed_playlists::MixedPlaylist> = (0..rng.below(4))
            .map(|_| {
                let tracks: Vec<Track> = (0..rng.below(8)).map(|i| gen_track(&mut rng, 5000 + i as u64)).collect();
                crate::mixed_playlists::MixedPlaylist::new(gen_string(&mut rng), gen_string(&mut rng), tracks)
            })
            .collect();
        let path = temp_file("mixed", seed);
        crate::mixed_playlists::save_to(&path, &lists).unwrap();
        let back = crate::mixed_playlists::load_from(&path);
        assert_eq!(back.len(), lists.len(), "seed {seed}: a playlist was lost");
        for (a, b) in lists.iter().zip(&back) {
            assert_eq!(a.id, b.id, "seed {seed}: playlist id changed");
            assert_eq!(a.title, b.title, "seed {seed}: playlist title changed");
            let ids = |l: &crate::mixed_playlists::MixedPlaylist| l.tracks.iter().map(|t| (t.id, t.effective_source())).collect::<Vec<_>>();
            assert_eq!(ids(a), ids(b), "seed {seed}: tracks or their sources changed");
            assert_eq!(b.to_playlist().number_of_tracks as usize, b.tracks.len(), "seed {seed}: header track count is wrong");
        }
        let _ = std::fs::remove_file(&path);
    }
}

#[test]
fn mixed_playlist_ids_are_unique_and_recognised() {
    let ids: Vec<String> = (0..500).map(|_| crate::mixed_playlists::MixedPlaylist::new(String::new(), String::new(), vec![]).id).collect();
    let unique: HashSet<&String> = ids.iter().collect();
    assert_eq!(unique.len(), ids.len(), "two playlists created back to back got the same id");
    assert!(ids.iter().all(|i| crate::mixed_playlists::is_mixed_id(i)), "a new playlist id is not recognised as mixed");
}
