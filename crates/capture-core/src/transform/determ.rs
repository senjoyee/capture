//! The deterministic pass (§7.4.2): rewrites a transcript with no model and no network.
//!
//! This file holds snippet expansion and dictionary correction; a later step adds the
//! mechanical fixes alongside them. Everything here is a pure function over `&str`.

use super::vocab::{Snippets, Vocabulary, edit_distance_within};

/// A cue word shorter than this must match exactly; at or above it, one typo is tolerated.
///
/// The threshold exists because short words are the ones that collide with ordinary
/// speech. At three characters, a one-edit budget puts `sig` within reach of `big`, `six`,
/// `sit` and `dig`, so a snippet would fire on sentences that have nothing to do with it.
const FUZZY_MIN_CHARS: usize = 6;

/// Edit distance tolerated per cue word at or above [`FUZZY_MIN_CHARS`].
const FUZZY_BUDGET: usize = 1;

/// A span shorter than this is never corrected, however close a term looks.
///
/// This is the guard that stops the dictionary rewriting ordinary speech. A user whose
/// word list holds `IT` — their own IT department — would otherwise see every spoken *it*
/// become *IT*. The floor is absolute, with no exception for a span that already matches a
/// term exactly, because the exact matches are precisely the dangerous ones: `it` really
/// is `IT` ignoring case.
///
/// **Stated cost:** a term of three characters or fewer can never be reached, so an
/// acronym like `AWS` is not case-corrected. Losing that is much cheaper than corrupting
/// every sentence containing a two-letter word.
const CORRECT_MIN_CHARS: usize = 4;

/// A term of at most this many characters tolerates [`CORRECT_TIGHT_BUDGET`] edits.
const CORRECT_TIGHT_TERM_CHARS: usize = 6;

/// A term of at most this many characters tolerates [`CORRECT_MEDIUM_BUDGET`] edits.
const CORRECT_MEDIUM_TERM_CHARS: usize = 10;

/// Edits tolerated for a term of at most [`CORRECT_TIGHT_TERM_CHARS`] characters.
const CORRECT_TIGHT_BUDGET: usize = 1;

/// Edits tolerated for a term of at most [`CORRECT_MEDIUM_TERM_CHARS`] characters.
const CORRECT_MEDIUM_BUDGET: usize = 2;

/// Edits tolerated for a term longer than [`CORRECT_MEDIUM_TERM_CHARS`] characters.
const CORRECT_LOOSE_BUDGET: usize = 3;

/// Words a term may have and still be matched. Longer terms are ignored for now.
const CORRECT_MAX_TERM_WORDS: usize = 2;

/// Consecutive spoken words considered as one span.
const CORRECT_MAX_SPAN_WORDS: usize = 2;

/// Edits tolerated when the span and the term disagree about the number of words.
///
/// One edit is exactly one space inserted or deleted, which is the whole phenomenon this
/// allows for: a transcriber writing `software one` for `SoftwareOne`, or `datalake` for
/// `Data Lake`. Anything looser reaches ordinary speech — at two edits the term
/// `SoftwareOne` fires on the phrase *"software our"*, which is a perfectly good sentence.
const CORRECT_JOIN_SPLIT_BUDGET: usize = 1;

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

/// Restores the user's spelling of terms the transcriber got wrong.
///
/// A span of spoken words is replaced by a term from the user's [`Vocabulary`] only when
/// every one of four conditions holds. Each exists to stop a specific way this can go
/// wrong, and a wrong correction is invisible — the user finds out by reading text that has
/// already landed in their document.
///
/// - **The span is at least [`CORRECT_MIN_CHARS`] characters.** See that constant for the
///   `IT`/*it* case it prevents.
/// - **The term is close enough**, on a ladder that gets stricter the shorter the term is:
///   [`CORRECT_TIGHT_BUDGET`] edits up to [`CORRECT_TIGHT_TERM_CHARS`] characters,
///   [`CORRECT_MEDIUM_BUDGET`] up to [`CORRECT_MEDIUM_TERM_CHARS`], and
///   [`CORRECT_LOOSE_BUDGET`] above.
/// - **Exactly one term is that close.** Two candidates means the correction would be a
///   guess, and guessing silently is worse than leaving the word alone.
/// - **The term's own spelling wins**, capitals included — `Kubernetes`, not `kubernetes`.
///   That is the whole point of keeping a word list.
///
/// ## An exact match is not a guess
///
/// A term matching the span exactly, ignoring case, wins outright rather than counting
/// towards the tie. Without that, a list holding both `iPhone` and `iPhones` would leave
/// the spoken *iphone* uncorrected, because a second term sits one edit away. Two terms
/// matching *exactly* is still a tie — `iPhone` and `IPhone` differ only in case, and
/// nothing here can tell which one was meant.
///
/// A span already spelled exactly like its term, case included, is left untouched and does
/// not set `changed`.
///
/// ## Split and joined names
///
/// The most common real failure is not a typo but a misplaced space: `SoftwareOne` heard as
/// *"software one"*, or `Data Lake` heard as *"datalake"*. So a two-word span is compared
/// against one-word terms and vice versa — but with the much tighter
/// [`CORRECT_JOIN_SPLIT_BUDGET`], because that comparison reaches into ordinary speech
/// where a same-shape comparison does not.
///
/// Terms of more than [`CORRECT_MAX_TERM_WORDS`] words are ignored, as the plan defers
/// them. The longest span at a position wins; a span whose words are separated by anything
/// other than whitespace is not a span at all, so `data, lake` keeps its comma instead of
/// having it swallowed by a replacement.
///
/// ## Known and accepted: a one-edit correction can hit a real word
///
/// A term of `Slack` puts the ordinary word *stack* one edit away, so *"the stack trace"*
/// becomes *"the Slack trace"*. Telling a mistranscription from a real word needs a
/// dictionary of ordinary English, which is a new dependency and a different problem. The
/// tie rule and the length floor narrow this; they do not close it. Pinned by the test
/// `a_correction_can_fire_on_an_ordinary_word_which_is_known_and_accepted`, and the
/// thresholds above are named constants so that evidence can retune them.
#[must_use]
pub fn correct_terms(text: &str, vocab: &Vocabulary) -> Rewrite {
    // Normalised once per call, not once per span: this is on the latency path and the
    // loop below is every span times every term.
    let terms: Vec<(usize, NormalisedTerm)> = vocab
        .terms
        .iter()
        .enumerate()
        .filter_map(|(entry, term)| normalised_term(&term.text).map(|term| (entry, term)))
        .collect();

    if terms.is_empty() {
        return Rewrite { text: text.to_string(), changed: false };
    }

    let tokens = tokenise(text);

    let mut out = String::with_capacity(text.len());
    let mut copied_to = 0;
    let mut corrected = false;
    let mut index = 0;

    while index < tokens.len() {
        let Some((entry, run)) = best_correction_at(text, &tokens[index..], &terms) else {
            index += 1;
            continue;
        };

        let (start, end) = (tokens[index].start, tokens[index + run - 1].end);
        index += run;

        // Already spelled the way the user writes it. Skipping keeps `changed` honest and
        // costs nothing, since the untouched text is copied out with everything else.
        if &text[start..end] == vocab.terms[entry].text.as_str() {
            continue;
        }

        out.push_str(&text[copied_to..start]);
        out.push_str(&vocab.terms[entry].text);

        copied_to = end;
        corrected = true;
    }

    out.push_str(&text[copied_to..]);

    Rewrite { text: out, changed: corrected }
}

/// A term reduced to what matching compares against: lowercased words, one space between.
struct NormalisedTerm {
    text: String,
    words: usize,
    chars: usize,
}

/// Normalises one term, or `None` if it is empty or longer than the supported word count.
fn normalised_term(text: &str) -> Option<NormalisedTerm> {
    let words = normalised_words(text);

    if words.is_empty() || words.len() > CORRECT_MAX_TERM_WORDS {
        return None;
    }

    let text = words.join(" ");

    Some(NormalisedTerm { chars: text.chars().count(), words: words.len(), text })
}

/// The correction for the span starting at the first of `tokens`, as `(term, words)`.
///
/// The longest span wins, matching the rule snippet expansion already follows. A tie at the
/// longer span falls through to the shorter one rather than abandoning the position: the
/// tie says only that *those two words* are ambiguous together.
fn best_correction_at(
    text: &str,
    tokens: &[Token],
    terms: &[(usize, NormalisedTerm)],
) -> Option<(usize, usize)> {
    for run in (1..=CORRECT_MAX_SPAN_WORDS.min(tokens.len())).rev() {
        let Some(span) = span_text(text, &tokens[..run]) else {
            continue;
        };

        if let Some(entry) = unique_term_for(&span, run, terms) {
            return Some((entry, run));
        }
    }

    None
}

/// The lowercased words of a span joined by one space, or `None` if this is not a span.
///
/// Two things disqualify one. A token that is entirely punctuation has no word to match,
/// and anything other than whitespace between two words means they are not adjacent — the
/// comma in `data, lake` sits in that gap, and a replacement spanning both words would
/// delete it silently.
fn span_text(text: &str, tokens: &[Token]) -> Option<String> {
    if tokens.iter().any(|token| token.lowercase.is_empty()) {
        return None;
    }

    if tokens
        .windows(2)
        .any(|pair| !text[pair[0].end..pair[1].start].chars().all(char::is_whitespace))
    {
        return None;
    }

    Some(tokens.iter().map(|token| token.lowercase.as_str()).collect::<Vec<_>>().join(" "))
}

/// The one term correcting this span, or `None` where there is no candidate or several.
fn unique_term_for(span: &str, span_words: usize, terms: &[(usize, NormalisedTerm)]) -> Option<usize> {
    let span_chars = span.chars().count();

    if span_chars < CORRECT_MIN_CHARS {
        return None;
    }

    let (mut exact, mut exact_count) = (None, 0);
    let (mut near, mut near_count) = (None, 0);

    for (entry, term) in terms {
        let budget = if term.words == span_words {
            correction_budget(term.chars.min(span_chars))
        } else {
            CORRECT_JOIN_SPLIT_BUDGET
        };

        let Some(distance) = edit_distance_within(span, &term.text, budget) else {
            continue;
        };

        if distance == 0 {
            (exact, exact_count) = (Some(*entry), exact_count + 1);
        } else {
            (near, near_count) = (Some(*entry), near_count + 1);
        }
    }

    match (exact_count, near_count) {
        (1, _) => exact,
        (0, 1) => near,
        _ => None,
    }
}

/// Edits tolerated at this many characters. Shorter words are held tighter.
///
/// Callers pass the **shorter** of the term and the span, which is a deliberate tightening
/// of `PHASE4-PLAN.md` Step 3 — it keys the ladder on the term's length alone. Read that
/// way, the eleven-character term `SoftwareOne` gets three edits, and the ordinary word
/// *software* is exactly three edits away, so *"the software our team uses"* would be
/// rewritten. The two readings differ only when the span is shorter than the term, which is
/// the one direction that puts a common short word inside a long term's reach. Pinned by
/// `a_short_word_is_not_absorbed_into_a_much_longer_term`.
fn correction_budget(term_chars: usize) -> usize {
    if term_chars <= CORRECT_TIGHT_TERM_CHARS {
        CORRECT_TIGHT_BUDGET
    } else if term_chars <= CORRECT_MEDIUM_TERM_CHARS {
        CORRECT_MEDIUM_BUDGET
    } else {
        CORRECT_LOOSE_BUDGET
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

    fn vocabulary(text: &str) -> Vocabulary {
        Vocabulary::parse(text)
    }

    #[test]
    fn a_mistranscribed_term_is_corrected_to_the_users_spelling() {
        let result = correct_terms("we deployed to kubernets today", &vocabulary("Kubernetes"));

        assert_eq!(result.text, "we deployed to Kubernetes today");
        assert!(result.changed);
    }

    #[test]
    fn the_terms_own_casing_wins_even_where_the_letters_were_already_right() {
        let result = correct_terms("i work at softwareone", &vocabulary("SoftwareOne"));

        assert_eq!(result.text, "i work at SoftwareOne");
        assert!(result.changed);
    }

    #[test]
    fn a_word_already_spelled_like_its_term_is_left_alone() {
        let result = correct_terms("Kubernetes is fine", &vocabulary("Kubernetes"));

        assert_eq!(result.text, "Kubernetes is fine");
        assert!(!result.changed);
    }

    #[test]
    fn a_word_below_the_length_floor_is_never_corrected() {
        // The floor is what stops a word list holding `IT` rewriting every spoken `it`.
        let result = correct_terms("it is broken", &vocabulary("IT"));

        assert_eq!(result.text, "it is broken");
        assert!(!result.changed);
    }

    #[test]
    fn a_term_below_the_length_floor_can_never_be_reached() {
        // The stated cost of the floor: a short acronym is not case-corrected.
        let result = correct_terms("we moved to aws", &vocabulary("AWS"));

        assert_eq!(result.text, "we moved to aws");
    }

    #[test]
    fn a_shorter_word_demands_a_closer_match() {
        // Appended characters make each distance exactly the number of characters added,
        // so these assert the ladder itself rather than an arguable alignment.
        let short = vocabulary("Azure");
        assert_eq!(correct_terms("azurex", &short).text, "Azure");
        assert_eq!(correct_terms("azurexy", &short).text, "azurexy");

        let medium = vocabulary("Kubernetes");
        assert_eq!(correct_terms("kubernetesxy", &medium).text, "Kubernetes");
        assert_eq!(correct_terms("kubernetesxyz", &medium).text, "kubernetesxyz");

        let long = vocabulary("Elasticsearch");
        assert_eq!(correct_terms("elasticsearchxyz", &long).text, "Elasticsearch");
        assert_eq!(correct_terms("elasticsearchwxyz", &long).text, "elasticsearchwxyz");
    }

    #[test]
    fn a_tie_between_two_terms_leaves_the_word_alone() {
        // One edit from each of two names. Correcting would be guessing which colleague.
        let result = correct_terms("ask lansen about it", &vocabulary("Jansen\nHansen"));

        assert_eq!(result.text, "ask lansen about it");
        assert!(!result.changed);
    }

    #[test]
    fn an_exact_match_beats_a_near_one_so_it_is_not_a_tie() {
        let result = correct_terms("ask jansen about it", &vocabulary("Jansen\nHansen"));

        assert_eq!(result.text, "ask Jansen about it");
    }

    #[test]
    fn two_terms_differing_only_in_case_are_a_tie_because_nothing_can_choose() {
        let result = correct_terms("my iphone again", &vocabulary("iPhone\nIPhone"));

        assert_eq!(result.text, "my iphone again");
        assert!(!result.changed);
    }

    #[test]
    fn the_case_tie_is_what_blocks_it_and_not_something_else() {
        // The control for the test above: with one spelling, the same words do correct. A
        // test asserting text is unchanged passes just as well when nothing fired at all.
        let result = correct_terms("my iphone again", &vocabulary("iPhone"));

        assert_eq!(result.text, "my iPhone again");
    }

    #[test]
    fn a_two_word_term_is_corrected_as_one_unit() {
        let result = correct_terms("the data lake is full", &vocabulary("Data Lake"));

        assert_eq!(result.text, "the Data Lake is full");
    }

    #[test]
    fn the_longest_span_wins_where_a_short_term_also_matches() {
        let result = correct_terms("data lake", &vocabulary("Data\nData Lake"));

        assert_eq!(result.text, "Data Lake");
    }

    #[test]
    fn a_term_of_more_than_two_words_is_ignored_for_now() {
        // A usable term sits beside it so this exercises the per-term filter. With only
        // the long term the vocabulary would be empty and the early return would pass the
        // test without the filter ever running.
        let result = correct_terms(
            "azure kubernetes service",
            &vocabulary("Kubernetes\nAzure Kubernetes Service"),
        );

        assert_eq!(result.text, "azure Kubernetes service");
    }

    #[test]
    fn a_name_the_transcriber_split_in_two_is_joined_up() {
        let result = correct_terms("i work at software one", &vocabulary("SoftwareOne"));

        assert_eq!(result.text, "i work at SoftwareOne");
    }

    #[test]
    fn a_name_the_transcriber_ran_together_is_split_apart() {
        let result = correct_terms("the datalake is full", &vocabulary("Data Lake"));

        assert_eq!(result.text, "the Data Lake is full");
    }

    #[test]
    fn a_short_word_is_not_absorbed_into_a_much_longer_term() {
        // `software` is three edits from `softwareone`, which the plan's ladder would allow
        // for an eleven-character term. Keying the ladder on the shorter of the two is what
        // keeps this ordinary sentence intact.
        let result = correct_terms("the software our team uses", &vocabulary("SoftwareOne"));

        assert_eq!(result.text, "the software our team uses");
        assert!(!result.changed);
    }

    #[test]
    fn punctuation_between_two_words_is_not_swallowed_by_a_phrase_correction() {
        // The tokens bracket the words, so the comma sits in the gap between them. A
        // replacement spanning both would delete it and quietly change the meaning.
        let result = correct_terms("the data, lake was flooded", &vocabulary("Data Lake"));

        assert_eq!(result.text, "the data, lake was flooded");
        assert!(!result.changed);
    }

    #[test]
    fn punctuation_around_a_corrected_word_survives() {
        let result = correct_terms("on kubernets, yes", &vocabulary("Kubernetes"));

        assert_eq!(result.text, "on Kubernetes, yes");
    }

    #[test]
    fn a_longer_word_that_merely_contains_a_term_is_left_alone() {
        let result = correct_terms("the slackness of it", &vocabulary("Slack"));

        assert_eq!(result.text, "the slackness of it");
        assert!(!result.changed);
    }

    #[test]
    fn a_correction_can_fire_on_an_ordinary_word_which_is_known_and_accepted() {
        // `stack` is one edit from `Slack`, and nothing here knows English. Telling a
        // mistranscription from a real word needs a lexicon this step does not have.
        let result = correct_terms("read the stack trace", &vocabulary("Slack"));

        assert_eq!(result.text, "read the Slack trace");
    }

    #[test]
    fn correction_counts_characters_not_bytes() {
        let result = correct_terms("meet at the cafe tomorrow", &vocabulary("Café"));

        assert_eq!(result.text, "meet at the Café tomorrow");
    }

    #[test]
    fn several_words_are_corrected_in_one_pass() {
        let result = correct_terms("run kubernets on azore", &vocabulary("Kubernetes\nAzure"));

        assert_eq!(result.text, "run Kubernetes on Azure");
    }

    #[test]
    fn ordinary_speech_near_no_term_is_untouched() {
        let result = correct_terms("can you send that over this afternoon", &vocabulary("Kubernetes"));

        assert_eq!(result.text, "can you send that over this afternoon");
        assert!(!result.changed);
    }

    #[test]
    fn text_is_returned_untouched_when_no_vocabulary_is_configured() {
        let result = correct_terms("nothing to do here", &Vocabulary::default());

        assert_eq!(result.text, "nothing to do here");
        assert!(!result.changed);
    }

    #[test]
    fn empty_text_is_valid_and_corrects_to_nothing() {
        let result = correct_terms("", &vocabulary("Kubernetes"));

        assert_eq!(result.text, "");
        assert!(!result.changed);
    }
}
