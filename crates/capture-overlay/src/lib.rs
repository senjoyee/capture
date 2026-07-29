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
//! ## What is not here yet
//!
//! §8.1 lists eight states. This implements **Recording**, including its lock indicator.
//! The others are deliberately absent rather than stubbed:
//!
//! - **Transcribing** shows a rolling partial transcript, which needs streaming
//!   transcription (§5.1). No realtime deployment exists on the configured resource, so
//!   that row is currently unbuildable rather than merely unbuilt. See `DECISIONS.md`,
//!   2026-07-29.
//! - **Preview** and **Blocked** carry controls the user has to click, which collides with
//!   the click-through style this window is created with. See [`state::OverlayState`].
//! - **Refining** belongs to Phase 4, which has no transform pass yet.

#![cfg(windows)]

mod render;
pub mod state;
mod window;

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, AtomicIsize, Ordering};

pub use state::OverlayState;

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
    pub fn spawn() -> Result<Self, OverlayError> {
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
