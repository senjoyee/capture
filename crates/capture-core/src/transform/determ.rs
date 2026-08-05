//! The deterministic pass (§7.4.2): rewrites a transcript with no model and no network.
//!
//! This file holds snippet expansion, and later steps add dictionary correction and the
//! mechanical fixes alongside it. Everything here is a pure function over `&str`.

use super::vocab::{Snippets, edit_distance_within};

/// A cue word shorter than this must match exactly; at or above it, one typo is tolerated.
///
/// The threshold exists because short words are the ones that collide with ordinary
/// speech. At three characters, a one-edit budget puts `sig` within reach of `big`, `six`,
/// `sit` and `dig`, so a snippet would fire on sentences that have nothing to do with it.
const FUZZY_MIN_CHARS: usize = 6;

/// Edit distance tolerated per cue word at or above [`FUZZY_MIN_CHARS`].
const FUZZY_BUDGET: usize = 1;

/// The result of one deterministic rewrite.
///
/// `changed` is set where a rewrite is *applied*, and is deliberately not computed by
/// comparing the output to the input. For snippet expansion it means "a snippet fired",
/// which is not the same thing: a snippet whose expansion happens to equal its cue leaves
/// the text identical, and Step 5 uses this flag to skip the model pass entirely. The user
/// pinned that wording by writing it in their snippet file, and a model must not be handed
/// the chance to paraphrase it. Recomputing the flag from the text would lose exactly that
/// case.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rewrite {
    pub text: String,
    pub changed: bool,
}

/// Expands the user's snippets: type a cue, get the expansion.
///
/// Matching is normalised — lowercased, surrounding punctuation ignored, whitespace runs
/// treated as one break — because the cue is *spoken*, and neither the user's capitalisation
/// nor the transcriber's punctuation should decide whether it fires. The **expansion is
/// inserted exactly as written**: it is the one string in the transcript the user typed
/// themselves rather than said, so nothing here re-cases or re-punctuates it. Sentence
/// capitalisation is a later step's job.
///
/// ## The false-positive guard, which is the whole difficulty
///
/// A cue that fires on ordinary speech silently replaces something the user actually said,
/// and they may not notice until after it lands. Three rules hold it back:
///
/// - **Whole tokens only.** A cue never matches inside a longer word, so `addr` does not
///   fire in the middle of `addressable`.
/// - **Short words must match exactly.** Only cue words of [`FUZZY_MIN_CHARS`] or more
///   tolerate a typo, and then only [`FUZZY_BUDGET`] edit.
/// - **The longest cue at a position wins**, so a two-word cue beats a one-word cue that
///   starts at the same place. Ties go to whichever was defined first in the file.
///
/// **The length rule is applied per word, not to the cue as a whole.** `PHASE4-PLAN.md`
/// Step 2 reads as though a cue's total length decides, and every word then gets a budget.
/// That would let the ten-character cue `my address` fire on the spoken words *"by
/// address"*, which is the exact failure the guard exists to prevent. For a single-word cue
/// — the common case — the two readings are identical.
///
/// ## Known and accepted: a long cue also fires on its own plural
///
/// `meeting` is seven characters, so it tolerates one edit, and `meetings` is one edit
/// away. Dictating *"the meetings ran long"* expands the cue. Recognising an inflection is
/// a different and much larger problem than tolerating a typo, and separating them is not
/// in this step's scope, so this is recorded as behaviour rather than fixed. The test
/// `a_long_cue_also_fires_on_its_own_plural_which_is_known_and_accepted` pins it.
///
/// ## An expansion is never rescanned
///
/// Scanning continues in the *source* text after a matched run, so a cue appearing inside
/// some other snippet's expansion does not expand in turn. Two snippets cannot then trigger
/// each other indefinitely, and what the user wrote as an expansion is what lands.
#[must_use]
pub fn expand_snippets(text: &str, snippets: &Snippets) -> Rewrite {
    if snippets.entries.is_empty() {
        return Rewrite { text: text.to_string(), changed: false };
    }

    // Both sides are normalised once per call rather than once per candidate position:
    // the pass is on the latency path and this is otherwise every token times every
    // snippet, allocating each time.
    let cues: Vec<Vec<String>> = snippets
        .entries
        .iter()
        .map(|entry| normalised_words(&entry.cue))
        .collect();
    let tokens = tokenise(text);

    let mut out = String::with_capacity(text.len());
    let mut copied_to = 0;
    let mut fired = false;
    let mut index = 0;

    while index < tokens.len() {
        let Some((entry, run)) = best_match_at(&tokens[index..], &cues) else {
            index += 1;
            continue;
        };

        // Copy everything up to the first matched word, replace the span the matched words
        // cover, and resume after the last of them. Punctuation attached to either end
        // survives, because the span is the words themselves, not the whole tokens.
        out.push_str(&text[copied_to..tokens[index].start]);
        out.push_str(&snippets.entries[entry].expansion);

        copied_to = tokens[index + run - 1].end;
        index += run;
        fired = true;
    }

    out.push_str(&text[copied_to..]);

    Rewrite { text: out, changed: fired }
}

/// One whitespace-separated word, stripped of the punctuation around it.
///
/// `start` and `end` bracket the stripped word inside the original text, not the token, so
/// a replacement leaves any leading or trailing punctuation where it was.
#[derive(Debug)]
struct Token {
    lowercase: String,
    start: usize,
    end: usize,
}

/// Splits text into tokens, keeping each stripped word's position in the original.
///
/// A token that is entirely punctuation is kept, with an empty word. It can never match a
/// cue, which is the point: it breaks a multi-word run rather than being invisible to it,
/// so `my -- address` does not match the cue `my address` and quietly swallow the dashes.
fn tokenise(text: &str) -> Vec<Token> {
    let mut tokens = Vec::new();
    let mut scanned = 0;

    while let Some(offset) = text[scanned..].find(|c: char| !c.is_whitespace()) {
        let token_start = scanned + offset;
        let rest = &text[token_start..];
        let token = &rest[..rest.find(char::is_whitespace).unwrap_or(rest.len())];

        let word = token.trim_matches(|c: char| !c.is_alphanumeric());
        let start = token_start + (token.len() - token.trim_start_matches(|c: char| !c.is_alphanumeric()).len());

        tokens.push(Token {
            lowercase: word.to_lowercase(),
            start: if word.is_empty() { token_start } else { start },
            end: if word.is_empty() { token_start } else { start + word.len() },
        });

        scanned = token_start + token.len();
    }

    tokens
}

/// Lowercased words of a cue, with surrounding punctuation stripped from each.
fn normalised_words(cue: &str) -> Vec<String> {
    cue.split_whitespace()
        .map(|word| word.trim_matches(|c: char| !c.is_alphanumeric()).to_lowercase())
        .filter(|word| !word.is_empty())
        .collect()
}

/// The best cue match starting at the first of `tokens`, as `(entry index, words matched)`.
///
/// Longest run wins; a tie keeps the earlier entry, matching [`Snippets::parse`]'s rule
/// that the first definition of a cue is the one that counts.
fn best_match_at(tokens: &[Token], cues: &[Vec<String>]) -> Option<(usize, usize)> {
    let mut best: Option<(usize, usize)> = None;

    for (entry, words) in cues.iter().enumerate() {
        if words.is_empty() || words.len() > tokens.len() {
            continue;
        }

        let matched = words
            .iter()
            .zip(tokens)
            .all(|(word, token)| word_matches(word, &token.lowercase));

        if matched && best.is_none_or(|(_, run)| words.len() > run) {
            best = Some((entry, words.len()));
        }
    }

    best
}

/// Whether one spoken word matches one cue word, under the length rule.
fn word_matches(cue_word: &str, spoken: &str) -> bool {
    if cue_word.chars().count() < FUZZY_MIN_CHARS {
        cue_word == spoken
    } else {
        edit_distance_within(cue_word, spoken, FUZZY_BUDGET).is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snippets(text: &str) -> Snippets {
        Snippets::parse(text)
    }

    #[test]
    fn a_cue_on_its_own_expands() {
        let result = expand_snippets("addr", &snippets("addr = 1 High Street"));

        assert_eq!(result.text, "1 High Street");
        assert!(result.changed);
    }

    #[test]
    fn a_cue_expands_in_the_middle_of_a_sentence() {
        let result = expand_snippets("send it to addr today", &snippets("addr = 1 High Street"));

        assert_eq!(result.text, "send it to 1 High Street today");
    }

    #[test]
    fn a_cue_is_matched_whatever_its_capitalisation() {
        let result = expand_snippets("Addr and ADDR", &snippets("addr = 1 High Street"));

        assert_eq!(result.text, "1 High Street and 1 High Street");
    }

    #[test]
    fn the_expansion_is_inserted_exactly_as_the_user_wrote_it() {
        let result = expand_snippets("sig", &snippets("sig = Joyee Sen, SoftwareOne"));

        assert_eq!(result.text, "Joyee Sen, SoftwareOne");
    }

    #[test]
    fn punctuation_attached_to_a_matched_word_survives_the_replacement() {
        let result = expand_snippets("send it to addr, today", &snippets("addr = 1 High Street"));

        assert_eq!(result.text, "send it to 1 High Street, today");
    }

    #[test]
    fn a_cue_never_matches_inside_a_longer_word() {
        let result = expand_snippets("the addressable market", &snippets("addr = 1 High Street"));

        assert_eq!(result.text, "the addressable market");
        assert!(!result.changed);
    }

    #[test]
    fn a_multi_word_cue_matches_a_run_of_words() {
        let result = expand_snippets("my address please", &snippets("my address = 1 High Street"));

        assert_eq!(result.text, "1 High Street please");
    }

    #[test]
    fn a_long_cue_tolerates_one_typo() {
        let result = expand_snippets("my addres please", &snippets("my address = 1 High Street"));

        assert_eq!(result.text, "1 High Street please");
    }

    #[test]
    fn a_short_cue_must_match_exactly() {
        let result = expand_snippets("sog", &snippets("sig = Joyee"));

        assert_eq!(result.text, "sog");
        assert!(!result.changed);
    }

    #[test]
    fn a_short_word_inside_a_long_cue_still_has_to_match_exactly() {
        // The plan's wording would gate on the cue's total length, and `my address` is ten
        // characters, so `by` would be within budget of `my` and ordinary speech would be
        // replaced. The rule is applied per word precisely to stop this.
        let result = expand_snippets("by address please", &snippets("my address = 1 High Street"));

        assert_eq!(result.text, "by address please");
        assert!(!result.changed);
    }

    #[test]
    fn the_longest_cue_wins_where_two_match_at_the_same_place() {
        let result = expand_snippets("my address", &snippets("my = MINE\nmy address = HOME"));

        assert_eq!(result.text, "HOME");
    }

    #[test]
    fn punctuation_between_words_breaks_a_multi_word_run() {
        let result = expand_snippets("my -- address", &snippets("my address = HOME"));

        assert_eq!(result.text, "my -- address");
        assert!(!result.changed);
    }

    #[test]
    fn an_expansion_is_not_rescanned_so_snippets_cannot_chain() {
        let result = expand_snippets("addr", &snippets("addr = ask sig about it\nsig = Joyee"));

        assert_eq!(result.text, "ask sig about it");
    }

    #[test]
    fn the_fired_flag_is_true_even_when_the_expansion_leaves_the_text_identical() {
        // Step 5 skips the model pass on this flag. Deriving it by comparing output to
        // input would report no change here, and a model would then be free to reword
        // text the user pinned.
        let result = expand_snippets("sig", &snippets("sig = sig"));

        assert_eq!(result.text, "sig");
        assert!(result.changed);
    }

    #[test]
    fn a_long_cue_also_fires_on_its_own_plural_which_is_known_and_accepted() {
        // `meetings` is one edit from `meeting`, so the typo budget cannot tell an
        // inflection from a mistype. Recorded as behaviour, not fixed here.
        let result = expand_snippets("the meetings ran long", &snippets("meeting = standup"));

        assert_eq!(result.text, "the standup ran long");
    }

    #[test]
    fn several_snippets_expand_in_one_pass() {
        let result = expand_snippets("addr then sig", &snippets("addr = 1 High Street\nsig = Joyee"));

        assert_eq!(result.text, "1 High Street then Joyee");
    }

    #[test]
    fn an_empty_expansion_removes_the_phrase() {
        // The doubled space it leaves behind is a later step's whitespace fix, not this
        // one's — expansion inserts exactly what the user wrote, including nothing.
        let result = expand_snippets("well you know it works", &snippets("you know = "));

        assert_eq!(result.text, "well  it works");
        assert!(result.changed);
    }

    #[test]
    fn text_is_returned_untouched_when_no_snippets_are_configured() {
        let result = expand_snippets("nothing to do here", &Snippets::default());

        assert_eq!(result.text, "nothing to do here");
        assert!(!result.changed);
    }

    #[test]
    fn ordinary_speech_containing_no_cue_is_left_alone() {
        let result = expand_snippets("can you send that over this afternoon", &snippets("addr = 1 High Street"));

        assert_eq!(result.text, "can you send that over this afternoon");
        assert!(!result.changed);
    }

    #[test]
    fn empty_text_is_valid_and_expands_to_nothing() {
        let result = expand_snippets("", &snippets("addr = 1 High Street"));

        assert_eq!(result.text, "");
        assert!(!result.changed);
    }

    #[test]
    fn a_non_ascii_cue_expands_on_a_word_boundary() {
        let result = expand_snippets("meet at the café tomorrow", &snippets("café = Caffè Nero, Old Street"));

        assert_eq!(result.text, "meet at the Caffè Nero, Old Street tomorrow");
    }
}
