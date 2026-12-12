//! Replay statistics: computed from the history Abyss records while it plays
//! (see `crate::history`). Shared by every interface.

use std::collections::{HashMap, HashSet};

use crate::history::{civil_from_days, days_from_civil, local_day_hour, local_offset, unix_now, Entry};
use crate::tidal::{image_url, Source};

pub fn months() -> [&'static str; 12] {
    [
        crate::i18n::t("jan"),
        crate::i18n::t("feb"),
        crate::i18n::t("mar"),
        crate::i18n::t("apr"),
        crate::i18n::t("may"),
        crate::i18n::t("jun"),
        crate::i18n::t("jul"),
        crate::i18n::t("aug"),
        crate::i18n::t("sep"),
        crate::i18n::t("oct"),
        crate::i18n::t("nov"),
        crate::i18n::t("dec"),
    ]
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Period {
    #[default]
    ThisYear,
    Last30,
    ThisMonth,
    AllTime,
}

impl Period {
    pub const ALL: [Period; 4] = [Period::ThisYear, Period::Last30, Period::ThisMonth, Period::AllTime];
    pub fn label(self) -> &'static str {
        match self {
            Period::ThisYear => crate::i18n::t("this_year"),
            Period::Last30 => crate::i18n::t("last_30_days"),
            Period::ThisMonth => crate::i18n::t("this_month"),
            Period::AllTime => crate::i18n::t("all_time"),
        }
    }
}

/// A grouped item (track, artist or album) with its plays and time.
#[derive(Clone)]
pub struct Ranked {
    pub id: u64,
    pub source: crate::tidal::Source,
    pub source_id: Option<String>,
    pub name: String,
    pub sub: String,
    pub cover: Option<String>,
    pub plays: u32,
    pub secs: u64,
}

impl Ranked {
    pub fn item_id(&self) -> crate::tidal::ItemId {
        crate::tidal::ItemId::from_parts(self.id, self.source, self.source_id.as_deref())
    }
}

pub struct Stats {
    pub start_day: i64,
    pub today: i64,
    /// First day with any recorded listening (all time), if any.
    pub first_day: Option<i64>,
    pub total_secs: u64,
    pub plays: u32,
    pub distinct_tracks: usize,
    pub distinct_artists: usize,
    pub active_days: usize,
    /// Previous period totals for change comparison (`None` for AllTime).
    pub prev_plays: Option<u32>,
    pub prev_secs: Option<u64>,
    /// Listening share per source in the selected period (always across all sources): `(source, secs, plays)`.
    pub source_shares: Vec<(Source, u64, u32)>,
    /// (label, plays) per bucket and the bucket unit ("día", "mes", "año").
    pub timeline: Vec<(String, u64)>,
    pub unit: &'static str,
    /// Tracks by plays (up to 50, for "Play Top Tracks" and the playlist).
    pub top_tracks: Vec<Ranked>,
    pub top_artists: Vec<Ranked>,
    pub top_albums: Vec<Ranked>,
}

/// Strip trailing or parenthetical featured-artist credits like `(feat. X)` or `[ft. X]`
/// from a track title so TIDAL `"Song (feat. Guest)"` and YT Music `"Song"` group together.
fn strip_title_feat(raw: &str) -> String {
    let mut s = raw.to_string();
    for (open, close) in [('(', ')'), ('[', ']')] {
        loop {
            let lower = s.to_ascii_lowercase();
            let found = ["feat. ", "feat ", "ft. ", "ft ", "featuring "].iter().find_map(|tag| {
                let pat = format!("{open}{tag}");
                lower.find(&pat)
            });
            let Some(pos) = found else { break };
            let Some(rel_end) = s[pos..].find(close) else { break };
            let end = pos + rel_end + close.len_utf8();
            s.replace_range(pos..end, " ");
        }
    }
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Percentage change from `previous` to `current` (`None` when the previous period has no data).
pub fn period_delta_pct(current: u64, previous: u64) -> Option<i32> {
    if previous == 0 {
        return None;
    }
    let diff = current as f64 - previous as f64;
    Some(((diff / previous as f64) * 100.0).round() as i32)
}

pub fn day_label(day: i64) -> String {
    let (_, m, d) = civil_from_days(day);
    crate::i18n::text("date.short", &[d.to_string(), months()[(m - 1) as usize].into()])
}

pub fn full_date(day: i64) -> String {
    let (y, m, d) = civil_from_days(day);
    crate::i18n::text("date.full", &[d.to_string(), months()[(m - 1) as usize].into(), y.to_string()])
}

pub fn rank(items: impl Iterator<Item = Ranked>, n: usize) -> Vec<Ranked> {
    let mut v: Vec<Ranked> = items.filter(|r| r.plays > 0).collect();
    v.sort_by(|a, b| b.plays.cmp(&a.plays).then(b.secs.cmp(&a.secs)).then(a.name.cmp(&b.name)));
    v.truncate(n);
    v
}

/// Split an artist credit string into individual artists, properly separating
/// comma lists and featured credits (`feat.`, `ft.`, `featuring`, `;`, `/`)
/// without breaking band names containing `&`.
pub fn split_artists(raw: &str) -> Vec<String> {
    let mut normalized = raw.replace(['\u{ff0c}', ';'], ", ");
    // Normalize parenthetical featured credits like "Artist (feat. Guest)" -> "Artist, Guest".
    for open in ['(', '['] {
        let close = if open == '(' { ')' } else { ']' };
        loop {
            let lower = normalized.to_ascii_lowercase();
            let found = ["feat. ", "feat ", "ft. ", "ft ", "featuring "].iter().find_map(|tag| {
                let pat = format!("{open}{tag}");
                lower.find(&pat).map(|pos| (pos, pat.len()))
            });
            let Some((pos, pat_len)) = found else { break };
            let after_start = pos + pat_len;
            let Some(rel_end) = normalized[after_start..].find(close) else { break };
            let inner = normalized[after_start..after_start + rel_end].trim().to_string();
            let mut next = String::with_capacity(normalized.len());
            next.push_str(&normalized[..pos]);
            next.push_str(", ");
            next.push_str(&inner);
            next.push_str(&normalized[after_start + rel_end + close.len_utf8()..]);
            normalized = next;
        }
    }
    // Replace inline featured separators (case-insensitive).
    for sep in [" feat. ", " feat ", " ft. ", " ft ", " featuring ", " / "] {
        loop {
            let lower = normalized.to_ascii_lowercase();
            let Some(pos) = lower.find(sep) else { break };
            let mut next = String::with_capacity(normalized.len());
            next.push_str(&normalized[..pos]);
            next.push_str(", ");
            next.push_str(&normalized[pos + sep.len()..]);
            normalized = next;
        }
    }
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for part in normalized.split(',') {
        let trimmed = part.trim().trim_matches(|c| matches!(c, '(' | ')' | '[' | ']')).trim();
        let k = crate::identity::key(trimmed);
        if !k.is_empty() && seen.insert(k) {
            out.push(trimmed.to_string());
        }
    }
    out
}

fn previous_day_window(period: Period, start_day: i64, today: i64) -> Option<(i64, i64)> {
    match period {
        Period::AllTime => None,
        Period::Last30 => {
            let span = (today - start_day + 1).max(1);
            Some((start_day - span, start_day - 1))
        }
        Period::ThisMonth => {
            let (ty, tm, _) = civil_from_days(today);
            let (py, pm) = if tm == 1 { (ty - 1, 12) } else { (ty, tm - 1) };
            let prev_start = days_from_civil(py, pm, 1);
            let span = (today - start_day).max(0);
            let prev_end = (prev_start + span).min(start_day - 1);
            Some((prev_start, prev_end))
        }
        Period::ThisYear => {
            let (ty, _, _) = civil_from_days(today);
            let prev_start = days_from_civil(ty - 1, 1, 1);
            let span = (today - start_day).max(0);
            let prev_end = (prev_start + span).min(start_day - 1);
            Some((prev_start, prev_end))
        }
    }
}

/// Statistics of `history` for `period`, as of now.
pub fn compute(history: &[Entry], period: Period) -> Stats {
    compute_filtered_at(history, period, None, unix_now(), local_offset())
}

pub fn compute_filtered(history: &[Entry], period: Period, source_filter: Option<Source>) -> Stats {
    compute_filtered_at(history, period, source_filter, unix_now(), local_offset())
}

pub fn compute_at(history: &[Entry], period: Period, now: u64, off: i64) -> Stats {
    compute_filtered_at(history, period, None, now, off)
}

pub fn compute_filtered_at(history: &[Entry], period: Period, source_filter: Option<Source>, now: u64, off: i64) -> Stats {
    let (today, _) = local_day_hour(now, off);
    let (ty, tm, _) = civil_from_days(today);
    let first_day = history.iter().map(|e| local_day_hour(e.ts, off).0).min();
    let start_day = match period {
        Period::ThisYear => days_from_civil(ty, 1, 1),
        Period::Last30 => today - 29,
        Period::ThisMonth => days_from_civil(ty, tm, 1),
        Period::AllTime => first_day.unwrap_or(today),
    };
    let prev_window = previous_day_window(period, start_day, today);
    let mut prev_plays = 0u32;
    let mut prev_secs = 0u64;
    let mut total_secs = 0u64;
    let mut plays = 0u32;
    let mut days: HashMap<i64, (u64, u32)> = HashMap::new();
    let mut by_source: HashMap<Source, (u64, u32)> = HashMap::new();
    let mut tracks: HashMap<String, Ranked> = HashMap::new();
    let mut artists: HashMap<String, Ranked> = HashMap::new();
    let mut albums: HashMap<String, Ranked> = HashMap::new();

    for e in history {
        let (d, _) = local_day_hour(e.ts, off);
        let secs = e.secs as u64;
        let play = e.counts_as_play() as u32;

        if let Some((ps, pe)) = prev_window {
            if d >= ps && d <= pe && source_filter.is_none_or(|f| f == e.source) {
                prev_secs += secs;
                prev_plays += play;
            }
        }
        if d < start_day || d > today {
            continue;
        }
        // Source share always reflects all sources in the period so the user can compare and switch filters.
        let share = by_source.entry(e.source).or_default();
        share.0 += secs;
        share.1 += play;

        if source_filter.is_some_and(|f| f != e.source) {
            continue;
        }

        total_secs += secs;
        plays += play;
        let slot = days.entry(d).or_default();
        slot.0 += secs;
        slot.1 += play;
        let cover = e.cover.as_deref().map(|c| image_url(c, 320));

        // Split featured artists and group across sources via identity::key.
        let mut artist_list = split_artists(&e.artist);
        // Also pull "(feat. ...)" out of track title when present.
        let title_lower = e.title.to_ascii_lowercase();
        if title_lower.contains("feat.") || title_lower.contains("ft.") || title_lower.contains("featuring") {
            let from_title = split_artists(&e.title);
            if from_title.len() > 1 {
                for extra in from_title.into_iter().skip(1) {
                    let ek = crate::identity::key(&extra);
                    if !ek.is_empty() && !artist_list.iter().any(|a| crate::identity::key(a) == ek) {
                        artist_list.push(extra);
                    }
                }
            }
        }
        let primary_artist = artist_list.first().cloned().unwrap_or_else(|| e.artist.clone());
        let primary_artist_key = crate::identity::key(&primary_artist);

        let clean_title = crate::overlay::clean_title(&strip_title_feat(&e.title), &primary_artist).title;
        let title_key = crate::identity::key(&clean_title);
        let track_key = if !title_key.is_empty() && !primary_artist_key.is_empty() {
            format!("{primary_artist_key}|{title_key}")
        } else {
            format!("id:{}", e.id)
        };
        let t = tracks.entry(track_key).or_insert_with(|| Ranked {
            id: e.id,
            source: e.source,
            source_id: e.source_id.clone(),
            name: e.title.clone(),
            sub: e.artist.clone(),
            cover: cover.clone(),
            plays: 0,
            secs: 0,
        });
        if t.cover.is_none() && cover.is_some() {
            t.cover = cover.clone();
        }
        t.plays += play;
        t.secs += secs;

        for (idx, art_name) in artist_list.iter().enumerate() {
            let ak = crate::identity::key(art_name);
            if ak.is_empty() {
                continue;
            }
            let (aid, asid) = if idx == 0 { (e.artist_id, e.artist_source_id.clone()) } else { (0, None) };
            let a = artists.entry(ak).or_insert_with(|| Ranked {
                id: aid,
                source: e.source,
                source_id: asid.clone(),
                name: art_name.clone(),
                sub: String::new(),
                cover: None,
                plays: 0,
                secs: 0,
            });
            if a.id == 0 && aid != 0 {
                a.id = aid;
                a.source = e.source;
                a.source_id = asid;
            }
            a.plays += play;
            a.secs += secs;
        }

        let album_key_text = crate::identity::key(&e.album);
        if e.album_id != 0 || !album_key_text.is_empty() {
            let album_key = if !album_key_text.is_empty() && !primary_artist_key.is_empty() {
                format!("{primary_artist_key}|{album_key_text}")
            } else {
                format!("id:{}", e.album_id)
            };
            let al = albums.entry(album_key).or_insert_with(|| Ranked {
                id: e.album_id,
                source: e.source,
                source_id: e.album_source_id.clone(),
                name: e.album.clone(),
                sub: primary_artist.clone(),
                cover: cover.clone(),
                plays: 0,
                secs: 0,
            });
            if al.cover.is_none() && cover.is_some() {
                al.cover = cover.clone();
            }
            al.plays += play;
            al.secs += secs;
        }
    }
    let mut source_shares: Vec<(Source, u64, u32)> = by_source.into_iter().map(|(s, (secs, p))| (s, secs, p)).collect();
    source_shares.sort_by(|a, b| b.1.cmp(&a.1).then(b.2.cmp(&a.2)));
    // Plays over time: months for this year, days for 30 days / this month;
    // all time adapts to the span of the history (days, months or years).
    let span = today - start_day + 1;
    let by_day =
        |s: i64| -> Vec<(String, u64)> { (s..=today).map(|d| (day_label(d), days.get(&d).map(|v| v.1 as u64).unwrap_or(0))).collect() };
    let by_month = |s: i64| -> Vec<(String, u64)> {
        let (sy, sm, _) = civil_from_days(s);
        let (mut y, mut m) = (sy, sm);
        let mut out: Vec<((i64, u32), u64)> = Vec::new();
        while (y, m) <= (ty, tm) {
            out.push(((y, m), 0));
            (y, m) = if m == 12 { (y + 1, 1) } else { (y, m + 1) };
        }
        for (d, (_, p)) in &days {
            let (yy, mm, _) = civil_from_days(*d);
            if let Some(slot) = out.iter_mut().find(|((a, b), _)| *a == yy && *b == mm) {
                slot.1 += *p as u64;
            }
        }
        let multi = sy != ty;
        out.into_iter()
            .map(|((y, m), p)| {
                (if multi { format!("{} {}", months()[(m - 1) as usize], y % 100) } else { months()[(m - 1) as usize].to_string() }, p)
            })
            .collect()
    };
    let (timeline, unit) = match period {
        Period::ThisYear => (by_month(start_day), crate::i18n::t("month")),
        Period::Last30 | Period::ThisMonth => (by_day(start_day), crate::i18n::t("day")),
        Period::AllTime if span <= 31 => (by_day(start_day), crate::i18n::t("day")),
        Period::AllTime if span <= 3 * 365 => (by_month(start_day), crate::i18n::t("month")),
        Period::AllTime => {
            let (sy, _, _) = civil_from_days(start_day);
            let mut out: Vec<(String, u64)> = (sy..=ty).map(|y| (y.to_string(), 0)).collect();
            for (d, (_, p)) in &days {
                let (y, _, _) = civil_from_days(*d);
                if let Some(slot) = out.get_mut((y - sy) as usize) {
                    slot.1 += *p as u64;
                }
            }
            (out, crate::i18n::t("year.singular"))
        }
    };
    let distinct_tracks = tracks.values().filter(|t| t.plays > 0).count();
    let distinct_artists = artists.values().filter(|a| a.plays > 0).count();
    Stats {
        start_day,
        today,
        first_day,
        total_secs,
        plays,
        distinct_tracks,
        distinct_artists,
        active_days: days.values().filter(|v| v.1 > 0).count(),
        prev_plays: prev_window.filter(|_| prev_plays > 0).map(|_| prev_plays),
        prev_secs: prev_window.filter(|_| prev_secs > 0).map(|_| prev_secs),
        source_shares,
        timeline,
        unit,
        top_tracks: rank(tracks.into_values(), 50),
        top_artists: rank(artists.into_values(), 10),
        top_albums: rank(albums.into_values(), 10),
    }
}

/// Listening time, exact to the second for short spans.
pub fn fmt_listen(secs: u64) -> String {
    let (h, m, s) = (secs / 3600, (secs % 3600) / 60, secs % 60);
    if h >= 24 {
        crate::i18n::text("d_h", &[format!("{}", h / 24), format!("{}", h % 24)])
    } else if h > 0 {
        crate::i18n::text("h_min", &[format!("{}", h), format!("{}", m)])
    } else if m >= 10 {
        crate::i18n::text("min", &[format!("{}", m)])
    } else if m > 0 {
        if s > 0 {
            crate::i18n::text("min_s", &[format!("{}", m), format!("{}", s)])
        } else {
            crate::i18n::text("min", &[format!("{}", m)])
        }
    } else {
        crate::i18n::text("s", &[format!("{}", s)])
    }
}

pub fn times(n: u32) -> String {
    if n == 1 {
        crate::i18n::t("1_play").into()
    } else {
        crate::i18n::text("plays.count", &[format!("{}", n)])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e(ts: u64, secs: u32, id: u64) -> Entry {
        Entry {
            ts,
            secs,
            id,
            title: format!("t{id}"),
            artist: "A".into(),
            artist_id: 1,
            album: crate::i18n::t("to").into(),
            album_id: 9,
            cover: None,
            dur: 200,
            ..Default::default()
        }
    }

    #[test]
    fn periods_and_buckets() {
        // 2026-11-08 12:00 UTC.
        let now = days_from_civil(2026, 11, 8) as u64 * 86400 + 12 * 3600;
        let day = 86400;
        let h = vec![e(now - 40 * day, 60, 1), e(now - 2 * day, 60, 2), e(now - 2 * day, 10, 2), e(now - 3600, 120, 1)];
        let y = compute_at(&h, Period::ThisYear, now, 0);
        assert_eq!((y.plays, y.unit, y.timeline.len()), (3, crate::i18n::t("month"), 11));
        let m = compute_at(&h, Period::ThisMonth, now, 0);
        assert_eq!((m.plays, m.unit, m.timeline.len()), (2, crate::i18n::t("day"), 8));
        let l = compute_at(&h, Period::Last30, now, 0);
        assert_eq!((l.plays, l.timeline.len(), l.active_days), (2, 30, 2));
        // The 10 s listen is time but not a play.
        assert_eq!(l.total_secs, 190);
        assert_eq!(l.top_tracks[0].id, 1);
    }

    #[test]
    fn groups_across_sources_splits_featured_artists_and_tracks_shares_and_deltas() {
        let now = days_from_civil(2026, 11, 15) as u64 * 86_400 + 12 * 3600;
        let day = 86_400;
        let h = vec![
            // Same song played on TIDAL and YouTube Music -> must merge into 1 track, 1 album, 2 artists (Daft Punk + Pharrell Williams).
            Entry {
                ts: now - 2 * day,
                secs: 180,
                id: 100,
                title: "Get Lucky (feat. Pharrell Williams)".into(),
                artist: "Daft Punk".into(),
                artist_id: 10,
                album: "Random Access Memories".into(),
                album_id: 200,
                dur: 248,
                source: Source::Tidal,
                ..Default::default()
            },
            Entry {
                ts: now - day,
                secs: 200,
                id: crate::tidal::yt_hash_id("5NV6Rdv1a3I"),
                title: "Get Lucky (Official Audio)".into(),
                artist: "Daft Punk - Topic, Pharrell Williams".into(),
                artist_id: crate::tidal::yt_hash_id("UC_daft"),
                album: "Random Access Memories".into(),
                album_id: crate::tidal::yt_hash_id("MPREb_ram"),
                dur: 248,
                source: Source::YtMusic,
                source_id: Some("5NV6Rdv1a3I".into()),
                ..Default::default()
            },
            // Previous 30-day window entry (40 days ago): gives previous period plays = 1, secs = 120.
            Entry {
                ts: now - 40 * day,
                secs: 120,
                id: 555,
                title: "Older Track".into(),
                artist: "MYTH & ROID".into(),
                artist_id: 77,
                album: "Album".into(),
                album_id: 88,
                dur: 200,
                source: Source::Local,
                ..Default::default()
            },
        ];

        let all = compute_filtered_at(&h, Period::Last30, None, now, 0);
        assert_eq!(all.plays, 2);
        assert_eq!(all.distinct_tracks, 1, "TIDAL and YT Music plays of the same song must group as one track");
        assert_eq!(all.top_tracks.len(), 1);
        assert_eq!(all.top_tracks[0].plays, 2);
        assert_eq!(all.top_tracks[0].secs, 380);
        assert_eq!(all.top_albums.len(), 1, "TIDAL and YT Music plays of the same album must group as one album");
        assert_eq!(all.top_albums[0].plays, 2);
        assert_eq!(all.top_artists.len(), 2, "featured artist Pharrell Williams must be split out and credited");
        assert_eq!(all.source_shares.len(), 2);
        assert_eq!(all.prev_plays, Some(1));
        assert_eq!(all.prev_secs, Some(120));
        assert_eq!(period_delta_pct(all.plays as u64, all.prev_plays.unwrap() as u64), Some(100));

        // Filtering by YouTube Music shows only YT plays while keeping source_shares for comparison.
        let yt_only = compute_filtered_at(&h, Period::Last30, Some(Source::YtMusic), now, 0);
        assert_eq!(yt_only.plays, 1);
        assert_eq!(yt_only.total_secs, 200);
        assert_eq!(yt_only.source_shares.len(), 2);

        // Band name with `&` is preserved intact.
        assert_eq!(split_artists("MYTH & ROID feat. Guest A"), vec!["MYTH & ROID", "Guest A"]);
    }

    #[test]
    fn period_delta_omits_comparison_without_previous_data() {
        // Empty previous period -> no comparison (never "+100%").
        assert_eq!(period_delta_pct(15, 0), None);
        assert_eq!(period_delta_pct(3600, 0), None);
        // Zero vs zero -> no comparison.
        assert_eq!(period_delta_pct(0, 0), None);
        // Normal cases with previous data.
        assert_eq!(period_delta_pct(20, 10), Some(100));
        assert_eq!(period_delta_pct(10, 10), Some(0));
        assert_eq!(period_delta_pct(5, 10), Some(-50));
        assert_eq!(period_delta_pct(0, 10), Some(-100));

        // Realistic case: history starts 2026-11-08, user checks Replay on 2026-11-15.
        let now = days_from_civil(2026, 11, 15) as u64 * 86_400 + 12 * 3600;
        let first_ts = days_from_civil(2026, 11, 8) as u64 * 86_400 + 12 * 3600;
        let h = vec![e(first_ts, 180, 1), e(now - 3600, 240, 2)];
        for period in [Period::ThisYear, Period::Last30, Period::ThisMonth] {
            let s = compute_filtered_at(&h, period, None, now, 0);
            assert_eq!(s.plays, 2);
            assert_eq!(s.prev_plays, None, "no previous data for {period:?}");
            assert_eq!(s.prev_secs, None, "no previous data for {period:?}");
        }
    }
}
