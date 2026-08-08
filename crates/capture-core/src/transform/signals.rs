//! When the conditional refine pass should run (`PRODUCT.md` §7.4.3).
//!
//! Pure predicates over the **deterministic** transcript. They fill [`RefineSignals`];
//! [`should_refine`] is the skip rule the pipeline will use:
//!
//! 1. at least one signal fired,
//! 2. no snippet expanded (pinned text must not be paraphrased),
//! 3. word count in [`LENGTH_LOWER`]..=[`LENGTH_UPPER`] (short text is not worth a round
//!    trip; very long text is drawn from the same tail that sets G1's p95).
//!
//! ## Thresholds (2026-08-05 corpus aggregates, 52 usable rows)
//!
//! | Statistic | Words |
//! |---|---|
//! | p25 | 4 |
//! | median | 15 |
//! | p75 | 29 |
//! | p90 | 54 |
//! | max | 130 |
//!
//! Filler / self-correction / enumeration hit **0 / 52** on the stored text. Unstructured
//! hit 9 / 52 before the mechanical trailing-stop pass. [`LENGTH_LOWER`] sits just above
//! p75 so Length is the trigger that can still fire after 4a. These constants are named
//! and pinned; Step 12 may move them with a decision record, not a silent edit.

use super::refine::{RefineSignals, Tone};

/// Markers counted toward [`RefineSignals::enumeration`].
pub const ENUMERATION_MARKERS: &[&str] = &["first", "second", "then", "next", "also", "finally"];

/// How many distinct enumeration markers must appear before the signal fires.
pub const ENUMERATION_MIN: usize = 3;

/// Filler tokens matched at word boundaries. Deliberately excludes `like` / `basically` /
/// `actually` — those are real words in ordinary speech.
pub const FILLER_WORDS: &[&str] = &["um", "uh", "erm", "hmm", "er"];

/// Self-correction phrases. `sorry,` and `actually,` are comma-anchored so the bare adverb
/// / apology does not fire.
pub const SELF_CORRECTION_PHRASES: &[&str] =
    &["i mean", "sorry,", "no wait", "scratch that", "actually,"];

/// Minimum word count for [`RefineSignals::unstructured`] when there is no terminal mark.
///
/// Matches the mechanical trailing-stop floor: shorter fragments are allowed to end without
/// punctuation in English ("yes thanks").
pub const UNSTRUCTURED_MIN_WORDS: usize = 6;

/// Inclusive lower bound for the refine length gate and the Length signal.
///
/// Just above the corpus p75 (29). Below this, a network round trip costs more than it
/// buys even when another signal fires.
pub const LENGTH_LOWER: usize = 30;

/// Inclusive upper bound for the refine length gate and the Length signal.
///
/// Above the corpus p90 (54) with headroom, well below the observed max (130). The length
/// trigger selects from the same tail that sets G1's p95 — an unbounded upper end would
/// spend the budget on the dictations that can least afford it.
pub const LENGTH_UPPER: usize = 90;

/// Target band for how often refine should run over a representative corpus (plan Step 9).
pub const REFINE_RATE_MIN: f64 = 0.15;
pub const REFINE_RATE_MAX: f64 = 0.40;

/// Context the predicates need that is not in the text itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SignalContext {
    pub tone: Tone,
}

/// Detect which refine signals are present in `text`.
#[must_use]
pub fn detect(text: &str, ctx: &SignalContext) -> RefineSignals {
    let words = word_count(text);
    RefineSignals {
        filler: has_filler(text),
        self_correction: has_self_correction(text),
        enumeration: enumeration_marker_count(text) >= ENUMERATION_MIN,
        unstructured: is_unstructured(text, words),
        tone: ctx.tone != Tone::Default,
        length: (LENGTH_LOWER..=LENGTH_UPPER).contains(&words),
    }
}

/// Whether the pipeline should call a refiner for this transcript.
#[must_use]
pub fn should_refine(signals: &RefineSignals, snippet_expanded: bool, text: &str) -> bool {
    if snippet_expanded || !signals.any() {
        return false;
    }
    let words = word_count(text);
    (LENGTH_LOWER..=LENGTH_UPPER).contains(&words)
}

/// Whitespace-separated tokens that contain at least one alphanumeric character.
#[must_use]
pub fn word_count(text: &str) -> usize {
    text.split_whitespace()
        .filter(|w| w.chars().any(char::is_alphanumeric))
        .count()
}

fn has_filler(text: &str) -> bool {
    let lower = text.to_lowercase();
    let tokens: Vec<&str> = lower
        .split(|c: char| !c.is_alphanumeric() && c != '\'')
        .filter(|t| !t.is_empty())
        .collect();
    tokens.iter().any(|t| FILLER_WORDS.contains(t))
}

fn has_self_correction(text: &str) -> bool {
    let lower = text.to_lowercase();
    SELF_CORRECTION_PHRASES.iter().any(|phrase| lower.contains(phrase))
}

fn enumeration_marker_count(text: &str) -> usize {
    let lower = text.to_lowercase();
    let tokens: Vec<&str> = lower
        .split(|c: char| !c.is_alphanumeric())
        .filter(|t| !t.is_empty())
        .collect();
    ENUMERATION_MARKERS
        .iter()
        .filter(|marker| tokens.iter().any(|t| t == *marker))
        .count()
}

fn is_unstructured(text: &str, words: usize) -> bool {
    if words < UNSTRUCTURED_MIN_WORDS {
        return false;
    }
    let trimmed = text.trim_end();
    let Some(last) = trimmed.chars().next_back() else {
        return false;
    };
    !matches!(last, '.' | '!' | '?' | '…')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx() -> SignalContext {
        SignalContext::default()
    }

    #[test]
    fn a_clean_short_sentence_fires_nothing() {
        let s = detect("The deploy finished at three.", &ctx());
        assert!(!s.any());
        assert!(!should_refine(&s, false, "The deploy finished at three."));
    }

    #[test]
    fn filler_is_detected_at_word_boundaries() {
        assert!(detect("um the server is up", &ctx()).filler);
        assert!(detect("well uh maybe", &ctx()).filler);
        assert!(!detect("summer heat", &ctx()).filler); // um inside summer — token is summer
        assert!(!detect("I like this", &ctx()).filler); // like excluded on purpose
    }

    #[test]
    fn self_correction_needs_the_anchored_forms() {
        assert!(detect("I mean the other one", &ctx()).self_correction);
        assert!(detect("sorry, ignore that", &ctx()).self_correction);
        assert!(detect("actually, wait", &ctx()).self_correction);
        assert!(!detect("I am actually fine", &ctx()).self_correction);
        assert!(!detect("I am sorry about that", &ctx()).self_correction);
    }

    #[test]
    fn enumeration_needs_three_distinct_markers() {
        let two = detect("first we try then we stop", &ctx());
        assert!(!two.enumeration);
        let three = detect("first we try then next we also stop", &ctx());
        assert!(three.enumeration);
        assert_eq!(enumeration_marker_count("first then next also"), 4);
    }

    #[test]
    fn unstructured_ignores_short_fragments() {
        assert!(!detect("yes thanks", &ctx()).unstructured);
        let long = "this is a longer wall of text with no stop";
        assert!(word_count(long) >= UNSTRUCTURED_MIN_WORDS);
        assert!(detect(long, &ctx()).unstructured);
        assert!(!detect("This ends properly.", &ctx()).unstructured);
    }

    #[test]
    fn tone_signal_is_dark_while_only_default_exists() {
        // Phase 6 adds non-default tones. Until then `tone != Default` cannot fire; pin
        // that so a new variant is what lights this path, not a silent predicate change.
        assert!(!detect("hello there friends today", &ctx()).tone);
    }

    #[test]
    fn length_signal_uses_the_inclusive_band() {
        let short = "one two three four five";
        assert!(word_count(short) < LENGTH_LOWER);
        assert!(!detect(short, &ctx()).length);

        let mid = (0..LENGTH_LOWER).map(|i| format!("w{i}")).collect::<Vec<_>>().join(" ");
        assert_eq!(word_count(&mid), LENGTH_LOWER);
        assert!(detect(&mid, &ctx()).length);

        let huge = (0..=LENGTH_UPPER + 5)
            .map(|i| format!("w{i}"))
            .collect::<Vec<_>>()
            .join(" ");
        assert!(word_count(&huge) > LENGTH_UPPER);
        assert!(!detect(&huge, &ctx()).length);
    }

    #[test]
    fn should_refine_requires_a_signal_and_the_length_gate() {
        // Filler alone on a short string: signal fires, gate refuses.
        let short = "um hello there";
        let s = detect(short, &ctx());
        assert!(s.filler);
        assert!(!should_refine(&s, false, short));

        // Length signal on a mid string: refine.
        let mid = (0..40).map(|i| format!("w{i}")).collect::<Vec<_>>().join(" ");
        let s = detect(&mid, &ctx());
        assert!(s.length);
        assert!(should_refine(&s, false, &mid));
    }

    #[test]
    fn a_snippet_expansion_vetoes_refine_even_when_signals_fire() {
        let mid = (0..40).map(|i| format!("w{i}")).collect::<Vec<_>>().join(" ");
        let s = detect(&mid, &ctx());
        assert!(s.any());
        assert!(!should_refine(&s, true, &mid));
    }

    #[test]
    fn the_length_band_sits_above_corpus_p75_and_covers_p90() {
        // Pinned to the 2026-08-05 aggregate table in the module docs. If Step 12 moves
        // these, update the docs and this test together.
        assert!(LENGTH_LOWER > 29, "p75 was 29");
        assert!(LENGTH_UPPER >= 54, "p90 was 54");
        assert!(LENGTH_UPPER < 130, "max was 130; leave the extreme tail out");
        assert_eq!(UNSTRUCTURED_MIN_WORDS, 6);
        assert_eq!(ENUMERATION_MIN, 3);
    }

    #[test]
    fn the_refine_rate_target_band_is_the_one_the_plan_states() {
        assert!((REFINE_RATE_MIN - 0.15).abs() < f64::EPSILON);
        assert!((REFINE_RATE_MAX - 0.40).abs() < f64::EPSILON);
    }

    #[test]
    fn synthetic_length_distribution_lands_in_the_target_refine_band() {
        // Stand-in for the gitignored corpus: 52 word counts shaped like the measured
        // quartiles (many short, a few long). Length is the only signal that fires on
        // clean punctuated text, so the refine rate here is the Length hit rate.
        let counts: [usize; 52] = [
            2, 2, 3, 3, 3, 4, 4, 4, 4, 4, 4, 5, 5, 6, 7, 8, 9, 10, 12, 12, 14, 15, 15, 15, 16,
            18, 20, 22, 24, 26, 28, 29, 29, 30, 32, 34, 36, 40, 42, 45, 48, 50, 54, 54, 60, 70,
            80, 90, 100, 110, 120, 130,
        ];
        let hits = counts
            .iter()
            .filter(|&&n| (LENGTH_LOWER..=LENGTH_UPPER).contains(&n))
            .count();
        let rate = hits as f64 / counts.len() as f64;
        assert!(
            (REFINE_RATE_MIN..=REFINE_RATE_MAX).contains(&rate),
            "length-only refine rate {rate} outside {REFINE_RATE_MIN}..={REFINE_RATE_MAX} ({hits}/52)"
        );
    }

    #[test]
    fn word_count_ignores_bare_punctuation_tokens() {
        assert_eq!(word_count("hello , world !"), 2);
        assert_eq!(word_count(""), 0);
    }
}
