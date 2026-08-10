//! Launch at login, via the registry's per-user `Run` key.
//!
//! Capture is only useful if it is already running when the user reaches for the hotkey. A
//! dictation utility they have to remember to start is one they will stop using by the third
//! day.
//!
//! ## Why the `Run` key and not a scheduled task or a Startup-folder shortcut
//!
//! - **`HKCU\...\Run`** — per-user, needs no elevation, is visible and switchable off in Task
//!   Manager's Startup tab, and is where a user looks first when asking "what starts with my
//!   machine?". Chosen for exactly that visibility: something holding a keyboard hook should
//!   be easy to find and easy to disable.
//! - **A scheduled task** would allow a delayed or elevated start, neither of which Capture
//!   wants, and does not show up in the Startup tab.
//! - **A Startup-folder shortcut** needs a `.lnk`, which means COM and `IShellLink` for no
//!   gain over a single string value.
//!
//! HKCU, never HKLM: this starts a program for one user with one user's API key, and writing
//! a machine-wide entry would need elevation to install and would launch Capture for anyone
//! sharing the machine.

/// The value name under `Run`. Also what appears in Task Manager's Startup tab.
const VALUE: &str = "Capture";
const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

/// Where the running executable is, quoted for the registry.
///
/// Quoted because `Run` values are command lines, and the default install location most
/// people will use — somewhere under `C:\Program Files` or a user profile with a space in the
/// name — otherwise parses as a program name ending at the first space, plus arguments.
fn command_line() -> Result<String, String> {
    let exe = std::env::current_exe().map_err(|e| format!("cannot locate capture.exe: {e}"))?;
    Ok(format!("\"{}\"", exe.display()))
}

/// Register Capture to start at login for the current user.
pub fn install() -> Result<String, String> {
    let command = command_line()?;
    imp::set(RUN_KEY, VALUE, &command)?;
    Ok(command)
}

/// Remove the login registration. Succeeds if it was not there.
pub fn uninstall() -> Result<(), String> {
    imp::remove(RUN_KEY, VALUE)
}

/// What is currently registered, if anything.
pub fn current() -> Option<String> {
    imp::get(RUN_KEY, VALUE)
}

#[cfg(windows)]
mod imp {
    use windows::Win32::Foundation::ERROR_SUCCESS;
    use windows::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_SZ,
        RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegQueryValueExW, RegSetValueExW,
    };
    use windows::core::PCWSTR;

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    /// Open (creating if absent) `subkey` under HKCU with the given access.
    ///
    /// The `Run` key always exists on a real Windows install, so "create" is belt and braces
    /// rather than a normal path — but a missing key returning an error the user cannot act
    /// on would be a worse failure than creating it.
    fn open(subkey: &str, access: windows::Win32::System::Registry::REG_SAM_FLAGS) -> Result<HKEY, String> {
        let sub = wide(subkey);
        let mut key = HKEY::default();
        // SAFETY: `sub` is a valid NUL-terminated wide string outliving the call, and `key`
        // is a valid writable out-parameter. The returned key is closed by every caller.
        let status = unsafe {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                PCWSTR(sub.as_ptr()),
                None,
                PCWSTR::null(),
                REG_OPTION_NON_VOLATILE,
                access,
                None,
                &mut key,
                None,
            )
        };
        if status != ERROR_SUCCESS {
            return Err(format!("cannot open HKCU\\{subkey} (error {})", status.0));
        }
        Ok(key)
    }

    pub fn set(subkey: &str, value: &str, data: &str) -> Result<(), String> {
        let key = open(subkey, KEY_SET_VALUE)?;
        let name = wide(value);
        // REG_SZ data must include its NUL terminator, and the length is in BYTES. `wide`
        // appends the NUL; the * 2 converts UTF-16 units to bytes. Getting either wrong
        // produces a value that reads back truncated or with trailing garbage.
        let payload = wide(data);
        let bytes: &[u8] = {
            // SAFETY: reinterpreting a u16 slice as bytes. Alignment of u8 is 1, so any u16
            // buffer is validly aligned, and the length is scaled to match.
            unsafe { std::slice::from_raw_parts(payload.as_ptr() as *const u8, payload.len() * 2) }
        };
        // SAFETY: `name` is NUL-terminated and `bytes` is a live slice for the call.
        let status =
            unsafe { RegSetValueExW(key, PCWSTR(name.as_ptr()), None, REG_SZ, Some(bytes)) };
        // SAFETY: `key` came from RegCreateKeyExW and is not used again.
        let _ = unsafe { RegCloseKey(key) };

        if status != ERROR_SUCCESS {
            return Err(format!("cannot write the startup entry (error {})", status.0));
        }
        Ok(())
    }

    pub fn remove(subkey: &str, value: &str) -> Result<(), String> {
        let key = open(subkey, KEY_SET_VALUE)?;
        let name = wide(value);
        // SAFETY: `name` is a valid NUL-terminated wide string.
        let status = unsafe { RegDeleteValueW(key, PCWSTR(name.as_ptr())) };
        // SAFETY: `key` came from RegCreateKeyExW and is not used again.
        let _ = unsafe { RegCloseKey(key) };

        // "Not found" is success: uninstall is idempotent, and asking to remove something
        // already absent got the user what they wanted.
        if status != ERROR_SUCCESS
            && status != windows::Win32::Foundation::ERROR_FILE_NOT_FOUND
        {
            return Err(format!("cannot remove the startup entry (error {})", status.0));
        }
        Ok(())
    }

    pub fn get(subkey: &str, value: &str) -> Option<String> {
        let key = open(subkey, KEY_QUERY_VALUE).ok()?;
        let name = wide(value);

        // Ask for the size first. The value is a path chosen by whoever installed it, so
        // there is no safe fixed buffer.
        let mut size: u32 = 0;
        // SAFETY: `name` is NUL-terminated; passing no data pointer with a valid size
        // pointer is the documented "how big is it?" call.
        let status = unsafe {
            RegQueryValueExW(key, PCWSTR(name.as_ptr()), None, None, None, Some(&mut size))
        };
        if status != ERROR_SUCCESS || size == 0 {
            // SAFETY: `key` is live and not used again on this path.
            let _ = unsafe { RegCloseKey(key) };
            return None;
        }

        let mut buf = vec![0u8; size as usize];
        // SAFETY: `buf` is `size` bytes, which is what the call above reported.
        let status = unsafe {
            RegQueryValueExW(
                key,
                PCWSTR(name.as_ptr()),
                None,
                None,
                Some(buf.as_mut_ptr()),
                Some(&mut size),
            )
        };
        // SAFETY: `key` came from RegCreateKeyExW and is not used again.
        let _ = unsafe { RegCloseKey(key) };
        if status != ERROR_SUCCESS {
            return None;
        }

        // Back from bytes to UTF-16, then drop the trailing NUL the registry stores.
        let units: Vec<u16> = buf
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .take_while(|&u| u != 0)
            .collect();
        Some(String::from_utf16_lossy(&units))
    }
}

// INVARIANT 17: a stub that silently reported success would tell the user Capture starts at
// login when nothing had been registered.
#[cfg(not(windows))]
mod imp {
    const MSG: &str = "launch at login is implemented for Windows only (charter invariant 17)";

    pub fn set(_: &str, _: &str, _: &str) -> Result<(), String> {
        Err(MSG.into())
    }
    pub fn remove(_: &str, _: &str) -> Result<(), String> {
        Err(MSG.into())
    }
    pub fn get(_: &str, _: &str) -> Option<String> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_command_line_is_quoted() {
        // The failure this prevents: an install under `C:\Program Files\Capture` registering
        // a command line that Windows parses as the program `C:\Program` with an argument.
        let cmd = command_line().unwrap();
        assert!(cmd.starts_with('"'), "got {cmd}");
        assert!(cmd.ends_with('"'), "got {cmd}");
        assert!(cmd.contains(".exe"), "got {cmd}");
    }

    /// The full round trip against the real registry.
    ///
    /// Ignored by default: it writes to the developer's own `Run` key. It uses a distinct
    /// value name so a failure part-way cannot leave the real `Capture` entry pointing at a
    /// test binary. Run with `cargo test -- --ignored startup_round_trip`.
    #[cfg(windows)]
    #[test]
    #[ignore = "writes to the real HKCU Run key"]
    fn startup_round_trip() {
        const V: &str = "CaptureTestOnly";
        imp::set(RUN_KEY, V, "\"C:\\test\\capture.exe\"").unwrap();
        assert_eq!(imp::get(RUN_KEY, V).unwrap(), "\"C:\\test\\capture.exe\"");
        imp::remove(RUN_KEY, V).unwrap();
        assert!(imp::get(RUN_KEY, V).is_none());
        // Idempotent: removing what is already gone is not an error.
        imp::remove(RUN_KEY, V).unwrap();
    }
}
