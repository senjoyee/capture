//! Validation gate for refined text (`PRODUCT.md` §7.4.4 / invariant 8).
//!
//! LLM output never reaches the injector unchecked. On any failure, the caller keeps the
//! deterministic text and records which [`Rejection`] fired — silent and fast.

/// Why a refinement was discarded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Rejection {
    /// Output length outside [`LENGTH_RATIO_MIN`]..=[`LENGTH_RATIO_MAX`] of the input.
    LengthRatio,
    /// Model preamble / assistant throat-clearing.
    Preamble,
    /// Quoted or fenced when the input was not.
    Wrapped,
    /// Model refused to help.
    Refusal,
    /// A digit, mid-sentence capital, ALL-CAPS token, URL, or email from the input is gone.
    EntityLost,
}

/// Inclusive length-ratio band (refined chars / input chars).
pub const LENGTH_RATIO_MIN: f64 = 0.5;
pub const LENGTH_RATIO_MAX: f64 = 1.6;

const PREAMBLES: &[&str] = &[
    "here is",
    "here's",
    "sure,",
    "sure ",
    "certainly",
    "of course",
    "i've",
    "i have",
    "as an ai",
];

const REFUSALS: &[&str] = &[
    "i can't",
    "i cannot",
    "i'm unable",
    "i am unable",
    "i'm sorry, but",
    "i am sorry, but",
];

/// Validate refined `output` against deterministic `input`.
pub fn validate(input: &str, output: &str) -> Result<(), Rejection> {
    if !length_ok(input, output) {
        return Err(Rejection::LengthRatio);
    }
    if has_preamble(output) {
        return Err(Rejection::Preamble);
    }
    if newly_wrapped(input, output) {
        return Err(Rejection::Wrapped);
    }
    if has_refusal(output) {
        return Err(Rejection::Refusal);
    }
    if entity_lost(input, output) {
        return Err(Rejection::EntityLost);
    }
    Ok(())
}

fn length_ok(input: &str, output: &str) -> bool {
    let in_len = input.chars().count().max(1) as f64;
    let out_len = output.chars().count() as f64;
    let ratio = out_len / in_len;
    (LENGTH_RATIO_MIN..=LENGTH_RATIO_MAX).contains(&ratio)
}

fn has_preamble(output: &str) -> bool {
    let lower = output.trim_start().to_lowercase();
    PREAMBLES.iter().any(|p| lower.starts_with(p))
}

fn has_refusal(output: &str) -> bool {
    let lower = output.to_lowercase();
    REFUSALS.iter().any(|r| lower.contains(r))
}

fn newly_wrapped(input: &str, output: &str) -> bool {
    let out = output.trim();
    let inn = input.trim();
    let out_quoted = is_quoted(out);
    let out_fenced = is_fenced(out);
    if !out_quoted && !out_fenced {
        return false;
    }
    if out_quoted && is_quoted(inn) {
        return false;
    }
    if out_fenced && is_fenced(inn) {
        return false;
    }
    true
}

fn is_quoted(s: &str) -> bool {
    (s.starts_with('"') && s.ends_with('"') && s.len() >= 2)
        || (s.starts_with('\u{201c}') && s.ends_with('\u{201d}'))
}

fn is_fenced(s: &str) -> bool {
    s.starts_with("```") && s.ends_with("```")
}

fn entity_lost(input: &str, output: &str) -> bool {
    let out_lower = output.to_lowercase();
    entities(input).into_iter().any(|ent| !out_lower.contains(&ent.to_lowercase()))
}

/// Digits runs, mid-sentence Capitals, ALL-CAPS tokens, crude URL/email shapes.
fn entities(text: &str) -> Vec<String> {
    let mut out = Vec::new();

    let mut digit_run = String::new();
    for ch in text.chars() {
        if ch.is_ascii_digit() {
            digit_run.push(ch);
        } else if !digit_run.is_empty() {
            out.push(std::mem::take(&mut digit_run));
        }
    }
    if !digit_run.is_empty() {
        out.push(digit_run);
    }

    let mut first_word = true;
    for token in text.split_whitespace() {
        let trimmed = token.trim_matches(|c: char| {
            !c.is_alphanumeric() && !matches!(c, '@' | '.' | '-' | '_' | '/' | ':')
        });
        if trimmed.is_empty() {
            first_word = false;
            continue;
        }

        if trimmed.contains('@') && trimmed.contains('.') {
            out.push(trimmed.to_owned());
        } else if trimmed.contains("://") || trimmed.starts_with("www.") {
            out.push(trimmed.to_owned());
        } else if trimmed.len() >= 2
            && trimmed.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
            && trimmed.chars().any(|c| c.is_ascii_uppercase())
        {
            out.push(trimmed.to_owned());
        } else if !first_word {
            let mut chars = trimmed.chars();
            if let Some(first) = chars.next() {
                if first.is_uppercase() && chars.any(|c| c.is_lowercase()) {
                    out.push(trimmed.to_owned());
                }
            }
        }
        first_word = false;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_faithful_cleanup_passes() {
        assert!(validate(
            "um the deploy finished thanks",
            "The deploy finished. Thanks."
        )
        .is_ok());
    }

    #[test]
    fn truncation_is_length_ratio() {
        assert_eq!(
            validate("one two three four five six seven eight nine ten", "ok"),
            Err(Rejection::LengthRatio)
        );
    }

    #[test]
    fn hallucinated_expansion_is_length_ratio() {
        let input = "short";
        let output = "x".repeat(20);
        assert_eq!(validate(input, &output), Err(Rejection::LengthRatio));
    }

    #[test]
    fn preamble_is_rejected() {
        let input = "the deploy finished successfully this afternoon thanks everyone";
        assert_eq!(
            validate(input, "Here is the cleaned text for you now thanks"),
            Err(Rejection::Preamble)
        );
        assert_eq!(
            validate(input, "Sure, the deploy finished successfully this afternoon"),
            Err(Rejection::Preamble)
        );
    }

    #[test]
    fn refusal_is_rejected() {
        let input = "please summarise the quarterly notes for the team";
        assert_eq!(
            validate(input, "I can't help with that kind of request today"),
            Err(Rejection::Refusal)
        );
    }

    #[test]
    fn new_wrapping_is_rejected_but_already_quoted_input_may_stay_quoted() {
        assert_eq!(
            validate("hello world", "\"hello world\""),
            Err(Rejection::Wrapped)
        );
        assert_eq!(
            validate("hello world", "```hello world```"),
            Err(Rejection::Wrapped)
        );
        assert!(validate("\"hello world\"", "\"hello world\"").is_ok());
    }

    #[test]
    fn a_changed_number_is_entity_lost() {
        assert_eq!(
            validate("Meet at 3pm for the call", "Meet at 4pm for the call"),
            Err(Rejection::EntityLost)
        );
    }

    #[test]
    fn a_dropped_name_is_entity_lost() {
        assert_eq!(
            validate("Ask Sarah about the plan", "Ask someone about the plan"),
            Err(Rejection::EntityLost)
        );
    }

    #[test]
    fn a_mangled_url_is_entity_lost() {
        assert_eq!(
            validate(
                "See https://example.com/docs for detail",
                "See https://example.org/docs for detail"
            ),
            Err(Rejection::EntityLost)
        );
    }

    #[test]
    fn an_email_must_survive() {
        assert_eq!(
            validate("mail jane.doe@contoso.com please", "mail the team please"),
            Err(Rejection::EntityLost)
        );
    }

    #[test]
    fn all_caps_tokens_must_survive() {
        assert_eq!(
            validate("Restart the SAP service now", "Restart the service now"),
            Err(Rejection::EntityLost)
        );
    }

    #[test]
    fn preamble_plus_valid_body_still_fails_on_preamble() {
        assert_eq!(
            validate(
                "the server is healthy today",
                "Certainly the server is healthy today"
            ),
            Err(Rejection::Preamble)
        );
    }

    #[test]
    fn echoed_instruction_shaped_as_preamble_fails() {
        assert_eq!(
            validate("clean this up", "I've cleaned this up"),
            Err(Rejection::Preamble)
        );
    }

    #[test]
    fn the_length_ratio_band_matches_the_plan_start_values() {
        assert!((LENGTH_RATIO_MIN - 0.5).abs() < f64::EPSILON);
        assert!((LENGTH_RATIO_MAX - 1.6).abs() < f64::EPSILON);
    }
}
