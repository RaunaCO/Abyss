//! Abyss started from inside a packaged (MSIX) desktop app, such as an
//! assistant's desktop app running commands, lives in that app's runtime
//! environment: Windows sends its writes under `%APPDATA%` to a private copy
//! in `%LOCALAPPDATA%\Packages\<package>\LocalCache`, without giving the
//! process a package identity. Ratings, listening history, the queue and the
//! TIDAL session saved there exist only for copies started the same way.
//! Opened from the Start menu or the desktop, Abyss reads the real profile and
//! that session's stars are gone (on 2026-11-28, 15 album and 137 track ratings
//! were found only in such a copy).
//!
//! So a GUI start checks where a write to AppData really lands. If it lands in
//! a package's private copy, it starts Abyss again through WMI (whose
//! processes are created by the WMI service, outside any app's environment)
//! and exits. `PROC_THREAD_ATTRIBUTE_DESKTOP_APP_POLICY` breakaway was tried
//! first and does not leave this kind of environment.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// A relaunch within this time of the previous one runs where it is instead
/// of trying again (no loop, should the new copy still be virtualised).
const RETRY_GUARD: Duration = Duration::from_secs(20);

/// Where Windows really puts a file written under `%APPDATA%` by this
/// process: `Some(package folder)` when it lands in a package's private copy.
pub fn virtualizing_package() -> Option<PathBuf> {
    let appdata = dirs::config_dir()?;
    let packages = dirs::data_local_dir()?.join("Packages");
    let nanos = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    let name = format!("abyss-where-am-i-{}-{nanos}.tmp", std::process::id());
    let probe = appdata.join(&name);
    std::fs::write(&probe, b"").ok()?;
    let found = std::fs::read_dir(&packages).ok().and_then(|entries| {
        entries.flatten().map(|entry| entry.path()).find(|p| p.join("LocalCache").join("Roaming").join(&name).exists())
    });
    let _ = std::fs::remove_file(&probe);
    found
}

/// One argument quoted as `CommandLineToArgvW` reads it back.
fn quote(arg: &str) -> String {
    if !arg.is_empty() && !arg.contains([' ', '\t', '"']) {
        return arg.to_string();
    }
    // Backslashes before a quote (or the closing quote) are doubled and a
    // quote inside is escaped.
    let mut out = String::from('"');
    let mut slashes = 0;
    for c in arg.chars() {
        if c == '\\' {
            slashes += 1;
            continue;
        }
        let escaped = if c == '"' { slashes * 2 + 1 } else { slashes };
        out.extend(std::iter::repeat_n('\\', escaped));
        slashes = 0;
        out.push(c);
    }
    out.extend(std::iter::repeat_n('\\', slashes * 2));
    out.push('"');
    out
}

/// The PowerShell command that asks WMI to start `exe args`.
fn wmi_start_command(exe: &Path, args: &[String]) -> String {
    let line = std::iter::once(quote(&exe.to_string_lossy())).chain(args.iter().map(|a| quote(a))).collect::<Vec<_>>().join(" ");
    // A single-quoted PowerShell string: only the quote itself is doubled.
    format!(
        "$r = Invoke-CimMethod -ClassName Win32_Process -MethodName Create -Arguments @{{CommandLine='{}'}}; exit [int]$r.ReturnValue",
        line.replace('\'', "''")
    )
}

/// The marker of the last relaunch (in `%TEMP%`, which is not virtualised).
fn guard_file() -> PathBuf {
    std::env::temp_dir().join("abyss-left-package")
}

/// For a GUI start inside another app's environment: start Abyss outside it.
/// True when that copy was started and this process should exit.
pub fn hand_over_if_virtualized(args: &[String]) -> bool {
    if !cfg!(windows) || crate::config::uses_own_data_dir() {
        return false;
    }
    let Some(package) = virtualizing_package() else { return false };
    let recent = std::fs::metadata(guard_file())
        .and_then(|m| m.modified())
        .ok()
        .and_then(|at| at.elapsed().ok())
        .is_some_and(|age| age < RETRY_GUARD);
    if recent {
        log::error!("still inside {} after a relaunch: data written now stays in its private copy", package.display());
        return false;
    }
    log::warn!("started inside {}: its AppData writes go to a private copy; starting outside it", package.display());
    let Ok(exe) = std::env::current_exe() else { return false };
    let _ = std::fs::write(guard_file(), b"");
    let rest = args.get(1..).unwrap_or_default();
    let mut command = std::process::Command::new("powershell.exe");
    command.args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", &wmi_start_command(&exe, rest)]);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    match command.status() {
        Ok(status) if status.success() => true,
        Ok(status) => {
            log::error!("WMI could not start Abyss outside {} ({status})", package.display());
            false
        }
        Err(error) => {
            log::error!("could not ask WMI to start Abyss outside {}: {error}", package.display());
            false
        }
    }
}

/// Diagnostics (`Abyss --where`): where this process's AppData writes land.
pub fn describe() -> String {
    match virtualizing_package() {
        Some(package) => format!("AppData writes go to the private copy of {}", package.display()),
        None => "AppData writes go to the real profile".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments_are_quoted_as_windows_reads_them() {
        assert_eq!(quote("plain"), "plain");
        assert_eq!(quote(r"C:\Program Files\Abyss\Abyss.exe"), r#""C:\Program Files\Abyss\Abyss.exe""#);
        assert_eq!(quote(r"a b\"), r#""a b\\""#);
        assert_eq!(quote(r#"say "hi""#), r#""say \"hi\"""#);
        assert_eq!(quote(""), r#""""#);
    }

    #[test]
    fn the_wmi_command_keeps_quotes_inside_powershell_quotes() {
        let cmd = wmi_start_command(Path::new(r"C:\Users\O'Neil\Abyss.exe"), &["--x".into()]);
        assert!(cmd.contains(r"CommandLine='C:\Users\O''Neil\Abyss.exe --x'"), "{cmd}");
    }
}
