//! The one-time setup commands: store the key, register for login, and report status.
//!
//! Everything here runs and exits. None of it is part of dictating — it exists so that a
//! first run does not require editing a file, and so that "is this thing set up?" has an
//! answer that is not "try dictating and see".
//!
//! ## Why setup lives in the same binary
//!
//! A separate `capture-setup.exe` would be tidier and is what a real installer will
//! eventually do. One binary is better for now: `--set-key` must write to the same
//! credential target the dictation path reads, and `--install-startup` must register the
//! path of the very executable that will be launched. Both are exactly right by construction
//! when it is one file, and both are a chance to drift when it is two.

use capture_core::secret::{self, AZURE_KEY_TARGET};

use crate::console::Need;
use crate::startup;

/// What the command line asked for.
///
/// Parsing is separated from doing since Capture became a GUI-subsystem binary. It has no
/// console unless it asks for one, and what it needs — none, one to print into, or one
/// nobody else is reading a secret from — is a property of the command. So the command has
/// to be known before any of it runs, which it was not when this was one `dispatch`.
#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    /// Run normally: hook the key, open the microphone, show the tray icon.
    Run {
        force_preview: bool,
        deployment: Option<String>,
        /// `--console`: force a terminal for the latency summary even at a login.
        console: bool,
    },
    /// A one-time setup command, not yet run.
    Setup(Setup),
}

/// The commands that run and exit, before anything opens a microphone or hooks the keyboard.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum Setup {
    Help,
    SetKey,
    ForgetKey,
    InstallStartup,
    UninstallStartup,
    Status,
    Queue,
}

impl Command {
    /// What this command needs from a terminal. See `crate::console`.
    pub fn console_need(&self) -> Need {
        match self {
            // The key is typed in. Nothing else may be reading the same keyboard.
            Command::Setup(Setup::SetKey) => Need::Secret,
            // Every other setup command exists to be read.
            Command::Setup(_) => Need::Output,
            // `--console` is the escape hatch that keeps `PRODUCT.md` §2's latency budget
            // measurable when Capture is started any way other than from a terminal.
            Command::Run { console: true, .. } => Need::Output,
            // The login path. Silence, which is the point of the whole change.
            Command::Run { .. } => Need::Incidental,
        }
    }
}

/// Work out what was asked for. Executes nothing.
pub fn parse(args: &[String]) -> Command {
    let setup = if args.iter().any(|a| a == "--help" || a == "-h" || a == "/?") {
        Some(Setup::Help)
    } else if args.iter().any(|a| a == "--set-key") {
        Some(Setup::SetKey)
    } else if args.iter().any(|a| a == "--forget-key") {
        Some(Setup::ForgetKey)
    } else if args.iter().any(|a| a == "--install-startup") {
        Some(Setup::InstallStartup)
    } else if args.iter().any(|a| a == "--uninstall-startup") {
        Some(Setup::UninstallStartup)
    } else if args.iter().any(|a| a == "--queue") {
        Some(Setup::Queue)
    } else if args.iter().any(|a| a == "--status") {
        Some(Setup::Status)
    } else {
        None
    };

    match setup {
        Some(s) => Command::Setup(s),
        None => Command::Run {
            force_preview: args.iter().any(|a| a == "--preview"),
            console: args.iter().any(|a| a == "--console"),
            // Flags are filtered out, not just skipped, so that `--preview` is never
            // mistaken for a deployment name. The deployment lookup exits the process on an
            // unrecognised name, so getting this wrong would kill startup and look like the
            // flag being broken.
            deployment: args.iter().find(|a| !a.starts_with('-')).cloned(),
        },
    }
}

/// Run a setup command. Returns the process exit code.
pub fn execute(setup: Setup) -> i32 {
    match setup {
        Setup::Help => {
            print_help();
            0
        }
        Setup::SetKey => set_key(),
        Setup::ForgetKey => forget_key(),
        Setup::InstallStartup => install_startup(),
        Setup::UninstallStartup => uninstall_startup(),
        Setup::Status => status(),
        Setup::Queue => queue_status(),
    }
}

fn queue_status() -> i32 {
    let result = capture_core::queue::Queue::default_path()
        .and_then(|path| capture_core::queue::Queue::attach(path).list());
    match result {
        Ok(items) => {
            println!(
                "{} saved recording(s). Recovery never uploads or pastes automatically.",
                items.len()
            );
            for item in items {
                println!(
                    "{} {:?} {}{}",
                    item.id,
                    item.status,
                    item.app,
                    if item.incomplete { " (incomplete)" } else { "" }
                );
                if let Some(error) = item.error {
                    println!("  {error}");
                }
            }
            println!(
                "Tray ? Recover next saved recording; focus destination and press the dictate hotkey. Dismiss explicitly discards."
            );
            0
        }
        Err(e) => {
            eprintln!("Cannot inspect saved recordings: {e}");
            1
        }
    }
}

fn print_help() {
    println!("Capture — hold a key, speak, text appears where you were typing.\n");
    println!("  capture.exe                     run (this is the normal case)");
    println!("  capture.exe --set-key           store the Azure API key, once");
    println!("  capture.exe --forget-key        delete the stored key");
    println!("  capture.exe --install-startup   start Capture when you log in");
    println!("  capture.exe --uninstall-startup stop starting at login");
    println!("  capture.exe --queue             list saved recordings without uploading");
    println!("  capture.exe --status            show what is set up");
    println!("  capture.exe --preview           show text for approval before inserting it");
    println!("  capture.exe --console           run with a terminal, showing the timings");
    println!("  capture.exe <deployment>        run against a named audio deployment\n");
    println!("Capture normally runs with no window at all: the microphone icon next to the");
    println!("clock is the whole of it. Right-click it to pause or quit.\n");
    println!("The key is stored in Windows Credential Manager under `{AZURE_KEY_TARGET}`.");
}

/// Prompt for the key and store it.
///
/// Reads from stdin with echo disabled where the platform allows it. An API key typed into a
/// terminal otherwise stays in that window's scrollback and, depending on the terminal, in a
/// saved session — which would make storing it encrypted a half-measure.
fn set_key() -> i32 {
    println!("Paste the Azure API key and press Enter. It will not be shown.");

    let key = match read_secret_line() {
        Ok(k) => k,
        Err(e) => {
            eprintln!("could not read the key: {e}");
            return 1;
        }
    };
    let key = key.trim();
    if key.is_empty() {
        eprintln!("nothing entered — no change made.");
        return 1;
    }

    match secret::write(AZURE_KEY_TARGET, key) {
        Ok(()) => {
            // Confirm by reading it back rather than by trusting the write. This is a
            // one-time setup step whose failure surfaces much later as a 401 during a
            // dictation, which is the worst possible place to discover it.
            match secret::read(AZURE_KEY_TARGET) {
                Ok(back) if back == key => {
                    println!("Key stored in Windows Credential Manager as `{AZURE_KEY_TARGET}`.");
                    println!("You can see and delete it in Control Panel → Credential Manager.");
                    0
                }
                Ok(_) => {
                    eprintln!("the key was written but read back differently — not usable.");
                    1
                }
                Err(e) => {
                    eprintln!("the key was written but could not be read back: {e}");
                    1
                }
            }
        }
        Err(e) => {
            eprintln!("could not store the key: {e}");
            1
        }
    }
}

fn forget_key() -> i32 {
    match secret::delete(AZURE_KEY_TARGET) {
        Ok(()) => {
            println!("Stored key deleted.");
            0
        }
        Err(secret::SecretError::NotFound) => {
            println!("There was no stored key. Nothing to delete.");
            0
        }
        Err(e) => {
            eprintln!("could not delete the key: {e}");
            1
        }
    }
}

fn install_startup() -> i32 {
    match startup::install() {
        Ok(path) => {
            println!("Capture will start when you log in.");
            println!("  shortcut  {}", path.display());
            println!("Turn it off in Task Manager → Startup apps, by deleting that file, or");
            println!("by running `capture.exe --uninstall-startup`.");
            0
        }
        Err(e) => {
            eprintln!("could not register for startup: {e}");
            1
        }
    }
}

fn uninstall_startup() -> i32 {
    match startup::uninstall() {
        Ok(()) => {
            println!("Capture will no longer start at login.");
            0
        }
        Err(e) => {
            eprintln!("could not remove the startup entry: {e}");
            1
        }
    }
}

/// Report setup state without revealing the key.
///
/// Prints whether a key is stored and how long it is — never any part of it. The length is
/// enough to tell a real key from an empty string or a truncated paste, which is the actual
/// question someone runs this to answer.
///
/// The startup lines distinguish three states, not two. "Registered but pointing at an
/// executable that no longer exists" is invisible to the user — Capture just does not appear
/// one morning — and it has a different fix from "never registered". Saying `off` for both
/// is what made the original disappearance take days to notice.
fn status() -> i32 {
    match secret::read(AZURE_KEY_TARGET) {
        Ok(k) => println!("  key       stored ({} characters)", k.chars().count()),
        Err(secret::SecretError::NotFound) => {
            println!("  key       NOT SET — run `capture.exe --set-key`")
        }
        Err(e) => println!("  key       unreadable: {e}"),
    }

    let registration = startup::current();
    match &registration.shortcut {
        Some(s) if s.target_exists => {
            println!("  startup   on");
            println!("            shortcut {}", s.path.display());
            println!("            runs     {}", s.target.display());
        }
        Some(s) => {
            println!("  startup   BROKEN — registered, but it will not start");
            println!("            shortcut {}", s.path.display());
            println!(
                "            runs     {}  <- this file is gone",
                s.target.display()
            );
            println!("            fix      rebuild, then `capture.exe --install-startup`");
        }
        None => println!("  startup   off — run `capture.exe --install-startup`"),
    }
    // Surfaced rather than cleaned up silently. If a machine still has one of these, both it
    // and the shortcut would launch a copy, and two copies inject every dictation twice.
    if let Some(old) = &registration.legacy_run {
        println!("  warning   an old registry startup entry is still present:");
        println!("            {old}");
        println!("            run `capture.exe --install-startup` to remove it");
    }
    0
}

/// Read one line from stdin without echoing it.
#[cfg(windows)]
fn read_secret_line() -> Result<String, String> {
    use windows::Win32::System::Console::{
        CONSOLE_MODE, ENABLE_ECHO_INPUT, GetConsoleMode, GetStdHandle, STD_INPUT_HANDLE,
        SetConsoleMode,
    };

    // SAFETY: requesting the process's own standard input handle.
    let handle = unsafe { GetStdHandle(STD_INPUT_HANDLE) }.map_err(|e| e.to_string())?;

    let mut mode = CONSOLE_MODE::default();
    // If stdin is a pipe or a file rather than a console, GetConsoleMode fails. That is a
    // legitimate way to run this (`echo $key | capture.exe --set-key`), so fall through to
    // reading normally rather than refusing — there is no echo to suppress in that case.
    // SAFETY: `handle` is valid and `mode` is a valid writable out-parameter.
    let is_console = unsafe { GetConsoleMode(handle, &mut mode) }.is_ok();

    if is_console {
        // SAFETY: `handle` is valid; clearing one documented flag from the mode just read.
        let _ = unsafe { SetConsoleMode(handle, mode & !ENABLE_ECHO_INPUT) };
    }

    let mut line = String::new();
    let read = std::io::stdin()
        .read_line(&mut line)
        .map_err(|e| e.to_string());

    if is_console {
        // Restore the original mode on every path, including the error one. Leaving a
        // terminal with echo off is the kind of breakage the user has to close the window
        // to escape.
        // SAFETY: `handle` is valid and `mode` is the value read from it above.
        let _ = unsafe { SetConsoleMode(handle, mode) };
        // The user's Enter was swallowed along with the echo, so the next output would
        // otherwise print on the prompt's line.
        println!();
    }

    read?;
    Ok(line)
}

#[cfg(not(windows))]
fn read_secret_line() -> Result<String, String> {
    // Echo suppression is Windows-only here, and invariant 17 says that must be visible
    // rather than silent: the caller is about to type a secret.
    eprintln!("warning: input will be visible on this platform.");
    let mut line = String::new();
    std::io::stdin()
        .read_line(&mut line)
        .map_err(|e| e.to_string())?;
    Ok(line)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    fn run(force_preview: bool, deployment: Option<&str>, console: bool) -> Command {
        Command::Run {
            force_preview,
            console,
            deployment: deployment.map(|d| d.to_string()),
        }
    }

    #[test]
    fn no_arguments_means_run() {
        assert_eq!(parse(&args(&[])), run(false, None, false));
    }

    #[test]
    fn a_bare_argument_is_a_deployment_name() {
        assert_eq!(
            parse(&args(&["whisper"])),
            run(false, Some("whisper"), false)
        );
    }

    #[test]
    fn a_flag_is_never_read_as_a_deployment_name() {
        // The bug this prevents: `--preview` reaching the deployment lookup, which exits the
        // process on an unknown name — so the flag would look like it crashed Capture.
        assert_eq!(parse(&args(&["--preview"])), run(true, None, false));
        assert_eq!(parse(&args(&["--console"])), run(false, None, true));
    }

    #[test]
    fn a_flag_and_a_deployment_can_be_combined_in_either_order() {
        let expected = run(true, Some("whisper"), false);
        assert_eq!(parse(&args(&["--preview", "whisper"])), expected);
        assert_eq!(parse(&args(&["whisper", "--preview"])), expected);
    }

    #[test]
    fn help_is_recognised_without_being_run() {
        // Parsing no longer executes. The separation is what lets `main` decide whether this
        // run needs a console *before* anything tries to print into one.
        assert_eq!(parse(&args(&["--help"])), Command::Setup(Setup::Help));
        assert_eq!(parse(&args(&["-h"])), Command::Setup(Setup::Help));
    }

    #[test]
    fn status_is_recognised_and_never_read_as_a_deployment() {
        assert_eq!(parse(&args(&["--status"])), Command::Setup(Setup::Status));
    }

    #[test]
    fn the_ordinary_run_asks_for_no_console() {
        // The user-visible promise of this whole change: log in, get a tray icon, get no
        // black window. If this ever stops being `Incidental`, the window is back.
        assert_eq!(parse(&args(&[])).console_need(), Need::Incidental);
        assert_eq!(parse(&args(&["whisper"])).console_need(), Need::Incidental);
        assert_eq!(
            parse(&args(&["--preview"])).console_need(),
            Need::Incidental
        );
    }

    #[test]
    fn setup_commands_and_console_runs_ask_for_one() {
        assert_eq!(parse(&args(&["--status"])).console_need(), Need::Output);
        assert_eq!(parse(&args(&["--help"])).console_need(), Need::Output);
        assert_eq!(
            parse(&args(&["--install-startup"])).console_need(),
            Need::Output
        );
        assert_eq!(parse(&args(&["--console"])).console_need(), Need::Output);
    }

    #[test]
    fn setting_the_key_asks_for_a_console_of_its_own() {
        // Not `Output`, and the difference is not cosmetic. A GUI-subsystem process hands
        // the shell its prompt back straight away, so attaching to the shell's console
        // would leave two readers on one keyboard while an API key is being pasted.
        assert_eq!(parse(&args(&["--set-key"])).console_need(), Need::Secret);
    }
}
