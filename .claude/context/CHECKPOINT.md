# Session checkpoint
_Updated: 2026-08-15 (sixteenth session — silent at login) — main_

_**THE SIXTEENTH SESSION IS THE CURRENT TRUTH. Read this block before anything below it.**_

_The user rebooted, met Capture's console window, and asked for a tray icon and nothing else —
"just like Meeting Scribe silently". Three things shipped, all verified on hardware:_
1. _**`capture.exe` is now a GUI-subsystem binary.** No console at login. `console.rs` acquires
   one for setup commands, for `--set-key` (its own window — a shell reading the same keyboard is
   a race), and for `--console`. Started from a terminal it still attaches and prints everything,
   so `cargo run` and the latency summary are unchanged._
2. _**Launch at login is a Startup-folder shortcut, not the `Run` key.** The `Run` value had
   vanished **again** by 08-15. Decisive new evidence: **Whispr's `Run` value survived**, which
   kills the fifteenth session's "unsigned exe under `C:\GenAI` gets swept" theory. Meeting
   Scribe's Startup-folder `.lnk` also survived. Registry code kept for removal only._
3. _**One Capture per logon session** (named mutex, `single.rs`). Necessary the moment (2)
   started working: two copies inject every dictation twice._

_**Tests 405 → 414, all green. Clippy back to the six pre-existing warnings.** Full rationale in
`DECISIONS.md`, 2026-08-15. `CLAUDE.md`'s structure map is updated. `README.md` and `setup.ps1`
both updated — `setup.ps1` **must** call the exe through `Start-Process -Wait
-RedirectStandardOutput`, because `& capture.exe --status` on a GUI-subsystem binary neither waits
nor captures and silently returns nothing._

_**The one thing not verified from here:** whether a setup command's output is *visible* when
typed by hand in an interactive terminal. Redirected capture is proven; the attach-to-parent case
writes to the console buffer, which the tool harness cannot see. Ask the user to run
`target\release\capture.exe --status` in a PowerShell window and say whether they see two lines._

---

_Everything below is the fifteenth session and earlier. Where it disagrees with the block above,
the block above wins._

_Updated: 2026-08-10 (fifteenth session — icons, README, first push) — main_

_**Capture is now a real program, and the manual test passed.** `capture.exe` stores its key in
Windows Credential Manager, has a **microphone** tray icon, and starts at login. **Working tree
clean, four commits this run:** `c19bd3b` (app shell), `8800036` (tray lifecycle test), `8ffe21e`
(checkpoint) and `5a27d53` (icons + README + test fix). **Tests 405, all green.**_

_**The fourteenth session's checklist is fully discharged.** The user ran every step: key stored,
dictation into Notepad, refine correctly rejected a bad rewrite (`EntityLost`), tray Pause/Resume
closed and reopened the microphone, Quit exited cleanly, `--install-startup` registered and read
back. **First dictation 3170 ms (cold + refine), second 897 ms with refine skipped** — invariant 10
visibly working. Their only complaint was the stock icon, which this session replaced._

_**TWO THINGS ARE OPEN AND BOTH ARE THE USER'S TO ANSWER — do not act ahead of either.**_
1. _**The icon has not been seen yet.** They were asked to run `target\release\capture.exe`, look
   for a blue microphone by the clock, and right-click → Pause to confirm it greys out. The
   automated test proves the two icons are embedded and distinct; **it cannot prove the shell draws
   them or that the user likes them.** Silence is not approval._
2. _**A private GitHub repo was proposed and is awaiting an explicit yes.** Nothing has been
   pushed. Commands are in "Next action". **Do not push without their word.**_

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

**Phase 4.7 (this session): `setup.ps1`. DONE, committed `8afd7c8`, pushed.** A guided installer:
`winget` for the C++ build tools / Rust / Git, then build, `--set-key`, the microphone privacy
page, `--install-startup`, `--status`. **`-CheckOnly` reports and changes nothing, needs no
elevation, and was run green on this machine.** Full rationale in `DECISIONS.md` (2026-08-10,
"`setup.ps1`: a guided installer, and what it refuses to do"). **`README.md` now leads with the
script; the seven manual steps survive below as a fallback, deliberately demoted rather than
duplicated.**

**Phase 4.6 (unplanned, this session): icons and the setup guide. DONE, committed `5a27d53`.**
1. **`crates/capture-app/assets/`** — `make-icons.ps1` draws a microphone with GDI+ and writes
   `capture.ico` (blue, running) and `capture-paused.ico` (grey), eight sizes each. `capture.rc` +
   a new `build.rs` compile them in via `embed-resource` 3.0.11.
2. **`tray.rs`** loads them with `LoadImageW` at `SM_CXSMICON` and swaps on pause.
3. **`README.md`** — set-up for a machine with no compiler on it. **This is the only file in the
   repo written for a *user* rather than a builder; keep the audiences separate.**
4. **One test fixed** that had been failing on any machine where the key was actually stored.

**Two Phase 3 leftovers remain, neither buildable right now:**
1. **Rolling partial transcripts** — blocked on the provider; no live-streaming deployment exists on
   the configured Azure resource. Needs a **formal written deferral**, not an attempt. Still owed.
2. **RDP** — explicitly untested, cannot be exercised on this hardware. Already recorded.

The eighth §8.1 state (`Refining`) was built in Step 13, so all eight now exist.

**Tests: 405 workspace-wide** (13 + 307 + 19 + 4 + 3 + 17 + 42), 2 ignored by choice. **A test count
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

## Decisions — icons and the setup guide

Full record: `DECISIONS.md`, 2026-08-10, "A microphone icon of its own". Short form:

- **Icons are generated from a committed script, not hand-drawn.** A binary `.ico` is a diff nobody
  can read, in a repo whose charter opens by warning about drift. "Make it rounder" is now editing
  the `$Geometry` table at the top of `make-icons.ps1` and re-running.
- **Compiled in as a resource, not drawn at runtime and not loaded from disk.** Runtime
  `CreateIconIndirect` hands us an icon we must `DestroyIcon` (this repo keeps `tests/leaks.rs`
  because the prototype leaked), and it cannot give `capture.exe` its Explorer icon. A `.ico` beside
  the exe would mean the exe alone is not the program.
- **`LoadImageW` at `SM_CXSMICON`, not `LoadIconW`.** The latter always returns the 32-pixel image
  and lets the shell shrink it — the usual cause of a soft tray icon.
- **`LR_SHARED` rejected**; it is documented as unsafe for non-default sizes. `Icons.owned` records
  whether handles came from our resources or the stock fallback, so teardown cannot guess wrong.
- **`build.rs` uses `manifest_required()`** — a missing resource compiler fails the build loudly
  rather than shipping an iconless binary. Invariant 17's reasoning. **This is why the C++ build
  tools are step 1a of the README, not a footnote.**
- **The lowest resource id is the running icon**, because Explorer shows the lowest-numbered icon as
  the file's own. **Not yet visually confirmed — Windows caches file icons hard.**
- **No third "recording" icon.** It needs a new message from the main loop into the tray and the
  overlay already signals recording. Deferred, not rejected.
- **The README names no endpoint, deployment or price** (invariant 7). It points at `--help` and
  `--status` as the truth and sends a different Azure account to `stt/models.rs`. **The hotkey is
  the one thing it states outright, once** — the charter's own evidence for invariant 7 is the
  prototype's README disagreeing with its code about exactly that.
- **Written for "same person, second machine, same Azure account."** Anyone else needs `models.rs`
  edited first, which the guide says in its last section.

---

## Files touched — SIXTEENTH session (2026-08-15, silent at login). UNCOMMITTED.
- `crates\capture-app\src\console.rs` — **new.** `Need` (Incidental/Output/Secret) + `Console`.
  Attach parent console, or allocate; binds CONOUT$/CONIN$ by hand for streams that had no
  handle at start; `fatal()` falls back to a `MessageBoxW` when there is no console at all.
- `crates\capture-app\src\single.rs` — **new.** Named mutex `Local\Capture-<guid>`. Public
  `acquire()`; private `acquire_named()` exists **only** so tests do not fight the real running
  tray copy for the real name.
- `crates\capture-app\src\startup.rs` — **rewritten** around `IShellLinkW`/`IPersistFile` +
  `SHGetKnownFolderPath(FOLDERID_Startup)`. `current()` now returns `Registration`
  (`shortcut: Option<Shortcut>`, `legacy_run: Option<String>`) with `will_start()`. Registry
  submodule kept with `get`/`remove` and **no `set`**.
- `crates\capture-app\src\cli.rs` — `dispatch` split into `parse` (pure) + `execute`.
  `Command::Run{..,console}` and `Command::Setup(Setup)`. `console_need()` maps command → console.
  `--console` added to help. `status()` reports on/BROKEN/off plus a legacy-`Run` warning.
- `crates\capture-app\src\main.rs` — `#![cfg_attr(windows, windows_subsystem = "windows")]`;
  `main` parses → inits console → runs setup and exits, or takes the single-instance lock and
  calls `run(force_preview, deployment)`.
- `crates\capture-app\Cargo.toml` — added `Win32_System_Com`, `Win32_Storage_FileSystem`,
  `Win32_Security`.
- `setup.ps1` — new `Invoke-Capture` helper wrapping `Start-Process -Wait`; all four `& $exePath`
  call sites converted. Still pure ASCII (checked byte-by-byte).
- `README.md` — "The whole thing on one screen" table at the top; step 4 documents the separate
  key window; step 7 rewritten for the shortcut; "Seeing what it is doing" section; three new
  troubleshooting rows and a note about the setting disappearing on managed machines.
- `CLAUDE.md` — structure map updated (`console.rs`, `single.rs`, revised `main.rs`/`startup.rs`).
- `.ai-workflow\DECISIONS.md` — new entry, 2026-08-15.

## Files touched — fifteenth session and earlier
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

**Fifteenth session (commit `5a27d53`):**
- `C:\GenAI\capture\README.md` — **new.** The user-facing setup guide.
- `C:\GenAI\capture\crates\capture-app\assets\` — **new.** `make-icons.ps1`, `capture.rc`,
  `capture.ico`, `capture-paused.ico`. `preview.png` is generated and **gitignored**.
- `C:\GenAI\capture\crates\capture-app\build.rs` — **new.** Compiles the `.rc`.
- `C:\GenAI\capture\crates\capture-app\Cargo.toml` — `embed-resource` build dependency.
- `C:\GenAI\capture\crates\capture-app\src\tray.rs` — `Icons`, `load_icons`, `load_small_icon`,
  `destroy_icons`; `run_message_loop` takes `Icons`; one new test.
- `C:\GenAI\capture\crates\capture-core\src\stt\azure.rs` — the missing-key test rewritten.
- `C:\GenAI\capture\.gitignore` — ignores `crates/capture-app/assets/preview.png`.
- `C:\GenAI\capture\.ai-workflow\DECISIONS.md` — second 2026-08-10 entry.

---

## Working commands
- `cargo test --workspace` — **414 tests** is the baseline to protect (405 before 2026-08-15).
- `target\release\capture.exe --console` — run with a terminal, for the latency summary. Quit the
  tray copy first, or the new one exits as a duplicate.
- `cargo test -p capture-app -- --ignored startup_round_trip` — real Startup-folder round trip.
- **Calling the exe from PowerShell**: `& capture.exe --status` returns nothing now. Use
  `Start-Process -NoNewWindow -Wait -PassThru -RedirectStandardOutput <file>`.
- **Stop the running copy before `cargo build --release`**, or the link fails with `Access is
  denied (os error 5)` on `capture.exe`. `Stop-Process -Name capture -Force`.
- `powershell -ExecutionPolicy Bypass -File crates\capture-app\assets\make-icons.ps1` — redraws both
  icons plus `preview.png` (a contact sheet: both icons, both taskbar colours, true 16-pixel size
  and magnified). **Rebuild afterwards or the change does not reach the binary.**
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

**Sixteenth session:**
- `error: failed to remove file 'target\release\capture.exe' ... Access is denied. (os error 5)`
  → the tray copy is running and holds its own exe. `Stop-Process -Name capture -Force` first.
  **This now happens on every release build**, because Capture starts at login.
- `no method named 'cast' found for struct 'IShellLinkW'` → not a missing API. `cast` comes from
  `windows::core::Interface`, which must be in scope.
- `assertion failed: first.is_some()` in `single::tests` → **the test was wrong, not the code.**
  It took the real mutex name, which the actually-running tray copy already held, so it failed on
  exactly the machines where the feature works. Fixed with a test-only name, same shape as
  `startup`'s `CaptureTestOnly`.
- `call to 'std::mem::drop' with a value that does not implement 'Drop'` (clippy) → `Instance`
  has no `Drop` on purpose; the kernel frees the mutex at process exit. Deleted the `drop()` calls
  and said so in a comment.
- **`& capture.exe --status` from PowerShell returns nothing and `$out.Count` is 0.** Not a bug:
  PowerShell neither waits for nor captures a GUI-subsystem process. Use `Start-Process
  -NoNewWindow -Wait -PassThru -RedirectStandardOutput <file>`. **This silently breaks any script
  that parses the output**, which is why `setup.ps1` grew `Invoke-Capture`.
- `Get-Content` showing `â€”` for an em dash → PowerShell reading UTF-8 as ANSI. Pass
  `-Encoding UTF8`. Not a program fault.
- A bash heredoc (`cat >> file <<'EOF'`) with a long markdown body failed with
  `unexpected EOF while looking for matching '`. Wrote the body with the `Write` tool to the
  scratchpad and `cat`-appended it instead. **Prefer that for long appends.**

**Earlier sessions:**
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
- `Unexpected token 'for' in expression or statement` from a `.ps1` this repo wrote → **an encoding
  fault, not a syntax fault.** Windows PowerShell 5.1 reads a BOM-less UTF-8 script as ANSI, so an
  em dash in a comment becomes three bytes that break the parser. **Keep `.ps1` files pure ASCII**;
  `sed -i 's/\xe2\x80\x94/-/g' <file>` fixes an existing one.
- `assertion failed: matches!(AzureTranscriber::from_env(), Err(SttError::MissingKey))` in
  `stt::azure::tests::a_missing_key_is_reported_rather_than_sent_as_empty` → **not a regression; the
  test was wrong.** It cleared `AZURE_KEY_ENV` and expected a missing key, which stopped being true
  when the key moved to Credential Manager — so it failed on exactly the machines where Capture was
  set up properly. Fixed to resolve a provider with no stored credential instead.
- `target\release\capture.exe --install startup` → `unknown deployment 'startup'`. **A typo, not a
  bug**: the flag is `--install-startup`, and a bare word falls through to the deployment-name slot
  in `cli.rs`. Worth knowing because a mistyped flag reports as a model-name error.

---

## Constraints and gotchas

**Sixteenth session:**
- **`capture.exe` has no console unless it asks for one.** Any new `println!` on the dictation
  path reaches nobody at a login. That is fine for progress chatter and wrong for anything the
  user must act on — those go through `Console::fatal` (dialog) or the overlay.
- **Rust's std treats a write to an absent stdout as a successful write of zero bytes**, so a
  GUI-subsystem binary does not panic on `println!`. Confirmed by the process staying alive when
  launched from the Startup shortcut. Do not "fix" this with `windows_subsystem` removal.
- **`GetLastError` is `unsafe` in `windows` 0.62.2.**
- **`--set-key` opens its own console window** when stdin is not a pipe. Deliberate: a
  GUI-subsystem process returns the shell its prompt immediately, so attaching to the parent
  would leave two readers on one keyboard while an API key is pasted. Piped form is unchanged.
- **UNVERIFIED, and it is the open question for the user:** whether setup-command output is
  *visible* when typed by hand in an interactive terminal. Redirected capture is proven; the
  attach-to-parent case writes to the console screen buffer, which the tool harness cannot read.
  If the user reports seeing nothing, the fix is to make `Need::Output` always allocate its own
  console and pause.
- **The working tree is UNCOMMITTED.** The user was asked and has not yet said yes.

**All sessions:**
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
- **The repo is on GitHub, PRIVATE, at `https://github.com/senjoyee/capture`, remote `origin`,
  `main` tracking.** Pushed 2026-08-10 after the audit below. **Visibility was confirmed by asking
  the server (`gh repo view --json visibility`), not by trusting the `--private` flag** — a public
  repo is indexed within minutes and cannot be un-indexed.
- **The history is 94+ commits, not the "six" a `git log -3` suggests.** Check `git rev-list
  --count HEAD` before telling the user what a push publishes.
- **`gh` 2.93.0, logged in as `senjoyee`** (scopes `gist, read:org, repo, workflow`).
- **`winget` ids verified 2026-08-10 and used in `setup.ps1`:**
  `Microsoft.VisualStudio.2022.BuildTools` (needs `--override` with
  `--add Microsoft.VisualStudio.Workload.VCTools`), `Rustlang.Rustup`, `Git.Git`.
  **The C++ compiler check is `vswhere -requires
  Microsoft.VisualStudio.Component.VC.Tools.x86.x64`** — checking for the *product* in Add/Remove
  Programs is the check that passes while the workload is missing.
- **Publish audit, run 2026-08-10 and clean:** `git ls-files crates/capture-core/tests/corpus/`
  returned **nothing** (no dictation transcripts are tracked), and no key-shaped string appears in
  any commit of `.env` / `.env.example` / `load-env.cmd`. **Re-run both before any first push** —
  they are cheap and unfixable after the fact.
- **What a push would still expose:** `AZURE_ENDPOINT` and `AZURE_FOUNDRY_ENDPOINT` in
  `stt/models.rs`, repeated throughout `DECISIONS.md`, name the user's live Azure resource. Not
  credentials; useless without the key. **This is why the repo must be private.**
- **Work-laptop privacy, flagged to the user and unresolved.** Their git identity here is a
  `softwareone.com` address, every dictated word goes to an Azure endpoint, there is no local STT
  path (§5.6, unbuilt) and no per-app exclusion list (Phase 6). Raised as a policy question,
  deliberately not as an objection.
- **The user owes one manual review before plan Step 12** — read the extracted dictations and
  delete anything they do not want in a git repository. Regenerate with `extract_corpus.py` →
  `corpus_review.jsonl` (gitignored). Only the reviewed subset moves to
  `crates/capture-core/tests/corpus/prototype.jsonl`, which is **not** gitignored; putting it there
  must be an explicit act.
- **A passing unit test is not an accepted feature when the acceptance criterion is visual.** The
  icon test proves two distinct handles load from the binary; it says nothing about what the shell
  draws or what the user thinks of it. Same shape as the `TrackPopupMenu` gap above.
- **The advisor tool works and has now earned its keep fourteen times.** This session it caught the
  push audit that had not been run, insisted the repo be private rather than offered as a choice,
  and spotted that the README told people to clone without ever installing git.
- **Earlier advisor catches, fourteenth session:** it identified
  the correct build order before any code was written (binary → key → tray → autostart), and then
  caught the one real gap in verification: **the tray was a fatal-on-failure path with zero executed
  lines**, tested only through two pure string helpers. That produced
  `the_tray_starts_and_shuts_down_cleanly`. Earlier catches are recorded in `DECISIONS.md`.
  **Pattern worth carrying: several of its best catches were errors in this checkpoint's own
  wording or the plan's, not in code** — a confidently-worded note is exactly what a cold session
  implements without questioning. **Call it before writing, not after.**

---

## Next action

**THE SINGLE NEXT STEP: wait for the user's answer to one question, then commit.**

They were asked to run `target\release\capture.exe --status` in a PowerShell window and say
whether the status lines appear on screen.
- **If yes** — nothing more to do there. Commit the sixteenth session's work (see "Files touched
  — SIXTEENTH session"; `console.rs` and `single.rs` are untracked). Nothing has been pushed.
- **If no** — the output is going somewhere nobody reads. Change `console::imp::init`'s
  `Need::Output` arm to allocate its own console instead of attaching to the parent, which makes
  every setup command open a small window that pauses on exit. `setup.ps1` is unaffected either
  way, because it redirects explicitly.

They may also want a second reboot as final proof: log out and back in, and confirm a tray icon
with no window. The Startup shortcut is installed and points at the current build.

---

**RESOLVED IN THE SIXTEENTH SESSION — see the block at the top of this file.** The finding below
was correct about the symptom and wrong about the cause: Whispr's `Run` value survived the same
period, so it was not a sweep of unsigned exes under `C:\GenAI`. Launch at login is now a
Startup-folder shortcut. Keep the text below as the evidence trail; do not act on its
instructions.

**THE (HISTORICAL) LIVE FINDING: `--install-startup` does not stick on this machine.**

The user ran `--install-startup` on 08-10 and **both they and `--status` confirmed it on**. Roughly
an hour later `HKCU\...\Run` had **no Capture value at all**. Nothing in this session removes it:
`startup::tests::startup_round_trip` is `#[ignore]` and reported ignored in every run.

**Evidence, not conclusion.** The prototype's `Whispr` value **survived** in the same key, so this
was not a blanket clear-out. The machine runs **Admin By Request** (`ABR Switchback` in the same
Run key) and is corporate-managed. A freshly built unsigned exe under `C:\GenAI\` registering for
login is a plausible target for endpoint security, and `CLAUDE.md`'s "Sensitivities" section
predicted exactly this class of friction.

**The user was asked to re-run `--install-startup` and watch whether it survives a day or two.**
Get that answer before doing anything else here. If it vanishes again:
- **Do not work around it.** Signing the binary is the real fix and is a Phase 7 item.
- **It becomes a product fact worth writing down** — launch-at-login is unreliable on managed
  machines — and belongs in `README.md`'s troubleshooting table and in `DECISIONS.md`.
- Consider whether `--status` should say "registered, but the entry is gone" rather than a bare
  "off", since silent disappearance is the whole problem.

---

**Two smaller items still waiting on the user. Neither is code.**

1. **The icon verdict.** They were asked to run `target\release\capture.exe` and confirm a blue
   microphone appears by the clock, then right-click → Pause and confirm it greys out. **If they
   want it changed, that is the `$Geometry` table or the two `Color` lines at the top of
   `make-icons.ps1`, then re-run the script and `cargo build --release`.** Do not redraw it in code.
2. **The GitHub repo, awaiting an explicit yes.** Proposed verbatim, nothing else:
   - `gh repo create capture --private --source=. --remote=origin`
   - `git push -u origin main`
   **Private is not negotiable while `models.rs` names their Azure resource.** If they decline,
   remove the "or by cloning it" hedge from README step 2 instead.
3. **Immediately after a successful push:** the README is out of step with the transport. Step 2
   currently says copy the folder and hedges about cloning, and **git is not in step 1**. Add git to
   the install step and replace step 2 with the real `git clone <url>` line. Someone following the
   guide on a clean machine otherwise hits `git: command not found`.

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
5. **Phase 6 polish that the app shell made obvious:** vocabulary and snippets still come from
   `CAPTURE_VOCAB` / `CAPTURE_SNIPPETS` environment variables — which have **exactly the same
   "invisible to a double-clicked exe" problem the API key just had**, and the same fix shape.
   **Nobody has raised this yet; it is a genuine hole.** (The stock-icon half of this item was
   closed in `5a27d53`.)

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
