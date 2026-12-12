//! Local and network lyrics with a bounded, language-aware provider chain.

use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    fs,
    io::Read,
    path::Path,
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};

use anyhow::{anyhow, Result};
use serde_json::Value;

use super::{parse_lrc, Lyrics, Tidal, Track};

const LRCLIB: &str = "https://lrclib.net/api";

/// Normalise text for loose lyrics comparison (lowercase alphanumerics across all scripts).
fn norm_text(s: &str) -> String {
    s.to_lowercase().chars().filter(|c| c.is_alphanumeric()).collect()
}

/// Strip noisy suffixes common on YouTube Music titles (`(Official Audio)`, `(feat. X)`,
/// `[Remastered 2011]`, `- Official Video`, `- Remaster`, etc.) so external lyrics
/// providers find the underlying studio song.
pub(crate) fn clean_title(title: &str) -> String {
    fn is_noise_tag(inner: &str) -> bool {
        let low = inner.trim().to_lowercase();
        if low.is_empty() {
            return false;
        }
        const PREFIXES: &[&str] = &[
            "feat.",
            "feat ",
            "ft.",
            "ft ",
            "featuring ",
            "with ",
            "prod.",
            "prod ",
            "official",
            "lyric",
            "audio",
            "music video",
            "video",
            "visualizer",
            "visualiser",
            "remaster",
            "explicit",
            "clean",
            "album version",
            "single version",
            "radio edit",
            "hd",
            "hq",
            "4k",
            "mv",
            "m/v",
            "pv",
        ];
        const CONTAINS: &[&str] = &[
            "official audio",
            "official video",
            "official music video",
            "official lyric",
            "lyric video",
            "lyrics video",
            "remastered",
            "remaster",
            "music video",
            "audio only",
        ];
        PREFIXES.iter().any(|p| low.starts_with(p)) || CONTAINS.iter().any(|c| low.contains(c))
    }

    let mut cur = title.trim().to_string();
    loop {
        let before = cur.clone();
        // Strip trailing (...) or [...] or （...） or 【...】 when it looks like noise.
        for (open, close) in [('(', ')'), ('[', ']'), ('（', '）'), ('【', '】')] {
            if cur.ends_with(close) {
                if let Some(idx) = cur.rfind(open) {
                    let inner = &cur[idx + open.len_utf8()..cur.len() - close.len_utf8()];
                    if idx > 0 && is_noise_tag(inner) {
                        cur = cur[..idx].trim().to_string();
                    }
                }
            }
        }
        // Strip trailing " - <noise>" or " – <noise>" (e.g. " - 2011 Remaster", " - Official Audio").
        for sep in [" - ", " – ", " — "] {
            if let Some(idx) = cur.rfind(sep) {
                let tail = &cur[idx + sep.len()..];
                if idx > 0 && is_noise_tag(tail) {
                    cur = cur[..idx].trim().to_string();
                }
            }
        }
        if cur == before || cur.is_empty() {
            break;
        }
    }
    if cur.is_empty() {
        title.trim().to_string()
    } else {
        cur
    }
}

pub(crate) fn titles_match(candidate: &str, track_title: &str) -> bool {
    let cand_raw = norm_text(candidate);
    if cand_raw.is_empty() {
        return false;
    }
    let want_raw = norm_text(track_title);
    let want_clean = norm_text(&clean_title(track_title));
    let cand_clean = norm_text(&clean_title(candidate));
    cand_raw == want_raw || (!want_clean.is_empty() && (cand_raw == want_clean || cand_clean == want_clean))
}

pub(crate) fn artists_match(candidate: &str, track_artists: &[super::ArtistRef]) -> bool {
    let wants: Vec<String> = track_artists.iter().map(|a| norm_text(&a.name)).filter(|s| !s.is_empty()).collect();
    if wants.is_empty() {
        return true;
    }
    let cand = norm_text(candidate);
    if cand.is_empty() {
        return false;
    }
    wants.iter().any(|w| cand == *w || (w.len() >= 3 && cand.contains(w.as_str())) || (cand.len() >= 3 && w.contains(cand.as_str())))
}

pub(crate) fn duration_diff_ok(candidate_secs: f64, track_duration: u32, max_diff: f64) -> bool {
    if track_duration == 0 {
        candidate_secs > 10.0
    } else {
        (candidate_secs - track_duration as f64).abs() <= max_diff
    }
}

fn from_lrclib(v: &Value) -> Option<Lyrics> {
    let synced = v.get("syncedLyrics").and_then(Value::as_str).map(parse_lrc).unwrap_or_default();
    let text = v.get("plainLyrics").and_then(Value::as_str).unwrap_or("").to_string();
    (!synced.is_empty() || !text.is_empty()).then(|| Lyrics { text, synced, provider: "LRCLIB".into(), roman: Vec::new() })
}

fn pick_lrclib(items: &[Value], track: &Track) -> Option<Lyrics> {
    let has_synced = |v: &&Value| v.get("syncedLyrics").and_then(Value::as_str).is_some_and(|s| !s.is_empty());
    let matches_at = |v: &Value, max_diff: f64| {
        let d = v.get("duration").and_then(Value::as_f64).unwrap_or(0.0);
        let title = v.get("trackName").and_then(Value::as_str).unwrap_or("");
        let artist = v.get("artistName").and_then(Value::as_str).unwrap_or("");
        duration_diff_ok(d, track.duration, max_diff) && titles_match(title, &track.title) && artists_match(artist, &track.artists)
    };
    // Prefer strict duration match (±3 s) first, then a looser ±8 s fallback for YT intro/outro variance.
    for max_diff in [3.0_f64, 8.0_f64] {
        if let Some(l) = items
            .iter()
            .filter(|v| matches_at(v, max_diff))
            .find(has_synced)
            .or_else(|| items.iter().find(|v| matches_at(v, max_diff)))
            .and_then(from_lrclib)
        {
            return Some(l);
        }
        if track.duration == 0 {
            break;
        }
    }
    None
}

fn lrclib(t: &Tidal, track: &Track, deadline: Instant) -> Result<Lyrics> {
    let http = t.http();
    let cleaned = clean_title(&track.title);
    let artist = track.artists.first().map(|a| a.name.clone()).unwrap_or_default();
    let album = track.album.as_ref().map(|a| a.title.clone()).unwrap_or_default();
    let mut plain = None;
    // Exact match by title, artist, album and duration (only when duration & artist are known).
    if track.duration > 0 && !artist.is_empty() {
        for q_title in if cleaned != track.title { vec![track.title.as_str(), cleaned.as_str()] } else { vec![track.title.as_str()] } {
            let exact = http
                .get(format!("{LRCLIB}/get"))
                .timeout(remaining(deadline)?)
                .query(&[
                    ("track_name", q_title),
                    ("artist_name", artist.as_str()),
                    ("album_name", album.as_str()),
                    ("duration", &track.duration.to_string()),
                ])
                .send();
            if let Ok(resp) = exact {
                if resp.status().is_success() {
                    if let Some(l) = resp.json::<Value>().ok().as_ref().and_then(from_lrclib) {
                        if !l.synced.is_empty() {
                            log::debug!("lyrics: LRCLIB /get hit (synced) query=('{q_title}', '{artist}', dur={})", track.duration);
                            return Ok(l);
                        }
                        plain.get_or_insert(l);
                    }
                }
            }
        }
    }
    // Looser search; prefer synced results with a close duration.
    let search = (|| -> Result<Lyrics> {
        let mut queries: Vec<Vec<(&str, String)>> = vec![vec![("track_name", cleaned.clone()), ("artist_name", artist.clone())]];
        if cleaned != track.title {
            queries.push(vec![("track_name", track.title.clone()), ("artist_name", artist.clone())]);
        }
        if !artist.is_empty() {
            queries.push(vec![("q", format!("{cleaned} {artist}"))]);
        }
        for q in queries {
            let resp = http.get(format!("{LRCLIB}/search")).timeout(remaining(deadline)?).query(&q).send();
            let Ok(resp) = resp else { continue };
            let Ok(resp) = resp.error_for_status() else { continue };
            let Ok(list) = resp.json::<Value>() else { continue };
            let items = list.as_array().cloned().unwrap_or_default();
            if let Some(l) = pick_lrclib(&items, track) {
                log::debug!("lyrics: LRCLIB /search hit (synced={}) query={q:?}", l.synced.len());
                if !l.synced.is_empty() {
                    return Ok(l);
                }
                plain.get_or_insert(l);
            }
        }
        Err(anyhow!(crate::i18n::t("lyrics.lrclib_unavailable")))
    })();
    match search {
        Ok(l) if !l.synced.is_empty() => Ok(l),
        other => plain.map(Ok).unwrap_or(other),
    }
}

fn netease(t: &Tidal, track: &Track, deadline: Instant) -> Result<Lyrics> {
    let http = t.http();
    let cleaned = clean_title(&track.title);
    let artist = track.artists.first().map(|a| a.name.clone()).unwrap_or_default();
    let query = format!("{cleaned} {artist}");
    let search: Value = http
        .get("https://music.163.com/api/search/get")
        .timeout(remaining(deadline)?)
        .header("Referer", "https://music.163.com")
        .query(&[("s", query.as_str()), ("type", "1"), ("limit", "10"), ("offset", "0")])
        .send()?
        .json()?;
    let songs = search.get("result").and_then(|r| r.get("songs")).and_then(Value::as_array).cloned().unwrap_or_default();
    let matches_song = |s: &Value, max_diff: f64| {
        let d = s.get("duration").and_then(Value::as_f64).unwrap_or(0.0) / 1000.0;
        let name = s.get("name").and_then(Value::as_str).unwrap_or("");
        let artist_ok = track.artists.is_empty()
            || s.get("artists").and_then(Value::as_array).is_some_and(|artists| {
                artists.iter().any(|a| artists_match(a.get("name").and_then(Value::as_str).unwrap_or(""), &track.artists))
            });
        duration_diff_ok(d, track.duration, max_diff) && titles_match(name, &track.title) && artist_ok
    };
    let song = songs
        .iter()
        .find(|s| matches_song(s, 3.0))
        .or_else(|| if track.duration > 0 { songs.iter().find(|s| matches_song(s, 8.0)) } else { None })
        .ok_or_else(|| anyhow!(crate::i18n::t("lyrics.netease_no_match")))?;
    let id = song.get("id").and_then(Value::as_u64).ok_or_else(|| anyhow!(crate::i18n::t("lyrics.netease_no_id")))?;
    let lyr: Value = http
        .get("https://music.163.com/api/song/lyric")
        .timeout(remaining(deadline)?)
        .header("Referer", "https://music.163.com")
        .query(&[("id", id.to_string().as_str()), ("lv", "1"), ("kv", "1"), ("tv", "-1")])
        .send()?
        .json()?;
    let lrc = lyr.get("lrc").and_then(|l| l.get("lyric")).and_then(Value::as_str).unwrap_or("");
    // Drop the credit lines NetEase puts first ("作词 : …", "Composer : …").
    let credit = |line: &str| {
        let l = line.split(']').next_back().unwrap_or("").trim();
        ["作词", "作曲", "编曲", "制作", "混音", "母带", "Lyricist", "Composer", "Arranger", "Producer"]
            .iter()
            .any(|k| l.starts_with(k) && (l.contains(':') || l.contains('：')))
    };
    let cleaned_lrc: String = lrc.lines().filter(|l| !credit(l)).collect::<Vec<_>>().join("\n");
    let synced = parse_lrc(&cleaned_lrc);
    if synced.is_empty() {
        return Err(anyhow!(crate::i18n::t("lyrics.netease_no_synced")));
    }
    log::debug!("lyrics: NetEase hit (synced={}) query='{query}'", synced.len());
    let text = synced.iter().map(|(_, l)| l.as_str()).collect::<Vec<_>>().join("\n");
    Ok(Lyrics { text, synced, provider: "NetEase".into(), roman: Vec::new() })
}

fn lyrics_ovh(t: &Tidal, track: &Track, deadline: Instant) -> Result<Lyrics> {
    let cleaned = clean_title(&track.title);
    let artist = track.artists.first().map(|a| a.name.clone()).unwrap_or_default();
    let mut url = reqwest::Url::parse("https://api.lyrics.ovh/v1/")?;
    url.path_segments_mut().map_err(|_| anyhow!(crate::i18n::t("lyrics.ovh_unavailable")))?.pop_if_empty().push(&artist).push(&cleaned);
    let v: Value = t.http().get(url).timeout(remaining(deadline)?).send()?.json()?;
    let text = v.get("lyrics").and_then(Value::as_str).unwrap_or("").trim().to_string();
    if text.is_empty() {
        return Err(anyhow!(crate::i18n::t("lyrics.ovh_unavailable")));
    }
    log::debug!("lyrics: lyrics.ovh hit query=('{cleaned}', '{artist}')");
    Ok(Lyrics { text, synced: Vec::new(), provider: "lyrics.ovh".into(), roman: Vec::new() })
}

const BUDGET: Duration = Duration::from_secs(8);
const MISS_TTL: u64 = 15 * 60;
const MAX_MISSES: usize = 2048;

fn remaining(deadline: Instant) -> Result<Duration> {
    deadline
        .checked_duration_since(Instant::now())
        .and_then(|d| d.checked_sub(Duration::from_millis(100)))
        .filter(|d| !d.is_zero())
        .ok_or_else(|| anyhow!(crate::i18n::t("lyrics.provider_timeout")))
}

fn from_text(text: String, provider: &str) -> Result<Lyrics> {
    let text = text.trim_start_matches('\u{feff}').trim().to_string();
    anyhow::ensure!(!text.is_empty(), crate::i18n::t("no_provider_has_lyrics_for_this_track"));
    let synced = parse_lrc(&text);
    let text = if synced.is_empty() { text } else { synced.iter().map(|(_, line)| line.as_str()).collect::<Vec<_>>().join("\n") };
    Ok(Lyrics { text, synced, provider: provider.into(), roman: Vec::new() })
}

fn sidecar(path: &Path) -> Result<Lyrics> {
    let mut data = Vec::new();
    fs::File::open(path.with_extension("lrc"))?.take(1024 * 1024 + 1).read_to_end(&mut data)?;
    anyhow::ensure!(data.len() <= 1024 * 1024, crate::i18n::t("lyrics.local_too_large"));
    let text = if data.starts_with(&[0xff, 0xfe]) || data.starts_with(&[0xfe, 0xff]) {
        let little = data[0] == 0xff;
        let words: Vec<_> = data[2..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| if little { u16::from_le_bytes([b[0], b[1]]) } else { u16::from_be_bytes([b[0], b[1]]) })
            .collect();
        String::from_utf16(&words)?
    } else {
        String::from_utf8(data)?
    };
    from_text(text, crate::i18n::t("lyrics.sidecar"))
}

fn embedded(path: &Path) -> Result<Lyrics> {
    use lofty::{file::TaggedFileExt, tag::ItemKey};
    let file =
        lofty::probe::Probe::open(path)?.options(lofty::config::ParseOptions::new().read_properties(false).read_cover_art(false)).read()?;
    let mut plain = None;
    for tag in file.tags() {
        for key in [ItemKey::Lyrics, ItemKey::UnsyncLyrics] {
            for text in tag.get_strings(key) {
                if let Ok(l) = from_text(text.to_string(), crate::i18n::t("lyrics.embedded")) {
                    if !l.synced.is_empty() {
                        return Ok(l);
                    }
                    if plain.is_none() {
                        plain = Some(l);
                    }
                }
            }
        }
    }
    plain.ok_or_else(|| anyhow!(crate::i18n::t("no_provider_has_lyrics_for_this_track")))
}

fn cjk(track: &Track) -> bool {
    // There is no language field in service metadata. Script is a heuristic,
    // never the user's interface language. Ambiguous Latin titles use LRCLIB.
    track.title.chars().chain(track.artist_names().chars()).any(|c| {
        matches!(c as u32,
        0x3040..=0x30ff | 0x3400..=0x9fff | 0xac00..=0xd7af | 0x20000..=0x3134f)
    })
}

fn miss_key(track: &Track, external: bool) -> String {
    let mut hash = Sha256::new();
    hash.update(format!(
        "{}|{}|{}|{}|{}|{}",
        track.id,
        track.title,
        track.artist_names(),
        track.album.as_ref().map(|a| a.title.as_str()).unwrap_or(""),
        track.duration,
        external
    ));
    if let Some(path) = &track.local_path {
        for path in [path.clone(), path.with_extension("lrc")] {
            hash.update(path.to_string_lossy().as_bytes());
            if let Ok(meta) = fs::metadata(path) {
                hash.update(format!("{}|{:?}", meta.len(), meta.modified().ok()));
            }
        }
    }
    format!("{:x}", hash.finalize())
}

fn misses() -> &'static Mutex<HashMap<String, u64>> {
    static CACHE: OnceLock<Mutex<HashMap<String, u64>>> = OnceLock::new();
    CACHE.get_or_init(|| {
        Mutex::new(
            fs::read(crate::config::config_dir().join("lyrics-missing.json"))
                .ok()
                .and_then(|d| serde_json::from_slice(&d).ok())
                .unwrap_or_default(),
        )
    })
}

fn remember_missing(key: String) {
    let mut cache = misses().lock().unwrap_or_else(|e| e.into_inner());
    let now = super::now();
    cache.retain(|_, at| now.saturating_sub(*at) < MISS_TTL);
    if cache.len() >= MAX_MISSES {
        if let Some(oldest) = cache.iter().min_by_key(|(_, at)| *at).map(|(k, _)| k.clone()) {
            cache.remove(&oldest);
        }
    }
    cache.insert(key, now);
    persist_misses(&cache);
}

fn persist_misses(cache: &HashMap<String, u64>) {
    if let Ok(json) = serde_json::to_vec(cache) {
        let dir = crate::config::config_dir();
        let result = (|| -> Result<()> {
            use std::io::Write;
            fs::create_dir_all(&dir)?;
            let mut temp = tempfile::NamedTempFile::new_in(&dir)?;
            temp.write_all(&json)?;
            temp.as_file().sync_all()?;
            temp.persist(dir.join("lyrics-missing.json")).map_err(|e| e.error)?;
            Ok(())
        })();
        if let Err(e) = result {
            log::debug!("lyrics miss cache: {e:#}");
        }
    }
}

pub fn forget_missing(track: &Track) {
    let mut cache = misses().lock().unwrap_or_else(|e| e.into_inner());
    cache.remove(&miss_key(track, true));
    cache.remove(&miss_key(track, false));
    persist_misses(&cache);
}

// Bound abandoned local reads if an unavailable network drive stalls the OS.
static LOCAL_READS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
struct LocalRead;
impl Drop for LocalRead {
    fn drop(&mut self) {
        LOCAL_READS.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Provider {
    Embedded,
    Sidecar,
    Lrclib,
    Service,
    Netease,
    Ovh,
}

pub(crate) fn provider_chain(track: &Track, external: bool) -> Vec<Provider> {
    use Provider::*;
    let mut providers = Vec::new();
    if track.local_path.is_some() {
        providers.extend([Embedded, Sidecar]);
    }
    if external {
        if cjk(track) {
            providers.extend([Netease, Lrclib]);
        } else {
            providers.push(Lrclib);
        }
    }
    if track.is_tidal() {
        providers.push(Service);
    }
    if external {
        if !cjk(track) {
            providers.push(Netease);
        }
        providers.push(Ovh);
    }
    providers
}

impl Tidal {
    pub fn lyrics_any(&self, track: &Track) -> Result<Lyrics> {
        let external = self.settings.lock().external_lyrics;
        let key = miss_key(track, external);
        let missing = track.duration > 0
            && misses().lock().unwrap_or_else(|e| e.into_inner()).get(&key).is_some_and(|at| super::now().saturating_sub(*at) < MISS_TTL);
        if missing {
            return Err(anyhow!(crate::i18n::t("no_provider_has_lyrics_for_this_track")));
        }
        let mut l = match self.lyrics_best(track, external) {
            Ok(l) => l,
            Err(e) => {
                // Never poison the miss cache while duration is still 0 (row lacked duration before player loaded).
                if track.duration > 0 && self.settings.lock().external_lyrics == external {
                    remember_missing(key);
                }
                return Err(e);
            }
        };
        let lines: Vec<String> = if l.synced.is_empty() {
            l.text.lines().map(str::to_owned).collect()
        } else {
            l.synced.iter().map(|(_, t)| t.clone()).collect()
        };
        l.roman = crate::romanize::lines(&lines).unwrap_or_default();
        Ok(l)
    }

    fn lyrics_best(&self, track: &Track, external: bool) -> Result<Lyrics> {
        use Provider::*;
        let providers = provider_chain(track, external);
        let mut plain = None;
        for provider in providers {
            if matches!(provider, Lrclib | Netease | Ovh) && !self.settings.lock().external_lyrics {
                continue;
            }
            let permit = if matches!(provider, Embedded | Sidecar) {
                let count = LOCAL_READS.load(std::sync::atomic::Ordering::Acquire);
                if count >= 2
                    || LOCAL_READS
                        .compare_exchange(count, count + 1, std::sync::atomic::Ordering::AcqRel, std::sync::atomic::Ordering::Acquire)
                        .is_err()
                {
                    continue;
                }
                Some(LocalRead)
            } else {
                None
            };
            let client = self.clone();
            let track = track.clone();
            let deadline = Instant::now() + BUDGET;
            let (tx, rx) = std::sync::mpsc::sync_channel(1);
            // The caller also has an 8 s budget for local I/O. Network requests
            // share the provider's deadline, including search + lyric retrieval.
            let spawn = std::thread::Builder::new().name("lyrics-provider".into()).spawn(move || {
                let _permit = permit;
                let result = match provider {
                    Embedded => embedded(track.local_path.as_deref().unwrap()),
                    Sidecar => sidecar(track.local_path.as_deref().unwrap()),
                    Lrclib => lrclib(&client, &track, deadline),
                    Service => client.lyrics(track.id).map(|mut l| {
                        l.provider = if l.provider.is_empty() { "TIDAL".into() } else { format!("TIDAL ? {}", l.provider) };
                        l
                    }),
                    Netease => netease(&client, &track, deadline),
                    Ovh => lyrics_ovh(&client, &track, deadline),
                };
                let _ = tx.send(result);
            });
            if let Err(e) = spawn {
                log::debug!("lyrics worker: {e}");
                continue;
            }
            match rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                Ok(Ok(l)) if !l.synced.is_empty() => return Ok(l),
                Ok(Ok(l)) if plain.is_none() && !l.text.trim().is_empty() => plain = Some(l),
                Ok(Err(e)) => log::debug!("lyrics: {e:#}"),
                Err(e) => log::debug!("lyrics provider deadline: {e}"),
                _ => {}
            }
        }
        plain.ok_or_else(|| anyhow!(crate::i18n::t("no_provider_has_lyrics_for_this_track")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tidal::{yt_hash_id, ArtistRef, Source};

    #[test]
    fn clean_title_strips_yt_suffixes_but_preserves_real_subtitles() {
        assert_eq!(clean_title("Instant Crush (feat. Julian Casablancas)"), "Instant Crush");
        assert_eq!(clean_title("Bohemian Rhapsody - Remastered 2011"), "Bohemian Rhapsody");
        assert_eq!(clean_title("DISCO FLIGHT (Official Audio)"), "DISCO FLIGHT");
        assert_eq!(clean_title("Song Name (feat. Someone) [Official Music Video]"), "Song Name");
        assert_eq!(
            clean_title("Keep Yourself Alive (Live At The Rainbow, London / March 1974)"),
            "Keep Yourself Alive (Live At The Rainbow, London / March 1974)"
        );
    }

    #[test]
    fn matching_handles_cleaned_titles_multi_artists_and_zero_duration() {
        let artists =
            vec![ArtistRef::yt(Some("UC1".into()), "Daft Punk".into()), ArtistRef::yt(Some("UC2".into()), "Julian Casablancas".into())];
        assert!(titles_match("Instant Crush", "Instant Crush (feat. Julian Casablancas)"));
        assert!(titles_match("Bohemian Rhapsody", "Bohemian Rhapsody - 2011 Remaster"));
        assert!(artists_match("Daft Punk", &artists));
        assert!(artists_match("Daft Punk feat. Julian Casablancas", &artists));
        assert!(!artists_match("Sweet Little Band", &artists));
        assert!(duration_diff_ok(270.0, 0, 3.0), "missing duration (0 s) must allow real track lengths");
        assert!(!duration_diff_ok(5.0, 0, 3.0), "tiny stub durations rejected when track duration unknown");
        assert!(duration_diff_ok(275.0, 270, 8.0));
        assert!(!duration_diff_ok(285.0, 270, 8.0));
    }

    #[test]
    fn provider_chain_skips_tidal_service_for_yt_and_local_tracks() {
        let yt = Track {
            id: yt_hash_id("abc"),
            title: "DISCO FLIGHT".into(),
            source: Source::YtMusic,
            source_id: Some("abc".into()),
            ..Default::default()
        };
        let chain = provider_chain(&yt, true);
        assert!(!chain.contains(&Provider::Service), "YT tracks must never hit TIDAL Service lyrics");
        assert!(chain.contains(&Provider::Lrclib));
        assert!(chain.contains(&Provider::Netease));

        let tidal = Track { id: 12345, title: "DISCO FLIGHT".into(), source: Source::Tidal, ..Default::default() };
        assert!(provider_chain(&tidal, true).contains(&Provider::Service));
    }
}
