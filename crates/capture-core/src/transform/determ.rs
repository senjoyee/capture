//! The deterministic pass (§7.4.2): rewrites a transcript with no model and no network.
//!
//! This file holds snippet expansion, dictionary correction and the mechanical fixes.
//! Everything here is a pure function over `&str`.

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

/// Words a transcript needs before a missing full stop is added at the end.
///
/// **Measured, not guessed** (`.ai-workflow/DECISIONS.md`, 2026-08-05). Of the prototype's
/// 52 dictations, nine ended with no terminal punctuation, at lengths
/// `[2, 3, 3, 9, 14, 22, 54, 71, 93]`. Three of the nine are five words or fewer — *"yes
/// thanks"* is correct English and a full stop there is a defect, not a fix. The gap between
/// three and nine is clean, so the floor sits at six with no real case on the boundary.
/// Re-measure before changing it; do not re-guess it.
const MECHANICAL_TRAILING_STOP_MIN_WORDS: usize = 6;

/// A spoken punctuation word after one of these is ordinary speech, not a command.
///
/// *"a comma splice"*, *"the period was long"*, *"your colon"*. This guard is **not** in
/// `PHASE4-PLAN.md` Step 4 — see [`mechanical_fixes`] for why it was added and what it does
/// not do. It carries the non-terminators on its own: for a terminator the
/// next-word-capitalised rule already blocks the same phrases, so nothing here depends on it.
const MECHANICAL_DETERMINERS: &[&str] = &[
    "a", "an", "the", "this", "that", "these", "those", "no", "one", "each", "every", "any",
    "some", "my", "your", "our", "their", "its", "his", "her",
];

/// One spoken punctuation command: the words said, and the mark they become.
struct SpokenMark {
    /// Lowercased words, in order. A phrase matches only as whole adjacent tokens.
    words: &'static [&'static str],
    mark: &'static str,
    /// Whether the mark ends a sentence, which is what puts it behind the stricter guard.
    terminator: bool,
}

/// The spoken punctuation `PHASE4-PLAN.md` Step 4 lists, longest phrase first.
///
/// Longest first because the first match at a position is taken, so a two-word phrase must
/// be tried before any one-word phrase that could start at the same place.
///
/// Aliases are added only with evidence. *"exclamation point"* and *"semi colon"* are still
/// absent — they were never observed. **`newline`** was: the Phase 4a harness demo (2026-08-08)
/// showed Azure writing the one-word form when the pause between *new* and *line* was short,
/// so leaving it out made the command look broken for the common case.
const SPOKEN_PUNCTUATION: &[SpokenMark] = &[
    SpokenMark { words: &["full", "stop"], mark: ".", terminator: true },
    SpokenMark { words: &["question", "mark"], mark: "?", terminator: true },
    SpokenMark { words: &["exclamation", "mark"], mark: "!", terminator: true },
    SpokenMark { words: &["new", "paragraph"], mark: "\n\n", terminator: false },
    SpokenMark { words: &["new", "line"], mark: "\n", terminator: false },
    SpokenMark { words: &["newline"], mark: "\n", terminator: false },
    SpokenMark { words: &["period"], mark: ".", terminator: true },
    SpokenMark { words: &["comma"], mark: ",", terminator: false },
    SpokenMark { words: &["colon"], mark: ":", terminator: false },
    SpokenMark { words: &["semicolon"], mark: ";", terminator: false },
];

/// Marks that end a sentence, so the next word starts one.
const SENTENCE_ENDS: [char; 3] = ['.', '!', '?'];

/// Words whose full stop is part of the word, not the end of a sentence.
///
/// Without this, *"apples etc. and pears"* becomes *"apples etc. And pears"* — a **corruption**,
/// in a pass that is only defensible because its failures are misses. The guard costs a missed
/// capital where one of these genuinely ends a sentence, which is the harmless direction.
///
/// Stored without the trailing stop, because the tokeniser strips it: `e.g.` arrives here as
/// `e.g`. The list is deliberately short — `no` is excluded, since *"No. 5"* is followed by a
/// digit that is never capitalised anyway, so including it would buy nothing and cost misses
/// after the ordinary word *no*.
const MECHANICAL_ABBREVIATIONS: &[&str] = &["etc", "e.g", "i.e", "vs", "approx", "cf", "al"];

/// Marks that attach to the word in front of them, with no space between.
const HUGS_PREVIOUS_WORD: [char; 6] = [',', '.', ';', ':', '!', '?'];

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
/// themselves rather than said, so nothing *here* re-cases or re-punctuates it.
///
/// **That promise is this function's alone, and the pipeline does not extend it.** Read
/// [`crate::transform::Pipeline`] before relying on it: the two stages that run after this
/// one see a plain string with no record of which part of it was expanded, so they treat an
/// expansion like any other words. A lowercase expansion at the start of a transcript gains
/// a sentence capital. That is recorded behaviour, not an oversight.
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

/// What the mechanical fixes are allowed to do. Everything defaults on.
///
/// Only the ambiguous conversion has a switch, because it is the only one that can replace a
/// word the user actually said. Step 5 owns the wider `Policy` and will hold one of these.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MechanicalPolicy {
    /// Turn spoken punctuation words into marks. Off leaves *"comma"* as the word it is.
    pub spoken_punctuation: bool,
}

impl Default for MechanicalPolicy {
    fn default() -> Self {
        MechanicalPolicy { spoken_punctuation: true }
    }
}

/// Tidies a transcript: spoken punctuation, whitespace, capitals, a final full stop.
///
/// Four passes in order, because each depends on the one before it. Spoken punctuation runs
/// first so the marks it inserts create the sentence boundaries the capital pass looks for;
/// the whitespace pass then pulls those marks against the word in front of them; capitals
/// come next; the trailing full stop is decided last, on the finished text.
///
/// `changed` is set by a conversion, a capital letter, or an added full stop — **not by
/// whitespace alone**. Collapsing a double space is invisible to the user and would make the
/// flag true on nearly every dictation, which would cost Step 5's report its only meaning.
///
/// ## Spoken punctuation, and the guard that may make it inert
///
/// *"period"*, *"comma"* and *"colon"* are ordinary English words, so converting one
/// silently deletes something the user said. Three rules hold that back:
///
/// - **The word must fill its whole token**, whitespace to whitespace. `"period."` and
///   `(comma)` are left alone; quoting or punctuating a word is a sign it is being named
///   rather than commanded.
/// - **Not after a determiner** — see [`MECHANICAL_DETERMINERS`].
/// - **A terminator must also be at the end of the text or followed by a capitalised word.**
///   This is `PHASE4-PLAN.md` Step 4's rule, kept as written.
///
/// **State honestly what that last rule costs.** It is anti-correlated with need: a
/// transcriber that writes out the word *"period"* is very likely not capitalising the next
/// word either, and the rule then blocks the conversion in exactly the case it is wanted.
/// The failure is a miss, never a corruption, which is the right way round — but do not
/// claim from anything measured so far that terminators work. **The prototype's 52
/// dictations contain none of these nine phrases at all**, so that corpus cannot settle the
/// rule; the plan's `--record-transcripts` flag collects the data that can. `new line` and
/// `new paragraph` are not terminators and are unaffected, which is why Step 6's
/// demonstration uses one of those.
///
/// ## Known and accepted: *colon* is also a body part
///
/// The determiner guard catches *"a colon"* and *"the colon"*, but not *"colon cancer"*,
/// which becomes *": cancer"*. Separating the noun from the command needs to know what the
/// sentence is about, which is a model's job and not this pass's. The switch in
/// [`MechanicalPolicy`] exists for the user this bites. Pinned by
/// `a_punctuation_word_used_as_a_noun_can_still_convert_which_is_known_and_accepted`.
///
/// ## Capitals: the user's own spelling always wins
///
/// A word is left alone if it is spelled exactly like the first word of one of their
/// [`Vocabulary`] terms, or if it already holds a capital anywhere. Without the first rule
/// this pass would quietly undo the pass before it — dictionary correction restores
/// `kubectl`, and a sentence-start capital turns it into `Kubectl`, so the word list loses.
/// It compares the **first word** of a term, not the whole term, or a two-word term like
/// `git rebase` would leave its `git` unprotected.
///
/// A single line break does **not** start a new sentence; a paragraph break does. Dictating
/// a list of items should not capitalise every one of them, and not capitalising is the
/// choice that never alters a word the user said.
#[must_use]
pub fn mechanical_fixes(text: &str, vocab: &Vocabulary, policy: MechanicalPolicy) -> Rewrite {
    let (text, converted) = if policy.spoken_punctuation {
        convert_spoken_punctuation(text)
    } else {
        (text.to_string(), false)
    };

    let text = normalise_whitespace(&text);
    let (text, capitalised) = capitalise_sentences(&text, vocab);
    let (text, stopped) = add_trailing_stop(&text);

    Rewrite { text, changed: converted || capitalised || stopped }
}

/// Replaces spoken punctuation phrases with their marks. See [`mechanical_fixes`].
fn convert_spoken_punctuation(text: &str) -> (String, bool) {
    let tokens = tokenise(text);

    let mut out = String::with_capacity(text.len());
    let mut copied_to = 0;
    let mut converted = false;
    let mut index = 0;

    while index < tokens.len() {
        let Some(mark) = spoken_mark_at(text, &tokens, index) else {
            index += 1;
            continue;
        };

        let run = mark.words.len();
        out.push_str(&text[copied_to..tokens[index].start]);
        out.push_str(mark.mark);

        // Skip punctuation the transcriber stuck on the last word of the phrase
        // (`new line,` → break, not `break` + leftover comma). Measured 2026-08-08:
        // Azure wrote `Milk, new line, eggs.` for a short pause between the two words.
        copied_to = skip_trailing_punctuation(text, tokens[index + run - 1].end);
        index += run;
        converted = true;
    }

    out.push_str(&text[copied_to..]);

    (out, converted)
}

/// The spoken punctuation starting at `index`, if every guard allows the conversion.
fn spoken_mark_at(text: &str, tokens: &[Token], index: usize) -> Option<&'static SpokenMark> {
    let after_determiner = index
        .checked_sub(1)
        .is_some_and(|previous| is_determiner(&tokens[previous].lowercase));

    if after_determiner {
        return None;
    }

    SPOKEN_PUNCTUATION.iter().find(|mark| {
        let Some(phrase) = tokens.get(index..index + mark.words.len()) else {
            return false;
        };

        // Multi-word commands (`new line`) match on the words alone. So does `newline`:
        // it is a command word, not ordinary English, and Azure writes it with list commas
        // (`newline,`) the same way. The stand-alone guard stays on single-word marks that
        // are also real words (`period`, `comma`): `"period."` / `(comma)` must stay speech.
        let spoken = phrase.iter().zip(mark.words).all(|(token, word)| {
            &token.lowercase == word
                && (mark.words.len() > 1
                    || mark.mark.contains('\n')
                    || stands_alone(text, token))
        });

        spoken && (!mark.terminator || starts_a_sentence_after(text, tokens, index + phrase.len()))
    })
}

/// Advances past punctuation glued to a just-converted phrase (`line,` / `newline.`).
///
/// Stops at whitespace or an alphanumeric so the next word is left for later passes.
fn skip_trailing_punctuation(text: &str, mut end: usize) -> usize {
    for ch in text[end..].chars() {
        if ch.is_whitespace() || ch.is_alphanumeric() {
            break;
        }
        end += ch.len_utf8();
    }
    end
}

/// Whether this is a determiner, which makes the word after it speech rather than a command.
fn is_determiner(word: &str) -> bool {
    MECHANICAL_DETERMINERS.contains(&word)
}

/// Whether the word fills its whole whitespace-delimited token, with nothing attached.
fn stands_alone(text: &str, token: &Token) -> bool {
    !token.lowercase.is_empty()
        && text[..token.start].chars().next_back().is_none_or(char::is_whitespace)
        && text[token.end..].chars().next().is_none_or(char::is_whitespace)
}

/// Whether a terminator here would be followed by the start of a sentence.
///
/// End of the text counts. Otherwise the next word must be capitalised — the transcriber
/// treating it as a new sentence is the only evidence available that the user meant the
/// mark rather than the word.
fn starts_a_sentence_after(text: &str, tokens: &[Token], next: usize) -> bool {
    match tokens.get(next) {
        None => true,
        Some(token) => text[token.start..token.end].chars().next().is_some_and(char::is_uppercase),
    }
}

/// Collapses whitespace runs, drops the space before a hugging mark, trims the ends.
///
/// Trailing line breaks are kept where trailing spaces are not. A break is there because the
/// user asked for one out loud, and deleting an explicit command is worse than an unwanted
/// blank line. [`add_trailing_stop`] therefore has to insert its full stop before them.
fn normalise_whitespace(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut scanned = 0;

    while let Some(offset) = text[scanned..].find(|c: char| !c.is_whitespace()) {
        let start = scanned + offset;
        let rest = &text[start..];
        let end = start + rest.find(char::is_whitespace).unwrap_or(rest.len());
        let chunk = &text[start..end];

        if !out.is_empty() {
            out.push_str(separator_before(&text[scanned..start], chunk));
        }
        out.push_str(chunk);

        scanned = end;
    }

    let tail = &text[scanned..];
    if !out.is_empty() && tail.contains('\n') {
        out.push_str(line_breaks(tail));
    }

    out
}

/// What one whitespace run between two chunks collapses to.
fn separator_before(gap: &str, next: &str) -> &'static str {
    if gap.contains('\n') {
        line_breaks(gap)
    } else if next.starts_with(HUGS_PREVIOUS_WORD) {
        ""
    } else {
        " "
    }
}

/// One break, or a paragraph break where the run held two or more.
fn line_breaks(gap: &str) -> &'static str {
    if gap.matches('\n').count() >= 2 { "\n\n" } else { "\n" }
}

/// Capitalises the first word of the text and of each sentence after it.
fn capitalise_sentences(text: &str, vocab: &Vocabulary) -> (String, bool) {
    let tokens = tokenise(text);
    let protected: Vec<&str> = vocab
        .terms
        .iter()
        .filter_map(|term| term.text.split_whitespace().next())
        .collect();

    let mut out = String::with_capacity(text.len());
    let mut copied_to = 0;
    let mut capitalised = false;

    for (index, token) in tokens.iter().enumerate() {
        let opens = match index.checked_sub(1) {
            None => true,
            Some(previous) => {
                let gap = &text[tokens[previous].end..token.start];
                let ends_sentence = gap.contains(SENTENCE_ENDS)
                    && !is_abbreviation(&tokens[previous].lowercase, gap);

                ends_sentence || gap.contains("\n\n")
            }
        };

        let word = &text[token.start..token.end];
        if !opens || word.chars().any(char::is_uppercase) || protected.contains(&word) {
            continue;
        }

        let Some(first) = word.chars().next().filter(|c| c.is_lowercase()) else {
            continue;
        };

        out.push_str(&text[copied_to..token.start]);
        out.extend(first.to_uppercase());

        copied_to = token.start + first.len_utf8();
        capitalised = true;
    }

    out.push_str(&text[copied_to..]);

    (out, capitalised)
}

/// Whether the stop after this word belongs to the word. See [`MECHANICAL_ABBREVIATIONS`].
///
/// Only a stop directly against the word counts. A gap of `" ."` is a floating mark, and a
/// gap holding `!` or `?` ends a sentence whatever the word in front of it was.
fn is_abbreviation(word: &str, gap: &str) -> bool {
    gap.starts_with('.') && MECHANICAL_ABBREVIATIONS.contains(&word)
}

/// Adds the full stop a long transcript is missing at the end.
///
/// Only after a letter or a digit: text already ending in a mark of any kind is left alone,
/// so a closing bracket or a comma never grows a stop after it. See
/// [`MECHANICAL_TRAILING_STOP_MIN_WORDS`] for why short text is skipped.
fn add_trailing_stop(text: &str) -> (String, bool) {
    let Some(last) = text.rfind(|c: char| !c.is_whitespace()) else {
        return (text.to_string(), false);
    };

    let ends_in_word = text[last..].chars().next().is_some_and(char::is_alphanumeric);
    let words = text.split_whitespace().filter(|word| word.chars().any(char::is_alphanumeric));

    if !ends_in_word || words.count() < MECHANICAL_TRAILING_STOP_MIN_WORDS {
        return (text.to_string(), false);
    }

    let end = last + text[last..].chars().next().map_or(0, char::len_utf8);
    (format!("{}.{}", &text[..end], &text[end..]), true)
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

    // ---- mechanical fixes -------------------------------------------------------------

    /// Every fix on, no word list. The word list only ever protects a word from a capital,
    /// so the tests that care about it build their own.
    fn mechanical(text: &str) -> Rewrite {
        mechanical_fixes(text, &vocabulary(""), MechanicalPolicy::default())
    }

    #[test]
    fn a_spoken_comma_becomes_a_mark_against_the_word_in_front_of_it() {
        let result = mechanical("hello comma world");

        assert_eq!(result.text, "Hello, world");
        assert!(result.changed);
    }

    #[test]
    fn a_spoken_period_at_the_end_of_the_text_becomes_a_full_stop() {
        assert_eq!(mechanical("that is all period").text, "That is all.");
    }

    #[test]
    fn a_spoken_period_converts_when_the_next_word_is_capitalised() {
        assert_eq!(mechanical("done period Then we left").text, "Done. Then we left");
    }

    #[test]
    fn a_spoken_period_before_a_lowercase_word_is_left_as_the_word_it_is() {
        // The guard the plan asks for, and the one that may make terminators inert: a
        // transcriber writing out "period" is unlikely to capitalise what follows.
        assert_eq!(mechanical("spoke period then left").text, "Spoke period then left");
    }

    #[test]
    fn a_punctuation_word_after_a_determiner_stays_speech() {
        assert_eq!(mechanical("fix the comma here").text, "Fix the comma here");
    }

    #[test]
    fn a_punctuation_word_with_anything_attached_to_it_is_left_alone() {
        assert_eq!(mechanical("he wrote comma, there").text, "He wrote comma, there");
    }

    #[test]
    fn new_line_becomes_a_line_break_without_starting_a_sentence() {
        assert_eq!(mechanical("milk new line eggs").text, "Milk\neggs");
    }

    #[test]
    fn new_line_still_converts_when_the_transcriber_adds_list_commas() {
        // The shape Azure wrote in the Phase 4a demo (2026-08-08). The stand-alone guard
        // on every word blocked this; multi-word phrases no longer require it, and the
        // comma stuck to `line` is consumed with the phrase.
        assert_eq!(mechanical("Milk, new line, eggs.").text, "Milk,\neggs.");
    }

    #[test]
    fn newline_as_one_word_also_becomes_a_line_break() {
        assert_eq!(mechanical("milk newline eggs").text, "Milk\neggs");
    }

    #[test]
    fn newline_with_a_trailing_comma_still_converts() {
        assert_eq!(mechanical("Milk, newline, eggs.").text, "Milk,\neggs.");
    }

    #[test]
    fn new_paragraph_becomes_a_blank_line_and_does_start_a_sentence() {
        assert_eq!(mechanical("done new paragraph thanks").text, "Done\n\nThanks");
    }

    #[test]
    fn a_two_word_terminator_phrase_converts_at_the_end_of_the_text() {
        assert_eq!(mechanical("are you sure question mark").text, "Are you sure?");
    }

    #[test]
    fn a_colon_and_a_semicolon_both_convert() {
        assert_eq!(mechanical("steps colon do it semicolon then that").text, "Steps: do it; then that");
    }

    #[test]
    fn the_policy_switch_turns_spoken_punctuation_off() {
        let policy = MechanicalPolicy { spoken_punctuation: false };
        let result = mechanical_fixes("hello comma world", &vocabulary(""), policy);

        assert_eq!(result.text, "Hello comma world");
    }

    #[test]
    fn a_punctuation_word_used_as_a_noun_can_still_convert_which_is_known_and_accepted() {
        // "a colon" and "the colon" are caught by the determiner guard. This one is not,
        // and separating the noun from the command needs to know what the sentence means.
        assert_eq!(mechanical("colon cancer screening").text, ": cancer screening");
    }

    #[test]
    fn runs_of_spaces_collapse_to_one() {
        assert_eq!(mechanical("hello   there").text, "Hello there");
    }

    #[test]
    fn leading_and_trailing_spaces_are_trimmed() {
        assert_eq!(mechanical("  hello there  ").text, "Hello there");
    }

    #[test]
    fn a_space_before_a_mark_is_removed() {
        assert_eq!(mechanical("Hello , world").text, "Hello, world");
    }

    #[test]
    fn whitespace_alone_is_not_a_change() {
        // Otherwise the flag is true on nearly every dictation and Step 5's report says
        // nothing. A user cannot see a collapsed double space.
        let result = mechanical("Hello  there");

        assert_eq!(result.text, "Hello there");
        assert!(!result.changed);
    }

    #[test]
    fn trailing_line_breaks_survive_where_trailing_spaces_do_not() {
        assert_eq!(mechanical("Hello there\n\n   ").text, "Hello there\n\n");
    }

    #[test]
    fn the_first_word_of_the_text_is_capitalised() {
        let result = mechanical("hello there");

        assert_eq!(result.text, "Hello there");
        assert!(result.changed);
    }

    #[test]
    fn a_word_after_a_full_stop_is_capitalised() {
        assert_eq!(mechanical("Hello. how are you").text, "Hello. How are you");
    }

    #[test]
    fn a_word_the_user_spells_in_their_word_list_is_never_capitalised() {
        // Dictionary correction restores `kubectl`; capitalising it here would undo the
        // step before and the word list would silently lose.
        let result = mechanical_fixes("kubectl apply this", &vocabulary("kubectl"), MechanicalPolicy::default());

        assert_eq!(result.text, "kubectl apply this");
        assert!(!result.changed);
    }

    #[test]
    fn a_two_word_term_protects_its_first_word_from_a_capital() {
        // The word at the sentence start is `git`, which never equals the whole term, so
        // comparing against the term text alone would capitalise it.
        let result = mechanical_fixes("git rebase the branch", &vocabulary("git rebase"), MechanicalPolicy::default());

        assert_eq!(result.text, "git rebase the branch");
    }

    #[test]
    fn a_word_already_holding_a_capital_is_left_alone() {
        assert_eq!(mechanical("iPhone battery life").text, "iPhone battery life");
    }

    #[test]
    fn a_long_transcript_with_no_terminal_punctuation_gets_a_full_stop() {
        let result = mechanical("This is a long enough sentence to need one");

        assert_eq!(result.text, "This is a long enough sentence to need one.");
        assert!(result.changed);
    }

    #[test]
    fn the_trailing_full_stop_floor_is_exactly_six_words() {
        assert_eq!(mechanical("Just five words right here").text, "Just five words right here");
        assert_eq!(mechanical("Just six words in this one").text, "Just six words in this one.");
    }

    #[test]
    fn text_already_ending_in_any_mark_gets_no_full_stop() {
        let excited = "This is a long enough sentence to need one!";
        let bracketed = "See the notes in the file (attached)";

        assert_eq!(mechanical(excited).text, excited);
        assert_eq!(mechanical(bracketed).text, bracketed);
    }

    #[test]
    fn the_trailing_full_stop_goes_before_a_trailing_line_break() {
        let result = mechanical("this is a long enough sentence new paragraph");

        assert_eq!(result.text, "This is a long enough sentence.\n\n");
    }

    #[test]
    fn an_abbreviations_full_stop_does_not_open_a_sentence() {
        // Capitalising here would be a corruption, not a miss, which is the one thing this
        // pass is not allowed to be. The corpus has no case of it; the guard is seven words.
        assert_eq!(mechanical("Apples etc. and pears").text, "Apples etc. and pears");
        assert_eq!(mechanical("Use ripgrep e.g. like this").text, "Use ripgrep e.g. like this");
    }

    #[test]
    fn a_real_full_stop_after_an_ordinary_word_still_opens_a_sentence() {
        // The guard is a closed list, not a rule about the letter before the stop.
        assert_eq!(mechanical("Apples arrived. and pears").text, "Apples arrived. And pears");
    }

    #[test]
    fn empty_text_is_valid_and_fixes_to_nothing() {
        let result = mechanical("");

        assert_eq!(result.text, "");
        assert!(!result.changed);
    }
}
