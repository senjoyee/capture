//! Live probe for the Phase 4b refine path.
//!
//! One chat completion against the default deployment (`DeepSeek-V4-Flash` on Foundry v1).
//! Prints the wall-clock time so Step 12 can set `REFINE_DEADLINE` from measurement, and
//! prints the raw provider message on failure so ParamStyle / auth / route mistakes are
//! obvious (mirrors `stt_check`).

use std::time::Instant;

use capture_core::transform::{
    AzureRefiner, RefineRequest, RefineSignals, TextRefiner, Tone,
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let refiner = AzureRefiner::from_env()?;
    println!("deployment: {}", refiner.name());
    println!("route:      {:?}", refiner.deployment().route);
    println!("params:     {:?}", refiner.deployment().params);

    let req = RefineRequest {
        text: "um I mean the deploy finished at three pm thanks",
        app: "refine_check",
        window_title: None,
        tone: Tone::Default,
        signals: RefineSignals {
            filler: true,
            self_correction: true,
            ..RefineSignals::default()
        },
    };

    let t0 = Instant::now();
    match refiner.refine(&req) {
        Ok(text) => {
            let ms = t0.elapsed().as_millis();
            println!("HTTP 200 in {ms} ms — endpoint, auth and deployment are all good");
            println!("refined: {text:?}");
            println!("(record this wall-clock for Step 12's REFINE_DEADLINE)");
        }
        Err(e) => {
            let ms = t0.elapsed().as_millis();
            println!("FAILED after {ms} ms: {e}");
            std::process::exit(1);
        }
    }
    Ok(())
}
