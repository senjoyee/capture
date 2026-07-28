//! Lock-free single-producer single-consumer ring buffer.
//!
//! **Charter invariant 1.** The audio capture callback writes here and does nothing
//! else. No `Mutex`, no `Vec::push`, no `reserve`, no `format!`, no logging, no I/O, no
//! event emission. Whispr locked a mutex and heap-allocated per callback
//! (`audio.rs:109`), which risks buffer underruns under load; those surface as garbled
//! words that the user blames on transcription quality.
//!
//! The invariant is enforced by construction rather than by comment: [`Producer`] is the
//! only capability the callback is given, and its entire API is [`Producer::push`].
//! There is nothing else in scope to misuse.
//!
//! Capacity is fixed at construction and the buffer is allocated once, up front. When
//! the consumer falls behind, the producer drops samples and counts them rather than
//! blocking or growing — a dropped sample is a glitch, but blocking the audio thread is
//! a dropout.

use std::cell::UnsafeCell;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

struct Shared {
    /// Fixed-size, allocated once. Length is always a power of two.
    buf: UnsafeCell<Box<[f32]>>,
    mask: usize,
    /// Total samples ever written. Only the producer stores; the consumer loads.
    tail: AtomicUsize,
    /// Total samples ever read. Only the consumer stores; the producer loads.
    head: AtomicUsize,
    /// Samples the producer had to drop because the consumer fell behind.
    dropped: AtomicU64,
}

// SAFETY: `buf` is only ever accessed through the disjoint index ranges implied by `head`
// and `tail`. The producer writes strictly within [tail, head + capacity) and the consumer
// reads strictly within [head, tail); the acquire/release pairs on those two counters mean
// the same index is never live in both ranges at once. Exactly one `Producer` and one
// `Consumer` exist — `ring()` is the only constructor and neither half is `Clone` — so the
// single-producer single-consumer precondition holds by construction. `f32` is `Send`, so
// moving the halves to their owning threads is sound.
unsafe impl Send for Shared {}

// SAFETY: required because `Arc<Shared>: Send` demands `Shared: Send + Sync`, and both
// halves hold an `Arc<Shared>` that crosses a thread boundary. Shared access is sound for
// the reason given above: the two threads touch disjoint index ranges, synchronised by the
// acquire/release pairs on `head` and `tail`.
unsafe impl Sync for Shared {}

/// Writing half. Lives on the audio callback thread. Never blocks, never allocates.
#[derive(Debug)]
pub struct Producer {
    shared: Arc<Shared>,
}

/// Reading half. Lives on the consumer thread, where allocation and I/O are allowed.
#[derive(Debug)]
pub struct Consumer {
    shared: Arc<Shared>,
}

impl std::fmt::Debug for Shared {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Shared").field("capacity", &(self.mask + 1)).finish_non_exhaustive()
    }
}

/// Create a ring holding at least `min_capacity` samples.
///
/// Actual capacity is rounded up to a power of two so indexing is a mask rather than a
/// division.
#[must_use]
pub fn ring(min_capacity: usize) -> (Producer, Consumer) {
    let capacity = min_capacity.max(2).next_power_of_two();
    let shared = Arc::new(Shared {
        buf: UnsafeCell::new(vec![0.0f32; capacity].into_boxed_slice()),
        mask: capacity - 1,
        tail: AtomicUsize::new(0),
        head: AtomicUsize::new(0),
        dropped: AtomicU64::new(0),
    });
    (Producer { shared: Arc::clone(&shared) }, Consumer { shared })
}

impl Producer {
    /// Capacity in samples.
    #[must_use]
    pub fn capacity(&self) -> usize {
        self.shared.mask + 1
    }

    /// Write `data` into the ring, dropping any samples that do not fit.
    ///
    /// Returns the number of samples written. This is the **only** operation available on
    /// the audio thread, and it performs no allocation, takes no lock, and never blocks.
    pub fn push(&mut self, data: &[f32]) -> usize {
        let capacity = self.shared.mask + 1;
        // Relaxed is not enough: we must see the consumer's reads complete before we
        // overwrite the slots it has released.
        let head = self.shared.head.load(Ordering::Acquire);
        let tail = self.shared.tail.load(Ordering::Relaxed);

        let free = capacity - (tail.wrapping_sub(head));
        let n = data.len().min(free);

        if n < data.len() {
            self.shared.dropped.fetch_add((data.len() - n) as u64, Ordering::Relaxed);
        }

        // SAFETY: the slots [tail, tail + n) are outside [head, tail), the range the
        // consumer may read, because n <= capacity - (tail - head). The release store
        // below publishes these writes before the consumer can observe the new tail.
        let buf = unsafe { &mut *self.shared.buf.get() };
        for (i, sample) in data[..n].iter().enumerate() {
            buf[tail.wrapping_add(i) & self.shared.mask] = *sample;
        }

        self.shared.tail.store(tail.wrapping_add(n), Ordering::Release);
        n
    }

    /// Samples dropped because the consumer fell behind. Surfaced in diagnostics (§8.2);
    /// a non-zero and rising value means the consumer thread is not keeping up.
    #[must_use]
    pub fn dropped(&self) -> u64 {
        self.shared.dropped.load(Ordering::Relaxed)
    }
}

impl Consumer {
    /// Capacity in samples.
    #[must_use]
    pub fn capacity(&self) -> usize {
        self.shared.mask + 1
    }

    /// Samples available to read right now.
    #[must_use]
    pub fn len(&self) -> usize {
        let tail = self.shared.tail.load(Ordering::Acquire);
        let head = self.shared.head.load(Ordering::Relaxed);
        tail.wrapping_sub(head)
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Read up to `out.len()` samples into `out`, returning how many were read.
    pub fn pop(&mut self, out: &mut [f32]) -> usize {
        let tail = self.shared.tail.load(Ordering::Acquire);
        let head = self.shared.head.load(Ordering::Relaxed);
        let available = tail.wrapping_sub(head);
        let n = out.len().min(available);

        // SAFETY: the slots [head, head + n) are within [head, tail), which the producer
        // will not write until it observes the release store of the new head below.
        let buf = unsafe { &*self.shared.buf.get() };
        for (i, slot) in out[..n].iter_mut().enumerate() {
            *slot = buf[head.wrapping_add(i) & self.shared.mask];
        }

        self.shared.head.store(head.wrapping_add(n), Ordering::Release);
        n
    }

    /// Samples dropped by the producer because this consumer fell behind.
    #[must_use]
    pub fn dropped(&self) -> u64 {
        self.shared.dropped.load(Ordering::Relaxed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capacity_rounds_up_to_a_power_of_two() {
        let (p, c) = ring(1000);
        assert_eq!(p.capacity(), 1024);
        assert_eq!(c.capacity(), 1024);
    }

    #[test]
    fn round_trips_in_order() {
        let (mut p, mut c) = ring(16);
        let input: Vec<f32> = (0..10).map(|i| i as f32).collect();
        assert_eq!(p.push(&input), 10);

        let mut out = vec![0.0; 10];
        assert_eq!(c.pop(&mut out), 10);
        assert_eq!(out, input);
        assert!(c.is_empty());
    }

    #[test]
    fn drops_rather_than_blocking_when_full() {
        let (mut p, mut c) = ring(4);
        let input: Vec<f32> = (0..10).map(|i| i as f32).collect();

        // Only 4 fit; the rest are dropped and counted, not blocked on.
        assert_eq!(p.push(&input), 4);
        assert_eq!(p.dropped(), 6);
        assert_eq!(c.dropped(), 6);

        let mut out = vec![0.0; 8];
        assert_eq!(c.pop(&mut out), 4);
        assert_eq!(&out[..4], &[0.0, 1.0, 2.0, 3.0]);
    }

    #[test]
    fn wraps_around_repeatedly_without_reordering() {
        let (mut p, mut c) = ring(8);
        let mut expected = 0.0f32;
        let mut out = vec![0.0; 5];

        // Many more samples than capacity, so the index wraps many times.
        for chunk in 0..200 {
            let input: Vec<f32> = (0..5).map(|i| (chunk * 5 + i) as f32).collect();
            assert_eq!(p.push(&input), 5, "consumer keeps up, so nothing should drop");
            assert_eq!(c.pop(&mut out), 5);
            for v in &out {
                assert_eq!(*v, expected);
                expected += 1.0;
            }
        }
        assert_eq!(p.dropped(), 0);
    }

    #[test]
    fn partial_reads_leave_the_remainder_in_order() {
        let (mut p, mut c) = ring(16);
        p.push(&[1.0, 2.0, 3.0, 4.0, 5.0]);

        let mut out = vec![0.0; 2];
        assert_eq!(c.pop(&mut out), 2);
        assert_eq!(out, vec![1.0, 2.0]);
        assert_eq!(c.len(), 3);

        let mut rest = vec![0.0; 10];
        assert_eq!(c.pop(&mut rest), 3);
        assert_eq!(&rest[..3], &[3.0, 4.0, 5.0]);
    }

    #[test]
    fn survives_a_real_producer_and_consumer_thread() {
        // Not a proof of the memory ordering, but it exercises the acquire/release pairs
        // under genuine contention and catches gross index errors.
        const TOTAL: usize = 200_000;
        let (mut p, mut c) = ring(1024);

        let writer = std::thread::spawn(move || {
            let mut sent = 0usize;
            while sent < TOTAL {
                let chunk: Vec<f32> =
                    (sent..(sent + 128).min(TOTAL)).map(|i| i as f32).collect();
                let n = p.push(&chunk);
                sent += n;
                if n < chunk.len() {
                    std::thread::yield_now();
                }
            }
            p.dropped()
        });


        let mut received = 0usize;
        let mut out = vec![0.0; 256];
        while received < TOTAL {
            let n = c.pop(&mut out);
            for v in &out[..n] {
                assert_eq!(*v, received as f32, "samples must arrive in order");
                received += 1;
            }
            if n == 0 {
                std::thread::yield_now();
            }
        }

        // The consumer loop above already proved every sample arrived exactly once and in
        // order. `dropped` counts samples the producer refused when the ring was full;
        // this writer resends them from `sent`, so a non-zero count here means the ring
        // filled and the retry path worked, not that data was lost. The real audio
        // callback has no retry path — it cannot block — which is why a rising count in
        // production means the consumer thread is falling behind (§8.2 diagnostics).
        let refused = writer.join().unwrap();
        assert_eq!(received, TOTAL);
        assert!(refused < TOTAL as u64, "the ring must not be refusing everything");
    }
}
