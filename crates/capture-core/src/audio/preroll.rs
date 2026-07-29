//! Rolling pre-roll buffer (§5.2).
//!
//! Holds the most recent ~750 ms of captured audio so that pressing the hotkey marks a
//! start position *inside audio that already exists*. Whispr opened the device on key
//! press (`audio.rs:36`); device open plus stream start is not instant and users begin
//! speaking as they press, so the first syllable is structurally lost. No amount of
//! tuning recovers audio that was never captured. G1's sub-clause — the first syllable
//! is never lost — is this buffer.
//!
//! This lives on the **consumer** thread, not in the callback, and is deliberately not
//! lock-free: it is an ordinary overwriting ring with no atomics. The lock-free
//! structure is [`super::ring`], which is what the callback touches.
//!
//! ## Capacity is a function of the device format, not a constant
//!
//! Samples here are at the device's native rate and channel count, because charter
//! invariant 1 puts resampling on the consumer thread — downstream of this. A capacity
//! sized for 16 kHz mono would be **six times too short** on a typical 48 kHz stereo
//! default, which presents as exactly the first-syllable clipping this buffer exists to
//! prevent. Always construct with [`PreRoll::for_format`].

use std::time::Duration;

/// Default pre-roll window (§5.2).
pub const DEFAULT_PREROLL: Duration = Duration::from_millis(750);

/// A fixed-capacity ring that overwrites its oldest samples.
#[derive(Debug)]
pub struct PreRoll {
    buf: Box<[f32]>,
    /// Next write position.
    write: usize,
    /// Samples currently held, saturating at capacity.
    filled: usize,
    /// Samples per frame — the device's channel count.
    ///
    /// Held only so [`PreRoll::snapshot`] can start on a frame boundary. Once the buffer
    /// has wrapped, its oldest retained sample sits at an arbitrary offset, and handing
    /// that to the downmix would average across adjacent frames for the whole pre-roll —
    /// which is precisely the first syllable this buffer exists to protect.
    frame: usize,
}

impl PreRoll {
    /// Allocate a pre-roll sized for `duration` of audio in the device's own format.
    ///
    /// `sample_rate` is the device's native rate in Hz and `channels` its native channel
    /// count — both read from the opened stream, never assumed.
    #[must_use]
    pub fn for_format(sample_rate: u32, channels: u16, duration: Duration) -> Self {
        let channels = channels.max(1) as usize;
        let frames = (f64::from(sample_rate) * duration.as_secs_f64()).ceil() as usize;
        let samples = frames.saturating_mul(channels).max(1);
        let mut pre = Self::with_capacity(samples);
        pre.frame = channels;
        pre
    }

    #[must_use]
    pub fn with_capacity(samples: usize) -> Self {
        let capacity = samples.max(1);
        Self { buf: vec![0.0f32; capacity].into_boxed_slice(), write: 0, filled: 0, frame: 1 }
    }

    #[must_use]
    pub fn capacity(&self) -> usize {
        self.buf.len()
    }

    /// Samples currently retained.
    #[must_use]
    pub fn len(&self) -> usize {
        self.filled
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.filled == 0
    }

    /// Append samples, discarding the oldest to make room.
    pub fn write(&mut self, data: &[f32]) {
        let capacity = self.buf.len();

        // A write larger than the whole buffer: only its tail can survive, so skip
        // straight to that rather than churning through samples we would overwrite.
        let data = if data.len() > capacity { &data[data.len() - capacity..] } else { data };

        for sample in data {
            self.buf[self.write] = *sample;
            self.write = (self.write + 1) % capacity;
        }
        self.filled = (self.filled + data.len()).min(capacity);
    }

    /// Copy the retained samples, oldest first, into a new buffer.
    ///
    /// Called once per dictation, at the hotkey-down mark, on the consumer thread — not
    /// on the audio thread, so the allocation is permitted.
    ///
    /// The result always begins on a frame boundary and holds a whole number of frames.
    /// Up to `channels - 1` of the oldest samples are dropped to achieve that, which at
    /// 48 kHz is under 21 microseconds — nothing, against a mis-aligned downmix of the
    /// entire pre-roll.
    ///
    /// This relies on capacity being a whole number of frames, which
    /// [`PreRoll::for_format`] guarantees: a buffer index and its stream index are then
    /// congruent modulo the channel count, so channel *n* always lands at index
    /// `≡ n (mod channels)` however many times the ring has wrapped.
    #[must_use]
    pub fn snapshot(&self) -> Vec<f32> {
        let cap = self.buf.len();
        let start = (self.write + cap - self.filled) % cap;

        let skip = (self.frame - start % self.frame) % self.frame;
        let len = self.filled.saturating_sub(skip);
        let len = len - len % self.frame;
        let start = (start + skip) % cap;

        let mut out = Vec::with_capacity(len);
        for i in 0..len {
            out.push(self.buf[(start + i) % cap]);
        }
        out
    }

    /// Drop all retained samples. Used when the stream closes on pause (§7.8), so that
    /// resuming cannot splice in audio from before the pause.
    pub fn clear(&mut self) {
        self.write = 0;
        self.filled = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capacity_follows_the_device_format_not_a_constant() {
        // The regression this test exists for: sizing for 16 kHz mono when the device is
        // 48 kHz stereo yields a pre-roll 6x shorter than asked for.
        let mono_16k = PreRoll::for_format(16_000, 1, DEFAULT_PREROLL);
        assert_eq!(mono_16k.capacity(), 12_000);

        let stereo_48k = PreRoll::for_format(48_000, 2, DEFAULT_PREROLL);
        assert_eq!(stereo_48k.capacity(), 72_000);
        assert_eq!(stereo_48k.capacity(), mono_16k.capacity() * 6);
    }

    #[test]
    fn retains_only_the_most_recent_samples() {
        let mut pr = PreRoll::with_capacity(4);
        pr.write(&[1.0, 2.0, 3.0, 4.0, 5.0, 6.0]);
        assert_eq!(pr.len(), 4);
        assert_eq!(pr.snapshot(), vec![3.0, 4.0, 5.0, 6.0]);
    }

    #[test]
    fn snapshot_is_oldest_first_before_it_is_full() {
        let mut pr = PreRoll::with_capacity(8);
        pr.write(&[1.0, 2.0, 3.0]);
        assert_eq!(pr.len(), 3);
        assert_eq!(pr.snapshot(), vec![1.0, 2.0, 3.0]);
    }

    #[test]
    fn a_write_larger_than_capacity_keeps_its_tail() {
        let mut pr = PreRoll::with_capacity(3);
        let big: Vec<f32> = (0..100).map(|i| i as f32).collect();
        pr.write(&big);
        assert_eq!(pr.snapshot(), vec![97.0, 98.0, 99.0]);
    }

    #[test]
    fn many_small_writes_match_one_equivalent_large_write() {
        let mut incremental = PreRoll::with_capacity(10);
        let mut bulk = PreRoll::with_capacity(10);
        let data: Vec<f32> = (0..57).map(|i| i as f32).collect();

        for chunk in data.chunks(7) {
            incremental.write(chunk);
        }
        bulk.write(&data);

        assert_eq!(incremental.snapshot(), bulk.snapshot());
        assert_eq!(incremental.snapshot().len(), 10);
        assert_eq!(incremental.snapshot()[0], 47.0);
    }

    #[test]
    fn a_snapshot_always_starts_on_a_frame_boundary() {
        // Once the ring has wrapped, its oldest retained sample sits wherever the writes
        // happened to leave it. Handing a mid-frame start to the downmix rotates the
        // channels for the whole pre-roll — a silent, permanent smear across exactly the
        // first syllable this buffer exists to preserve.
        //
        // Encode the channel index in each sample's fractional part, so a rotation is
        // visible rather than merely suspected.
        const CHANNELS: usize = 4;
        let mut pr = PreRoll::for_format(1_000, CHANNELS as u16, Duration::from_millis(100));
        assert_eq!(pr.capacity(), 100 * CHANNELS);

        // Write in batches of 7 — coprime with 4, so the buffer ends mid-frame and the
        // wrapped start is mis-aligned.
        let stream: Vec<f32> =
            (0..1_000).map(|i| (i / CHANNELS) as f32 + (i % CHANNELS) as f32 / 10.0).collect();
        for chunk in stream.chunks(7) {
            pr.write(chunk);
        }

        let snap = pr.snapshot();
        assert!(!snap.is_empty());
        assert_eq!(snap.len() % CHANNELS, 0, "a snapshot must hold whole frames");
        for (i, s) in snap.iter().enumerate() {
            let channel = ((s.fract() * 10.0).round() as usize) % CHANNELS;
            assert_eq!(
                channel,
                i % CHANNELS,
                "sample {i} is channel {channel}, not {}",
                i % CHANNELS
            );
        }
    }

    #[test]
    fn clear_discards_audio_from_before_a_pause() {
        let mut pr = PreRoll::with_capacity(4);
        pr.write(&[1.0, 2.0, 3.0]);
        pr.clear();
        assert!(pr.is_empty());
        assert_eq!(pr.snapshot(), Vec::<f32>::new());

        pr.write(&[9.0]);
        assert_eq!(pr.snapshot(), vec![9.0]);
    }
}
