//! Phase 1's deliverable: hold a key, speak, and text appears in the window you were in.
//!
//! Console-only feedback, per §10's Phase 1 description. It exists to demonstrate the
//! exit criterion, which is **G2, not G1**: speech reaches the right window, or it does
//! not land at all.
//!
//! Phase 2 has since made it the latency harness too, and it is what produced the
//! measurement behind §2's revision of 2026-07-29. Capture, resample and inject are all
//! off the critical path; transcription is not, because it cannot start until you stop
//! speaking. That is Whispr's structural problem (§4.1) and what §5.1's streaming would
//! fix if a realtime deployment existed.
//!
//! Run it in **release**. A debug build's resampling and encoding are an order of
//! magnitude slower than shipped code, so debug latency figures do not describe anything
//! a user would experience:
//!
//! ```text
//! cargo run --release -p capture-core --example dictate
//! ```
//!
//! An optional argument names an audio deployment from [`capture_core::stt::models`],
//! so the ones on the resource can be compared without a rebuild:
//!
//! ```text
//! cargo run --release -p capture-core --example dictate -- whisper
//! ```

use std::sync::mpsc::RecvTimeoutError;
use std::time::{Duration, Instant};

use capture_core::audio::{AudioEngine, DEFAULT_PREROLL, DefaultInputDevice, MonoAudio, Outcome};
use capture_core::hotkey::{Binding, HotkeyHook};
use capture_core::inject::{Injection, Method, inject};
use capture_core::metrics::{Latencies, Stage, Timeline};
use capture_core::ptt::Action;
use capture_core::stt::{AzureTranscriber, Transcriber};
use capture_core::target::TargetIdentity;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // An optional deployment name, so the two audio deployments on the resource can be
    // compared without a rebuild. The name is resolved against the config table rather
    // than passed through, so an unknown one fails here instead of as a 404 per dictation.
    let transcriber = match std::env::args().nth(1) {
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

    let mut engine = AudioEngine::start(Box::new(DefaultInputDevice::new()), DEFAULT_PREROLL)?;
    let format = engine.format();
    let (_hook, actions) = HotkeyHook::install(binding)?;

    println!("Capture — Phase 1 harness");
    println!("  device      {} Hz, {} channels", format.sample_rate, format.channels);
    println!("  transcriber Azure deployment `{}`", transcriber.name());
    println!("  hold        {binding}   (double-tap to lock, Esc while held to cancel)");
    println!("  quit        Ctrl+C\n");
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
    // When the previous dictation finished. Printed alongside the transcription time
    // because the HTTP connection pool has an idle timeout: whether a dictation reused a
    // warm connection or paid for a new proxy tunnel and TLS handshake depends on this
    // gap, and without it the two cases are indistinguishable in the output.
    let mut last_finished: Option<Instant> = None;

    loop {
        let action = match actions.recv_timeout(Duration::from_millis(250)) {
            Ok(a) => a,
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => break,
        };

        match action {
            Action::StartCapture => {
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
                started = Some(Instant::now());
            }

            Action::Discard => {
                engine.end(Outcome::Discard).ok();
                audio = None;
                target = None;
                println!("✗ cancelled — nothing injected");
            }

            Action::StopAndProcess => {
                // G1's clock starts at key release, not at the start of speaking: time
                // spent talking is the user's, not Capture's.
                let mut timeline = Timeline::start();
                let finished = engine.end(Outcome::Process)?;
                timeline.mark(Stage::Capture);
                let spoke_for = started.take().map(|s| s.elapsed()).unwrap_or_default();
                let Some(a) = audio.take() else { continue };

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
                        // G3 in Phase 1 is only partly honoured: the audio is still in
                        // memory but there is no spool yet, so a failure here does lose
                        // it. That is Phase 5's job, and this message says so plainly
                        // rather than pretending otherwise.
                        println!("✗ transcription failed: {e}");
                        println!("  (audio is lost — the durable queue is Phase 5)");
                        target = None;
                        continue;
                    }
                };
                let stt_ms = t0.elapsed().as_millis();
                timeline.mark(Stage::Transcribe);
                let gap = last_finished.replace(Instant::now()).map(|t| t.elapsed());

                let text = text.trim();
                if text.is_empty() {
                    println!("✗ empty transcript — nothing to inject");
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
                    println!("✗ no bound target — refusing to inject");
                    continue;
                };

                // Clipboard rather than SendInput: synthesised typing corrupted a
                // 92-character dictation into Notepad, dropping most characters and
                // repeating one. §7.6 designates the clipboard as the fallback for hosts
                // where typing fails, and one paste is a single operation regardless of
                // length. It also touches the user's clipboard, which §7.6 requires be
                // disclosed — the line printed below is Phase 1's version of that.
                let injected = inject(text, &t, Method::Clipboard);
                // Verification happens inside inject(), so this covers both it and the
                // paste. Splitting them would mean exposing a path that injects without
                // verifying, which invariant 4 forbids.
                timeline.mark(Stage::Inject);

                match injected {
                    Ok(Injection::Inserted { chars, method }) => {
                        println!("✓ inserted {chars} chars into {}", t.exe);
                        if method.touches_clipboard() {
                            println!(
                                "  note: pasted via the clipboard, which was saved and \
                                 restored. A clipboard manager will have kept a copy."
                            );
                        }
                        println!(
                            "  spoke {:.1}s, waited {stt_ms} ms after release",
                            spoke_for.as_secs_f64()
                        );
                        latencies.record(&timeline);
                        println!("  {}", timeline.summary());
                        if latencies.count() % 5 == 0 {
                            print!(
                                "
{}",
                                latencies.report()
                            );
                        }
                    }
                    Ok(Injection::Blocked { current }) => {
                        // G2 holding, visibly. §7.6 says hold the text and offer
                        // paste-anyway; the overlay that does that is Phase 3.
                        let now = current.map(|c| c.exe).unwrap_or_else(|| "nothing".into());
                        println!("✗ BLOCKED — {} is no longer focused ({now} is)", t.exe);
                        println!("  text held, not injected: {text}");
                    }
                    Err(e) => println!("✗ injection failed: {e}"),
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

fn truncate(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        return s.to_owned();
    }
    s.chars().take(n.saturating_sub(1)).collect::<String>() + "…"
}
