//! Audio engine tests.
//!
//! These drive a [`FakeSource`] rather than a real device: Phase 0's exit criteria must
//! not depend on a microphone being present, and cpal must not appear in this path at all.

use std::time::Duration;

use capture_core::audio::engine::FakeSource;
use capture_core::audio::sink::{FailingSink, SinkProbe};
use capture_core::audio::{AudioEngine, DeviceFormat, EngineError, Outcome};

/// A fake device producing a recognisable ramp, at a realistic default format.
fn source() -> FakeSource {
    FakeSource {
        format: DeviceFormat::new(48_000, 2),
        samples: (0..2_048).map(|i| (i % 100) as f32 / 100.0).collect(),
        repeat: true,
    }
}

fn engine() -> AudioEngine {
    AudioEngine::start(Box::new(source()), Duration::from_millis(750))
        .expect("the fake source always opens")
}

/// Give the consumer thread time to move samples. Generous, because CI machines schedule
/// badly; the assertions are on content, not timing.
fn settle() {
    std::thread::sleep(Duration::from_millis(60));
}

#[test]
fn the_stream_opens_before_any_hotkey_is_pressed() {
    // Invariant 2. The engine starting *is* the stream opening; there is no API to open a
    // device on key press, which is how Whispr structurally lost the first syllable.
    let engine = engine();
    settle();
    assert_eq!(engine.format(), DeviceFormat::new(48_000, 2));
    assert!(!engine.is_recording());
}

#[test]
fn a_recording_begins_with_audio_captured_before_the_keypress() {
    // §5.2 and G1's sub-clause: the first syllable is never lost, because the recording
    // starts inside audio that already exists.
    let mut engine = engine();
    settle(); // pre-roll fills

    let probe = SinkProbe::new();
    engine.begin(vec![probe.sink()]).unwrap();
    // Deliberately end almost immediately: with no pre-roll there would be next to
    // nothing here.
    let finished = engine.end(Outcome::Process).unwrap();

    assert!(
        finished.samples > 0,
        "a recording ended immediately after starting must still contain pre-roll audio"
    );
    let log = probe.log();
    assert_eq!(log.begin_calls, 1);
    assert_eq!(log.finish_calls, 1);
    assert_eq!(log.outcome, Some(Outcome::Process));
    assert_eq!(log.format, Some(DeviceFormat::new(48_000, 2)));
    assert_eq!(log.frames.len(), finished.samples);
}

#[test]
fn sinks_receive_the_device_format_not_an_assumed_one() {
    let mut engine = AudioEngine::start(
        Box::new(FakeSource {
            format: DeviceFormat::new(44_100, 1),
            samples: vec![0.5; 512],
            repeat: true,
        }),
        Duration::from_millis(750),
    )
    .unwrap();

    let probe = SinkProbe::new();
    engine.begin(vec![probe.sink()]).unwrap();
    engine.end(Outcome::Process).unwrap();

    assert_eq!(probe.log().format, Some(DeviceFormat::new(44_100, 1)));
}

#[test]
fn a_failing_sink_does_not_cost_the_other_sinks_their_audio() {
    // §5.5's independence requirement, which is what makes G3 hold: the spool must
    // survive the STT session failing, or never having been opened at all.
    let mut engine = engine();
    settle();

    let probe = SinkProbe::new();
    engine.begin(vec![Box::new(FailingSink), probe.sink()]).unwrap();
    settle();
    let finished = engine.end(Outcome::Process).unwrap();

    assert_eq!(finished.errors.len(), 1, "the failing sink reports exactly once");
    assert_eq!(finished.errors[0].sink, "failing");

    let log = probe.log();
    assert!(!log.frames.is_empty(), "the surviving sink kept receiving frames");
    assert_eq!(log.finish_calls, 1, "and was still finished properly");
    assert_eq!(log.outcome, Some(Outcome::Process));
}

#[test]
fn a_discarded_recording_tells_its_sinks_so() {
    let mut engine = engine();
    settle();

    let probe = SinkProbe::new();
    engine.begin(vec![probe.sink()]).unwrap();
    settle();
    let finished = engine.end(Outcome::Discard).unwrap();

    assert_eq!(finished.outcome, Outcome::Discard);
    // Phase 5 hangs spool deletion off exactly this.
    assert_eq!(probe.log().outcome, Some(Outcome::Discard));
}

#[test]
fn frames_arrive_in_order_and_only_while_recording() {
    let mut engine = AudioEngine::start(
        Box::new(FakeSource {
            format: DeviceFormat::new(16_000, 1),
            samples: (0..256).map(|i| i as f32).collect(),
            repeat: true,
        }),
        Duration::from_millis(10),
    )
    .unwrap();
    settle();

    let probe = SinkProbe::new();
    engine.begin(vec![probe.sink()]).unwrap();
    settle();
    engine.end(Outcome::Process).unwrap();

    let during = probe.log().frames.len();
    assert!(during > 0);

    // Nothing more may reach a finished recording's sinks.
    settle();
    assert_eq!(probe.log().frames.len(), during);
}

#[test]
fn begin_and_end_are_rejected_out_of_order() {
    let mut engine = engine();
    assert!(matches!(engine.end(Outcome::Process), Err(EngineError::NotRecording)));

    engine.begin(vec![]).unwrap();
    assert!(matches!(engine.begin(vec![]), Err(EngineError::AlreadyRecording)));

    engine.end(Outcome::Process).unwrap();
}

#[test]
fn each_recording_gets_its_own_sinks() {
    let mut engine = engine();
    settle();

    let first = SinkProbe::new();
    engine.begin(vec![first.sink()]).unwrap();
    settle();
    engine.end(Outcome::Process).unwrap();
    let first_count = first.log().frames.len();

    let second = SinkProbe::new();
    engine.begin(vec![second.sink()]).unwrap();
    settle();
    engine.end(Outcome::Process).unwrap();

    assert_eq!(first.log().frames.len(), first_count, "the first recording is closed");
    assert!(!second.log().frames.is_empty());
}

#[test]
fn shutdown_is_idempotent() {
    let mut engine = engine();
    engine.shutdown();
    engine.shutdown();
}

// ---------------------------------------------------------------------------
// Pause and resume — §7.8, and the performers for the PTT machine's
// CloseAudioStream / OpenAudioStream actions.
// ---------------------------------------------------------------------------

#[test]
fn pausing_closes_the_stream_and_refuses_to_record() {
    let mut engine = engine();
    settle();
    assert!(!engine.is_paused());

    engine.pause().unwrap();
    assert!(engine.is_paused());

    // The PTT machine already refuses the hotkey while paused; the engine refuses
    // independently, so a caller that bypasses the state machine cannot start a
    // recording with no microphone open.
    assert!(matches!(engine.begin(vec![]), Err(EngineError::Paused)));

    engine.resume().unwrap();
    assert!(!engine.is_paused());
    engine.begin(vec![]).unwrap();
    engine.end(Outcome::Process).unwrap();
}

#[test]
fn pausing_mid_recording_discards_it() {
    let mut engine = engine();
    settle();

    let probe = SinkProbe::new();
    engine.begin(vec![probe.sink()]).unwrap();
    settle();
    engine.pause().unwrap();
    settle();

    // Never half-processed: the audio stops mid-utterance, and injecting a truncated
    // sentence is worse than injecting nothing.
    assert_eq!(probe.log().outcome, Some(Outcome::Discard));
    assert!(!engine.is_recording());
}

#[test]
fn resuming_cannot_splice_in_audio_from_before_the_pause() {
    // The privacy point behind §7.8: while paused the user believes nothing is being
    // recorded, so no sample captured before the pause may reach a later dictation.
    //
    // Asserted on content rather than on sample count, because the reopened device starts
    // producing immediately and a count-based assertion would race it.
    #[derive(Debug)]
    struct MarkedSource {
        opens: usize,
    }

    const BEFORE_PAUSE: f32 = 1.0;
    const AFTER_RESUME: f32 = -1.0;

    impl capture_core::audio::CaptureSource for MarkedSource {
        fn open(
            &mut self,
            producer: capture_core::audio::ring::Producer,
        ) -> Result<capture_core::audio::OpenStream, EngineError> {
            self.opens += 1;
            let value = if self.opens == 1 { BEFORE_PAUSE } else { AFTER_RESUME };
            let mut inner = FakeSource {
                format: DeviceFormat::new(16_000, 1),
                samples: vec![value; 512],
                repeat: true,
            };
            capture_core::audio::CaptureSource::open(&mut inner, producer)
        }
    }

    let mut engine =
        AudioEngine::start(Box::new(MarkedSource { opens: 0 }), Duration::from_millis(750))
            .unwrap();
    settle(); // pre-roll fills with BEFORE_PAUSE audio

    engine.pause().unwrap();
    settle();
    engine.resume().unwrap();
    settle();

    let probe = SinkProbe::new();
    engine.begin(vec![probe.sink()]).unwrap();
    settle();
    engine.end(Outcome::Process).unwrap();

    let frames = probe.log().frames;
    assert!(!frames.is_empty(), "the resumed device must actually be capturing");
    assert!(
        frames.iter().all(|s| *s == AFTER_RESUME),
        "audio captured before the pause must have been dropped, not carried across it"
    );
}

#[test]
fn resuming_resizes_the_preroll_when_the_device_changed() {
    // The default input may have been switched while paused. Sizing the pre-roll from the
    // stale format is how it silently ends up too short (§5.2).
    #[derive(Debug)]
    struct SwitchingSource {
        opens: usize,
    }

    impl capture_core::audio::CaptureSource for SwitchingSource {
        fn open(
            &mut self,
            producer: capture_core::audio::ring::Producer,
        ) -> Result<capture_core::audio::OpenStream, EngineError> {
            self.opens += 1;
            let format = if self.opens == 1 {
                DeviceFormat::new(16_000, 1)
            } else {
                DeviceFormat::new(48_000, 2)
            };
            let mut inner = FakeSource { format, samples: vec![0.1; 512], repeat: true };
            capture_core::audio::CaptureSource::open(&mut inner, producer)
        }
    }

    let mut engine =
        AudioEngine::start(Box::new(SwitchingSource { opens: 0 }), Duration::from_millis(750))
            .unwrap();
    assert_eq!(engine.format(), DeviceFormat::new(16_000, 1));

    engine.pause().unwrap();
    engine.resume().unwrap();
    assert_eq!(engine.format(), DeviceFormat::new(48_000, 2));

    settle();
    let probe = SinkProbe::new();
    engine.begin(vec![probe.sink()]).unwrap();
    engine.end(Outcome::Process).unwrap();
    assert_eq!(
        probe.log().format,
        Some(DeviceFormat::new(48_000, 2)),
        "sinks must be told the format the device actually reopened with"
    );
}

#[test]
fn pause_and_resume_are_idempotent() {
    let mut engine = engine();
    engine.pause().unwrap();
    engine.pause().unwrap();
    assert!(engine.is_paused());
    engine.resume().unwrap();
    engine.resume().unwrap();
    assert!(!engine.is_paused());
}

#[test]
fn the_level_meter_reads_zero_while_paused() {
    let mut engine = engine();
    settle();
    assert!(engine.level() > 0.0, "the fake device produces a non-silent signal");

    engine.pause().unwrap();
    settle();
    assert_eq!(engine.level(), 0.0, "a paused microphone must not show input");
}
