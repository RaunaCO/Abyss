//! "Start with Windows": a value named Abyss under the user's
//! `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` key (no administrator
//! rights, removed again when the setting is turned off). Nothing is written
//! unless the user turns the setting on.

#[cfg(windows)]
mod imp {
    use windows_sys::Win32::System::Registry::{
        RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW, HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ,
    };

    const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
    const NAME: &str = "Abyss";

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    pub fn enabled() -> bool {
        let (key, name) = (wide(RUN), wide(NAME));
        let mut len = 0u32;
        // Asking for the size only: ERROR_SUCCESS means the value exists.
        let status = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                key.as_ptr(),
                name.as_ptr(),
                RRF_RT_REG_SZ,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &mut len,
            )
        };
        status == 0
    }

    pub fn set(on: bool) -> Result<(), String> {
        let (key, name) = (wide(RUN), wide(NAME));
        let status = if on {
            let exe = std::env::current_exe().map_err(|e| e.to_string())?;
            let command = wide(&format!("\"{}\"", exe.display()));
            unsafe {
                RegSetKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr(), REG_SZ, command.as_ptr().cast(), (command.len() * 2) as u32)
            }
        } else {
            let status = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr()) };
            // Already absent (ERROR_FILE_NOT_FOUND) is what was wanted.
            if status == 2 {
                0
            } else {
                status
            }
        };
        if status == 0 {
            Ok(())
        } else {
            Err(std::io::Error::from_raw_os_error(status as i32).to_string())
        }
    }
}

#[cfg(not(windows))]
mod imp {
    pub fn enabled() -> bool {
        false
    }

    pub fn set(_on: bool) -> Result<(), String> {
        Err("only on Windows".into())
    }
}

/// Whether Abyss starts when the user signs in to Windows.
pub fn enabled() -> bool {
    imp::enabled()
}

/// Turn starting with Windows on (for this copy of Abyss.exe) or off.
pub fn set(on: bool) -> Result<(), String> {
    imp::set(on)
}
