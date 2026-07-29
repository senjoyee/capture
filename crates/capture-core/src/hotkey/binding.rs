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
    pub const W: Key = Key(0x57);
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
    pub const fn ctrl() -> Self {
        Modifiers { ctrl: true, shift: false, alt: false, win: false }
    }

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
    /// Hold `Ctrl+Shift+W`.
    ///
    /// **This binding is only safe because it is swallowed.** `Ctrl+Shift+W` closes the
    /// window in Chrome and Edge, so the interception in
    /// [`crate::hotkey`]'s hook is the only thing standing between a dictation and a
    /// closed window. Two consequences follow, and neither is theoretical:
    ///
    /// - If the swallow ever regresses, every dictation destroys the user's work. The test
    ///   below asserts this binding is a chord, which is what makes it swallowable.
    /// - While Capture is **not running** nothing intercepts it, so the muscle memory this
    ///   binding trains is actively dangerous. That is a product problem rather than a code
    ///   one: it argues for the tray presence and autostart of a later phase, so that
    ///   "Capture is running" is the normal state rather than something to remember.
    ///
    /// Two earlier defaults were tried and rejected: `Ctrl+Shift+Space` collides with
    /// parameter hints in common editors, and a bare Right Shift hold proved awkward in
    /// practice.
    ///
    /// Whispr's README documented `Ctrl+Alt+Space` while the code registered
    /// `Ctrl+Shift+W` (§4.14). There is exactly one definition here, and the settings UI
    /// and any documentation read it rather than restating it.
    #[must_use]
    pub const fn dictate_default() -> Self {
        Self::new(Key::W, Modifiers::ctrl_shift())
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
        assert_eq!(Binding::dictate_default().to_string(), "Ctrl+Shift+W");
        assert_eq!(Binding::default(), Binding::dictate_default());
    }

    #[test]
    fn the_default_is_a_chord_so_it_is_swallowed() {
        // The most consequential test in this file. Ctrl+Shift+W closes the window in
        // Chrome and Edge, so being swallowed is the only thing that makes this binding
        // survivable. A modifier-only binding is never swallowed; if the default ever
        // became one, dictating into a browser would close it.
        assert!(!Binding::dictate_default().is_modifier_only());
        assert!(Binding::dictate_default().modifiers.ctrl);
        assert!(Binding::dictate_default().modifiers.shift);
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
