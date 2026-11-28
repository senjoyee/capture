//! The status overlay: a native Win32 layered window (§8.1).
//!
//! ## Why this is not a webview
//!
//! Charter invariant 16 keeps a browser engine off the latency path. Whispr rendered a
//! 280×48 status pill as a full WebView2 instance (§4.13), which made a browser a hard
//! dependency of the most latency-sensitive UI in the product.
//!
//! `PRODUCT.md` §7.2 states the cost of the alternative plainly, and it is this crate:
//! per-monitor DPI awareness, scaling, redraw, font rendering and theme changes all become
//! ours. That is a deliberate tradeoff, not a free win.
//!
//! ## Shape
//!
//! The window lives on its own thread with its own message loop, like
//! `capture_core::hotkey`, because a Win32 window is owned by the thread that created it
//! and its messages must be pumped there. The thread is shut down and joined in
//! [`Overlay::shutdown`], which [`Drop`] also calls — charter invariant 3.
//!
//! Callers drive it with [`Overlay::show`] and [`Overlay::hide`]. The input level is a
//! shared atomic rather than a message ([`Overlay::set_level`]), because a level meter
//! updates tens of times a second and a channel message per frame would be a queue that
//! only ever grows under load.
//!
//! ## What is here
//!
//! §8.1 lists eight states. Seven are implemented. Four cover a whole successful dictation
//! without the pill ever leaving the screen — **Recording** (with its **Locked**
//! indicator), **Transcribing**, and **Inserted**. **Blocked** covers the one failure G2
//! produces by design, **Preview** (§5.4) holds a transcript for a decision before anything
//! is injected, and **Failed** covers the failures nobody designed, with the retry §8.1
//! requires so that none of them is a dead end.
//!
//! That continuity is the design constraint, not a coincidence. `Inserted` was built
//! second; adding it alone would have made the overlay hide at key-up, stay gone for a
//! network round trip, then flash back for a moment — worse than not having it. So
//! `Transcribing` was built at the same time, in the reduced form documented on
//! [`state::OverlayState::Transcribing`], purely to close that gap.
//!
//! ## What is not here yet
//!
//! - **Preview's `edit`** — §5.4 asks for accept/discard/**edit**, and only the first two
//!   exist. Editing needs this window to take keyboard input, which it never has, and a
//!   caret and selection with it. See [`state::OverlayState::Preview`].
//! - **`Failed`'s retry is in-session only.** It re-runs the failed step against the window
//!   captured when recording started, and always previews. After a restart that window is
//!   gone, so a saved item is recovered from the tray and bound with the dictate hotkey
//!   instead. Stated here rather than left to be discovered, because a retry button is
//!   exactly the kind of thing a reader assumes is durable. See
//!   [`state::OverlayState::Failed`].

#![cfg(windows)]

mod render;
pub mod state;
mod window;

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, AtomicIsize, Ordering};

pub use state::{Hit, OverlayState, Rect};

/// Something the user did to the overlay.
///
/// Produced by `Blocked` and `Preview`, the two states that ask rather than report. The
/// overlay reports the click and decides nothing: what "paste anyway" *means* — restore
/// focus to the intended window, then run the normal injection path so G2 re-verifies — is
/// the pipeline's business, and putting it here would give the renderer a say in where text
/// lands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OverlayEvent {
    /// The user accepted a previewed transcript (§5.4).
    ///
    /// The consumer runs the ordinary `inject` path — **not** `request_focus` first. If
    /// focus moved while the user was deciding, G2 must refuse and escalate to
    /// [`OverlayState::Blocked`], where restoring focus is an explicit second choice rather
    /// than something Accept did on the user's behalf.
    Accept,
    /// The user asked for the held text to be delivered to the window it was meant for.
    ///
    /// **Not an instruction to bypass G2.** The consumer is expected to call
    /// `TargetIdentity::request_focus` and then `inject` unchanged, so re-verification
    /// still runs and still has the final say (charter invariant 4).
    PasteAnyway,
    /// The user asked for a failed operation to be run again (§8.1's Failed row, G3).
    ///
    /// Only reachable from [`OverlayState::Failed`] with `retryable: true`, which the
    /// consumer sets only when it is still holding whatever the operation needs. The
    /// overlay does not know what is being retried and deliberately cannot say — see
    /// [`OverlayState::Failed`] for why that is one operation rather than a choice of two.
    Retry,
    /// The user dismissed the overlay. Whatever was being held can be dropped.
    Dismiss,
}

#[derive(Debug, thiserror::Error)]
pub enum OverlayError {
    #[error("could not start the overlay thread: {0}")]
    Thread(String),
    #[error("the overlay thread is gone")]
    ThreadGone,
    #[error("Windows rejected the overlay window: {0}")]
    Window(String),
    #[error("could not initialise Direct2D: {0}")]
    Graphics(String),
}

/// Make this process per-monitor DPI aware, version 2.
///
/// **Call this before creating any window, including the hotkey hook's**, and before any
/// other thread might. DPI awareness is a process-wide property fixed by the first thing
/// that depends on it, so setting it inside the overlay's own startup would be too late:
/// the overlay would scale correctly and every other window in the process would be
/// silently wrong.
///
/// A side-by-side manifest is the more robust mechanism and is what a shipped binary
/// should use (Phase 7). An `example` target has no manifest, so this is what is available.
///
/// Failure means awareness was already set, which is not interesting, so it is swallowed.
pub fn set_process_dpi_aware() {
    use windows::Win32::UI::HiDpi::{
        DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
    };
    // SAFETY: no arguments to get wrong, and failure is reported by the return value
    // rather than by anything unsound.
    let _ = unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
}

/// A handle to the overlay window running on its own thread.
#[derive(Debug)]
pub struct Overlay {
    tx: std::sync::mpsc::Sender<window::Command>,
    /// The window handle, published by the thread once the window exists, so that
    /// [`Overlay::wake`] can post to it.
    hwnd: Arc<AtomicIsize>,
    level: Arc<AtomicU32>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Overlay {
    /// Create the window and start pumping its messages.
    ///
    /// Blocks until the window exists, so a [`Overlay::show`] immediately afterwards
    /// cannot race window creation.
    ///
    /// Returns the handle and the receiver for [`OverlayEvent`]s, the same shape as
    /// `HotkeyHook::install`: the caller drives the overlay through the handle and hears
    /// back through the channel.
    pub fn spawn() -> Result<(Self, std::sync::mpsc::Receiver<OverlayEvent>), OverlayError> {
        window::spawn()
    }

    /// Display `state`. Replaces whatever was showing.
    pub fn show(&self, state: OverlayState) {
        let _ = self.tx.send(window::Command::Show(state));
        self.wake();
    }

    /// Hide the window without destroying it. Cheap enough to call per dictation.
    pub fn hide(&self) {
        let _ = self.tx.send(window::Command::Hide);
        self.wake();
    }

    /// Replace the near-live transcript shown by the current `Recording`/`Transcribing`
    /// state. Display-only. Ignored unless the state was shown in live mode
    /// (`live: Some(..)`), so a late update cannot resize or revive a pill. Redraws
    /// without repositioning or rebuilding anything.
    pub fn set_live_text(&self, text: Arc<str>) {
        let _ = self.tx.send(window::Command::LiveText(text));
        self.wake();
    }

    /// Report the current input level, 0.0 to 1.0.
    ///
    /// Lock-free and safe to call from any thread as often as the caller likes — the
    /// window redraws on its own timer and reads whatever the most recent value is. A
    /// caller that stops updating leaves the meter frozen rather than blocking anything.
    pub fn set_level(&self, level: f32) {
        self.level.store(level.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
    }

    /// Stop the window thread and destroy the window. Idempotent.
    pub fn shutdown(&mut self) {
        let _ = self.tx.send(window::Command::Shutdown);
        self.wake();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }

    /// Nudge the window thread's message loop so it notices a queued command.
    ///
    /// `GetMessageW` blocks until Windows has something to deliver, and a channel send is
    /// invisible to it. Without this a command would sit unread until the user happened to
    /// move the mouse over the window.
    fn wake(&self) {
        window::post_wake(self.hwnd.load(Ordering::Relaxed));
    }
}

impl Drop for Overlay {
    fn drop(&mut self) {
        self.shutdown();
    }
}
