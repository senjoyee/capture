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
/// Frames arrive at the device's native sample rate and channel count. Resampling to
/// 16 kHz mono happens on the consumer thread (charter invariant 1) and lands in Phase 2;
/// until then a sink receives native-format frames and is told the format up front.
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
