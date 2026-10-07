//! Whether this run has a terminal to talk to, and getting one when it needs one.
//!
//! Capture is a GUI-subsystem binary (`#![windows_subsystem = "windows"]` in `main.rs`), so
//! Windows gives it no console. That is the whole point: a tray utility that opens a black
//! window at every login is one the user turns off. It replaces a deliberate earlier choice
//! — see the "console is deliberately kept" note that used to head `main.rs` — and the
//! trade it makes is recorded in `DECISIONS.md`.
//!
//! A GUI subsystem alone would be too blunt, because three things still need text:
//!
//! 1. **The setup commands** (`--status`, `--help`, `--install-startup`, …). They exist to
//!    be read.
//! 2. **`--set-key`**, which additionally reads a secret from the keyboard.
//! 3. **Development.** `PRODUCT.md` §2 sets a latency budget and `CLAUDE.md` requires it
//!    instrumented and visible. `cargo run --release -p capture-app` from a terminal must
//!    still print the per-stage summary, or the budget stops being measured.
//!
//! So this module hands each of those a console and gives the login path none.
//!
//! ## The three ways a console is obtained, and why they are not interchangeable
//!
//! - **Attach to the parent's** (`AttachConsole(ATTACH_PARENT_PROCESS)`). Used when there is
//!   a terminal that launched us. Output lands in the window the user is already looking at,
//!   which is what makes `cargo run` behave as it always did. It fails harmlessly when the
//!   parent has no console — which is exactly the login case, and is how "silent at login"
//!   is decided: by circumstance, not by a flag that could be set wrong.
//! - **Allocate our own** (`AllocConsole`). Used when text is needed and there is no parent
//!   console — a double-clicked `--status` shortcut, say. Ours closes when we exit, so
//!   anything printed into it must be paused on: see [`Console::finish`].
//! - **Allocate our own even though a parent console exists.** Used only by `--set-key`, and
//!   the reason is a race, not a preference. A GUI-subsystem process returns the shell its
//!   prompt back immediately, so the shell is reading the keyboard at the same moment we
//!   are. Two readers on one console means the pasted key goes to whichever asked first,
//!   which is a coin toss that ends with an API key typed into a PowerShell prompt. A
//!   console nobody else holds cannot lose that race.
//!
//! ## Binding the standard handles by hand
//!
//! `AllocConsole` and `AttachConsole` are both documented as setting up the process's
//! standard handles, and for a GUI-subsystem process that is not something to rely on. A
//! missing binding does not fail loudly; Rust's standard library treats a write to an absent
//! stdout as a successful write of zero bytes, so the symptom is a command that runs
//! perfectly and prints nothing. [`bind_std_handles`] therefore opens `CONOUT$`/`CONIN$` and
//! sets them explicitly.
//!
//! It only does so for handles that were **absent at process start**. A handle that was
//! already there was inherited — `capture.exe --status > out.txt`, or the pipe form
//! `echo %KEY% | capture.exe --set-key` — and overwriting it would redirect the user's own
//! redirection back at a console.

/// What this run needs from a terminal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Need {
    /// Nothing. Print if a terminal happens to be there; be silent otherwise.
    ///
    /// The normal dictation run. At a login there is no parent console, so Capture is
    /// silent; started from a terminal it prints exactly as it always has.
    Incidental,
    /// Text the user is waiting to read. Get a console one way or another.
    Output,
    /// Text *and* a secret typed at the keyboard, which nothing else may be reading.
    Secret,
}

/// A console for the lifetime of this run.
#[derive(Debug)]
pub struct Console {
    /// Whether there is a console at all. False is the login path.
    present: bool,
    /// True when the console window belongs to this process and will close with it.
    ///
    /// The difference matters at exit and nowhere else: text in a window that vanishes on
    /// the same instruction that printed it was never shown to anyone.
    owned: bool,
}

impl Console {
    /// Report a failure that stops Capture starting, by whatever route can reach the user.
    ///
    /// The case this exists for is the first login after a machine is set up wrong — no key
    /// stored, no microphone permission. There is no console then, and the old code printed
    /// the reason and waited for an Enter that nobody would ever press: an invisible window
    /// holding an invisible message. A dialog box is the only thing a user who did not start
    /// this process by hand can possibly see.
    pub fn fatal(&self, message: &str) {
        eprintln!("\nCapture could not start: {message}");
        if self.present {
            self.finish();
        } else {
            imp::message_box("Capture could not start", message);
        }
    }

    /// Hold the window open if it is ours, so the last thing printed can be read.
    ///
    /// Crude, and correct: there is no way to ask Windows to leave a console open after its
    /// last process ends. Called on every exit path of a setup command, including the
    /// failing ones — a failure the user cannot read is the one they will report as "it did
    /// nothing".
    pub fn finish(&self) {
        if !self.owned {
            return;
        }
        println!("\nPress Enter to close this window.");
        let _ = std::io::stdin().read_line(&mut String::new());
    }
}

/// Obtain whatever console this run needs. Never fails: no console is a valid outcome.
pub fn init(need: Need) -> Console {
    let (present, owned) = imp::init(need);
    Console { present, owned }
}

#[cfg(windows)]
mod imp {
    use super::Need;
    use windows::Win32::Foundation::{GENERIC_READ, GENERIC_WRITE, HANDLE};
    use windows::Win32::Storage::FileSystem::{
        CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
    };
    use windows::Win32::System::Console::{
        ATTACH_PARENT_PROCESS, AllocConsole, AttachConsole, GetStdHandle, STD_ERROR_HANDLE,
        STD_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, SetStdHandle,
    };
    use windows::core::PCWSTR;

    /// Whether the process already has a usable handle for one of the three streams.
    ///
    /// A GUI-subsystem process launched from Explorer has none of them. One launched with a
    /// pipe or a file redirection has that one, and only that one. Read **before** any
    /// console is created, because creating one is what changes the answer.
    fn inherited(which: STD_HANDLE) -> bool {
        // SAFETY: asking for one of the process's own documented standard handles.
        match unsafe { GetStdHandle(which) } {
            Ok(h) => !h.is_invalid(),
            Err(_) => false,
        }
    }

    /// Returns `(a console exists, we own it)`.
    pub fn init(need: Need) -> (bool, bool) {
        // Snapshot first. Everything below either creates a console or does not, and both
        // change what GetStdHandle reports.
        let redirected = [
            inherited(STD_INPUT_HANDLE),
            inherited(STD_OUTPUT_HANDLE),
            inherited(STD_ERROR_HANDLE),
        ];

        let (present, owned) = match need {
            // `--set-key` with the key arriving down a pipe is the scripted form and wants
            // no window at all. Typed by hand it gets a console of its own, for the
            // two-readers race described in this module's docs.
            Need::Secret if !redirected[0] => {
                let owned = alloc();
                (owned, owned)
            }
            Need::Secret => (false, false),

            // Prefer the terminal the user is already looking at.
            Need::Output => {
                if attach_parent() {
                    (true, false)
                } else {
                    let owned = alloc();
                    (owned, owned)
                }
            }

            // The dictation run. A parent console if there is one; silence otherwise, which
            // is the login case and the entire reason this module exists.
            Need::Incidental => (attach_parent(), false),
        };

        bind_std_handles(&redirected);
        // A redirected stream is a place output can go even with no console behind it, so
        // `capture.exe --status > out.txt` from a scheduled job is not treated as silent.
        (present || redirected[1], owned)
    }

    /// The last resort when there is no console: a dialog box.
    pub fn message_box(title: &str, message: &str) {
        use windows::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};

        let text: Vec<u16> = message.encode_utf16().chain(std::iter::once(0)).collect();
        let caption: Vec<u16> = title.encode_utf16().chain(std::iter::once(0)).collect();
        // SAFETY: both strings are NUL-terminated and outlive the call. No owner window,
        // because at this point Capture has none: the failure being reported is the reason
        // no window was ever created.
        unsafe {
            MessageBoxW(
                None,
                PCWSTR(text.as_ptr()),
                PCWSTR(caption.as_ptr()),
                MB_OK | MB_ICONERROR,
            )
        };
    }

    fn attach_parent() -> bool {
        // SAFETY: ATTACH_PARENT_PROCESS is the documented pseudo-id for "whoever launched
        // me". Failure — no parent, or the parent has no console — is expected and is the
        // login path.
        unsafe { AttachConsole(ATTACH_PARENT_PROCESS) }.is_ok()
    }

    fn alloc() -> bool {
        // SAFETY: no arguments; fails only if this process already has a console, which the
        // callers above have established it does not.
        unsafe { AllocConsole() }.is_ok()
    }

    /// Point any stream that had no handle at the console device.
    ///
    /// `redirected` is the snapshot from before a console existed. A `true` entry means the
    /// user redirected that stream themselves and it must be left exactly as it is.
    fn bind_std_handles(redirected: &[bool; 3]) {
        if !redirected[0] {
            bind(STD_INPUT_HANDLE, "CONIN$", GENERIC_READ.0 | GENERIC_WRITE.0);
        }
        if !redirected[1] {
            bind(
                STD_OUTPUT_HANDLE,
                "CONOUT$",
                GENERIC_READ.0 | GENERIC_WRITE.0,
            );
        }
        if !redirected[2] {
            bind(
                STD_ERROR_HANDLE,
                "CONOUT$",
                GENERIC_READ.0 | GENERIC_WRITE.0,
            );
        }
    }

    /// Open the console device by name and install it as one of the standard handles.
    ///
    /// `CONIN$`/`CONOUT$` name the *current* console, whichever way we came by it, so this
    /// is the same call for an attached parent console and an allocated one. Read/write
    /// access on both is what the documentation asks for; a write-only `CONOUT$` is
    /// rejected by some console hosts.
    ///
    /// Every failure here is silent by design. There is no console to report a failure to
    /// acquire a console on, and a dictation utility must not refuse to start because it
    /// could not arrange to print.
    fn bind(which: STD_HANDLE, device: &str, access: u32) {
        let name: Vec<u16> = device.encode_utf16().chain(std::iter::once(0)).collect();
        // SAFETY: `name` is a valid NUL-terminated wide string that outlives the call, and
        // the remaining arguments are the documented constants for opening a console device.
        let handle = unsafe {
            CreateFileW(
                PCWSTR(name.as_ptr()),
                access,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                None,
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL,
                None,
            )
        };
        let Ok(handle) = handle else { return };
        if handle.is_invalid() {
            return;
        }
        // SAFETY: `handle` is a live handle to the console device. It is deliberately not
        // closed: it becomes the process's standard handle and lives until exit.
        let _ = unsafe { SetStdHandle(which, HANDLE(handle.0)) };
    }
}

#[cfg(not(windows))]
mod imp {
    use super::Need;

    /// A non-Windows build already has whatever terminal it was started with, and cannot
    /// create one. Unlike the platform stubs invariant 17 is about, reporting "a console is
    /// present and is not ours" here is the truth rather than a no-op dressed as success.
    pub fn init(_: Need) -> (bool, bool) {
        (true, false)
    }

    pub fn message_box(title: &str, message: &str) {
        eprintln!("{title}: {message}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unowned_console_is_not_paused_on() {
        // `finish` blocks on stdin. Under `cargo test` there is no console of our own, so
        // this must take the early return — a test suite that stops dead waiting for Enter
        // is the failure being guarded against.
        let console = Console {
            present: true,
            owned: false,
        };
        assert!(!console.owned);
        console.finish();
    }

    #[test]
    fn the_dictation_run_never_owns_a_console() {
        // The user-visible guarantee: at login there is no parent console, `Incidental`
        // allocates nothing, and so nothing appears on screen. If this ever returns an
        // owned console, a black window is back at every login.
        let console = init(Need::Incidental);
        assert!(
            !console.owned,
            "the normal run must never allocate a console window"
        );
    }
}
