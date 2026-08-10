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
//! ## The console is deliberately kept
//!
//! There is no `#![windows_subsystem = "windows"]`. A tray utility normally suppresses its
//! console, and this one will — but not before the per-stage latency summary and the
//! transform diagnostics have somewhere to go. `PRODUCT.md` §2 sets p50 and p95 targets and
//! `CLAUDE.md` requires them instrumented and visible from Phase 0; silently dropping that
//! output to look tidier is the worse trade while Capture is still being measured. Phase 7's
//! diagnostics pane is what earns the right to hide the window.

mod cli;
mod startup;
mod tray;

use std::sync::mpsc::RecvTimeoutError;
use std::time::{Duration, Instant};

use capture_core::audio::{AudioEngine, DEFAULT_PREROLL, DefaultInputDevice, MonoAudio, Outcome};
use capture_core::hotkey::{Binding, HotkeyHook};
use capture_core::inject::{Injection, Method, inject};
use capture_core::metrics::{Counters, Latencies, Stage, Timeline};
use capture_core::ptt::{Action, Event};
use capture_core::stt::{AzureTranscriber, Transcriber};
use capture_core::target::TargetIdentity;
use capture_core::transform::{
    AzureRefiner, Pipeline, RefineOutcome, SignalContext, Snippets, TextRefiner, Vocabulary,
    detect, should_refine,
};
use capture_overlay::{Overlay, OverlayEvent, OverlayState};

/// How long the harness waits for a hotkey action before looping.
///
/// Short, because the loop is also what feeds the overlay's level meter. At 250 ms the
/// meter updated four times a second and looked broken; the window redraws itself at
/// ~33 Hz and wants fresh numbers at about that rate.
const POLL: Duration = Duration::from_millis(25);

fn main() {
    if let Err(e) = run() {
        eprintln!("\nCapture could not start: {e}");
        // A double-clicked exe gets its own console window, and that window closes the
        // instant this process exits — taking the reason with it. The most likely first-run
        // failure is exactly this path (no key stored yet), so the message has to survive
        // long enough to be read. Waiting for Enter is crude and works everywhere.
        eprintln!("\nPress Enter to close.");
        let _ = std::io::stdin().read_line(&mut String::new());
        std::process::exit(1);
    }
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    // Before any window exists, including the hotkey hook's. DPI awareness is a
    // process-wide property fixed by the first thing that depends on it, so doing this
    // later would leave the overlay correctly scaled and everything else silently wrong.
    capture_overlay::set_process_dpi_aware();

    // Setup commands (`--set-key`, `--install-startup`, `--status`) run and exit here,
    // before anything opens a microphone or hooks the keyboard. Parsing lives in `cli` so
    // that flags and deployment names cannot be confused for one another — see its tests.
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (force_preview, deployment) = match cli::dispatch(&args) {
        cli::Command::Exit(code) => std::process::exit(code),
        cli::Command::Run { force_preview, deployment } => (force_preview, deployment),
    };

    // An optional deployment name, so the two audio deployments on the resource can be
    // compared without a rebuild. The name is resolved against the config table rather
    // than passed through, so an unknown one fails here instead of as a 404 per dictation.
    let transcriber = match deployment {
        None => AzureTranscriber::from_env()?,
        Some(name) => {
            let Some(d) = capture_core::stt::azure_audio_deployment(&name) else {
                let known: Vec<&str> =
                    capture_core::stt::AZURE_AUDIO_DEPLOYMENTS.iter().map(|d| d.name).collect();
                eprintln!("unknown deployment `{name}`. Known: {}", known.join(", "));
                std::process::exit(2);
            };
            AzureTranscriber::from_env_with_deployment(d)?
        }
    };
    let binding = Binding::dictate_default();
    // Phase 4a: word list and snippets live in plain files named by env vars. Types are
    // owned by `capture-core`; reading the files is the harness's job until Phase 6's
    // settings store replaces this caller. Absent or unreadable → empty, not a hard stop:
    // a missing personal dictionary must not prevent Capture from starting.
    let pipeline = load_pipeline();
    // Phase 4b: same Azure key as transcription. Failure here is soft — dictation still
    // works with deterministic cleanup only (RefineOutcome::Disabled).
    let refiner = match AzureRefiner::from_env() {
        Ok(r) => Some(r),
        Err(e) => {
            eprintln!("  refine off at startup: {e}");
            None
        }
    };

    let mut engine = AudioEngine::start(Box::new(DefaultInputDevice::new()), DEFAULT_PREROLL)?;
    let format = engine.format();
    let (hook, actions) = HotkeyHook::install(binding)?;
    let (overlay, overlay_events) = Overlay::spawn()?;

    // The tray is the only always-visible part of Capture and the only way to quit it, so a
    // failure to create it is fatal rather than degraded. Running on with a keyboard hook
    // installed, no window, and no menu would leave Task Manager as the exit path.
    let (tray, tray_commands) = tray::start().map_err(|e| format!("tray icon: {e}"))?;

    println!("Capture — Phase 4b harness");
    println!("  device      {} Hz, {} channels", format.sample_rate, format.channels);
    println!("  transcriber Azure deployment `{}`", transcriber.name());
    println!("  hold        {binding}   (double-tap to lock, Esc while held to cancel)");
    println!("  overlay     bottom-centre of the focused monitor, while recording");
    describe_pipeline(&pipeline);
    match &refiner {
        Some(r) => println!("  refine      {} ({:?})", r.name(), r.deployment().route),
        None => println!("  refine      off"),
    }
    if force_preview {
        println!("  preview     forced ON for every application (--preview)");
    } else {
        println!("  preview     terminals only ({}); --preview forces it", PREVIEW_BY_DEFAULT[0]);
    }
    println!("  startup     {}", if startup::current().is_some() { "on" } else { "off — run --install-startup" });
    println!("  tray        right-click the Capture icon to pause or quit");
    println!("  quit        tray menu, or Ctrl+C here\n");
    println!("Click into the window you want text to land in, then hold the key and speak.");

    // Bound at hotkey-down and re-verified before injection. Holding it here, rather than
    // re-reading focus at the end, is the whole of G2 (§4.2).
    let mut target: Option<TargetIdentity> = None;
    // Resampling happens inside the sink, on the consumer thread, while the user is still
    // speaking. By key release there is nothing left to convert — which is why
    // `Stage::Resample` below now measures a hand-off rather than 4.6 million samples of
    // filtering.
    let mut audio: Option<MonoAudio> = None;
    let mut started: Option<Instant> = None;
    let mut latencies = Latencies::new();
    let mut counters = Counters::new();
    // When the previous dictation finished. Printed alongside the transcription time
    // because the HTTP connection pool has an idle timeout: whether a dictation reused a
    // warm connection or paid for a new proxy tunnel and TLS handshake depends on this
    // gap, and without it the two cases are indistinguishable in the output.
    let mut last_finished: Option<Instant> = None;
    // A dictation the user still has to decide about, kept until they do (§7.6: "hold the
    // text"). One slot, not a queue: a second dictation replaces the first, which is a real
    // hole — §7.6 also says "and keep it in history", and the durable version of this is
    // Phase 5's spool. The replacement is announced rather than silent, because losing
    // something the user was told was being held is exactly the kind of thing that should
    // not happen quietly.
    let mut held: Option<Held> = None;

    loop {
        let action = match actions.recv_timeout(POLL) {
            Ok(a) => a,
            Err(RecvTimeoutError::Timeout) => {
                // The timeout is the level meter's heartbeat. The overlay redraws on its
                // own timer and reads whatever the latest value is, so a missed tick shows
                // a slightly stale level rather than stalling anything.
                if engine.is_recording() {
                    overlay.set_level(engine.level());
                }
                // The same tick drains the overlay's own events. `std::sync::mpsc` has no
                // select, and at a 25 ms poll a click is answered fast enough that no one
                // could tell the difference from a blocking wait.
                while let Ok(event) = overlay_events.try_recv() {
                    on_overlay_event(
                        event,
                        &overlay,
                        &mut held,
                        &transcriber,
                        &pipeline,
                        refiner.as_ref().map(|r| r as &dyn TextRefiner),
                        &mut counters,
                        force_preview,
                    );
                }

                // The tray menu shares this tick for the same reason the overlay does:
                // `std::sync::mpsc` has no select, and 25 ms is faster than anyone can
                // notice between releasing a menu item and seeing it take effect.
                let mut quitting = false;
                while let Ok(command) = tray_commands.try_recv() {
                    match command {
                        tray::TrayCommand::Pause | tray::TrayCommand::Resume => {
                            // The tray owns the paused state — it is what draws the menu
                            // item and the tooltip — so this reads the command rather than
                            // keeping a second copy here that could disagree with it.
                            let paused = command == tray::TrayCommand::Pause;
                            // Pause goes through the hook rather than through a flag checked
                            // here. The state machine has to know: a pause while the key is
                            // physically held must not leave it believing a recording is
                            // still in progress, and `Resume` re-syncs to the physical key
                            // so an auto-repeat is not read as a fresh press.
                            if let Err(e) =
                                hook.post(if paused { Event::Pause } else { Event::Resume })
                            {
                                eprintln!("could not {} the hook: {e}",
                                    if paused { "pause" } else { "resume" });
                            }
                            tray.set_paused(paused);
                            println!("{}", if paused {
                                "⏸ paused — the hotkey is ignored until you resume"
                            } else {
                                "▶ resumed"
                            });
                        }
                        tray::TrayCommand::Quit => {
                            println!("quitting from the tray menu");
                            quitting = true;
                        }
                    }
                }
                if quitting {
                    break;
                }
                continue;
            }
            Err(RecvTimeoutError::Disconnected) => break,
        };

        match action {
            Action::StartCapture => {
                // A new dictation displaces any held one. §7.6 wants it kept in history
                // instead, which needs Phase 5's spool; until then the loss is announced
                // rather than silent, because the user was told this text was being held.
                if let Some(lost) = held.take() {
                    println!("  ⚠ discarding {} — a new dictation replaces it", lost.describe());
                }

                // §7.3 t+0: bind the target's identity *now*, not after transcription.
                match TargetIdentity::capture() {
                    Ok(t) => {
                        println!("\n▶ recording — target: {} ({})", t.exe, truncate(&t.title, 48));
                        target = Some(t);
                    }
                    Err(e) => {
                        println!("\n▶ recording — target unknown: {e}");
                        target = None;
                    }
                }
                let a = MonoAudio::new();
                engine.begin(vec![a.sink()])?;
                audio = Some(a);
                let now = Instant::now();
                started = Some(now);
                // The overlay is told when recording began rather than starting its own
                // clock, so the elapsed counter matches the audio and not the moment a
                // message happened to be delivered.
                overlay.show(OverlayState::Recording { since: now, locked: false });
            }

            Action::Locked => {
                // The double-tap latched recording on; the key no longer has to be held.
                // Purely a display change — capture is already running — so `since` is
                // carried over rather than reset, and the elapsed counter does not jump.
                let since = started.unwrap_or_else(Instant::now);
                overlay.show(OverlayState::Recording { since, locked: true });
                println!("  (locked — hands free; press the key again or Esc to stop)");
            }

            Action::Discard => {
                engine.end(Outcome::Discard).ok();
                audio = None;
                target = None;
                overlay.hide();
                println!("✗ cancelled — nothing injected");
            }

            Action::StopAndProcess => {
                // G1's clock starts at key release, not at the start of speaking: time
                // spent talking is the user's, not Capture's.
                let mut timeline = Timeline::start();
                // The pill stays up. It used to hide here, which left the screen empty for
                // the length of a network round trip and then put the text there with no
                // warning. `Transcribing` is the reduced form of §8.1's row — no partial
                // transcript, no early abort, see `OverlayState` — and it exists so that
                // this moment has something true on screen rather than nothing.
                let since = started.unwrap_or_else(Instant::now);
                overlay.show(OverlayState::Transcribing { since });
                let finished = engine.end(Outcome::Process)?;
                timeline.mark(Stage::Capture);
                let spoke_for = started.take().map(|s| s.elapsed()).unwrap_or_default();
                // Every exit from here on shows §8.1's `Failed` row. These paths used to
                // hide the overlay, which was the honest fallback while the row did not
                // exist and is no longer: the pill vanishing mid-dictation says nothing at
                // all, where leaving `Transcribing` up would claim work is still in flight
                // after it has already failed.
                let Some(a) = audio.take() else {
                    show_failure(&overlay, "no audio captured — nothing to transcribe");
                    continue;
                };

                // Already 16 kHz mono: the sink converted each batch as it arrived.
                let mono = a.take();
                timeline.mark(Stage::Resample);

                let seconds = mono.len() as f64 / MonoAudio::format().samples_per_second() as f64;
                // The reduction ratio is the check that both halves of the conversion ran:
                // on a 48 kHz 4-channel device it must be ~12x, because downmix alone gives
                // 4x and rate conversion alone gives 3x. A ratio below that means native
                // samples went in and never came out the other side.
                let ratio = finished.samples as f64 / mono.len().max(1) as f64;
                println!(
                    "■ captured {seconds:.1}s — {} native samples in, {} at 16 kHz mono ({ratio:.1}x)",
                    finished.samples,
                    mono.len()
                );
                if finished.dropped > 0 {
                    // Not a warning to be tidied away: dropped samples are a hole in the
                    // recording, and the transcript that follows reads as a bad model
                    // rather than as lost audio.
                    println!(
                        "  ⚠ {} samples were dropped — the consumer thread fell behind the \
                         microphone, and this recording has a hole in it",
                        finished.dropped
                    );
                }
                if !finished.errors.is_empty() {
                    println!("  ⚠ {} sink error(s)", finished.errors.len());
                }

                let t0 = Instant::now();
                let text = match transcriber.transcribe(&mono, MonoAudio::format()) {
                    Ok(t) => t,
                    Err(e) => {
                        // The one retryable failure, and the reason §8.1's Failed row was
                        // built now rather than with Phase 5. The audio is in memory and
                        // was, until this state existed, dropped here — so the case G3
                        // exists to prevent was not merely undurable, it was unrecoverable
                        // with the bytes still in hand.
                        //
                        // What this buys is a retry within the session. G3 asks for one
                        // that survives a restart, and that needs Phase 5's spool; the
                        // second line says so rather than letting a button imply otherwise.
                        //
                        // The reason string leads with the kind of failure. `Failed` trims
                        // with an ellipsis, and the provider's detail is the half that can
                        // be lost without losing the meaning.
                        let reason = format!("transcription failed: {e}");
                        println!("✗ {reason}");
                        println!("  audio held in memory — retry or dismiss in the overlay");
                        println!("  (a restart still loses it — the durable queue is Phase 5)");
                        overlay
                            .show(OverlayState::Failed { reason: reason.into(), retryable: true });
                        // `target` is moved into the slot rather than dropped. It is not a
                        // G2 weakening: `inject` re-verifies unconditionally (invariant 4),
                        // so a target that has gone stale while the pill sat on screen
                        // escalates to `Blocked` exactly as it would on the first attempt.
                        // Dropping it instead would make every retry land nowhere.
                        held = Some(Held::Failed { audio: mono, target: target.take() });
                        continue;
                    }
                };
                let stt_ms = t0.elapsed().as_millis();
                timeline.mark(Stage::Transcribe);
                let gap = last_finished.replace(Instant::now()).map(|t| t.elapsed());

                let text = text.trim();
                if text.is_empty() {
                    // Not retryable, even though the audio is still here: the request
                    // succeeded and returned silence, so running it again returns silence
                    // again. A Retry button that reliably does nothing is worse than none.
                    show_failure(&overlay, "empty transcript — nothing was said, or heard");
                    target = None;
                    continue;
                }
                // Attempts above 1 mean a request failed and was silently recovered, at a
                // cost of the failed attempt plus at least 200 ms of backoff. Invisible in
                // the transcript and invisible in the error log, because it succeeded —
                // which is how it hid a second of latency until now.
                let retried = match transcriber.last_attempts() {
                    0 | 1 => String::new(),
                    n => format!(", {n} attempts"),
                };
                match gap {
                    Some(g) => println!(
                        "  transcript ({stt_ms} ms{retried}, {:.0}s since the last one): {text}",
                        g.as_secs_f64()
                    ),
                    None => {
                        println!("  transcript ({stt_ms} ms{retried}, first of this run): {text}")
                    }
                }

                let Some(t) = target.take() else {
                    show_failure(&overlay, "no bound target — refusing to inject");
                    continue;
                };

                // Phase 4b: polish (deterministic + conditional refine) before deliver so
                // the Preview pill and the paste see the same string (§5.4). One helper,
                // shared with the retry path — two copies of "where text becomes final"
                // is how those paths drift.
                let (text, refined) = polish(
                    text,
                    &pipeline,
                    refiner.as_ref().map(|r| r as &dyn TextRefiner),
                    Some(&mut counters),
                    Some(&mut timeline),
                    Some((&overlay, since)),
                );

                match deliver(&text, t, &overlay, &mut held, force_preview, Some(&mut timeline)) {
                    // After `timeline.mark(Stage::Inject)` inside `deliver`, deliberately:
                    // the summary is feedback about work already finished, and must never
                    // appear inside G1's measurement.
                    Delivered::Inserted => {
                        println!(
                            "  spoke {:.1}s, waited {stt_ms} ms after release",
                            spoke_for.as_secs_f64()
                        );
                        latencies.record_with(&timeline, refined);
                        println!("  {}", timeline.summary());
                        if latencies.count().is_multiple_of(5) {
                            print!("\n{}", latencies.report());
                            print!("{}", counters.report());
                        }
                    }
                    // The timeline is abandoned rather than recorded. A preview includes
                    // however long a human took to decide, and a blocked or failed
                    // dictation did not finish — folding either into G1's percentiles
                    // would make the latency budget meaningless (§2).
                    Delivered::Held | Delivered::Failed => {}
                }
            }

            Action::CloseAudioStream => {
                engine.pause()?;
                println!("⏸ paused — microphone closed");
            }
            Action::OpenAudioStream => {
                engine.resume()?;
                println!("▶ resumed — microphone open");
            }
            Action::ArmTapTimer(_) => unreachable!("the hook thread owns its own timer"),
        }
    }

    Ok(())
}

/// What the overlay is currently holding on the user's behalf.
///
/// This used to be `Option<(String, TargetIdentity)>` — one untagged slot serving `Preview`
/// and `Blocked` — with a comment recording exactly why that was sound and exactly what
/// would break it: *"A third text-carrying state that reused an existing event would land
/// in the wrong arm here, so it would need the slot tagged with which state filled it."*
///
/// `Failed` is that third state, and it is worse than the comment anticipated. It does not
/// carry text at all: a failed transcription is holding **audio**, which is a different
/// type, a different size, and a different recovery. Dispatching on the event alone would
/// have had `Dismiss` reach into a tuple that no longer held what it expected.
///
/// So the slot is tagged now. Each variant names the state that filled it and carries only
/// what that state's recovery needs, and [`on_overlay_event`] matches on the pair — the
/// event says what the user asked for, this says what there is to do it with. A click that
/// does not match what is held is ignored rather than guessed at.
enum Held {
    /// §5.4: a transcript shown before injection, awaiting accept or discard.
    Preview { text: String, target: TargetIdentity },
    /// §7.6: a transcript G2 refused to deliver, awaiting paste-anyway or dismiss.
    Blocked { text: String, target: TargetIdentity },
    /// §8.1's Failed row: a transcription that failed, awaiting retry or dismiss.
    ///
    /// The audio, at 16 kHz mono, exactly as it was submitted. **In memory only** — this
    /// is the honest half of G3 and not the durable one; a restart loses it, and Phase 5's
    /// spool is what makes the same button survive that.
    ///
    /// The target is kept alongside it because a retry that succeeds still has to deliver
    /// somewhere, and re-reading focus at that point would be the exact defect invariant 4
    /// exists to prevent. It is `Option` because a dictation can fail with no target bound
    /// (`TargetIdentity::capture` can itself fail), and that failure is still worth showing.
    Failed { audio: Vec<f32>, target: Option<TargetIdentity> },
}

impl Held {
    /// A line describing what is about to be thrown away, for the announcement when a new
    /// dictation displaces this one.
    fn describe(&self) -> String {
        match self {
            Held::Preview { text, target } | Held::Blocked { text, target } => {
                format!("the {} chars held for {}", text.chars().count(), target.exe)
            }
            Held::Failed { audio, .. } => format!(
                "the {:.1}s of audio held for retry",
                audio.len() as f64 / MonoAudio::format().samples_per_second() as f64
            ),
        }
    }
}

/// What became of a transcript handed to [`deliver`].
///
/// Only [`Delivered::Inserted`] means the dictation finished, and so only it means the
/// timeline is a measurement of anything.
enum Delivered {
    /// The text landed in the target window.
    Inserted,
    /// It is in the `held` slot awaiting a decision — previewed, or blocked by G2.
    Held,
    /// Something went wrong that is not retryable, and `Failed` is on screen saying so.
    Failed,
}

/// Everything between having a transcript and the text being somewhere.
///
/// Extracted when `Retry` arrived, because a retried transcription has to reach a window by
/// exactly the same route as a first-attempt one: the §5.4 preview check, then `inject`,
/// then G2's verdict. A second copy of this for the retry path would be two implementations
/// of where text lands, and the one that drifted would be the one nobody was testing.
///
/// `timeline` is `Some` only on the measured path. A retry is not a measurement of
/// Capture's speed — it includes a failed request, a human noticing, and a click — so the
/// retry path passes `None` and marks nothing.
fn deliver(
    text: &str,
    t: TargetIdentity,
    overlay: &Overlay,
    held: &mut Option<Held>,
    force_preview: bool,
    timeline: Option<&mut Timeline>,
) -> Delivered {
    // §5.4: hold it for a decision instead of injecting. Deliberately *before* `inject`,
    // which is the whole feature — in a terminal a wrong paste does not insert wrong text,
    // it runs it, so the check has to happen while the text is still only a string.
    if wants_preview(&t, force_preview) {
        println!("⏸ preview — {} chars held for {}", text.chars().count(), t.exe);
        println!("  accept or discard in the overlay (not counted towards G1)");
        // One owned value, shown and held. §5.4's entire guarantee is that the text on
        // screen and the text that will be injected are the same string — a preview of
        // something other than what lands is worse than no preview, because it is trusted.
        let previewed = text.to_owned();
        overlay.show(OverlayState::Preview {
            text: previewed.as_str().into(),
            app: t.exe.as_str().into(),
        });
        *held = Some(Held::Preview { text: previewed, target: t });
        return Delivered::Held;
    }

    // Clipboard rather than SendInput: synthesised typing corrupted a 92-character
    // dictation into Notepad, dropping most characters and repeating one. §7.6 designates
    // the clipboard as the fallback for hosts where typing fails, and one paste is a single
    // operation regardless of length. It also touches the user's clipboard, which §7.6
    // requires be disclosed — the line printed below is Phase 1's version of that.
    let injected = inject(text, &t, Method::Clipboard);
    // Verification happens inside inject(), so this covers both it and the paste. Splitting
    // them would mean exposing a path that injects without verifying, which invariant 4
    // forbids.
    if let Some(tl) = timeline {
        tl.mark(Stage::Inject);
    }

    match injected {
        Ok(Injection::Inserted { chars, method }) => {
            // `clipboard` is invariant 5's disclosure. It was a `println!` to a console the
            // user is not looking at until this state existed; the invariant says "tell the
            // user in the overlay", and this is where that finally happens.
            overlay.show(OverlayState::Inserted {
                app: t.exe.as_str().into(),
                chars,
                clipboard: method.touches_clipboard(),
            });
            println!("✓ inserted {chars} chars into {}", t.exe);
            if method.touches_clipboard() {
                println!(
                    "  note: pasted via the clipboard, which was saved and restored. A \
                     clipboard manager will have kept a copy."
                );
            }
            Delivered::Inserted
        }
        Ok(Injection::Blocked { current }) => {
            // G2 holding, and now visibly. Until §8.1's Blocked row existed this was a
            // console line only: the guarantee worked and the user was never told, so a
            // dictation they were "holding" was one they had no way to reach.
            let now = current.map(|c| c.exe).unwrap_or_else(|| "nothing".into());
            println!("✗ BLOCKED — {} is no longer focused ({now} is)", t.exe);
            println!("  text held — paste anyway or dismiss in the overlay");
            overlay.show(OverlayState::Blocked {
                intended: t.exe.as_str().into(),
                retried: false,
            });
            *held = Some(Held::Blocked { text: text.to_owned(), target: t });
            Delivered::Held
        }
        Err(e) => {
            show_failure(overlay, &format!("injection failed: {e}"));
            Delivered::Failed
        }
    }
}

/// Show §8.1's Failed row for something that cannot be retried.
///
/// Every one of these paths used to call `overlay.hide()`, which told the user nothing: the
/// pill vanished mid-dictation and the only account of what happened went to a console
/// nobody is looking at. None of them gains a retry — see [`OverlayState::Failed`] for why
/// re-running an injection is a different operation and not this button — but all of them
/// gain a screen that says what went wrong.
fn show_failure(overlay: &Overlay, reason: &str) {
    println!("✗ {reason}");
    overlay.show(OverlayState::Failed { reason: reason.into(), retryable: false });
}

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

/// How long to wait for focus to actually land on the window after asking for it.
///
/// `SetForegroundWindow` returning true does not mean the change is complete, so the
/// alternative to polling is injecting into a window that is not focused yet — which
/// `inject` would then refuse, making a working paste look like a failing one. Polling
/// `verify` is the same check `inject` will do, just early enough to wait on.
const FOCUS_SETTLE: Duration = Duration::from_millis(400);
const FOCUS_POLL: Duration = Duration::from_millis(10);

/// Act on a click the user made on the overlay.
///
/// Dispatch is on the **pair** — what the user asked for, and what [`Held`] says there is
/// to do it with. It used to be on the event alone, which was sound only while `Preview`
/// and `Blocked` were the only two states asking anything and their events were disjoint.
/// `Failed` broke that: it holds audio rather than text, so an event arriving against the
/// wrong variant would have reached for something that is not there. See [`Held`].
///
/// A pairing with no arm is ignored and the overlay hidden, rather than guessed at. Those
/// combinations should not occur — the overlay only offers controls the current state
/// declares — but a click that arrives against a slot emptied by a race is a click whose
/// intent is genuinely unknown, and acting on an unknown intent is how text lands somewhere
/// nobody asked for.
///
/// **Paste-anyway does not bypass G2, and the shape of this function is the argument.** It
/// restores the condition `inject` tests and then calls `inject` exactly as the normal path
/// does — same function, same re-verification, no flag that means "skip the check". If
/// Windows declines to move focus, `verify` finds a mismatch and refuses again, so the
/// worst case is the feature not working rather than text landing in the wrong window
/// (charter invariant 4).
// Eight arguments, and they are all the loop's state rather than a struct waiting to be
// extracted. Bundling them would mean a type whose only purpose is to be destructured here,
// and whose fields would then need the same lifetime annotations they already have. Phase 6
// replaces this caller wholesale when settings arrive; grouping them now would be churn.
#[allow(clippy::too_many_arguments)]
fn on_overlay_event(
    event: OverlayEvent,
    overlay: &Overlay,
    held: &mut Option<Held>,
    transcriber: &dyn Transcriber,
    pipeline: &Pipeline,
    refiner: Option<&dyn TextRefiner>,
    counters: &mut Counters,
    force_preview: bool,
) {
    match (event, held.take()) {
        (OverlayEvent::Dismiss, slot) => {
            if let Some(lost) = slot {
                println!("✗ dismissed — {} discarded", lost.describe());
            }
            overlay.hide();
        }

        // §8.1's Failed row, doing the thing that makes it "never a dead end": submit the
        // held audio again. Nothing else about the dictation is re-run — the recording
        // happened, the target was bound at the time, and only the request failed.
        (OverlayEvent::Retry, Some(Held::Failed { audio, target })) => {
            println!("↻ retrying — resubmitting {} samples", audio.len());
            // Back to `Transcribing` for the length of the request, and this is not
            // cosmetic. `transcribe` blocks this thread, and the Azure client retries
            // internally with backoff — so without this the pill would go on reading
            // "transcription failed … [Retry]" for seconds while that very request was in
            // flight. `Transcribing` exists precisely to fill a network round trip; leaving
            // `Failed` up is worse than the gap it was built to close, because a stale
            // screen that contradicts what is happening is read as true.
            //
            // It also debounces the second click. A user who sees nothing happen clicks
            // again, and that second `Retry` would arrive after the slot was emptied, land
            // in the catch-all below, and hide an `Inserted` confirmation partway through
            // its dwell. `Transcribing` is click-through with no hit targets, so the click
            // never becomes an event at all.
            //
            // `Instant::now()`, not the original `since`: the counter should measure this
            // attempt, not add up the time since a dictation that already failed.
            overlay.show(OverlayState::Transcribing { since: Instant::now() });
            let text = match transcriber.transcribe(&audio, MonoAudio::format()) {
                Ok(t) => t,
                Err(e) => {
                    // Straight back into the same state, still retryable, with the audio
                    // put back. A failure that emptied the slot would turn the second
                    // attempt into the dead end the first one was saved from.
                    let reason = format!("retry failed: {e}");
                    println!("✗ {reason}");
                    overlay.show(OverlayState::Failed { reason: reason.into(), retryable: true });
                    *held = Some(Held::Failed { audio, target });
                    return;
                }
            };
            let text = text.trim();
            if text.is_empty() {
                show_failure(overlay, "retry returned an empty transcript");
                return;
            }
            println!("  transcript on retry: {text}");
            let Some(target) = target else {
                // Transcribed, but there is nowhere to put it. Not injected into whatever
                // happens to be focused now — invariant 4 binds the destination at record
                // start, and this dictation never had one.
                show_failure(overlay, "no bound target — refusing to inject the retry");
                return;
            };
            // Same polish as the first attempt, then the same deliver route. Unmeasured
            // for G1: a retry contains a failed request and a human noticing it, so
            // folding it into percentiles would flatter nothing. Counters still record —
            // skip/rejection rates care about every polished transcript.
            let (text, _) = polish(text, pipeline, refiner, Some(counters), None, None);
            let _ = deliver(&text, target, overlay, held, force_preview, None);
        }

        (OverlayEvent::Accept, Some(Held::Preview { text, target })) => {
            // The ordinary path, with no focus restoration first. If the user wandered off
            // while deciding, G2 must refuse — and the refusal escalates to `Blocked`,
            // where restoring focus becomes an explicit second decision rather than
            // something Accept quietly did on their behalf.
            match inject(&text, &target, Method::Clipboard) {
                Ok(Injection::Inserted { chars, method }) => {
                    overlay.show(OverlayState::Inserted {
                        app: target.exe.as_str().into(),
                        chars,
                        clipboard: method.touches_clipboard(),
                    });
                    println!("✓ accepted — {chars} chars into {}", target.exe);
                }
                Ok(Injection::Blocked { .. }) => {
                    println!("✗ focus moved while previewing — {} is no longer active", target.exe);
                    overlay.show(OverlayState::Blocked {
                        intended: target.exe.as_str().into(),
                        retried: false,
                    });
                    *held = Some(Held::Blocked { text, target });
                }
                Err(e) => {
                    show_failure(overlay, &format!("injection failed: {e}"));
                }
            }
        }

        (OverlayEvent::PasteAnyway, Some(Held::Blocked { text, target })) => {

            // Ask for focus back. The click that got us here is what earns the right to
            // this call — "the calling process received the last input event" is one of the
            // conditions Windows requires, and it may still decline.
            let accepted = target.request_focus();

            // Wait for the change to actually take, using the same comparison `inject`
            // will make. A denied request just spends this budget and moves on.
            let deadline = Instant::now() + FOCUS_SETTLE;
            while Instant::now() < deadline {
                if matches!(target.verify(), Ok(v) if v.is_match()) {
                    break;
                }
                std::thread::sleep(FOCUS_POLL);
            }

            match inject(&text, &target, Method::Clipboard) {
                Ok(Injection::Inserted { chars, method }) => {
                    overlay.show(OverlayState::Inserted {
                        app: target.exe.as_str().into(),
                        chars,
                        clipboard: method.touches_clipboard(),
                    });
                    println!("✓ pasted anyway — {chars} chars into {}", target.exe);
                }
                // Focus did not come back. The offer becomes an instruction, and the text
                // goes back into the slot so the user can try again after clicking the
                // window themselves — at which point it is foreground and this succeeds
                // trivially.
                Ok(Injection::Blocked { .. }) => {
                    println!(
                        "✗ still blocked — Windows {} the focus request for {}",
                        if accepted { "accepted but did not complete" } else { "refused" },
                        target.exe
                    );
                    overlay.show(OverlayState::Blocked {
                        intended: target.exe.as_str().into(),
                        retried: true,
                    });
                    *held = Some(Held::Blocked { text, target });
                }
                Err(e) => {
                    show_failure(overlay, &format!("paste-anyway failed: {e}"));
                }
            }
        }

        // A control that does not match what is held. The overlay only draws controls the
        // showing state declares, so this needs the slot to have changed underneath a click
        // already in flight — and the honest response to a click whose meaning is no longer
        // knowable is to do nothing with the text and clear the pill.
        (event, slot) => {
            if let Some(lost) = slot {
                println!("  ⚠ ignoring {event:?} — what was held is {}", lost.describe());
                *held = Some(lost);
                return;
            }
            overlay.hide();
        }
    }
}

fn truncate(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        return s.to_owned();
    }
    s.chars().take(n.saturating_sub(1)).collect::<String>() + "…"
}

/// Runs the transform pipeline (deterministic + optional refine) and returns the text
/// Preview and inject must both see (§5.4), plus whether this dictation paid for a refine
/// attempt (for the split latency report).
///
/// One helper for both call sites. Putting the polish inside [`deliver`] would make the
/// Preview pill show raw text and inject polished text, which is exactly the §5.4 failure
/// the preview exists to prevent. Putting it only on the first-attempt path would leave
/// retries raw — the drift this phase is trying to close.
///
/// `timeline` is `None` on the retry path for the same reason `deliver` takes `None` there:
/// a retry is not a measurement of Capture's speed. Counters still update on retry.
///
/// `refining_pill` is `Some((overlay, since))` on the measured path. The pill is shown
/// **only** when triggers say a refine attempt will run — flashing `Refining` on a skip
/// is the §8.1 failure mode this helper exists to prevent.
fn polish(
    raw: &str,
    pipeline: &Pipeline,
    refiner: Option<&dyn TextRefiner>,
    counters: Option<&mut Counters>,
    timeline: Option<&mut Timeline>,
    refining_pill: Option<(&Overlay, Instant)>,
) -> (String, bool) {
    let ctx = SignalContext::default();

    // Peek deterministically first so we can show `Refining` only when an attempt will run.
    // A second `run_with` repeats that work — cheap relative to the network call it gates.
    if refiner.is_some()
        && let Some((overlay, since)) = refining_pill
    {
        let peek = pipeline.run(raw);
        let signals = detect(&peek.text, &ctx);
        if should_refine(&signals, peek.report.snippet_expanded, &peek.text) {
            overlay.show(OverlayState::Refining { since });
        }
    }

    let outcome = pipeline.run_with(raw, &ctx, refiner);
    if let Some(c) = counters {
        c.record(&outcome.report);
    }
    if let Some(tl) = timeline {
        tl.mark(Stage::Transform);
    }

    let refined = matches!(
        outcome.report.refine,
        RefineOutcome::Accepted
            | RefineOutcome::TimedOut
            | RefineOutcome::Failed
            | RefineOutcome::Rejected(_)
    );

    match outcome.report.refine {
        RefineOutcome::Accepted if outcome.text != raw => {
            println!("  refined: {}", outcome.text);
        }
        RefineOutcome::Rejected(reason) => {
            println!("  refine rejected ({reason:?}) — kept deterministic");
        }
        RefineOutcome::TimedOut => println!("  refine timed out — kept deterministic"),
        RefineOutcome::Failed => println!("  refine failed — kept deterministic"),
        RefineOutcome::Skipped | RefineOutcome::Disabled | RefineOutcome::Accepted => {
            if outcome.report.deterministic_changed && outcome.text != raw {
                println!("  polished: {}", outcome.text);
            }
        }
    }

    (outcome.text, refined)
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

fn describe_pipeline(pipeline: &Pipeline) {
    match std::env::var("CAPTURE_VOCAB") {
        Ok(path) if !path.is_empty() => {
            println!(
                "  vocabulary  {} term(s) from {path}",
                pipeline.vocab.terms.len()
            );
        }
        _ => println!("  vocabulary  (none — set CAPTURE_VOCAB to a file)"),
    }
    match std::env::var("CAPTURE_SNIPPETS") {
        Ok(path) if !path.is_empty() => {
            println!(
                "  snippets    {} cue(s) from {path}",
                pipeline.snippets.entries.len()
            );
        }
        _ => println!("  snippets    (none — set CAPTURE_SNIPPETS to a file)"),
    }
}
