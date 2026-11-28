//! Verifies the transcription endpoint is reachable and configured correctly.
//!
//! Sends one second of near-silence. The transcript is expected to be empty or trivial —
//! what is being checked is auth, URL shape and deployment name, which are the parts that
//! cannot be tested without the live resource.

use capture_core::audio::resample;
use capture_core::stt::{AzureTranscriber, Transcriber};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let t = AzureTranscriber::from_env()?;
    println!("deployment: {}", t.name());

    let samples = vec![0.0f32; 16_000];
    match t.transcribe(&samples, resample::output_format()) {
        Ok(text) => {
            println!("HTTP 200 — endpoint, auth and deployment are all good");
            println!("transcript of silence: {text:?}");
            let rate = t.rate_observer();
            if rate.limit() == 0 {
                println!("Azure did not report a request limit.");
            } else {
                println!(
                    "Azure allows {} requests per minute ({} remaining right now).",
                    rate.limit(),
                    rate.remaining()
                );
            }
        }
        Err(e) => {
            println!("FAILED: {e}");
            std::process::exit(1);
        }
    }
    Ok(())
}
