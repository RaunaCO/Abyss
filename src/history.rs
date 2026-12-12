//! Listening history recorded by Abyss, for Replay.
//!
//! TIDAL does not give this app the account's full listening history, so
//! Abyss keeps its own: every time a track plays here, the seconds actually
//! heard (paused and buffering time excluded) are stored with the track's
//! title, artists and album. The records stay in Abyss's local database.
//!
//! Replay derives everything from these entries; nothing is estimated.

use std::{
    collections::HashMap,
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};

use anyhow::Result;
use rusqlite::{params, Transaction};
use serde::{Deserialize, Serialize};

use crate::tidal::Track;
use crate::{config::config_dir, storage};

/// Oldest entries are dropped beyond this (years of daily listening).
const MAX: usize = 60_000;
/// Listening shorter than this is not kept (a skipped track).
pub const MIN_KEEP_SECS: u32 = 5;

#[derive(Clone, Serialize, Deserialize, Debug, PartialEq, Default)]
#[serde(default)]
pub struct Entry {
    /// When the listening started (Unix seconds, UTC).
    pub ts: u64,
    /// Seconds actually heard.
    pub secs: u32,
    pub id: u64,
    pub title: String,
    pub artist: String,
    pub artist_id: u64,
    pub album: String,
    pub album_id: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cover: Option<String>,
    /// Length of the track (s).
    pub dur: u32,
    #[serde(default, skip_serializing_if = "crate::tidal::Source::is_tidal")]
    pub source: crate::tidal::Source,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub album_source_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artist_source_id: Option<String>,
}

impl Entry {
    /// A "play": heard for at least 30 s, or half of a short track.
    pub fn counts_as_play(&self) -> bool {
        self.secs >= 30 || (self.dur > 0 && self.secs * 2 >= self.dur)
    }
}

fn prepare(tx: &Transaction<'_>, dir: &Path) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS history (
            recording TEXT PRIMARY KEY NOT NULL,
            started INTEGER NOT NULL,
            seconds INTEGER NOT NULL,
            entry TEXT NOT NULL
        );
        CREATE INDEX IF NOT EXISTS history_order ON history(started, recording);
        CREATE TABLE IF NOT EXISTS history_meta (
            id INTEGER PRIMARY KEY CHECK (id = 1),
            generation INTEGER NOT NULL DEFAULT 0
        );
        INSERT OR IGNORE INTO history_meta(id, generation) VALUES (1, 0)",
    )?;
    storage::import_json::<Vec<Entry>>(tx, dir, "history.json", |entries| {
        let mut insert = tx.prepare("INSERT INTO history(recording, started, seconds, entry) VALUES (?1, ?2, ?3, ?4)")?;
        for (i, entry) in entries.iter().enumerate() {
            insert.execute(params![format!("legacy:{i:016x}"), entry.ts, entry.secs, serde_json::to_string(entry)?])?;
        }
        Ok(())
    })
}

fn read_generation(tx: &Transaction<'_>) -> Result<u64> {
    let g: i64 = tx.query_row("SELECT generation FROM history_meta WHERE id = 1", [], |row| row.get(0))?;
    Ok(g.max(0) as u64)
}

pub fn load() -> Result<Vec<Entry>> {
    load_at(&config_dir())
}

pub fn load_with_generation() -> Result<(Vec<Entry>, u64)> {
    load_at_with_generation(&config_dir())
}

fn load_at(dir: &Path) -> Result<Vec<Entry>> {
    load_at_with_generation(dir).map(|(entries, _)| entries)
}

fn load_at_with_generation(dir: &Path) -> Result<(Vec<Entry>, u64)> {
    storage::transaction(dir, |tx| {
        prepare(tx, dir)?;
        let generation = read_generation(tx)?;
        let mut stmt = tx.prepare("SELECT entry FROM history ORDER BY started, recording")?;
        let mut rows = stmt.query([])?;
        let mut history = Vec::new();
        while let Some(row) = rows.next()? {
            history.push(serde_json::from_str(row.get_ref(0)?.as_str()?)?);
        }
        Ok((history, generation))
    })
}

#[cfg(test)]
fn save_at<'a>(dir: &Path, entries: impl IntoIterator<Item = (&'a u128, &'a Entry)>) -> Result<()> {
    save_at_gen(dir, entries, None).map(|_| ())
}

/// Commit a batch of listening entries if `expected_gen` is still current.
/// Returns `Ok(false)` when a deletion incremented the database generation in the meantime,
/// ensuring an in-flight background save can never resurrect deleted statistics.
fn save_at_gen<'a>(dir: &Path, entries: impl IntoIterator<Item = (&'a u128, &'a Entry)>, expected_gen: Option<u64>) -> Result<bool> {
    storage::transaction(dir, |tx| {
        prepare(tx, dir)?;
        if let Some(expected) = expected_gen {
            let current = read_generation(tx)?;
            if expected < current {
                return Ok(false);
            }
        }
        let mut write = tx.prepare(
            "INSERT INTO history(recording, started, seconds, entry) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(recording) DO UPDATE SET seconds = excluded.seconds, entry = excluded.entry
             WHERE excluded.seconds > history.seconds",
        )?;
        for (id, entry) in entries {
            write.execute(params![format!("{id:032x}"), entry.ts, entry.secs, serde_json::to_string(entry)?])?;
        }
        tx.execute(
            "DELETE FROM history WHERE (started, recording) <= (
                SELECT started, recording FROM history ORDER BY started DESC, recording DESC LIMIT 1 OFFSET ?1
            )",
            [MAX],
        )?;
        Ok(true)
    })
}

type Entries = HashMap<u128, Entry>;
pub type SaveBatch = Arc<Entries>;

pub fn save_batch_gen(batch: &SaveBatch, generation: u64) -> Result<bool> {
    save_at_gen(&config_dir(), batch.iter(), Some(generation))
}

/// Time span for deleting recorded listening statistics (Replay).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeleteRange {
    Last30Days,
    ThisYear,
    Everything,
}

impl DeleteRange {
    /// Earliest Unix timestamp (inclusive) removed by this range; `None` means delete everything.
    pub fn cutoff_ts(self, now: u64, off: i64) -> Option<u64> {
        let (today, _) = local_day_hour(now, off);
        let start_day = match self {
            DeleteRange::Last30Days => today - 29,
            DeleteRange::ThisYear => {
                let (ty, _, _) = civil_from_days(today);
                days_from_civil(ty, 1, 1)
            }
            DeleteRange::Everything => return None,
        };
        Some((start_day * 86_400 - off).max(0) as u64)
    }

    pub fn matches_ts(self, ts: u64, now: u64, off: i64) -> bool {
        match self.cutoff_ts(now, off) {
            None => true,
            Some(cut) => ts >= cut,
        }
    }
}

/// Delete listening history rows in `range` from SQLite without touching ratings or other tables.
/// Marks `history.json` as imported and increments the monotonic generation counter so any
/// in-flight background save batch is rejected inside SQLite instead of resurrecting deleted rows.
pub fn delete_range(range: DeleteRange) -> Result<(usize, u64)> {
    delete_range_at(&config_dir(), range, unix_now(), local_offset())
}

pub fn delete_range_at(dir: &Path, range: DeleteRange, now: u64, off: i64) -> Result<(usize, u64)> {
    storage::transaction(dir, |tx| {
        prepare(tx, dir)?;
        // Permanently mark legacy history.json imported even if the file was malformed or added later.
        tx.execute("INSERT OR IGNORE INTO imports(name) VALUES ('history.json')", [])?;
        let deleted = match range.cutoff_ts(now, off) {
            None => tx.execute("DELETE FROM history", [])?,
            Some(cut) => tx.execute("DELETE FROM history WHERE started >= ?1", [cut as i64])?,
        };
        tx.execute("UPDATE history_meta SET generation = generation + 1 WHERE id = 1", [])?;
        let generation = read_generation(tx)?;
        Ok((deleted, generation))
    })
}

pub fn unix_now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Records the listening of the current track.
#[derive(Default)]
pub struct Recorder {
    /// History position, engine playback key and persistent recording id.
    open: Option<(usize, u64, u128)>,
    /// Fraction of a second heard but not yet counted.
    carry: f32,
    playing: bool,
    pending: Entries,
    in_flight: Option<SaveBatch>,
    /// Monotonic delete generation mirrored from SQLite `history_meta.generation`.
    generation: u64,
    last_attempt: Option<Instant>,
    failed: bool,
    urgent: bool,
}

impl Recorder {
    pub fn with_generation(generation: u64) -> Self {
        Self { generation, ..Self::default() }
    }

    /// A seek keeps the engine key. A repeat of the same track gets a new key.
    /// Returns the batch to persist together with the generation it belongs to.
    pub fn tick(&mut self, list: &mut Vec<Entry>, track: Option<(u64, &Track)>, playing: bool, dt: f32) -> Option<(SaveBatch, u64)> {
        self.step(list, track, playing, dt);
        let elapsed = self.last_attempt.map_or(Duration::MAX, |t| t.elapsed());
        let due = if self.failed { elapsed >= Duration::from_secs(5) } else { self.urgent || elapsed >= Duration::from_secs(30) };
        if self.in_flight.is_some() || self.pending.is_empty() || !due {
            return None;
        }
        let batch = Arc::new(std::mem::take(&mut self.pending));
        self.in_flight = Some(batch.clone());
        self.last_attempt = Some(Instant::now());
        self.urgent = false;
        Some((batch, self.generation))
    }

    /// Retry failed writes, keeping any newer checkpoint for the same session.
    /// Ignores completions from an older generation superseded by a statistics deletion.
    /// Returns true on the first failure, so the UI can notify once.
    pub fn saved(&mut self, ok: bool, batch_generation: u64) -> bool {
        if batch_generation < self.generation {
            return false;
        }
        let Some(batch) = self.in_flight.take() else { return false };
        let first_failure = !ok && !self.failed;
        self.failed = !ok;
        if !ok {
            for (id, entry) in batch.iter() {
                self.pending.entry(*id).or_insert_with(|| entry.clone());
            }
        }
        first_failure
    }

    /// A quality change restarts the engine without starting a new listen.
    pub fn rekey(&mut self, old: u64, new: u64) {
        if let Some((_, key, _)) = &mut self.open {
            if *key == old {
                *key = new;
            }
        }
    }

    pub fn flush(&mut self) -> Result<()> {
        self.flush_at(&config_dir())
    }

    /// Clear any open session and pending/in-flight batches matching `range`, and advance
    /// the recorder's generation to `new_generation` so any late background save is ignored.
    pub fn clear_for_delete(&mut self, range: DeleteRange, now: u64, off: i64, new_generation: u64) {
        self.generation = self.generation.max(new_generation);
        self.open = None;
        self.carry = 0.0;
        self.playing = false;
        self.urgent = false;
        self.failed = false;
        self.pending.retain(|_, e| !range.matches_ts(e.ts, now, off));
        if let Some(batch) = self.in_flight.take() {
            for (k, v) in batch.iter().filter(|(_, e)| !range.matches_ts(e.ts, now, off)) {
                self.pending.entry(*k).or_insert_with(|| v.clone());
            }
        }
        if !self.pending.is_empty() {
            self.urgent = true;
        }
    }

    fn flush_at(&mut self, dir: &Path) -> Result<()> {
        if self.pending.is_empty() && self.in_flight.is_none() {
            return Ok(());
        }
        // A background commit and the final flush can race. Upserts only
        // advance the recorded seconds, and the generation guard prevents
        // any flush from resurrecting deleted statistics.
        save_at_gen(dir, self.in_flight.iter().flat_map(|batch| batch.iter()).chain(self.pending.iter()), Some(self.generation))?;
        self.pending.clear();
        self.in_flight = None;
        Ok(())
    }

    /// Record without touching the disk.
    fn step(&mut self, list: &mut Vec<Entry>, track: Option<(u64, &Track)>, playing: bool, dt: f32) {
        if self.open.map(|(_, key, _)| key) != track.map(|(key, _)| key) {
            self.close(list);
        }
        self.urgent |= self.playing && !playing;
        self.playing = playing;
        if let (Some((key, t)), true) = (track, playing) {
            if self.open.is_none() {
                let extra = (list.len() + 1).saturating_sub(MAX);
                list.drain(..extra);
                list.push(Entry {
                    ts: unix_now(),
                    secs: 0,
                    id: t.id,
                    title: t.display_title(),
                    artist: t.artist_names(),
                    artist_id: t.artists.first().map(|a| a.id).unwrap_or(0),
                    album: t.album.as_ref().map(|a| a.title.clone()).unwrap_or_default(),
                    album_id: t.album.as_ref().map(|a| a.id).unwrap_or(0),
                    cover: t.album.as_ref().and_then(|a| a.cover.clone()),
                    dur: t.duration,
                    source: t.effective_source(),
                    source_id: t.source_id.clone(),
                    album_source_id: t.album.as_ref().and_then(|a| a.source_id.clone()),
                    artist_source_id: t.artists.first().and_then(|a| a.source_id.clone()),
                });
                self.open = Some((list.len() - 1, key, rand::random()));
                self.carry = 0.0;
            }
            if let Some((i, _, id)) = self.open {
                // Whole seconds only; the fraction carries to the next tick.
                self.carry += dt.clamp(0.0, 1.0);
                let whole = self.carry.floor();
                if whole >= 1.0 {
                    self.carry -= whole;
                    if let Some(e) = list.get_mut(i) {
                        let kept = e.secs >= MIN_KEEP_SECS;
                        e.secs += whole as u32;
                        if e.secs >= MIN_KEEP_SECS {
                            self.pending.insert(id, e.clone());
                            self.urgent |= !kept;
                        }
                    }
                }
            }
        }
    }

    /// The current track ended or changed: drop it if it was barely heard.
    fn close(&mut self, list: &mut Vec<Entry>) {
        if let Some((i, _, _)) = self.open.take() {
            if list.get(i).is_some_and(|e| e.secs < MIN_KEEP_SECS) && i + 1 == list.len() {
                list.pop();
            }
            self.urgent = true;
        }
    }
}

// ------------------------------------------------------------------ dates

/// Offset of local time from UTC (s), as Windows reports it now.
pub fn local_offset() -> i64 {
    #[cfg(windows)]
    {
        #[repr(C)]
        #[derive(Default)]
        struct SystemTime {
            year: u16,
            month: u16,
            dow: u16,
            day: u16,
            hour: u16,
            minute: u16,
            second: u16,
            ms: u16,
        }
        #[link(name = "kernel32")]
        extern "system" {
            fn GetLocalTime(t: *mut SystemTime);
            fn GetSystemTime(t: *mut SystemTime);
        }
        let (mut l, mut u) = (SystemTime::default(), SystemTime::default());
        unsafe {
            GetLocalTime(&mut l);
            GetSystemTime(&mut u);
        }
        let secs = |t: &SystemTime| {
            days_from_civil(t.year as i64, t.month as u32, t.day as u32) * 86400
                + t.hour as i64 * 3600
                + t.minute as i64 * 60
                + t.second as i64
        };
        // Rounded to the quarter hour (both clocks are read a moment apart).
        ((secs(&l) - secs(&u)) as f64 / 900.0).round() as i64 * 900
    }
    #[cfg(not(windows))]
    0
}

/// Days since 1970-01-01 of a civil date (proleptic Gregorian).
pub fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (m as i64 + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

/// Civil date (year, month, day) of a day number since 1970-01-01.
pub fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// Local day number and hour of a Unix timestamp.
pub fn local_day_hour(ts: u64, offset: i64) -> (i64, u32) {
    let t = ts as i64 + offset;
    (t.div_euclid(86400), (t.rem_euclid(86400) / 3600) as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn civil_round_trip() {
        for z in [-1000, 0, 1, 59, 60, 365, 20_400, 20_765] {
            let (y, m, d) = civil_from_days(z);
            assert_eq!(days_from_civil(y, m, d), z);
        }
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(days_from_civil(2026, 11, 8), 20_765);
    }

    #[test]
    fn play_threshold() {
        let e = |secs, dur| Entry {
            ts: 0,
            secs,
            id: 1,
            title: String::new(),
            artist: String::new(),
            artist_id: 0,
            album: String::new(),
            album_id: 0,
            cover: None,
            dur,
            ..Default::default()
        };
        assert!(e(30, 300).counts_as_play());
        assert!(!e(29, 300).counts_as_play());
        assert!(e(20, 40).counts_as_play());
    }

    #[test]
    fn recorder_counts_only_playing_time() {
        let t = Track {
            id: 7,
            title: "T".into(),
            version: None,
            duration: 200,
            artists: vec![],
            album: None,
            explicit: false,
            track_number: 1,
            volume_number: 1,
            audio_quality: String::new(),
            tags: vec![],
            streamable: true,
            added: None,
            bpm: None,
            local_path: None,
            ..Default::default()
        };
        let mut list = Vec::new();
        let mut r = Recorder::default();
        // 10 s playing, 5 s paused, 3 s playing.
        for _ in 0..50 {
            r.step(&mut list, Some((1, &t)), true, 0.2);
        }
        for _ in 0..25 {
            r.step(&mut list, Some((1, &t)), false, 0.2);
        }
        for _ in 0..15 {
            r.step(&mut list, Some((1, &t)), true, 0.2);
        }
        assert_eq!(list.len(), 1);
        assert!((12..=13).contains(&list[0].secs), "{}", list[0].secs);
    }

    #[test]
    fn migrates_once_and_never_overwrites_a_newer_checkpoint() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let legacy = Entry {
            ts: 100,
            secs: 42,
            id: 7,
            title: "Pista anterior".into(),
            artist: "Artista".into(),
            artist_id: 1,
            album: "Álbum".into(),
            album_id: 2,
            cover: None,
            dur: 200,
            ..Default::default()
        };
        let bytes = serde_json::to_vec(&vec![legacy.clone()])?;
        std::fs::write(dir.path().join("history.json"), &bytes)?;
        assert_eq!(load_at(dir.path())?, vec![legacy.clone()]);

        let mut entry = Entry { ts: 200, secs: 5, ..legacy.clone() };
        save_at(dir.path(), [(&1, &entry)])?;
        entry.secs = 25;
        save_at(dir.path(), [(&1, &entry), (&2, &entry)])?;
        let old_checkpoint = Entry { secs: 6, ..entry.clone() };
        save_at(dir.path(), [(&1, &old_checkpoint)])?;

        assert_eq!(load_at(dir.path())?, vec![legacy, entry.clone(), entry]);
        assert_eq!(std::fs::read(dir.path().join("history.json"))?, bytes);
        Ok(())
    }

    #[test]
    fn failed_write_retries_the_latest_seconds_and_a_repeat_starts_a_new_entry() {
        let track = Track::parse(&serde_json::json!({"id": 1, "duration": 200})).unwrap();
        let mut history = Vec::new();
        let mut recorder = Recorder::default();
        for _ in 0..4 {
            assert!(recorder.tick(&mut history, Some((1, &track)), true, 1.).is_none());
        }
        let (batch, batch_gen) = recorder.tick(&mut history, Some((1, &track)), true, 1.).unwrap();
        let id = *batch.keys().next().unwrap();
        assert_eq!(batch[&id].secs, 5);
        assert!(recorder.tick(&mut history, Some((1, &track)), true, 1.).is_none());
        assert!(recorder.saved(false, batch_gen));
        recorder.last_attempt = Some(Instant::now() - Duration::from_secs(5));
        let (retry, retry_gen) = recorder.tick(&mut history, Some((1, &track)), false, 0.).unwrap();
        assert_eq!(retry[&id].secs, 6);
        recorder.saved(true, retry_gen);
        recorder.rekey(1, 2);
        recorder.step(&mut history, Some((2, &track)), true, 1.);
        recorder.step(&mut history, Some((3, &track)), true, 1.);
        assert_eq!(history.iter().map(|entry| entry.secs).collect::<Vec<_>>(), vec![7, 1]);
    }

    #[test]
    fn close_flushes_the_latest_seconds_during_a_checkpoint() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let track = Track::parse(&serde_json::json!({"id": 1, "duration": 200})).unwrap();
        let mut history = Vec::new();
        let mut recorder = Recorder::default();
        for _ in 0..4 {
            assert!(recorder.tick(&mut history, Some((1, &track)), true, 1.).is_none());
        }
        let (in_flight, batch_gen) = recorder.tick(&mut history, Some((1, &track)), true, 1.).unwrap();
        recorder.step(&mut history, Some((1, &track)), true, 1.);
        recorder.flush_at(dir.path())?;
        assert!(save_at_gen(dir.path(), in_flight.iter(), Some(batch_gen))?);

        assert_eq!(load_at(dir.path())?, history);
        assert_eq!(history[0].secs, 6);
        assert!(recorder.pending.is_empty() && recorder.in_flight.is_none());
        Ok(())
    }

    #[test]
    fn legacy_history_json_and_yt_music_entries_coexist_in_sqlite() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let legacy_json =
            r#"[{"ts":100,"secs":50,"id":7,"title":"Old Song","artist":"A","artist_id":1,"album":"Al","album_id":2,"dur":200}]"#;
        std::fs::write(dir.path().join("history.json"), legacy_json)?;
        let loaded = load_at(dir.path())?;
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].source, crate::tidal::Source::Tidal);

        let yt_entry = Entry {
            ts: 200,
            secs: 90,
            id: crate::tidal::yt_hash_id("IluRBvnYMoY"),
            title: "Give Life Back to Music".into(),
            artist: "Daft Punk".into(),
            artist_id: crate::tidal::yt_hash_id("UC_daft"),
            album: "Random Access Memories".into(),
            album_id: crate::tidal::yt_hash_id("MPREb_K8qWMWVqXGi"),
            cover: Some("https://lh3.googleusercontent.com/cover".into()),
            dur: 283,
            source: crate::tidal::Source::YtMusic,
            source_id: Some("IluRBvnYMoY".into()),
            album_source_id: Some("MPREb_K8qWMWVqXGi".into()),
            artist_source_id: Some("UC_daft".into()),
        };
        save_at(dir.path(), [(&42u128, &yt_entry)])?;
        let all = load_at(dir.path())?;
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].source, crate::tidal::Source::Tidal);
        assert_eq!(all[1], yt_entry);
        Ok(())
    }

    #[test]
    fn deleting_statistics_survives_restart_and_never_touches_ratings() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let now = days_from_civil(2026, 6, 15) as u64 * 86_400 + 12 * 3600;
        let day = 86_400;

        // Legacy history.json (must never reappear after deletion!).
        let old_ts = days_from_civil(2025, 8, 1) as u64 * 86_400 + 3600;
        let legacy_json = format!(
            r#"[{{"ts":{old_ts},"secs":120,"id":1,"title":"Last Year","artist":"Artist","artist_id":10,"album":"Al","album_id":20,"dur":200}}]"#
        );
        std::fs::write(dir.path().join("history.json"), legacy_json)?;

        let mut e_year =
            Entry { ts: now - 60 * day, secs: 90, id: 2, title: "This Year".into(), artist: "A".into(), dur: 200, ..Default::default() };
        let e_recent =
            Entry { ts: now - 5 * day, secs: 80, id: 3, title: "Recent".into(), artist: "A".into(), dur: 200, ..Default::default() };
        save_at(dir.path(), [(&10u128, &e_year), (&11u128, &e_recent)])?;

        // Create independent ratings in the same SQLite database.
        let mut ratings = crate::ratings::Ratings::load_at_for_test(dir.path())?;
        ratings.set(1, 8)?;
        ratings.set(3, 10)?;
        ratings.set_album(20, 9)?;

        // Delete last 30 days: removes only e_recent (id 3); keeps e_year and legacy 2025 entry.
        delete_range_at(dir.path(), DeleteRange::Last30Days, now, 0)?;
        let after_30 = load_at(dir.path())?;
        assert_eq!(after_30.len(), 2);
        assert!(after_30.iter().all(|e| e.id != 3));

        // Delete this year: removes e_year (id 2); keeps 2025 legacy entry.
        delete_range_at(dir.path(), DeleteRange::ThisYear, now, 0)?;
        let after_year = load_at(dir.path())?;
        assert_eq!(after_year.len(), 1);
        assert_eq!(after_year[0].id, 1);

        // Delete everything + simulate restart by reloading from disk (history.json still exists on disk!).
        delete_range_at(dir.path(), DeleteRange::Everything, now, 0)?;
        let after_all = load_at(dir.path())?;
        assert!(after_all.is_empty(), "history must be empty and legacy history.json must not be re-imported");
        let after_restart = load_at(dir.path())?;
        assert!(after_restart.is_empty());

        // Ratings must be 100% untouched by deleting statistics.
        let ratings_after = crate::ratings::Ratings::load_at_for_test(dir.path())?;
        assert_eq!(ratings_after.get(1), 8);
        assert_eq!(ratings_after.get(3), 10);
        assert_eq!(ratings_after.get_album(20), 9);

        // Conversely, adding/clearing ratings must never alter history or Replay stats.
        e_year.ts = now - 3600;
        save_at(dir.path(), [(&99u128, &e_year)])?;
        let before_stats = crate::shared::replay::compute_at(&load_at(dir.path())?, crate::shared::replay::Period::AllTime, now, 0);
        let mut ratings_mut = crate::ratings::Ratings::load_at_for_test(dir.path())?;
        ratings_mut.set(2, 10)?;
        ratings_mut.set(1, 0)?;
        let after_stats = crate::shared::replay::compute_at(&load_at(dir.path())?, crate::shared::replay::Period::AllTime, now, 0);
        assert_eq!((before_stats.plays, before_stats.total_secs), (after_stats.plays, after_stats.total_secs));
        Ok(())
    }

    #[test]
    fn stale_save_batch_after_delete_cannot_resurrect_deleted_entries() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let track = Track::parse(&serde_json::json!({"id": 42, "title": "Song", "duration": 200})).unwrap();
        let (_, initial_gen) = load_at_with_generation(dir.path())?;
        let mut history = Vec::new();
        let mut recorder = Recorder::with_generation(initial_gen);

        // Produce an in-flight batch (simulating a background save_batch thread spawned before deletion).
        for _ in 0..4 {
            assert!(recorder.tick(&mut history, Some((1, &track)), true, 1.0).is_none());
        }
        let (stale_batch, stale_gen) = recorder.tick(&mut history, Some((1, &track)), true, 1.0).unwrap();
        assert_eq!(stale_gen, initial_gen);

        // User deletes all statistics BEFORE the background thread reaches SQLite.
        let now = unix_now();
        let (_, new_gen) = delete_range_at(dir.path(), DeleteRange::Everything, now, 0)?;
        assert_eq!(new_gen, initial_gen + 1);
        recorder.clear_for_delete(DeleteRange::Everything, now, 0, new_gen);
        history.clear();

        // Delayed background save thread now attempts to commit its stale batch: must be rejected!
        let committed = save_at_gen(dir.path(), stale_batch.iter(), Some(stale_gen))?;
        assert!(!committed, "stale save batch from before delete must be rejected");
        assert!(load_at(dir.path())?.is_empty(), "deleted entries must never be resurrected");

        // Stale completion callback (even reporting failure) must not re-queue deleted entries or alert UI.
        assert!(!recorder.saved(false, stale_gen));
        assert!(recorder.pending.is_empty());

        // New listening after deletion uses the new generation and persists normally.
        for _ in 0..4 {
            assert!(recorder.tick(&mut history, Some((2, &track)), true, 1.0).is_none());
        }
        let (fresh_batch, fresh_gen) = recorder.tick(&mut history, Some((2, &track)), true, 1.0).unwrap();
        assert_eq!(fresh_gen, new_gen);
        assert!(save_at_gen(dir.path(), fresh_batch.iter(), Some(fresh_gen))?);
        recorder.saved(true, fresh_gen);
        let reloaded = load_at(dir.path())?;
        assert_eq!(reloaded.len(), 1);
        assert_eq!(reloaded[0].id, 42);

        // Reverse race ordering: if an earlier batch committed first, delete_range removes it and bumps generation.
        let (_, gen_after_second_delete) = delete_range_at(dir.path(), DeleteRange::Everything, unix_now(), 0)?;
        assert_eq!(gen_after_second_delete, new_gen + 1);
        assert!(load_at(dir.path())?.is_empty());
        assert!(!save_at_gen(dir.path(), fresh_batch.iter(), Some(fresh_gen))?);
        assert!(load_at(dir.path())?.is_empty());
        Ok(())
    }
}
