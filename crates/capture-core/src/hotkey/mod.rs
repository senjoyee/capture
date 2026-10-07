//! The keyboard hook: the only place synthetic-looking keyboard surveillance lives.
//!
//! §7.8 replaces the prototype's `global-shortcut` plugin with an owned `WH_KEYBOARD_LL`
//! hook, because the plugin abstraction cannot express modifier-only holds, double-tap
//! patterns, or per-key pass-through decisions — and pass-through is a correctness
//! requirement, not a nicety (see [`Binding`] and `Ptt::consumes_escape`).
//!
//! ## This module is the audit surface
//!
//! `CLAUDE.md` is explicit that a low-level keyboard hook, microphone capture, clipboard
//! access and synthetic input are collectively the behavioural signature of a keylogger,
//! that this is inherent to what the product does, and that the response is to isolate the
//! hook in one auditable module and document it honestly. This is that module. Its
//! entire contract:
//!
//! - It observes key events process-wide, because a global hotkey has no other mechanism.
//! - It **records nothing**. No key is stored, logged, counted, or transmitted. The only
//!   state kept across events is the PTT machine's own, which is five variants and a
//!   timestamp.
//! - It forwards every key it does not own by calling `CallNextHookEx` unchanged.
//! - It swallows exactly two things: the configured dictate binding, and `Esc` while that
//!   binding is physically held (§7.8).
//!
//! Anything beyond that list is a defect, and a change that widens the list needs a
//! decision record, not a commit message.
//!
//! ## Why the state machine lives on the hook thread
//!
//! A low-level hook callback must decide *synchronously* whether to swallow a keystroke.
//! Windows removes hooks that exceed `LowLevelHooksTimeout`, so the callback must never
//! block. Putting [`crate::ptt::Ptt`] behind a mutex owned by another thread would mean
//! taking a lock inside the callback to answer `consumes_escape()` — the same class of
//! mistake as Whispr locking inside the audio callback.
//!
//! So the machine lives on the hook thread and the callback owns it outright.
//! `consumes_escape()` becomes a plain field read, and the resulting [`crate::ptt::Action`]s
//! are posted to the application over a channel. Nothing on the keystroke path waits on
//! anything.
//!
//! ## Why the tap timer is a `SetTimer`, not a spawned thread
//!
//! `Action::ArmTapTimer` needs something to fire `Event::TapTimerFired` one double-tap
//! window later. Spawning a thread or task per tap would reintroduce §4.4's leak in a new
//! place — one per tap this time instead of one per recording. The hook thread already
//! runs a message loop (a `WH_KEYBOARD_LL` hook requires one), so the timer is a
//! `SetTimer` on that loop: no allocation, no thread, and it dies with the loop.

#[cfg(windows)]
mod hook;

mod binding;

pub use binding::{Binding, Key, Modifiers};

#[cfg(windows)]
pub use hook::{HookError, HotkeyHook, ProcessingGate};
