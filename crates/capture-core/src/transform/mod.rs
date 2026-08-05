//! Phase 4: turn a raw transcript into polished text (`PRODUCT.md` §7.4).
//!
//! `.ai-workflow/DECISIONS.md`, 2026-08-05, splits Phase 4 into a deterministic half and a
//! model half. This module is **4a, the deterministic half** (§7.4.2): snippet expansion,
//! dictionary correction, and mechanical fixes — pure Rust, no network call, no new
//! dependency. **4b, the conditional model pass (§7.4.3), is not authorised** and nothing
//! in this module calls a model or depends on one existing.
//!
//! [`Pipeline`] is the entry point. Everything else here is either the data it holds — a
//! personal [`Vocabulary`] and a set of [`Snippets`] — or the [`Report`] it hands back.
//!
//! ## Why the types live here and reading a file does not
//!
//! Persistence and the settings UI are Phase 6 (`PRODUCT.md` §8.2), but Phase 4 needs this
//! data now. So the **types** live in `capture-core` — what Phase 6's settings struct will
//! eventually hold — while **reading** any file from disk is left to the caller. Phase 6
//! then replaces the caller, not the type.
//!
//! There is direct precedent for this split: `capture-overlay/examples/dictate.rs` (around
//! line 527) hardcodes a preview-app list with a comment explaining it belongs in Phase 6
//! settings and is only inline because there is no settings store yet. This module applies
//! the same split to vocabulary and snippets, one phase earlier.
//!
//! Charter invariant 15 also requires it: `capture-core` has no UI dependency, and reading
//! `%APPDATA%`, a settings path, or any environment variable is the front end's job, not
//! the core's — see the parse functions' own docs for what that rules out here.
//!
//! ## What is deliberately not built yet
//!
//! `PHASE4-PLAN.md` Step 5 also specifies a `refiner` field, a `signals` field on the
//! report, and a `ctx` argument to [`Pipeline::run`]. **None of the three is built**, and
//! the reason is the same for all of them: their contents are decided by steps that have
//! not run. `SignalSet`'s thresholds come out of Step 9's measurement and `Rejection`'s
//! variants out of Step 10's adversarial tests, so a placeholder written now is a guess
//! that a later step deletes. A missing type is honest; a wrong one gets built on.
//!
//! [`RefineOutcome`] is the exception and is built now, because 4a does settle it: the
//! answer in 4a is always [`RefineOutcome::Disabled`], and having the field present means
//! 4b widens an enum rather than changing the shape of every report. Its `Rejected` variant
//! is left out for the reason above — it would have to carry a `Rejection`.
//!
//! Recorded in `DECISIONS.md`, 2026-08-05, "The pipeline entry point".

mod determ;
mod vocab;

pub use determ::MechanicalPolicy;
pub use vocab::{Snippet, Snippets, Term, Vocabulary, edit_distance, edit_distance_within};

/// What the deterministic pass is allowed to do.
///
/// One field, holding [`MechanicalPolicy`] rather than copying its switch up to this level.
/// Snippet expansion and dictionary correction have no switches because they are driven
/// entirely by the user's own files: an empty word list already means "do not correct".
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Policy {
    /// Passed straight through to the mechanical pass.
    pub mechanical: MechanicalPolicy,
}

/// What happened to the conditional model pass (§7.4.3).
///
/// In 4a the answer is always [`RefineOutcome::Disabled`] — there is no refiner to call.
/// The enum exists now so that 4b adds variants to a field that is already being reported
/// and recorded, rather than changing the shape of [`Report`] after the harness reads it.
///
/// **`Rejected` is deliberately absent.** `PHASE4-PLAN.md` Step 5 lists it as
/// `Rejected(Rejection)`, and `Rejection`'s variants are the output of Step 10. Adding a
/// variant later costs a match arm inside this crate; guessing its payload now costs a
/// migration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefineOutcome {
    /// No refiner configured. The only 4a answer.
    Disabled,
    /// A refiner exists, and the triggers said this transcript did not need it.
    Skipped,
    /// A refinement was made and passed validation.
    Accepted,
    /// The deadline expired. The deterministic text is what lands.
    TimedOut,
    /// The call failed. The deterministic text is what lands.
    Failed,
}

/// What one run of the pipeline did, for diagnostics and for 4b's trigger rules.
///
/// Constructed only by [`Pipeline::run`] — deliberately not [`Default`], because a report
/// that nobody produced would still claim, plausibly and wrongly, that refining was
/// disabled and nothing changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    /// Any of the three deterministic stages did something, **[`Self::snippet_expanded`]
    /// included**. The two are not independent: a snippet firing sets both.
    ///
    /// **This is not "the output differs from the input".** Each stage sets its own flag
    /// where it applies a rewrite, and the mechanical stage deliberately does not count
    /// whitespace tidying: collapsing a double space is invisible to the user and would
    /// make this flag true on nearly every dictation, which costs it its meaning. See
    /// `mechanical_fixes` for the full reasoning.
    pub deterministic_changed: bool,

    /// A snippet fired. Broken out of [`Self::deterministic_changed`], not excluded from it.
    ///
    /// It has its own field because Step 9 reads it as a **veto** rather than as one more
    /// reason to act: an expansion is text the user typed in their own snippet file rather
    /// than said, so a transcript containing one is never sent to a model, whatever else
    /// its signals say. `deterministic_changed` alone cannot serve — it does not say
    /// whether the change was a pinned expansion or a sentence capital.
    ///
    /// Reads "a snippet fired", not "the text changed". A snippet whose expansion equals
    /// its cue leaves the text identical and still sets this, which is the point: the
    /// wording is pinned either way.
    pub snippet_expanded: bool,

    /// What happened to the model pass. Always [`RefineOutcome::Disabled`] in 4a.
    pub refine: RefineOutcome,
}

/// The finished text, and the record of how it got that way.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outcome {
    /// What to preview and inject. §5.4 requires those to be the same string.
    pub text: String,
    pub report: Report,
}

/// Runs the deterministic passes over a raw transcript, in order.
///
/// Owns its data rather than borrowing it. The plan's `Option<&dyn TextRefiner>` field
/// would make this `Pipeline<'a>`, and that lifetime spreads to everything holding one —
/// paid in full, in 4a, for a field that is always `None`.
///
/// ## The order, and why it is not adjustable
///
/// Snippets, then dictionary, then mechanical. Each stage depends on the one before:
///
/// 1. **Snippets first**, because a cue is matched against what was *said*. Running any
///    tidying first would change the words the cue is looking for.
/// 2. **Dictionary second**, because restoring a spelling needs the final choice of words,
///    and because the mechanical stage uses the word list to decide what not to capitalise.
/// 3. **Mechanical last**, on the finished text, because the trailing full stop is a
///    judgement about the whole transcript and the earlier stages can still change it.
///
/// ## Recorded behaviour: the later stages reach inside a snippet expansion
///
/// An expansion is the one part of a transcript the user typed rather than said, and
/// `expand_snippets` inserts it exactly as written. **The two stages after it do not treat
/// it as special.** A lowercase expansion at the start of a transcript gains a capital, a
/// double space inside one is collapsed, indentation on its second line is dropped, and a
/// word inside it that is one edit from a vocabulary term is rewritten.
///
/// This is accepted rather than fixed. Protecting the expanded spans means carrying byte
/// ranges through three rewriting passes and remapping them in each, which is a change to
/// four functions that 29 tests currently pin, for harm that is mostly invisible: the
/// capital pass already leaves alone any word holding a capital anywhere, so a deliberately
/// cased expansion survives, and paragraph breaks inside an expansion survive too.
/// Indentation is the one visible loss. Pinned by the tests named for each case below, so
/// that a future change here is a decision and not a surprise.
#[derive(Debug, Clone, Default)]
pub struct Pipeline {
    /// The user's personal dictionary. Empty means "correct nothing".
    pub vocab: Vocabulary,
    /// The user's snippet table. Empty means "expand nothing".
    pub snippets: Snippets,
    pub policy: Policy,
}

impl Pipeline {
    /// Transforms one raw transcript.
    ///
    /// Takes no context argument. `PHASE4-PLAN.md` Step 5 gives `run` a `ctx`, but nothing
    /// in 4a reads one, and adding it now would mean building one at both of the
    /// `dictate.rs` call sites that Step 6 already flags as this phase's drift hazard. The
    /// argument arrives with the step that reads it.
    #[must_use]
    pub fn run(&self, raw: &str) -> Outcome {
        let expanded = determ::expand_snippets(raw, &self.snippets);
        let corrected = determ::correct_terms(&expanded.text, &self.vocab);
        let tidied = determ::mechanical_fixes(&corrected.text, &self.vocab, self.policy.mechanical);

        Outcome {
            text: tidied.text,
            report: Report {
                deterministic_changed: expanded.changed || corrected.changed || tidied.changed,
                snippet_expanded: expanded.changed,
                refine: RefineOutcome::Disabled,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pipeline(vocab: &str, snippets: &str) -> Pipeline {
        Pipeline {
            vocab: Vocabulary::parse(vocab),
            snippets: Snippets::parse(snippets),
            policy: Policy::default(),
        }
    }

    // The common path in 4a: the user has configured neither file, so both are empty.

    #[test]
    fn an_empty_pipeline_leaves_clean_text_alone() {
        let outcome = pipeline("", "").run("The deployment finished at four o'clock.");

        assert_eq!(outcome.text, "The deployment finished at four o'clock.");
        assert!(!outcome.report.deterministic_changed);
        assert!(!outcome.report.snippet_expanded);
    }

    #[test]
    fn an_empty_pipeline_still_tidies_what_needs_tidying() {
        let outcome = pipeline("", "").run("the deployment finished at four o'clock");

        assert_eq!(outcome.text, "The deployment finished at four o'clock.");
        assert!(outcome.report.deterministic_changed);
    }

    #[test]
    fn empty_text_stays_empty() {
        let outcome = pipeline("", "").run("");

        assert_eq!(outcome.text, "");
        assert!(!outcome.report.deterministic_changed);
    }

    // Ordering. Each of these fails if the two stages named swap.

    #[test]
    fn snippets_run_before_the_capital_so_the_expansion_is_what_gets_capitalised() {
        // Were it the other way round, the capital would land on the cue and be thrown away
        // with it — the cue is matched case-insensitively, so the expansion would still fire.
        let outcome = pipeline("", "sig = kind regards, joyee").run("sig");

        assert_eq!(outcome.text, "Kind regards, joyee");
    }

    #[test]
    fn the_dictionary_runs_before_the_capital_so_a_restored_term_keeps_its_spelling() {
        let outcome = pipeline("kubectl", "").run("kubctl apply the manifest now please");

        // Corrected, then left lowercase at the sentence start because the word list wins.
        assert_eq!(outcome.text, "kubectl apply the manifest now please.");
        assert!(outcome.report.deterministic_changed);
    }

    // The report.

    #[test]
    fn a_snippet_firing_is_reported_on_both_flags() {
        let outcome = pipeline("", "addr = 1 High Street").run("addr");

        assert!(outcome.report.snippet_expanded);
        assert!(outcome.report.deterministic_changed);
    }

    #[test]
    fn a_change_with_no_snippet_is_reported_on_one_flag_only() {
        let outcome = pipeline("", "addr = 1 High Street").run("the meeting is at three");

        assert_eq!(outcome.text, "The meeting is at three");
        assert!(outcome.report.deterministic_changed);
        assert!(!outcome.report.snippet_expanded);
    }

    #[test]
    fn tidying_whitespace_alone_does_not_report_a_change() {
        // Step 4's rule, carried through the pipeline: a flag that is true on every
        // dictation tells Step 9's trigger rules nothing.
        let outcome = pipeline("", "").run("Two  spaces.");

        assert_eq!(outcome.text, "Two spaces.");
        assert!(!outcome.report.deterministic_changed);
    }

    #[test]
    fn the_model_pass_is_disabled_in_4a() {
        let outcome = pipeline("", "").run("anything at all");

        assert_eq!(outcome.report.refine, RefineOutcome::Disabled);
    }

    // The policy reaches the stage that owns it.

    #[test]
    fn spoken_punctuation_can_be_switched_off_through_the_policy() {
        let mut pipeline = pipeline("", "");
        pipeline.policy.mechanical.spoken_punctuation = false;

        let outcome = pipeline.run("first item new line second item");

        assert_eq!(outcome.text, "First item new line second item.");
    }

    #[test]
    fn a_defaulted_policy_inherits_the_mechanical_default_rather_than_false() {
        // Three derives deep: Pipeline -> Policy -> MechanicalPolicy's *manual* Default.
        // Deriving Default on MechanicalPolicy instead would silently flip this to false
        // and switch spoken punctuation off for every caller that uses `..default()`.
        assert!(Policy::default().mechanical.spoken_punctuation);
        assert!(Pipeline::default().policy.mechanical.spoken_punctuation);
    }

    #[test]
    fn spoken_punctuation_is_on_by_default() {
        let outcome = pipeline("", "").run("first item new line second item");

        assert_eq!(outcome.text, "First item\nsecond item");
    }

    // Recorded behaviour: the later stages reach inside a snippet expansion. See the
    // `Pipeline` docs for why this is pinned rather than fixed.

    #[test]
    fn the_mechanical_pass_reaches_inside_a_snippet_expansion() {
        let outcome = pipeline("", "sig = kind regards, joyee").run("sig");

        // The user wrote a lowercase k in their snippet file and gets a capital one.
        assert_eq!(outcome.text, "Kind regards, joyee");
    }

    #[test]
    fn the_dictionary_reaches_inside_a_snippet_expansion() {
        let outcome = pipeline("kubectl", "deploy = ship it with kubctl").run("deploy");

        // A misspelling the user typed themselves is silently repaired.
        assert_eq!(outcome.text, "Ship it with kubectl");
    }

    #[test]
    fn a_deliberately_cased_expansion_survives() {
        // Why the capital pass is not the disaster it sounds like: any word already holding
        // a capital is left alone, so a product name in an expansion is safe.
        let outcome = pipeline("", "co = iPhone support").run("co");

        assert_eq!(outcome.text, "iPhone support");
    }

    /// A pipeline holding one snippet built directly, not parsed.
    ///
    /// The two tests below need a multi-line expansion, and **the file format cannot
    /// express one** — it is one `cue = expansion` per line, so a line break ends the
    /// entry. That is pinned in `vocab.rs` by
    /// `an_expansion_cannot_contain_a_line_break_which_is_a_format_limit`. Phase 6's
    /// settings store is where an email signature becomes writable; these tests say what
    /// the pipeline will do to one when it does, so that the answer is known in advance
    /// rather than discovered by a user whose signature arrives flattened.
    fn pipeline_with_expansion(cue: &str, expansion: &str) -> Pipeline {
        Pipeline {
            snippets: Snippets {
                entries: vec![Snippet { cue: cue.to_string(), expansion: expansion.to_string() }],
            },
            ..Pipeline::default()
        }
    }

    #[test]
    fn a_paragraph_break_inside_an_expansion_survives() {
        let outcome = pipeline_with_expansion("sig", "Regards\n\nJoyee").run("sig");

        assert_eq!(outcome.text, "Regards\n\nJoyee");
    }

    #[test]
    fn indentation_inside_an_expansion_is_flattened_which_is_known_and_accepted() {
        let outcome = pipeline_with_expansion("addr", "Flat 3\n  High Street").run("addr");

        // The one visible loss. Fixing it means tracking byte ranges through three passes.
        assert_eq!(outcome.text, "Flat 3\nHigh Street");
    }

    // All three stages at once, on the shape a real dictation takes.

    #[test]
    fn a_realistic_dictation_runs_every_stage() {
        let outcome = pipeline("kubectl\nSoftwareOne", "sig = thanks, joyee")
            .run("i restarted it with kubctl for software one new paragraph sig");

        // Every stage is visible: the snippet fired, both terms were restored, "new
        // paragraph" became a break, the break opened a sentence, and the length earned a
        // full stop. `kubectl` staying lowercase is the word list beating the capital pass.
        assert_eq!(outcome.text, "I restarted it with kubectl for SoftwareOne\n\nThanks, joyee.");
        assert!(outcome.report.deterministic_changed);
        assert!(outcome.report.snippet_expanded);
    }
}
