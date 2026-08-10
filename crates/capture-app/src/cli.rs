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

use crate::startup;

/// What the command line asked for.
#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    /// Run normally: hook the key, open the microphone, show the tray icon.
    Run { force_preview: bool, deployment: Option<String> },
    /// A setup command ran to completion. The process should exit with this code.
    Exit(i32),
}

/// Parse and, for setup commands, execute. Returns what `main` should do next.
pub fn dispatch(args: &[String]) -> Command {
    if args.iter().any(|a| a == "--help" || a == "-h" || a == "/?") {
        print_help();
        return Command::Exit(0);
    }
    if args.iter().any(|a| a == "--set-key") {
        return Command::Exit(set_key());
    }
    if args.iter().any(|a| a == "--forget-key") {
        return Command::Exit(forget_key());
    }
    if args.iter().any(|a| a == "--install-startup") {
        return Command::Exit(install_startup());
    }
    if args.iter().any(|a| a == "--uninstall-startup") {
        return Command::Exit(uninstall_startup());
    }
    if args.iter().any(|a| a == "--status") {
        return Command::Exit(status());
    }

    Command::Run {
        force_preview: args.iter().any(|a| a == "--preview"),
        // Flags are filtered out, not just skipped, so that `--preview` is never mistaken
        // for a deployment name. The deployment lookup exits the process on an unrecognised
        // name, so getting this wrong would kill startup and look like the flag being broken.
        deployment: args.iter().find(|a| !a.starts_with('-')).cloned(),
    }
}

fn print_help() {
    println!("Capture — hold a key, speak, text appears where you were typing.\n");
    println!("  capture.exe                     run (this is the normal case)");
    println!("  capture.exe --set-key           store the Azure API key, once");
    println!("  capture.exe --forget-key        delete the stored key");
    println!("  capture.exe --install-startup   start Capture when you log in");
    println!("  capture.exe --uninstall-startup stop starting at login");
    println!("  capture.exe --status            show what is set up");
    println!("  capture.exe --preview           show text for approval before inserting it");
    println!("  capture.exe <deployment>        run against a named audio deployment\n");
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
        Ok(command) => {
            println!("Capture will start when you log in:\n  {command}");
            println!("Turn it off here, or in Task Manager → Startup apps.");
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
fn status() -> i32 {
    match secret::read(AZURE_KEY_TARGET) {
        Ok(k) => println!("  key       stored ({} characters)", k.chars().count()),
        Err(secret::SecretError::NotFound) => {
            println!("  key       NOT SET — run `capture.exe --set-key`")
        }
        Err(e) => println!("  key       unreadable: {e}"),
    }
    match startup::current() {
        Some(cmd) => println!("  startup   on  → {cmd}"),
        None => println!("  startup   off — run `capture.exe --install-startup`"),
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
    let read = std::io::stdin().read_line(&mut line).map_err(|e| e.to_string());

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
    std::io::stdin().read_line(&mut line).map_err(|e| e.to_string())?;
    Ok(line)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn no_arguments_means_run() {
        assert_eq!(
            dispatch(&args(&[])),
            Command::Run { force_preview: false, deployment: None }
        );
    }

    #[test]
    fn a_bare_argument_is_a_deployment_name() {
        assert_eq!(
            dispatch(&args(&["whisper"])),
            Command::Run { force_preview: false, deployment: Some("whisper".into()) }
        );
    }

    #[test]
    fn a_flag_is_never_read_as_a_deployment_name() {
        // The bug this prevents: `--preview` reaching the deployment lookup, which exits the
        // process on an unknown name — so the flag would look like it crashed Capture.
        assert_eq!(
            dispatch(&args(&["--preview"])),
            Command::Run { force_preview: true, deployment: None }
        );
    }

    #[test]
    fn a_flag_and_a_deployment_can_be_combined_in_either_order() {
        let expected = Command::Run { force_preview: true, deployment: Some("whisper".into()) };
        assert_eq!(dispatch(&args(&["--preview", "whisper"])), expected);
        assert_eq!(dispatch(&args(&["whisper", "--preview"])), expected);
    }

    #[test]
    fn help_exits_cleanly_without_running() {
        assert_eq!(dispatch(&args(&["--help"])), Command::Exit(0));
        assert_eq!(dispatch(&args(&["-h"])), Command::Exit(0));
    }

    #[test]
    fn status_reports_without_changing_anything() {
        // `--status` is safe to run at any time; it must never be parsed as a deployment.
        assert_eq!(dispatch(&args(&["--status"])), Command::Exit(0));
    }
}
