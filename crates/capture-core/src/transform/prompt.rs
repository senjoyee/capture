//! Versioned system prompt for the conditional refine pass (`PRODUCT.md` §7.4.3–7.4.4).
//!
//! A rising validation-rejection rate means the prompt or the model changed. That is only
//! attributable if the prompt carries a version — see §7.4.4.

/// Bump when the system prompt text below changes in a behaviour-affecting way.
pub const PROMPT_VERSION: &str = "1";

/// System instructions sent with every refine call.
///
/// The user message carries the **deterministic** transcript (spec conflict with §7.4.3's
/// "raw transcript" wording — recorded in `DECISIONS.md`, 2026-08-08). Dictionary and
/// snippets have already been applied; the model must not undo them.
pub const SYSTEM_PROMPT: &str = "\
You clean up a short voice-dictation transcript for pasting into an application.

Rules:
- Return ONLY the cleaned text. No preamble, no quotes, no markdown fences, no apology.
- Preserve the user's meaning, names, numbers, URLs, and email addresses exactly.
- Do not undo spelling or phrases the user already fixed upstream.
- Light cleanup only: remove obvious filler, resolve clear self-corrections, tidy list-like \
speech into readable sentences when asked.
- If the text is already fine, return it unchanged.
";
