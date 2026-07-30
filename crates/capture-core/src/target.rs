//! Target window identity: capture at record start, re-verify before injection.
//!
//! **G2.** Whispr had two distinct failures here and both are fixed by the same type.
//! `pipeline.rs:55` read the foreground window *after* the key was released, so per-app
//! tone came from the wrong app if the user switched windows while speaking.
//! `injector.rs:62` then pasted into whatever held focus at that moment — after two
//! network round trips — with nothing checking it was still the same window. The second
//! is the mechanism by which a dictation intended for a private notes app lands in a
//! group chat.
//!
//! So: [`TargetIdentity::capture`] runs at hotkey-down, and [`TargetIdentity::verify`]
//! runs immediately before injection. There is no fast path that skips the second
//! (charter invariant 4).
//!
//! ## Platform behaviour
//!
//! Charter invariant 17: platform-specific code fails loudly, not silently. Whispr's
//! `foreground.rs:78` returned `Default::default()` off Windows, so per-app style failed
//! open with no signal — features that appear to work and do nothing. Here the non-Windows
//! path returns [`TargetError::UnsupportedPlatform`], which cannot be mistaken for a
//! successful capture.

/// Identity of the window the user was looking at when they started speaking.
///
/// All four fields are captured because none alone is sufficient. The HWND is the
/// identity that matters for G2, but HWNDs are recycled, so the PID guards against a
/// closed window's handle being reused by a different process. The exe and title drive
/// per-app rules (§8.2) — and the title is required because `chrome.exe` is
/// simultaneously Gmail, Jira, and a customer portal (§4.7).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TargetIdentity {
    /// Raw window handle. `isize` rather than a Win32 type: charter invariant 15 keeps
    /// window-framework types out of `capture-core`'s public API.
    pub hwnd: isize,
    pub pid: u32,
    /// Executable file name, lowercased (e.g. `slack.exe`).
    pub exe: String,
    /// Window title at capture time.
    pub title: String,
}

/// The result of re-verifying a captured identity against the current foreground window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verification {
    /// Same window. Injection may proceed.
    Match,
    /// Focus moved. **Do not inject.** §7.6: hold the text, show it in the overlay with a
    /// paste-anyway affordance, and keep it in history.
    Mismatch { current: Option<TargetIdentity> },
}

impl Verification {
    #[must_use]
    pub fn is_match(&self) -> bool {
        matches!(self, Verification::Match)
    }
}

#[derive(Debug, thiserror::Error)]
pub enum TargetError {
    #[error("no foreground window")]
    NoForegroundWindow,
    #[error("could not read window identity: {0}")]
    QueryFailed(String),
    #[error(
        "target-window capture is only implemented on Windows; \
         refusing to report a window identity this platform cannot supply"
    )]
    UnsupportedPlatform,
}

impl TargetIdentity {
    /// Capture the foreground window's identity. Called at hotkey-down (§7.3).
    pub fn capture() -> Result<Self, TargetError> {
        platform::capture()
    }

    /// Re-verify against the window that holds focus right now.
    ///
    /// Called immediately before injection, every time, with no bypass.
    pub fn verify(&self) -> Result<Verification, TargetError> {
        match platform::capture() {
            Ok(current) => {
                if current.hwnd == self.hwnd && current.pid == self.pid {
                    Ok(Verification::Match)
                } else {
                    Ok(Verification::Mismatch { current: Some(current) })
                }
            }
            // No foreground window at all is a mismatch, not an error: the user tabbed to
            // the desktop, and injecting into nothing is still not injecting into the
            // window they meant.
            Err(TargetError::NoForegroundWindow) => Ok(Verification::Mismatch { current: None }),
            Err(e) => Err(e),
        }
    }

    /// Compare two identities the way [`TargetIdentity::verify`] does. Exposed so the
    /// rule can be tested without a real window.
    #[must_use]
    pub fn same_window(&self, other: &TargetIdentity) -> bool {
        self.hwnd == other.hwnd && self.pid == other.pid
    }

    /// Ask Windows to bring this window back to the foreground.
    ///
    /// **This is not a way around G2, and it must never become one.** It injects nothing
    /// and grants nothing. §7.6's "paste anyway" affordance needs the *condition*
    /// [`TargetIdentity::verify`] tests to be true again, not the test to be skipped — so
    /// the sequence is: restore focus, then call `inject` exactly as any other path does,
    /// and let re-verification decide. Invariant 4 is untouched, because the gate still
    /// runs and still has the final say.
    ///
    /// That ordering also makes the failure safe rather than merely unlikely. Windows
    /// restricts which processes may set the foreground window, and the documentation is
    /// explicit that a caller "can be denied the right... even if it meets these
    /// conditions". A denial here means `verify` finds a mismatch a moment later and
    /// injection is refused again — so the worst case is that the feature does not work,
    /// never that text lands somewhere the user did not intend.
    ///
    /// Returns whether Windows accepted the request. A `true` is not proof the window is
    /// focused: the change is not necessarily complete when the call returns, which is why
    /// callers poll [`TargetIdentity::verify`] rather than trusting this.
    ///
    /// The caller is expected to have just handled a click, because "the calling process
    /// received the last input event" is one of the conditions that grants the right.
    #[must_use]
    pub fn request_focus(&self) -> bool {
        platform::request_focus(self.hwnd)
    }
}

#[cfg(windows)]
mod platform {
    use super::{TargetError, TargetIdentity};

    use windows::Win32::Foundation::{CloseHandle, HWND, MAX_PATH};
    use windows::Win32::System::Threading::{
        OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
        QueryFullProcessImageNameW,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        GetForegroundWindow, GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId,
        IsIconic, SW_RESTORE, SetForegroundWindow, ShowWindow,
    };
    use windows::core::PWSTR;

    pub(super) fn capture() -> Result<TargetIdentity, TargetError> {
        // SAFETY: GetForegroundWindow takes no arguments and returns a possibly-null
        // handle, which is checked immediately below.
        let hwnd = unsafe { GetForegroundWindow() };
        if hwnd.0.is_null() {
            return Err(TargetError::NoForegroundWindow);
        }

        let mut pid: u32 = 0;
        // SAFETY: hwnd is non-null; pid is a valid, writable u32 for the call's duration.
        let thread_id = unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
        if thread_id == 0 || pid == 0 {
            return Err(TargetError::QueryFailed("GetWindowThreadProcessId failed".into()));
        }

        Ok(TargetIdentity { hwnd: hwnd.0 as isize, pid, exe: exe_name(pid)?, title: title(hwnd) })
    }

    fn exe_name(pid: u32) -> Result<String, TargetError> {
        // PROCESS_QUERY_LIMITED_INFORMATION rather than PROCESS_QUERY_INFORMATION: it is
        // the least privilege that reads an image path, and it succeeds against elevated
        // and protected processes where the wider right does not.
        // SAFETY: pid is non-zero; the returned handle is closed on every path below.
        let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }
            .map_err(|e| TargetError::QueryFailed(format!("OpenProcess: {e}")))?;

        let mut buf = vec![0u16; MAX_PATH as usize];
        let mut len = buf.len() as u32;
        // SAFETY: handle is valid; buf has `len` writable u16s; len is updated in place
        // to the number actually written.
        let result = unsafe {
            QueryFullProcessImageNameW(
                handle,
                PROCESS_NAME_WIN32,
                PWSTR(buf.as_mut_ptr()),
                &mut len,
            )
        };
        // SAFETY: handle came from OpenProcess above and is not used again.
        let _ = unsafe { CloseHandle(handle) };
        result.map_err(|e| TargetError::QueryFailed(format!("QueryFullProcessImageNameW: {e}")))?;

        let path = String::from_utf16_lossy(&buf[..len as usize]);
        Ok(path.rsplit(['\\', '/']).next().unwrap_or(&path).to_ascii_lowercase())
    }

    pub(super) fn request_focus(hwnd: isize) -> bool {
        if hwnd == 0 {
            return false;
        }
        let hwnd = HWND(hwnd as *mut _);
        // A minimised window would come to the foreground still minimised, so the paste
        // would land somewhere the user cannot see.
        //
        // The `IsIconic` guard is required, not defensive: `SW_RESTORE` against a
        // *maximised* window un-maximises it. Calling it unconditionally would resize the
        // user's window as a side effect of pasting into it.
        // SAFETY: hwnd is non-null. Both calls report failure by return value; neither is
        // unsound against a stale handle, which is the case `verify` catches afterwards.
        unsafe {
            if IsIconic(hwnd).as_bool() {
                let _ = ShowWindow(hwnd, SW_RESTORE);
            }
            SetForegroundWindow(hwnd).as_bool()
        }
    }

    fn title(hwnd: HWND) -> String {
        // SAFETY: hwnd is a valid window handle.
        let len = unsafe { GetWindowTextLengthW(hwnd) };
        if len <= 0 {
            return String::new();
        }
        // +1 for the terminating null GetWindowTextW writes.
        let mut buf = vec![0u16; len as usize + 1];
        // SAFETY: buf has capacity for `len + 1` u16s, which is what is passed.
        let written = unsafe { GetWindowTextW(hwnd, &mut buf) };
        String::from_utf16_lossy(&buf[..written.max(0) as usize])
    }
}

#[cfg(not(windows))]
mod platform {
    use super::{TargetError, TargetIdentity};

    /// Charter invariant 17: fail loudly. Returning a default identity here would make
    /// G2's re-verification silently pass against a window that was never inspected,
    /// which is worse than not building at all.
    pub(super) fn capture() -> Result<TargetIdentity, TargetError> {
        Err(TargetError::UnsupportedPlatform)
    }

    /// Reporting `false` is the loud answer here: no focus was restored, so the caller's
    /// `verify` will mismatch and refuse to inject. Returning `true` would claim a window
    /// was focused that this platform cannot focus.
    pub(super) fn request_focus(_hwnd: isize) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ident(hwnd: isize, pid: u32) -> TargetIdentity {
        TargetIdentity { hwnd, pid, exe: "slack.exe".into(), title: "general".into() }
    }

    #[test]
    fn same_hwnd_and_pid_is_the_same_window() {
        assert!(ident(1, 100).same_window(&ident(1, 100)));
    }

    #[test]
    fn a_different_hwnd_is_a_different_window() {
        assert!(!ident(1, 100).same_window(&ident(2, 100)));
    }

    #[test]
    fn a_recycled_hwnd_under_a_new_pid_is_not_the_same_window() {
        // The window closed and Windows handed its handle to a different process. Without
        // the PID check this is exactly how text lands somewhere it was never meant to.
        assert!(!ident(1, 100).same_window(&ident(1, 200)));
    }

    #[test]
    fn identity_ignores_a_retitled_window() {
        // The title is for per-app rules (§4.7), not for identity: a browser retitles
        // itself constantly and that must not block a legitimate injection.
        let captured = ident(1, 100);
        let mut renamed = ident(1, 100);
        renamed.title = "a different page".into();
        assert!(captured.same_window(&renamed));
    }

    #[test]
    #[cfg(not(windows))]
    fn non_windows_fails_loudly_rather_than_returning_a_default() {
        assert!(matches!(TargetIdentity::capture(), Err(TargetError::UnsupportedPlatform)));
    }
}
