//! Per-account DPAPI-encrypted stale-while-revalidate disk cache for YouTube Music
//! pages (albums, artists, playlists) and library snapshots.
//!
//! Entries live under `config::cache_dir().join("ytm-cache")`. Account-scoped
//! payloads are encrypted with Windows DPAPI (`crate::secure::protect`) so
//! private library/account data is never stored in plaintext on disk.

use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{de::DeserializeOwned, Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Entries newer than this are served directly without a background refresh.
pub const FRESH_TTL: Duration = Duration::from_secs(5 * 60);
/// Entries between `FRESH_TTL` and `MAX_STALE_TTL` are served immediately while
/// a background refresh updates the cache and UI (stale-while-revalidate).
pub const MAX_STALE_TTL: Duration = Duration::from_secs(24 * 60 * 60);
/// Maximum number of cached files retained under `ytm-cache/`.
const MAX_CACHE_FILES: usize = 200;

/// Result of looking up an entry in the disk cache.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CacheHit<T> {
    Fresh(T),
    Stale(T),
    Miss,
}

impl<T> CacheHit<T> {
    pub fn into_value(self) -> Option<T> {
        match self {
            Self::Fresh(v) | Self::Stale(v) => Some(v),
            Self::Miss => None,
        }
    }

    pub fn needs_refresh(&self) -> bool {
        !matches!(self, Self::Fresh(_))
    }
}

#[derive(Serialize, Deserialize)]
struct Envelope<T> {
    saved_at: u64,
    data: T,
}

fn cache_dir() -> PathBuf {
    crate::config::cache_dir().join("ytm-cache")
}

fn now_unix() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn entry_path_in(dir: &std::path::Path, scope: &str, kind: &str, id: &str) -> PathBuf {
    let mut hasher = Sha256::new();
    hasher.update(scope.as_bytes());
    hasher.update(b"|");
    hasher.update(kind.as_bytes());
    hasher.update(b"|");
    hasher.update(id.as_bytes());
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(32);
    for b in &digest[..16] {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{b:02x}");
    }
    dir.join(format!("{kind}-{hex}.bin"))
}

/// Magic header distinguishing DPAPI-protected blobs from plain JSON fallback.
const MAGIC_DPAPI: &[u8; 4] = b"AYD1";
const MAGIC_PLAIN: &[u8; 4] = b"AYP1";

/// Read a cached item for `(scope, kind, id)` with stale-while-revalidate status.
pub fn get<T: DeserializeOwned>(scope: &str, kind: &str, id: &str) -> CacheHit<T> {
    get_in(&cache_dir(), scope, kind, id)
}

fn get_in<T: DeserializeOwned>(dir: &std::path::Path, scope: &str, kind: &str, id: &str) -> CacheHit<T> {
    let path = entry_path_in(dir, scope, kind, id);
    let Ok(raw) = std::fs::read(&path) else {
        return CacheHit::Miss;
    };
    if raw.len() < 5 {
        return CacheHit::Miss;
    }
    let payload = match &raw[..4] {
        b if b == MAGIC_DPAPI => match crate::secure::unprotect(&raw[4..]) {
            Some(plain) => plain,
            None => return CacheHit::Miss,
        },
        b if b == MAGIC_PLAIN => raw[4..].to_vec(),
        _ => return CacheHit::Miss,
    };
    let Ok(env) = serde_json::from_slice::<Envelope<T>>(&payload) else {
        return CacheHit::Miss;
    };
    let age = now_unix().saturating_sub(env.saved_at);
    if age <= FRESH_TTL.as_secs() {
        CacheHit::Fresh(env.data)
    } else if age <= MAX_STALE_TTL.as_secs() {
        CacheHit::Stale(env.data)
    } else {
        CacheHit::Miss
    }
}

/// Persist an item under `(scope, kind, id)`. Encrypts with DPAPI when `encrypt`
/// is true (account-scoped data) and protection is available on the platform.
pub fn put<T: Serialize>(scope: &str, kind: &str, id: &str, data: &T, encrypt: bool) {
    put_in(&cache_dir(), scope, kind, id, data, encrypt);
}

fn put_in<T: Serialize>(dir: &std::path::Path, scope: &str, kind: &str, id: &str, data: &T, encrypt: bool) {
    let env = Envelope { saved_at: now_unix(), data };
    let Ok(json) = serde_json::to_vec(&env) else {
        return;
    };
    let mut out = Vec::with_capacity(json.len() + 64);
    if encrypt {
        if let Some(protected) = crate::secure::protect(&json) {
            out.extend_from_slice(MAGIC_DPAPI);
            out.extend_from_slice(&protected);
        } else {
            out.extend_from_slice(MAGIC_PLAIN);
            out.extend_from_slice(&json);
        }
    } else {
        out.extend_from_slice(MAGIC_PLAIN);
        out.extend_from_slice(&json);
    }
    let path = entry_path_in(dir, scope, kind, id);
    if let Err(e) = crate::storage::atomic_write(&path, &out) {
        log::debug!("ytmusic cache write failed for {kind}/{id}: {e}");
        return;
    }
    prune_if_needed_in(dir);
}

/// Remove one cached entry (e.g. invalidate `"library"/"all"` or `"playlist"/uuid` after a mutation).
pub fn invalidate(scope: &str, kind: &str, id: &str) {
    invalidate_in(&cache_dir(), scope, kind, id);
}

fn invalidate_in(dir: &std::path::Path, scope: &str, kind: &str, id: &str) {
    let path = entry_path_in(dir, scope, kind, id);
    if path.exists() {
        let _ = std::fs::remove_file(path);
    }
}

/// Remove all cached YouTube Music pages and library snapshots (called on sign-out / clear data).
pub fn clear() {
    clear_in(&cache_dir());
}

fn clear_in(dir: &std::path::Path) {
    if dir.exists() {
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// Derive a stable per-account cache scope key from settings.
/// Pass an immutable account/session key (`Settings::ytmusic_account_key`), never a mutable display name.
pub fn scope_key(signed_in: bool, account_key: Option<&str>) -> String {
    if !signed_in {
        return "anon".to_string();
    }
    match account_key.map(str::trim).filter(|s| !s.is_empty()) {
        Some(acc) => format!("acct:{acc}"),
        None => "signed".to_string(),
    }
}

/// Resolve the stable per-account cache key from an optional canonical handle/email
/// and the previously stored key. Display names are intentionally ignored so renaming
/// an account never invalidates or orphans its cache, while switching to a different
/// handle yields a distinct key.
pub fn stable_account_key(handle: Option<&str>, existing_key: Option<&str>) -> String {
    if let Some(h) = handle.map(str::trim).filter(|s| !s.is_empty()) {
        return format!("handle:{}", h.to_ascii_lowercase());
    }
    if let Some(k) = existing_key.map(str::trim).filter(|s| !s.is_empty()) {
        return k.to_string();
    }
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    let mut hasher = Sha256::new();
    hasher.update(nanos.to_le_bytes());
    hasher.update(std::process::id().to_le_bytes());
    hasher.update(seq.to_le_bytes());
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(16);
    for b in &digest[..8] {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{b:02x}");
    }
    format!("session:{hex}")
}

/// Returns `true` when upgrading from `old_key` to `new_key` is a same-session
/// bootstrap migration (from unset or temporary `session:...`) rather than a switch
/// between two distinct accounts (`handle:@a` -> `handle:@b`).
pub fn can_migrate_key(old_key: Option<&str>, new_key: &str) -> bool {
    match old_key.map(str::trim).filter(|s| !s.is_empty()) {
        None => true,
        Some(old) if old == new_key => false,
        Some(old) => old.starts_with("session:") && new_key.starts_with("handle:"),
    }
}

/// Move a single cached entry from `old_scope` to `new_scope` if `new_scope` does not
/// already have it. Used only for same-session scope bootstrap; never across accounts.
pub fn migrate_entry(old_scope: &str, new_scope: &str, kind: &str, id: &str) {
    migrate_entry_in(&cache_dir(), old_scope, new_scope, kind, id);
}

fn migrate_entry_in(dir: &std::path::Path, old_scope: &str, new_scope: &str, kind: &str, id: &str) {
    if old_scope == new_scope {
        return;
    }
    let src = entry_path_in(dir, old_scope, kind, id);
    let dst = entry_path_in(dir, new_scope, kind, id);
    if !dst.exists() && src.exists() {
        if let Err(e) = std::fs::rename(&src, &dst) {
            if let Ok(bytes) = std::fs::read(&src) {
                let _ = crate::storage::atomic_write(&dst, &bytes);
                let _ = std::fs::remove_file(&src);
            } else {
                log::debug!("ytmusic cache migrate failed for {kind}/{id}: {e}");
            }
        }
    }
}

fn prune_if_needed_in(dir: &std::path::Path) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut files: Vec<(PathBuf, SystemTime)> = rd
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            if !p.is_file() {
                return None;
            }
            let modified = e.metadata().ok()?.modified().ok().unwrap_or(UNIX_EPOCH);
            Some((p, modified))
        })
        .collect();
    if files.len() <= MAX_CACHE_FILES {
        return;
    }
    files.sort_by_key(|(_, m)| *m);
    let drop_n = files.len().saturating_sub(MAX_CACHE_FILES);
    for (p, _) in files.into_iter().take(drop_n) {
        let _ = std::fs::remove_file(p);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cache_round_trip_encrypts_and_isolates_accounts() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();

        put_in(dir, "acct:alice", "album", "MPREb_123", &("Album A".to_string(), 9u32), true);
        // Same album under another account scope must not leak Alice's encrypted entry.
        assert_eq!(get_in::<(String, u32)>(dir, "acct:bob", "album", "MPREb_123"), CacheHit::Miss);
        assert_eq!(get_in::<(String, u32)>(dir, "acct:alice", "album", "MPREb_123"), CacheHit::Fresh(("Album A".to_string(), 9)));

        // On Windows, verify DPAPI header is used for encrypted entries (not plaintext JSON).
        #[cfg(windows)]
        {
            let raw = std::fs::read(entry_path_in(dir, "acct:alice", "album", "MPREb_123")).unwrap();
            assert_eq!(&raw[..4], MAGIC_DPAPI);
            assert!(!raw.windows(7).any(|w| w == b"Album A"), "DPAPI blob must not contain plaintext title");
        }

        invalidate_in(dir, "acct:alice", "album", "MPREb_123");
        assert_eq!(get_in::<(String, u32)>(dir, "acct:alice", "album", "MPREb_123"), CacheHit::Miss);

        clear_in(dir);
        assert_eq!(get_in::<(String, u32)>(dir, "acct:alice", "album", "MPREb_123"), CacheHit::Miss);
    }

    #[test]
    fn display_name_change_preserves_cache_while_distinct_accounts_stay_isolated() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();

        // 1. Account with a handle: display name changes ("Alice" -> "Alice M.") do not change the key.
        let key_before = stable_account_key(Some("@Alice"), None);
        let key_after = stable_account_key(Some("@alice"), Some(&key_before));
        assert_eq!(key_before, key_after);
        let scope_alice = scope_key(true, Some(&key_before));
        put_in(dir, &scope_alice, "library", "all", &vec!["Liked music".to_string()], true);
        assert_eq!(
            get_in::<Vec<String>>(dir, &scope_key(true, Some(&key_after)), "library", "all"),
            CacheHit::Fresh(vec!["Liked music".to_string()])
        );

        // 2. Account without a handle: keeps its session key across display name changes.
        let sess_key = stable_account_key(None, None);
        assert!(sess_key.starts_with("session:"));
        let sess_after = stable_account_key(None, Some(&sess_key));
        assert_eq!(sess_key, sess_after);
        let scope_sess = scope_key(true, Some(&sess_key));
        put_in(dir, &scope_sess, "library", "all", &vec!["My Mix".to_string()], true);
        assert_eq!(
            get_in::<Vec<String>>(dir, &scope_key(true, Some(&sess_after)), "library", "all"),
            CacheHit::Fresh(vec!["My Mix".to_string()])
        );

        // 3. First-time upgrade from legacy "signed" migrates cleanly into the new stable key.
        put_in(dir, "signed", "library", "all", &vec!["Legacy PL".to_string()], true);
        let key_carol = stable_account_key(Some("@carol"), None);
        assert!(can_migrate_key(None, &key_carol));
        let scope_carol = scope_key(true, Some(&key_carol));
        migrate_entry_in(dir, "signed", &scope_carol, "library", "all");
        assert_eq!(get_in::<Vec<String>>(dir, &scope_carol, "library", "all"), CacheHit::Fresh(vec!["Legacy PL".to_string()]));

        // 4. Switching to a different account (@bob) produces a different key, blocks migration, and never shares Alice's cache.
        let key_bob = stable_account_key(Some("@bob"), Some(&key_before));
        assert_ne!(key_bob, key_before);
        assert!(!can_migrate_key(Some(&key_before), &key_bob));
        let scope_bob = scope_key(true, Some(&key_bob));
        assert_eq!(get_in::<Vec<String>>(dir, &scope_bob, "library", "all"), CacheHit::Miss);

        // 5. Two separate sign-ins without handles get distinct session keys and never share cache.
        let sess_two = stable_account_key(None, None);
        assert_ne!(sess_key, sess_two);
        assert_eq!(get_in::<Vec<String>>(dir, &scope_key(true, Some(&sess_two)), "library", "all"), CacheHit::Miss);
    }
}
