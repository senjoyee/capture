//! Prints what the keyboard hook actually sees, and what the PTT machine does with it.
//!
//! Exists because the virtual-key code a low-level hook reports for a *side-specific*
//! modifier is worth verifying rather than assuming: Windows distinguishes VK_LSHIFT
//! (0xA0) from VK_RSHIFT (0xA1) in some paths and reports the generic VK_SHIFT (0x10) in
//! others. Guessing wrong means the binding silently never fires.

use std::time::Duration;

use capture_core::hotkey::{Binding, HotkeyHook};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let binding = Binding::dictate_default();
    let (_hook, actions) = HotkeyHook::install(binding)?;

    println!("Watching for: {binding}   (Ctrl+C to stop)\n");
    println!("Press and hold the key you expect to dictate with.");
    println!("If nothing prints, the hook is not matching that key.\n");

    loop {
        match actions.recv_timeout(Duration::from_millis(500)) {
            Ok(a) => println!("  action: {a:?}"),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(_) => break,
        }
    }
    Ok(())
}
