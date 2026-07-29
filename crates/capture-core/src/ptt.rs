//! Push-to-talk state machine.
//!
//! Ported from the Whispr prototype's `hotkey.rs`, which is the one file in it worth
//! carrying forward, with three changes:
//!
//! 1. **It is pure.** No mutex, no async, no audio recorder, no `AppHandle`. It takes an
//!    event and a timestamp and returns actions. Whispr's version was correct but its
//!    correctness lived in a `tokio::Mutex`; here it lives in the type and can be tested.
//! 2. **`Cancelled` is a state** (charter invariant 6). Cancelling mid-hold cannot return
//!    to `Idle`, because the key is still physically down and keyboard auto-repeat would
//!    immediately start a fresh recording. `Cancelled` waits for the release.
//! 3. **Pause is an input, not a side channel.** §7.8 makes pause close the audio stream.
//!    Since it can arrive mid-recording it has to be a transition, or it races.
//!
//! ## Escape is a query, not an event
//!
//! §7.8: `Esc` is intercepted *only while the dictate key is physically held*. While
//! locked, the user's hands are free and they are working in the target application —
//! swallowing `Esc` there breaks dismissing a dialog, closing a menu, and leaving vim
//! insert mode, and kills their dictation instead.
//!
//! So the hook asks [`Ptt::consumes_escape`] before deciding whether to swallow the
//! keystroke. Only if that returns true does it swallow and send [`Event::Cancel`].
//! Modelling `Esc` as an ordinary event would leave the hook no way to make that
//! decision, and the requirement would be silently broken with every test still green.

use std::time::Duration;

use crate::time::Millis;

/// A press+release shorter than this is a tap rather than a hold.
pub const TAP_MAX: Duration = Duration::from_millis(250);

/// How long a tap waits for the second tap that locks recording on.
pub const DOUBLE_TAP_WINDOW: Duration = Duration::from_millis(300);

/// Monotonically increasing token identifying one armed tap timer.
///
/// The caller echoes it back in [`Event::TapTimerFired`]. The machine drops the event if
/// the token is stale, which is how a timer armed for a tap that has since been
/// superseded is prevented from finalising a recording that has moved on. Whispr guarded
/// the same race with a counter behind a mutex; making the caller carry the token turns
/// an invisible invariant into a testable one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct Generation(u64);

/// Inputs to the state machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    /// The dictate binding went down. May repeat while held (keyboard auto-repeat).
    KeyDown,
    /// The dictate binding came up.
    KeyUp,
    /// A previously armed tap timer elapsed. Carries the token it was armed with.
    TapTimerFired(Generation),
    /// Explicit cancel: `Esc` while held, the discard affordance on the overlay, or the
    /// modified dictate press while locked (§7.8). Never `Esc` while locked.
    Cancel,
    /// User paused listening. Closes the microphone stream (§7.8).
    Pause,
    /// User resumed listening.
    Resume,
}

/// Side effects the caller must perform. The machine itself performs none.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// Bind the target window identity, mark the buffer start at now-minus-pre-roll, and
    /// begin feeding sinks (§7.3).
    StartCapture,
    /// Stop capturing and run the transform pipeline on what was captured.
    StopAndProcess,
    /// Stop capturing and throw the audio away. Nothing is injected.
    Discard,
    /// Arm a timer for [`DOUBLE_TAP_WINDOW`], to fire [`Event::TapTimerFired`] with this
    /// token.
    ArmTapTimer(Generation),
    /// Recording has latched on: the double-tap completed and the user's hands are free.
    ///
    /// Purely informational — capture is already running, so nothing about the audio
    /// changes. It exists because §8.1's Locked row is a distinct thing to display, and
    /// without this the transition into [`State::Locked`] was invisible outside the state
    /// machine: a consumer could see that recording had started and that it had stopped,
    /// but not that the key no longer had to be held. Found while wiring the Phase 3
    /// overlay, which needed exactly this and could not get it.
    Locked,
    /// Close the microphone stream entirely (pause).
    CloseAudioStream,
    /// Reopen the microphone stream and resume filling the pre-roll buffer.
    OpenAudioStream,
}

/// Observable state. The overlay (§8.1) derives its display from this plus pipeline
/// progress; the machine deliberately emits no display actions of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// Not recording. Microphone open, pre-roll filling.
    Idle,
    /// Recording while the key is held.
    Holding,
    /// Key released after a tap; waiting out the double-tap window.
    PendingLock,
    /// Recording latched on; the user's hands are free.
    Locked,
    /// Cancelled, waiting for the key to come up before accepting a new recording.
    Cancelled,
    /// Listening stopped; microphone closed.
    Paused,
}

/// At most two actions are produced for any one event, so this never allocates.
const MAX_ACTIONS: usize = 2;

/// The actions produced by one [`Ptt::handle`] call, in the order they must run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Actions {
    items: [Option<Action>; MAX_ACTIONS],
    len: usize,
}

impl Actions {
    fn none() -> Self {
        Self::default()
    }

    fn one(a: Action) -> Self {
        Self { items: [Some(a), None], len: 1 }
    }

    fn two(a: Action, b: Action) -> Self {
        Self { items: [Some(a), Some(b)], len: 2 }
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.len
    }

    #[must_use]
    pub fn contains(&self, a: Action) -> bool {
        self.iter().any(|x| x == a)
    }

    pub fn iter(&self) -> impl Iterator<Item = Action> + '_ {
        self.items[..self.len].iter().filter_map(|x| *x)
    }
}

impl IntoIterator for Actions {
    type Item = Action;
    type IntoIter = std::vec::IntoIter<Action>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter().collect::<Vec<_>>().into_iter()
    }
}

/// The push-to-talk state machine.
///
/// Pure and headless: construct it, feed it events with timestamps, perform the actions
/// it returns. It owns no audio device, spawns no task, and takes no lock.
#[derive(Debug, Clone)]
pub struct Ptt {
    state: State,
    /// Set while `Holding`; the timestamp of the press that started it.
    pressed_at: Millis,
    generation: Generation,
}

impl Default for Ptt {
    fn default() -> Self {
        Self::new()
    }
}

impl Ptt {
    #[must_use]
    pub fn new() -> Self {
        Self { state: State::Idle, pressed_at: Millis::ZERO, generation: Generation(0) }
    }

    #[must_use]
    pub fn state(&self) -> State {
        self.state
    }

    /// True while audio is being captured for a dictation.
    #[must_use]
    pub fn is_capturing(&self) -> bool {
        matches!(self.state, State::Holding | State::PendingLock | State::Locked)
    }

    /// Whether the keyboard hook should swallow `Esc` and translate it to
    /// [`Event::Cancel`], rather than passing it through to the focused application.
    ///
    /// True only while the dictate key is physically held (§7.8). In particular this is
    /// **false** in [`State::Locked`], where the user is working in the target app and
    /// needs `Esc` for its normal purpose.
    #[must_use]
    pub fn consumes_escape(&self) -> bool {
        matches!(self.state, State::Holding)
    }

    fn bump(&mut self) -> Generation {
        self.generation = Generation(self.generation.0.wrapping_add(1));
        self.generation
    }

    /// Feed one event. Returns the actions to perform, in order.
    pub fn handle(&mut self, event: Event, now: Millis) -> Actions {
        use Event as E;
        use State as S;

        match (self.state, event) {
            // ---- Pause and resume apply from anywhere ----------------------------
            (S::Paused, E::Resume) => {
                self.state = S::Idle;
                Actions::one(Action::OpenAudioStream)
            }
            (S::Paused, _) => Actions::none(),
            (_, E::Resume) => Actions::none(),
            (s, E::Pause) => {
                let was_capturing = matches!(s, S::Holding | S::PendingLock | S::Locked);
                if matches!(s, S::PendingLock) {
                    self.bump();
                }
                self.state = S::Paused;
                if was_capturing {
                    Actions::two(Action::Discard, Action::CloseAudioStream)
                } else {
                    Actions::one(Action::CloseAudioStream)
                }
            }

            // ---- Idle ------------------------------------------------------------
            (S::Idle, E::KeyDown) => {
                self.state = S::Holding;
                self.pressed_at = now;
                Actions::one(Action::StartCapture)
            }
            (S::Idle, _) => Actions::none(),

            // ---- Holding ---------------------------------------------------------
            // Auto-repeat, or a spurious second press without a release. Ignore.
            (S::Holding, E::KeyDown) => Actions::none(),
            (S::Holding, E::KeyUp) => {
                if now.saturating_since(self.pressed_at) < TAP_MAX {
                    // A tap. Hold the recording open for the double-tap window; if no
                    // second tap arrives, the timer finalises it normally.
                    let generation = self.bump();
                    self.state = S::PendingLock;
                    Actions::one(Action::ArmTapTimer(generation))
                } else {
                    self.state = S::Idle;
                    Actions::one(Action::StopAndProcess)
                }
            }
            (S::Holding, E::Cancel) => {
                // Not Idle: the key is still down, and auto-repeat would otherwise start
                // a new recording immediately.
                self.state = S::Cancelled;
                Actions::one(Action::Discard)
            }
            (S::Holding, _) => Actions::none(),

            // ---- PendingLock -----------------------------------------------------
            (S::PendingLock, E::KeyDown) => {
                // Second tap inside the window: latch recording on. Bumping voids the
                // armed timer so it cannot later finalise this recording.
                self.bump();
                self.state = S::Locked;
                Actions::one(Action::Locked)
            }
            (S::PendingLock, E::TapTimerFired(g)) => {
                if g != self.generation {
                    // Stale timer from a superseded tap.
                    return Actions::none();
                }
                self.bump();
                self.state = S::Idle;
                Actions::one(Action::StopAndProcess)
            }
            (S::PendingLock, E::Cancel) => {
                self.bump();
                self.state = S::Idle;
                Actions::one(Action::Discard)
            }
            (S::PendingLock, _) => Actions::none(),

            // ---- Locked ----------------------------------------------------------
            (S::Locked, E::KeyDown) => {
                self.state = S::Idle;
                Actions::one(Action::StopAndProcess)
            }
            (S::Locked, E::Cancel) => {
                self.state = S::Idle;
                Actions::one(Action::Discard)
            }
            (S::Locked, _) => Actions::none(),

            // ---- Cancelled -------------------------------------------------------
            (S::Cancelled, E::KeyUp) => {
                self.state = S::Idle;
                Actions::none()
            }
            (S::Cancelled, _) => Actions::none(),
        }
    }
}
