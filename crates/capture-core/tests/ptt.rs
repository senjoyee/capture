//! PTT state machine tests.
//!
//! §10.1 names this as one of the two components most worth testing, and requires
//! property tests over random press/release sequences including the timing-dependent
//! double-tap window and the generation-counter race. All of it runs on synthesised
//! `Millis` timelines — no sleeping, no wall clock, no flakiness.

use capture_core::ptt::{Action, Actions, DOUBLE_TAP_WINDOW, Event, Generation, Ptt, State, TAP_MAX};
use capture_core::time::Millis;

fn at(ms: u64) -> Millis {
    Millis(ms)
}

/// The generation carried by the tap timer that `actions` armed.
fn armed_generation(actions: &Actions) -> Generation {
    actions
        .iter()
        .find_map(|a| match a {
            Action::ArmTapTimer(g) => Some(g),
            _ => None,
        })
        .expect("expected a tap timer to be armed")
}

// ---------------------------------------------------------------------------
// Hold
// ---------------------------------------------------------------------------

#[test]
fn a_hold_records_then_processes_on_release() {
    let mut ptt = Ptt::new();

    let a = ptt.handle(Event::KeyDown, at(0));
    assert!(a.contains(Action::StartCapture));
    assert_eq!(ptt.state(), State::Holding);

    let a = ptt.handle(Event::KeyUp, at(2_000));
    assert!(a.contains(Action::StopAndProcess));
    assert_eq!(ptt.state(), State::Idle);
}

#[test]
fn a_release_exactly_at_the_tap_threshold_is_a_hold_not_a_tap() {
    // The boundary is `held < TAP_MAX`, so exactly TAP_MAX must process immediately.
    let mut ptt = Ptt::new();
    ptt.handle(Event::KeyDown, at(0));
    let a = ptt.handle(Event::KeyUp, at(TAP_MAX.as_millis() as u64));
    assert!(a.contains(Action::StopAndProcess));
    assert_eq!(ptt.state(), State::Idle);
}

#[test]
fn keyboard_auto_repeat_while_held_does_not_restart_the_recording() {
    let mut ptt = Ptt::new();
    ptt.handle(Event::KeyDown, at(0));
    for t in 1..20 {
        let a = ptt.handle(Event::KeyDown, at(t * 30));
        assert!(a.is_empty(), "auto-repeat must produce no action");
    }
    assert_eq!(ptt.state(), State::Holding);
}

// ---------------------------------------------------------------------------
// Tap, double-tap, and the generation race
// ---------------------------------------------------------------------------

#[test]
fn a_lone_tap_is_finalised_by_its_timer() {
    let mut ptt = Ptt::new();
    ptt.handle(Event::KeyDown, at(0));

    let a = ptt.handle(Event::KeyUp, at(100));
    let generation = armed_generation(&a);
    assert_eq!(ptt.state(), State::PendingLock);
    assert!(ptt.is_capturing(), "a tap keeps recording until its window closes");

    let a = ptt.handle(Event::TapTimerFired(generation), at(100 + DOUBLE_TAP_WINDOW.as_millis() as u64));
    assert!(a.contains(Action::StopAndProcess));
    assert_eq!(ptt.state(), State::Idle);
}

#[test]
fn a_second_tap_inside_the_window_locks_recording_on() {
    let mut ptt = Ptt::new();
    ptt.handle(Event::KeyDown, at(0));
    let a = ptt.handle(Event::KeyUp, at(100));
    let stale = armed_generation(&a);

    let a = ptt.handle(Event::KeyDown, at(200));
    assert!(
        !a.contains(Action::StartCapture),
        "locking starts no new capture; the first one continues"
    );
    assert!(a.contains(Action::Locked), "the transition into Locked must be observable");
    assert_eq!(ptt.state(), State::Locked);

    // The timer armed by the first tap now fires. If it were honoured it would end a
    // recording the user has just latched on — Whispr's generation counter guards this
    // race, and here the guard is testable.
    let a = ptt.handle(Event::TapTimerFired(stale), at(400));
    assert!(a.is_empty(), "a stale timer must be dropped");
    assert_eq!(ptt.state(), State::Locked);
}

#[test]
fn a_press_while_locked_stops_and_processes() {
    let mut ptt = Ptt::new();
    ptt.handle(Event::KeyDown, at(0));
    ptt.handle(Event::KeyUp, at(100));
    ptt.handle(Event::KeyDown, at(200));
    assert_eq!(ptt.state(), State::Locked);

    let a = ptt.handle(Event::KeyDown, at(9_000));
    assert!(a.contains(Action::StopAndProcess));
    assert_eq!(ptt.state(), State::Idle);
}

#[test]
fn a_timer_from_an_earlier_dictation_cannot_end_a_later_one() {
    let mut ptt = Ptt::new();

    // Dictation one: a tap, finalised normally.
    ptt.handle(Event::KeyDown, at(0));
    let first = armed_generation(&ptt.handle(Event::KeyUp, at(50)));
    ptt.handle(Event::TapTimerFired(first), at(400));
    assert_eq!(ptt.state(), State::Idle);

    // Dictation two: a fresh hold.
    ptt.handle(Event::KeyDown, at(1_000));
    let a = ptt.handle(Event::TapTimerFired(first), at(1_100));
    assert!(a.is_empty());
    assert_eq!(ptt.state(), State::Holding, "the new recording must survive");
}

// ---------------------------------------------------------------------------
// Cancel — G2 and §7.8
// ---------------------------------------------------------------------------

#[test]
fn escape_is_consumed_only_while_the_key_is_held() {
    let mut ptt = Ptt::new();
    assert!(!ptt.consumes_escape(), "idle: Esc belongs to the focused app");

    ptt.handle(Event::KeyDown, at(0));
    assert!(ptt.consumes_escape(), "held: the user's intent is unambiguous");

    // Tap into the pending-lock window: the key is up and the hands are free.
    ptt.handle(Event::KeyUp, at(50));
    assert!(!ptt.consumes_escape());

    ptt.handle(Event::KeyDown, at(100));
    assert_eq!(ptt.state(), State::Locked);
    assert!(
        !ptt.consumes_escape(),
        "locked: the user is working in the target app and needs Esc for dialogs, \
         menus, and leaving vim insert mode. Swallowing it here kills their dictation \
         instead (§7.8)."
    );
}

#[test]
fn cancelling_mid_hold_waits_for_the_key_to_come_up() {
    let mut ptt = Ptt::new();
    ptt.handle(Event::KeyDown, at(0));

    let a = ptt.handle(Event::Cancel, at(500));
    assert!(a.contains(Action::Discard));
    assert!(!a.contains(Action::StopAndProcess), "a cancelled dictation never processes");
    assert_eq!(ptt.state(), State::Cancelled);

    // This is why Cancelled exists rather than returning to Idle: the key is still down,
    // so auto-repeat keeps arriving, and Idle would start a fresh recording on the next
    // one.
    for t in 1..10 {
        let a = ptt.handle(Event::KeyDown, at(500 + t * 30));
        assert!(a.is_empty(), "no new capture may start while the key is still down");
    }
    assert_eq!(ptt.state(), State::Cancelled);

    ptt.handle(Event::KeyUp, at(1_000));
    assert_eq!(ptt.state(), State::Idle);

    let a = ptt.handle(Event::KeyDown, at(1_100));
    assert!(a.contains(Action::StartCapture), "a fresh press after release records again");
}

#[test]
fn cancel_while_locked_discards_without_processing() {
    let mut ptt = Ptt::new();
    ptt.handle(Event::KeyDown, at(0));
    ptt.handle(Event::KeyUp, at(50));
    ptt.handle(Event::KeyDown, at(100));
    assert_eq!(ptt.state(), State::Locked);

    let a = ptt.handle(Event::Cancel, at(3_000));
    assert!(a.contains(Action::Discard));
    assert!(!a.contains(Action::StopAndProcess));
    assert_eq!(ptt.state(), State::Idle);
}

#[test]
fn cancel_during_the_double_tap_window_voids_its_timer() {
    let mut ptt = Ptt::new();
    ptt.handle(Event::KeyDown, at(0));
    let stale = armed_generation(&ptt.handle(Event::KeyUp, at(50)));

    let a = ptt.handle(Event::Cancel, at(100));
    assert!(a.contains(Action::Discard));
    assert_eq!(ptt.state(), State::Idle);

    let a = ptt.handle(Event::TapTimerFired(stale), at(400));
    assert!(a.is_empty(), "the cancelled recording must not be resurrected by its timer");
}

// ---------------------------------------------------------------------------
// Pause — §7.8
// ---------------------------------------------------------------------------

#[test]
fn pausing_mid_recording_discards_and_closes_the_stream() {
    let mut ptt = Ptt::new();
    ptt.handle(Event::KeyDown, at(0));

    let a = ptt.handle(Event::Pause, at(500));
    assert!(a.contains(Action::Discard));
    assert!(a.contains(Action::CloseAudioStream));
    assert!(!a.contains(Action::StopAndProcess));
    assert_eq!(ptt.state(), State::Paused);
}

#[test]
fn a_paused_engine_ignores_the_hotkey_until_resumed() {
    let mut ptt = Ptt::new();
    ptt.handle(Event::Pause, at(0));
    assert_eq!(ptt.state(), State::Paused);

    for t in 1..5 {
        let a = ptt.handle(Event::KeyDown, at(t * 100));
        assert!(a.is_empty(), "there is no microphone open to record from");
        assert_eq!(ptt.state(), State::Paused);
    }

    let a = ptt.handle(Event::Resume, at(1_000));
    assert!(a.contains(Action::OpenAudioStream));
    assert_eq!(ptt.state(), State::Idle);
}

#[test]
fn pausing_while_idle_closes_the_stream_without_discarding() {
    let mut ptt = Ptt::new();
    let a = ptt.handle(Event::Pause, at(0));
    assert!(a.contains(Action::CloseAudioStream));
    assert!(!a.contains(Action::Discard), "there was nothing being recorded");
}

// ---------------------------------------------------------------------------
// Properties over random event sequences
// ---------------------------------------------------------------------------

/// xorshift64*, so the sequences are random but the failures are reproducible.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

/// Drive random event sequences and assert the machine's central invariant: capture
/// starts and ends strictly alternate.
///
/// This is the property that matters. A second `StartCapture` without an intervening end
/// means a recording was silently abandoned with its sinks still attached; an end without
/// a start means the caller is asked to process or discard audio that was never captured.
#[test]
fn capture_start_and_end_always_alternate() {
    for seed in 1..200u64 {
        let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15));
        let mut ptt = Ptt::new();
        let mut capturing = false;
        let mut now = 0u64;
        // The most recently armed generation, which is what a realistic caller echoes
        // back; occasionally we send a stale one instead.
        let mut latest: Option<Generation> = None;

        for step in 0..500 {
            now += rng.below(700);
            let event = match rng.below(10) {
                0..=3 => Event::KeyDown,
                4..=6 => Event::KeyUp,
                7 => match latest {
                    Some(g) if rng.below(4) > 0 => Event::TapTimerFired(g),
                    // A deliberately fabricated stale timer: the race Whispr's generation
                    // counter exists for.
                    _ => Event::TapTimerFired(Generation::default()),
                },
                8 => Event::Cancel,
                _ => {
                    if rng.below(2) == 0 {
                        Event::Pause
                    } else {
                        Event::Resume
                    }
                }
            };

            let actions = ptt.handle(event, at(now));
            for action in actions.iter() {
                match action {
                    Action::StartCapture => {
                        assert!(
                            !capturing,
                            "seed {seed} step {step}: started a capture while one was \
                             already running"
                        );
                        capturing = true;
                    }
                    Action::StopAndProcess | Action::Discard => {
                        assert!(
                            capturing,
                            "seed {seed} step {step}: ended a capture that never started"
                        );
                        capturing = false;
                    }
                    Action::Locked => {
                        // Latching is a change of how the recording is held open, never a
                        // way to start one. If this ever fires outside a capture, the
                        // overlay would show a locked recording that is not recording.
                        assert!(
                            capturing,
                            "seed {seed} step {step}: latched a recording that was not \
                             running"
                        );
                    }
                    Action::ArmTapTimer(g) => latest = Some(g),
                    Action::CloseAudioStream | Action::OpenAudioStream => {}
                }
            }

            // The state's own view must agree with the actions it emitted.
            assert_eq!(
                ptt.is_capturing(),
                capturing,
                "seed {seed} step {step}: state {:?} disagrees with emitted actions",
                ptt.state()
            );

            // §7.8, checked on every single step rather than once.
            assert_eq!(
                ptt.consumes_escape(),
                ptt.state() == State::Holding,
                "seed {seed} step {step}: Esc must be consumed in Holding and nowhere else"
            );
        }
    }
}

#[test]
fn a_paused_machine_never_leaves_a_capture_running() {
    let mut rng = Rng(0xDEAD_BEEF);
    let mut ptt = Ptt::new();
    let mut now = 0u64;

    for _ in 0..20_000 {
        now += rng.below(500);
        let event = match rng.below(6) {
            0 => Event::KeyDown,
            1 => Event::KeyUp,
            2 => Event::Cancel,
            3 => Event::Pause,
            4 => Event::Resume,
            _ => Event::TapTimerFired(Generation::default()),
        };
        ptt.handle(event, at(now));

        if ptt.state() == State::Paused {
            assert!(!ptt.is_capturing(), "pause must never leave audio being captured");
        }
    }
}

#[test]
fn a_long_simulated_timeline_costs_no_wall_clock() {
    // The reason the machine takes Millis rather than Instant: ten simulated minutes of
    // transitions, with no sleeping at all.
    let start = std::time::Instant::now();
    let mut ptt = Ptt::new();
    let mut now = 0u64;
    for i in 0..10_000 {
        now += 60; // 10,000 * 60 ms = 10 simulated minutes
        ptt.handle(if i % 2 == 0 { Event::KeyDown } else { Event::KeyUp }, at(now));
    }
    assert!(
        start.elapsed() < std::time::Duration::from_millis(100),
        "simulated time must not cost real time"
    );
}
