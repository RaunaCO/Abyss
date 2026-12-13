//! "Check for updates" in Settings > About: asks GitHub for the latest published
//! release and optionally downloads + verifies the Windows installer, only when
//! the user clicks. Listed in docs/PRIVACY.md.

use sha2::{Digest, Sha256};
use std::io::Read;
use std::path::{Path, PathBuf};

/// Public GitHub releases page fallback when no specific tag is known.
pub const RELEASES_URL: &str = "https://github.com/RaunaCO/Abyss/releases/latest";

/// Metadata of the latest published GitHub release.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReleaseInfo {
    pub version: String,
    pub tag: String,
    pub html_url: String,
    pub setup_url: String,
    pub sums_url: String,
}

/// Filename of the Windows Inno Setup installer for `version`.
pub fn installer_name(version: &str) -> String {
    format!("Abyss-{version}-win-x64-setup.exe")
}

/// True when Abyss runs from a standard Inno Setup installation (`unins000.exe`
/// sits next to `Abyss.exe` and it is not a portable / preview `data` copy).
pub fn is_installed_copy() -> bool {
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    let Some(dir) = exe.parent() else {
        return false;
    };
    is_installed_in(dir)
}

fn is_installed_in(dir: &Path) -> bool {
    dir.join("unins000.exe").is_file() && !dir.join("data").is_dir()
}

fn http_client(timeout_secs: u64) -> anyhow::Result<reqwest::blocking::Client> {
    Ok(reqwest::blocking::Client::builder()
        .user_agent(concat!("Abyss/", env!("CARGO_PKG_VERSION"), " (https://github.com/RaunaCO/Abyss)"))
        .timeout(std::time::Duration::from_secs(timeout_secs))
        .build()?)
}

/// Parse GitHub's `/releases/latest` JSON payload into a [`ReleaseInfo`].
pub fn parse_release_json(body: &str) -> anyhow::Result<ReleaseInfo> {
    let v: serde_json::Value = serde_json::from_str(body)?;
    let raw_tag = v.get("tag_name").and_then(serde_json::Value::as_str).ok_or_else(|| anyhow::anyhow!("no tag_name"))?.trim();
    if raw_tag.is_empty() {
        anyhow::bail!("empty tag_name");
    }
    let version = raw_tag.trim_start_matches(['v', 'V']).to_string();
    let tag = raw_tag.to_string();
    let html_url = v
        .get("html_url")
        .and_then(serde_json::Value::as_str)
        .filter(|s| s.starts_with("https://github.com/RaunaCO/Abyss/"))
        .map(str::to_string)
        .unwrap_or_else(|| format!("https://github.com/RaunaCO/Abyss/releases/tag/{tag}"));

    let setup_file = installer_name(&version);
    let mut setup_url = None;
    let mut sums_url = None;
    if let Some(assets) = v.get("assets").and_then(serde_json::Value::as_array) {
        for asset in assets {
            let name = asset.get("name").and_then(serde_json::Value::as_str).unwrap_or("");
            let url = asset.get("browser_download_url").and_then(serde_json::Value::as_str).unwrap_or("");
            if !url.starts_with("https://github.com/RaunaCO/Abyss/") {
                continue;
            }
            if name == setup_file {
                setup_url = Some(url.to_string());
            } else if name == "SHA256SUMS.txt" {
                sums_url = Some(url.to_string());
            }
        }
    }
    let setup_url = setup_url.unwrap_or_else(|| format!("https://github.com/RaunaCO/Abyss/releases/download/{tag}/{setup_file}"));
    let sums_url = sums_url.unwrap_or_else(|| format!("https://github.com/RaunaCO/Abyss/releases/download/{tag}/SHA256SUMS.txt"));

    Ok(ReleaseInfo { version, tag, html_url, setup_url, sums_url })
}

/// The latest published (non-draft) release on GitHub.
pub fn latest_release() -> anyhow::Result<ReleaseInfo> {
    let client = http_client(10)?;
    let body = client
        .get("https://api.github.com/repos/RaunaCO/Abyss/releases/latest")
        .header("Accept", "application/vnd.github+json")
        .send()?
        .error_for_status()?
        .text()?;
    parse_release_json(&body)
}

/// `remote` is a higher x.y.z than `local` (missing parts count as 0).
pub fn is_newer(remote: &str, local: &str) -> bool {
    let parse = |v: &str| -> Vec<u64> { v.split(['.', '-', '+']).take(3).map(|p| p.parse().unwrap_or(0)).collect() };
    let (mut r, mut l) = (parse(remote), parse(local));
    r.resize(3, 0);
    l.resize(3, 0);
    r > l
}

/// Extract the expected lowercase 64-hex SHA-256 digest for `filename` from
/// `SHA256SUMS.txt` (`<hash>  <filename>`, CRLF or LF).
pub fn parse_sha256sums(contents: &str, filename: &str) -> Option<String> {
    let clean = contents.strip_prefix('\u{feff}').unwrap_or(contents);
    for raw_line in clean.lines() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        // Standard format is `<64 hex>  <filename>` (or `<64 hex> *<filename>`).
        let Some(ws_idx) = line.find(|c: char| c.is_ascii_whitespace()) else {
            continue;
        };
        let hash = &line[..ws_idx];
        let rest = line[ws_idx..].trim_start();
        let entry_name = rest.strip_prefix('*').unwrap_or(rest).trim();
        if entry_name != filename {
            continue;
        }
        if hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Some(hash.to_ascii_lowercase());
        }
    }
    None
}

/// Compute the lowercase hex SHA-256 digest of a file on disk.
pub fn sha256_file(path: &Path) -> anyhow::Result<String> {
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{b:02x}");
    }
    Ok(hex)
}

/// Verify `path` against `SHA256SUMS.txt` for `filename`. If the line is missing
/// or the hash does not match, delete `path` and return an error.
pub fn verify_or_remove_file(path: &Path, sums_text: &str, filename: &str) -> anyhow::Result<()> {
    let Some(expected) = parse_sha256sums(sums_text, filename) else {
        let _ = std::fs::remove_file(path);
        anyhow::bail!("SHA256SUMS.txt has no valid entry for {filename}");
    };
    let actual = match sha256_file(path) {
        Ok(h) => h,
        Err(e) => {
            let _ = std::fs::remove_file(path);
            return Err(e);
        }
    };
    if actual != expected {
        let _ = std::fs::remove_file(path);
        anyhow::bail!("SHA-256 mismatch for {filename}: expected {expected}, got {actual}");
    }
    Ok(())
}

/// Download `SHA256SUMS.txt` and `Abyss-<v>-win-x64-setup.exe`, verify the
/// SHA-256 digest, and return the verified installer path. Deletes the
/// downloaded file if verification fails.
pub fn download_and_verify(release: &ReleaseInfo) -> anyhow::Result<PathBuf> {
    if !release.setup_url.starts_with("https://github.com/RaunaCO/Abyss/")
        || !release.sums_url.starts_with("https://github.com/RaunaCO/Abyss/")
    {
        anyhow::bail!("unexpected release download URL");
    }
    let filename = installer_name(&release.version);
    let client = http_client(15)?;
    let sums_text = client.get(&release.sums_url).send()?.error_for_status()?.text()?;
    if parse_sha256sums(&sums_text, &filename).is_none() {
        anyhow::bail!("SHA256SUMS.txt has no valid entry for {filename}");
    }

    let dl_client = http_client(300)?;
    let dir = std::env::temp_dir().join("abyss-update");
    std::fs::create_dir_all(&dir)?;
    let dest = dir.join(&filename);
    let _ = std::fs::remove_file(&dest);

    let mut resp = dl_client.get(&release.setup_url).send()?.error_for_status()?;
    let write_res = (|| -> anyhow::Result<()> {
        let mut out = std::fs::File::create(&dest)?;
        std::io::copy(&mut resp, &mut out)?;
        out.sync_all()?;
        Ok(())
    })();
    if let Err(e) = write_res {
        let _ = std::fs::remove_file(&dest);
        return Err(e);
    }

    verify_or_remove_file(&dest, &sums_text, &filename)?;
    Ok(dest)
}

/// Spawn the verified Inno Setup installer silently with a progress window.
pub fn launch_installer(installer_path: &Path) -> anyhow::Result<()> {
    std::process::Command::new(installer_path).args(["/SILENT", "/SP-", "/CLOSEAPPLICATIONS"]).spawn()?;
    Ok(())
}

#[cfg(test)]
mod update_tests {
    use super::*;

    #[test]
    fn version_comparison() {
        assert!(is_newer("1.5.0", "1.4.1"));
        assert!(is_newer("1.10.0", "1.9.9"));
        assert!(!is_newer("1.2.0", "1.4.1"));
        assert!(!is_newer("1.4.1", "1.4.1"));
        assert!(is_newer("2", "1.9"));
    }

    #[test]
    fn sha256sums_handles_valid_crlf_mismatch_and_missing_lines() {
        let dir = tempfile::tempdir().unwrap();
        let filename = installer_name("1.9.1");
        let file = dir.path().join(&filename);
        std::fs::write(&file, b"abyss-installer-payload").unwrap();
        let actual_hash = sha256_file(&file).unwrap();

        // Valid CRLF file with multiple lines (matches scripts/package.ps1 output).
        let sums_crlf = format!(
            "0000000000000000000000000000000000000000000000000000000000000000  Abyss-1.9.1-win-x64.zip\r\n\
             {}  {}\r\n",
            actual_hash.to_ascii_uppercase(),
            filename
        );
        assert_eq!(parse_sha256sums(&sums_crlf, &filename), Some(actual_hash.clone()));
        assert!(verify_or_remove_file(&file, &sums_crlf, &filename).is_ok());
        assert!(file.exists(), "valid file must remain on disk");

        // Wrong hash: fails and removes the downloaded file.
        let wrong_hash = "f".repeat(64);
        let sums_bad = format!("{wrong_hash}  {filename}\r\n");
        assert!(verify_or_remove_file(&file, &sums_bad, &filename).is_err());
        assert!(!file.exists(), "mismatched file must be deleted");

        // Missing line: fails and removes the downloaded file.
        std::fs::write(&file, b"abyss-installer-payload").unwrap();
        let sums_missing = format!("{actual_hash}  Abyss-1.9.1-win-x64.zip\r\n");
        assert_eq!(parse_sha256sums(&sums_missing, &filename), None);
        assert!(verify_or_remove_file(&file, &sums_missing, &filename).is_err());
        assert!(!file.exists(), "file without checksum entry must be deleted");
    }

    #[test]
    fn parse_release_json_extracts_version_and_asset_urls() {
        let json = r#"{
            "tag_name": "v1.9.1",
            "html_url": "https://github.com/RaunaCO/Abyss/releases/tag/v1.9.1",
            "assets": [
                {
                    "name": "Abyss-1.9.1-win-x64-setup.exe",
                    "browser_download_url": "https://github.com/RaunaCO/Abyss/releases/download/v1.9.1/Abyss-1.9.1-win-x64-setup.exe"
                },
                {
                    "name": "SHA256SUMS.txt",
                    "browser_download_url": "https://github.com/RaunaCO/Abyss/releases/download/v1.9.1/SHA256SUMS.txt"
                }
            ]
        }"#;
        let info = parse_release_json(json).unwrap();
        assert_eq!(info.version, "1.9.1");
        assert_eq!(info.tag, "v1.9.1");
        assert_eq!(info.html_url, "https://github.com/RaunaCO/Abyss/releases/tag/v1.9.1");
        assert_eq!(info.setup_url, "https://github.com/RaunaCO/Abyss/releases/download/v1.9.1/Abyss-1.9.1-win-x64-setup.exe");
        assert_eq!(info.sums_url, "https://github.com/RaunaCO/Abyss/releases/download/v1.9.1/SHA256SUMS.txt");
    }

    #[test]
    fn installed_copy_detection_distinguishes_installed_portable_and_preview() {
        let dir = tempfile::tempdir().unwrap();
        // Portable copy: no unins000.exe.
        assert!(!is_installed_in(dir.path()));

        // Standard install: has unins000.exe and no `data` folder.
        std::fs::write(dir.path().join("unins000.exe"), b"").unwrap();
        assert!(is_installed_in(dir.path()));

        // Preview / portable-with-uninstaller: `data` folder present -> treat as portable.
        std::fs::create_dir(dir.path().join("data")).unwrap();
        assert!(!is_installed_in(dir.path()));
    }
}
