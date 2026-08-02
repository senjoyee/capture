//! Park any overlay state on screen indefinitely, to walk §9.6's display matrix.
//!
//! ## Why this is not a flag on `dictate.rs`
//!
//! `dictate` reads `AZURE_API_KEY` and exits at startup without it, installs the low-level
//! keyboard hook, and holds the microphone open for as long as it runs (invariant 2). None
//! of that is wanted while dragging windows between monitors, changing scaling, and
//! unplugging displays — a session that can last many minutes. This needs the overlay and
//! nothing else.
//!
//! ## What §9.6 actually asks
//!
//! `PRODUCT.md` §9 item 6: *"Layered-window overlay under mixed-DPI multi-monitor, display
//! hotplug, and RDP. The known-hard part of §7.2's tradeoff."* Phase 3's exit criterion is
//! that this behaves. It cannot be unit-tested — every part of it is Windows deciding
//! something about physical displays — so the deliverable is a way to exercise it by hand
//! quickly, plus a record of what was seen.
//!
//! ## The part that is easy to under-test
//!
//! Showing each state on each monitor is the obvious half. The half that matters is
//! **clicking a control after the scale has changed underneath it**: the hit geometry is
//! cached with the DPI it was computed at, and a stale cache leaves the pill answering
//! `HTTRANSPARENT` over its own buttons. That defect was found by reading `rescale` against
//! `apply`, not by looking at the screen, and it is invisible in a parade that only renders.
//! `blocked`, `preview` and `failed` are the states to click after every scaling change.
//!
//! ## Driving it
//!
//! Blocking reads on stdin. The overlay owns its own thread and message loop, so blocking
//! here costs nothing, and a timer-driven parade would be actively wrong — the state would
//! change halfway through dragging a window.

#![cfg(windows)]

use std::io::{BufRead, Write};
use std::time::Instant;

use capture_overlay::{Overlay, OverlayState};

use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;

/// A transcript long enough to trip `render`'s `PREVIEW_MAX_CHARS`, so the amber overflow
/// note is on screen at every scaling rather than only the ordinary case.
///
/// The truncation is the one piece of `Preview` that is arithmetic over a font, so it is the
/// piece most likely to look different at 200% than it did at 100%.
const LONG: &str = concat!(
    "This is a deliberately long transcript, written to overflow the preview box so that ",
    "the count of hidden characters is on screen while the display configuration changes ",
    "underneath it. The note that replaces the destination line is drawn in amber, and it ",
    "is the thing to watch at each scaling: it must stay inside the pill, stay legible, ",
    "and keep reporting a number that matches what is actually cut off the end of this ",
    "sentence rather than a number computed at some other scale entirely.",
);

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Before any window exists. DPI awareness is a process-wide property fixed by the first
    // thing that depends on it — and in this example, getting it wrong would silently
    // invalidate the entire exercise.
    capture_overlay::set_process_dpi_aware();

    let (overlay, events) = Overlay::spawn()?;

    // Clicks are reported on their own thread so the main one can stay blocked on stdin.
    // Printing them is the point: a click that produces no line is a control the window
    // never received, which is exactly the `HTTRANSPARENT` failure this walk is hunting.
    std::thread::spawn(move || {
        while let Ok(event) = events.recv() {
            println!("  ← overlay event: {event:?}");
        }
    });

    println!("Capture — overlay state walker (§9.6)");
    println!();
    println!("  recording | locked | transcribing   live states, with the level meter");
    println!("  inserted  | clipboard              the brief confirmations");
    println!("  blocked   | retried                interactive — click these");
    println!("  preview   | long                   interactive — click these");
    println!("  failed    | fatal                  interactive — click these");
    println!("  again                              re-show the current state");
    println!("  hide | quit");
    println!();
    println!("Re-issuing a state repositions the pill onto the monitor of whatever window");
    println!("is focused now, which is how you move it between displays. `again` does the");
    println!("same without retyping.");
    println!();
    println!("After every scaling change, click the buttons on blocked/preview/failed.");
    println!("A control that draws but produces no event line above is the defect.");
    println!();

    let stdin = std::io::stdin();
    let mut current: Option<OverlayState> = None;

    loop {
        print!("state> ");
        std::io::stdout().flush()?;

        let mut line = String::new();
        if stdin.lock().read_line(&mut line)? == 0 {
            break; // stdin closed
        }
        let cmd = line.trim().to_ascii_lowercase();

        // The DPI the *foreground* window is on, which is what `position` will use to pick
        // the pill's monitor. Printed before every command so there is a written record of
        // what the code should have seen, to compare against what actually appeared.
        report_dpi();

        let state = match cmd.as_str() {
            "" => continue,
            "quit" | "q" | "exit" => break,
            "hide" => {
                overlay.hide();
                current = None;
                continue;
            }
            "again" => match &current {
                Some(s) => s.clone(),
                None => {
                    println!("  nothing showing yet");
                    continue;
                }
            },

            "recording" => OverlayState::Recording { since: Instant::now(), locked: false },
            "locked" => OverlayState::Recording { since: Instant::now(), locked: true },
            "transcribing" => OverlayState::Transcribing { since: Instant::now() },

            // The default width, and the state whose executable name overflows first. The
            // trimming ellipsis is a font measurement, so it is scale-dependent.
            "inserted" => OverlayState::Inserted {
                app: "msedgewebview2.exe".into(),
                chars: 142,
                clipboard: false,
            },
            "clipboard" => OverlayState::Inserted {
                app: "msedgewebview2.exe".into(),
                chars: 142,
                clipboard: true,
            },

            "blocked" => OverlayState::Blocked { intended: "slack.exe".into(), retried: false },
            "retried" => OverlayState::Blocked { intended: "slack.exe".into(), retried: true },

            "preview" => OverlayState::Preview {
                text: "git push --force origin main".into(),
                app: "windowsterminal.exe".into(),
            },
            "long" => OverlayState::Preview {
                text: LONG.into(),
                app: "windowsterminal.exe".into(),
            },

            "failed" => OverlayState::Failed {
                reason: "transcription failed — the request timed out".into(),
                retryable: true,
            },
            "fatal" => OverlayState::Failed {
                reason: "injection failed — the target window rejected the paste".into(),
                retryable: false,
            },

            other => {
                println!("  unknown: {other}");
                continue;
            }
        };

        // The level meter needs a number to draw. Static rather than animated: this walk is
        // about geometry, and a moving meter makes it harder to see whether a bar is
        // clipped by the pill's edge at some scaling.
        overlay.set_level(0.6);

        let (w, h) = state.size_dip();
        println!(
            "  showing {:<14} {w}x{h} DIP   click-through: {}   controls: {}",
            cmd,
            state.click_through(),
            state.hit_targets().len()
        );

        overlay.show(state.clone());
        current = Some(state);
    }

    Ok(())
}

/// Print the DPI of the monitor the foreground window is on.
///
/// This is what `position` uses to choose the pill's display, so it is the number to
/// compare against where the pill actually appeared. A mismatch between this and the screen
/// is the mixed-DPI half of §9.6 failing.
fn report_dpi() {
    // SAFETY: a null foreground window is accepted by GetDpiForWindow, which then returns
    // 0 — clamped below, because 0 would make every conversion nonsense.
    let dpi = unsafe { GetDpiForWindow(GetForegroundWindow()) }.max(96);
    println!("  foreground window dpi: {dpi} ({}%)", dpi * 100 / 96);
}
