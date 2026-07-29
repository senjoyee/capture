//! Key bindings.
//!
//! Plain data with no Win32 types, so the binding can be configured, serialised and
//! tested without a hook and without Windows (charter invariant 15).

use std::fmt;

/// A virtual-key code.
///
/// A newtype over the raw `u32` rather than an enum of every key: the set of keys a user
/// may bind is the set the OS defines, and an enum would either be incomplete or be a
/// transcription of a header file that drifts. Named constants cover the defaults.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Key(pub u32);

impl Key {
    pub const SPACE: Key = Key(0x20);
    pub const ESCAPE: Key = Key(0x1B);
    pub const R: Key = Key(0x52);
    pub const E: Key = Key(0x45);
    pub const V: Key = Key(0x56);
    /// Right Shift — the default dictate binding. A modifier-only hold, which is the
    /// ergonomic §7.8 wants and which Whispr's `global-shortcut` plugin could not express
    /// at all (§4.15). This is a large part of why Capture owns its keyboard hook.
    pub const RIGHT_SHIFT: Key = Key(0xA1);
    /// Right Control — the other comfortable modifier-only hold.
    pub const RIGHT_CONTROL: Key = Key(0xA3);
}

/// Modifier keys required to be held for a binding to match.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub struct Modifiers {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    pub win: bool,
}

impl Modifiers {
    pub const NONE: Modifiers = Modifiers { ctrl: false, shift: false, alt: false, win: false };

    #[must_use]
    pub const fn ctrl_shift() -> Self {
        Modifiers { ctrl: true, shift: true, alt: false, win: false }
    }

    #[must_use]
    pub fn is_none(&self) -> bool {
        *self == Modifiers::NONE
    }
}

/// A key plus the modifiers that must be held with it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Binding {
    pub key: Key,
    pub modifiers: Modifiers,
}

impl Binding {
    #[must_use]
    pub const fn new(key: Key, modifiers: Modifiers) -> Self {
        Self { key, modifiers }
    }

    /// The dictate binding's default (§7.8).
    ///
    /// Hold Right Shift. Chosen over a chord because a chord has to be held for the whole
    /// utterance and `Ctrl+Shift+Space` collides with parameter hints in common editors.
    ///
    /// Being modifier-only, it is deliberately **not** swallowed — Shift keeps working
    /// normally. The cost is that holding it in a text-focused window still means Shift to
    /// that window, so Shift+arrow selection and similar remain live during a dictation.
    /// That is the accepted trade for a key comfortable enough to hold.
    ///
    /// Whispr's README documented `Ctrl+Alt+Space` while the code registered
    /// `Ctrl+Shift+W` (§4.14). There is exactly one definition here, and the settings UI
    /// and any documentation read it rather than restating it.
    #[must_use]
    pub const fn dictate_default() -> Self {
        Self::new(Key::RIGHT_SHIFT, Modifiers::NONE)
    }

    /// Whether this binding is a bare modifier key held on its own, which needs different
    /// handling in the hook: the "modifier" is the key.
    #[must_use]
    pub fn is_modifier_only(&self) -> bool {
        self.modifiers.is_none()
            && matches!(self.key, Key::RIGHT_SHIFT | Key::RIGHT_CONTROL)
    }
}

impl Default for Binding {
    fn default() -> Self {
        Self::dictate_default()
    }
}

impl fmt::Display for Binding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let m = self.modifiers;
        for (on, name) in
            [(m.ctrl, "Ctrl"), (m.shift, "Shift"), (m.alt, "Alt"), (m.win, "Win")]
        {
            if on {
                write!(f, "{name}+")?;
            }
        }
        match self.key {
            Key::SPACE => write!(f, "Space"),
            Key::ESCAPE => write!(f, "Esc"),
            Key::RIGHT_SHIFT => write!(f, "RightShift"),
            Key::RIGHT_CONTROL => write!(f, "RightCtrl"),
            Key(c @ 0x41..=0x5A) => write!(f, "{}", c as u8 as char),
            Key(c) => write!(f, "VK({c:#04X})"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_documented_default_is_the_only_definition() {
        assert_eq!(Binding::dictate_default().to_string(), "RightShift");
        assert_eq!(Binding::default(), Binding::dictate_default());
    }

    #[test]
    fn the_default_is_a_modifier_only_hold_so_it_is_never_swallowed() {
        // Shift has to keep working while bound. If this ever became a swallowed binding,
        // holding it would break capital letters in the window being dictated into.
        assert!(Binding::dictate_default().is_modifier_only());
    }

    #[test]
    fn displays_letter_bindings_readably() {
        assert_eq!(Binding::new(Key::R, Modifiers::ctrl_shift()).to_string(), "Ctrl+Shift+R");
    }

    #[test]
    fn bare_modifier_keys_are_modifier_only() {
        assert!(Binding::new(Key::RIGHT_CONTROL, Modifiers::NONE).is_modifier_only());
        assert!(Binding::new(Key::RIGHT_SHIFT, Modifiers::NONE).is_modifier_only());
        // A chord is not, even when its key is otherwise a modifier.
        assert!(!Binding::new(Key::SPACE, Modifiers::ctrl_shift()).is_modifier_only());
    }
}
