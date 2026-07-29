//! Frame sinks: the independent consumers of a recording's audio.
//!
//! §5.5 is explicit that the disk spool is an **independent** sink that "does not depend
//! on the STT session existing, succeeding, or having been opened at all". So the
//! consumer thread feeds N sinks the same frames, rather than teeing a spool off the STT
//! path. Phase 0 ships with zero or one sink attached; what matters is that Phase 2 adds
//! the second by pushing it onto a list.
//!
//! Independence is enforced here: a sink that returns an error is recorded and dropped
//! from the recording, and every other sink keeps receiving frames. A failed STT session
//! must never cost the user their audio (G3).

use std::fmt;

/// How a recording ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// Finish normally; the audio goes on to the transform pipeline.
    Process,
    /// Discard: `Esc`, pause mid-recording, or the overlay's discard affordance. Nothing
    /// is injected and the spool is removed.
    Discard,
}

#[derive(Debug, thiserror::Error)]
#[error("sink `{sink}` failed: {source}")]
pub struct SinkError {
    pub sink: &'static str,
    #[source]
    pub source: Box<dyn std::error::Error + Send + Sync>,
}

impl SinkError {
    pub fn new(
        sink: &'static str,
        source: impl Into<Box<dyn std::error::Error + Send + Sync>>,
    ) -> Self {
        Self { sink, source: source.into() }
    }
}

/// A consumer of one recording's audio frames.
///
/// Frames arrive at the device's native sample rate and channel count, and the format is
/// given up front in [`FrameSink::begin`]. Converting to the 16 kHz mono that speech
/// recognition wants is a sink's own business — see [`MonoAudio`], which does it
/// incrementally as frames arrive rather than in one pass after the key is released.
pub trait FrameSink: Send {
    /// Stable name, used in diagnostics and error reporting.
    fn name(&self) -> &'static str;

    /// Called once before any frames, with the pre-roll already included in the first
    /// [`FrameSink::on_frames`] call that follows.
    fn begin(&mut self, format: super::DeviceFormat) -> Result<(), SinkError> {
        let _ = format;
        Ok(())
    }

    /// Called with each batch of frames, in order. Runs on the consumer thread, so
    /// allocation and I/O are permitted here — but this is still on the latency path, so
    /// a slow sink shows up as dropped samples in [`super::ring::Producer::dropped`].
    fn on_frames(&mut self, frames: &[f32]) -> Result<(), SinkError>;

    /// Called once when the recording ends, however it ends.
    fn finish(&mut self, outcome: Outcome) -> Result<(), SinkError>;
}

impl fmt::Debug for dyn FrameSink {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FrameSink").field("name", &self.name()).finish()
    }
}

/// Accumulates a recording as 16 kHz mono, converting on the consumer thread while the
/// user is still speaking.
///
/// ## Why this is a sink rather than a call after the recording ends
///
/// Phase 1 kept every native-format sample and resampled the lot once the key came up.
/// That is correct and it is also entirely inside G1's budget, which starts at key
/// release — a 24-second dictation on a 48 kHz 4-channel device means filtering and
/// decimating 4.6 million samples with the user waiting. Done here, each batch is
/// converted a few milliseconds after the microphone produced it, so at key release there
/// is nothing left to do and the work has cost the user no time at all.
///
/// Two consequences beyond the latency:
///
/// - **Memory.** Only the 16 kHz mono result is retained, which is a twelfth of the native
///   audio on that device.
/// - **Streaming.** §5.1's transcription-while-speaking needs 16 kHz frames as they
///   arrive, not a buffer at the end. This is the shape it plugs into.
///
/// The handle is shared rather than read back off the returned sink, matching [`SinkProbe`]
/// — [`FrameSink`] stays free of downcasting machinery.
#[derive(Debug, Clone, Default)]
pub struct MonoAudio(std::sync::Arc<std::sync::Mutex<Vec<f32>>>);

impl MonoAudio {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// A sink that feeds this buffer. Attach it to [`super::AudioEngine::begin`].
    #[must_use]
    pub fn sink(&self) -> Box<dyn FrameSink> {
        Box::new(MonoSink { resampler: None, out: self.clone() })
    }

    /// Take the accumulated samples, leaving the buffer empty.
    ///
    /// Safe to call once [`super::AudioEngine::end`] has returned: `end` waits for the
    /// consumer thread's reply, which it sends only after every sink has been finished.
    #[must_use]
    pub fn take(&self) -> Vec<f32> {
        std::mem::take(&mut *self.0.lock().expect("mono buffer poisoned"))
    }

    /// Samples accumulated so far. Grows during the recording.
    #[must_use]
    pub fn len(&self) -> usize {
        self.0.lock().expect("mono buffer poisoned").len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The format [`MonoAudio::take`] returns samples in.
    #[must_use]
    pub fn format() -> super::DeviceFormat {
        super::resample::output_format()
    }
}

#[derive(Debug)]
struct MonoSink {
    /// Built in `begin` from the format the engine reports, never assumed. The device may
    /// have changed since the last recording (§7.8's pause and resume re-query it).
    resampler: Option<super::Resampler>,
    out: MonoAudio,
}

impl FrameSink for MonoSink {
    fn name(&self) -> &'static str {
        "mono-16k"
    }

    fn begin(&mut self, format: super::DeviceFormat) -> Result<(), SinkError> {
        self.resampler = Some(super::Resampler::new(format));
        self.out.0.lock().expect("mono buffer poisoned").clear();
        Ok(())
    }

    fn on_frames(&mut self, frames: &[f32]) -> Result<(), SinkError> {
        // Invariant 17's spirit: a sink that quietly accumulated nothing would present as
        // a recording that captured only silence, and send the search anywhere but here.
        let Some(r) = self.resampler.as_mut() else {
            return Err(SinkError::new("mono-16k", "frames arrived before begin()"));
        };
        let mut out = self.out.0.lock().expect("mono buffer poisoned");
        r.process(frames, &mut out);
        Ok(())
    }

    fn finish(&mut self, outcome: Outcome) -> Result<(), SinkError> {
        if outcome == Outcome::Discard {
            // §7.8: a discarded recording leaves nothing behind. Holding a cancelled
            // dictation in memory until the next one overwrites it is the kind of quiet
            // retention G4 exists to prevent.
            self.out.0.lock().expect("mono buffer poisoned").clear();
        }
        self.resampler = None;
        Ok(())
    }
}

/// What a [`RecordingSink`] observed.
#[derive(Debug, Default, Clone)]
pub struct SinkLog {
    pub frames: Vec<f32>,
    pub format: Option<super::DeviceFormat>,
    pub outcome: Option<Outcome>,
    pub begin_calls: usize,
    pub finish_calls: usize,
}

/// A sink that records everything it was given, through a handle the test retains.
///
/// The log is shared rather than read back off the returned sink so that no downcasting
/// machinery has to exist on [`FrameSink`] purely for tests.
#[derive(Debug, Clone, Default)]
pub struct SinkProbe(std::sync::Arc<std::sync::Mutex<SinkLog>>);

impl SinkProbe {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// A sink feeding this probe.
    #[must_use]
    pub fn sink(&self) -> Box<dyn FrameSink> {
        Box::new(RecordingSink { log: self.clone() })
    }

    #[must_use]
    pub fn log(&self) -> SinkLog {
        self.0.lock().expect("probe log poisoned").clone()
    }
}

#[derive(Debug)]
struct RecordingSink {
    log: SinkProbe,
}

impl FrameSink for RecordingSink {
    fn name(&self) -> &'static str {
        "recording"
    }

    fn begin(&mut self, format: super::DeviceFormat) -> Result<(), SinkError> {
        let mut log = self.log.0.lock().expect("probe log poisoned");
        log.format = Some(format);
        log.begin_calls += 1;
        Ok(())
    }

    fn on_frames(&mut self, frames: &[f32]) -> Result<(), SinkError> {
        let mut log = self.log.0.lock().expect("probe log poisoned");
        log.frames.extend_from_slice(frames);
        Ok(())
    }

    fn finish(&mut self, outcome: Outcome) -> Result<(), SinkError> {
        let mut log = self.log.0.lock().expect("probe log poisoned");
        log.outcome = Some(outcome);
        log.finish_calls += 1;
        Ok(())
    }
}

/// A sink that fails on its first frame. Used to prove that one sink's failure cannot
/// take down another — the property §5.5 depends on.
#[derive(Debug, Default)]
pub struct FailingSink;

impl FrameSink for FailingSink {
    fn name(&self) -> &'static str {
        "failing"
    }

    fn on_frames(&mut self, _frames: &[f32]) -> Result<(), SinkError> {
        Err(SinkError::new("failing", "deliberate test failure"))
    }

    fn finish(&mut self, _outcome: Outcome) -> Result<(), SinkError> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::DeviceFormat;

    /// Drive a sink directly, without the engine.
    ///
    /// The engine-level tests in `tests/audio_engine.rs` cover the wiring, but they cannot
    /// assert on exact sample counts: the pre-roll is fuller at the second recording than
    /// the first, so two structurally identical recordings legitimately differ in length.
    /// The contract itself is deterministic, so it is tested where it is deterministic.
    fn feed(sink: &mut dyn FrameSink, format: DeviceFormat, samples: usize) {
        sink.begin(format).expect("begin");
        let frames = vec![0.5f32; samples];
        sink.on_frames(&frames).expect("on_frames");
    }

    #[test]
    fn a_reused_handle_does_not_accumulate_across_recordings() {
        // Without the clear in `begin`, a handle held across dictations concatenates them,
        // and the second injection carries the first dictation's words as well.
        let audio = MonoAudio::new();
        let format = DeviceFormat::new(48_000, 2);

        let mut sink = audio.sink();
        feed(sink.as_mut(), format, 9_600);
        sink.finish(Outcome::Process).unwrap();
        let first = audio.len();
        assert!(first > 0);

        // Deliberately no `take()` between the two: the clear is what has to do the work.
        let mut sink = audio.sink();
        feed(sink.as_mut(), format, 9_600);
        sink.finish(Outcome::Process).unwrap();

        assert_eq!(audio.len(), first, "identical input must give an identical length");
    }

    #[test]
    fn a_batch_ending_mid_frame_is_not_lost() {
        // Batch sizes come from `ring::Consumer::pop`, which is sample-granular. On a
        // 4-channel device most batches end mid-frame, so this is the common case rather
        // than the corner one.
        let format = DeviceFormat::new(48_000, 4);

        let whole = MonoAudio::new();
        let mut sink = whole.sink();
        feed(sink.as_mut(), format, 48_000);
        sink.finish(Outcome::Process).unwrap();

        let split = MonoAudio::new();
        let mut sink = split.sink();
        sink.begin(format).unwrap();
        let frames = vec![0.5f32; 48_000];
        for chunk in frames.chunks(997) {
            sink.on_frames(chunk).unwrap();
        }
        sink.finish(Outcome::Process).unwrap();

        assert_eq!(whole.len(), split.len(), "chunking changed how much audio survived");
    }

    #[test]
    fn a_discarded_recording_is_erased_rather_than_merely_unused() {
        let audio = MonoAudio::new();
        let mut sink = audio.sink();
        feed(sink.as_mut(), DeviceFormat::new(16_000, 1), 1_600);
        assert!(!audio.is_empty());

        sink.finish(Outcome::Discard).unwrap();
        assert!(audio.is_empty(), "Esc must clear the buffer, not just skip injection");
    }

    #[test]
    fn frames_before_begin_fail_loudly() {
        // Invariant 17's shape: silently accumulating nothing would present as a recording
        // that captured only silence, and send the search anywhere but here.
        let mut sink = MonoAudio::new().sink();
        let err = sink.on_frames(&[0.1; 64]).expect_err("must not accept frames yet");
        assert!(err.to_string().contains("begin"));
    }
}
