//! Personal vocabulary and snippets, and the edit distance that matches against them.
//!
//! Two small plain-text formats and one string metric. Later 4a steps consume all three:
//! snippet expansion (§7.4.2) walks [`Snippets`], dictionary correction walks
//! [`Vocabulary`] and scores candidates with [`edit_distance_within`].
//!
//! ## Parsing never fails
//!
//! Neither parser returns a `Result`, and neither can panic. These files are edited by
//! hand, by the user, in whatever editor they like. A malformed line must cost them that
//! line and nothing else — a parse error that propagated would mean a stray keystroke in a
//! word list could stop Capture starting, which is a far worse failure than one ignored
//! snippet. So every rule below degrades to "skip this line".
//!
//! ## What this module deliberately does not do
//!
//! It does not read a file, look up `%APPDATA%`, or consult an environment variable. It
//! turns a `&str` that somebody else obtained into types. Charter invariant 15 puts that
//! boundary here: locating a settings file is the front end's job, and Phase 6 replaces
//! the caller without touching these types. See this module's parent for the full
//! reasoning.

/// One term in the user's personal dictionary.
///
/// A newtype rather than a bare `String` because pre-transcription biasing (§7.4.1) will
/// hang a weight and a phonetic hint off the same entry, and widening a named type is a
/// smaller change than widening every `Vec<String>` that touches it.
///
/// Biasing is a separate stage from both halves of Phase 4: it hints the *speech*
/// recognizer before transcription, so it belongs to neither the deterministic pass
/// (§7.4.2) nor the conditional model pass (§7.4.3), and is not scheduled here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Term {
    pub text: String,
}

/// The user's personal dictionary: names, jargon, and product spellings.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Vocabulary {
    pub terms: Vec<Term>,
}

impl Vocabulary {
    /// Parses the one-term-per-line vocabulary format.
    ///
    /// The whole format: one term per line, `#` starts a whole-line comment, blank lines
    /// are ignored, surrounding whitespace is trimmed. There is no `=` and no key-value
    /// structure — a vocabulary line is the term itself. A repeated term collapses to its
    /// first appearance, so the file stays a set no matter how the user edits it.
    ///
    /// Duplicates are compared exactly, case included. `iPhone` and `IPhone` are two
    /// terms, because the correction step's whole purpose is restoring a spelling the
    /// transcriber got wrong, and case is part of that spelling.
    #[must_use]
    pub fn parse(text: &str) -> Vocabulary {
        let mut terms: Vec<Term> = Vec::new();

        for line in without_bom(text).lines().filter_map(content_of) {
            if !terms.iter().any(|term| term.text == line) {
                terms.push(Term { text: line.to_string() });
            }
        }

        Vocabulary { terms }
    }
}

/// One expansion: type the cue, get the expansion.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snippet {
    pub cue: String,
    pub expansion: String,
}

/// The user's snippet table.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Snippets {
    pub entries: Vec<Snippet>,
}

impl Snippets {
    /// Parses the `cue = expansion` snippet format.
    ///
    /// The whole format: one `cue = expansion` per line, `#` starts a whole-line comment,
    /// blank lines are ignored, whitespace around both halves is trimmed.
    ///
    /// Three rules exist to protect the user's own text rather than to be tidy:
    ///
    /// - **Split on the *first* `=`.** An expansion may contain one, and `x = a = b`
    ///   almost certainly means the expansion is `a = b`, not that the line is malformed.
    /// - **A line with no `=` is skipped, not an error.** It is most often a half-typed
    ///   entry, and the cost of ignoring it is one missing snippet.
    /// - **An empty cue is skipped.** `= something` would otherwise define a cue that
    ///   matches at every position in every transcript.
    ///
    /// An empty *expansion* is kept: `cue =` means "remove this phrase", which is a real
    /// use, not a mistake.
    ///
    /// A repeated cue collapses to its first definition, so the winner is the one nearer
    /// the top of the file rather than whichever the matcher happened to reach first.
    #[must_use]
    pub fn parse(text: &str) -> Snippets {
        let mut entries: Vec<Snippet> = Vec::new();

        for line in without_bom(text).lines().filter_map(content_of) {
            let Some((cue, expansion)) = line.split_once('=') else {
                continue;
            };

            let cue = cue.trim();
            if cue.is_empty() || entries.iter().any(|entry| entry.cue == cue) {
                continue;
            }

            entries.push(Snippet {
                cue: cue.to_string(),
                expansion: expansion.trim().to_string(),
            });
        }

        Snippets { entries }
    }
}

/// Drops a byte order mark from the front of a file's contents.
///
/// Notepad's "UTF-8 with BOM" is the default in some of its Save As dialogs, and it is the
/// editor a user is most likely to write a word list in. The mark is U+FEFF, which has not
/// counted as whitespace since Unicode 4.0.1, so it survives `str::trim` and silently
/// welds itself to the first term: the file's first line — usually its most important —
/// then matches nothing, with no visible cause.
///
/// Stripped once for the whole file rather than per line, because only the first line can
/// carry one, and doing it here rather than in the caller means Phase 6's settings store
/// inherits the fix instead of having to rediscover it.
fn without_bom(text: &str) -> &str {
    text.strip_prefix('\u{feff}').unwrap_or(text)
}

/// The content of a line, or `None` if the line is blank or a comment.
///
/// `#` comments out a line only when it is the first non-whitespace character on it. A
/// mid-line `#` is content: `postcode = Flat #3, High Street` is an ordinary snippet, and
/// stripping from the `#` onwards would quietly truncate the user's own text.
fn content_of(line: &str) -> Option<&str> {
    let trimmed = line.trim();

    if trimmed.is_empty() || trimmed.starts_with('#') {
        None
    } else {
        Some(trimmed)
    }
}

/// Levenshtein distance between two strings, counted in characters.
///
/// Insertion, deletion, and substitution each cost one. A transposition costs **two** —
/// this is plain Levenshtein, not Damerau-Levenshtein. Dictionary correction is calibrated
/// against these numbers, so switching metrics later is a threshold change, not a drop-in.
///
/// Distance is over `char`s, not bytes: `café` and `cafe` differ by one, which is what a
/// user comparing two words means. Counting the UTF-8 bytes would make it two and put
/// every accented word further from its correction than an English one.
#[must_use]
pub fn edit_distance(a: &str, b: &str) -> usize {
    // A bound of `usize::MAX` cannot be exceeded, so the bounded search never gives up.
    edit_distance_within(a, b, usize::MAX).unwrap_or(usize::MAX)
}

/// [`edit_distance`], but gives up as soon as the distance is known to exceed `max`.
///
/// Returns `Some(distance)` when `distance <= max` — the bound is inclusive — and `None`
/// when the strings are further apart than that. `None` means "further than `max`", never
/// "could not compute".
///
/// The early exits matter because dictionary correction compares every word of a
/// transcript against every term the user has, and almost every one of those pairs is
/// nowhere near a match. Two of them:
///
/// - A length difference greater than `max` settles it before anything is allocated, since
///   the strings differ by at least that many insertions.
/// - Once a completed row's smallest value exceeds `max`, no later row can fall below it,
///   so the remaining rows cannot produce a distance within the bound.
#[must_use]
pub fn edit_distance_within(a: &str, b: &str, max: usize) -> Option<usize> {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();

    if a.len().abs_diff(b.len()) > max {
        return None;
    }

    // Two rows of the matrix rather than all of it: each cell depends only on the row
    // above and the cell to its left. `previous` starts as the distance from an empty
    // prefix of `a` to each prefix of `b`, which is that prefix's length.
    let mut previous: Vec<usize> = (0..=b.len()).collect();
    let mut current: Vec<usize> = vec![0; b.len() + 1];

    for (i, from) in a.iter().enumerate() {
        current[0] = i + 1;

        for (j, to) in b.iter().enumerate() {
            let substitute = previous[j] + usize::from(from != to);
            let delete = previous[j + 1] + 1;
            let insert = current[j] + 1;

            current[j + 1] = substitute.min(delete).min(insert);
        }

        if current.iter().copied().min().is_some_and(|best| best > max) {
            return None;
        }

        std::mem::swap(&mut previous, &mut current);
    }

    let distance = previous[b.len()];
    (distance <= max).then_some(distance)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_vocabulary_is_one_term_per_line_with_no_key_value_structure() {
        let vocabulary = Vocabulary::parse("Kubernetes\nSoftwareOne\nAzure");

        assert_eq!(vocabulary.terms.len(), 3);
        assert_eq!(vocabulary.terms[0].text, "Kubernetes");
        assert_eq!(vocabulary.terms[2].text, "Azure");
    }

    #[test]
    fn vocabulary_parsing_ignores_comments_and_blank_lines() {
        let vocabulary = Vocabulary::parse("# my words\n\nKubernetes\n   \n# another note\nAzure\n");

        assert_eq!(vocabulary.terms.len(), 2);
        assert_eq!(vocabulary.terms[0].text, "Kubernetes");
        assert_eq!(vocabulary.terms[1].text, "Azure");
    }

    #[test]
    fn whitespace_around_a_term_is_trimmed() {
        let vocabulary = Vocabulary::parse("   Kubernetes   \n\tAzure\t");

        assert_eq!(vocabulary.terms[0].text, "Kubernetes");
        assert_eq!(vocabulary.terms[1].text, "Azure");
    }

    #[test]
    fn a_byte_order_mark_does_not_weld_itself_to_the_first_term() {
        let vocabulary = Vocabulary::parse("\u{feff}Kubernetes\nAzure");

        assert_eq!(vocabulary.terms[0].text, "Kubernetes");
    }

    #[test]
    fn a_byte_order_mark_does_not_weld_itself_to_the_first_cue() {
        let snippets = Snippets::parse("\u{feff}sig = Joyee");

        assert_eq!(snippets.entries[0].cue, "sig");
    }

    #[test]
    fn a_repeated_term_collapses_to_its_first_appearance() {
        let vocabulary = Vocabulary::parse("Azure\nKubernetes\nAzure");

        assert_eq!(vocabulary.terms.len(), 2);
        assert_eq!(vocabulary.terms[0].text, "Azure");
        assert_eq!(vocabulary.terms[1].text, "Kubernetes");
    }

    #[test]
    fn terms_differing_only_in_case_are_both_kept() {
        let vocabulary = Vocabulary::parse("iPhone\nIPhone");

        assert_eq!(vocabulary.terms.len(), 2);
    }

    #[test]
    fn an_empty_vocabulary_is_valid_and_holds_no_terms() {
        assert!(Vocabulary::parse("").terms.is_empty());
        assert!(Vocabulary::parse("\n\n   \n# only a comment\n").terms.is_empty());
        assert_eq!(Vocabulary::default().terms.len(), 0);
    }

    #[test]
    fn a_snippet_is_a_cue_and_an_expansion_split_on_the_equals() {
        let snippets = Snippets::parse("addr = 1 High Street");

        assert_eq!(snippets.entries.len(), 1);
        assert_eq!(snippets.entries[0].cue, "addr");
        assert_eq!(snippets.entries[0].expansion, "1 High Street");
    }

    #[test]
    fn a_snippet_splits_on_the_first_equals_so_an_expansion_may_contain_one() {
        let snippets = Snippets::parse("assign = let x = 1;");

        assert_eq!(snippets.entries[0].cue, "assign");
        assert_eq!(snippets.entries[0].expansion, "let x = 1;");
    }

    #[test]
    fn a_line_with_no_equals_is_skipped_rather_than_failing_the_parse() {
        let snippets = Snippets::parse("addr = 1 High Street\nthis line is a mistake\nsig = Joyee");

        assert_eq!(snippets.entries.len(), 2);
        assert_eq!(snippets.entries[1].cue, "sig");
    }

    #[test]
    fn a_snippet_with_an_empty_cue_is_skipped_because_it_would_match_everywhere() {
        let snippets = Snippets::parse("= an expansion with no cue\n   = another");

        assert!(snippets.entries.is_empty());
    }

    #[test]
    fn an_empty_expansion_is_kept_because_deleting_a_phrase_is_a_real_use() {
        let snippets = Snippets::parse("you know = ");

        assert_eq!(snippets.entries.len(), 1);
        assert_eq!(snippets.entries[0].cue, "you know");
        assert_eq!(snippets.entries[0].expansion, "");
    }

    #[test]
    fn an_expansion_cannot_contain_a_line_break_which_is_a_format_limit() {
        let snippets = Snippets::parse("sig = Regards\nJoyee");

        // "Joyee" is a second line with no `=`, so it is skipped as a half-typed entry.
        // The canonical snippet — an email signature — is therefore not writable in this
        // format. Recorded rather than fixed: an escape sequence or a block syntax is a
        // format decision that belongs with Phase 6's settings store, and inventing one
        // here would leave two formats to migrate instead of one.
        assert_eq!(snippets.entries.len(), 1);
        assert_eq!(snippets.entries[0].expansion, "Regards");
    }

    #[test]
    fn a_repeated_cue_collapses_to_its_first_definition() {
        let snippets = Snippets::parse("sig = Joyee\nsig = someone else");

        assert_eq!(snippets.entries.len(), 1);
        assert_eq!(snippets.entries[0].expansion, "Joyee");
    }

    #[test]
    fn a_hash_that_is_not_the_first_character_stays_part_of_the_line() {
        let snippets = Snippets::parse("addr = Flat #3, High Street");

        assert_eq!(snippets.entries[0].expansion, "Flat #3, High Street");
    }

    #[test]
    fn snippet_parsing_ignores_comments_and_blank_lines_and_trims_both_halves() {
        let snippets = Snippets::parse("# my snippets\n\n  addr   =   1 High Street  \n");

        assert_eq!(snippets.entries.len(), 1);
        assert_eq!(snippets.entries[0].cue, "addr");
        assert_eq!(snippets.entries[0].expansion, "1 High Street");
    }

    #[test]
    fn an_empty_snippet_file_is_valid_and_holds_no_entries() {
        assert!(Snippets::parse("").entries.is_empty());
        assert!(Snippets::parse("# nothing here\n\n").entries.is_empty());
        assert_eq!(Snippets::default().entries.len(), 0);
    }

    #[test]
    fn neither_parser_rejects_a_file_the_user_has_mangled() {
        let mangled = "===\n#\n\t\n= = =\nplain text\n\u{feff}odd\nsig=Joyee";

        // The contract is only that parsing returns, never that it salvages anything.
        let _ = Vocabulary::parse(mangled);
        let snippets = Snippets::parse(mangled);

        assert!(snippets.entries.iter().any(|entry| entry.cue == "sig"));
    }

    #[test]
    fn edit_distance_is_zero_for_identical_strings() {
        assert_eq!(edit_distance("kubernetes", "kubernetes"), 0);
        assert_eq!(edit_distance("", ""), 0);
    }

    #[test]
    fn an_insertion_a_deletion_and_a_substitution_each_cost_one() {
        assert_eq!(edit_distance("cat", "cart"), 1);
        assert_eq!(edit_distance("cart", "cat"), 1);
        assert_eq!(edit_distance("cat", "cot"), 1);
    }

    #[test]
    fn a_transposition_costs_two_because_this_is_levenshtein_not_damerau() {
        assert_eq!(edit_distance("form", "from"), 2);
    }

    #[test]
    fn the_distance_from_an_empty_string_is_the_other_ones_length() {
        assert_eq!(edit_distance("", "azure"), 5);
        assert_eq!(edit_distance("azure", ""), 5);
    }

    #[test]
    fn edit_distance_is_symmetric() {
        assert_eq!(edit_distance("kubernetes", "kubernets"), edit_distance("kubernets", "kubernetes"));
        assert_eq!(edit_distance("sitting", "kitten"), edit_distance("kitten", "sitting"));
    }

    #[test]
    fn edit_distance_counts_characters_not_bytes() {
        // `é` is two bytes in UTF-8. A bytes-based implementation answers 2 here.
        assert_eq!(edit_distance("café", "cafe"), 1);
        assert_eq!(edit_distance("café", "café"), 0);
    }

    #[test]
    fn the_textbook_example_still_measures_three() {
        assert_eq!(edit_distance("kitten", "sitting"), 3);
    }

    #[test]
    fn edit_distance_within_agrees_with_edit_distance_at_its_bound() {
        assert_eq!(edit_distance("kitten", "sitting"), 3);

        assert_eq!(edit_distance_within("kitten", "sitting", 3), Some(3));
        assert_eq!(edit_distance_within("kitten", "sitting", 9), Some(3));
    }

    #[test]
    fn edit_distance_within_returns_none_past_its_bound() {
        assert_eq!(edit_distance_within("kitten", "sitting", 2), None);
        assert_eq!(edit_distance_within("kitten", "sitting", 0), None);
    }

    #[test]
    fn a_bound_of_zero_admits_only_identical_strings() {
        assert_eq!(edit_distance_within("azure", "azure", 0), Some(0));
        assert_eq!(edit_distance_within("azure", "azore", 0), None);
    }

    #[test]
    fn strings_of_very_different_lengths_are_rejected_on_length_alone() {
        assert_eq!(edit_distance_within("a", "kubernetes", 3), None);
        assert_eq!(edit_distance_within("kubernetes", "a", 3), None);
    }

    #[test]
    fn a_bounded_search_agrees_with_an_unbounded_one_across_a_range_of_bounds() {
        let pairs = [("azure", "azore"), ("form", "from"), ("café", "cafe"), ("", "abc")];

        for (a, b) in pairs {
            let exact = edit_distance(a, b);

            for max in 0..=6 {
                let bounded = edit_distance_within(a, b, max);
                let expected = (exact <= max).then_some(exact);

                assert_eq!(bounded, expected, "{a:?} vs {b:?} with max {max}");
            }
        }
    }
}
