//! Phase 4: turn a raw transcript into polished text (`PRODUCT.md` §7.4).
//!
//! `.ai-workflow/DECISIONS.md`, 2026-08-05, splits Phase 4 into a deterministic half and a
//! model half. This module is **4a, the deterministic half** (§7.4.2): snippet expansion,
//! dictionary correction, and mechanical fixes — pure Rust, no network call, no new
//! dependency. **4b, the conditional model pass (§7.4.3), is not authorised** and nothing
//! in this module calls a model or depends on one existing.
//!
//! This step lays the foundation the rest of 4a is built on: the data types for a personal
//! [`Vocabulary`] and for [`Snippets`], plus [`edit_distance`] for the fuzzy matching later
//! steps need. No transcript is transformed yet — the pipeline entry point that reads these
//! types and actually rewrites a transcript arrives in a later step.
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

mod determ;
mod vocab;

pub use determ::{MechanicalPolicy, Rewrite, correct_terms, expand_snippets, mechanical_fixes};
pub use vocab::{Snippet, Snippets, Term, Vocabulary, edit_distance, edit_distance_within};
