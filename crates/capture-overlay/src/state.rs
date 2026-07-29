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

use std::time::Instant;

/// Whether the overlay is showing, and as what.
///
/// §8.1 lists eight rows; two are implemented. The rest are named in this module's
/// documentation with the reason each is absent, rather than being added as variants that
/// render nothing — a variant that exists and does nothing is indistinguishable from a bug
/// at the call site.
#[derive(Debug, Clone, Copy, PartialEq)]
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
    #[must_use]
    pub fn animates(&self) -> bool {
        matches!(self, OverlayState::Recording { .. })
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
            OverlayState::Hidden | OverlayState::Recording { .. } => true,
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
    }
}
