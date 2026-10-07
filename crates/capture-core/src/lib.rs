//! `capture-core` — the headless core of Capture.
//!
//! Read `PRODUCT.md` for what Capture is and `CLAUDE.md` for the invariants this crate is
//! built to. The short version: hold a key, speak, and polished text appears at the cursor
//! in whatever application already has focus.
//!
//! **Charter invariant 15: this crate has no UI dependency.** No Tauri, no webview, no
//! window-handle types in its public API. Everything here is testable headlessly, and both
//! front ends — the native Win32 overlay and the Tauri settings window — are consumers of
//! it. A window handle crosses the boundary as a plain `isize` ([`target::TargetIdentity`])
//! for exactly this reason.
//!
//! ## Phase 0 (current)
//!
//! - [`time`] — monotonic milliseconds, so the state machine is testable without sleeping.
//! - [`ptt`] — the push-to-talk state machine, pure, with `Cancel` as a real state.
//! - [`audio`] — lock-free ring, pre-roll buffer, and the single consumer thread.
//! - [`hotkey`] — the WH_KEYBOARD_LL hook. The audit surface; read its module docs.
//! - [`inject`] — text injection, and the re-verification gate that guards it (G2).
//! - [`target`] — window identity capture and re-verification (G2).
//! - [`secret`] — the API key, in Windows Credential Manager (invariant 11).
//!
//! Still to come: `stt` (Phase 1–2), `inject` (Phase 1),
//! `queue` (Phase 5), `store` (Phase 6), `metrics` (Phase 2).

pub mod audio;
pub mod hotkey;
pub mod inject;
pub mod metrics;
pub mod ptt;
pub mod queue;
pub mod secret;
pub mod stt;
pub mod target;
pub mod time;
pub mod transform;

pub use inject::{Injection, inject};
pub use ptt::{Action, Event, Ptt, State};
pub use target::{TargetIdentity, Verification};
pub use time::{Clock, Millis};
