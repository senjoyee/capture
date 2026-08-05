# Session checkpoint
_Updated: 2026-08-05 (twelfth session, Phase 4a Steps 1-4 done) — main_

_**Step 4 is DONE and committed** (`931bc28`, plus a review follow-up adding the abbreviation
guard). **Tests 273 → 302, clippy silent.** What it settled is item 4a in "Next action"; the full
record is `DECISIONS.md`, 2026-08-05, "Mechanical fixes". **Next code work is plan Step 5**, which
now carries three decisions, not two — see item 5._

_**Working tree is clean and everything below is committed.** The tenth session added seven
commits: `8afc570` Phase 4 split + corpus measurement, `5d8a5ee` Step 1, `3962d62` the clippy lint
fix, `60f2688` checkpoint, `86d7202` Step 2, `39256a6` checkpoint, `24a3c8c` the plan pointer. The
eleventh added `3621d3a` Step 3, plus the plan pointer and checkpoint alongside it._

_**Phase 3 is closed. Phase 4a is the live work.** The §9.6 display matrix passed and is fully
written up in `.ai-workflow/DECISIONS.md`. Do not re-run any part of it._

_**Phase 4a Steps 1, 2 and 3 are COMPLETE and committed.** `transform/vocab.rs` and
`transform/determ.rs` are written, `mod.rs` and `lib.rs` export them, **273 tests green, clippy
silent**. The next work is plan Step 4, the mechanical fixes, in the same `determ.rs`._

_**The baseline is 302.** The trap that hid an earlier half-finished state is worth remembering — a
new module is **not compiled** until its parent has a `mod` line, so `cargo test` returns the old
count and looks like success. On this repo, **a test count that has not moved is the failure
signal.** Write the `mod` line in the same edit that creates the file. **Keep this number current:
it was left reading 227 while the tree was actually at 248, which defeats the check it exists for.**_

_**The user owes one manual review** — see "Next action". Nothing from their old dictation history
enters the repo until they have read it._

_**WRITING STYLE — the user said plainly on 08-05 that explanations were "too overwhelming".**
Their global `CLAUDE.md` asks for plain English, short sentences, no undefined jargon, numbered
steps. Keep Win32 names, commit hashes and internal vocabulary in this file and `DECISIONS.md`,
never in messages to them. Talk about "the pill", "the zoom level", "the terminal"._

## Objective
Building Capture, a Windows tray dictation utility (hold key, speak, polished text appears at
cursor). `PRODUCT.md` and `CLAUDE.md` in the repo root are the charter and invariants.

**The user's standing goal: stop building, start using it.** Stated 08-05. It reframes priorities
and should not be forgotten.

---

## Current state

**Phases 0-2 complete and signed off.** G1 measured p50 626 ms / p95 789 ms (Phase 2 exit,
`DECISIONS.md` 837-848) against a budget of p50 < 800 / p95 < 1200. G2 holds.

**Phase 3 (Overlay) — exit criterion MET, closed 2026-08-05.** The §9.6 display matrix behaves:
mixed-DPI multi-monitor, a scaling change, and a display hotplug are all hardware-verified, with
the pill remaining visible and clickable throughout. Five commits (`db472a1`, `f5453d5`, `a799a7a`,
`fea653d`, plus the verification records `625bd69` and `bad475f`). **The full narrative, both
traces, all arithmetic and every caveat are in `.ai-workflow/DECISIONS.md`, entries dated
2026-08-03, 2026-08-04 and 2026-08-05. Read them there. Do not re-derive.**

Three Phase 3 leftovers, none of them buildable work right now:
1. **Rolling partial transcripts** — blocked on the provider. No live-streaming deployment exists on
   the configured Azure resource (`models.rs` `AZURE_AUDIO_DEPLOYMENTS`). Needs a **formal written
   deferral**, not an attempt. Still owed.
2. **The `Refining` overlay state** — the one state of §8.1's eight not built, because nothing
   refines yet. **Phase 4 unblocks it** (plan Step 13).
3. **RDP** — explicitly untested, cannot be exercised on this hardware. Recorded in `DECISIONS.md`.

Seven of §8.1's eight states are built and hardware-verified in steady state. The live level meter
is NOT outstanding — it computes real RMS on the audio consumer thread and draws every frame.

**Tests: 302 workspace-wide** (218 + 19 + 4 + 3 + 17 + 41), all green, clippy silent — the baseline
the rest of Phase 4a must not break. 199 before Phase 4a; Step 1 added 28, Step 2 added 21, Step 3
added 25, Step 4 added 29.

---

## Phase 4 — the live work

### Scope, as authorised by the user on 2026-08-05

**Phase 4 is split into 4a and 4b with a hard stop-or-continue checkpoint between them.**

- **4a — deterministic pass. AUTHORISED, in progress.** Plan Steps 1-6: vocabulary and snippet
  types, snippet expansion, dictionary correction, mechanical fixes, the pipeline entry point, and
  wiring into the harness. No network, no new dependency, no measurable latency cost.
- **4b — conditional model pass. NOT AUTHORISED.** Plan Steps 7-12. Do not start it, do not
  re-verify chat deployments, do not touch `stt/models.rs`, without the user saying so.

The user answered two questions explicitly:
- *How much before checking back?* → **"Half A, then reassess."**
- *May the old dictation history be read?* → **"Yes — read it, I'll review before anything lands."**

**The full plan is at `C:\GenAI\capture\.ai-workflow\PHASE4-PLAN.md`** (new, untracked — commit it
when convenient). It carries the step-by-step detail, file paths, per-step test counts and risks.
**Read it there rather than re-planning.** It cost a full tier-opus run.

### The corpus measurement — the most important finding of the session

The prototype's history database survived at `%APPDATA%\com.whispr.app\history.db` (53 rows). The
user authorised reading it. Extracted read-only by a script printing **aggregates only**; no
transcript text has ever entered a chat context or a subagent.

52 usable rows. Word count: min 2, p25 **4**, median **15**, p75 29, p90 54, max 130.
Apps: `chrome.exe` 39, `notepad.exe` 7, `olk.exe` 5, `claude.exe` 1.

| §7.4.3 trigger | Hits | Share |
|---|---|---|
| `Filler` (`um`/`uh`/`erm`/`hmm`/`er`) | **0 / 52** | 0% |
| `SelfCorrection` | **0 / 52** | 0% |
| `Enumeration` | **0 / 52** | 0% |
| `Unstructured` (no terminal punctuation) | 9 / 52 | 17% |
| **Any — the model pass would run** | 9 / 52 | 17% |

**Three of four fire at zero, and the fourth is a full stop — a rule, not a model's job.** So every
Step 9 trigger except `Length` is either dead or deterministically fixable. This is the evidence the
4a/4b checkpoint decides on. **Written up in `DECISIONS.md`, entry dated 2026-08-05 titled "Phase 4
splits into a deterministic half and a model half".** That entry is the authority.

Caveat that must be stated honestly and not overclaimed: the likely cause of the zeroes is that the
transcription model strips disfluency at source, but **this is unverified** — the prototype's source
is gone, so `raw` cannot be confirmed to be the verbatim STT response. Do not chase it; the plan's
`--record-transcripts <path>` flag would make Capture's own data settle it — but **that flag is in
plan Step 0, not Step 6, and is NOT BUILT**; nothing in `dictate.rs` implements it and no remaining
4a step owns it. (This line previously said "Step 6" and was believed; it was copied into
`DECISIONS.md` before the plan was checked. Verify a claim like this against the plan text.) Phrase
it to the user as
"whatever the old app's transcriber did, filler never reached the text", never "filler doesn't
occur".

### One constant is now measured, not guessed

Step 4 appends a trailing full stop only when the text is "over a few words". The nine unstructured
rows have lengths `[2, 3, 3, 9, 14, 22, 54, 71, 93]` — **three of nine are ≤5 words**, where a full
stop is wrong English. Clean gap between 3 and 9, so **the floor is 6 words**, with nothing on the
boundary. The advisor caught this; without it, Step 4 would have introduced a defect on the most
common dictation shape in the data (39 of 52 are in a browser).

---

## Decisions

Phase 4 decisions (full reasoning in `DECISIONS.md` 2026-08-05 and `PHASE4-PLAN.md`):

- **Split 4a/4b with a real checkpoint** — 4a makes the product better at zero latency cost and
  stopping there is a legitimate outcome, not an abandoned phase.
- **Stay synchronous; no async runtime for `refine`** — blocking `ureq` plus `wire::agent(deadline)`
  gives a hard wall-clock cap with no runtime. **Cost, stated:** `Esc` cannot abort mid-refine, the
  same limitation `Transcribing` already documents.
- **Number and date normalisation is DEFERRED** though §7.4.2 lists it — "I'll take two" must not
  become "I'll take 2". Recorded as a deliberate deferral, not an omission.
- **Window title is defaulted OFF** as model input. §7.4.3 allows it; this is a work laptop.
- **`window_title` is excluded from the extracted corpus entirely** — nothing in 4a needs it, and
  it is the field most likely to carry a document name or email subject into the repo.
- **No deterministic filler stripper**, despite `filler: 0%` tempting the inference that the work
  moved. 0/52 means nothing to strip, and a stripper risks eating `er` inside a real word or name.
  **4a stays at Steps 1-6.**
- **Types in core, file reading in the caller** — Phase 6 replaces the caller, not the type.
  Precedent: `dictate.rs:527-544` hardcodes the preview app list with the same note.
- **Transform runs before `deliver()`, not inside it** — `deliver()` shows the Preview pill, and
  §5.4 guarantees previewed text and injected text are the same string.
- **Transform must be applied at BOTH call sites** — `dictate.rs` line ~289 (first attempt) **and
  line ~639/655 (the retry)**. This is a live drift hazard; the retry path has been caught once.
- **Dependency direction: `metrics` may import `transform`; `transform` must never import
  `metrics`.** Transform is pure, metrics is downstream diagnostics.
- **The correction distance ladder is keyed on the shorter of the term and the span** — a
  deliberate tightening of the plan, because the plan's reading lets the ordinary word *software*
  be absorbed into `SoftwareOne`. **Step 12 must include this in its threshold record.**
- **Two words are one span only when separated by whitespace alone** — otherwise a phrase
  replacement silently eats the comma in "data, lake".
- **A span and a term may disagree on word count at a one-edit budget** — the misplaced space
  (`SoftwareOne` heard as "software one") is the common real failure; looser reaches ordinary speech.
- **No English lexicon in 4a**, so a one-edit correction can hit a real word (`Slack` puts *stack*
  in reach). Pinned by a test rather than hidden. **The corpus cannot check this** — the extracted
  history has no vocabulary attached, so there is nothing to measure a false-positive rate against.

Earlier decisions worth not re-deriving are in `DECISIONS.md`. The `Failed`-state set (why
`Failed { reason, retryable }` rather than a `Retry` meaning two things, why retry is in-session
only, why `Failed` gets no `text_area()`, why `held` became a tagged enum, why `deliver()` takes
`Option<&mut Timeline>`) is recorded there in full.

---

## Files touched this session
All committed; the working tree is clean.

- `C:\GenAI\capture\.ai-workflow\DECISIONS.md` — new entry, 2026-08-05, "Phase 4 splits into a
  deterministic half and a model half". The authority for the corpus measurement.
- `C:\GenAI\capture\.ai-workflow\PHASE4-PLAN.md` — the full Phase 4 plan. Step 2's fuzzy-match
  bullet now carries a pointer saying `determ.rs` supersedes it; see "Next action" item 2.
- `C:\GenAI\capture\.ai-workflow\extract_corpus.py` — read-only extraction of the prototype's
  history. Prints aggregates only; never echoes transcript text. **Now also counts the nine
  spoken-punctuation phrases (all zero) and abbreviation-plus-lowercase shapes (also zero)** — see
  "Next action" item 4a. Do not re-run it expecting either to move.
- `C:\GenAI\capture\.gitignore` — added `.ai-workflow/corpus_review.jsonl`. The script writes that
  file next to itself, and it holds real transcripts.
- `C:\GenAI\capture\crates\capture-core\src\transform\mod.rs` — module doc explaining 4a vs 4b and
  why types live in core while file reading does not; `mod` lines and `pub use` for both files.
- `C:\GenAI\capture\crates\capture-core\src\transform\vocab.rs` — Step 1. `Term`, `Vocabulary`,
  `Snippet`, `Snippets`, their two parsers, `edit_distance`, `edit_distance_within`. 28 tests.
- `C:\GenAI\capture\crates\capture-core\src\transform\determ.rs` — Steps 2 and 3. `expand_snippets`,
  `Rewrite { text, changed }`, `FUZZY_MIN_CHARS`/`FUZZY_BUDGET`, and the private `tokenise` /
  `best_match_at` / `word_matches` helpers (21 tests); then `correct_terms`, the eight `CORRECT_*`
  constants, and the private `normalised_term` / `best_correction_at` / `span_text` /
  `unique_term_for` / `correction_budget` helpers (25 tests); then Step 4's `mechanical_fixes`,
  `MechanicalPolicy`, the `MECHANICAL_*` and `SPOKEN_PUNCTUATION` constants, and the private
  `convert_spoken_punctuation` / `normalise_whitespace` / `capitalise_sentences` /
  `add_trailing_stop` passes (27 tests).
- `C:\GenAI\capture\crates\capture-core\src\lib.rs` — `pub mod transform;` added; `transform`
  removed from the "Still to come" line. **That line is still wrong about `stt`, `inject` and
  `metrics`** — all three are live `pub mod`s directly above it — and the heading still reads
  "Phase 0 (current)". Left alone deliberately: out of Step 1's brief. Flagged to the user, who has
  not yet said whether to fix it.
- `C:\GenAI\capture\crates\capture-overlay\src\window.rs` — **out-of-scope one-line fix, test-only.**
  See "Errors and resolutions" for why; no §9.6 re-run needed.

---

## Working commands
- `cargo test --workspace` — **273 tests** is the baseline to protect.
- `cargo clippy --workspace --all-targets` — must be silent.
- `cargo test -p capture-overlay --lib` — 41 tests. **Use `--lib` while an example is running.**
- `py C:\GenAI\capture\.ai-workflow\extract_corpus.py` — regenerates the corpus extract next to
  the script (gitignored). Python 3.14.5 with `sqlite3` confirmed present as `py`; there is **no
  `sqlite3` CLI** on this machine.
- `cargo run --example dictate -p capture-overlay` — launch the app. Needs `AZURE_API_KEY`
  (currently **unset**); missing it exits at startup. `--preview` forces preview for every app.
- `$env:CAPTURE_OVERLAY_DEBUG_POSITION=1; cargo run --example states -p capture-overlay` — the
  §9.6 walker. No key, no hook, no microphone. Phase 3 is closed, so this should not be needed.
- `git -C "C:/GenAI/capture" log --oneline -10`

---

## Errors and resolutions
- `error: linking with link.exe failed: exit code: 1104` → an example was still running and holding
  its own .exe. Use `cargo test -p capture-overlay --lib`, or close the app. **Not a code failure.**
- `warning: unsafe block missing a safety comment` (clippy `undocumented_unsafe_blocks`) → the
  `// SAFETY:` comment must be on the line **immediately preceding** the `unsafe` block, not above
  the enclosing `match` or `let`. Move it inside the arm.
- `error: pathspec 'software' did not match any file(s) known to git` → a `git commit -m @'...'@`
  PowerShell here-string whose message contained **double quotes**. The here-string itself is fine;
  the quotes are re-parsed when the argument reaches the native executable, splitting the message
  into pathspecs. **Write the message to a file in the scratchpad and use `git commit -F <path>`.**
  Applies to every multi-line commit message in this repo, since they all quote example sentences.
- **A `cp` of the extracted corpus file was blocked by the permission classifier.** Correct
  behaviour — it is private dictation data. Do not work around it. The two non-private files
  (plan, script) copied fine on a second, narrower command.
- `Agent terminated early due to an API error: You've hit your session limit` → a rate limit, not a
  code fault. It left Step 1 half-written; finished inline on 2026-08-05. The general lesson stands:
  check `git status` before assuming a delegated step ran or did not run.
- **`warning: manual creation of a dangling pointer` at `window.rs:887`** → **pre-existing overlay
  code, not caused by Phase 4.** `clippy::manual_dangling_ptr` is new in Rust 1.95, so the "clippy
  was silent" claim in earlier checkpoints reflects an older toolchain. Fixed 2026-08-05 inside
  `#[cfg(test)]` only, by moving two opaque stand-in handles off `1`/`2`.
  **Do not apply clippy's suggested `--fix` here:** `std::ptr::dangling_mut` would give both
  stand-ins the *same* value, and every assertion in
  `a_rescale_anchors_to_the_overlay_and_a_show_anchors_to_the_foreground` would then pass no matter
  what the function returned. General warning for this repo: `clippy --fix` can gut a test silently.

---

## Constraints and gotchas
- **Repo follows a strict invariant list in `CLAUDE.md`.** Read it before touching audio, injection
  or model-config code. Violations are the highest-severity bugs available.
- **Invariant 7 binds Phase 4 hard.** No model ID, endpoint URL or price outside `stt/models.rs`.
  `AZURE_CHAT_DEPLOYMENTS` is listed there but the listing is from 2026-07-29 and **must be
  re-verified before anything depends on it** — that is 4b work and is not authorised.
- **`AZURE_API_KEY` is currently unset** in both Git Bash and PowerShell. Needed for anything
  touching the network.
- **Sent vs posted is a live hazard in `window.rs`.** `message_loop`'s `match msg.message` sees
  *only posted* messages. `WM_NCHITTEST`, `WM_DPICHANGED`, `WM_DISPLAYCHANGE` are **sent** and must
  be handled in `wndproc` or re-posted. **Check MSDN for the word "sent" before adding any message
  to that match.**
- **A unit test that calls a handler directly proves nothing about whether Windows calls it.** This
  is how the routing defect survived undetected.
- **The harness and overlay are hardware-verified code.** Plan Steps 6 and 13 touch them. Keep
  diffs small; re-run the display checks if `state.rs` or `render.rs` change.
- **Prototype at `C:\GenAI\whispr` — the source directory is GONE.** Only its history database
  survives, at `%APPDATA%\com.whispr.app\history.db`. Do not send anyone to read its code.
- **User preference (in memory): one test instruction per message, not batched.**
- **Work-laptop privacy, flagged to the user and unresolved.** Their git identity here is a
  `softwareone.com` address, every dictated word goes to an Azure endpoint, there is no local STT
  path (§5.6, unbuilt) and no per-app exclusion list (Phase 6). Raised as a policy question for
  them, deliberately not as an objection.
- **The advisor tool works, and has now earned its keep seven times.** In Step 3 it caught the
  phrase-replacement that would have eaten the comma in "data, lake"; it asked for the split/joined
  name case (`SoftwareOne` heard as "software one") that the plan never mentions and that is the
  most common real failure; and it found a new test that passed vacuously because its vocabulary
  emptied out before the filter it meant to exercise ever ran. Earlier it caught the
  trailing-full-stop over-read; the merged-formats misreading that would have made
  `Vocabulary::parse` discard every line; the plan's per-cue fuzzy rule firing on "by address";
  and it flagged that `PHASE4-PLAN.md` itself needed the pointer, not just the code. **Call it
  before writing, not after.** Pattern worth noting: three of the four were errors in *this
  checkpoint's own wording* or the plan's, not in code — a confidently-worded note is exactly what
  a cold session implements without questioning.
- **Session rate limit was hit on 2026-08-05, resetting 14:40 Europe/London.** If work stops
  abruptly, check this before diagnosing anything in the code.

---

## Next action

1. **Step 1 is DONE. Do not re-brief or re-write it.** What it settled, so later steps do not
   re-litigate it:
   - **The two formats are genuinely different.** A vocabulary is one term per line with **no `=`
     anywhere**; snippets are `cue = expansion`. An earlier checkpoint described both in one
     sentence, which reads as if the `=` rules apply to both — carrying that into
     `Vocabulary::parse` would discard every line and return empty, and tests written from the same
     misreading pass happily. The advisor caught it before it was written.
   - `parse` returns the type, **not a `Result`** — it cannot fail, so no error propagates into the
     Step 5 pipeline.
   - `#` comments are **whole-line only**; a mid-line `#` is content (`addr = Flat #3, High St`).
   - An **empty cue is skipped** (it would match everywhere); an **empty expansion is kept**
     ("delete this phrase" is a real use).
   - Duplicates collapse to the **first** occurrence; vocabulary duplicates are compared
     **case-sensitively**, so `iPhone` and `IPhone` are two terms.
   - `edit_distance` is **plain Levenshtein, not Damerau** — a transposition is 2, asserted. Over
     `char`s, not bytes. `edit_distance_within`'s bound is **inclusive**.
   - **Known, deliberately unfixed:** a leading UTF-8 BOM survives `str::trim`, so a word list saved
     from Notepad as "UTF-8 with BOM" has an unmatchable first term. **Decide when Step 5/6 writes
     the caller** — strip it in `content_of` or make it the caller's job. Do not widen Step 1.

2. **Step 2 is DONE** (`transform/determ.rs`, `expand_snippets`, 21 tests). What it settled:
   - **The length rule is per word, not per cue.** The plan reads as though a cue's total length
     gates fuzzy matching; that would let the ten-character cue `my address` fire on *"by
     address"*. Per word, and identical to the plan for single-word cues. **The plan text is
     unchanged and still reads the other way** — a later step should not "fix" the code back.
   - **`changed` is set where a rewrite is applied, never by comparing output to input.** A snippet
     whose expansion equals its cue leaves the text identical, and Step 5 skips the model pass on
     this flag precisely so pinned wording is not paraphrased.
   - Whole tokens only; punctuation around a matched word survives; longest cue at a position wins,
     tie to the earlier entry; **an expansion is never rescanned**, so snippets cannot chain.
   - **Known and accepted, pinned by a test:** a cue of 6+ characters also fires on its own plural
     (`meeting` matches `meetings` at distance 1). Telling an inflection from a typo is a much
     larger problem; recorded as behaviour, not fixed.

3. **Step 3 is DONE** (`transform/determ.rs`, `correct_terms`, 25 tests, commit `3621d3a`). It
   **departs from `PHASE4-PLAN.md` Step 3 in three ways, and the plan text now carries a pointer
   saying so** (same treatment Step 2's rule got in `24a3c8c`). Do not restore any of them:
   - **The distance ladder is keyed on the shorter of the term and the span**, not the term alone.
     The plan's reading gives the eleven-character `SoftwareOne` three edits, and the ordinary word
     *software* is exactly three away, so "the software our team uses" would be rewritten.
   - **Two words are one span only when separated by whitespace alone.** Tokens bracket the
     *stripped* word, so the comma in "data, lake" sits in the gap between them and a phrase
     replacement would delete it silently. Step 2's multi-word cue matching has the same shape and
     was deliberately left alone — its tests pin current behaviour.
   - **A span and a term may disagree on word count at a one-edit budget** (one space added or
     removed): `SoftwareOne` heard as "software one". Anything looser reaches ordinary speech.

   Also settled: an exact match ignoring case wins outright rather than counting towards the tie;
   two exact matches is still a tie. A span already spelled exactly like its term is untouched and
   does not set `changed`. **Known and accepted, pinned by a test:** a one-edit correction can fire
   on a real word (`Slack` puts *stack* in reach).

   **The plan says "the corpus checks" this step's risk. It cannot** — the extracted history has no
   vocabulary attached, so there is nothing to measure a false-positive rate against. That test is
   carrying the weight alone. **Step 12's threshold record must include the min-keying deviation.**

4. **Two forward constraints derived during Step 3. Neither is obvious from reading the code.**
   - **Step 4 must not re-capitalise a word that dictionary correction matched.** Step 4 capitalises
     sentence starts; a lowercase term like `kubectl` or `npm` is corrected by Step 3 and then
     un-corrected by Step 4, so the vocabulary silently loses. Whatever form the fix takes, Step 4
     needs to know which spans came from the vocabulary.
   - **Step 5's ordering lets correction rewrite inside a snippet expansion.** `run` goes snippets →
     dictionary → mechanical, and `expand_snippets`' own doc promises the expansion is inserted
     exactly as the user wrote it. Correcting inside it contradicts that promise. Decide at Step 5:
     either protect expanded spans, or record that the user's own vocabulary correcting their own
     snippet is acceptable. Not built now because it would mean `Rewrite` carrying spans, which is
     wider than Step 3's brief.

4a. **Step 4 is DONE** (`transform/determ.rs`, `mechanical_fixes`, 27 tests, commit `931bc28`).
   Four passes in a fixed order — spoken punctuation, whitespace, capitals, trailing stop — each
   depending on the one before. **Three departures from the plan, and the plan text now carries a
   pointer saying so.** Do not restore any of them:
   - **A determiner guard** (`MECHANICAL_DETERMINERS`, 20 words). The plan's only ambiguity rule is
     "stands alone between whitespace", which turns *"a comma splice"* into *"a, splice"*.
   - **Capitalisation compares a term's FIRST WORD**, not the whole term. This is the Step 3 forward
     constraint discharged. Whole-term comparison fixes only single-word terms, so `git rebase`
     would keep the defect.
   - **Number and date normalisation is not built**, as the plan instructs — recorded as a deferral.

   **The terminator guard is kept as the plan writes it, and it may be inert.** It is
   *anti-correlated with need*: a transcriber emitting the literal word *"period"* is unlikely to
   capitalise the next word, so it blocks when the conversion is wanted. Kept because that failure
   is a miss and the alternative is a silent corruption. **No step may claim terminators work.**
   Step 6's demonstration must use `new line`, which is not a terminator.

   **`extract_corpus.py` now counts all nine spoken phrases across the 52 rows. Every count is
   zero.** Unlike the filler zeroes, that is **not** evidence the feature is unwanted — nobody says
   "new line" to an app that does not support it. Do not re-run it expecting a different answer.

   A fourth departure was added after review: **an abbreviation guard**
   (`MECHANICAL_ABBREVIATIONS`, seven words). `etc.` must not open a sentence, or *"apples etc. and
   pears"* gains a capital — a **corruption**, in a pass defensible only because its failures are
   misses. The corpus counter for it reads **0 / 52**; it was built anyway. **The rule this
   illustrates:** a cheap guard against a wrong-direction failure gets built; an expensive one gets
   pinned by a test and written down. `colon` is the second kind, `etc.` the first.

   Also settled: whitespace-only tidying does **not** set `changed` (a flag true on every dictation
   tells Step 5's report nothing); trailing line breaks survive where trailing spaces do not,
   because a break is an explicit spoken command; the trailing full stop is inserted *before* them.
   **Known and accepted, pinned by a test:** *"colon cancer"* becomes *": cancer"*.

5. **Next code work is plan Step 5** (`Pipeline` in `transform/mod.rs`), then 6 — see item 7 below.
   `Rewrite { text, changed }` and `MechanicalPolicy` already exist to reuse. Carry forward:
   - **`MechanicalPolicy` has one field on purpose** (`spoken_punctuation`). Step 5's wider `Policy`
     should hold one rather than growing parallel flags.
   - **Decide whether the per-stage functions stay `pub`.** `mod.rs` re-exports `expand_snippets`,
     `correct_terms`, `mechanical_fixes`, `Rewrite` and `MechanicalPolicy`; once `Pipeline::run` is
     the entry point they may not need to be. Narrowing is cheap now and awkward after Step 6 wires
     `dictate.rs` to it.
   - **`mechanical_fixes` takes `&Vocabulary`** — it needs the word list to protect a term from a
     sentence capital. `Pipeline` already holds one, so this costs nothing there.
   - **THIRD Step 5 decision, and the widest of them: mechanical fixes now run over snippet
     expansions.** `expand_snippets`' own doc promises the expansion lands "exactly as the user
     wrote it… nothing here re-cases or re-punctuates it". With the order snippets → dictionary →
     mechanical, Step 4 will capitalise an expansion's first word at a sentence start, collapse a
     double space inside it, and convert a `comma` or `colon` within it. Same class as the
     correction-inside-an-expansion constraint in item 4 above, and **wider** — whitespace and
     capitals touch *every* expansion, not only ones near a vocabulary term. **Decide both
     together at Step 5:** protect expanded spans, or record that the deterministic pass may
     re-case the user's pinned wording.

6. **The user owes one review, and it blocks nothing before plan Step 12.** They must read the
   extracted dictations and delete anything they do not want in a git repository. **Regenerate it
   with `py C:\GenAI\capture\.ai-workflow\extract_corpus.py`**, which writes
   `C:\GenAI\capture\.ai-workflow\corpus_review.jsonl` (gitignored). Only the reviewed subset moves
   to `crates/capture-core/tests/corpus/prototype.jsonl`, which is **not** gitignored — putting it
   there must be an explicit act.

7. **Then plan Steps 5 and 6 in order.** Each must leave `cargo test --workspace` green and
   clippy silent before the next starts. Step 6 must wire the transform into **both** call sites in
   `dictate.rs`, and its done-condition ("new line" makes a real line break in Notepad) is the one
   spoken-punctuation claim the guards let you demonstrate honestly.

8. **At the end of Step 6, STOP and put the 4a/4b decision to the user.** That is the authorised
   boundary. The corpus evidence says 4b has almost nothing to do; `PRODUCT.md` §10's Phase 4 exit
   criterion nevertheless belongs to 4b, so **4a alone does not close Phase 4** and must not be
   recorded as doing so.

9. **Still owed from Phase 3, do not let it lapse:** a formal written deferral of rolling partial
   transcripts. RDP is already recorded as untested.

---

## Subagent tiers (workflow, not Capture code)

Three tier agents in `C:\Users\joyee.sen\.claude\agents\` — `tier-haiku.md`, `tier-sonnet.md`,
`tier-opus.md`. **Verified working 2026-08-02**: each self-reported a distinct model, so the
`model:` frontmatter genuinely takes effect and delegating *is* the model choice. `tier-opus` has
WebSearch/WebFetch, so it can honour the charter's "verify against current docs" rule.

**Measured cost floor (do not re-derive).** A subagent answering one sentence with zero tool calls
still burned 14k-34k tokens; a real one-symbol lookup cost 27,298. Consequences:
- Delegation **increases** total tokens. It saves *money* only when the subagent's work exceeds ~25k.
- The real win is context isolation: a wide search adds ~1k to the parent instead of 40k, and parent
  size is re-billed every turn.
- So: delegate wide searches and self-contained multi-file work; do small lookups and single-file
  edits inline. **The Phase 4 plan (149k tokens in the subagent, ~4k in the parent) is the
  archetype of a good delegation.** Step 1, by contrast, was a single-file write that a delegation
  left half-finished — **finish it inline rather than paying another cold start.**

**Keeping the tiers available is nearly free** — all three definitions measured **649 tokens**
combined. Never remove them for cost reasons; the expense is the cold start when one runs.

**Bigger cost lever than tiering: context size.** Checkpoint-and-`/clear` after each finished piece
of work saves more than tier routing does. Measured 2026-08-03: `/context` reported 393.9k used, of
which **365.9k (93%) was conversation messages**. **The `claude-api` skill is the single most
expensive thing invoked so far** — 100k+ tokens of reference that stay for the session. Its own SKIP
rule applies to this repo: `grep -rE 'openai|...'` hits `crates/capture-core/src/stt/`, so **skip
it here** rather than invoking it.

**The context hook detects; it never clears.** By design it tells the assistant to checkpoint and
then tell the user — `/clear` stays the user's command.

**Effort recommendation for this repo** (Opus 5 supports low/medium/high/xhigh/max):
`xhigh` for Win32 debugging, `unsafe`, and invariant-sensitive changes; `medium` for docs, tests and
following an existing pattern; `low` for lookups and config edits. Keep Opus 5 as the parent
regardless — the parent routes and holds the re-billed context.

**Routing is not reliable without being asked.** Name the agent explicitly for large tasks.

Pricing (per 1M tokens): Opus 5 $5/$25, Sonnet 5 **$2/$10 introductory only through 2026-08-31,
then $3/$15**, Haiku 4.5 $1/$5. Cache reads ~0.1x, writes ~1.25x.
