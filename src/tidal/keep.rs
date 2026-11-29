//! The web (PKCE) sign-in is the one TIDAL serves FLAC and hi-res to. Inside
//! `settings.json` it could be lost: a stale copy of the settings saved over it
//! (on 2026-11-28 a second, virtualised profile held it while the real one
//! still had the TV session, which only gets AAC), a damaged file, or a TV
//! (device-code) sign-in replacing it.
//!
//! So the web session is also kept in a file of its own, encrypted like the
//! tokens in the settings (DPAPI), and written only when TIDAL hands out new
//! tokens for it. When the settings hold no session, the TV session of the
//! same account, or an older web session, the kept one is put back. Only an
//! explicit sign-out forgets it. To keep TIDAL from expiring an idle session,
//! [`super::Tidal::keep_alive`] refreshes it at least once a day.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::{PKCE_CLIENT_ID, PKCE_CLIENT_SECRET};
use crate::config::Settings;

const FILE: &str = "lossless-session.bin";

/// How often an idle web session is refreshed.
pub const KEEP_ALIVE: u64 = 24 * 60 * 60;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Kept {
    pub access_token: Option<String>,
    pub refresh_token: String,
    pub expires_at: u64,
    pub user_id: Option<u64>,
    pub country_code: String,
    pub username: Option<String>,
    /// When TIDAL last handed out tokens for it (unix seconds).
    pub saved_at: u64,
}

fn path(dir: &Path) -> PathBuf {
    dir.join(FILE)
}

/// Whether `s` holds a web session.
pub fn is_web(s: &Settings) -> bool {
    s.client_id == PKCE_CLIENT_ID && s.refresh_token.is_some()
}

/// Keeps the web session `s` holds (nothing for any other session).
pub fn save_at(dir: &Path, s: &Settings, now: u64) {
    let Some(refresh_token) = s.refresh_token.clone().filter(|_| is_web(s)) else { return };
    let kept = Kept {
        access_token: s.access_token.clone(),
        refresh_token,
        expires_at: s.expires_at,
        user_id: s.user_id,
        country_code: s.country_code.clone(),
        username: s.username.clone(),
        saved_at: now,
    };
    let Some(blob) = serde_json::to_vec(&kept).ok().and_then(|b| crate::secure::protect(&b)) else {
        // No protection on this platform: the settings alone hold it, as before.
        return;
    };
    if let Err(error) = crate::storage::atomic_write(&path(dir), &blob) {
        log::warn!("could not keep the lossless session: {error}");
    }
}

pub fn load_at(dir: &Path) -> Option<Kept> {
    let blob = std::fs::read(path(dir)).ok()?;
    let plain = crate::secure::unprotect(&blob)?;
    serde_json::from_slice(&plain).ok()
}

/// An explicit sign-out: the web session goes too.
pub fn forget_at(dir: &Path) {
    let _ = std::fs::remove_file(path(dir));
}

/// Whether the kept web session should replace the session `s` holds.
pub fn should_restore(s: &Settings, kept: &Kept) -> bool {
    if s.refresh_token.is_none() {
        // Settings lost or damaged (an explicit sign-out also forgets the kept file).
        return true;
    }
    if let (Some(now), Some(then)) = (s.user_id, kept.user_id) {
        if now != then {
            // Another account was signed in on purpose.
            return false;
        }
    }
    if s.client_id != PKCE_CLIENT_ID {
        // The TV session of the same account: it only gets AAC.
        return true;
    }
    // Two web sessions: the one TIDAL refreshed last.
    s.refresh_token.as_deref() != Some(kept.refresh_token.as_str()) && kept.expires_at > s.expires_at
}

pub fn restore_into(s: &mut Settings, kept: &Kept) {
    s.client_id = PKCE_CLIENT_ID.into();
    s.client_secret = PKCE_CLIENT_SECRET.into();
    s.access_token = kept.access_token.clone();
    s.refresh_token = Some(kept.refresh_token.clone());
    s.expires_at = kept.expires_at;
    if kept.user_id.is_some() {
        s.user_id = kept.user_id;
    }
    if !kept.country_code.is_empty() {
        s.country_code = kept.country_code.clone();
    }
    if kept.username.is_some() {
        s.username = kept.username.clone();
    }
}

/// At start: put the kept web session back when the settings lost it, or keep
/// the one they hold if it was never kept. True when `s` changed.
pub fn reconcile_at(dir: &Path, s: &mut Settings, now: u64) -> bool {
    match load_at(dir) {
        Some(kept) if should_restore(s, &kept) => {
            log::warn!("the lossless (web) session was missing from the settings; restored");
            restore_into(s, &kept);
            true
        }
        Some(_) => false,
        None => {
            save_at(dir, s, now);
            false
        }
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    fn web(refresh: &str, expires_at: u64) -> Settings {
        Settings {
            client_id: PKCE_CLIENT_ID.into(),
            client_secret: PKCE_CLIENT_SECRET.into(),
            access_token: Some(format!("AT-{refresh}")),
            refresh_token: Some(refresh.into()),
            expires_at,
            user_id: Some(7),
            country_code: "CO".into(),
            ..Default::default()
        }
    }

    #[test]
    fn a_lost_or_downgraded_session_comes_back_and_a_sign_out_forgets_it() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = web("RT-web", 1_000);
        assert!(!reconcile_at(dir.path(), &mut s, 50), "kept, nothing to restore");
        let blob = std::fs::read(dir.path().join(FILE)).unwrap();
        assert!(!String::from_utf8_lossy(&blob).contains("RT-web"), "encrypted at rest");

        // Damaged or overwritten settings: no session at all.
        let mut lost = Settings::default();
        assert!(reconcile_at(dir.path(), &mut lost, 60));
        assert_eq!((lost.client_id.as_str(), lost.refresh_token.as_deref(), lost.user_id), (PKCE_CLIENT_ID, Some("RT-web"), Some(7)));

        // The TV session of the same account replaced it.
        let mut tv = Settings { refresh_token: Some("RT-tv".into()), user_id: Some(7), ..Default::default() };
        assert!(reconcile_at(dir.path(), &mut tv, 70));
        assert_eq!(tv.refresh_token.as_deref(), Some("RT-web"));

        // Another account, signed in on purpose, stays.
        let mut other = Settings { refresh_token: Some("RT-other".into()), user_id: Some(8), ..Default::default() };
        assert!(!reconcile_at(dir.path(), &mut other, 80));
        assert_eq!(other.refresh_token.as_deref(), Some("RT-other"));

        forget_at(dir.path());
        let mut signed_out = Settings::default();
        assert!(!reconcile_at(dir.path(), &mut signed_out, 90));
        assert!(signed_out.refresh_token.is_none());
    }

    #[test]
    fn between_two_web_sessions_the_newer_one_wins() {
        let kept = Kept {
            access_token: None,
            refresh_token: "RT-new".into(),
            expires_at: 2_000,
            user_id: Some(7),
            country_code: String::new(),
            username: None,
            saved_at: 0,
        };
        assert!(should_restore(&web("RT-old", 1_000), &kept));
        assert!(!should_restore(&web("RT-newer", 3_000), &kept));
        assert!(!should_restore(&web("RT-new", 2_000), &kept));
    }

    #[test]
    fn only_web_sessions_are_kept() {
        let dir = tempfile::tempdir().unwrap();
        let tv = Settings { refresh_token: Some("RT-tv".into()), user_id: Some(7), ..Default::default() };
        save_at(dir.path(), &tv, 1);
        assert!(load_at(dir.path()).is_none());
        save_at(dir.path(), &web("RT-web", 5), 9);
        assert_eq!(load_at(dir.path()).map(|k| (k.refresh_token, k.saved_at)), Some(("RT-web".into(), 9)));
    }
}
