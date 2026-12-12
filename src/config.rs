//! Persistent settings: tokens, playback preferences, window state.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// Streaming quality, using the same three tiers as the official app.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum Quality {
    /// AAC 320 kbps.
    Low,
    /// FLAC 16-bit / 44.1 kHz.
    High,
    /// FLAC up to 24-bit / 192 kHz.
    #[default]
    Max,
}

impl Quality {
    pub fn label(self) -> &'static str {
        match self {
            Quality::Low => crate::i18n::t("low"),
            Quality::High => crate::i18n::t("high"),
            Quality::Max => crate::i18n::t("max"),
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Quality::Low => crate::i18n::t("up_to_320_kbps_aac"),
            Quality::High => crate::i18n::t("up_to_16_bit_44_1_khz_flac"),
            Quality::Max => crate::i18n::t("up_to_24_bit_192_khz_flac"),
        }
    }

    /// Order in which `audioquality` values are tried for this tier.
    pub fn api_values(self) -> &'static [&'static str] {
        match self {
            Quality::Max => &["HI_RES_LOSSLESS", "LOSSLESS", "HIGH"],
            Quality::High => &["LOSSLESS", "HIGH"],
            Quality::Low => &["HIGH", "LOW"],
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Session tokens. In memory only in plaintext; on disk they are written
    /// as `protected_tokens` (DPAPI) when protection is available. These two
    /// fields are still read from older plaintext files and migrated.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub access_token: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub refresh_token: Option<String>,
    /// DPAPI-encrypted `{access_token, refresh_token}`, base64 (see secure.rs).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub protected_tokens: Option<String>,
    /// Unix seconds.
    pub expires_at: u64,
    pub user_id: Option<u64>,
    pub country_code: String,
    pub username: Option<String>,
    pub user_picture: Option<String>,

    /// None follows the system UI language. Supported overrides are BCP 47 base codes.
    pub language: Option<String>,
    /// One-time welcome, repeatable without clearing this completion marker.
    pub welcome_complete: bool,
    /// Canonical onboarding choice: tidal or local. Saved tokens are preserved.
    pub preferred_service: String,
    pub quality: Quality,
    /// WASAPI exclusive mode: bit-perfect output at the track's own sample rate.
    pub exclusive_mode: bool,
    /// Do not touch the samples in exclusive mode (volume control disabled).
    pub force_volume: bool,
    /// Loudness normalisation (TIDAL ReplayGain).
    pub normalize: bool,
    /// Keep playing similar tracks when the queue ends.
    pub autoplay: bool,
    /// Narrow icon-only sidebar.
    pub sidebar_collapsed: bool,
    /// UI zoom (1.0 = 100 %).
    pub zoom: f32,
    /// Collection sort per section: (key, descending).
    pub sorts: std::collections::HashMap<String, (String, bool)>,
    /// Output device name; `None` = system default.
    pub output_device: Option<String>,
    pub volume: f32,
    pub shuffle: bool,
    pub repeat: Repeat,
    pub recent_searches: Vec<String>,
    /// Discord Rich Presence ("Listening to Abyss"). Off until the user turns it on.
    pub discord: bool,
    /// Now Playing background: blurred cover (true) or flat colour (false).
    pub np_blur: bool,
    /// Light interface theme (dark is the default).
    pub light_theme: bool,
    /// Accent colour, 0xRRGGBB (Abyss's cyan by default; never the system's).
    pub accent: u32,
    /// Animations: 0 follows Windows, 1 always reduced, 2 always full
    /// (`shared::lyrics::MOTION_*`).
    pub motion: u8,
    /// Ambient motion (backgrounds, glass, lyrics) at the display's refresh
    /// rate (true) or at 30 frames a second, which uses less CPU.
    pub smooth_motion: bool,
    /// Library: last category shown ("tracks", "albums", "artists") and the
    /// list (false) / grid (true) choice of each.
    pub lib_last: String,
    pub lib_grid: std::collections::HashMap<String, bool>,
    /// Account e-mail as TIDAL reports it (shown in the sidebar), if any.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub user_email: Option<String>,
    /// Extra columns in track lists: BPM and ratings; and the Uploads tab on Home.
    pub audio_metadata: bool,
    pub show_ratings: bool,
    pub hide_uploads: bool,
    /// Show the Latin pronunciation under lyrics in Asian scripts.
    pub lyrics_romanize: bool,
    pub wide_side_panel: bool,
    pub side_panel_width: Option<f32>,
    /// Look up lyrics on third-party services (LRCLIB, NetEase, lyrics.ovh)
    /// when TIDAL has none. Sends the track title, artist, album and length.
    /// Off until the user turns it on.
    pub external_lyrics: bool,
    /// Version of the privacy defaults this file was written with. Files from
    /// before 1.5.0 have 0: Discord and third-party lyrics were on by default.
    #[serde(default)]
    pub privacy_defaults: u32,
    /// The one-time notice that the migration turned those two off is pending.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub privacy_notice: bool,
    /// This start could not read `settings.json`: the name of the copy kept aside.
    #[serde(skip)]
    pub settings_recovered: Option<String>,
    /// Application ID of the Discord application named Abyss.
    pub discord_client_id: String,
    /// Send listens to Last.fm. Off until the user connects an account.
    pub lastfm_enabled: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lastfm_user: Option<String>,
    /// Last.fm session key. In memory only in plaintext; on disk it is written
    /// as `lastfm_protected_session` (DPAPI) when protection is available.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lastfm_session: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lastfm_protected_session: Option<String>,
    /// Parametric equaliser (Settings > Equalizer). An empty chain, or one
    /// that does nothing, leaves the audio untouched.
    pub eq_enabled: bool,
    /// Global pre-amp in dB (negative leaves room for boosted filters).
    pub eq_preamp: f32,
    /// Set the pre-amp from the chain's loudest point every time it changes
    /// (on by default: it is what keeps boosts from clipping).
    pub eq_auto_preamp: bool,
    /// Extra gain of the left and right channel (dB), on top of the pre-amp.
    pub eq_trim: [f32; 2],
    /// Which one feeds the audio: the parametric chain or the graphic bars.
    pub eq_mode: crate::audio::graphic::EqMode,
    /// The bars of the graphic mode (any number, at any frequency).
    #[serde(deserialize_with = "lenient_bands")]
    pub eq_bands: Vec<crate::audio::graphic::Band>,
    /// The filters the bars compile to. Derived, not saved: call `recompile_bands`
    /// after changing the bars.
    #[serde(skip)]
    pub eq_band_filters: Vec<crate::audio::dsp::FilterSpec>,
    /// The chain, in order. A filter this version does not know is dropped
    /// when loading instead of discarding the whole file.
    #[serde(deserialize_with = "lenient_filters")]
    pub eq_filters: Vec<crate::audio::dsp::FilterSpec>,

    /// OAuth client used for the device login. Can be replaced in settings.json.
    pub client_id: String,
    pub client_secret: String,

    /// YouTube Music optional source (off by default: zero cost until enabled).
    pub ytmusic_enabled: bool,
    /// Keep the hidden YouTube Music WebView2 host suspended in low-memory mode instead of
    /// destroying it after idle (default off; uses ~150-400 MB RAM while suspended for instant resume).
    pub ytmusic_keep_ready: bool,
    /// Which source leads when the same artist, album or song is in several: "tidal", "ytmusic" or "local".
    pub source_priority: String,
    /// Cached hint that the user connected a YouTube Music account in WebView2.
    pub ytmusic_signed_in: bool,
    /// Stable per-account/session cache scope key (never derived from mutable display name).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ytmusic_account_key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ytmusic_account: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ytmusic_picture: Option<String>,
    /// Unified Library source filter: "" / "all", "tidal", "local", or "ytmusic".
    pub lib_source_filter: String,
    /// Record listening history locally for Replay statistics (Settings > Privacy).
    pub record_history: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum Repeat {
    #[default]
    Off,
    All,
    One,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            access_token: None,
            refresh_token: None,
            protected_tokens: None,
            expires_at: 0,
            user_id: None,
            country_code: "US".into(),
            username: None,
            user_picture: None,
            language: None,
            welcome_complete: false,
            preferred_service: "tidal".into(),
            quality: Quality::Max,
            exclusive_mode: false,
            force_volume: false,
            normalize: true,
            autoplay: true,
            sidebar_collapsed: true,
            zoom: 1.0,
            sorts: Default::default(),
            output_device: None,
            volume: 0.8,
            shuffle: false,
            repeat: Repeat::Off,
            recent_searches: Vec::new(),
            discord: false,
            np_blur: true,
            light_theme: false,
            accent: crate::shared::DEFAULT_ACCENT,
            motion: 0,
            smooth_motion: true,
            lib_last: "tracks".into(),
            lib_grid: Default::default(),
            user_email: None,
            audio_metadata: true,
            show_ratings: true,
            hide_uploads: false,
            lyrics_romanize: true,
            wide_side_panel: false,
            side_panel_width: None,
            external_lyrics: false,
            privacy_defaults: PRIVACY_DEFAULTS,
            privacy_notice: false,
            settings_recovered: None,
            discord_client_id: String::new(),
            lastfm_enabled: false,
            lastfm_user: None,
            lastfm_session: None,
            lastfm_protected_session: None,
            eq_enabled: false,
            eq_preamp: 0.0,
            eq_auto_preamp: true,
            eq_trim: [0.0; 2],
            eq_mode: Default::default(),
            eq_bands: crate::audio::graphic::iso_bands(10),
            eq_band_filters: crate::audio::graphic::bands_to_filters(
                &crate::audio::graphic::iso_bands(10),
                crate::audio::graphic::REFERENCE_RATE,
            ),
            eq_filters: Vec::new(),
            // Replaced by whichever client the user signed in with.
            client_id: DEVICE_CLIENT_ID.into(),
            client_secret: DEVICE_CLIENT_SECRET.into(),
            ytmusic_enabled: false,
            ytmusic_keep_ready: false,
            source_priority: "tidal".into(),
            ytmusic_signed_in: false,
            ytmusic_account_key: None,
            ytmusic_account: None,
            ytmusic_picture: None,
            lib_source_filter: String::new(),
            record_history: true,
        }
    }
}

/// Current version of the privacy defaults (see `Settings::privacy_defaults`).
pub const PRIVACY_DEFAULTS: u32 = 1;

/// Public application identifier. No verified Abyss ID is bundled.
// The owner must register or rename the Discord application for Abyss.
// An empty ID keeps activity publishing inactive until one is configured.
pub const DISCORD_APP_ID: &str = "1569976551288864879";

/// TIDAL device-authorization client (TV flow), retained for compatibility.
pub const DEVICE_CLIENT_ID: &str = "fX2JxdmntZWK0ixT";
pub const DEVICE_CLIENT_SECRET: &str = "1Nn9AfDAjxrgJFJbKNWLeAyKGVGmINuXPPLHVXAvxAg=";

/// Portable mode: when a folder named `data` sits next to `Abyss.exe`, settings,
/// the session, ratings, history and caches live there instead of in the user's
/// profile (a USB stick, a shared PC, or a second copy next to an installed one).
pub fn portable_dir() -> Option<PathBuf> {
    static DIR: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();
    DIR.get_or_init(|| {
        let exe = std::env::current_exe().ok()?;
        let dir = exe.parent()?.join("data");
        dir.is_dir().then_some(dir)
    })
    .clone()
}

static LEGACY_PROFILE: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

/// Whether this run keeps its data in a folder of its own (a test or
/// side-by-side profile, or portable mode) rather than the user's profile.
pub fn uses_own_data_dir() -> bool {
    std::env::var_os("ABYSS_CONFIG_DIR").or_else(|| std::env::var_os("TIDE_CONFIG_DIR")).is_some() || portable_dir().is_some()
}

pub fn config_dir() -> PathBuf {
    // Tests and side-by-side runs can use their own settings, ratings and
    // recents instead of the user's.
    if let Some(dir) = std::env::var_os("ABYSS_CONFIG_DIR").or_else(|| std::env::var_os("TIDE_CONFIG_DIR")) {
        return PathBuf::from(dir);
    }
    if let Some(dir) = portable_dir() {
        return dir.join("config");
    }
    LEGACY_PROFILE.get().cloned().unwrap_or_else(|| dirs::config_dir().unwrap_or_else(|| PathBuf::from(".")).join("abyss"))
}

pub fn cache_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("ABYSS_CACHE_DIR").or_else(|| std::env::var_os("TIDE_CACHE_DIR")) {
        return PathBuf::from(dir);
    }
    if let Some(dir) = portable_dir() {
        return dir.join("cache");
    }
    dirs::cache_dir().unwrap_or_else(|| PathBuf::from(".")).join("abyss")
}

/// Run before loading any stores or installing the panic hook. Stage the entire
/// tree, then publish it with one directory rename. Existing Abyss data wins.
/// If copying fails, keep using the legacy profile and retry on the next launch.
pub fn prepare_config() -> std::io::Result<()> {
    if std::env::var_os("ABYSS_CONFIG_DIR").or_else(|| std::env::var_os("TIDE_CONFIG_DIR")).is_some() || portable_dir().is_some() {
        return Ok(());
    }
    let destination = config_dir();
    if destination.exists() {
        return Ok(());
    }
    let base = destination.parent().unwrap();
    let source = [base.join("tide"), base.join("tidal-gpui")].into_iter().find(|p| p.is_dir());
    let Some(source) = source else { return Ok(()) };
    let migrate = || -> std::io::Result<()> {
        let staging = tempfile::Builder::new().prefix(".abyss-import-").tempdir_in(base)?;
        copy_config_tree(&source, staging.path())?;
        match std::fs::rename(staging.path(), &destination) {
            Ok(()) => Ok(()),
            // A concurrent startup may have finished its own copy first.
            Err(_) if destination.is_dir() => Ok(()),
            Err(error) => Err(error),
        }
    };
    if let Err(error) = migrate() {
        let _ = LEGACY_PROFILE.set(source);
        return Err(error);
    }
    Ok(())
}

fn copy_config_tree(source: &std::path::Path, destination: &std::path::Path) -> std::io::Result<()> {
    for entry in std::fs::read_dir(source)? {
        let entry = entry?;
        let from = entry.path();
        let to = destination.join(entry.file_name());
        let kind = entry.file_type()?;
        // Do not follow links out of the source tree or overwrite any files.
        if kind.is_symlink() {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, crate::i18n::t("migration.symbolic_link")));
        }
        if kind.is_dir() {
            std::fs::create_dir(&to)?;
            copy_config_tree(&from, &to)?;
        } else if kind.is_file() {
            let mut input = std::fs::File::open(&from)?;
            let mut output = std::fs::OpenOptions::new().write(true).create_new(true).open(&to)?;
            std::io::copy(&mut input, &mut output)?;
            output.sync_all()?;
        } else {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, crate::i18n::t("migration.unsupported_entry")));
        }
    }
    Ok(())
}

fn settings_path() -> PathBuf {
    config_dir().join("settings.json")
}

/// Read the equaliser chain, skipping entries that do not parse and treating
/// anything that is not a list as empty, so one bad entry cannot reset every setting.
fn lenient_filters<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Vec<crate::audio::dsp::FilterSpec>, D::Error> {
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(match value {
        serde_json::Value::Array(items) => items.into_iter().filter_map(|v| serde_json::from_value(v).ok()).collect(),
        _ => Vec::new(),
    })
}

/// Same for the bars of the graphic equaliser; with none saved, the default ten.
fn lenient_bands<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Vec<crate::audio::graphic::Band>, D::Error> {
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(match value {
        serde_json::Value::Array(items) => items.into_iter().filter_map(|v| serde_json::from_value(v).ok()).collect(),
        _ => crate::audio::graphic::iso_bands(10),
    })
}

/// DPAPI-encrypt a short secret as base64 (None when protection is unavailable).
fn protect_text(plain: &str) -> Option<String> {
    crate::secure::protect(plain.as_bytes()).map(|blob| base64::Engine::encode(&base64::engine::general_purpose::STANDARD, blob))
}

fn unprotect_text(blob: &str) -> Option<String> {
    let bytes = base64::Engine::decode(&base64::engine::general_purpose::STANDARD, blob.as_bytes()).ok()?;
    String::from_utf8(crate::secure::unprotect(&bytes)?).ok()
}

#[derive(Serialize, Deserialize)]
struct Tokens {
    access_token: Option<String>,
    refresh_token: Option<String>,
}

impl Settings {
    pub fn load() -> Self {
        let mut s = match std::fs::read(settings_path()) {
            Ok(bytes) => Self::parse_or_keep(&bytes, &config_dir()),
            Err(_) => Settings::default(),
        };
        if let Some(blob) = s.protected_tokens.take() {
            let tokens = base64::Engine::decode(&base64::engine::general_purpose::STANDARD, blob.as_bytes())
                .ok()
                .and_then(|b| crate::secure::unprotect(&b))
                .and_then(|b| serde_json::from_slice::<Tokens>(&b).ok());
            match tokens {
                Some(t) => {
                    s.access_token = t.access_token;
                    s.refresh_token = t.refresh_token;
                }
                // Another user / machine, or a damaged file: sign in again.
                None => log::warn!("stored session could not be decrypted; please sign in again"),
            }
        } else if s.access_token.is_some() || s.refresh_token.is_some() {
            // Plaintext tokens from an older version: rewrite them protected.
            s.save();
        }
        // The web (lossless) session lost from the settings comes back (tidal/keep.rs).
        if crate::tidal::keep::reconcile_at(&config_dir(), &mut s, crate::history::unix_now()) {
            s.save();
        }
        if let Some(blob) = s.lastfm_protected_session.take() {
            s.lastfm_session = unprotect_text(&blob);
            if s.lastfm_session.is_none() {
                // Another user / machine, or a damaged file: connect again.
                log::warn!("stored Last.fm session could not be decrypted; please connect again");
            }
        } else if s.lastfm_session.is_some() {
            // Plaintext key (no protection was available): rewrite it protected if possible.
            s.save();
        }
        if s.migrate_privacy_defaults() {
            s.save();
        }
        crate::i18n::set_language(s.language.as_deref());
        s.recompile_bands();
        s
    }

    /// Read a settings file. A UTF-8 BOM (Notepad adds one) is accepted. A file that
    /// still does not parse is copied to `settings.broken-<time>.json` in `dir` first,
    /// so starting with the defaults (and saving them later) never loses it.
    fn parse_or_keep(bytes: &[u8], dir: &std::path::Path) -> Self {
        let body = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
        if body.iter().all(u8::is_ascii_whitespace) {
            return Settings::default();
        }
        match serde_json::from_slice(body) {
            Ok(s) => s,
            Err(error) => {
                let name = format!("settings.broken-{}.json", crate::history::unix_now());
                let kept = std::fs::write(dir.join(&name), bytes).is_ok();
                log::warn!("settings.json could not be read ({error}); kept as {name}: {kept}");
                Settings { settings_recovered: kept.then_some(name), ..Default::default() }
            }
        }
    }

    /// Files written before the privacy defaults changed had Discord Rich Presence
    /// and third-party lyrics on without the user choosing it. Turn both off once
    /// and leave a notice for the interface. Returns true when the file changed.
    fn migrate_privacy_defaults(&mut self) -> bool {
        if self.privacy_defaults >= PRIVACY_DEFAULTS {
            return false;
        }
        if self.discord || self.external_lyrics {
            self.discord = false;
            self.external_lyrics = false;
            self.privacy_notice = true;
        }
        self.privacy_defaults = PRIVACY_DEFAULTS;
        true
    }

    /// Rebuild the filters of the graphic bars (call after any change to them).
    pub fn recompile_bands(&mut self) {
        self.eq_band_filters = crate::audio::graphic::bands_to_filters(&self.eq_bands, crate::audio::graphic::REFERENCE_RATE);
    }

    /// The JSON written to disk: tokens protected when possible.
    fn to_disk_json(&self) -> Option<Vec<u8>> {
        let mut disk = self.clone();
        if disk.access_token.is_some() || disk.refresh_token.is_some() {
            let tokens = Tokens { access_token: disk.access_token.take(), refresh_token: disk.refresh_token.take() };
            match serde_json::to_vec(&tokens).ok().and_then(|b| crate::secure::protect(&b)) {
                Some(blob) => disk.protected_tokens = Some(base64::Engine::encode(&base64::engine::general_purpose::STANDARD, blob)),
                // No protection available on this platform: keep the previous behaviour.
                None => {
                    disk.access_token = tokens.access_token;
                    disk.refresh_token = tokens.refresh_token;
                }
            }
        }
        if let Some(session) = disk.lastfm_session.take() {
            match protect_text(&session) {
                Some(blob) => disk.lastfm_protected_session = Some(blob),
                None => disk.lastfm_session = Some(session),
            }
        }
        serde_json::to_vec_pretty(&disk).ok()
    }

    /// The equaliser chain as the audio engine wants it (values in range).
    pub fn eq_config(&self) -> crate::audio::dsp::EqConfig {
        crate::audio::dsp::EqConfig {
            enabled: self.eq_enabled,
            preamp_db: self.eq_preamp,
            trim_db: self.eq_trim,
            filters: match self.eq_mode {
                crate::audio::graphic::EqMode::Parametric => self.eq_filters.clone(),
                crate::audio::graphic::EqMode::Graphic => self.eq_band_filters.clone(),
            },
        }
        .clamped()
    }

    pub fn save(&self) {
        if let Some(json) = self.to_disk_json() {
            if let Err(error) = crate::storage::atomic_write(&settings_path(), &json) {
                log::warn!("could not save Abyss settings: {error}");
            }
        }
    }

    pub fn signed_in(&self) -> bool {
        self.refresh_token.is_some() && self.user_id.is_some()
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn tokens_never_reach_disk_in_plaintext() {
        let s = Settings { access_token: Some("AT-secret-1".into()), refresh_token: Some("RT-secret-2".into()), ..Default::default() };
        let json = String::from_utf8(s.to_disk_json().unwrap()).unwrap();
        assert!(!json.contains("AT-secret-1") && !json.contains("RT-secret-2"));
        assert!(json.contains("protected_tokens"));
        // And they come back.
        let mut back: Settings = serde_json::from_str(&json).unwrap();
        let blob = back.protected_tokens.take().unwrap();
        let raw = crate::secure::unprotect(&base64::Engine::decode(&base64::engine::general_purpose::STANDARD, blob).unwrap()).unwrap();
        let t: Tokens = serde_json::from_slice(&raw).unwrap();
        assert_eq!(t.refresh_token.as_deref(), Some("RT-secret-2"));
    }

    #[test]
    fn discord_and_external_lyrics_start_off() {
        let s = Settings::default();
        assert!(!s.discord && !s.external_lyrics);
        assert_eq!(s.privacy_defaults, PRIVACY_DEFAULTS);
        // A new file round-trips without a pending notice.
        let back: Settings = serde_json::from_slice(&s.to_disk_json().unwrap()).unwrap();
        let mut back = back;
        assert!(!back.migrate_privacy_defaults() && !back.privacy_notice);
    }

    #[test]
    fn old_files_turn_discord_and_external_lyrics_off_once_with_a_notice() {
        // A settings.json from 1.4.0 or earlier: no `privacy_defaults`, both on.
        let mut s: Settings = serde_json::from_str(r#"{"discord":true,"external_lyrics":true,"volume":0.5}"#).unwrap();
        assert_eq!(s.privacy_defaults, 0);
        assert!(s.migrate_privacy_defaults());
        assert!(!s.discord && !s.external_lyrics && s.privacy_notice);
        assert_eq!(s.volume, 0.5);
        // The notice survives a save until the interface clears it.
        let mut back: Settings = serde_json::from_slice(&s.to_disk_json().unwrap()).unwrap();
        assert!(back.privacy_notice);
        // And the migration does not run again: turning Discord on later sticks.
        back.privacy_notice = false;
        back.discord = true;
        assert!(!back.migrate_privacy_defaults());
        assert!(back.discord && !back.privacy_notice);
        let json = String::from_utf8(back.to_disk_json().unwrap()).unwrap();
        assert!(!json.contains("privacy_notice"));
    }

    #[test]
    fn old_files_with_both_off_get_no_notice() {
        let mut s: Settings = serde_json::from_str(r#"{"discord":false,"external_lyrics":false}"#).unwrap();
        assert!(s.migrate_privacy_defaults());
        assert!(!s.privacy_notice);
        assert_eq!(s.privacy_defaults, PRIVACY_DEFAULTS);
    }

    #[test]
    fn a_bom_is_accepted_and_a_broken_file_is_kept_aside() {
        let dir = std::env::temp_dir().join(format!("abyss-settings-{}-{}", std::process::id(), rand::random::<u32>()));
        std::fs::create_dir_all(&dir).unwrap();
        // Notepad's UTF-8 BOM.
        let s = Settings::parse_or_keep(b"\xEF\xBB\xBF{\"volume\":0.3}", &dir);
        assert_eq!(s.volume, 0.3);
        assert!(s.settings_recovered.is_none());
        // Empty: defaults, nothing kept.
        assert!(Settings::parse_or_keep(b" \r\n", &dir).settings_recovered.is_none());
        // Broken: defaults, and the original bytes are kept next to it.
        let broken = b"{\"volume\":0.3,,}";
        let s = Settings::parse_or_keep(broken, &dir);
        let name = s.settings_recovered.expect("kept aside");
        assert_eq!(std::fs::read(dir.join(&name)).unwrap(), broken);
        assert_eq!(s.volume, Settings::default().volume);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Decrypt the `protected_tokens` blob of a JSON written by `to_disk_json`.
    fn decrypt(json: &str) -> Tokens {
        let back: Settings = serde_json::from_str(json).unwrap();
        let blob = back.protected_tokens.expect("protected_tokens written");
        let raw = crate::secure::unprotect(&base64::Engine::decode(&base64::engine::general_purpose::STANDARD, blob).unwrap()).unwrap();
        serde_json::from_slice(&raw).unwrap()
    }

    #[test]
    fn legacy_plaintext_tokens_are_rewritten_protected() {
        // A settings.json from a version that stored the tokens in plaintext.
        let legacy = r#"{"access_token":"AT-legacy-1","refresh_token":"RT-legacy-2","user_id":7,"country_code":"SE"}"#;
        let s: Settings = serde_json::from_str(legacy).unwrap();
        assert_eq!(s.access_token.as_deref(), Some("AT-legacy-1"));
        assert_eq!(s.refresh_token.as_deref(), Some("RT-legacy-2"));
        assert!(s.protected_tokens.is_none());
        // What `save()` would write during the migration in `load()`.
        let json = String::from_utf8(s.to_disk_json().unwrap()).unwrap();
        assert!(!json.contains("AT-legacy-1") && !json.contains("RT-legacy-2"));
        assert!(!json.contains("\"access_token\"") && !json.contains("\"refresh_token\""));
        let t = decrypt(&json);
        assert_eq!(t.access_token.as_deref(), Some("AT-legacy-1"));
        assert_eq!(t.refresh_token.as_deref(), Some("RT-legacy-2"));
        // The rest of the file is kept.
        let back: Settings = serde_json::from_str(&json).unwrap();
        assert_eq!((back.user_id, back.country_code.as_str()), (Some(7), "SE"));
    }

    #[test]
    fn lastfm_session_never_reaches_disk_in_plaintext_and_comes_back() {
        let s = Settings {
            lastfm_session: Some("LFM-session-key-9".into()),
            lastfm_user: Some("rauna".into()),
            lastfm_enabled: true,
            ..Default::default()
        };
        let json = String::from_utf8(s.to_disk_json().unwrap()).unwrap();
        assert!(!json.contains("LFM-session-key-9"));
        assert!(!json.contains("\"lastfm_session\""));
        assert!(json.contains("lastfm_protected_session"));
        let back: Settings = serde_json::from_str(&json).unwrap();
        assert_eq!(unprotect_text(&back.lastfm_protected_session.unwrap()).as_deref(), Some("LFM-session-key-9"));
        assert_eq!((back.lastfm_user.as_deref(), back.lastfm_enabled), (Some("rauna"), true));
        // A blob from another user or a damaged one is rejected, not turned into a key.
        assert_eq!(unprotect_text("not base64 !!"), None);
        assert_eq!(unprotect_text("AAAA"), None);
    }

    #[test]
    fn non_ascii_tokens_survive_the_disk_format() {
        let (at, rt) = ("AT-ñandú-日本語", "RT-🎵-Ünïcødé");
        let s = Settings { access_token: Some(at.into()), refresh_token: Some(rt.into()), ..Default::default() };
        let json = String::from_utf8(s.to_disk_json().unwrap()).unwrap();
        assert!(!json.contains(at) && !json.contains(rt));
        let t = decrypt(&json);
        assert_eq!((t.access_token.as_deref(), t.refresh_token.as_deref()), (Some(at), Some(rt)));
    }
}

/// Settings serialization that needs no DPAPI (runs on any platform).
#[cfg(test)]
mod settings_tests {
    use super::*;

    #[test]
    fn no_token_fields_without_a_session() {
        let json = String::from_utf8(Settings::default().to_disk_json().unwrap()).unwrap();
        for key in
            ["access_token", "refresh_token", "protected_tokens", "user_email", "lastfm_session", "lastfm_protected_session", "lastfm_user"]
        {
            assert!(!json.contains(&format!("\"{key}\"")), "{key} must be left out");
        }
    }

    #[test]
    fn equaliser_is_off_and_empty_by_default_and_round_trips() {
        let d = Settings::default();
        assert!(!d.eq_enabled && d.eq_filters.is_empty() && d.eq_preamp == 0.0);
        assert!(d.eq_config().is_bypass());
        let mut s = Settings { eq_enabled: true, eq_preamp: -3.5, ..Default::default() };
        s.eq_filters.push(crate::audio::dsp::FilterSpec {
            gain_db: 4.0,
            ..crate::audio::dsp::FilterSpec::new(crate::audio::dsp::FilterKind::LowShelf)
        });
        let json = String::from_utf8(s.to_disk_json().unwrap()).unwrap();
        let back: Settings = serde_json::from_str(&json).unwrap();
        assert_eq!(back.eq_filters, s.eq_filters);
        assert_eq!((back.eq_enabled, back.eq_preamp), (true, -3.5));
    }

    #[test]
    fn the_graphic_mode_has_ten_bars_by_default_feeds_the_audio_only_when_chosen_and_loads_leniently() {
        use crate::audio::graphic::{Band, EqMode};
        let d = Settings::default();
        assert_eq!((d.eq_mode, d.eq_bands.len()), (EqMode::Parametric, 10));
        // Parametric mode: the saved filters; graphic mode: the bars, compiled.
        let mut s = Settings::default();
        s.eq_filters.push(crate::audio::dsp::FilterSpec {
            gain_db: 5.0,
            ..crate::audio::dsp::FilterSpec::new(crate::audio::dsp::FilterKind::Peaking)
        });
        assert_eq!(s.eq_config().filters.len(), 1);
        s.eq_mode = EqMode::Graphic;
        s.eq_bands = vec![Band { freq: 500.0, gain_db: 4.0 }, Band { freq: 2000.0, gain_db: -3.0 }];
        s.recompile_bands();
        let cfg = s.eq_config();
        assert_eq!(cfg.filters.len(), 2);
        assert_eq!(cfg.filters[0].freq, 500.0);
        // The bars and the mode are saved; the compiled filters are not.
        let json = String::from_utf8(s.to_disk_json().unwrap()).unwrap();
        assert!(json.contains("\"eq_mode\": \"graphic\"") && !json.contains("eq_band_filters"));
        let mut back: Settings = serde_json::from_str(&json).unwrap();
        back.recompile_bands();
        assert_eq!(back.eq_bands, s.eq_bands);
        assert_eq!(back.eq_config().filters.len(), 2);
        // Bad entries are dropped; something that is not a list means the default bars.
        let odd: Settings = serde_json::from_str(r#"{"volume":0.4,"eq_bands":[{"freq":100.0,"gain_db":1.0},{"nonsense":true}]}"#).unwrap();
        assert_eq!((odd.volume, odd.eq_bands.len()), (0.4, 1));
        let not_a_list: Settings = serde_json::from_str(r#"{"eq_bands":"oops"}"#).unwrap();
        assert_eq!(not_a_list.eq_bands.len(), 10);
        // Files from before the graphic mode load as parametric with the default bars.
        let old: Settings = serde_json::from_str(r#"{"eq_enabled":true}"#).unwrap();
        assert_eq!((old.eq_mode, old.eq_bands.len()), (EqMode::Parametric, 10));
    }

    #[test]
    fn a_filter_this_version_does_not_know_is_dropped_not_the_whole_file() {
        let json = r#"{"volume":0.3,"eq_enabled":true,"eq_filters":[
            {"enabled":true,"kind":"peaking","freq":500.0,"gain_db":3.0,"q":1.0},
            {"enabled":true,"kind":"notch_from_the_future","freq":1.0,"gain_db":0.0,"q":1.0},
            {"nonsense":1},
            {"enabled":true,"kind":"low_pass","freq":9000.0,"gain_db":0.0,"q":0.7}]}"#;
        let s: Settings = serde_json::from_str(json).unwrap();
        assert_eq!(s.volume, 0.3);
        assert_eq!(s.eq_filters.len(), 2);
        let not_a_list: Settings = serde_json::from_str(r#"{"volume":0.2,"eq_filters":"oops"}"#).unwrap();
        assert!(not_a_list.eq_filters.is_empty() && not_a_list.volume == 0.2);
    }

    #[test]
    fn empty_file_gives_defaults() {
        let s: Settings = serde_json::from_str("{}").unwrap();
        let d = Settings::default();
        assert_eq!(s.quality, Quality::Max);
        assert_eq!((s.volume, s.zoom), (d.volume, d.zoom));
        assert_eq!(s.country_code, "US");
        assert!(!s.welcome_complete);
        assert!(!s.lastfm_enabled && s.lastfm_session.is_none(), "Last.fm is off until connected");
        assert!(s.access_token.is_none() && s.refresh_token.is_none() && s.protected_tokens.is_none());
        assert!(!s.signed_in());
    }

    #[test]
    fn partial_file_keeps_values_and_ignores_unknown_fields() {
        let json = r#"{"volume":0.25,"quality":"High","repeat":"One","language":"ja","removed_in_a_later_version":true}"#;
        let s: Settings = serde_json::from_str(json).unwrap();
        assert_eq!(s.volume, 0.25);
        assert_eq!(s.quality, Quality::High);
        assert_eq!(s.repeat, Repeat::One);
        assert_eq!(s.language.as_deref(), Some("ja"));
        // Everything not in the file takes its default.
        assert_eq!(s.country_code, "US");
        assert!(s.normalize && s.autoplay);
    }

    #[test]
    fn optional_fields_round_trip() {
        let s = Settings {
            language: Some("pt".into()),
            side_panel_width: Some(360.0),
            output_device: Some("Speakers (Héadphones)".into()),
            user_id: Some(42),
            username: None,
            user_email: None,
            ..Default::default()
        };
        let json = String::from_utf8(s.to_disk_json().unwrap()).unwrap();
        assert!(!json.contains("\"user_email\""));
        let back: Settings = serde_json::from_str(&json).unwrap();
        assert_eq!(back.language.as_deref(), Some("pt"));
        assert_eq!(back.side_panel_width, Some(360.0));
        assert_eq!(back.output_device.as_deref(), Some("Speakers (Héadphones)"));
        assert_eq!(back.user_id, Some(42));
        assert!(back.username.is_none() && back.user_email.is_none());
    }

    #[test]
    fn ytmusic_settings_default_off_and_round_trip() {
        let legacy: Settings = serde_json::from_str(r#"{"volume":0.5,"preferred_service":"tidal"}"#).unwrap();
        assert!(!legacy.ytmusic_enabled);
        assert!(!legacy.ytmusic_signed_in);
        assert!(legacy.ytmusic_account.is_none());
        assert!(legacy.lib_source_filter.is_empty());

        let configured = Settings {
            ytmusic_enabled: true,
            ytmusic_signed_in: true,
            ytmusic_account: Some("test-user".into()),
            lib_source_filter: "ytmusic".into(),
            ..Default::default()
        };
        let json = String::from_utf8(configured.to_disk_json().unwrap()).unwrap();
        let back: Settings = serde_json::from_str(&json).unwrap();
        assert!(back.ytmusic_enabled);
        assert!(back.ytmusic_signed_in);
        assert_eq!(back.ytmusic_account.as_deref(), Some("test-user"));
        assert_eq!(back.lib_source_filter, "ytmusic");
    }
}
