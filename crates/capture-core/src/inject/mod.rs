//! Text injection, and the re-verification gate that guards it.
//!
//! **This module is where G2 is enforced.** Whispr pasted into whatever held focus at the
//! moment the pipeline finished, after two network round trips, with nothing checking it
//! was still the same window (`injector.rs:62`). That is the mechanism by which a
//! dictation intended for a private notes app lands in a group chat.
//!
//! Charter invariant 4 says there is no fast path that skips re-verification. That is
//! enforced structurally rather than by discipline: [`inject`] is the only public entry
//! point, it re-verifies before doing anything else, and the functions that actually
//! synthesise input are private to this module. A caller cannot reach them.
//!
//! ## Method order (§7.6)
//!
//! 1. [`Method::SendInputUnicode`] — no clipboard involvement at all. Phase 1 implements
//!    this one.
//! 2. `UiaTextPattern` — cleanest possible insertion, no synthetic input. Not universally
//!    available; §9.5 has to measure how often it is there before it is worth building.
//! 3. `Clipboard` — for long text and hosts where the others fail. Carries real
//!    obligations (§7.6): save and restore *all* formats, detect completion by polling
//!    `GetClipboardSequenceNumber` rather than sleeping, never block a runtime thread, and
//!    tell the user the clipboard was touched. Deliberately not implemented yet, because a
//!    half-built clipboard path is exactly Whispr's §4.6.
//!
//! ## An unresolved tension, recorded rather than papered over
//!
//! §5.3 and G2 require injected text to form **one undo unit**. Clipboard paste gives that
//! for free — a paste is one undo step in essentially every host. `SendInput` does not:
//! how synthesised keystrokes are grouped for undo is decided by the receiving
//! application, and hosts differ. So §7.6's preference for `SendInput` (which is right on
//! privacy and on clipboard safety) is in tension with §5.3's undo guarantee.
//!
//! This is not resolved here, and it should not be resolved by guessing. §9.4 already
//! requires empirical testing of `SendInput` across Electron apps, Office, browsers,
//! terminals, RDP and Citrix; undo granularity is now part of what that testing has to
//! measure. Until it is measured, the "reinsert last" hotkey (§5.3) and history are the
//! backstop, which is exactly why they exist.

mod method;

#[cfg(windows)]
mod clipboard;
#[cfg(windows)]
mod sendinput;

pub use method::Method;

use crate::target::{TargetError, TargetIdentity};

#[derive(Debug, thiserror::Error)]
pub enum InjectError {
    #[error("delivery cancelled before text was sent")]
    Cancelled,
    #[error("could not verify the target window: {0}")]
    Verify(#[from] TargetError),
    #[error("injection failed: {0}")]
    Failed(String),
    #[error("{0} is not implemented yet")]
    Unimplemented(Method),
    #[error(
        "text injection is only implemented on Windows; \
         refusing to report success for input this platform cannot synthesise"
    )]
    UnsupportedPlatform,
}

/// What happened to a dictation's text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Injection {
    /// The text reached the window the user was looking at when they started speaking.
    Inserted { method: Method, chars: usize },
    /// Focus moved between record start and injection, so **nothing was injected**.
    ///
    /// §7.6: hold the text, show it in the overlay with a paste-anyway affordance, and
    /// keep it in history. The overlay's message names the *captured* window ("Slack is no
    /// longer active"), not `current` — the user is being told where their text was going,
    /// not where their focus wandered to.
    Blocked { current: Option<TargetIdentity> },
}

impl Injection {
    #[must_use]
    pub fn was_inserted(&self) -> bool {
        matches!(self, Injection::Inserted { .. })
    }
}

/// Inject `text` into `target`, if and only if `target` still holds focus.
///
/// This is the only way to synthesise input in this crate. It re-verifies before every
/// injection, with no bypass — that is charter invariant 4, and making it structural is
/// why the synthesis functions below are private.
pub fn inject(
    text: &str,
    target: &TargetIdentity,
    method: Method,
) -> Result<Injection, InjectError> {
    inject_cancellable(text, target, method, &|| false)
}

/// Cancellation is checked again at the synthesis boundary, after clipboard preparation.
/// Target verification is also repeated there because opening the clipboard can wait.
pub fn inject_cancellable(
    text: &str,
    target: &TargetIdentity,
    method: Method,
    cancelled: &dyn Fn() -> bool,
) -> Result<Injection, InjectError> {
    // G2's enforcement point. Nothing above this line may be reordered below it.
    match target.verify()? {
        crate::target::Verification::Mismatch { current } => {
            return Ok(Injection::Blocked { current });
        }
        crate::target::Verification::Match => {}
    }

    if cancelled() {
        return Err(InjectError::Cancelled);
    }
    if text.is_empty() {
        return Ok(Injection::Inserted { method, chars: 0 });
    }

    match method {
        Method::SendInputUnicode => {
            #[cfg(windows)]
            {
                sendinput::send_unicode(text)?;
                Ok(Injection::Inserted {
                    method,
                    chars: text.chars().count(),
                })
            }
            // Charter invariant 17: fail loudly. A non-Windows stub that returned success
            // would report text delivered that was never synthesised.
            #[cfg(not(windows))]
            {
                Err(InjectError::UnsupportedPlatform)
            }
        }
        Method::Clipboard => {
            #[cfg(windows)]
            {
                clipboard::paste(text, &|| {
                    if cancelled() {
                        return Err(InjectError::Cancelled);
                    }
                    if !target.verify()?.is_match() {
                        return Err(InjectError::Failed(
                            "target changed while preparing paste".into(),
                        ));
                    }
                    if cancelled() {
                        return Err(InjectError::Cancelled);
                    }
                    Ok(())
                })?;
                Ok(Injection::Inserted {
                    method,
                    chars: text.chars().count(),
                })
            }
            #[cfg(not(windows))]
            {
                Err(InjectError::UnsupportedPlatform)
            }
        }
        other => Err(InjectError::Unimplemented(other)),
    }
}
