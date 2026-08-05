# Session checkpoint
_Updated: 2026-08-05 (thirteenth session, Phase 4a Steps 1-5 done) — main_

_**Step 5 is DONE, reviewed and committed** (`96595c0`, checkpoint `1ed51e8`, review follow-up
`74d26e5`). **Tests 302 → 323, clippy silent, working tree clean.** `Pipeline::run` is the entry
point. The full record is `DECISIONS.md`, 2026-08-05, "The pipeline entry point", and
`PHASE4-PLAN.md` Step 5 carries the AS BUILT pointer. **Next code work is plan Step 6 — the last
step of 4a — then STOP and put the 4a/4b decision to the user.** See items 5 and 7._

_**The user has been asked whether to start Step 6 and has not yet answered.** They were told, in
plain English, the two user-visible findings: multi-line snippets are not writable, and a lowercase
snippet gains a capital at a sentence start. **Do not re-explain those**; they have them. If they
say yes, Step 6 needs `AZURE_API_KEY` set first, and their memory note requires **one test
instruction per message**._

_**Step 4 is DONE and committed** (`931bc28`, plus a review follow-up adding the abbreviation
guard). What it settled is item 4 in "Next action"; the full record is `DECISIONS.md`, 2026-08-05,
"Mechanical fixes"._

_**Working tree is clean and everything below is committed.** The tenth session added seven
commits: `8afc570` Phase 4 split + corpus measurement, `5d8a5ee` Step 1, `3962d62` the clippy lint
fix, `60f2688` checkpoint, `86d7202` Step 2, `39256a6` checkpoint, `24a3c8c` the plan pointer. The
eleventh added `3621d3a` Step 3, plus the plan pointer and checkpoint alongside it._

_**Phase 3 is closed. Phase 4a is the live work.** The §9.6 display matrix passed and is fully
written up in `.ai-workflow/DECISIONS.md`. Do not re-run any part of it._

_**The baseline is 323.** The trap that hid an earlier half-finished state is worth remembering — a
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

**Tests: 323 workspace-wide** (239 + 19 + 4 + 3 + 17 + 41), all green, clippy silent — the baseline
Step 6 must not break. 199 before Phase 4a; Step 1 added 28, Step 2 added 21, Step 3 added 25,
Step 4 added 29, Step 5 added 21.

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
  **Step 5 added `Pipeline`, `Policy`, `Outcome`, `Report`, `RefineOutcome` and 17 tests here, and
  narrowed the re-exports to `MechanicalPolicy` plus the `vocab` types.**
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
- `cargo test --workspace` — **323 tests** is the baseline to protect.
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
- **`git commit -F <file>` reports exit code 255 while succeeding.** PowerShell treats git's
  "Committer: ... configured automatically" identity notice on stderr as a failure. The commit is
  made. **Confirm with `git log --oneline -1`; do not re-commit.**
- **`cargo clippy ... 2>&1 | Select-String "warning"` returning nothing proves nothing** — it looks
  identical whether clippy was silent or the command failed early, and the redirection itself
  raises `NativeCommandError` here. **Run clippy plain and look for `Finished` with no warning
  lines above it.** "Clippy silent" has been written into commit messages on this repo, so it needs
  to be true.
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
- **The advisor tool works, and has now earned its keep twelve times.** In Step 5 it caught that
  the plan's own Step 5 signature **cannot compile** — three of its fields need types from unrun
  steps — and supplied the rule for what to build instead; it required checking
  `normalise_whitespace` for newline survival *before* the record-versus-protect call, which is what
  made that decision honest rather than convenient; and on the post-work pass it found the
  `snippet_expanded` doc asserting something **false about the code beside it**. In Step 4 it
  required the
  corpus measurement *before* any code was written; caught that the capitalisation guard failed on
  multi-word lowercase terms (`git rebase`); and caught that `DECISIONS.md` had been given a claim
  about `--record-transcripts` that was **false in two ways** — wrong step, and not built. That
  claim came straight out of this checkpoint's own wording. In Step 3 it caught the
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

1-3. **Steps 1, 2 and 3 are DONE. Do not re-brief, re-write or "fix" any of them.** Their settled
   rules now live where the next reader will hit them: **`PHASE4-PLAN.md` Steps 2 and 3 each carry
   an "AS BUILT" pointer** naming the deviations and the tests that pin them, and the functions'
   own doc comments in `determ.rs`/`vocab.rs` carry the reasoning. Read those, not a summary here.
   Compressed on 2026-08-05 to keep this file usable; nothing was dropped, only moved.

   Four things that are **only** in this file, because no code doc owns them:
   - **The two file formats are genuinely different.** A vocabulary is one term per line with **no
     `=` anywhere**; snippets are `cue = expansion`. Describing both in one sentence reads as if the
     `=` rules apply to both, and carrying that into `Vocabulary::parse` makes it discard every line
     and return empty — with tests written from the same misreading passing happily.
   - ~~The UTF-8 BOM.~~ **FIXED in Step 5** — `without_bom` in `vocab.rs`, stripped once per file
     inside both parsers so Phase 6's settings store inherits it. Two tests. Closed.
   - **The plan says "the corpus checks" Step 3's risk. It cannot** — the extracted history has no
     vocabulary attached, so there is nothing to measure a false-positive rate against. The
     known-accepted test is carrying that weight alone.
   - **Step 12's threshold record must include the min-keying deviation** from Step 3.

4. **Step 4 is DONE** (`transform/determ.rs`, `mechanical_fixes`, 29 tests, commits `931bc28` and
   `114054b`). Four passes in a fixed order — spoken punctuation, whitespace, capitals, trailing
   stop — each depending on the one before. **Four departures from the plan; the plan text and
   `DECISIONS.md` (2026-08-05, "Mechanical fixes") both carry them in full.** Read them there. The
   short form: a determiner guard, capitalisation comparing a term's **first word**, an
   abbreviation guard, and number/date normalisation deliberately not built.

   Three things that are **only** here:
   - **The terminator guard may be inert, and no step may claim otherwise.** It is *anti-correlated
     with need*: a transcriber emitting the literal word *"period"* is unlikely to capitalise the
     next word, so it blocks when the conversion is wanted. Kept because that failure is a miss and
     the alternative is a silent corruption. **Step 6's demonstration must use `new line`**, which
     is not a terminator. The flag that could settle it, `--record-transcripts`, is plan **Step 0**,
     is **not built**, and no remaining 4a step owns it.
   - **`extract_corpus.py` now counts the nine spoken phrases and the abbreviation shapes across
     the 52 rows. Every count is zero. Do not re-run it expecting a different answer.** Unlike the
     filler zeroes this is **not** evidence the feature is unwanted — nobody says "new line" to an
     app that does not support it, so the feature creates its own usage.
   - **The rule the two guards illustrate**, worth carrying to every later step: a *cheap* guard
     against a wrong-direction failure gets built even at 0/52 evidence (`etc.`); an *expensive*
     one gets pinned by a test and written down (`colon cancer` → `": cancer"`, unfixed).

   Also settled: whitespace-only tidying does **not** set `changed` (a flag true on every dictation
   tells Step 5's report nothing); trailing line breaks survive where trailing spaces do not,
   because a break is an explicit spoken command, and the trailing full stop goes *before* them.

   **The Step 3 forward constraint about re-capitalising a corrected word is DISCHARGED** — that is
   what the first-word comparison does. The other Step 3 constraint, correction rewriting inside a
   snippet expansion, is still open and is now item 5's third bullet.

5. **Step 5 is DONE** (`transform/mod.rs`, `Pipeline`/`Policy`/`Outcome`/`Report`/`RefineOutcome`,
   17 tests, plus 3 in `vocab.rs`; commit `96595c0`). **All three decisions it inherited are
   answered, and the plan and `DECISIONS.md` both carry them.** Read them there. Short form: the
   `Policy` holds a `MechanicalPolicy`; the three per-stage functions and `Rewrite` are **no longer
   re-exported** (`mod determ` is private, so they went crate-internal with no edit to `determ.rs`);
   and the deterministic passes **may re-case and re-punctuate a snippet expansion** — recorded, not
   fixed. That also **discharges the last Step 3 forward constraint** (correction inside an
   expansion); no open constraints remain from Steps 1-4.

   Three things that are **only** here:
   - **Three fields the plan specifies were deliberately not built** — `refiner`, `Report.signals`,
     and `run`'s `ctx`. The rule, worth reusing at every 4b step: *build a type now only if 4a fully
     determines its contents.* A placeholder that Step 9 or 10 deletes is worse than a missing type.
     **`RefineOutcome` is the exception and IS built** (minus `Rejected`), because 4a settles it at
     `Disabled`. Consequence to expect: **Step 8 changes `run`'s signature**, it does not just fill
     fields in. That is cheap by then because Step 6 puts both call sites behind one `polish()`.
   - **NEW FINDING, and no document predicted it: the snippet file format is one entry per line, so
     an expansion CANNOT CONTAIN A LINE BREAK.** An email signature — the canonical snippet — is not
     writable today. Found by writing a test that used `\n` and watching `parse` silently drop the
     second half. It means the multi-line harm both sides of the span-protection argument worried
     about **is unreachable through the file format**. Pinned by
     `an_expansion_cannot_contain_a_line_break_which_is_a_format_limit`; the two multi-line pipeline
     tests build their `Snippets` by struct literal instead of parsing. **The fix is a Phase 6
     format decision** (an escape sequence or block syntax) — do not invent one earlier, or there
     are two formats to migrate.
   - **`Report` and `RefineOutcome` deliberately have no `Default`.** A report nobody produced would
     still claim, plausibly and wrongly, that nothing changed and refining was disabled. `Report` is
     built in exactly one place; keep it that way.
   - **The two `Report` flags are NOT independent, and Step 9 depends on knowing that.**
     `deterministic_changed` **ORs in** `snippet_expanded`, so a snippet firing sets both. The
     snippet flag has its own field because Step 9 reads it as a **veto** — never send a pinned
     expansion to a model, whatever its other signals say — not as one more reason to act.
     `deterministic_changed` alone cannot serve: it cannot tell a pinned expansion from a sentence
     capital. The field doc claimed "reported separately" and was **false about its own code**;
     fixed in `74d26e5`. Pinned by `a_snippet_firing_is_reported_on_both_flags`.
   - **`spoken_punctuation` defaults true through three derives** — `Pipeline` → `Policy` →
     `MechanicalPolicy`'s **manual** `Default`. Putting `#[derive(Default)]` on `MechanicalPolicy`
     would silently flip it to `false` for every `..default()` caller. Pinned by
     `a_defaulted_policy_inherits_the_mechanical_default_rather_than_false`.

   Also settled: `Pipeline` **owns** its `Vocabulary` and `Snippets` rather than borrowing — the
   plan's `Option<&dyn TextRefiner>` would have forced `Pipeline<'a>` on every holder for a field
   always `None`.

6. **The user owes one review, and it blocks nothing before plan Step 12.** They must read the
   extracted dictations and delete anything they do not want in a git repository. **Regenerate it
   with `py C:\GenAI\capture\.ai-workflow\extract_corpus.py`**, which writes
   `C:\GenAI\capture\.ai-workflow\corpus_review.jsonl` (gitignored). Only the reviewed subset moves
   to `crates/capture-core/tests/corpus/prototype.jsonl`, which is **not** gitignored — putting it
   there must be an explicit act.

7. **NEXT: plan Step 6, the last step of 4a.** `crates/capture-overlay/examples/dictate.rs`. Must
   leave `cargo test --workspace` green (**323**) and clippy silent. Specifics already settled:
   - One `polish()` helper, called from **both** call sites — line ~289 (first attempt) **and**
     ~639/655 (the retry). Two copies is where drift starts; the retry path has been caught once.
   - Build a `transform::Pipeline` and call `.run(text)`. `run` takes **only** the text.
   - **Before** `deliver()`, never inside it — `deliver()` shows the Preview pill and §5.4 requires
     previewed and injected text to be the same string.
   - `timeline.mark(Stage::Transform)` right after the transform. **`Stage::Transform` already
     exists** in `metrics.rs` (verified 2026-08-05) — nothing to add there.
   - Loading: `CAPTURE_VOCAB` / `CAPTURE_SNIPPETS` env vars naming plain text files; absent = empty;
     a parse failure prints and continues with empty rather than refusing to start.
   - **Done looks like:** a dictation containing "new line" makes a real line break in Notepad, and
     the timeline shows a `transform` stage reading 0 ms. **Use `new line`, not a terminator** —
     item 4's first bullet explains why terminators cannot be demonstrated honestly.
   - Needs `AZURE_API_KEY`, currently unset. That is a user step.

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
