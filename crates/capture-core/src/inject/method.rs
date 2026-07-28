//! Injection methods, in §7.6's preference order.

use std::fmt;

/// How text is delivered to the target window.
///
/// Ordered by preference. Per-app overrides are a Phase 6 setting (§8.2), because §9.4's
/// empirical testing will find hosts where the default order is wrong, and the fix for
/// those has to be configuration rather than a code change.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum Method {
    /// Synthesised Unicode key events. No clipboard involvement at all, so no clipboard
    /// clobbering, no clipboard-manager leak, and no restore race.
    #[default]
    SendInputUnicode,
    /// UI Automation `TextPattern` on the focused control. The cleanest insertion
    /// available — no synthetic input — but not universally exposed (§9.5).
    UiaTextPattern,
    /// Clipboard paste. For long text and hosts where the others fail, with the
    /// obligations listed in this module's docs.
    Clipboard,
}

impl fmt::Display for Method {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let s = match self {
            Method::SendInputUnicode => "SendInput Unicode",
            Method::UiaTextPattern => "UI Automation TextPattern",
            Method::Clipboard => "clipboard paste",
        };
        f.write_str(s)
    }
}

impl Method {
    /// Whether this method puts the dictation through the system clipboard.
    ///
    /// Drives the overlay's disclosure (§7.6): any installed clipboard manager retains a
    /// permanent copy of everything that passes through, which is a real privacy leak and
    /// is invisible to the user unless they are told.
    #[must_use]
    pub fn touches_clipboard(&self) -> bool {
        matches!(self, Method::Clipboard)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_is_the_method_that_avoids_the_clipboard() {
        assert_eq!(Method::default(), Method::SendInputUnicode);
        assert!(!Method::default().touches_clipboard());
    }

    #[test]
    fn preference_order_matches_the_spec() {
        let mut methods =
            [Method::Clipboard, Method::SendInputUnicode, Method::UiaTextPattern];
        methods.sort();
        assert_eq!(
            methods,
            [Method::SendInputUnicode, Method::UiaTextPattern, Method::Clipboard]
        );
    }

    #[test]
    fn only_the_clipboard_method_needs_disclosure() {
        assert!(Method::Clipboard.touches_clipboard());
        assert!(!Method::UiaTextPattern.touches_clipboard());
    }
}
