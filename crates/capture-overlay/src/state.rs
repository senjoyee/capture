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

use std::borrow::Cow;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// How long [`OverlayState::Inserted`] stays on screen before dismissing itself.
///
/// Two values, because the clipboard variant has strictly more to read and the disclosure
/// is the point of showing it at all (invariant 5). A confirmation the user cannot finish
/// reading is a confirmation that was not made.
const INSERTED_DWELL: Duration = Duration::from_millis(1400);
const INSERTED_DWELL_CLIPBOARD: Duration = Duration::from_millis(2600);

/// Pill size in device-independent pixels. See [`OverlayState::size_dip`] for why the
/// width is per-state rather than one constant.
pub(crate) const DEFAULT_WIDTH_DIP: f32 = 380.0;
pub(crate) const DEFAULT_HEIGHT_DIP: f32 = 64.0;
/// Preview shows a transcript over several lines, so it is the one state that is also
/// taller. See `render`'s `PREVIEW_MAX_CHARS` for what happens when the text does not fit.
pub(crate) const PREVIEW_WIDTH_DIP: f32 = 560.0;
pub(crate) const PREVIEW_HEIGHT_DIP: f32 = 168.0;

/// The near-live transcript pill: `Recording` and `Transcribing` while they carry `live`
/// text. Same width as `Preview`, a little shorter. Fixed from key-down (even while the text
/// is still empty) so that the first words arriving never resize or move the pill under the
/// user's eyes. See [`OverlayState::size_dip`].
pub(crate) const LIVE_WIDTH_DIP: f32 = 560.0;
pub(crate) const LIVE_HEIGHT_DIP: f32 = 116.0;
/// The status row (dot, elapsed, meter, hint) is always the top `DEFAULT_HEIGHT_DIP` of the
/// pill. In the default pill that is the whole pill; in the live pill the transcript sits
/// below it. Every status widget centres on this, never on the pill's own height.
pub(crate) const STATUS_ROW_DIP: f32 = DEFAULT_HEIGHT_DIP;
/// How many characters of the live transcript are shown. See [`tail_for_display`].
pub(crate) const LIVE_TAIL_CHARS: usize = 150;

/// Wide enough for the message plus a paste-anyway button and a dismiss control.
///
/// Sized against the *longest* case, not the example: the message names an executable, and
/// `msedgewebview2.exe` is twice `slack.exe`. The copy in `render` is also deliberately
/// shorter than §8.1's illustrative wording — the ellipsis trimming would otherwise eat the
/// end of the sentence, which is where the meaning is.
pub(crate) const BLOCKED_WIDTH_DIP: f32 = 560.0;

/// `Failed` carries an error message, which is the least predictable string the overlay
/// ever shows — it comes from a transport, a provider, or Windows, and none of them were
/// written with a 560 DIP pill in mind. It gets the same width as `Blocked` and relies on
/// the same ellipsis trimming; the *reason* is one line and the recovery is the button, so
/// a trimmed message costs detail rather than meaning.
pub(crate) const FAILED_WIDTH_DIP: f32 = BLOCKED_WIDTH_DIP;

// Guards against a units mix-up: these are DIPs, so they must be plausible as logical
// sizes rather than as pixels on any particular display. Checked at compile time, in every
// build, not just under `cargo test`.
const _: () = assert!(DEFAULT_WIDTH_DIP > 100.0 && DEFAULT_WIDTH_DIP < 800.0);
const _: () = assert!(DEFAULT_HEIGHT_DIP > 20.0 && DEFAULT_HEIGHT_DIP < 200.0);
const _: () = assert!(BLOCKED_WIDTH_DIP > DEFAULT_WIDTH_DIP && BLOCKED_WIDTH_DIP < 900.0);
const _: () = assert!(PREVIEW_HEIGHT_DIP > DEFAULT_HEIGHT_DIP && PREVIEW_HEIGHT_DIP < 400.0);
const _: () = assert!(LIVE_WIDTH_DIP > DEFAULT_WIDTH_DIP && LIVE_WIDTH_DIP < 900.0);
const _: () = assert!(LIVE_HEIGHT_DIP > STATUS_ROW_DIP && LIVE_HEIGHT_DIP < 400.0);
const _: () = assert!(STATUS_ROW_DIP <= DEFAULT_HEIGHT_DIP);

/// Whether the overlay is showing, and as what.
///
/// §8.1 lists eight rows; seven are implemented. The rest are named in this module's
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
        /// Near-live transcript: the words recognised so far, display-only. `None` is
        /// today's 380x64 pill, unchanged. `Some` (even `Some("")`) is the taller live
        /// pill, so the size is fixed from key-down. Never injected; the typed text comes
        /// only from the single full pass at release.
        live: Option<Arc<str>>,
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
        /// The last live text, carried over from [`OverlayState::Recording`] (dimmed on
        /// screen, because it is about to be replaced by the real result). `None` keeps
        /// the default pill.
        live: Option<Arc<str>>,
    },

    /// §8.1's Refining row: the conditional model pass is in flight.
    ///
    /// Brief; **must never flash when the pass is skipped** (§8.1). The harness shows this
    /// only after triggers say a refine attempt will run. Same reduced contract as
    /// [`Self::Transcribing`]: no Esc abort (the HTTP call is blocking), animated elapsed
    /// counter, click-through, default size.
    Refining {
        /// Carried from [`Self::Transcribing`] so the counter does not restart at the
        /// refine boundary.
        since: Instant,
    },

    /// §8.1's Preview row (§5.4): the transcript, held for the user to accept or discard
    /// **before** anything is injected.
    ///
    /// Off by default for speed — it deliberately breaks G1's latency promise by putting a
    /// human decision in the middle — and on by default for terminals, where §5.4's
    /// justification is specific: a wrong paste into a shell does not merely insert wrong
    /// text, it *runs* it.
    ///
    /// ## Two limitations, stated because both weaken the reason this exists
    ///
    /// - **`edit` is not built.** §5.4 asks for accept/discard/edit. Editing needs the
    ///   window to take keyboard input, which it has never done, and a caret and selection
    ///   with it. Accept and discard are the two that make the safety property work at all.
    /// - **Long transcripts are truncated for display** (see `render`), and Accept remains
    ///   pressable on text the user can only partly see. That is a real weakening of the
    ///   guarantee in exactly the case it was built for, so the truncation is shown with a
    ///   count of what is hidden rather than a bare ellipsis — the user is told the text is
    ///   longer than the box, not left to infer it.
    ///
    /// `Esc` does not discard, for the same reason it does not dismiss `Blocked`:
    /// `Ptt::consumes_escape` is false once the key is released, so `Esc` belongs to the
    /// application underneath. Backing out of a confirmation with `Esc` is a strong reflex,
    /// and here it would go to the wrong place — which is why Discard is a visible control.
    /// The session also clears the hook's processing gate once this pill is shown, so the
    /// hook does not swallow `Esc` while it waits (same for `Blocked`).
    Preview {
        /// The transcript, exactly as it would be injected.
        text: Arc<str>,
        /// Where it will go if accepted. Shown because the decision is partly about
        /// destination, and G2 will re-check this identity when Accept runs.
        app: Arc<str>,
    },

    /// §8.1's Blocked row: G2 refused the injection because focus moved.
    ///
    /// The first state that is not click-through and the first that is not the default
    /// size, because it is the first that the user has to act on. It does not dismiss
    /// itself: the text is being held, and a confirmation that vanishes on a timer would
    /// throw away a dictation the user was just told was safe.
    Blocked {
        /// The executable the text was *meant* for — the identity captured at record
        /// start, not whatever stole focus.
        ///
        /// §7.6 is explicit about this: "the overlay's message names the *captured* window
        /// ('Slack is no longer active'), not `current` — the user is being told where
        /// their text was going, not where their focus wandered to."
        intended: Arc<str>,
        /// Whether a paste-anyway attempt has already been refused.
        ///
        /// Windows may decline to restore focus, and the documentation is explicit that it
        /// can do so even when every documented condition is met. When that happens the
        /// copy changes from an offer into an instruction — click the window yourself,
        /// then press this again — because a button that silently does nothing reads as
        /// broken software rather than as a refused request.
        retried: bool,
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

    /// §8.1's Failed row: "Error, plus retry. Never a dead end (G3)."
    ///
    /// ## What the retry actually promises, and what it does not
    ///
    /// G3 is a durability guarantee: a failed dictation is retryable *including after a
    /// restart*, without the user speaking again. The audio is spooled to disk, so it
    /// survives. What the button does is narrower and is stated here rather than implied:
    /// within the running session it re-runs the failed transcription against the window
    /// captured when recording started, and the result always previews. The target is
    /// re-verified when the text lands. A saved item with no target (found through tray
    /// recovery) has nothing to run against, so it offers no button and waits for the
    /// dictate hotkey to bind a window.
    ///
    /// That is worth building now anyway. Before this variant, every failure path hid the
    /// overlay and the audio was discarded on the spot — so the case G3 exists to prevent
    /// was not merely undurable, it was unrecoverable even with the bytes still in hand.
    /// Phase 5 replaces the memory with a spool and the same button starts surviving
    /// restarts; nothing on screen changes.
    ///
    /// ## Why `retryable` is a field and not an assumption
    ///
    /// Not every failure has something to run again. A transcription error does — the
    /// audio is held. An injection error does not, under this variant: re-running an
    /// injection is a different operation on different state, and one button that means
    /// two things would eventually run the wrong one. Those failures are still *shown*
    /// here, with the reason, because hiding the overlay told the user nothing at all;
    /// they simply do not offer a button.
    ///
    /// Like `Blocked`, this never dismisses itself. It is the only thing standing between
    /// the user and a dictation they would otherwise have to speak again.
    Failed {
        /// One line saying what went wrong, in the user's terms where possible.
        ///
        /// Trimmed with an ellipsis when it will not fit (see `render`), which is why the
        /// caller should put the *kind* of failure first and the provider's detail second
        /// — the trimming eats the end.
        reason: Arc<str>,
        /// Whether the caller is holding what a retry would need.
        ///
        /// The button appears only when this is true. A Retry that cannot retry is worse
        /// than no button: it teaches the user that the recovery path does not work, in
        /// the one state whose entire purpose is that there is a recovery path.
        retryable: bool,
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
        matches!(
            self,
            OverlayState::Recording { .. }
                | OverlayState::Transcribing { .. }
                | OverlayState::Refining { .. }
        )
    }

    /// The pill's size in device-independent pixels, which is a property of the state.
    ///
    /// `Blocked` carries a sentence and two controls where the others carry a word and a
    /// number, and §8.1's own example copy ("Focus changed — Slack is no longer active")
    /// does not fit the default width before a button is added. Shrinking the copy to fit
    /// would cost the dismiss control, which cannot be dropped: `Esc` is unavailable here,
    /// because `Ptt::consumes_escape` is false once the key is released, so a click is the
    /// only way out.
    ///
    /// The renderer is rebuilt when this changes. That is the same machinery a DPI change
    /// already uses, so the cost is a rebuild on a transition the user is watching anyway.
    #[must_use]
    pub fn size_dip(&self) -> (f32, f32) {
        match self {
            OverlayState::Blocked { .. } => (BLOCKED_WIDTH_DIP, DEFAULT_HEIGHT_DIP),
            OverlayState::Failed { .. } => (FAILED_WIDTH_DIP, DEFAULT_HEIGHT_DIP),
            OverlayState::Preview { .. } => (PREVIEW_WIDTH_DIP, PREVIEW_HEIGHT_DIP),
            // Live mode is decided by the field being present, not by its contents, so
            // the pill does not change size when the first words arrive.
            OverlayState::Recording { live: Some(_), .. }
            | OverlayState::Transcribing { live: Some(_), .. } => {
                (LIVE_WIDTH_DIP, LIVE_HEIGHT_DIP)
            }
            OverlayState::Hidden
            | OverlayState::Recording { .. }
            | OverlayState::Transcribing { .. }
            | OverlayState::Refining { .. }
            | OverlayState::Inserted { .. } => (DEFAULT_WIDTH_DIP, DEFAULT_HEIGHT_DIP),
        }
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
            | OverlayState::Transcribing { .. }
            | OverlayState::Refining { .. }
            // Both hold a dictation the user has not decided about. Timing out would
            // discard text on a clock — and for `Preview`, would also mean a dictation
            // could be injected or dropped by inaction, which is the opposite of the
            // point.
            | OverlayState::Blocked { .. }
            | OverlayState::Preview { .. }
            // And `Failed` is holding the only remaining copy of a dictation. A dwell here
            // would throw away audio the user was just offered the chance to retry —
            // §8.1's "never a dead end" turned into a dead end on a timer.
            | OverlayState::Failed { .. } => None,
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
            | OverlayState::Refining { .. }
            | OverlayState::Inserted { .. } => true,
            // The states this method was written for. Every other row reports; these ask,
            // and a click-through window cannot be answered.
            //
            // `Failed` is here even when it is not retryable, because it still carries a
            // dismiss control — and it has to. `Esc` is unavailable once the key is
            // released (`Ptt::consumes_escape` is false), so a click is the only way to
            // clear a pill that never dismisses itself.
            OverlayState::Blocked { .. }
            | OverlayState::Preview { .. }
            | OverlayState::Failed { .. } => false,
        }
    }
}

/// A rectangle in device-independent pixels.
///
/// Defined once and used twice — `render` draws these and `window` hit-tests them. Two
/// copies of the geometry would drift, and the symptom would be a button that is visibly
/// in one place and clickable in another, which is a genuinely confusing thing to debug.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

impl Rect {
    /// Whether a point in **physical pixels** falls inside this rectangle.
    ///
    /// Mouse messages arrive in physical pixels; this geometry is in DIPs. Converting the
    /// point rather than the rectangle keeps the layout in one unit throughout.
    #[must_use]
    pub fn contains_px(&self, x: i32, y: i32, dpi: u32) -> bool {
        let s = dpi as f32 / 96.0;
        let (x, y) = (x as f32 / s, y as f32 / s);
        x >= self.left && x < self.right && y >= self.top && y < self.bottom
    }
}

/// What a click on the overlay landed on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hit {
    /// `Preview`: inject the transcript. Runs the ordinary `inject` path, so G2 still
    /// re-verifies and a focus change during deliberation escalates to `Blocked`.
    Accept,
    /// `Blocked`: restore focus to the intended window, then inject.
    PasteAnyway,
    /// `Failed`: run the failed operation again with what the caller is still holding.
    ///
    /// Only ever produced by a state with `retryable: true`, and that flag is only set by
    /// a caller that has the input in hand. The overlay does not know what the operation
    /// *is* — see [`OverlayState::Failed`] for why that is one operation and not two.
    Retry,
    /// Drop the held text and hide. Shared by both states, because "discard this preview"
    /// and "dismiss this blocked dictation" are the same action on the same slot.
    Dismiss,
}

/// Height of the controls, and their inset from the pill's edge.
const BUTTON_HEIGHT_DIP: f32 = 30.0;
const BUTTON_MARGIN_DIP: f32 = 12.0;
const PASTE_WIDTH_DIP: f32 = 108.0;
/// Narrower than `Paste anyway` because the label is one short word, and deliberately not
/// a glyph: a circular-arrow icon beside a `✕` reads as a pair of decorations, and this is
/// the one control in the product that stands between the user and speaking again.
const RETRY_WIDTH_DIP: f32 = 76.0;
const DISMISS_WIDTH_DIP: f32 = 72.0;
/// `Preview`'s two controls are both labelled words rather than a word and a glyph, because
/// the choice they present is symmetrical: neither accepting nor discarding is the obvious
/// default, and a bare `✕` next to `Accept` would imply one.
const PREVIEW_BUTTON_WIDTH_DIP: f32 = 96.0;
const PREVIEW_BUTTON_GAP_DIP: f32 = 8.0;

impl OverlayState {
    /// Lay controls out along the pill's vertical centre, packed against the right edge.
    ///
    /// Takes them left-to-right as they will read on screen and returns them the same way,
    /// so the order in the call is the order on the pill. Shared by `Blocked` and `Failed`
    /// rather than written twice: these two rows are the same shape — a sentence, then
    /// controls — and the second copy of this arithmetic is where the drawn button and the
    /// clickable button would start to drift.
    fn centred_row(&self, controls: &[(Hit, f32)]) -> Vec<(Hit, Rect)> {
        let (w, h) = self.size_dip();
        let top = (h - BUTTON_HEIGHT_DIP) / 2.0;
        let bottom = top + BUTTON_HEIGHT_DIP;

        // Placed from the right edge inwards, then reversed, because the rightmost
        // control's position is the one that is fixed. Laying out from the left would make
        // every button's position depend on the total width and shift them all whenever a
        // control appeared or vanished — which for `Failed` it does.
        let mut right = w - BUTTON_MARGIN_DIP;
        let mut out = Vec::with_capacity(controls.len());
        for (hit, width) in controls.iter().rev() {
            let left = right - width;
            out.push((*hit, Rect { left, top, right, bottom }));
            right = left - BUTTON_MARGIN_DIP / 2.0;
        }
        out.reverse();
        out
    }

    /// The clickable regions of this state, in DIPs.
    ///
    /// Empty for every click-through state, which is the invariant that keeps the two
    /// concepts from drifting apart: a state with hit targets that passes clicks through
    /// has controls the user can see and cannot press.
    #[must_use]
    pub fn hit_targets(&self) -> Vec<(Hit, Rect)> {
        match self {
            OverlayState::Blocked { .. } => {
                self.centred_row(&[(Hit::PasteAnyway, PASTE_WIDTH_DIP), (Hit::Dismiss, DISMISS_WIDTH_DIP)])
            }
            // The one state whose controls depend on its own contents: a failure with
            // nothing to run again offers only the way out. See [`OverlayState::Failed`].
            OverlayState::Failed { retryable: true, .. } => {
                self.centred_row(&[(Hit::Retry, RETRY_WIDTH_DIP), (Hit::Dismiss, DISMISS_WIDTH_DIP)])
            }
            OverlayState::Failed { retryable: false, .. } => {
                self.centred_row(&[(Hit::Dismiss, DISMISS_WIDTH_DIP)])
            }
            // Preview's controls sit on a bottom row rather than centred, because the pill
            // is tall and the transcript occupies the space above them.
            OverlayState::Preview { .. } => {
                let (w, h) = self.size_dip();
                let bottom = h - BUTTON_MARGIN_DIP - 4.0;
                let top = bottom - BUTTON_HEIGHT_DIP;

                let accept_right = w - BUTTON_MARGIN_DIP - 4.0;
                let accept_left = accept_right - PREVIEW_BUTTON_WIDTH_DIP;
                let discard_right = accept_left - PREVIEW_BUTTON_GAP_DIP;
                let discard_left = discard_right - PREVIEW_BUTTON_WIDTH_DIP;

                vec![
                    (Hit::Accept, Rect {
                        left: accept_left,
                        top,
                        right: accept_right,
                        bottom,
                    }),
                    (Hit::Dismiss, Rect {
                        left: discard_left,
                        top,
                        right: discard_right,
                        bottom,
                    }),
                ]
            }
            OverlayState::Hidden
            | OverlayState::Recording { .. }
            | OverlayState::Transcribing { .. }
            | OverlayState::Refining { .. }
            | OverlayState::Inserted { .. } => Vec::new(),
        }
    }

    /// Whether this state's dismiss control clears a held dictation rather than just the
    /// pill, which is what decides the label on it.
    ///
    /// `Preview` and `Failed` both hold something the user would have to speak again;
    /// `Blocked` does too. The distinction the *label* needs is narrower: "Discard" belongs
    /// next to a second worded button offering the opposite choice, and a bare `✕` belongs
    /// where the dismiss is the only worded thing in reach. See `render`'s `draw_controls`.
    #[must_use]
    pub fn dismiss_is_a_choice(&self) -> bool {
        matches!(self, OverlayState::Preview { .. } | OverlayState::Blocked { .. } | OverlayState::Failed { retryable: true, .. })
    }

    /// The area the transcript is drawn into, for [`OverlayState::Preview`].
    ///
    /// Defined here beside the controls so the text box and the buttons cannot overlap by
    /// drifting apart — the same reason the hit geometry lives in this module.
    #[must_use]
    pub fn text_area(&self) -> Option<Rect> {
        match self {
            OverlayState::Preview { .. } => {
                let (w, h) = self.size_dip();
                let controls_top = self
                    .hit_targets()
                    .iter()
                    .map(|(_, r)| r.top)
                    .fold(h, f32::min);
                Some(Rect {
                    left: 24.0,
                    top: 18.0,
                    right: w - 24.0,
                    bottom: controls_top - 10.0,
                })
            }
            _ => None,
        }
    }

    /// The area the near-live transcript is drawn into. `Some` only for `Recording` and
    /// `Transcribing` in live mode. Kept apart from [`Self::text_area`], which is
    /// `Preview`'s and is guarded to stay `Preview`'s alone.
    ///
    /// Sits entirely below the status row's widgets (the meter's bars reach 13 DIP either
    /// side of the row's centre).
    #[must_use]
    pub fn live_text_area(&self) -> Option<Rect> {
        match self {
            OverlayState::Recording { live: Some(_), .. }
            | OverlayState::Transcribing { live: Some(_), .. } => {
                let (w, h) = self.size_dip();
                Some(Rect {
                    left: 24.0,
                    top: STATUS_ROW_DIP - 6.0,
                    right: w - 24.0,
                    bottom: h - 14.0,
                })
            }
            _ => None,
        }
    }

    /// This state with its live text replaced, or `None` if the state is not in live mode.
    ///
    /// `None` means "ignore the update": a late text for a state that is no longer
    /// `Recording`/`Transcribing`, or one shown without live mode, must not resize the pill
    /// or turn it into something it was not. `since` and `locked` are preserved, so the
    /// elapsed counter does not restart.
    #[must_use]
    pub fn with_live_text(&self, text: Arc<str>) -> Option<OverlayState> {
        match self {
            OverlayState::Recording { since, locked, live: Some(_) } => {
                Some(OverlayState::Recording { since: *since, locked: *locked, live: Some(text) })
            }
            OverlayState::Transcribing { since, live: Some(_) } => {
                Some(OverlayState::Transcribing { since: *since, live: Some(text) })
            }
            _ => None,
        }
    }

    /// Which control, if any, a click in physical pixels landed on.
    #[must_use]
    pub fn hit_test(&self, x: i32, y: i32, dpi: u32) -> Option<Hit> {
        self.hit_targets()
            .into_iter()
            .find(|(_, r)| r.contains_px(x, y, dpi))
            .map(|(h, _)| h)
    }
}

/// The last `max_chars` characters of a live transcript, for display.
///
/// The live box holds about two lines, and the newest words are the ones that matter, so
/// the *end* is kept. Rules:
///
/// - Counts `char`s, never bytes, so a multi-byte character is never split.
/// - Text that already fits is returned untouched (and borrowed, so a redraw at 33 Hz does
///   not allocate). This also makes the function idempotent.
/// - Otherwise the cut moves forward to a word boundary, so the first word shown is whole,
///   and a leading "…" says there is more before it. The result, ellipsis included, is at
///   most `max_chars` characters.
/// - A single unbroken run with no space (long URL, no-space scripts) is cut mid-word
///   rather than shown as nothing.
pub(crate) fn tail_for_display(text: &str, max_chars: usize) -> Cow<'_, str> {
    let total = text.chars().count();
    if total <= max_chars || max_chars == 0 {
        return Cow::Borrowed(text);
    }
    let keep = max_chars - 1; // room for the "…"
    let start = text.char_indices().nth(total - keep).map_or(text.len(), |(i, _)| i);
    let slice = &text[start..];

    let at_boundary = text[..start].chars().next_back().is_some_and(char::is_whitespace);
    let rest = if at_boundary {
        slice.trim_start()
    } else {
        match slice.find(char::is_whitespace) {
            Some(i) => slice[i..].trim_start(),
            None => slice,
        }
    };
    // Dropping the partial first word must not drop everything.
    let rest = if rest.is_empty() { slice.trim_start() } else { rest };
    Cow::Owned(format!("…{rest}"))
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
        let s = OverlayState::Recording { since: Instant::now(), locked: false, live: None };
        assert!(s.is_visible());
        assert!(s.animates());
    }

    #[test]
    fn locking_does_not_change_the_layout_only_the_indicator() {
        // §8.1: the Locked row is "Same, plus a lock indicator".
        let since = Instant::now();
        let unlocked = OverlayState::Recording { since, locked: false, live: None };
        let locked = OverlayState::Recording { since, locked: true, live: None };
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
            OverlayState::Recording { since: Instant::now(), locked: true, live: None }.click_through(),
            "the overlay must never intercept a click meant for the app underneath"
        );
        assert!(OverlayState::Transcribing { since: Instant::now(), live: None }.click_through());
        assert!(OverlayState::Refining { since: Instant::now() }.click_through());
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
            OverlayState::Recording { since, locked: false, live: None },
            OverlayState::Recording { since, locked: true, live: None },
            OverlayState::Transcribing { since, live: None },
            OverlayState::Refining { since },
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
        assert_eq!(OverlayState::Recording { since: Instant::now(), locked: false, live: None }.dwell(), None);
        assert_eq!(OverlayState::Transcribing { since: Instant::now(), live: None }.dwell(), None);
        assert_eq!(OverlayState::Refining { since: Instant::now() }.dwell(), None);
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
        let s = OverlayState::Transcribing { since: Instant::now(), live: None };
        assert!(s.animates());
        assert!(s.is_visible());
    }

    #[test]
    fn refining_mirrors_transcribing_contract() {
        // §8.1: brief, skipped entirely when the LLM pass is skipped — the skip is the
        // caller's job; this state itself must still animate, click through, and never dwell.
        let s = OverlayState::Refining { since: Instant::now() };
        assert!(s.animates());
        assert!(s.is_visible());
        assert!(s.click_through());
        assert_eq!(s.dwell(), None);
        assert_eq!(s.size_dip(), OverlayState::Transcribing { since: Instant::now(), live: None }.size_dip());
        assert!(s.hit_targets().is_empty());
    }

    fn blocked(retried: bool) -> OverlayState {
        OverlayState::Blocked { intended: "slack.exe".into(), retried }
    }

    /// A realistic reason string, not a short one. See
    /// `the_failure_message_column_fits_a_real_provider_error`.
    fn failed(retryable: bool) -> OverlayState {
        OverlayState::Failed {
            reason: "transcription failed — the request timed out".into(),
            retryable,
        }
    }

    fn preview() -> OverlayState {
        OverlayState::Preview {
            text: "git push --force origin main".into(),
            app: "windowsterminal.exe".into(),
        }
    }

    #[test]
    fn preview_holds_until_the_user_decides() {
        // The whole point (§5.4). A dwell here would mean a dictation could be injected or
        // dropped by inaction, in the one situation where the user was asked to choose.
        assert_eq!(preview().dwell(), None);
        assert!(!preview().click_through());
        assert!(preview().is_visible());
        assert!(!preview().animates());
    }

    #[test]
    fn preview_offers_accept_and_discard_and_nothing_else() {
        // Not `PasteAnyway`: that restores focus, which would be wrong here. If focus has
        // moved during deliberation, Accept must fail G2 and escalate to `Blocked`.
        let hits: Vec<Hit> = preview().hit_targets().into_iter().map(|(h, _)| h).collect();
        assert_eq!(hits, vec![Hit::Accept, Hit::Dismiss]);
    }

    #[test]
    fn previews_text_area_does_not_collide_with_its_buttons() {
        // The transcript is the content of this row; a text box overlapping the controls
        // would put words under a button and make the button hard to read.
        let state = preview();
        let (w, h) = state.size_dip();
        let area = state.text_area().expect("preview has a text area");
        assert!(area.left >= 0.0 && area.right <= w);
        assert!(area.top >= 0.0 && area.bottom <= h);
        assert!(area.left < area.right && area.top < area.bottom);
        for (hit, r) in state.hit_targets() {
            assert!(area.bottom <= r.top, "the text area overlaps {hit:?}");
        }
    }

    #[test]
    fn only_preview_has_a_text_area() {
        for state in [
            OverlayState::Hidden,
            OverlayState::Recording { since: Instant::now(), locked: false, live: None },
            OverlayState::Transcribing { since: Instant::now(), live: None },
            OverlayState::Refining { since: Instant::now() },
            inserted(false),
            blocked(false),
            // Deliberately: an error message is closer to a transcript than to a label, so
            // giving `Failed` a text area is the natural mistake. It would also relabel its
            // dismiss button "Discard" — see `render`'s `draw_controls`.
            failed(true),
            failed(false),
        ] {
            assert!(state.text_area().is_none(), "{state:?} should not have a text area");
        }
    }

    #[test]
    fn preview_is_the_only_state_that_is_taller() {
        // Every other row is one line. Preview carries a transcript, so it is the state
        // that made height per-state rather than constant.
        let (_, preview_h) = preview().size_dip();
        let (_, default_h) = inserted(false).size_dip();
        let (_, blocked_h) = blocked(false).size_dip();
        assert!(preview_h > default_h);
        assert_eq!(blocked_h, default_h, "Blocked widened but did not grow taller");
    }

    #[test]
    fn blocked_takes_clicks_and_every_other_state_does_not() {
        // The reason `click_through` was made a per-state method in the first place, back
        // when every state returned true and nothing exercised it.
        assert!(!blocked(false).click_through());
        assert!(!blocked(true).click_through());
    }

    #[test]
    fn a_state_has_hit_targets_exactly_when_it_takes_clicks() {
        // The two must agree. Controls on a click-through window are visible and
        // unpressable; hit targets on a state that does not draw them are dead regions.
        for state in [
            OverlayState::Hidden,
            OverlayState::Recording { since: Instant::now(), locked: false, live: None },
            OverlayState::Transcribing { since: Instant::now(), live: None },
            OverlayState::Refining { since: Instant::now() },
            inserted(true),
            blocked(false),
            blocked(true),
            preview(),
            failed(true),
            failed(false),
        ] {
            assert_eq!(
                state.click_through(),
                state.hit_targets().is_empty(),
                "{state:?} disagrees about whether it is interactive"
            );
        }
    }

    #[test]
    fn blocked_never_dismisses_itself() {
        // It is holding a dictation the user has not decided about. A dwell here would
        // discard text they were just told was being kept.
        assert_eq!(blocked(false).dwell(), None);
        assert_eq!(blocked(true).dwell(), None);
    }

    #[test]
    fn the_message_column_fits_a_realistic_sentence() {
        // Twice now a text column has turned out too narrow for real content, and both
        // times the symptom was cosmetic-looking (wrapped text, then a silent ellipsis)
        // while the cause was arithmetic. This pins the arithmetic.
        //
        // The message is "<exe> is no longer focused". The worst realistic executable name
        // is around 20 characters (`msedgewebview2.exe`), giving ~38 characters, and Segoe
        // UI semi-bold at 15 DIP averages a shade over 7 DIP per character.
        let state = blocked(false);
        let (w, _) = state.size_dip();
        let controls_left =
            state.hit_targets().iter().map(|(_, r)| r.left).fold(w, f32::min);
        // Mirrors `render`'s TEXT_LEFT_DIP; duplicated rather than exported because this is
        // asserting the two modules agree, and importing the value would assume it.
        let text_left = 46.0;
        let column = controls_left - text_left;
        assert!(
            column >= 38.0 * 7.2,
            "message column is {column:.0} DIP, too narrow for a long executable name"
        );
    }

    #[test]
    fn blocked_is_wider_than_the_other_states() {
        // §8.1's example copy plus two controls does not fit the default width, and
        // shrinking the copy would cost the dismiss control, which is the only way out.
        let (blocked_w, blocked_h) = blocked(false).size_dip();
        let (default_w, default_h) = inserted(false).size_dip();
        assert!(blocked_w > default_w);
        assert_eq!(blocked_h, default_h, "only the width changes; the pill stays one line");
    }

    #[test]
    fn the_controls_sit_inside_the_pill_and_do_not_overlap() {
        // A control drawn outside the bitmap is invisible but still clickable, which is
        // the worst of both.
        let state = blocked(false);
        let (w, h) = state.size_dip();
        let targets = state.hit_targets();
        assert_eq!(targets.len(), 2);
        for (hit, r) in &targets {
            assert!(r.left >= 0.0 && r.right <= w, "{hit:?} escapes the pill horizontally");
            assert!(r.top >= 0.0 && r.bottom <= h, "{hit:?} escapes the pill vertically");
            assert!(r.left < r.right && r.top < r.bottom, "{hit:?} is inside out");
        }
        let paste = targets[0].1;
        let dismiss = targets[1].1;
        assert!(paste.right <= dismiss.left, "the two controls overlap");
    }

    #[test]
    fn clicks_land_on_the_control_that_was_drawn_at_that_point() {
        let state = blocked(false);
        let paste = state.hit_targets()[0].1;

        // At 96 dpi, DIPs and pixels are 1:1, so the centre of the drawn rect must hit.
        let cx = ((paste.left + paste.right) / 2.0) as i32;
        let cy = ((paste.top + paste.bottom) / 2.0) as i32;
        assert_eq!(state.hit_test(cx, cy, 96), Some(Hit::PasteAnyway));

        // And at 150% the same *physical* point is a different DIP, so the same control
        // must be found at 1.5x the coordinates. This is the conversion that silently
        // breaks on a secondary monitor if the point is not scaled.
        assert_eq!(
            state.hit_test((cx as f32 * 1.5) as i32, (cy as f32 * 1.5) as i32, 144),
            Some(Hit::PasteAnyway)
        );
    }

    #[test]
    fn clicks_on_the_empty_part_of_the_pill_hit_nothing() {
        // The message area is not a button. A click there must not paste, because paste is
        // the irreversible one of the two actions on offer.
        let state = blocked(false);
        assert_eq!(state.hit_test(8, 8, 96), None);
    }

    #[test]
    fn a_click_through_state_has_no_hit_test_result_anywhere() {
        let state = OverlayState::Recording { since: Instant::now(), locked: false, live: None };
        for (x, y) in [(0, 0), (100, 30), (379, 63)] {
            assert_eq!(state.hit_test(x, y, 96), None);
        }
    }

    #[test]
    fn a_retryable_failure_offers_the_retry_and_a_way_out() {
        // §8.1: "Error, plus retry. Never a dead end (G3)." The retry is the row's reason
        // to exist, and the dismiss is what keeps a state that never times out from
        // becoming a permanent strip across the bottom of the screen.
        let hits: Vec<Hit> = failed(true).hit_targets().into_iter().map(|(h, _)| h).collect();
        assert_eq!(hits, vec![Hit::Retry, Hit::Dismiss]);
    }

    #[test]
    fn an_unretryable_failure_offers_no_button_that_cannot_work() {
        // A Retry that cannot retry teaches the user the recovery path is broken, in the
        // one state whose entire purpose is that a recovery path exists.
        let hits: Vec<Hit> = failed(false).hit_targets().into_iter().map(|(h, _)| h).collect();
        assert_eq!(hits, vec![Hit::Dismiss]);
    }

    #[test]
    fn the_dismiss_stays_put_when_the_retry_disappears() {
        // The two `Failed` shapes differ by one control, and the user sees both — a retry
        // that fails again can land on the unretryable form. If the dismiss shifted, the
        // click aimed at it would land on nothing, or worse, on Retry.
        let with = failed(true).hit_targets();
        let without = failed(false).hit_targets();
        assert_eq!(with.last().unwrap().1, without.last().unwrap().1);
    }

    #[test]
    fn failure_never_dismisses_itself() {
        // It is holding the only remaining copy of a dictation. Hiding on a timer would
        // discard audio the user was just offered the chance to re-submit.
        assert_eq!(failed(true).dwell(), None);
        assert_eq!(failed(false).dwell(), None);
        assert!(failed(true).is_visible());
        assert!(!failed(true).animates());
    }

    #[test]
    fn saved_work_labels_its_destructive_control_as_discard() {
        // Pending audio or text is durable now. Deletion is explicit and worded;
        // a status-only error with nothing saved still uses the close affordance.
        assert!(preview().dismiss_is_a_choice());
        assert!(failed(true).dismiss_is_a_choice());
        assert!(!failed(false).dismiss_is_a_choice());
        assert!(blocked(false).dismiss_is_a_choice());
    }

    #[test]
    fn the_failure_message_column_fits_a_real_provider_error() {
        // Third time a text column is being pinned by arithmetic rather than by eye, and
        // this is the worst of the three: the string comes from a transport or a provider
        // and was not written for a 560 DIP pill. The column must hold the part that
        // carries the meaning — the kind of failure and a short cause — with the two
        // controls placed. ~44 characters at a shade over 7 DIP each.
        //
        // The retryable form is the tighter of the two, because it is the one with a
        // second button in the row.
        let state = failed(true);
        let (w, _) = state.size_dip();
        let controls_left = state.hit_targets().iter().map(|(_, r)| r.left).fold(w, f32::min);
        // Mirrors `render`'s TEXT_LEFT_DIP, duplicated for the same reason the `Blocked`
        // test duplicates it: this asserts the two modules agree, and importing the value
        // would assume it.
        let text_left = 46.0;
        let column = controls_left - text_left;
        assert!(
            column >= 44.0 * 7.2,
            "failure message column is {column:.0} DIP, too narrow for a real error string"
        );
    }

    #[test]
    fn failures_controls_sit_inside_the_pill_and_do_not_overlap() {
        // Same guard as `Blocked`'s, run over both shapes: a control drawn outside the
        // bitmap is invisible and still clickable.
        for state in [failed(true), failed(false)] {
            let (w, h) = state.size_dip();
            let targets = state.hit_targets();
            for (hit, r) in &targets {
                assert!(r.left >= 0.0 && r.right <= w, "{hit:?} escapes the pill horizontally");
                assert!(r.top >= 0.0 && r.bottom <= h, "{hit:?} escapes the pill vertically");
                assert!(r.left < r.right && r.top < r.bottom, "{hit:?} is inside out");
            }
            for pair in targets.windows(2) {
                assert!(pair[0].1.right <= pair[1].1.left, "controls overlap in {state:?}");
            }
        }
    }

    #[test]
    fn clicks_on_a_failures_retry_land_on_it_at_both_scalings() {
        // The DIP-to-pixel conversion, which is what silently breaks on a secondary
        // monitor. Retry is the button that must work: the alternative to it working is
        // the user speaking the whole dictation again.
        let state = failed(true);
        let retry = state.hit_targets()[0].1;
        let cx = ((retry.left + retry.right) / 2.0) as i32;
        let cy = ((retry.top + retry.bottom) / 2.0) as i32;
        assert_eq!(state.hit_test(cx, cy, 96), Some(Hit::Retry));
        assert_eq!(
            state.hit_test((cx as f32 * 1.5) as i32, (cy as f32 * 1.5) as i32, 144),
            Some(Hit::Retry)
        );
    }

    #[test]
    fn a_click_where_the_retry_would_be_does_not_dismiss_an_unretryable_failure() {
        // The two shapes overlap in screen space, and the wrong answer here would throw
        // away a dictation because the user clicked at a remembered position.
        let retry = failed(true).hit_targets()[0].1;
        let cx = ((retry.left + retry.right) / 2.0) as i32;
        let cy = ((retry.top + retry.bottom) / 2.0) as i32;
        assert_eq!(failed(false).hit_test(cx, cy, 96), None);
    }

    #[test]
    fn a_dictation_that_fails_still_has_something_on_screen() {
        // The companion to `the_whole_dictation_is_covered_by_a_visible_state`, for the
        // path that does not succeed. Before this state every failure hid the overlay, so
        // the pill vanished and the user was left to work out from an empty screen whether
        // anything had happened.
        for stage in [failed(true), failed(false)] {
            assert!(stage.is_visible(), "{stage:?} leaves the user with a blank screen");
        }
    }

    #[test]
    fn inserted_does_not_animate() {
        // Nothing on it moves, so the redraw timer must stay off — a static pill spinning
        // the compositor at 33 Hz for no visible change is exactly the kind of idle cost
        // `animates()` exists to prevent.
        assert!(!inserted(true).animates());
    }

    fn recording_live(text: Option<&str>) -> OverlayState {
        OverlayState::Recording {
            since: Instant::now(),
            locked: false,
            live: text.map(Arc::from),
        }
    }

    fn transcribing_live(text: Option<&str>) -> OverlayState {
        OverlayState::Transcribing { since: Instant::now(), live: text.map(Arc::from) }
    }

    #[test]
    fn without_live_text_the_pill_is_todays_pill() {
        let default = (DEFAULT_WIDTH_DIP, DEFAULT_HEIGHT_DIP);
        assert_eq!(recording_live(None).size_dip(), default);
        assert_eq!(transcribing_live(None).size_dip(), default);
        assert!(recording_live(None).live_text_area().is_none());
        assert!(transcribing_live(None).live_text_area().is_none());
    }

    #[test]
    fn live_mode_is_a_fixed_size_from_key_down_even_when_empty() {
        // Empty text must not give a different size from full text, or the first words
        // would resize the pill while the user is looking at it.
        let live = (LIVE_WIDTH_DIP, LIVE_HEIGHT_DIP);
        assert_eq!(recording_live(Some("")).size_dip(), live);
        assert_eq!(recording_live(Some("hello there")).size_dip(), live);
        assert_eq!(transcribing_live(Some("")).size_dip(), live);
        assert_eq!(transcribing_live(Some("hello there")).size_dip(), live);
        // And the Recording -> Transcribing hand-over keeps the size.
        assert_eq!(recording_live(Some("x")).size_dip(), transcribing_live(Some("x")).size_dip());
    }

    #[test]
    fn live_mode_stays_click_through_and_has_no_controls() {
        for s in [recording_live(Some("")), recording_live(Some("hi")), transcribing_live(Some("hi"))] {
            assert!(s.click_through(), "{s:?}");
            assert!(s.hit_targets().is_empty(), "{s:?}");
            assert!(s.animates(), "{s:?}");
            assert_eq!(s.dwell(), None);
            assert!(s.text_area().is_none(), "text_area stays Preview's alone");
        }
    }

    #[test]
    fn only_live_mode_has_a_live_text_area_and_it_fits_the_pill() {
        for s in [recording_live(Some("")), transcribing_live(Some("words"))] {
            let (w, h) = s.size_dip();
            let a = s.live_text_area().expect("live mode has a live text area");
            assert!(a.left >= 0.0 && a.right <= w);
            assert!(a.top >= 0.0 && a.bottom <= h);
            assert!(a.left < a.right && a.top < a.bottom);
            // Clear of the status row's widgets (meter bars reach 13 DIP from centre).
            assert!(a.top >= STATUS_ROW_DIP / 2.0 + 13.0, "overlaps the status row");
            // Room for two lines of 14 DIP text.
            assert!(a.bottom - a.top >= 2.0 * 14.0 * 1.3);
        }
        for s in [OverlayState::Hidden, preview(), blocked(false), failed(true), inserted(false)] {
            assert!(s.live_text_area().is_none(), "{s:?}");
        }
    }

    #[test]
    fn with_live_text_replaces_text_and_keeps_everything_else() {
        let since = Instant::now();
        let s = OverlayState::Recording { since, locked: true, live: Some("old".into()) };
        let next = s.with_live_text("new words".into()).expect("live mode accepts text");
        match next {
            OverlayState::Recording { since: s2, locked, live } => {
                assert_eq!(s2, since, "the elapsed counter must not restart");
                assert!(locked);
                assert_eq!(live.as_deref(), Some("new words"));
            }
            other => panic!("changed variant: {other:?}"),
        }
        let t = OverlayState::Transcribing { since, live: Some("old".into()) };
        match t.with_live_text("later".into()).unwrap() {
            OverlayState::Transcribing { since: s2, live } => {
                assert_eq!(s2, since);
                assert_eq!(live.as_deref(), Some("later"));
            }
            other => panic!("changed variant: {other:?}"),
        }
        // The size does not change with the text.
        assert_eq!(s.size_dip(), s.with_live_text("x".into()).unwrap().size_dip());
    }

    #[test]
    fn with_live_text_ignores_states_that_are_not_in_live_mode() {
        // A late update must not turn a default pill into a live pill (that would resize
        // it with no reposition), nor revive a state that has moved on.
        assert!(recording_live(None).with_live_text("x".into()).is_none());
        assert!(transcribing_live(None).with_live_text("x".into()).is_none());
        for s in [
            OverlayState::Hidden,
            OverlayState::Refining { since: Instant::now() },
            inserted(false),
            blocked(false),
            preview(),
            failed(true),
        ] {
            assert!(s.with_live_text("x".into()).is_none(), "{s:?}");
        }
    }

    #[test]
    fn short_text_is_shown_whole() {
        assert_eq!(tail_for_display("", 150), "");
        assert_eq!(tail_for_display("hello world", 150), "hello world");
        let exact = "a ".repeat(75);
        assert_eq!(exact.chars().count(), 150);
        assert_eq!(tail_for_display(&exact, 150), exact.as_str());
        assert!(matches!(tail_for_display("hello", 150), Cow::Borrowed(_)));
    }

    #[test]
    fn long_text_keeps_the_end_at_a_word_boundary_with_a_leading_ellipsis() {
        let words: Vec<String> = (0..200).map(|i| format!("word{i}")).collect();
        let text = words.join(" ");
        let out = tail_for_display(&text, 150);
        assert!(out.starts_with('…'));
        assert!(out.chars().count() <= 150, "{} chars", out.chars().count());
        assert!(text.ends_with(&out[out.char_indices().nth(1).unwrap().0..]), "must be a true tail");
        // The first word after the ellipsis is a whole word, not a fragment.
        let first = out.strip_prefix('…').unwrap().split(' ').next().unwrap();
        assert!(words.iter().any(|w| w == first), "{first:?} is a fragment");
        assert!(out.ends_with("word199"));
    }

    #[test]
    fn tail_never_splits_a_multibyte_character() {
        // Would panic on a byte-index cut. Mix of 4-byte, 3-byte and 2-byte characters.
        let text = "🙂é漢 ".repeat(100);
        for max in [1, 2, 3, 7, 50, 150] {
            let out = tail_for_display(&text, max);
            assert!(out.chars().count() <= max.max(1) || max == 0, "max {max}");
        }
        let emoji = "🙂".repeat(400);
        let out = tail_for_display(&emoji, 150);
        assert!(out.starts_with('…'));
        assert_eq!(out.chars().count(), 150, "an unbroken run is cut mid-run, not dropped");
    }

    #[test]
    fn tail_of_one_huge_word_is_not_empty() {
        let huge = "x".repeat(500);
        let out = tail_for_display(&huge, 150);
        assert_eq!(out.chars().count(), 150);
        assert!(out.starts_with('…'));
    }

    #[test]
    fn tail_is_idempotent() {
        let text = "the quick brown fox jumps over the lazy dog ".repeat(30);
        let once = tail_for_display(&text, 150).into_owned();
        let twice = tail_for_display(&once, 150).into_owned();
        assert_eq!(once, twice);
    }
}
