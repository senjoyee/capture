//! Resource-leak tests — the Phase 0 exit criterion.
//!
//! §4.4 is the archetype these guard. Whispr spawned a 15 Hz level-meter task per
//! recording with no cancellation path (`audio.rs:61`), so every dictation left one
//! behind, forever, waking 15 times a second and emitting an IPC event on the same
//! runtime that has to service the latency-critical path. It is invisible in testing and
//! degrades in real use, which the charter calls a bug of the highest severity available.
//!
//! The fix is structural rather than careful: the level meter runs on the one consumer
//! thread that already exists, so a recording spawns nothing and there is no cancellation
//! path that can be got wrong. These tests are what would fail if anyone reintroduced a
//! per-recording task.
//!
//! ## Why this is a separate test binary
//!
//! [`thread_count`] reads the whole process's thread count from the OS rather than from a
//! counter we maintain — a counter we maintained ourselves would not catch a leak in code
//! that forgot to update it. That makes the measurement sensitive to any other test
//! running concurrently, so these live in their own binary and take a lock for the
//! duration of each measurement.

use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::Duration;

use capture_core::audio::engine::FakeSource;
use capture_core::audio::sink::SinkProbe;
use capture_core::audio::{AudioEngine, DeviceFormat, Outcome};

fn exclusive() -> MutexGuard<'static, ()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(())).lock().unwrap_or_else(|e| e.into_inner())
}

fn engine() -> AudioEngine {
    AudioEngine::start(
        Box::new(FakeSource {
            format: DeviceFormat::new(48_000, 2),
            samples: vec![0.25; 2_048],
            repeat: true,
        }),
        Duration::from_millis(750),
    )
    .expect("the fake source always opens")
}

fn settle() {
    std::thread::sleep(Duration::from_millis(60));
}

#[test]
fn a_thousand_recordings_leak_no_threads() {
    let _guard = exclusive();
    let baseline = thread_count();

    let mut engine = engine();
    settle();
    let with_engine = thread_count();
    assert!(
        with_engine > baseline,
        "sanity check: the engine's threads must be visible to this counter, otherwise \
         the assertion below proves nothing"
    );

    for i in 0..1_000 {
        let probe = SinkProbe::new();
        engine.begin(vec![probe.sink()]).unwrap();
        let outcome = if i % 3 == 0 { Outcome::Discard } else { Outcome::Process };
        engine.end(outcome).unwrap();
    }

    assert_eq!(
        thread_count(),
        with_engine,
        "1,000 recordings must not add a single thread (§4.4)"
    );

    engine.shutdown();
    settle();
    assert_eq!(thread_count(), baseline, "shutdown must join every thread it started");
}

#[test]
fn dropping_the_engine_mid_recording_shuts_it_down() {
    let _guard = exclusive();
    let baseline = thread_count();
    {
        let mut engine = engine();
        settle();
        engine.begin(vec![SinkProbe::new().sink()]).unwrap();
        // Deliberately dropped without ending the recording.
    }
    settle();
    assert_eq!(thread_count(), baseline, "Drop must not leave the consumer thread running");
}

#[test]
fn repeated_engine_restarts_leak_nothing() {
    let _guard = exclusive();
    let baseline = thread_count();
    for _ in 0..50 {
        let mut engine = engine();
        engine.begin(vec![SinkProbe::new().sink()]).unwrap();
        engine.end(Outcome::Process).unwrap();
        engine.shutdown();
    }
    settle();
    assert_eq!(thread_count(), baseline);
}

/// Threads owned by this process, read from the OS.
fn thread_count() -> usize {
    #[cfg(windows)]
    {
        use windows::Win32::Foundation::CloseHandle;
        use windows::Win32::System::Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First,
            Thread32Next,
        };

        let pid = std::process::id();
        // SAFETY: a system-wide thread snapshot; the handle is closed on the way out.
        let snapshot =
            unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) }.expect("thread snapshot");

        let mut entry = THREADENTRY32 {
            dwSize: std::mem::size_of::<THREADENTRY32>() as u32,
            ..Default::default()
        };

        let mut count = 0usize;
        // SAFETY: snapshot is valid and entry.dwSize is set as the API requires.
        if unsafe { Thread32First(snapshot, &mut entry) }.is_ok() {
            loop {
                if entry.th32OwnerProcessID == pid {
                    count += 1;
                }
                // SAFETY: as above.
                if unsafe { Thread32Next(snapshot, &mut entry) }.is_err() {
                    break;
                }
            }
        }
        // SAFETY: snapshot came from CreateToolhelp32Snapshot and is not used again.
        let _ = unsafe { CloseHandle(snapshot) };
        count
    }
    #[cfg(not(windows))]
    {
        std::fs::read_dir("/proc/self/task").map(|d| d.count()).unwrap_or(0)
    }
}
