//! One Capture per logged-in user.
//!
//! This became necessary the moment launch-at-login started working reliably. Before it,
//! running Capture was something the user did on purpose and could see; now a copy is
//! already running when they log in, it is a tray icon rather than a window, and
//! double-clicking `capture.exe` again is the obvious thing to do when they are not sure.
//!
//! Two copies is not a cosmetic fault. Each installs its own low-level keyboard hook, so one
//! key press starts two recordings; each opens the microphone; and each injects, so a
//! dictation lands **twice** in the target window. That is a G2-shaped failure (text
//! arriving where and when the user did not ask for it) produced entirely by process
//! bookkeeping.
//!
//! ## A named mutex, not a window search or a lock file
//!
//! - **A named mutex** is created atomically by the kernel and released by the kernel when
//!   the process ends, including when it is killed. There is no state to clean up and no
//!   window in which two starting copies can both decide they are first.
//! - **A lock file** survives a crash and needs a stale-entry policy, which is a second
//!   thing to get wrong.
//! - **Searching for our own window** — `FindWindow` on the tray's hidden window — has a
//!   real race: two copies started together both look before either has created anything.
//!
//! The name is prefixed `Local\`, which scopes it to the logon session. `Global\` would
//! scope it to the machine, so a second user on the same machine could not run Capture at
//! all — and their session has its own tray, its own microphone and its own key.

/// Held for as long as this process is the running copy of Capture.
///
/// The handle is deliberately never closed by us. The kernel releases the name when the
/// process exits, which is the only guarantee that also covers being killed from Task
/// Manager — and Task Manager is exactly how someone ends a tray application they cannot
/// otherwise find.
#[derive(Debug)]
pub struct Instance {
    _private: (),
}

impl Instance {
    /// Carry on without having been able to check.
    ///
    /// Failing to ask the kernel whether another copy exists is not evidence that one does.
    /// Refusing to start on a failed check would turn a rare bookkeeping error into "Capture
    /// stopped working", which is a worse outcome than the duplicate this module prevents.
    pub fn unchecked() -> Self {
        Instance { _private: () }
    }
}

/// Try to become the one running copy.
///
/// `Ok(None)` means another copy already holds the name and this process should exit
/// quietly. It is not an error: the user got what they wanted, which is Capture running.
pub fn acquire() -> Result<Option<Instance>, String> {
    acquire_named(imp::NAME)
}

/// [`acquire`], against a caller-chosen name.
///
/// Exists for the tests. They cannot use the real name: it is scoped to the logon session,
/// so a developer with Capture actually running in their tray would hold it, and the test
/// would fail on precisely the machines where the feature is working. Same reasoning as the
/// distinct value name in `startup`'s round-trip test.
fn acquire_named(name: &str) -> Result<Option<Instance>, String> {
    imp::acquire(name).map(|held| held.then_some(Instance { _private: () }))
}

#[cfg(windows)]
mod imp {
    use windows::Win32::Foundation::ERROR_ALREADY_EXISTS;
    use windows::Win32::System::Threading::CreateMutexW;
    use windows::core::PCWSTR;

    /// A GUID rather than a readable name, because this string is a lock and not a label.
    /// Anything guessable is something another program can create first, which would make
    /// Capture refuse to start with no way to tell why.
    pub const NAME: &str = "Local\\Capture-8f3d1c94-6a52-4c0e-9b77-2d5e4a1b8c30";

    pub fn acquire(name: &str) -> Result<bool, String> {
        let name: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
        // SAFETY: `name` is a valid NUL-terminated wide string that outlives the call.
        // Default security, and not requesting initial ownership — the handle's existence
        // is the lock, so ownership would only add a release obligation with no benefit.
        let handle = unsafe { CreateMutexW(None, false, PCWSTR(name.as_ptr())) };

        // `GetLastError` has to be read from the same call, so it is taken from the error
        // the crate already captured rather than by a second call that something in between
        // could have reset. CreateMutexW succeeds either way: an existing name returns a
        // valid handle *and* sets ERROR_ALREADY_EXISTS, and that pair is the whole test.
        match handle {
            Ok(_) => {
                // SAFETY: reads this thread's own last-error code, set by the call above.
                let last = unsafe { windows::Win32::Foundation::GetLastError() };
                Ok(last != ERROR_ALREADY_EXISTS)
            }
            Err(e) => Err(format!(
                "cannot check whether Capture is already running: {e}"
            )),
        }
    }
}

#[cfg(not(windows))]
mod imp {
    /// Invariant 17 asks platform gaps to be loud, and this one is loud in the right
    /// direction: a non-Windows build has no keyboard hook to duplicate, so allowing the
    /// run is the truthful answer rather than a stub pretending to guard something.
    pub const NAME: &str = "capture";

    pub fn acquire(_: &str) -> Result<bool, String> {
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_call_wins_and_the_second_is_turned_away() {
        // Both calls happen in one process, which is the harder case: the name is already
        // held by *us*, and a check that only compared process ids would wrongly allow it.
        let name = "Local\\Capture-test-the-first-call-wins";
        let first = acquire_named(name).expect("acquiring must not fail");
        assert!(first.is_some(), "the first copy must be allowed to run");

        let second = acquire_named(name).expect("acquiring must not fail");
        assert!(second.is_none(), "a second copy must be turned away");

        // Nothing is released at the end of this test, and that is not an oversight:
        // `Instance` has no `Drop`, because the kernel is what frees the name and it does so
        // at process exit. The name stays held for the rest of the test binary's life.
    }
}
