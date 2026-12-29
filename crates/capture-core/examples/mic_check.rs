//! Opens the real default input device and reports what it sees.
//!
//! Not a test: it needs a microphone, and §10.1 keeps device-dependent things out of the
//! test suite. Run with `cargo run -p capture-core --example mic_check`.

use std::time::Duration;

use capture_core::audio::sink::SinkProbe;
use capture_core::audio::{AudioEngine, DEFAULT_PREROLL, DefaultInputDevice, Outcome};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut engine = AudioEngine::start(Box::new(DefaultInputDevice::new()), DEFAULT_PREROLL)?;
    let Some(format) = engine.format() else {
        println!("no microphone");
        return Ok(());
    };
    println!("device opened: {} Hz, {} channels", format.sample_rate, format.channels);

    // Invariant 2: the stream is already filling the pre-roll before any hotkey.
    std::thread::sleep(Duration::from_millis(900));
    println!("level at idle: {:.4}", engine.level());

    let probe = SinkProbe::new();
    engine.begin(vec![probe.sink()])?;
    let finished = engine.end(Outcome::Process)?;

    let preroll_ms =
        finished.samples as f64 / format.samples_per_second() as f64 * 1000.0;
    println!(
        "recording ended immediately; captured {} samples ({preroll_ms:.0} ms of pre-roll)",
        finished.samples
    );
    println!("sink saw {} samples", probe.log().frames.len());

    assert!(finished.samples > 0, "pre-roll must contain audio from before the keypress");
    println!("\nOK: audio exists before the key is pressed (G1's first-syllable clause)");
    Ok(())
}
