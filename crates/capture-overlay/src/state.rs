//! What the overlay is currently showing.
//!
//! ## Why this enum is here and not in `capture-core`
//!
//! It looks like pipeline state, and both front ends will eventually consume it, which is
//! the argument for putting it in the core. It is not.
//!
//! §8.1's table is a **display** taxonomy: `Inserted` is defined as "brief", `Refining` as
//! "skipped entirely when the LLM pass is skipped", `Preview` as text plus three buttons.
//! Those are presentation decisions with durations and copy attached, not stages of any
//! computation. The core's outputs — `ptt::Action`, `Injection`, `SttError`,
//! `metrics::Timeline` — are what actually happen; mapping them onto these rows is this
//! crate's job. Putting the enum in the core would give the core variants that nothing in
//! the core produces, which is what invariant 15 exists to prevent. If `capture-settings`
//! turns out to need it in Phase 6, it can be promoted then, with a reason.

use std::sync::Arc;
use std::time::{Duration, Instant};

/// How long [`OverlayState::Inserted`] stays on screen before dismissing itself.
///
/// Two values, because the clipboard variant has strictly more to read and the disclosure
/// is the point of showing it at all (invariant 5). A confirmation the user cannot finish
/// reading is a confirmation that was not made.
const INSERTED_DWELL: Duration = Duration::from_millis(1400);
const INSERTED_DWELL_CLIPBOARD: Duration = Duration::from_millis(2600);

/// Whether the overlay is showing, and as what.
///
/// §8.1 lists eight rows; four are implemented. The rest are named in this module's
/// documentation with the reason each is absent, rather than being added as variants that
/// render nothing — a variant that exists and does nothing is indistinguishable from a bug
/// at the call site.
///
/// Not `Copy`: [`OverlayState::Inserted`] carries the target application's name. Cloning is
/// a refcount bump, and it happens once per redraw, which is nothing against a Direct2D
/// frame.
#[derive(Debug, Clone, PartialEq)]
pub enum OverlayState {
    /// Nothing on screen. The window still exists, so showing again costs no window
    /// creation.
    Hidden,

    /// §8.1's Recording row: live level meter, elapsed time, "Esc to cancel".
    Recording {
        /// When the recording began, for the elapsed counter. The overlay is told rather
        /// than starting its own clock, so the number matches the audio and not the moment
        /// a message happened to be delivered.
        since: Instant,
        /// §8.1's Locked row — double-tap engaged, so the key need not be held. Renders as
        /// Recording plus an indicator rather than as a separate layout, which is what the
        /// table describes ("Same, plus a lock indicator").
        locked: bool,
    },

    /// §8.1's Transcribing row, **reduced**: the key is up and the request is in flight.
    ///
    /// §8.1 defines this row as a rolling partial transcript, valuable for two distinct
    /// reasons — proof of progress, and the chance to abort early once the user can see it
    /// went wrong. Neither the partial text nor the early abort exists here:
    ///
    /// - Partials need streaming transcription (§5.1), and no deployment on the configured
    ///   Azure resource offers it.
    /// - Early abort needs the transcription request to be cancellable, and the harness
    ///   calls it synchronously — so an "Esc to cancel" hint would be a lie, and is absent
    ///   rather than decorative.
    ///
    /// What is left makes exactly one claim, which is true: still working. That is enough
    /// to justify the variant, because the alternative is the overlay vanishing for the
    /// length of a network round trip and reappearing — see this module's tests. When
    /// streaming arrives this variant gains a field rather than being replaced.
    Transcribing {
        /// Carried over from [`OverlayState::Recording`] rather than restarted, so the
        /// elapsed counter runs continuously across the transition instead of resetting to
        /// zero at the exact moment the user is watching it.
        since: Instant,
    },

    /// §8.1's Inserted row: "Target app name, brief". Dismisses itself — see
    /// [`OverlayState::dwell`].
    Inserted {
        /// The executable the text landed in, from the re-verified target identity (G2).
        /// `Arc<str>` rather than `String` because this is cloned per redraw and never
        /// mutated.
        app: Arc<str>,
        /// How much text landed. Cheap reassurance that the whole dictation arrived.
        chars: usize,
        /// Whether the clipboard was used, and therefore whether a clipboard manager now
        /// holds a permanent copy of this dictation.
        ///
        /// **Invariant 5 requires this disclosure to be in the overlay**, not only in a log:
        /// "tell the user in the overlay that the clipboard was touched". Until this
        /// variant existed the harness printed it to a console the user is not looking at,
        /// which satisfied the letter of nothing.
        clipboard: bool,
    },
}

impl OverlayState {
    #[must_use]
    pub fn is_visible(&self) -> bool {
        !matches!(self, OverlayState::Hidden)
    }

    /// Whether this state needs a redraw on a timer rather than only when it changes.
    ///
    /// True for anything with a live element. The timer is what drives the level meter and
    /// the elapsed counter, and it is stopped otherwise so that an idle overlay costs
    /// nothing.
    ///
    /// `Transcribing` animates for its elapsed counter alone — there is no meter, because a
    /// meter fed by a microphone that is no longer recording would freeze mid-waveform and
    /// read as a hang. A counter that keeps moving is the honest version of the same signal.
    #[must_use]
    pub fn animates(&self) -> bool {
        matches!(self, OverlayState::Recording { .. } | OverlayState::Transcribing { .. })
    }

    /// How long this state stays up on its own before the overlay hides itself, if at all.
    ///
    /// `None` means two different things, and both are correct: `Hidden` has nothing to
    /// dismiss, while `Recording` and `Transcribing` are driven entirely by the caller and
    /// end when the pipeline says so. A state that should persist until dismissed —
    /// §8.1's `Failed` and `Blocked`, when they arrive — returns `None` too, and that is
    /// deliberate rather than an oversight.
    ///
    /// Only §8.1's "brief" rows return `Some`.
    #[must_use]
    pub fn dwell(&self) -> Option<Duration> {
        match self {
            OverlayState::Inserted { clipboard: true, .. } => Some(INSERTED_DWELL_CLIPBOARD),
            OverlayState::Inserted { clipboard: false, .. } => Some(INSERTED_DWELL),
            OverlayState::Hidden
            | OverlayState::Recording { .. }
            | OverlayState::Transcribing { .. } => None,
        }
    }

    /// Whether mouse input should pass straight through to the window underneath.
    ///
    /// §8.1 says the overlay is click-through, and for every state implemented today that
    /// is right. It is a per-state property rather than a fixed window style because two
    /// of the states still to come are not: `Preview` carries accept/discard/edit (§5.4)
    /// and `Blocked` carries paste-anyway, and a click-through window cannot receive
    /// either. Deciding that now costs one method; discovering it in Phase 7 would cost a
    /// window rewrite.
    #[must_use]
    pub fn click_through(&self) -> bool {
        match self {
            OverlayState::Hidden
            | OverlayState::Recording { .. }
            | OverlayState::Transcribing { .. }
            | OverlayState::Inserted { .. } => true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hidden_is_not_visible_and_does_not_animate() {
        assert!(!OverlayState::Hidden.is_visible());
        assert!(!OverlayState::Hidden.animates());
    }

    #[test]
    fn recording_is_visible_and_animates() {
        // The level meter and the elapsed counter both change without the state changing,
        // so this is what starts the redraw timer.
        let s = OverlayState::Recording { since: Instant::now(), locked: false };
        assert!(s.is_visible());
        assert!(s.animates());
    }

    #[test]
    fn locking_does_not_change_the_layout_only_the_indicator() {
        // §8.1: the Locked row is "Same, plus a lock indicator".
        let since = Instant::now();
        let unlocked = OverlayState::Recording { since, locked: false };
        let locked = OverlayState::Recording { since, locked: true };
        assert_eq!(unlocked.is_visible(), locked.is_visible());
        assert_eq!(unlocked.animates(), locked.animates());
        assert_eq!(unlocked.click_through(), locked.click_through());
        assert_ne!(unlocked, locked, "but they are still different states to render");
    }

    #[test]
    fn every_implemented_state_is_click_through() {
        // Guards the §8.1 requirement from the direction it will break: a later state that
        // needs clicks must set this false rather than quietly inheriting true.
        assert!(OverlayState::Hidden.click_through());
        assert!(
            OverlayState::Recording { since: Instant::now(), locked: true }.click_through(),
            "the overlay must never intercept a click meant for the app underneath"
        );
        assert!(OverlayState::Transcribing { since: Instant::now() }.click_through());
        assert!(inserted(false).click_through());
    }

    fn inserted(clipboard: bool) -> OverlayState {
        OverlayState::Inserted { app: "notepad.exe".into(), chars: 42, clipboard }
    }

    #[test]
    fn the_whole_dictation_is_covered_by_a_visible_state() {
        // The reason `Transcribing` exists at all. Before it, the overlay hid at key-up and
        // the next thing on screen was the text itself — a network round trip later. Adding
        // `Inserted` on its own would have made that worse, not better: the pill would have
        // vanished and then flashed back for a moment.
        //
        // This asserts the property that decision was made to get: every stage from
        // key-down to dismissal has something on screen.
        let since = Instant::now();
        for stage in [
            OverlayState::Recording { since, locked: false },
            OverlayState::Recording { since, locked: true },
            OverlayState::Transcribing { since },
            inserted(false),
            inserted(true),
        ] {
            assert!(stage.is_visible(), "{stage:?} leaves a gap in the dictation");
        }
    }

    #[test]
    fn only_the_brief_states_dismiss_themselves() {
        // §8.1 calls `Inserted` "brief"; `Recording` and `Transcribing` end when the
        // pipeline says so, not on a clock.
        assert!(inserted(false).dwell().is_some());
        assert!(inserted(true).dwell().is_some());
        assert_eq!(OverlayState::Hidden.dwell(), None);
        assert_eq!(OverlayState::Recording { since: Instant::now(), locked: false }.dwell(), None);
        assert_eq!(OverlayState::Transcribing { since: Instant::now() }.dwell(), None);
    }

    #[test]
    fn the_clipboard_disclosure_gets_longer_to_read() {
        // Invariant 5 puts the clipboard disclosure in the overlay, which only counts if it
        // is on screen long enough to read. It carries strictly more text than the plain
        // confirmation, so it must not share the shorter dwell.
        let plain = inserted(false).dwell().expect("brief state");
        let disclosed = inserted(true).dwell().expect("brief state");
        assert!(
            disclosed > plain,
            "the clipboard warning is the longer message and must outlast the plain one"
        );
    }

    #[test]
    fn transcribing_animates_but_has_no_meter_to_drive() {
        // It animates for the elapsed counter alone. If this ever stops animating the
        // counter freezes, and a frozen counter during a network wait reads as a crash.
        let s = OverlayState::Transcribing { since: Instant::now() };
        assert!(s.animates());
        assert!(s.is_visible());
    }

    #[test]
    fn inserted_does_not_animate() {
        // Nothing on it moves, so the redraw timer must stay off — a static pill spinning
        // the compositor at 33 Hz for no visible change is exactly the kind of idle cost
        // `animates()` exists to prevent.
        assert!(!inserted(true).animates());
    }
}
