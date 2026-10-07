//! Launch at login, via a shortcut in the user's Startup folder.
//!
//! Capture is only useful if it is already running when the user reaches for the hotkey. A
//! dictation utility they have to remember to start is one they will stop using by the third
//! day.
//!
//! ## This used to be the registry's `Run` key, and the change is evidence-driven
//!
//! The original choice was `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`, for good
//! reasons that still hold: per-user, no elevation, and visible in Task Manager's Startup
//! tab, which is where someone looks when asking "what starts with my machine?" — exactly
//! the visibility something holding a keyboard hook should have. The Startup folder was
//! rejected then as "a `.lnk`, which means COM and `IShellLink` for no gain".
//!
//! There turned out to be a gain. On the developer's corporate-managed machine the `Capture`
//! value **disappeared from the `Run` key twice**, days after being written, having launched
//! Capture successfully in between. Nothing in Capture removes it: `uninstall` is only
//! reachable from `--uninstall-startup`, and the round-trip test writes a distinct value
//! name. Task Manager's `StartupApproved` key carried no entry for Capture either, so it was
//! not a user toggle. Meanwhile a Startup-folder shortcut belonging to another application
//! on the same machine survived untouched, and so did another application's `Run` value —
//! so this is neither a blanket policy sweep nor an obvious rule anyone can name.
//!
//! The honest summary is: **we do not know what removes it, and the folder demonstrably
//! survives where the registry value did not.** So the folder is now the mechanism. The
//! visibility argument is not lost — Startup-folder shortcuts appear in Task Manager's
//! Startup tab alongside registry entries, and this one is additionally a file the user can
//! see and delete.
//!
//! A scheduled task was reconsidered and rejected again: it would allow a delayed or
//! elevated start, neither of which Capture wants, and it does *not* appear in the Startup
//! tab, which would lose the property both other mechanisms have.
//!
//! ## The `Run` value is still handled, for removal only
//!
//! Any machine set up before this change has one. [`install`] deletes it and [`uninstall`]
//! deletes it, because two registrations mean two copies of Capture at one login — two
//! keyboard hooks, two tray icons, and every dictation inserted twice. [`current`] reports
//! it if it is there, so a machine mid-migration says so rather than looking merely fine.

use std::path::{Path, PathBuf};

/// The shortcut's file name, and so what appears in Task Manager's Startup tab.
const LINK_NAME: &str = "Capture.lnk";

/// The value name under the legacy `Run` key. Read and deleted, never written.
const LEGACY_VALUE: &str = "Capture";
const LEGACY_RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

/// What is registered to start Capture at login, as found on disk right now.
///
/// Deliberately a report of several independent facts rather than a `bool`. "Off" and
/// "registered, but pointing at an executable that is no longer there" look identical to the
/// user — Capture simply does not appear — and the second one has a different fix. The
/// silent-disappearance failure this type exists to describe is the same one that motivated
/// moving off the `Run` key at all.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Registration {
    /// The Startup-folder shortcut, if one exists.
    pub shortcut: Option<Shortcut>,
    /// A leftover `Run` value from before the move to the Startup folder.
    pub legacy_run: Option<String>,
}

/// A Startup-folder shortcut and whether it still points at anything.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shortcut {
    /// Where the `.lnk` is.
    pub path: PathBuf,
    /// What it launches, as read back out of the shortcut itself.
    pub target: PathBuf,
    /// Whether that target is still on disk.
    ///
    /// False is the `target\release\capture.exe` case: a rebuild that was cleaned, or a
    /// moved project folder. Capture stops starting at login and says nothing, which is
    /// precisely what this flag exists to let `--status` say instead.
    pub target_exists: bool,
}

impl Registration {
    /// Whether Capture will actually start at the next login.
    ///
    /// A shortcut whose target is missing does not count. It is registered and it will not
    /// run, and reporting that as "on" is the lie this whole type exists to avoid.
    pub fn will_start(&self) -> bool {
        self.shortcut.as_ref().is_some_and(|s| s.target_exists)
    }
}

/// Register Capture to start at login for the current user.
///
/// Returns where the shortcut was written. Any legacy `Run` value is removed as part of the
/// same operation, so that installing twice by two different routes cannot leave two.
pub fn install() -> Result<PathBuf, String> {
    let exe = std::env::current_exe().map_err(|e| format!("cannot locate capture.exe: {e}"))?;
    let path = link_path()?;

    imp::write_shortcut(&path, &exe)?;

    // Read it back rather than trust the write. This is a one-time setup step whose failure
    // shows up as "it did not start this morning", days later and nowhere near the cause.
    match imp::read_shortcut_target(&path) {
        Ok(back) if same_file(&back, &exe) => {}
        Ok(back) => {
            return Err(format!(
                "the shortcut was written but points at {} instead of {}",
                back.display(),
                exe.display()
            ));
        }
        Err(e) => {
            return Err(format!(
                "the shortcut was written but could not be read back: {e}"
            ));
        }
    }

    // Only after the new mechanism is proven. Removing the old one first would leave a
    // machine with no startup registration at all if the write above failed.
    let _ = registry::remove(LEGACY_RUN_KEY, LEGACY_VALUE);

    Ok(path)
}

/// Remove the login registration, both mechanisms. Succeeds if neither was there.
pub fn uninstall() -> Result<(), String> {
    let path = link_path()?;
    if path.exists() {
        std::fs::remove_file(&path)
            .map_err(|e| format!("cannot delete {}: {e}", path.display()))?;
    }
    // Idempotent for the same reason: asking to remove something already absent got the
    // user what they wanted.
    registry::remove(LEGACY_RUN_KEY, LEGACY_VALUE)
}

/// What is currently registered, if anything.
pub fn current() -> Registration {
    let shortcut = link_path().ok().filter(|p| p.exists()).and_then(|path| {
        let target = imp::read_shortcut_target(&path).ok()?;
        Some(Shortcut {
            path,
            target_exists: target.is_file(),
            target,
        })
    });
    Registration {
        shortcut,
        legacy_run: registry::get(LEGACY_RUN_KEY, LEGACY_VALUE),
    }
}

/// Where the shortcut goes.
pub fn link_path() -> Result<PathBuf, String> {
    Ok(imp::startup_dir()?.join(LINK_NAME))
}

/// Whether two paths name the same executable.
///
/// Compared case-insensitively because Windows paths are, and the shell round-trips a
/// shortcut target through its own normalisation — a byte comparison would report a
/// perfectly good shortcut as wrong.
fn same_file(a: &Path, b: &Path) -> bool {
    a.as_os_str()
        .to_string_lossy()
        .eq_ignore_ascii_case(&b.as_os_str().to_string_lossy())
}

#[cfg(windows)]
mod imp {
    use std::path::{Path, PathBuf};

    use windows::Win32::Storage::FileSystem::WIN32_FIND_DATAW;
    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoCreateInstance,
        CoInitializeEx, CoTaskMemFree, CoUninitialize, IPersistFile, STGM_READ,
    };
    use windows::Win32::UI::Shell::{
        FOLDERID_Startup, IShellLinkW, KF_FLAG_DEFAULT, SHGetKnownFolderPath, SLGP_RAWPATH,
        ShellLink,
    };
    // `Interface` is what provides `cast`, which is how one COM object is asked for another
    // of its interfaces — here, IShellLinkW for the IPersistFile that saves it.
    use windows::core::{Interface, PCWSTR};

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn wide_path(p: &Path) -> Vec<u16> {
        wide(&p.as_os_str().to_string_lossy())
    }

    /// The user's own Startup folder.
    ///
    /// Asked of Windows rather than assembled from `%APPDATA%`. On a machine with folder
    /// redirection — common on exactly the managed corporate machines this module's history
    /// is about — the two are different places, and the assembled one is the wrong one.
    pub fn startup_dir() -> Result<PathBuf, String> {
        // SAFETY: `FOLDERID_Startup` is a static GUID, the flags are the documented default,
        // and passing no token means "the current user".
        let raw = unsafe { SHGetKnownFolderPath(&FOLDERID_Startup, KF_FLAG_DEFAULT, None) }
            .map_err(|e| format!("cannot locate the Startup folder: {e}"))?;
        if raw.is_null() {
            return Err("Windows reported no Startup folder for this user".into());
        }
        // SAFETY: `raw` is a NUL-terminated wide string allocated by the shell.
        let path = unsafe { raw.to_string() }
            .map_err(|e| format!("the Startup folder path is not valid text: {e}"))?;
        // SAFETY: the shell allocated `raw` with the COM task allocator and documents the
        // caller as responsible for freeing it. It is not used again.
        unsafe { CoTaskMemFree(Some(raw.0 as *const core::ffi::c_void)) };
        Ok(PathBuf::from(path))
    }

    /// Initialise COM for this thread, and undo it when the guard drops.
    ///
    /// A guard rather than paired calls because every fallible step between them returns
    /// early, and an un-paired `CoUninitialize` on an error path is the kind of leak that
    /// only shows up in a process that keeps running — which the dictation run does.
    struct Com {
        /// False when COM was already initialised on this thread by someone else, in which
        /// case balancing it is their job and not ours.
        ours: bool,
    }

    impl Com {
        fn init() -> Self {
            // Apartment-threaded, which is what the shell's own objects expect.
            // `CoInitializeEx` returns `S_FALSE` when this thread was already initialised
            // the same way — still a success, and still requiring a matching uninitialise.
            // `RPC_E_CHANGED_MODE` means someone chose a different model and is the one
            // case where we must not balance anything.
            // SAFETY: no reserved argument; the flags are the documented pair for a shell
            // client.
            let hr =
                unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) };
            Com { ours: hr.is_ok() }
        }
    }

    impl Drop for Com {
        fn drop(&mut self) {
            if self.ours {
                // SAFETY: balances exactly the successful CoInitializeEx above.
                unsafe { CoUninitialize() };
            }
        }
    }

    pub fn write_shortcut(path: &Path, target: &Path) -> Result<(), String> {
        let _com = Com::init();

        // SAFETY: `ShellLink` is the shell's own in-process class; the requested interface
        // is the one it is documented to implement.
        let link: IShellLinkW = unsafe { CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER) }
            .map_err(|e| format!("cannot create a shortcut object: {e}"))?;

        let target_w = wide_path(target);
        // The working directory is the executable's own folder. It is not cosmetic: a
        // process started by the shell at login otherwise inherits whatever directory the
        // shell happens to be in, and any relative path Capture reads later resolves
        // somewhere the user never chose.
        let dir = target.parent().unwrap_or(target);
        let dir_w = wide_path(dir);
        let desc_w = wide("Capture - hold a key, speak, text appears where you were typing");

        // SAFETY: each argument is a NUL-terminated wide string that outlives its call, and
        // `link` is a live interface pointer.
        unsafe {
            link.SetPath(PCWSTR(target_w.as_ptr()))
                .map_err(|e| format!("cannot set the shortcut target: {e}"))?;
            link.SetWorkingDirectory(PCWSTR(dir_w.as_ptr()))
                .map_err(|e| format!("cannot set the shortcut working directory: {e}"))?;
            // Shown as the tooltip in the Startup folder. Cheap, and it is the only place a
            // curious user meets an explanation of what this thing is before deleting it.
            let _ = link.SetDescription(PCWSTR(desc_w.as_ptr()));
        }

        let file: IPersistFile = link
            .cast()
            .map_err(|e| format!("cannot save the shortcut: {e}"))?;
        let path_w = wide_path(path);
        // SAFETY: `path_w` is a NUL-terminated wide string; `true` asks the object to adopt
        // this path as its own, which is the documented call for a first save.
        unsafe { file.Save(PCWSTR(path_w.as_ptr()), true) }
            .map_err(|e| format!("cannot write {}: {e}", path.display()))?;

        Ok(())
    }

    pub fn read_shortcut_target(path: &Path) -> Result<PathBuf, String> {
        let _com = Com::init();

        // SAFETY: as above.
        let link: IShellLinkW = unsafe { CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER) }
            .map_err(|e| format!("cannot create a shortcut object: {e}"))?;
        let file: IPersistFile = link
            .cast()
            .map_err(|e| format!("cannot read the shortcut: {e}"))?;

        let path_w = wide_path(path);
        // SAFETY: `path_w` is NUL-terminated and `STGM_READ` opens without modifying.
        unsafe { file.Load(PCWSTR(path_w.as_ptr()), STGM_READ) }
            .map_err(|e| format!("cannot open {}: {e}", path.display()))?;

        // MAX_PATH is not the limit for a shortcut target, but it is the limit for what
        // `IShellLinkW::GetPath` will hand back, so a larger buffer buys nothing.
        let mut buf = [0u16; 260];
        let mut find = WIN32_FIND_DATAW::default();
        // SAFETY: `buf` is a live mutable slice whose length is passed with it, and `find`
        // is a valid writable out-parameter the call is documented to fill.
        unsafe { link.GetPath(&mut buf, &mut find, SLGP_RAWPATH.0 as u32) }
            .map_err(|e| format!("cannot read the shortcut target: {e}"))?;

        let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        if len == 0 {
            return Err("the shortcut names no target".into());
        }
        Ok(PathBuf::from(String::from_utf16_lossy(&buf[..len])))
    }
}

// INVARIANT 17: a stub that silently reported success would tell the user Capture starts at
// login when nothing had been registered.
#[cfg(not(windows))]
mod imp {
    use std::path::{Path, PathBuf};

    const MSG: &str = "launch at login is implemented for Windows only (charter invariant 17)";

    pub fn startup_dir() -> Result<PathBuf, String> {
        Err(MSG.into())
    }
    pub fn write_shortcut(_: &Path, _: &Path) -> Result<(), String> {
        Err(MSG.into())
    }
    pub fn read_shortcut_target(_: &Path) -> Result<PathBuf, String> {
        Err(MSG.into())
    }
}

/// The legacy `Run` key, kept only so that a machine set up the old way can be cleaned up.
///
/// There is no `set`. Adding one back would make it possible to register both mechanisms and
/// launch Capture twice at one login.
#[cfg(windows)]
mod registry {
    use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
    use windows::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_OPTION_NON_VOLATILE,
        REG_SAM_FLAGS, RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegQueryValueExW,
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
    fn open(subkey: &str, access: REG_SAM_FLAGS) -> Result<HKEY, String> {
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

    pub fn remove(subkey: &str, value: &str) -> Result<(), String> {
        let key = open(subkey, KEY_SET_VALUE)?;
        let name = wide(value);
        // SAFETY: `name` is a valid NUL-terminated wide string.
        let status = unsafe { RegDeleteValueW(key, PCWSTR(name.as_ptr())) };
        // SAFETY: `key` came from RegCreateKeyExW and is not used again.
        let _ = unsafe { RegCloseKey(key) };

        // "Not found" is success: this is cleanup, and the desired end state is "absent".
        if status != ERROR_SUCCESS && status != ERROR_FILE_NOT_FOUND {
            return Err(format!(
                "cannot remove the old startup entry (error {})",
                status.0
            ));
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
            RegQueryValueExW(
                key,
                PCWSTR(name.as_ptr()),
                None,
                None,
                None,
                Some(&mut size),
            )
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

#[cfg(not(windows))]
mod registry {
    pub fn remove(_: &str, _: &str) -> Result<(), String> {
        Ok(())
    }
    pub fn get(_: &str, _: &str) -> Option<String> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shortcut_lands_in_the_startup_folder_under_a_recognisable_name() {
        // The failure this prevents is a shortcut written somewhere Windows does not read
        // at login, which produces a setup command that reports success and does nothing.
        let path = link_path().expect("the Startup folder must be locatable");
        assert_eq!(path.file_name().unwrap(), LINK_NAME);
        assert!(
            path.to_string_lossy().to_lowercase().contains("startup"),
            "not in a Startup folder: {}",
            path.display()
        );
    }

    #[test]
    fn a_registration_with_a_missing_target_does_not_count_as_on() {
        // The silent-disappearance case: `target\release\capture.exe` was cleaned or the
        // project folder moved. Registered, and it will not start. Reporting that as "on"
        // is the whole reason `Registration` is not a bool.
        let r = Registration {
            shortcut: Some(Shortcut {
                path: PathBuf::from(r"C:\Startup\Capture.lnk"),
                target: PathBuf::from(r"C:\gone\capture.exe"),
                target_exists: false,
            }),
            legacy_run: None,
        };
        assert!(!r.will_start());

        let present = Registration {
            shortcut: Some(Shortcut {
                target_exists: true,
                ..r.shortcut.clone().unwrap()
            }),
            ..r
        };
        assert!(present.will_start());
    }

    #[test]
    fn nothing_registered_is_not_on() {
        assert!(!Registration::default().will_start());
    }

    #[test]
    fn shortcut_targets_compare_case_insensitively() {
        // The shell normalises a target's case on the way in and out. A byte comparison
        // would make `install` report a perfectly good shortcut as written wrong.
        assert!(same_file(
            Path::new(r"C:\GenAI\Capture\target\release\Capture.exe"),
            Path::new(r"c:\genai\capture\target\release\capture.exe")
        ));
        assert!(!same_file(
            Path::new(r"C:\one\capture.exe"),
            Path::new(r"C:\two\capture.exe")
        ));
    }

    /// The full round trip against the real Startup folder.
    ///
    /// Ignored by default: it writes a file into the developer's own Startup folder. It uses
    /// a distinct name so a failure part-way cannot leave the real `Capture.lnk` pointing at
    /// a test binary. Run with `cargo test -p capture-app -- --ignored startup_round_trip`.
    #[cfg(windows)]
    #[test]
    #[ignore = "writes into the real Startup folder"]
    fn startup_round_trip() {
        let dir = imp::startup_dir().unwrap();
        let path = dir.join("CaptureTestOnly.lnk");
        let target = std::env::current_exe().unwrap();

        imp::write_shortcut(&path, &target).unwrap();
        assert!(path.exists());
        let back = imp::read_shortcut_target(&path).unwrap();
        assert!(
            same_file(&back, &target),
            "{} != {}",
            back.display(),
            target.display()
        );

        std::fs::remove_file(&path).unwrap();
        assert!(!path.exists());
    }
}
