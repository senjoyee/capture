//! Injection gate tests — G2.
//!
//! These deliberately never inject anything. Every case targets a window that does not
//! hold focus, so the assertion is that Capture *refuses*. A test that actually
//! synthesised input would type into whatever window happened to be focused on the
//! machine running it, which is the exact failure this module exists to prevent.
//!
//! The positive path — text reaching a window that really is focused — cannot be
//! unit-tested and is §9.4's empirical matrix, per §10.1's note that injection "cannot be
//! unit-tested; must be exercised for real".

use capture_core::inject::{Injection, Method, inject};
use capture_core::target::TargetIdentity;

/// An identity that cannot possibly be the foreground window.
fn a_window_that_is_not_focused() -> TargetIdentity {
    TargetIdentity {
        hwnd: 0x7FFF_DEAD,
        pid: u32::MAX - 1,
        exe: "slack.exe".into(),
        title: "general".into(),
    }
}

#[test]
fn injection_is_refused_when_the_target_no_longer_has_focus() {
    // Whispr's §4.2: it pasted into whatever held focus after two network round trips,
    // unchecked. This is the mechanism by which a dictation meant for a private notes app
    // lands in a group chat.
    let result = inject(
        "this text must not reach any window",
        &a_window_that_is_not_focused(),
        Method::SendInputUnicode,
    )
    .expect("verification itself must succeed");

    assert!(
        matches!(result, Injection::Blocked { .. }),
        "focus moved, so nothing may be injected — got {result:?}"
    );
    assert!(!result.was_inserted());
}

#[test]
fn verification_happens_before_anything_else() {
    // Empty text still goes through the gate. If the empty-text short circuit ran first
    // it would be a fast path around invariant 4 — harmless for empty input, but the
    // ordering is the thing being asserted, and orderings drift.
    let result = inject("", &a_window_that_is_not_focused(), Method::SendInputUnicode)
        .expect("verification itself must succeed");

    assert!(matches!(result, Injection::Blocked { .. }));
}

#[test]
fn an_unimplemented_method_still_verifies_first() {
    // The clipboard path is not built (§7.6's obligations are real work). It must not be
    // reachable in a way that skips the gate.
    let result = inject("text", &a_window_that_is_not_focused(), Method::Clipboard)
        .expect("verification itself must succeed");

    assert!(
        matches!(result, Injection::Blocked { .. }),
        "the gate runs before the method is dispatched"
    );
}

#[test]
fn a_blocked_injection_reports_what_has_focus_instead() {
    // §7.6 holds the text and offers paste-anyway. §8.1's Blocked overlay names the
    // *captured* window ("Slack is no longer active"), but the queue and diagnostics want
    // to know where focus actually went.
    let result = inject("text", &a_window_that_is_not_focused(), Method::SendInputUnicode)
        .expect("verification itself must succeed");

    match result {
        Injection::Blocked { current } => {
            // On a machine with a desktop session this is Some; with no foreground window
            // at all it is None, which is still a mismatch and still a refusal.
            if let Some(current) = current {
                assert_ne!(current.hwnd, a_window_that_is_not_focused().hwnd);
            }
        }
        other => panic!("expected Blocked, got {other:?}"),
    }
}
