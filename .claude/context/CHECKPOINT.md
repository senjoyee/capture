# Session checkpoint
_Updated: 2026-08-10 (fourteenth session — the app shell) — main_

_**Capture is now a real program.** `capture.exe` exists, stores its key in Windows Credential
Manager, has a tray icon, and can start at login. **Working tree clean, two commits:** `c19bd3b`
(the app shell) and `8800036` (the tray lifecycle test). **Tests 403, all green; clippy clean on
all new code** (six pre-existing warnings remain in `validate.rs` and `signals.rs` — not mine, not
touched)._

_**The user is testing right now.** They were given a nine-step numbered checklist and asked to
report back **once**, in one message. **Do not re-explain the build to them; do not send more test
instructions until they reply.** What they cannot have tested before replying: the tray context
menu (needs a real mouse click — `TrackPopupMenu` is the only new code path with no automated
coverage), dictation into their real apps, and the reboot._

_**Their standing goal has been "stop building, start using it" since 2026-08-05.** The app shell
was built specifically to discharge it. Phase 5 is next but is not urgent ahead of their feedback._

_**WRITING STYLE — the user said plainly on 08-05 that explanations were "too overwhelming".**
Their global `CLAUDE.md` asks for plain English, short sentences, no undefined jargon, numbered
steps. Keep Win32 names, commit hashes and internal vocabulary in this file and `DECISIONS.md`,
never in messages to them. Talk about "the pill", "the tray icon", "the terminal"._

## Objective
Building Capture, a Windows tray dictation utility (hold key, speak, polished text appears at
cursor). `PRODUCT.md` and `CLAUDE.md` in the repo root are the charter and invariants.

---

## Current state

**Phases 0-3 complete and signed off.** G1 measured p50 626 ms / p95 789 ms (Phase 2 exit) against
a budget of p50 < 800 / p95 < 1200. G2 holds. Phase 3's §9.6 display matrix passed on hardware and
is closed. **All of it is written up in `.ai-workflow/DECISIONS.md` — read it there, do not
re-derive.**

**Phase 4 (Transform) — 4a complete, 4b built through Step 13.** Steps 1-13 are done and each
carries an "AS BUILT" pointer in `PHASE4-PLAN.md` plus a full entry in `DECISIONS.md`. **Do not
re-brief, re-write or "fix" any of them.** Step 14 (pre-transcription biasing) is deliberately
unbuilt and is the strongest candidate to split out of Phase 4 entirely. Step 12's live 20-dictation
measurement is still open — the offline corpus run gave skip 82.7% / attempt 17.3%.

**Phase 4.5 (unplanned, this session): the app shell. DONE.** Four pieces:
1. **`crates/capture-app`** → `capture.exe`. `dictate.rs` was **moved** here as `main.rs`.
2. **`capture-core/src/secret.rs`** — the API key in Windows Credential Manager. **Invariant 11 is
   met for the first time.**
3. **`capture-app/src/tray.rs`** — notification-area icon, own thread, Pause/Resume/Quit.
4. **`capture-app/src/startup.rs` + `cli.rs`** — launch at login and the one-time setup commands.

**Two Phase 3 leftovers remain, neither buildable right now:**
1. **Rolling partial transcripts** — blocked on the provider; no live-streaming deployment exists on
   the configured Azure resource. Needs a **formal written deferral**, not an attempt. Still owed.
2. **RDP** — explicitly untested, cannot be exercised on this hardware. Already recorded.

The eighth §8.1 state (`Refining`) was built in Step 13, so all eight now exist.

**Tests: 403 workspace-wide** (12 + 307 + 19 + 4 + 3 + 17 + 42), 2 ignored by choice. **A test count
that has not moved is the failure signal on this repo** — a new module is not compiled until its
parent has a `mod` line, so `cargo test` returns the old count and looks like success. Write the
`mod` line in the same edit that creates the file. **Keep this number current.**

---

## Decisions — the app shell

Full record: `DECISIONS.md`, 2026-08-10, "Capture becomes an application". Short form:

- **Packaging and invariant 11 were the same problem, so they landed together.** `load-env.cmd`
  sets `AZURE_API_KEY` **in the command window that runs it**. A process started from Explorer, the
  Start menu, or at login inherits nothing from it. The environment was not merely the insecure
  option — it was structurally incapable of feeding a background tray utility.
- **`key_from_env` resolves environment-first, credential-store-second.** Backwards-looking for a
  security module, and deliberate: it keeps every existing test and `cargo run` working unchanged,
  and gives a per-run override. Invariant 11 asks for "not plaintext on disk"; an environment
  variable is not on disk. **An empty or whitespace-only env value falls through rather than
  winning** — otherwise a stale `AZURE_API_KEY=` in a shell profile masks a perfectly good stored
  key, which is the baffling case.
- **The tray gets its own thread.** Not the hook's message loop: `capture-core::hotkey` is named in
  `CLAUDE.md` as *the audit surface*, and it is the wrong crate anyway (invariant 15). Not the
  overlay's: its window is layered, click-through and topmost, and that activation story took all of
  Phase 3 to get right.
- **The tray window is hidden but NOT `HWND_MESSAGE`.** Message-only windows do not receive
  broadcasts, and `TaskbarCreated` is the broadcast that restores the icon when Explorer restarts.
  An icon that vanishes until reboot reads as a crash.
- **`tray::start()` failing is fatal.** Running on with a keyboard hook installed, no window and no
  menu would leave Task Manager as the only exit path.
- **The console window is kept, deliberately.** No `#![windows_subsystem = "windows"]`. The
  per-stage latency summary has nowhere else to go, and `CLAUDE.md` requires it visible from Phase
  0. Phase 7's diagnostics pane earns the right to hide it. **This is a known quirk the user has
  been told about, including that it will appear at every login if they enable startup.**
- **`HKCU` Run key, never `HKLM`** — per-user, no elevation, and visible in Task Manager's Startup
  tab. That visibility is the point for something holding a keyboard hook.
- **One binary, not a separate `capture-setup.exe`** — `--set-key` writes the target the dictation
  path reads and `--install-startup` registers the path that will actually launch, both by
  construction rather than by agreement.
- **Invariant 12 is still unmet and was not softened.** No spool; a crash or restart loses the
  recording. Daily use raises the cost of that gap rather than lowering it.

---

## Files touched this session
- `C:\GenAI\capture\crates\capture-app\` — **new crate.** `Cargo.toml`, `src/main.rs` (moved from
  `capture-overlay/examples/dictate.rs`), `src/tray.rs`, `src/startup.rs`, `src/cli.rs`.
- `C:\GenAI\capture\crates\capture-core\src\secret.rs` — **new.** The only place that knows how a
  secret is persisted.
- `C:\GenAI\capture\crates\capture-core\src\stt\mod.rs` — `key_from_env` now delegates to
  `secret::resolve`; new `key_target`; `SttError::MissingKey` reworded to name `--set-key`.
- `C:\GenAI\capture\crates\capture-core\src\lib.rs`, `Cargo.toml` — `pub mod secret`, plus the
  `Win32_Security_Credentials` feature.
- `C:\GenAI\capture\Cargo.toml` — `capture-app` added to members.
- `C:\GenAI\capture\CLAUDE.md` — structure map updated with the new crate and `secret.rs`.
- `C:\GenAI\capture\.ai-workflow\DECISIONS.md` — new entry, 2026-08-10.
- `C:\GenAI\capture\.ai-workflow\PHASE4-PLAN.md` — the two *runnable* commands repointed at
  `capture-app`. **Historical references to `dictate.rs` were left alone on purpose.**
- `C:\GenAI\capture\.env.example` — now says `--set-key` is the supported route.

---

## Working commands
- `cargo test --workspace` — **403 tests** is the baseline to protect.
- `cargo clippy --workspace --all-targets` — six pre-existing warnings (`validate.rs` x3,
  `signals.rs` x3). **Anything beyond those six is new and is yours.**
- `cargo build --release -p capture-app` → `target\release\capture.exe`.
- `cargo run --release -p capture-app` — run it from a checkout. `--preview` forces preview.
- `target\release\capture.exe --status` — safe, read-only, reveals no secret. **Best first probe.**
- `target\release\capture.exe --set-key` / `--forget-key` / `--install-startup` /
  `--uninstall-startup` / `--help`.
- `echo "value" | target\release\capture.exe --set-key` — the piped path works and is how the
  key store was tested without touching the user's real key.
- `cargo test -p capture-core --lib -- --ignored round_trip` — real Credential Manager round trip.
- `cargo test -p capture-app -- --ignored startup_round_trip` — real Run-key round trip.
- `cargo test -p capture-overlay --lib` — 42 tests. **Use `--lib` while the app is running.**
- `py C:\GenAI\capture\.ai-workflow\extract_corpus.py` — regenerates the corpus extract next to the
  script (gitignored). Python 3.14.5 as `py`; there is **no `sqlite3` CLI** on this machine.

---

## Errors and resolutions
- `error: linking with link.exe failed: exit code: 1104` → the app or an example was still running
  and holding its own .exe. Use `--lib`, or close it. **Not a code failure.**
- `warning: unsafe block missing a safety comment` (clippy `undocumented_unsafe_blocks`) → the
  `// SAFETY:` comment must be on the line **immediately preceding** the `unsafe` block, not above
  the enclosing `match` or `let`. Move it inside the arm.
- `unused WIN32_ERROR that must be used` → `RegCloseKey` returns a status. `let _ = unsafe {...}`.
- `unresolved import windows::Win32::System::Console` → a missing **Cargo feature**, not a missing
  API. The `windows` crate gates every module; add the feature to `Cargo.toml`. Same shape for
  `Win32_Security_Credentials` and `Win32_System_Registry`.
- `assertion left == right failed: left: " from-env " right: "from-env"` → **a real bug my own test
  caught**: `clean()` trimmed *before* stripping quotes, so `" abc "` kept its inner spaces. Trim
  again after unquoting. The symptom in production would have been a 401 that looks like a wrong
  key.
- `error: pathspec '...' did not match any file(s) known to git` → a PowerShell here-string commit
  message containing **double quotes**, re-parsed when the argument reaches git. **This session used
  the Bash tool with `git commit -m "$(cat <<'EOF' ... EOF)"` and it worked cleanly — prefer that.**
- **`git commit -F <file>` reports exit code 255 while succeeding** under PowerShell (git's identity
  notice on stderr). **Confirm with `git log --oneline -1`; do not re-commit.**
- **`cargo clippy ... | Select-String "warning"` returning nothing proves nothing** — identical
  whether clippy was silent or the command failed early. Run it plain and read the output.
- **`clippy --fix` can gut a test silently.** At `window.rs:887` its suggested `dangling_mut` would
  have given two stand-in handles the *same* value, making a whole assertion vacuous. Never apply it
  blind.
- `Agent terminated early due to an API error: You've hit your session limit` → a rate limit, not a
  code fault. **Check `git status` before assuming a delegated step ran or did not run.**

---

## Constraints and gotchas
- **Repo follows a strict invariant list in `CLAUDE.md`.** Read it before touching audio, injection
  or model-config code. Violations are the highest-severity bugs available.
- **Invariant 7:** no model ID, endpoint URL or price outside `stt/models.rs`.
- **The key now lives in Windows Credential Manager under `Capture/AzureApiKey`.** `AZURE_API_KEY`
  still overrides it if set. Never write a real key into a test, a log, or this file.
- **`CredentialBlobSize` is in BYTES, not characters.** The key is stored as UTF-8 precisely so
  there is no character count to reach for by mistake.
- **Verify Win32 signatures against the vendored crate source, not from memory.** Everything this
  session was checked at
  `~/.cargo/registry/src/index.crates.io-*/windows-0.62.2/src/Windows/Win32/...`. `grep` for
  `pub unsafe fn <Name>` and `pub const <CONST>`. It caught `TPM_RETURNCMD_NONBLOCKING`, which does
  not exist.
- **Sent vs posted is a live hazard in `window.rs`.** `message_loop`'s `match msg.message` sees
  *only posted* messages. `WM_NCHITTEST`, `WM_DPICHANGED`, `WM_DISPLAYCHANGE` are **sent** and must
  be handled in `wndproc` or re-posted. **Check MSDN for the word "sent" before adding any message
  to that match.** The tray adds no new window message, so it stays clear of this.
- **A unit test that calls a handler directly proves nothing about whether Windows calls it.** This
  is how the overlay's routing defect survived. The tray's `the_tray_starts_and_shuts_down_cleanly`
  exists because three string tests would have passed with window creation completely broken.
- **`TrackPopupMenu` is the one new code path with no automated coverage.** It needs a real click.
- **The harness and overlay are hardware-verified code.** Keep diffs small; re-run the display
  checks if `state.rs` or `render.rs` change.
- **Prototype at `C:\GenAI\whispr` — the source directory is GONE.** Only its history database
  survives, at `%APPDATA%\com.whispr.app\history.db`. Do not send anyone to read its code.
- **User preference (in memory): one test instruction per message, not batched.** Reconciled with
  "no back-and-forths" this session as **one message containing a numbered list they work through
  and report on once** — not ten messages, and not five commands mashed into a paragraph.
- **Work-laptop privacy, flagged to the user and unresolved.** Their git identity here is a
  `softwareone.com` address, every dictated word goes to an Azure endpoint, there is no local STT
  path (§5.6, unbuilt) and no per-app exclusion list (Phase 6). Raised as a policy question,
  deliberately not as an objection.
- **The user owes one manual review before plan Step 12** — read the extracted dictations and
  delete anything they do not want in a git repository. Regenerate with `extract_corpus.py` →
  `corpus_review.jsonl` (gitignored). Only the reviewed subset moves to
  `crates/capture-core/tests/corpus/prototype.jsonl`, which is **not** gitignored; putting it there
  must be an explicit act.
- **The advisor tool works and has now earned its keep thirteen times.** This session it identified
  the correct build order before any code was written (binary → key → tray → autostart), and then
  caught the one real gap in verification: **the tray was a fatal-on-failure path with zero executed
  lines**, tested only through two pure string helpers. That produced
  `the_tray_starts_and_shuts_down_cleanly`. Earlier catches are recorded in `DECISIONS.md`.
  **Pattern worth carrying: several of its best catches were errors in this checkpoint's own
  wording or the plan's, not in code** — a confidently-worded note is exactly what a cold session
  implements without questioning. **Call it before writing, not after.**

---

## Next action

**FIRST: wait for the user's test report.** It is a single message covering nine steps. Read it
whole before acting; several items may share one root cause.

Known-likely follow-ups from that report, in the order they would matter:
1. **Tray context menu defects** — the untested path. `show_menu` in `tray.rs`. The
   `SetForegroundWindow`-before / `PostMessageW`-after pair around `TrackPopupMenu` is the
   documented fix for a menu that will not dismiss; if the menu misbehaves, look there first.
2. **Quit not exiting cleanly** — `Drop` posts `WM_TRAY_QUIT` then joins. The automated test covers
   this, but not while a menu is open.
3. **Hotkey feel / injection into their real apps** — behaviour that predates this session.

**THEN, in priority order:**

1. **Phase 5 — durability. The next real phase.** Invariant 12: spool audio to disk before the first
   network call, so a failed dictation survives a restart. `PRODUCT.md` §7.1 puts `queue` under
   `crates/capture-core/src/`. This is now the largest live gap, and daily use raises its cost.
2. **Plan Step 12's live measurement** — 20 dictations with refine on, recording the split latency
   report, skip rate and rejection rate. **This is now cheap**, because the user is dictating for
   real rather than staging a measurement session. Pass: `meets_g1()` still true, skip rate 60-85%,
   rejection rate <5%, refined-subset p95 <1200 ms. It is Phase 4's exit criterion.
3. **The formal written deferral of rolling partial transcripts**, owed since Phase 3. Blocked on
   the provider, not on effort. Do not let it lapse.
4. **Plan Step 14 (pre-transcription biasing)** — deliberately last, and the strongest candidate to
   split out of Phase 4 entirely. A `prompt` hint can leak into the transcript and nothing validates
   transcription output the way the gate validates refiner output.
5. **Phase 6 polish that the app shell made obvious:** a real icon (it uses the stock application
   icon), and vocabulary/snippets still come from `CAPTURE_VOCAB` / `CAPTURE_SNIPPETS` env vars —
   which have exactly the same "invisible to a double-clicked exe" problem the API key just had.
   **Nobody has raised this yet; it is a genuine hole.**

---

## Subagent tiers (workflow, not Capture code)

Three tier agents in `C:\Users\joyee.sen\.claude\agents\` — `tier-haiku.md`, `tier-sonnet.md`,
`tier-opus.md`. **Verified working 2026-08-02**: each self-reported a distinct model, so the
`model:` frontmatter genuinely takes effect and delegating *is* the model choice.

**Measured cost floor (do not re-derive).** A subagent answering one sentence with zero tool calls
still burned 14k-34k tokens; a real one-symbol lookup cost 27,298. Consequences:
- Delegation **increases** total tokens. It saves *money* only when the subagent's work exceeds ~25k.
- The real win is context isolation: a wide search adds ~1k to the parent instead of 40k, and parent
  size is re-billed every turn.
- So: delegate wide searches and self-contained multi-file work; do small lookups and single-file
  edits inline. **The Phase 4 plan (149k in the subagent, ~4k in the parent) is the archetype of a
  good delegation.**

**NOTE: this session's harness said "do not spawn agents unless the user asks", which overrides the
global `CLAUDE.md` routing table.** The app shell was built inline and that was correct. Check the
active harness instructions before assuming the tier table applies.

**Keeping the tiers available is nearly free** — all three definitions measured **649 tokens**
combined. Never remove them for cost reasons; the expense is the cold start when one runs.

**Bigger cost lever than tiering: context size.** Checkpoint-and-`/clear` after each finished piece
of work saves more than tier routing does. Measured 2026-08-03: `/context` reported 393.9k used, of
which **365.9k (93%) was conversation messages**. **The `claude-api` skill is the single most
expensive thing invoked so far** — 100k+ tokens of reference that stay for the session. Its own SKIP
rule applies here: a grep for `openai` hits `crates/capture-core/src/stt/`, so **skip it in this
repo** rather than invoking it.

**The context hook detects; it never clears.** By design it tells the assistant to checkpoint and
then tell the user — `/clear` stays the user's command.

**Effort recommendation for this repo** (Opus 5 supports low/medium/high/xhigh/max):
`xhigh` for Win32 debugging, `unsafe`, and invariant-sensitive changes; `medium` for docs, tests and
following an existing pattern; `low` for lookups and config edits. Keep Opus 5 as the parent
regardless — the parent routes and holds the re-billed context.

Pricing (per 1M tokens): Opus 5 $5/$25, Sonnet 5 **$2/$10 introductory only through 2026-08-31,
then $3/$15**, Haiku 4.5 $1/$5. Cache reads ~0.1x, writes ~1.25x.
