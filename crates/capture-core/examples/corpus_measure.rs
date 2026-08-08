//! Offline Step 12 measurement over a JSONL corpus. Prints **aggregates only**.
//!
//! ```text
//! cargo run -p capture-core --example corpus_measure -- .ai-workflow/corpus_review.jsonl
//! ```
//!
//! Each line needs a `raw` string field (Whispr export shape). Transcript text never
//! reaches stdout — charter spirit of Step 0 / invariant 13.

use std::collections::BTreeMap;
use std::env;
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::process;

use capture_core::transform::{
    NullRefiner, Pipeline, RefineOutcome, SignalContext, detect, should_refine, word_count,
};

fn main() {
    let path = env::args().nth(1).unwrap_or_else(|| {
        eprintln!("usage: corpus_measure <corpus.jsonl>");
        process::exit(2);
    });

    let file = File::open(&path).unwrap_or_else(|e| {
        eprintln!("open {path}: {e}");
        process::exit(1);
    });

    let pipeline = Pipeline::default();
    let refiner = NullRefiner;
    let ctx = SignalContext::default();

    let mut rows = 0usize;
    let mut empty = 0usize;
    let mut determ_changed = 0usize;
    let mut skipped = 0usize;
    let mut attempted = 0usize;
    let mut signal_hits: BTreeMap<&'static str, usize> = BTreeMap::new();
    let mut words: Vec<usize> = Vec::new();

    for (line_no, line) in BufReader::new(file).lines().enumerate() {
        let line = line.unwrap_or_else(|e| {
            eprintln!("read line {}: {e}", line_no + 1);
            process::exit(1);
        });
        if line.trim().is_empty() {
            continue;
        }
        let v: serde_json::Value = serde_json::from_str(&line).unwrap_or_else(|e| {
            eprintln!("json line {}: {e}", line_no + 1);
            process::exit(1);
        });
        let Some(raw) = v.get("raw").and_then(|x| x.as_str()) else {
            eprintln!("line {}: missing string field `raw`", line_no + 1);
            process::exit(1);
        };
        if raw.trim().is_empty() {
            empty += 1;
            continue;
        }
        rows += 1;

        let outcome = pipeline.run_with(raw, &ctx, Some(&refiner));
        if outcome.report.deterministic_changed {
            determ_changed += 1;
        }
        words.push(word_count(&outcome.text));

        // Re-detect for dominance counts on the same text the pipeline used.
        let signals = detect(&outcome.text, &ctx);
        let would = should_refine(&signals, outcome.report.snippet_expanded, &outcome.text);
        debug_assert_eq!(
            would,
            matches!(outcome.report.refine, RefineOutcome::Accepted)
                || matches!(outcome.report.refine, RefineOutcome::Rejected(_))
        );

        match outcome.report.refine {
            RefineOutcome::Skipped => skipped += 1,
            RefineOutcome::Accepted | RefineOutcome::Rejected(_) => {
                attempted += 1;
                if signals.filler {
                    *signal_hits.entry("filler").or_default() += 1;
                }
                if signals.self_correction {
                    *signal_hits.entry("self_correction").or_default() += 1;
                }
                if signals.enumeration {
                    *signal_hits.entry("enumeration").or_default() += 1;
                }
                if signals.unstructured {
                    *signal_hits.entry("unstructured").or_default() += 1;
                }
                if signals.length {
                    *signal_hits.entry("length").or_default() += 1;
                }
            }
            other => {
                eprintln!("unexpected refine outcome on null refiner: {other:?}");
                process::exit(1);
            }
        }
    }

    words.sort_unstable();
    let pct = |p: usize| -> Option<usize> {
        if words.is_empty() {
            return None;
        }
        let rank = ((p * words.len()).div_ceil(100)).max(1);
        Some(words[rank - 1])
    };

    let decided = skipped + attempted;
    println!("corpus: {path}");
    println!("rows used: {rows} (empty raw skipped: {empty})");
    println!(
        "word count p50 {:?}  p75 {:?}  p90 {:?}  max {:?}",
        pct(50),
        pct(75),
        pct(90),
        words.last()
    );
    println!(
        "deterministic_changed: {determ_changed}/{rows} ({:.1}%)",
        pct_of(determ_changed, rows)
    );
    println!("refine skipped: {skipped}  attempted: {attempted}  decided: {decided}");
    if decided > 0 {
        println!(
            "skip rate: {:.1}%  attempt rate: {:.1}%",
            pct_of(skipped, decided),
            pct_of(attempted, decided)
        );
    }
    println!("signal hits among attempted:");
    if signal_hits.is_empty() {
        println!("  (none)");
    } else {
        for (name, n) in &signal_hits {
            println!("  {name}: {n}/{attempted}");
        }
    }
}

fn pct_of(n: usize, d: usize) -> f64 {
    if d == 0 {
        0.0
    } else {
        100.0 * n as f64 / d as f64
    }
}
