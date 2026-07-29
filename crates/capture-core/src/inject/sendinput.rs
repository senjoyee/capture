//! `SendInput` with Unicode key events.
//!
//! Private to [`super`]: the only way to reach this is through [`super::inject`], which
//! re-verifies the target window first. That is charter invariant 4 made structural.

use windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_KEYUP,
    KEYEVENTF_UNICODE, SendInput, VIRTUAL_KEY, VK_RETURN,
};

use super::InjectError;

/// Maximum key events per `SendInput` call.
///
/// Small on purpose, and this number is the fix for a real defect: at 512 a 98-character
/// dictation went into Notepad as its first fourteen characters followed by garbage. A
/// single `SendInput` carrying ~200 events delivers them with no gap at all, and hosts
/// that process input on their own message loop cannot keep up.
///
/// Capture makes this worse than most tools would: its own `WH_KEYBOARD_LL` hook is in
/// the path of every synthetic keystroke it sends. The hook rejects injected input
/// immediately, but it is still a round trip per event.
///
/// The counter-pressure is that `SendInput` is atomic per call, so smaller batches widen
/// the window in which the user's own typing could interleave. 32 events is 16 characters,
/// which keeps that window under a few milliseconds.
const BATCH: usize = 32;

/// Pause between batches, to let the receiving application drain its input queue.
///
/// The whole cost for a 98-character dictation is about 12 ms — invisible next to the
/// transcription that precedes it, and the difference between text arriving and text
/// arriving corrupted.
const BATCH_PAUSE: std::time::Duration = std::time::Duration::from_millis(2);

/// One synthesised keystroke.
///
/// [`encode`] produces these and [`send_unicode`] sends them. The split exists so that the
/// encoding decisions — which are the subtle part — are tested directly rather than
/// through a reimplementation of the same rules in a test helper.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Stroke {
    /// A UTF-16 code unit delivered with `KEYEVENTF_UNICODE`.
    Unicode(u16),
    /// A virtual key, for keys that hosts do not accept as characters.
    Key(VIRTUAL_KEY),
}

/// Turn text into the keystrokes that will reproduce it.
pub(super) fn encode(text: &str) -> Vec<Stroke> {
    let mut out = Vec::with_capacity(text.len());
    let mut chars = text.chars().peekable();

    while let Some(c) = chars.next() {
        match c {
            // A newline sent as a Unicode code unit is ignored or mangled by many hosts —
            // they expect the Return *key*, not the character.
            '\n' => out.push(Stroke::Key(VK_RETURN)),
            '\r' => {
                // CRLF is one line break, not two. A *lone* CR is still a line break:
                // dropping it unconditionally would silently swallow a break the user
                // dictated, and both STT output and LLM cleanup can produce one.
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                out.push(Stroke::Key(VK_RETURN));
            }
            _ => {
                let mut buf = [0u16; 2];
                // Astral characters become a surrogate pair, which Windows expects as two
                // consecutive units rather than one event.
                for unit in c.encode_utf16(&mut buf) {
                    out.push(Stroke::Unicode(*unit));
                }
            }
        }
    }
    out
}

/// Type `text` into the focused window as synthesised key events.
pub(super) fn send_unicode(text: &str) -> Result<(), InjectError> {
    let mut batch: Vec<INPUT> = Vec::with_capacity(BATCH);

    for stroke in encode(text) {
        match stroke {
            Stroke::Unicode(unit) => {
                batch.push(key_event(0, unit, KEYEVENTF_UNICODE));
                batch.push(key_event(0, unit, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP));
            }
            Stroke::Key(vk) => {
                batch.push(key_event(vk.0, 0, KEYBD_EVENT_FLAGS(0)));
                batch.push(key_event(vk.0, 0, KEYEVENTF_KEYUP));
            }
        }

        if batch.len() >= BATCH {
            flush(&mut batch)?;
            std::thread::sleep(BATCH_PAUSE);
        }
    }

    flush(&mut batch)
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

    fn newlines(strokes: &[Stroke]) -> usize {
        strokes.iter().filter(|s| **s == Stroke::Key(VK_RETURN)).count()
    }

    #[test]
    fn each_character_becomes_one_code_unit() {
        assert_eq!(encode("abc"), vec![
            Stroke::Unicode(b'a' as u16),
            Stroke::Unicode(b'b' as u16),
            Stroke::Unicode(b'c' as u16),
        ]);
    }

    #[test]
    fn crlf_is_a_single_line_break() {
        assert_eq!(newlines(&encode("a\r\nb")), 1);
        assert_eq!(encode("a\r\nb"), encode("a\nb"));
    }

    #[test]
    fn a_lone_carriage_return_is_still_a_line_break() {
        // The bug this guards: dropping every CR unconditionally is correct for CRLF and
        // silently swallows a lone CR, losing a line break the user dictated. Both STT
        // output and LLM cleanup can produce one.
        assert_eq!(newlines(&encode("line one\rline two")), 1);
        assert_eq!(encode("a\rb"), encode("a\nb"));
    }

    #[test]
    fn consecutive_line_breaks_are_preserved() {
        assert_eq!(newlines(&encode("a\n\nb")), 2);
        assert_eq!(newlines(&encode("a\r\n\r\nb")), 2);
        assert_eq!(newlines(&encode("a\r\rb")), 2);
    }

    #[test]
    fn newlines_go_as_the_return_key_not_as_a_character() {
        // Sent as U+000A many hosts ignore it or insert nothing.
        assert_eq!(encode("\n"), vec![Stroke::Key(VK_RETURN)]);
        assert!(!encode("\n").contains(&Stroke::Unicode(b'\n' as u16)));
    }

    #[test]
    fn astral_characters_become_a_surrogate_pair() {
        let strokes = encode("\u{1F680}");
        assert_eq!(strokes.len(), 2, "one char, two code units");
        assert!(matches!(strokes[0], Stroke::Unicode(u) if (0xD800..0xDC00).contains(&u)));
        assert!(matches!(strokes[1], Stroke::Unicode(u) if (0xDC00..0xE000).contains(&u)));
    }

    #[test]
    fn non_latin_scripts_need_no_special_casing() {
        // §7.6 requires SendInput to be validated against non-Latin scripts and IMEs. The
        // encoding side is straightforward; whether hosts accept it is §9.4's question.
        assert_eq!(encode("日本語").len(), 3);
        assert_eq!(encode("Ω").len(), 1);
        assert_eq!(encode("naïve café").len(), 10);
    }

    #[test]
    fn text_longer_than_one_batch_still_encodes_completely() {
        // A real dictation is many batches. The regression this guards is truncation at a
        // batch boundary.
        let long = "x".repeat(BATCH * 4 + 7);
        assert_eq!(encode(&long).len(), BATCH * 4 + 7);
    }

    #[test]
    fn a_typical_dictation_spans_several_batches() {
        // The 98-character case that arrived corrupted. Two key events per character, so
        // this must be split rather than sent as one burst.
        let sentence = "I am talking, I am transcribing, I am talking, I am transcribing,                         I am talking, I am transcribing.";
        let events = encode(sentence).len() * 2;
        assert!(events > BATCH, "must be more than one batch, got {events} events");
    }

    #[test]
    fn empty_text_produces_no_keystrokes() {
        assert!(encode("").is_empty());
    }
}
