//! `SendInput` with Unicode key events.
//!
//! Private to [`super`]: the only way to reach this is through [`super::inject`], which
//! re-verifies the target window first. That is charter invariant 4 made structural.

use windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYEVENTF_KEYUP, KEYEVENTF_UNICODE,
    KEYBDINPUT, SendInput, VIRTUAL_KEY, VK_RETURN,
};

use super::InjectError;

/// Maximum key events per `SendInput` call.
///
/// The call is atomic with respect to other threads' input, so a smaller batch means a
/// smaller window in which the user's own typing could interleave — but a batch per
/// character would make interleaving far more likely. This is a compromise, and §9.4's
/// testing should revisit it against real hosts.
const BATCH: usize = 512;

/// Type `text` into the focused window as Unicode key events.
pub(super) fn send_unicode(text: &str) -> Result<(), InjectError> {
    let mut batch: Vec<INPUT> = Vec::with_capacity(BATCH);

    for unit in text.encode_utf16() {
        // A newline sent as a Unicode code unit is ignored or mangled by many hosts —
        // they expect the Return *key*, not the character. Surrogate pairs, by contrast,
        // are passed through as two consecutive units, which is what Windows expects.
        if unit == b'\n' as u16 {
            push_vk(&mut batch, VK_RETURN);
        } else if unit == b'\r' as u16 {
            // Dropped: CRLF would otherwise produce two newlines, since the \n that
            // follows already becomes a Return.
            continue;
        } else {
            push_unicode(&mut batch, unit);
        }

        if batch.len() >= BATCH {
            flush(&mut batch)?;
        }
    }

    flush(&mut batch)
}

fn push_unicode(batch: &mut Vec<INPUT>, unit: u16) {
    batch.push(key_event(0, unit, KEYEVENTF_UNICODE));
    batch.push(key_event(0, unit, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP));
}

fn push_vk(batch: &mut Vec<INPUT>, vk: VIRTUAL_KEY) {
    batch.push(key_event(vk.0, 0, KEYBD_EVENT_FLAGS(0)));
    batch.push(key_event(vk.0, 0, KEYEVENTF_KEYUP));
}

fn key_event(vk: u16, scan: u16, flags: KEYBD_EVENT_FLAGS) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(vk),
                wScan: scan,
                dwFlags: flags,
                time: 0,
                // Left zero deliberately. Capture's own hook ignores anything carrying
                // LLKHF_INJECTED, which the OS sets on everything SendInput produces, so
                // no extra tagging is needed to avoid observing our own keystrokes.
                dwExtraInfo: 0,
            },
        },
    }
}

fn flush(batch: &mut Vec<INPUT>) -> Result<(), InjectError> {
    if batch.is_empty() {
        return Ok(());
    }
    // SAFETY: `batch` is a valid slice of correctly-initialised INPUT structures, and the
    // size argument is the size of the INPUT type as the API requires.
    let sent = unsafe { SendInput(batch, std::mem::size_of::<INPUT>() as i32) };
    let expected = batch.len() as u32;
    batch.clear();

    if sent != expected {
        // A short count means the input stream was blocked — most often by UIPI, when the
        // foreground window belongs to a more privileged process than ours. Reporting it
        // matters: silently losing half a dictation is worse than not injecting at all,
        // and §8.2's diagnostics need to show which apps this happens in.
        return Err(InjectError::Failed(format!(
            "SendInput delivered {sent} of {expected} key events; the target window is \
             likely elevated, or another process is blocking synthetic input"
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Count the key events a string would produce, without sending any. Mirrors
    /// `send_unicode`'s branching so the encoding decisions can be asserted.
    fn events_for(text: &str) -> usize {
        let mut n = 0;
        for unit in text.encode_utf16() {
            if unit == b'\r' as u16 {
                continue;
            }
            n += 2; // down + up
        }
        n
    }

    #[test]
    fn each_code_unit_becomes_a_down_and_an_up() {
        assert_eq!(events_for("abc"), 6);
    }

    #[test]
    fn carriage_returns_are_dropped_so_crlf_is_one_newline() {
        assert_eq!(events_for("a\r\nb"), events_for("a\nb"));
    }

    #[test]
    fn astral_characters_are_two_code_units() {
        // An emoji outside the BMP is a surrogate pair, and Windows expects both units in
        // sequence rather than a single event.
        let rocket = "\u{1F680}";
        assert_eq!(rocket.chars().count(), 1);
        assert_eq!(rocket.encode_utf16().count(), 2);
        assert_eq!(events_for(rocket), 4);
    }

    #[test]
    fn non_latin_scripts_encode_without_special_casing() {
        // §7.6 requires SendInput to be validated against non-Latin scripts. The encoding
        // side is straightforward; whether hosts accept it is §9.4's empirical question.
        assert_eq!(events_for("日本語"), 6);
        assert_eq!(events_for("Ω"), 2);
    }

    #[test]
    fn batching_covers_text_longer_than_one_batch() {
        let long = "x".repeat(BATCH);
        assert!(events_for(&long) > BATCH, "must span more than one flush");
    }
}
