# Recording pill: always shows, looks better — plan (tier-opus, 2026-11-29)

Context: user scrapped all live transcription (near-live `a149866` reverted in the working tree;
realtime probe + ElevenLabs plan in `git stash` "realtime streaming probe + ElevenLabs plan
(abandoned 2026-11-29)"). Code equals `4ceeb7e`. User asked: "make sure [the wave] shows up
everytime and also that it looks more fancy." No detail on when it fails.

## Job 1 findings (ranked)
1. REAL: pill shown only after `queue.begin` (file create + encrypt + fsync + SQLite full sync, 2 s
   busy timeout) — `session.rs:236-247`, `queue.rs:152-154,185-201,522`. Late/flashing pill.
2. REAL: `queue.begin` failure shows Failed then posts Cancel -> Discard -> nothing pending ->
   `overlay.hide()` (`session.rs:249-252,272-281`, `ptt.rs:263-267`). Error visible ~25 ms, only
   `eprintln!` (lost under GUI subsystem).
3. REAL: `window.rs:689-697` passes `HWND_TOPMOST` with `SWP_NOZORDER`, so z-order is never
   re-raised; later topmost windows can cover the pill.
4. Gap (invariant 17): draw errors discarded (`window.rs:719`, `window.rs:571`); `render.rs:361-391`
   early `?` after `BeginDraw` skips `EndDraw`.
5. Unproven: elevated foreground window likely blocks the low-level hook (UIPI); hook silently
   removed on timeout (documented). Out of scope.
6. By design: pill on focused window's monitor (`window.rs:633-642`).
Ruled out: show before window ready; stale dismiss timer; short taps; hands-free.

Questions for user: (1) when the wave didn't show, were words still typed? (2) which app, admin?,
more than one screen?

## Job 2 — current drawing
24 bars from one number (last ~2 ms RMS, sqrt), fixed triangle (`render.rs:862-892`); 30 ms
redraw (`window.rs:93`); fixed near-black (`render.rs:401`); bars end ~249 DIP, hint column starts
230 DIP (overlap). Chosen: Option A "live waveform" — dB-scaled smoothed level, scrolling history
(newest right), rounded bars, cyan->violet gradient, older bars fade, pulsing halo behind red dot,
subtle vertical gradient + hairline border on all states, ~60 fps, same pill size. Rejected: path
curve (more code), drop shadow (window must grow -> click geometry changes), fake motion, theming.

## Steps (S = implementation agent, M = main session notes)
Independent: 1, 2, 3, 7. Ordered: 4 -> 5 -> 6. 3 and 5 both edit `window.rs`: run sequentially.
Done for every step: `cargo test --workspace` green; `cargo clippy --workspace --all-targets` only
the 6 old warnings (validate.rs x3, signals.rs x3).

1. [J1][S] `crates/capture-app/src/session.rs` StartCapture (236-253): move `started =
   Instant::now(); overlay.show(Recording{since: started, locked: false})` before `queue.begin`,
   remove later show. `let mut start_failed = false;` before loop; false at start of StartCapture;
   true in `queue.begin` error branch before `hook.post(Event::Cancel)`. Discard: `None => if
   !std::mem::take(&mut start_failed) { overlay.hide() }`. Done: start failure leaves Failed pill.
2. [J1][S] `crates/capture-overlay/src/window.rs` `position()` (~689-697): flags `SWP_NOSIZE |
   SWP_NOACTIVATE` (drop `SWP_NOZORDER`); comment why.
3. [J1][S] `window.rs` diagnostics: `fn report(kind, detail)` -> `eprintln!` + append `"<unix secs>
   <kind> <detail>"` to `%LOCALAPPDATA%\Capture\overlay.log`, max 50 lines/run (atomic counter);
   state variant name only, never text or app names. Call on `draw` error in `redraw`; failed
   `Renderer::new` in `rebuild_if_needed`; `IsWindowVisible(hwnd)` false after `ShowWindow` in
   `apply`. Done: no log file after normal use.
4. [J2][S] New `crates/capture-overlay/src/meter.rs` (pure), `mod meter;` in `lib.rs`.
   `METER_BARS = 20`; `loudness(rms)`: 20*log10(rms) over -50..-15 dBFS -> 0..1, NaN/<=0 -> 0.
   `Meter { env, history, since_push }`: `new`, `reset`, `tick(raw_rms, dt)` (dt <= 100 ms; a =
   1-exp(-dt/tau), tau 30 ms up / 200 ms down; every 50 ms shift left + push env), `bars()` (last =
   live env). Tests: loudness 0/NaN/1e-9 -> 0, -15 dBFS ~1, monotonic; loud from silence > 0.5 in
   50 ms; decay < 0.05 in 1 s; shift after 50 ms; reset zeroes; all in 0..1.
5. [J2][S] `window.rs`: `meter: Meter`, `last_tick: Instant` on `Win`; TIMER_ANIMATE computes dt,
   `meter.tick(level, dt)` only in Recording, redraw; `apply` on entering Recording: `meter.reset()`,
   level 0, reset `last_tick`; `redraw` passes `&win.meter.bars()`; `ANIMATE_MS` 30 -> 16 (doc).
6. [J2][S] `render.rs`: `draw(hwnd, state, bars: &[f32; METER_BARS], elapsed)`; `EndDraw` always
   runs. `draw_background`: vertical gradient (30,30,35,a.90)->(14,14,17,a.90) over `height_dip` +
   hairline rounded rect inset 0.5 DIP, 1 DIP, white a.10. `draw_meter`: 104..222 DIP, const-assert
   222 < `DEFAULT_WIDTH_DIP - HINT_WIDE_DIP`; 20 slots, bar 3 DIP wide centred, height 3 + 25*v,
   centred vertically, radius 1.5; one horizontal gradient (80,200,255)->(170,125,255); per-bar
   opacity 0.35 + 0.65*i/19; remove triangle. Dot halo before dot: radial gradient r 13, stops 0.45
   accent a.55, 1.0 accent a0, opacity 0.35 + 0.65*(0.5+0.5*sin(2*pi*t/1.2 s)). Keep locked ring.
7. [J2][S] `crates/capture-overlay/examples/states.rs`: replace fixed `set_level(0.6)` with a
   thread feeding speech-like level every 15 ms (~300 ms bursts RMS 0.02-0.15, 400 ms of 0.001).
8. [M] `CLAUDE.md` structure line for `meter.rs`; `DECISIONS.md` entry (live text removed; topmost
   fix; dB meter; shadow deferred); CHECKPOINT.

## Risks
Real cause of user's missing pill unproven; 60 fps CPU unmeasured (if > ~1-2 %, ANIMATE_MS back to
30); -50/-15 dB range is a guess; pulse ignores "Animation effects" off; UIPI claim unverified.

## Live checks (one per message)
1 `cargo run -p capture-overlay --example states` -> `recording`: moving bars, pulsing dot;
2 `locked`: hint doesn't touch bars; 3 transcribing/inserted/blocked/preview/failed: same style,
buttons click; 4 quit tray copy, `cargo build --release -p capture-app`, start exe; 5 10 dictations
in Notepad: pill every time at key-down; 6 Calculator "Keep on top" over bottom-centre: pill above
it; 7 silent then speak: low then rising bars; 8 hold 10 s, Task Manager < ~2 % CPU; 9 admin
PowerShell + hotkey: nothing (confirms finding 5); 10 no/empty `%LOCALAPPDATA%\Capture\overlay.log`.
