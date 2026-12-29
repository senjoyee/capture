//! Audio engine tests.
//!
//! These drive a [`FakeSource`] rather than a real device: Phase 0's exit criteria must
//! not depend on a microphone being present, and cpal must not appear in this path at all.

use std::time::Duration;

use capture_core::audio::engine::FakeSource;
use capture_core::audio::sink::{FailingSink, SinkProbe};
use capture_core::audio::{
    AudioEngine, DeviceFormat, EngineError, MonoAudio, Outcome, TARGET_RATE,
};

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
    assert_eq!(engine.format(), Some(DeviceFormat::new(48_000, 2)));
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
// MonoAudio — resampling on the consumer thread, during the recording.
// ---------------------------------------------------------------------------

#[test]
fn audio_arrives_already_at_16_khz_mono() {
    // The point of the sink. Phase 1 kept 48 kHz 4-channel samples and converted the lot
    // after key release, inside G1's budget; this converts each batch as it arrives.
    let mut engine = AudioEngine::start(
        Box::new(FakeSource {
            format: DeviceFormat::new(48_000, 4),
            samples: vec![0.25; 4_096],
            repeat: true,
        }),
        Duration::from_millis(750),
    )
    .unwrap();
    settle();

    let audio = MonoAudio::new();
    engine.begin(vec![audio.sink()]).unwrap();
    settle();
    let finished = engine.end(Outcome::Process).unwrap();

    let mono = audio.take();
    assert!(!mono.is_empty(), "the sink must have accumulated audio");
    assert_eq!(MonoAudio::format(), DeviceFormat::new(TARGET_RATE, 1));

    // 48 kHz across 4 channels is 192,000 samples per second in; 16,000 out. The ratio is
    // the evidence that both the downmix and the rate conversion actually happened —
    // either one alone would give 4x or 3x, not 12x.
    let ratio = finished.samples as f64 / mono.len() as f64;
    assert!((ratio - 12.0).abs() < 0.5, "expected ~12x reduction, got {ratio:.2}x");

    // The ratio only means anything if nothing was thrown away on the way in.
    assert_eq!(finished.dropped, 0, "the consumer thread fell behind the fake device");

    // Constant input, so after the filter's start-up transient the output is that constant.
    assert!(
        mono[mono.len() / 2..].iter().all(|s| (s - 0.25).abs() < 0.01),
        "a constant input must survive at its own level"
    );
}

#[test]
fn resampling_happens_during_the_recording_not_after_it() {
    // The latency claim, asserted rather than assumed: samples are already converted and
    // waiting before `end` is ever called. If conversion were deferred to `take`, the
    // buffer would still be empty here.
    let mut engine = engine();
    settle();

    let audio = MonoAudio::new();
    engine.begin(vec![audio.sink()]).unwrap();
    settle();

    assert!(!audio.is_empty(), "16 kHz samples must be accumulating while the key is still held");

    engine.end(Outcome::Process).unwrap();
}

#[test]
fn a_discarded_recording_leaves_no_audio_behind() {
    // G4: a cancelled dictation is not left sitting in memory until the next one
    // overwrites it.
    let mut engine = engine();
    settle();

    let audio = MonoAudio::new();
    engine.begin(vec![audio.sink()]).unwrap();
    settle();
    assert!(!audio.is_empty());

    engine.end(Outcome::Discard).unwrap();
    assert!(audio.is_empty(), "Esc must clear the buffer, not merely skip injection");
}

#[test]
fn the_sink_follows_a_device_change_across_pause_and_resume() {
    // The resampler is built from the format `begin` reports, never cached from the last
    // recording — the default input may have been switched while paused.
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
            // 16 kHz mono first (a passthrough), then 48 kHz stereo (6:1).
            let format = if self.opens == 1 {
                DeviceFormat::new(16_000, 1)
            } else {
                DeviceFormat::new(48_000, 2)
            };
            let mut inner = FakeSource { format, samples: vec![0.3; 4_096], repeat: true };
            capture_core::audio::CaptureSource::open(&mut inner, producer)
        }
    }

    let mut engine =
        AudioEngine::start(Box::new(SwitchingSource { opens: 0 }), Duration::from_millis(750))
            .unwrap();
    engine.pause().unwrap();
    engine.resume().unwrap();
    settle();

    let audio = MonoAudio::new();
    engine.begin(vec![audio.sink()]).unwrap();
    settle();
    let finished = engine.end(Outcome::Process).unwrap();
    let mono = audio.take();

    let ratio = finished.samples as f64 / mono.len() as f64;
    assert!(
        (ratio - 6.0).abs() < 0.5,
        "the sink must resample for the reopened device (6x), not the original (1x); got {ratio:.2}x"
    );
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
    assert_eq!(engine.format(), Some(DeviceFormat::new(16_000, 1)));

    engine.pause().unwrap();
    engine.resume().unwrap();
    assert_eq!(engine.format(), Some(DeviceFormat::new(48_000, 2)));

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

/// A source whose first `fail_first` opens fail, then delegates to a fake.
#[derive(Debug)]
struct FlakySource {
    fail_first: usize,
    opens: usize,
}

impl capture_core::audio::CaptureSource for FlakySource {
    fn open(
        &mut self,
        producer: capture_core::audio::ring::Producer,
    ) -> Result<capture_core::audio::OpenStream, EngineError> {
        self.opens += 1;
        if self.opens <= self.fail_first {
            return Err(EngineError::DeviceOpen("no default input device".into()));
        }
        let mut inner = FakeSource {
            format: DeviceFormat::new(48_000, 2),
            samples: vec![0.3; 4_096],
            repeat: true,
        };
        capture_core::audio::CaptureSource::open(&mut inner, producer)
    }
}

#[test]
fn start_without_a_microphone_succeeds_and_begin_says_why() {
    let mut engine = AudioEngine::start(
        Box::new(FlakySource { fail_first: 1, opens: 0 }),
        Duration::from_millis(750),
    )
    .unwrap();
    assert_eq!(engine.format(), None);
    assert!(!engine.is_available());
    assert!(!engine.is_paused());
    assert!(matches!(engine.begin(vec![]), Err(EngineError::NoMicrophone(_))));
}

#[test]
fn resume_recovers_an_unavailable_engine_and_a_failed_resume_keeps_it_usable() {
    let mut engine = AudioEngine::start(
        Box::new(FlakySource { fail_first: 2, opens: 0 }),
        Duration::from_millis(750),
    )
    .unwrap();
    assert!(matches!(engine.resume(), Err(EngineError::DeviceOpen(_))));
    assert!(!engine.is_available());
    engine.resume().unwrap();
    assert!(engine.is_available());
    assert_eq!(engine.format(), Some(DeviceFormat::new(48_000, 2)));
    assert_eq!(engine.device_name(), Some("fake"));
    engine.begin(vec![]).unwrap();
    engine.end(Outcome::Discard).unwrap();
}

#[test]
fn pause_from_unavailable_stops_retries_and_begin_reports_paused() {
    let mut engine = AudioEngine::start(
        Box::new(FlakySource { fail_first: 1, opens: 0 }),
        Duration::from_millis(750),
    )
    .unwrap();
    engine.pause().unwrap();
    assert!(engine.is_paused());
    assert!(matches!(engine.begin(vec![]), Err(EngineError::Paused)));
}

// ---------------------------------------------------------------------------
// Mic-follow: the engine heals its own microphone (MIC-FOLLOW-PLAN step 5).
//
// These use a test-local source that delivers audio in real time (so a take's "expected
// samples" figure is honest), keeps every open's fault mailbox so a test can play the
// part of cpal's error callback, and can be told to fail, go quiet, or change format.
// ---------------------------------------------------------------------------

mod mic_follow {
    use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};
    use std::thread::JoinHandle;
    use std::time::{Duration, Instant, SystemTime};

    use capture_core::Millis;
    use capture_core::audio::ring::Producer;
    use capture_core::audio::sink::SinkProbe;
    use capture_core::audio::{
        AudioEngine, CaptureSource, DeviceFormat, EngineError, FaultKind, HealthPolicy, MicEvent,
        OpenStream, Outcome, ReopenReason, StreamFault, StreamHandle, TakeVerdict, TakeWarning,
    };

    const MONO: DeviceFormat = DeviceFormat { sample_rate: 16_000, channels: 1 };

    /// The test's remote control for the source. Everything is an atomic or a short lock.
    #[derive(Debug)]
    struct Ctl {
        opens: AtomicUsize,
        /// While true, `open()` fails.
        fail: AtomicBool,
        /// While false, the open stream delivers nothing (a stalled stream).
        feeding: AtomicBool,
        /// Amplitude (f32 bits) the *next* open will deliver. Fixed per open.
        amp: AtomicU32,
        /// Format the next open will report.
        format: Mutex<DeviceFormat>,
        /// Every successful open's fault mailbox, oldest first.
        faults: Mutex<Vec<StreamFault>>,
        /// Amplitude (f32 bits) every open stream switches to at once, or `NO_LIVE`.
        /// Lets a test play a noise-gated microphone: sound, silence, sound.
        live_amp: AtomicU32,
        /// The text of the error `open()` fails with.
        fail_msg: Mutex<String>,
        /// While true, closing a stream hangs (a device that will not close).
        block_drop: AtomicBool,
    }

    /// Not a real amplitude: the bits of a NaN, meaning "no live override".
    const NO_LIVE: u32 = u32::MAX;

    impl Ctl {
        fn new(format: DeviceFormat, amp: f32) -> Arc<Self> {
            Arc::new(Self {
                opens: AtomicUsize::new(0),
                fail: AtomicBool::new(false),
                feeding: AtomicBool::new(true),
                amp: AtomicU32::new(amp.to_bits()),
                format: Mutex::new(format),
                faults: Mutex::new(Vec::new()),
                live_amp: AtomicU32::new(NO_LIVE),
                fail_msg: Mutex::new("no microphone".into()),
                block_drop: AtomicBool::new(false),
            })
        }

        /// Change what every open stream delivers, right now.
        fn set_live(&self, amp: f32) {
            self.live_amp.store(amp.to_bits(), Ordering::SeqCst);
        }

        fn set_fail_msg(&self, msg: &str) {
            *self.fail_msg.lock().unwrap() = msg.to_string();
        }

        fn set_block_drop(&self, block: bool) {
            self.block_drop.store(block, Ordering::SeqCst);
        }

        fn opens(&self) -> usize {
            self.opens.load(Ordering::SeqCst)
        }

        fn set_fail(&self, fail: bool) {
            self.fail.store(fail, Ordering::SeqCst);
        }

        fn set_feeding(&self, feeding: bool) {
            self.feeding.store(feeding, Ordering::SeqCst);
        }

        fn set_next(&self, format: DeviceFormat, amp: f32) {
            *self.format.lock().unwrap() = format;
            self.amp.store(amp.to_bits(), Ordering::SeqCst);
        }

        /// Play cpal's error callback on the most recently opened stream.
        fn fault(&self, kind: FaultKind) {
            self.faults.lock().unwrap().last().expect("a stream is open").report(kind);
        }
    }

    #[derive(Debug)]
    struct Paced(Arc<Ctl>);

    #[derive(Debug)]
    struct PacedHandle {
        ctl: Arc<Ctl>,
        stop: Arc<AtomicBool>,
        thread: Option<JoinHandle<()>>,
    }

    impl StreamHandle for PacedHandle {}

    impl Drop for PacedHandle {
        fn drop(&mut self) {
            while self.ctl.block_drop.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(5));
            }
            self.stop.store(true, Ordering::Relaxed);
            if let Some(t) = self.thread.take() {
                let _ = t.join();
            }
        }
    }

    impl CaptureSource for Paced {
        fn open(&mut self, mut producer: Producer) -> Result<OpenStream, EngineError> {
            let ctl = Arc::clone(&self.0);
            ctl.opens.fetch_add(1, Ordering::SeqCst);
            if ctl.fail.load(Ordering::SeqCst) {
                return Err(EngineError::DeviceOpen(ctl.fail_msg.lock().unwrap().clone()));
            }
            let format = *ctl.format.lock().unwrap();
            let amp = f32::from_bits(ctl.amp.load(Ordering::SeqCst));
            let stop = Arc::new(AtomicBool::new(false));
            let thread_stop = Arc::clone(&stop);
            let thread_ctl = Arc::clone(&ctl);
            let thread = std::thread::Builder::new()
                .name("paced-test-device".into())
                .spawn(move || {
                    let per_second = format.samples_per_second() as f64;
                    let channels = u64::from(format.channels.max(1));
                    let mut chunk = vec![amp; 512];
                    let mut current = amp.to_bits();
                    let started = Instant::now();
                    let mut delivered = 0u64;
                    while !thread_stop.load(Ordering::Relaxed) {
                        let live = thread_ctl.live_amp.load(Ordering::SeqCst);
                        let wanted = if live == NO_LIVE { amp.to_bits() } else { live };
                        if wanted != current {
                            current = wanted;
                            chunk.fill(f32::from_bits(wanted));
                        }
                        let due = (started.elapsed().as_secs_f64() * per_second) as u64;
                        if thread_ctl.feeding.load(Ordering::Relaxed) {
                            while due > delivered {
                                let mut n = (due - delivered).min(chunk.len() as u64);
                                n -= n % channels;
                                if n == 0 {
                                    break;
                                }
                                delivered += producer.push(&chunk[..n as usize]) as u64;
                            }
                        } else {
                            // Time passes with nothing delivered, and no burst afterwards.
                            delivered = due;
                        }
                        std::thread::sleep(Duration::from_millis(2));
                    }
                })
                .map_err(|e| EngineError::DeviceOpen(e.to_string()))?;

            let fault = StreamFault::new();
            ctl.faults.lock().unwrap().push(fault.clone());
            Ok(OpenStream {
                format,
                handle: Box::new(PacedHandle { ctl, stop, thread: Some(thread) }),
                fault,
                device: Some("paced".into()),
            })
        }
    }

    /// Short thresholds so tests run fast. Idle-silence reopening is pushed out of reach
    /// so only the tests about it can trigger it.
    fn fast_policy() -> HealthPolicy {
        HealthPolicy {
            stall_after: Duration::from_millis(250),
            idle_silence_reopen: Duration::from_secs(600),
            min_reopen_interval: Duration::ZERO,
            take_notice_after: Duration::from_millis(300),
            ..HealthPolicy::default()
        }
    }

    fn engine(ctl: &Arc<Ctl>, policy: HealthPolicy) -> AudioEngine {
        AudioEngine::start_with(Box::new(Paced(Arc::clone(ctl))), Duration::from_millis(750), policy)
            .expect("the consumer thread always spawns")
    }

    fn wait_until(what: &str, mut ready: impl FnMut() -> bool) {
        let end = Instant::now() + Duration::from_secs(3);
        while Instant::now() < end {
            if ready() {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("timed out waiting for {what}");
    }

    fn nap(ms: u64) {
        std::thread::sleep(Duration::from_millis(ms));
    }

    #[test]
    fn an_idle_fault_reopens_and_the_format_and_preroll_follow_the_new_device() {
        let ctl = Ctl::new(MONO, 1.0);
        let mut engine = engine(&ctl, fast_policy());
        wait_until("sound", || engine.level() > 0.0);
        assert_eq!(engine.format(), Some(MONO));

        // The next device is different in both format and content.
        let new_format = DeviceFormat::new(48_000, 2);
        ctl.set_next(new_format, -1.0);
        ctl.fault(FaultKind::DeviceLost);

        let Some(MicEvent::Reopened { reason, format, device, .. }) = engine.maintain() else {
            panic!("an idle fault must reopen the microphone");
        };
        assert_eq!(reason, ReopenReason::DeviceLost);
        assert_eq!(format, new_format);
        assert_eq!(device.as_deref(), Some("paced"));
        assert_eq!(engine.format(), Some(new_format));
        assert_eq!(ctl.opens(), 2);

        nap(150);
        let probe = SinkProbe::new();
        engine.begin(vec![probe.sink()]).unwrap();
        engine.end(Outcome::Process).unwrap();

        let log = probe.log();
        assert_eq!(log.format, Some(new_format), "sinks get the new device's format");
        assert!(!log.frames.is_empty(), "the new device must be capturing");
        assert!(
            log.frames.iter().all(|s| *s == -1.0),
            "the pre-roll after a reopen holds only new-device audio"
        );
    }

    #[test]
    fn a_fault_while_paused_never_opens_the_device() {
        let ctl = Ctl::new(MONO, 0.3);
        let mut engine = engine(&ctl, fast_policy());
        wait_until("sound", || engine.level() > 0.0);
        assert_eq!(engine.maintain(), None);

        ctl.fault(FaultKind::DeviceLost);
        engine.pause().unwrap();

        // A long time later, with the wall clock having jumped as if the machine slept.
        let later = SystemTime::now() + Duration::from_secs(600);
        assert_eq!(engine.maintain_at(Millis(60_000), later), None);
        assert_eq!(engine.maintain(), None);
        assert!(engine.is_paused());
        assert_eq!(ctl.opens(), 1, "privacy: a paused microphone is never reopened by itself");

        engine.resume().unwrap();
        assert_eq!(ctl.opens(), 2, "only the user's Resume opens it");
    }

    #[test]
    fn a_fault_mid_take_waits_for_the_end_and_is_reported_on_the_take() {
        let ctl = Ctl::new(MONO, 0.3);
        let mut engine = engine(&ctl, fast_policy());
        wait_until("sound", || engine.level() > 0.0);

        engine.begin(vec![]).unwrap();
        ctl.fault(FaultKind::StreamInvalidated);
        for _ in 0..8 {
            assert_eq!(engine.maintain(), None, "never reopen while recording");
            nap(50);
        }
        assert_eq!(ctl.opens(), 1);

        let finished = engine.end(Outcome::Process).unwrap();
        assert_eq!(finished.fault, Some(FaultKind::StreamInvalidated));
        assert_eq!(finished.verdict, TakeVerdict::Ok);

        assert!(matches!(
            engine.maintain(),
            Some(MicEvent::Reopened { reason: ReopenReason::StreamError, .. })
        ));
        assert_eq!(ctl.opens(), 2);

        // The next take is on a fresh stream and carries no fault.
        nap(100);
        engine.begin(vec![]).unwrap();
        let next = engine.end(Outcome::Discard).unwrap();
        assert_eq!(next.fault, None);
    }

    #[test]
    fn a_stalled_stream_zeroes_the_meter_and_is_reopened() {
        let ctl = Ctl::new(MONO, 0.3);
        let mut engine = engine(&ctl, fast_policy());
        wait_until("sound", || engine.level() > 0.0);

        ctl.set_feeding(false);
        wait_until("the meter to drop", || engine.level() == 0.0);

        // The replacement device works.
        ctl.set_feeding(true);
        assert!(matches!(
            engine.maintain(),
            Some(MicEvent::Reopened { reason: ReopenReason::Stalled, .. })
        ));
        assert_eq!(engine.health().stalls, 1);
        wait_until("sound on the new stream", || engine.level() > 0.0);
    }

    #[test]
    fn an_all_zero_take_warns_no_sound_exactly_once_and_is_judged_silent() {
        let ctl = Ctl::new(MONO, 0.0);
        let mut engine = engine(&ctl, fast_policy());
        nap(100);

        engine.begin(vec![]).unwrap();
        let mut notices = 0;
        let end = Instant::now() + Duration::from_millis(900);
        while Instant::now() < end {
            match engine.maintain() {
                None => {}
                Some(MicEvent::DuringTake(TakeWarning::NoSound)) => notices += 1,
                Some(other) => panic!("unexpected event {other:?}"),
            }
            nap(20);
        }
        assert_eq!(notices, 1, "the warning is latched once per take");

        let finished = engine.end(Outcome::Process).unwrap();
        assert_eq!(finished.verdict, TakeVerdict::Silent);
        assert_eq!(engine.health().silent_takes, 1);
    }

    #[test]
    fn a_very_quiet_room_is_not_silence() {
        // 1e-4 is about -80 dBFS: a quiet room, well above the exact-silence threshold.
        let ctl = Ctl::new(MONO, 1e-4);
        let mut engine = engine(&ctl, fast_policy());
        nap(100);

        engine.begin(vec![]).unwrap();
        let end = Instant::now() + Duration::from_millis(700);
        while Instant::now() < end {
            assert_eq!(engine.maintain(), None, "no warning for a quiet room");
            nap(20);
        }
        let finished = engine.end(Outcome::Process).unwrap();
        assert_eq!(finished.verdict, TakeVerdict::Ok);
        assert_eq!(engine.health().silent_takes, 0);
    }

    #[test]
    fn a_source_that_stops_mid_take_gives_a_starved_take() {
        let ctl = Ctl::new(MONO, 0.3);
        let mut engine = engine(&ctl, fast_policy());
        wait_until("sound", || engine.level() > 0.0);

        engine.begin(vec![]).unwrap();
        nap(150);
        ctl.set_feeding(false);

        let mut stopped = false;
        let end = Instant::now() + Duration::from_secs(3);
        while Instant::now() < end && !stopped {
            if let Some(event) = engine.maintain() {
                assert_eq!(event, MicEvent::DuringTake(TakeWarning::Stopped));
                stopped = true;
            }
            nap(20);
        }
        assert!(stopped, "the pill must be told the mic stopped");
        assert_eq!(engine.maintain(), None, "and only once");

        nap(300);
        let finished = engine.end(Outcome::Process).unwrap();
        assert_eq!(finished.verdict, TakeVerdict::Starved);
        assert_eq!(engine.health().starved_takes, 1);
    }

    #[test]
    fn a_source_that_always_fails_starts_unavailable_and_heals_when_it_can() {
        let ctl = Ctl::new(MONO, 0.3);
        ctl.set_fail(true);
        let mut engine = engine(&ctl, fast_policy());
        let now = SystemTime::now();

        assert!(!engine.is_available());
        assert!(!engine.is_paused());
        assert_eq!(engine.format(), None);
        assert!(matches!(engine.begin(vec![]), Err(EngineError::NoMicrophone(_))));
        assert_eq!(ctl.opens(), 1);

        // Retries follow the cadence (1 s while young): an attempt, then quiet, then another.
        assert_eq!(engine.maintain_at(Millis(1_500), now), None);
        assert_eq!(ctl.opens(), 2);
        assert_eq!(engine.maintain_at(Millis(1_600), now), None);
        assert_eq!(ctl.opens(), 2, "too soon after the last attempt");
        assert_eq!(engine.maintain_at(Millis(2_600), now), None);
        assert_eq!(ctl.opens(), 3);

        // The microphone appears.
        ctl.set_fail(false);
        assert_eq!(engine.maintain_at(Millis(3_000), now), None, "still inside the cadence");
        let Some(MicEvent::Restored { format, device, .. }) = engine.maintain_at(Millis(3_700), now)
        else {
            panic!("the next retry must restore the microphone");
        };
        assert_eq!(format, MONO);
        assert_eq!(device.as_deref(), Some("paced"));
        assert!(engine.is_available());
        assert_eq!(engine.format(), Some(MONO));

        wait_until("sound", || engine.level() > 0.0);
        engine.begin(vec![]).unwrap();
        engine.end(Outcome::Discard).unwrap();
    }

    fn silence_policy() -> HealthPolicy {
        HealthPolicy { idle_silence_reopen: Duration::from_millis(200), ..fast_policy() }
    }

    #[test]
    fn a_noise_gated_microphone_is_never_reopened_for_silence() {
        // Sound, then exact zeros between words, over and over: what Krisp and NVIDIA
        // Broadcast send. Each gap is far longer than the idle-silence threshold.
        let ctl = Ctl::new(MONO, 0.3);
        let mut engine = engine(&ctl, silence_policy());
        wait_until("sound", || engine.level() > 0.0);

        for _ in 0..3 {
            ctl.set_live(0.0);
            let end = Instant::now() + Duration::from_millis(600);
            while Instant::now() < end {
                assert_eq!(engine.maintain(), None, "a gated mic must not be reopened");
                nap(20);
            }
            ctl.set_live(0.3);
            nap(60);
            assert_eq!(engine.maintain(), None);
        }
        assert_eq!(ctl.opens(), 1, "the pre-roll must never be thrown away for a gated mic");
    }

    #[test]
    fn a_stream_that_is_silent_from_open_is_reopened_exactly_once() {
        let ctl = Ctl::new(MONO, 0.0);
        let mut engine = engine(&ctl, silence_policy());

        let mut reopens = 0;
        let end = Instant::now() + Duration::from_millis(1_500);
        while Instant::now() < end {
            match engine.maintain() {
                None => {}
                Some(MicEvent::Reopened { reason: ReopenReason::SilentStream, .. }) => reopens += 1,
                Some(other) => panic!("unexpected event {other:?}"),
            }
            nap(20);
        }
        assert_eq!(reopens, 1, "one reopen per silent episode, not a loop");
        assert_eq!(ctl.opens(), 2);

        // Sound finally arrives on the second stream: that is reported once.
        ctl.set_live(0.3);
        let mut returned = false;
        wait_until("SoundReturned", || {
            if let Some(event) = engine.maintain() {
                assert_eq!(event, MicEvent::SoundReturned);
                returned = true;
            }
            returned
        });
    }

    #[test]
    fn the_no_sound_notice_clears_when_sound_starts_mid_take() {
        let ctl = Ctl::new(MONO, 0.0);
        let mut engine = engine(&ctl, fast_policy());
        nap(100);
        engine.begin(vec![]).unwrap();

        wait_until("the no-sound notice", || {
            match engine.maintain() {
                None => false,
                Some(MicEvent::DuringTake(TakeWarning::NoSound)) => true,
                Some(other) => panic!("unexpected event {other:?}"),
            }
        });

        ctl.set_live(0.3);
        wait_until("the notice to clear", || match engine.maintain() {
            None => false,
            Some(MicEvent::SoundReturned) => true,
            Some(other) => panic!("unexpected event {other:?}"),
        });
        // Only once, and the take is not warned about again while sound continues.
        for _ in 0..10 {
            assert_eq!(engine.maintain(), None);
            nap(20);
        }
        let finished = engine.end(Outcome::Process).unwrap();
        assert_eq!(finished.verdict, TakeVerdict::Ok);
    }

    #[test]
    fn a_stopped_warning_is_still_possible_after_the_no_sound_notice_cleared() {
        let ctl = Ctl::new(MONO, 0.0);
        let mut engine = engine(&ctl, fast_policy());
        nap(100);
        engine.begin(vec![]).unwrap();
        wait_until("the no-sound notice", || {
            matches!(engine.maintain(), Some(MicEvent::DuringTake(TakeWarning::NoSound)))
        });
        ctl.set_live(0.3);
        wait_until("the notice to clear", || {
            matches!(engine.maintain(), Some(MicEvent::SoundReturned))
        });
        ctl.set_feeding(false);
        wait_until("the stopped warning", || {
            matches!(engine.maintain(), Some(MicEvent::DuringTake(TakeWarning::Stopped)))
        });
        engine.end(Outcome::Discard).unwrap();
    }

    #[test]
    fn retiring_a_stream_that_will_not_close_does_not_block_the_caller() {
        let ctl = Ctl::new(MONO, 0.3);
        let mut engine = engine(&ctl, fast_policy());
        wait_until("sound", || engine.level() > 0.0);

        ctl.set_block_drop(true);
        ctl.fault(FaultKind::DeviceLost);
        let started = Instant::now();
        let event = engine.maintain();
        assert!(matches!(event, Some(MicEvent::Reopened { .. })), "got {event:?}");
        assert!(
            started.elapsed() < Duration::from_millis(500),
            "reopen waited for the old stream: {:?}",
            started.elapsed()
        );
        assert_eq!(ctl.opens(), 2);
        wait_until("sound on the new stream", || engine.level() > 0.0);

        // Shutdown gives the reaper a bounded wait, then lets it go.
        let started = Instant::now();
        engine.shutdown();
        let took = started.elapsed();
        assert!(took >= Duration::from_millis(1_500), "it should have waited for the reaper");
        assert!(took < Duration::from_secs(4), "shutdown hung: {took:?}");

        // Let the stuck close finish so the test leaves nothing behind.
        ctl.set_block_drop(false);
    }

    #[test]
    fn a_failing_retry_stays_quiet_until_the_error_changes_or_the_heartbeat_is_due() {
        let ctl = Ctl::new(MONO, 0.3);
        ctl.set_fail(true);
        let mut engine = engine(&ctl, fast_policy());
        let now = SystemTime::now();

        // Same error as the failed start: quiet.
        assert_eq!(engine.maintain_at(Millis(1_500), now), None);
        assert_eq!(engine.maintain_at(Millis(2_600), now), None);

        // A different error is worth a line.
        ctl.set_fail_msg("device busy");
        let Some(MicEvent::Unavailable { error, .. }) = engine.maintain_at(Millis(3_700), now)
        else {
            panic!("a changed error must be reported");
        };
        assert!(error.contains("device busy"), "got {error}");
        assert_eq!(engine.maintain_at(Millis(4_800), now), None, "same text again: quiet");
        assert_eq!(engine.maintain_at(Millis(40_000), now), None);

        // A minute after the last report, the heartbeat repeats it, once.
        let Some(MicEvent::Unavailable { error, .. }) = engine.maintain_at(Millis(64_000), now)
        else {
            panic!("the heartbeat must repeat the report");
        };
        assert!(error.contains("device busy"), "got {error}");
        assert_eq!(engine.maintain_at(Millis(67_100), now), None);
    }

    #[test]
    fn a_failed_resume_returns_an_error_and_later_heals() {
        let ctl = Ctl::new(MONO, 0.3);
        let mut engine = engine(&ctl, fast_policy());
        wait_until("sound", || engine.level() > 0.0);

        engine.pause().unwrap();
        ctl.set_fail(true);
        assert!(matches!(engine.resume(), Err(EngineError::DeviceOpen(_))));
        assert!(!engine.is_available());
        assert!(!engine.is_paused(), "a failed resume is unavailable, not paused");
        assert!(matches!(engine.begin(vec![]), Err(EngineError::NoMicrophone(_))));

        ctl.set_fail(false);
        let event = engine.maintain_at(Millis(5_000), SystemTime::now());
        assert!(matches!(event, Some(MicEvent::Restored { .. })), "got {event:?}");
        assert!(engine.is_available());

        wait_until("sound", || engine.level() > 0.0);
        engine.begin(vec![]).unwrap();
        engine.end(Outcome::Discard).unwrap();
    }
}
