//! Capture: hold a key, speak, and text appears in the window you were already in.
//!
//! This is the shipped binary. It began as `dictate.rs`, Phase 1's end-to-end harness, and
//! each phase since has extended it: it demonstrated G2 (speech reaches the right window or
//! does not land at all), produced the measurement behind §2's latency revision of
//! 2026-07-29, drives the Phase 3 overlay, and runs the Phase 4 transform.
//!
//! ## Why it moved here
//!
//! It lived in `capture-core/examples` until Phase 3, then in `capture-overlay/examples`
//! until the app shell landed. Both moves were moves, not copies — two harnesses drift, and
//! drift is the failure mode `CLAUDE.md` opens by warning about.
//!
//! It became a binary rather than staying an example for one concrete reason: an example
//! only runs under `cargo`, in a terminal, in a checkout. A tray utility has to survive a
//! double-click and a login. The immediate casualty of that was the API key, which used to
//! come from `AZURE_API_KEY` set by `load-env.cmd` — a script that sets a variable inside
//! *one* command window and reaches nothing started from Explorer. See
//! `capture_core::secret` for what replaced it.
//!
//! `capture-core` keeps its own smaller examples (`mic_check`, `stt_check`, `keyprobe`),
//! which is what still demonstrates that the core is usable with no UI present.
//!
//! ## Running it
//!
//! In **release**. A debug build's resampling and encoding are an order of magnitude
//! slower than shipped code, so debug latency figures describe nothing a user would
//! experience:
//!
//! ```text
//! cargo run --release -p capture-app
//! ```
//!
//! Once built, `target\release\capture.exe` runs on its own with no terminal and no
//! checkout. First run needs the key stored once:
//!
//! ```text
//! capture.exe --set-key
//! capture.exe --install-startup
//! ```
//!
//! An optional bare argument names an audio deployment from `capture_core::stt::models`, so
//! the ones on the resource can be compared without a rebuild:
//!
//! ```text
//! cargo run --release -p capture-app -- whisper
//! ```
//!
//! ## The console, and why it is now conditional
//!
//! This was a console-subsystem binary until launch-at-login started working, at which point
//! the cost of that decision arrived: a black terminal appeared at every login, on top of
//! whatever the user was doing, saying "hold the key and speak". A tray utility that does
//! that is one the user turns off, and the whole product depends on it being there.
//!
//! So `#![windows_subsystem = "windows"]` is on, and [`console`] hands a terminal to the
//! runs that need one. The instrumentation requirement it used to serve is not dropped:
//! started from a terminal, Capture still attaches to it and prints exactly as before, so
//! `cargo run --release -p capture-app` is unchanged and `PRODUCT.md` §2's latency summary
//! is still measured every time anyone develops against it. `--console` forces one when
//! Capture is started some other way. Only the login path is silent, and that is decided by
//! circumstance — no parent console to attach to — rather than by a flag someone could set
//! wrong.
//!
//! Phase 7's diagnostics pane is still what replaces printing altogether.

// No console window unless this run asks for one. See the section above, and `console`.
#![cfg_attr(windows, windows_subsystem = "windows")]

mod cli;
mod console;
mod session;
mod single;
mod startup;
mod tray;

use capture_core::stt::AzureTranscriber;
use capture_core::target::TargetIdentity;
use capture_core::transform::{AzureRefiner, Pipeline, Snippets, Vocabulary};

fn main() {
    // Parsing first, and it executes nothing. What this run needs from a terminal depends
    // on which command it is, and Capture has no console until it asks for one — so the
    // question has to be answered before a single line is printed.
    let args: Vec<String> = std::env::args().skip(1).collect();
    let command = cli::parse(&args);
    let console = console::init(command.console_need());

    // Setup commands (`--set-key`, `--install-startup`, `--status`) run and exit here,
    // before anything opens a microphone or hooks the keyboard.
    let (force_preview, deployment) = match command {
        cli::Command::Setup(setup) => {
            let code = cli::execute(setup);
            console.finish();
            std::process::exit(code);
        }
        cli::Command::Run {
            force_preview,
            deployment,
            ..
        } => (force_preview, deployment),
    };

    // One Capture per user. Second copies exit quietly and with a success code: the user
    // asked for Capture to be running, and it is. Saying nothing is right at a login and
    // wrong when they double-clicked the exe wondering why nothing happened, which is why
    // it still prints — into a terminal if there is one, and into nothing if not.
    let _instance = match single::acquire() {
        Ok(Some(instance)) => instance,
        Ok(None) => {
            println!("Capture is already running — look for the microphone icon by the clock.");
            console.finish();
            std::process::exit(0);
        }
        // Not fatal. Failing to *check* is not evidence of a second copy, and refusing to
        // start over a failed check would be a worse outcome than the duplicate it guards
        // against.
        Err(e) => {
            eprintln!("  could not check for another copy of Capture: {e}");
            single::Instance::unchecked()
        }
    };

    if let Err(e) = run(force_preview, deployment) {
        console.fatal(&e.to_string());
        std::process::exit(1);
    }
}

fn run(force_preview: bool, deployment: Option<String>) -> Result<(), Box<dyn std::error::Error>> {
    capture_overlay::set_process_dpi_aware();
    let transcriber = match deployment {
        None => AzureTranscriber::from_env()?,
        Some(name) => {
            let d = capture_core::stt::azure_audio_deployment(&name)
                .ok_or_else(|| format!("unknown deployment `{name}`"))?;
            AzureTranscriber::from_env_with_deployment(d)?
        }
    };
    let pipeline = load_pipeline();
    let refiner = AzureRefiner::from_env().ok();
    println!(
        "Startup: {}",
        if startup::current().will_start() {
            "on"
        } else {
            "off"
        }
    );
    session::run(transcriber, pipeline, refiner, force_preview, LIVE_TEXT_DEFAULT)
}

/// Whether the near-live words are shown in the overlay while the key is held.
///
/// **This belongs in the Phase 6 Settings struct (invariant 14), not here.** It is a constant
/// for the same reason [`PREVIEW_BY_DEFAULT`] is: there is no settings store yet. Until there
/// is, the tray item changes it for the running session only, and each launch starts from
/// this value. On by default because the point is that you can see you are being heard, and
/// the feature turns itself off when the deployment's request limit is too low for it.
///
/// Display only. The text that is typed always comes from the single full transcription at
/// key release.
const LIVE_TEXT_DEFAULT: bool = true;

/// Applications that get §5.4's preview by default.
///
/// **This list belongs in settings (Phase 6, §8.2's Apps tab), not in a harness.** It is
/// here because there is no settings store yet and a hardcoded default is honest about
/// that, where a new `capture-core` module for one list that Phase 6 deletes would not be.
///
/// §5.4 names `wt.exe`, `powershell.exe`, `cmd.exe` and ssh. That list is **not** what to
/// match on, and checking rather than copying it is the point: these are compared against
/// `TargetIdentity::exe`, which is the image name of the process that *owns the window*.
/// For Windows Terminal that is `windowsterminal.exe` — `wt.exe` is a launcher stub that
/// owns no window, so §5.4's spelling would have matched nothing, silently, forever.
/// Verified by enumerating window-owning processes on this machine.
///
/// The classic-console entries below are **not** verified: modern Windows hosts those
/// windows through `conhost.exe`/`openconsole.exe`, and which process ends up owning the
/// HWND varies. They are included because a false positive here costs a confirmation step
/// and a false negative costs the guarantee. The harness prints the exe on every dictation
/// (`▶ recording — target: ...`), which is how any of these get confirmed.
const PREVIEW_BY_DEFAULT: &[&str] = &[
    "windowsterminal.exe", // verified: owns the window for Windows Terminal
    "wt.exe",              // §5.4's spelling; kept in case a configuration does own a window
    "powershell.exe",      // unverified
    "pwsh.exe",            // unverified
    "cmd.exe",             // unverified
    "conhost.exe",         // unverified; the classic console host
    "openconsole.exe",     // unverified; Windows Terminal's console host
];

/// Whether this dictation should be previewed before it is injected (§5.4).
fn wants_preview(target: &TargetIdentity, forced: bool) -> bool {
    forced || PREVIEW_BY_DEFAULT.contains(&target.exe.as_str())
}

/// Builds the transform pipeline from optional env-named files.
///
/// `CAPTURE_VOCAB` and `CAPTURE_SNIPPETS` name plain-text files. Absent means empty.
/// Unreadable means empty with a printed warning — refuse-to-start is the wrong failure
/// for a personal dictionary the user can fix later.
fn load_pipeline() -> Pipeline {
    Pipeline {
        vocab: load_vocab(),
        snippets: load_snippets(),
        policy: Default::default(),
    }
}

fn load_vocab() -> Vocabulary {
    match read_env_file("CAPTURE_VOCAB") {
        None => Vocabulary::default(),
        Some(contents) => Vocabulary::parse(&contents),
    }
}

fn load_snippets() -> Snippets {
    match read_env_file("CAPTURE_SNIPPETS") {
        None => Snippets::default(),
        Some(contents) => Snippets::parse(&contents),
    }
}

/// Reads the file named by `var`, or returns `None` when the var is unset or unreadable.
fn read_env_file(var: &str) -> Option<String> {
    let path = match std::env::var(var) {
        Ok(p) if !p.is_empty() => p,
        _ => return None,
    };
    match std::fs::read_to_string(&path) {
        Ok(contents) => Some(contents),
        Err(e) => {
            eprintln!("  ⚠ {var}={path} unreadable ({e}) — continuing with empty");
            None
        }
    }
}
