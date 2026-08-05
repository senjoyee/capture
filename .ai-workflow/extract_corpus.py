"""Extract the prototype's dictation history into a reviewable JSONL file.

Phase 4, Step 0. The database is the user's private dictation history, so this script
is written to two rules:

  1. The database is opened READ-ONLY (sqlite URI mode=ro). Nothing is written back.
  2. Transcript text is written to the output file and NEVER printed to stdout. Only
     aggregate counts go to the console, so no transcript enters a chat transcript or
     an agent's context. The user reviews the file themselves before anything is
     committed (charter invariant 13's spirit).

The aggregates are the ones Phase 4's trigger predicates need calibrating against:
how long dictations actually are, and how often each candidate signal would fire.
"""

import json
import re
import sqlite3
import sys
from pathlib import Path

DB = Path.home() / "AppData" / "Roaming" / "com.whispr.app" / "history.db"
OUT = Path(__file__).with_name("corpus_review.jsonl")

# Candidate predicates from PRODUCT.md 7.4.3, as the plan's Step 9 defines them.
# Deliberately narrow: "like", "basically" and bare "actually" are real words and are
# excluded, which is why the self-correction set is comma-anchored.
FILLER = re.compile(r"\b(um|uh|erm|hmm|er)\b", re.I)
SELF_CORRECTION = re.compile(r"(\bI mean\b|\bsorry,|\bno wait\b|\bscratch that\b|\bactually,)", re.I)
ENUM_WORDS = re.compile(r"\b(first|second|then|next|also|finally)\b", re.I)
TERMINAL = re.compile(r"[.!?]\s*$")

# Step 4's spoken punctuation, as the plan lists it. Each entry is (words, mark, is_terminator).
# The plan converts a TERMINATOR only when it sits at the end of the text or is followed by a
# capitalised word. That guard is anti-correlated with need: a transcriber that emits the
# literal word "period" is probably not capitalising the next word either, so the guard may
# block precisely when the conversion is wanted. These counters measure whether it fires at all.
SPOKEN_PUNCTUATION = [
    (("full", "stop"), ".", True),
    (("question", "mark"), "?", True),
    (("exclamation", "mark"), "!", True),
    (("new", "paragraph"), "\\n\\n", False),
    (("new", "line"), "\\n", False),
    (("period",), ".", True),
    (("comma",), ",", False),
    (("colon",), ":", False),
    (("semicolon",), ";", False),
]

# The other candidate guard: a punctuation word after one of these is ordinary speech
# ("a comma splice", "the period was long"), not a command.
DETERMINERS = {
    "a", "an", "the", "this", "that", "these", "those", "no", "one", "each", "every",
    "any", "some", "my", "your", "our", "their", "its", "his", "her",
}


# Step 4's capital pass opens a sentence on any "." between two words, and the tokeniser
# strips a trailing dot. So "etc. and then" would become "Etc. And then" -- a corruption, in a
# pass whose whole justification is that its failures are misses. This counts how often the
# shapes that trigger it actually occur.
ABBREVIATIONS = re.compile(r"\b(etc|e\.g|i\.e|vs|approx|no|fig|dept|est|incl)\.\s+[a-z]", re.I)


def words_of(text):
    """Whitespace-separated tokens, stripped of surrounding punctuation. Lowercased pairs
    with the original so capitalisation of the following word can still be checked."""
    tokens = []
    for token in text.split():
        word = token.strip("".join(c for c in token if not c.isalnum()))
        tokens.append((word.lower(), word))
    return tokens


def spoken_punctuation_hits(text):
    """Every spoken-punctuation phrase in one dictation, as dicts of aggregate facts only.

    Returns no text. The caller counts these; nothing here reaches stdout."""
    tokens = words_of(text)
    hits = []
    index = 0
    while index < len(tokens):
        for phrase, _mark, terminator in SPOKEN_PUNCTUATION:
            if tuple(word for word, _ in tokens[index:index + len(phrase)]) != phrase:
                continue
            after = tokens[index + len(phrase):]
            following = after[0][1] if after else ""
            before = tokens[index - 1][0] if index else ""
            hits.append({
                "phrase": " ".join(phrase),
                "terminator": terminator,
                "end_of_text": not after,
                "next_capitalised": bool(following[:1].isupper()),
                "after_determiner": before in DETERMINERS,
            })
            index += len(phrase) - 1
            break
        index += 1
    return hits


def percentile(sorted_values, fraction):
    if not sorted_values:
        return 0
    index = min(int(fraction * len(sorted_values)), len(sorted_values) - 1)
    return sorted_values[index]


def main():
    if not DB.exists():
        sys.exit(f"no database at {DB}")

    # Read-only. immutable=0 so a stale lock from the old app cannot corrupt anything.
    connection = sqlite3.connect(f"file:{DB.as_posix()}?mode=ro", uri=True)
    connection.row_factory = sqlite3.Row
    rows = connection.execute(
        "SELECT id, ts, process_name, window_title, raw, cleaned, duration_secs "
        "FROM dictations ORDER BY ts"
    ).fetchall()
    connection.close()

    word_counts = []
    signals = {"filler": 0, "self_correction": 0, "enumeration": 0, "unstructured": 0}
    any_signal = 0
    # Step 4's trailing-full-stop rule says "over a few words". These are the rows that
    # would trigger it, and their length is what turns "a few" into a constant. Short
    # chat fragments ("yes thanks") are correct English without a full stop, so adding
    # one there is a defect, not a fix.
    unstructured_lengths = []
    changed_by_old_app = 0
    apps = {}
    empty = 0
    # Step 4's spoken-punctuation guard, measured rather than assumed. See SPOKEN_PUNCTUATION.
    punctuation_hits = []
    rows_with_punctuation = 0
    rows_with_abbreviation = 0

    with OUT.open("w", encoding="utf-8") as handle:
        for row in rows:
            raw = (row["raw"] or "").strip()
            if not raw:
                empty += 1
                continue

            words = len(raw.split())
            word_counts.append(words)

            fired = False
            if FILLER.search(raw):
                signals["filler"] += 1
                fired = True
            if SELF_CORRECTION.search(raw):
                signals["self_correction"] += 1
                fired = True
            if len(ENUM_WORDS.findall(raw)) >= 3:
                signals["enumeration"] += 1
                fired = True
            if not TERMINAL.search(raw):
                signals["unstructured"] += 1
                unstructured_lengths.append(words)
                fired = True
            if fired:
                any_signal += 1

            if ABBREVIATIONS.search(raw):
                rows_with_abbreviation += 1

            hits = spoken_punctuation_hits(raw)
            if hits:
                rows_with_punctuation += 1
                punctuation_hits.extend(hits)

            cleaned = (row["cleaned"] or "").strip()
            if cleaned and cleaned != raw:
                changed_by_old_app += 1

            app = row["process_name"] or "unknown"
            apps[app] = apps.get(app, 0) + 1

            handle.write(
                json.dumps(
                    {
                        "id": row["id"],
                        "ts": row["ts"],
                        # window_title is deliberately NOT written. Nothing in Phase 4a
                        # needs it (the predicates key on process name), and it is the
                        # field most likely to carry a document name or an email subject
                        # into a git repository on a work laptop.
                        "app": app,
                        "raw": raw,
                        "cleaned": cleaned,
                        "duration_secs": row["duration_secs"],
                    },
                    ensure_ascii=False,
                )
                + "\n"
            )

    total = len(word_counts)
    ordered = sorted(word_counts)

    print(f"wrote {OUT}")
    print(f"  rows in database        : {len(rows)}")
    print(f"  usable (non-empty raw)  : {total}")
    print(f"  skipped (empty raw)     : {empty}")
    print()
    print("word count per dictation")
    for label, value in [
        ("min", ordered[0] if ordered else 0),
        ("p25", percentile(ordered, 0.25)),
        ("median", percentile(ordered, 0.50)),
        ("p75", percentile(ordered, 0.75)),
        ("p90", percentile(ordered, 0.90)),
        ("max", ordered[-1] if ordered else 0),
    ]:
        print(f"  {label:<8}: {value}")
    print()
    print("candidate trigger hit rates (this is what calibrates the skip rule)")
    for name, count in signals.items():
        share = (100.0 * count / total) if total else 0.0
        print(f"  {name:<16}: {count:>3} / {total}  ({share:.0f}%)")
    # The headline number: how often the model pass would run under these predicates.
    # The plan's target band is a 60-85% skip rate, so this wants to land at 15-40%.
    refine_share = (100.0 * any_signal / total) if total else 0.0
    print(f"  {'ANY (would refine)':<16}: {any_signal:>3} / {total}  ({refine_share:.0f}%)")
    print()
    print("the 'unstructured' rows, by length -- this sets Step 4's trailing-stop floor")
    ordered_unstructured = sorted(unstructured_lengths)
    if ordered_unstructured:
        short = sum(1 for w in ordered_unstructured if w <= 5)
        print(f"  min / median / max : {ordered_unstructured[0]} / "
              f"{percentile(ordered_unstructured, 0.50)} / {ordered_unstructured[-1]}")
        print(f"  five words or fewer: {short} / {len(ordered_unstructured)}"
              "   <- a full stop here would be WRONG")
        print(f"  all lengths        : {ordered_unstructured}")
    print()
    print("spoken punctuation -- does Step 4's terminator guard ever fire?")
    print(f"  rows containing any    : {rows_with_punctuation} / {total}")
    print(f"  occurrences            : {len(punctuation_hits)}")
    by_phrase = {}
    for hit in punctuation_hits:
        by_phrase[hit["phrase"]] = by_phrase.get(hit["phrase"], 0) + 1
    for phrase, count in sorted(by_phrase.items(), key=lambda kv: -kv[1]):
        print(f"    {phrase:<18}: {count}")
    terminators = [hit for hit in punctuation_hits if hit["terminator"]]
    would_convert = [h for h in terminators if h["end_of_text"] or h["next_capitalised"]]
    print(f"  terminator occurrences : {len(terminators)}")
    print(f"    guard would CONVERT  : {len(would_convert)}"
          "   <- end of text, or next word capitalised")
    print(f"    guard would BLOCK    : {len(terminators) - len(would_convert)}"
          "   <- next word lowercase")
    print(f"  after a determiner     : "
          f"{sum(1 for hit in punctuation_hits if hit['after_determiner'])}"
          "   <- ordinary speech, the guard is right to block")
    print()
    print("abbreviation followed by a lowercase word -- Step 4's capital pass would corrupt these")
    print(f"  rows affected          : {rows_with_abbreviation} / {total}")
    print()
    print(f"old app's LLM changed the text in {changed_by_old_app} / {total} cases")
    print(f"distinct applications   : {len(apps)}")
    for app, count in sorted(apps.items(), key=lambda kv: -kv[1])[:8]:
        print(f"  {app:<28}: {count}")


if __name__ == "__main__":
    main()
