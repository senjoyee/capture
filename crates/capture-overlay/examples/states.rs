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

use windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONEAREST, MonitorFromWindow};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, GetDpiForWindow, MDT_EFFECTIVE_DPI};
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

/// About 400 characters of ordinary speech, for the near-live pills. Longer than the
/// overlay's 150-character display cap on purpose: what is on screen should be the *end* of
/// this, behind a leading ellipsis, wrapped to two lines and anchored to the bottom of the
/// box. Watch that the text stays clear of the status row at every scaling.
const LIVE_SAMPLE: &str = concat!(
    "So the plan for the afternoon is to finish the quarterly summary, send it round to the ",
    "team for comments, and then spend an hour on the migration checklist that keeps slipping. ",
    "After that I want to book the rooms for the offsite, check whether the budget actually ",
    "covers a second night, and write back to the supplier about the delayed delivery, ",
    "because they still have not confirmed the new date and the whole schedule depends on it.",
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
    println!("  recording | locked | transcribing | refining   live states, with the level meter");
    println!("  recording-live | recording-live-empty | transcribing-live");
    println!("                                     near-live transcript pills (560x116 DIP)");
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

            "recording" => OverlayState::Recording { since: Instant::now(), locked: false, live: None },
            "locked" => OverlayState::Recording { since: Instant::now(), locked: true, live: None },
            "transcribing" => OverlayState::Transcribing { since: Instant::now(), live: None },

            // Near-live transcript pills (560x116 DIP). Recording shows the words at full
            // strength with the meter; Transcribing shows the same words dimmed; the empty
            // one shows the dim ellipsis. `LIVE_SAMPLE` is longer than the 150-character
            // display cap, so the leading ellipsis and bottom-anchored wrapping are on screen.
            "recording-live" => OverlayState::Recording {
                since: Instant::now(),
                locked: false,
                live: Some(LIVE_SAMPLE.into()),
            },
            "recording-live-empty" => OverlayState::Recording {
                since: Instant::now(),
                locked: false,
                live: Some("".into()),
            },
            "transcribing-live" => OverlayState::Transcribing {
                since: Instant::now(),
                live: Some(LIVE_SAMPLE.into()),
            },
            "refining" => OverlayState::Refining { since: Instant::now() },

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

/// Print the DPI of the monitor the foreground window is on, and the foreground window's
/// own reported DPI, which are **not** the same question.
///
/// This started as `GetDpiForWindow(GetForegroundWindow())` alone, and that was wrong in a
/// way that quietly invalidated the first mixed-DPI attempt: it reported 96 on both
/// monitors while their scalings genuinely differed, and the walk read as a product bug.
///
/// `GetDpiForWindow` returns the DPI a window is being *rendered* at, which depends on that
/// window's own awareness level. A terminal that is only system-DPI-aware reports the
/// system DPI everywhere, whatever the monitor is set to. The overlay calls the same
/// function on **its own** window, which is per-monitor-v2 aware, so it sees the real
/// value — a number this example could not observe by asking the terminal.
///
/// `GetDpiForMonitor` asks the display itself and is awareness-independent, so it is the
/// ground truth here. Both are printed: monitor DPI is what the overlay should be scaling
/// to, and the gap between the two is the artifact that caused the confusion, worth seeing
/// rather than hiding.
fn report_dpi() {
    // SAFETY: no arguments; returns null when nothing is focused, which both calls below
    // accept.
    let hwnd = unsafe { GetForegroundWindow() };
    // SAFETY: a null window is accepted and returns 0, clamped here because 0 would make
    // every conversion nonsense.
    let window_dpi = unsafe { GetDpiForWindow(hwnd) }.max(96);
    // SAFETY: MONITOR_DEFAULTTONEAREST guarantees a valid monitor handle even for a null
    // window.
    let monitor = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };

    let (mut x, mut y) = (0u32, 0u32);
    // SAFETY: `monitor` is valid; both out-parameters are live locals.
    let monitor_dpi = match unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut x, &mut y) }
    {
        Ok(()) => x.max(96),
        Err(_) => window_dpi,
    };

    println!(
        "  monitor dpi: {monitor_dpi} ({}%)   [foreground window reports {window_dpi} — \
         differs when that window is not per-monitor aware]",
        monitor_dpi * 100 / 96,
    );
}
