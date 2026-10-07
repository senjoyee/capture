//! Clipboard paste injection.
//!
//! §7.6's third method, and the fallback for hosts where synthesised typing fails. It is
//! implemented because it was needed: `SendInput` delivered a 92-character dictation into
//! Notepad as `This eeeeeeeeeeeerything`, dropping most characters and repeating one.
//! Batching and pacing changed the shape of the corruption without fixing it.
//!
//! One paste is a single operation regardless of length, which is why it is reliable where
//! a stream of 200 synthetic key events is not. It is also a single undo unit, which
//! `SendInput` cannot guarantee (§5.3).
//!
//! ## The obligations §7.6 attaches to this method
//!
//! Whispr used the clipboard for everything and got all four of these wrong (§4.6). Each
//! is implemented here:
//!
//! 1. **Save and restore *all* formats, not just text.** Whispr destroyed images and file
//!    lists. This enumerates every format present and restores each one.
//! 2. **Completion detection.** §7.6 asks for `GetClipboardSequenceNumber` polling rather
//!    than a sleep. That was built and measured and does not work — see [`PASTE_SETTLE`].
//!    Whispr's mistake was a 350 ms *blocking* sleep on a shared runtime thread; the
//!    120 ms here is on the caller's own worker thread and is a third of the length.
//! 3. **Never block a runtime thread.** This runs on the caller's worker thread and every
//!    wait has a bounded ceiling.
//! 4. **Tell the user.** [`super::Injection::Inserted`] carries the method, so the overlay
//!    can disclose that the clipboard was touched — any installed clipboard manager keeps
//!    a permanent copy of everything pasted, which is invisible otherwise.
//!
//! ## What cannot be restored
//!
//! Formats rendered on demand by their owning application present as unreadable handles
//! and cannot be copied. Those are lost, which is stated rather than hidden. The common
//! cases — text, images, file lists — are preserved.
//!
//! Some formats are not global memory at all. `CF_BITMAP`, `CF_METAFILEPICT`, `CF_PALETTE`,
//! the `CF_DSP*` display formats and the private handle range `0x200..=0x2FF` carry GDI
//! handles. Calling `GlobalSize` on one corrupts the heap (0xc0000374), and it did: a
//! screenshot on the clipboard killed the app on Accept. [`kind`] classifies each format
//! *before* its handle is touched, and those formats are skipped. For images that loses
//! nothing: Windows synthesises `CF_BITMAP` from `CF_DIB`/`CF_DIBV5`, which are global
//! memory and are saved and restored. `CF_ENHMETAFILE` is also a GDI handle, so it is
//! copied with `CopyEnhMetaFileW` and restored with `SetClipboardData`.

use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HANDLE, HGLOBAL};
use windows::Win32::Graphics::Gdi::{CopyEnhMetaFileW, DeleteEnhMetaFile, HENHMETAFILE};
use windows::Win32::System::DataExchange::{
    CloseClipboard, CountClipboardFormats, EmptyClipboard, EnumClipboardFormats, GetClipboardData,
    OpenClipboard, SetClipboardData,
};
use windows::Win32::System::Memory::{
    GLOBAL_ALLOC_FLAGS, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_KEYUP, SendInput,
    VIRTUAL_KEY, VK_CONTROL, VK_LSHIFT, VK_MENU, VK_RSHIFT, VK_V,
};

use super::InjectError;

/// `GMEM_MOVEABLE`. Clipboard data must be allocated moveable.
const GMEM_MOVEABLE: GLOBAL_ALLOC_FLAGS = GLOBAL_ALLOC_FLAGS(0x0002);

/// `CF_UNICODETEXT`.
const CF_UNICODETEXT: u32 = 13;

/// How long to leave the text on the clipboard before restoring what was there.
///
/// ## Why this is a fixed delay, against §7.6's instruction
///
/// §7.6 says to "detect paste completion by polling `GetClipboardSequenceNumber`, with a
/// timeout ceiling. No fixed sleep." That was implemented and it does not work, for a
/// reason that is obvious in hindsight: the sequence number increments when the clipboard
/// is **written**, not when it is **read**. A paste is a read. The counter never moves, so
/// the poll always ran to its ceiling and spent the full 1500 ms on every dictation —
/// measured as `inject 1524ms` in a real run, larger than everything except transcription.
///
/// Windows offers no notification that a paste has occurred. `AddClipboardFormatListener`
/// reports content changes, which is the same read/write distinction again. So the choice
/// is a fixed delay or leaving the user's clipboard replaced indefinitely, and this picks
/// the delay.
///
/// ## Why 60 ms
///
/// It was 120 ms, chosen by guess. Measurement made that expensive: once resampling moved
/// off the latency path and the HTTP connection was pooled, injection was 140 ms of a
/// ~700 ms budget — the second largest cost in the whole pipeline, and almost all of it
/// this constant.
///
/// A responsive local application services `WM_PASTE` within a message-loop iteration,
/// single-digit milliseconds. 60 ms is still an order of magnitude more than that.
///
/// **This value is provisional.** Only Notepad has been tested (§9.4's matrix is
/// outstanding), and Notepad is the easy case. A slow host — Electron over RDP — could
/// exceed it, and the failure mode is that the paste picks up the *restored* clipboard
/// instead of the dictation, which is a wrong-text bug rather than a slow one. If §9.4
/// turns up a host that needs longer, the answer is a per-app override (§8.2), not a
/// larger global default that every application pays for.
const PASTE_SETTLE: Duration = Duration::from_millis(60);

/// How often to retry opening the clipboard when another process holds it.
const POLL: Duration = Duration::from_millis(5);

/// `CF_ENHMETAFILE`.
const CF_ENHMETAFILE: u32 = 14;

/// How a clipboard format's handle must be treated.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
enum Kind {
    /// Global memory: read with `GlobalSize`/`GlobalLock`.
    Memory,
    /// An enhanced metafile handle: copy with `CopyEnhMetaFileW`.
    EnhMetafile,
    /// A GDI or private handle. Never pass it to a `Global*` function.
    Skip,
}

/// Classify a clipboard format. Must be consulted before the handle is used.
fn kind(format: u32) -> Kind {
    match format {
        CF_ENHMETAFILE => Kind::EnhMetafile,
        // CF_BITMAP, CF_METAFILEPICT, CF_PALETTE, CF_DSPTEXT, CF_DSPBITMAP,
        // CF_DSPMETAFILEPICT, CF_DSPENHMETAFILE, and CF_PRIVATEFIRST..=CF_PRIVATELAST.
        2 | 3 | 9 | 0x80 | 0x82 | 0x83 | 0x8E | 0x200..=0x2FF => Kind::Skip,
        _ => Kind::Memory,
    }
}

/// An owned enhanced metafile copy. Deleted on drop unless handed to the clipboard.
struct EnhMeta(Option<HENHMETAFILE>);

impl Drop for EnhMeta {
    fn drop(&mut self) {
        if let Some(h) = self.0.take() {
            // SAFETY: `h` is a metafile this struct created and still owns.
            let _ = unsafe { DeleteEnhMetaFile(Some(h)) };
        }
    }
}

enum Payload {
    Bytes(Vec<u8>),
    Meta(EnhMeta),
}

/// One saved clipboard entry.
struct SavedFormat {
    format: u32,
    payload: Payload,
}

/// Put `text` on the clipboard, send Ctrl+V, wait for it to land, and restore whatever was
/// on the clipboard before.
pub(super) fn paste(
    text: &str,
    before_send: &dyn Fn() -> Result<(), InjectError>,
) -> Result<(), InjectError> {
    let mut saved = with_clipboard(save_all)?;

    with_clipboard(|| {
        // SAFETY: the clipboard is open and owned by this thread.
        unsafe { EmptyClipboard() }.map_err(err)?;
        set_text(text)
    })?;

    let sent = before_send().and_then(|()| send_paste_keystroke());
    if sent.is_ok() {
        std::thread::sleep(PASTE_SETTLE);
    }

    // Restore even if the paste appeared not to land. Leaving the user's clipboard
    // replaced by their dictation is a worse failure than a missed paste.
    let restored = with_clipboard(|| {
        // SAFETY: the clipboard is open and owned by this thread.
        unsafe { EmptyClipboard() }.map_err(err)?;
        for entry in &mut saved {
            restore(entry)?;
        }
        Ok(())
    });

    sent?;
    restored?;
    Ok(())
}

/// Run `f` with the clipboard open, closing it on every path.
///
/// The clipboard is a global lock and another process may hold it, so opening is retried
/// briefly rather than failing on the first attempt.
fn with_clipboard<T>(mut f: impl FnMut() -> Result<T, InjectError>) -> Result<T, InjectError> {
    let deadline = Instant::now() + Duration::from_millis(500);
    loop {
        // SAFETY: a null owner associates the clipboard with the current task.
        if unsafe { OpenClipboard(None) }.is_ok() {
            let out = f();
            // SAFETY: the clipboard was successfully opened above.
            let _ = unsafe { CloseClipboard() };
            return out;
        }
        if Instant::now() >= deadline {
            return Err(InjectError::Failed(
                "another application is holding the clipboard".into(),
            ));
        }
        std::thread::sleep(POLL);
    }
}

/// Copy every format currently on the clipboard.
fn save_all() -> Result<Vec<SavedFormat>, InjectError> {
    // SAFETY: the clipboard is open.
    let count = unsafe { CountClipboardFormats() };
    let mut saved = Vec::with_capacity(count.max(0) as usize);

    let mut format = 0u32;
    loop {
        // SAFETY: the clipboard is open; passing 0 starts the enumeration.
        format = unsafe { EnumClipboardFormats(format) };
        if format == 0 {
            break;
        }
        let class = kind(format);
        if class == Kind::Skip {
            continue; // a GDI handle, not global memory; GlobalSize on it corrupts the heap
        }
        // SAFETY: `format` came from the enumeration, so it is present.
        let Ok(handle) = (unsafe { GetClipboardData(format) }) else {
            continue; // rendered on demand; cannot be copied
        };
        if handle.is_invalid() {
            continue;
        }
        match class {
            Kind::Memory => {
                if let Some(bytes) = read_global(handle) {
                    saved.push(SavedFormat {
                        format,
                        payload: Payload::Bytes(bytes),
                    });
                }
            }
            Kind::EnhMetafile => {
                // SAFETY: for CF_ENHMETAFILE the handle is an HENHMETAFILE. A null file
                // name makes an in-memory copy that this process owns.
                let copy = unsafe {
                    CopyEnhMetaFileW(HENHMETAFILE(handle.0), windows::core::PCWSTR::null())
                };
                if !copy.is_invalid() {
                    saved.push(SavedFormat {
                        format,
                        payload: Payload::Meta(EnhMeta(Some(copy))),
                    });
                }
            }
            Kind::Skip => {}
        }
    }
    Ok(saved)
}

/// Copy the bytes behind a global memory handle.
fn read_global(handle: HANDLE) -> Option<Vec<u8>> {
    let hglobal = HGLOBAL(handle.0);
    // SAFETY: the handle came from GetClipboardData, which returns global memory.
    let size = unsafe { GlobalSize(hglobal) };
    if size == 0 {
        return None;
    }
    // SAFETY: as above; unlocked below.
    let ptr = unsafe { GlobalLock(hglobal) };
    if ptr.is_null() {
        return None;
    }
    // SAFETY: `ptr` is valid for `size` bytes while the handle is locked.
    let bytes = unsafe { std::slice::from_raw_parts(ptr as *const u8, size) }.to_vec();
    // SAFETY: matching unlock for the lock above.
    let _ = unsafe { GlobalUnlock(hglobal) };
    Some(bytes)
}

/// Allocate global memory holding `bytes` and hand it to the clipboard.
fn put_global(format: u32, bytes: &[u8]) -> Result<(), InjectError> {
    // SAFETY: allocating moveable memory of a non-zero size.
    let hglobal = unsafe { GlobalAlloc(GMEM_MOVEABLE, bytes.len()) }.map_err(err)?;
    // SAFETY: freshly allocated handle; unlocked below.
    let ptr = unsafe { GlobalLock(hglobal) };
    if ptr.is_null() {
        return Err(InjectError::Failed(
            "could not lock clipboard memory".into(),
        ));
    }
    // SAFETY: `ptr` is valid for the allocated length, which is `bytes.len()`.
    unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr as *mut u8, bytes.len()) };
    // SAFETY: matching unlock.
    let _ = unsafe { GlobalUnlock(hglobal) };

    // SAFETY: the clipboard is open. Ownership of `hglobal` transfers to the system on
    // success, so it must not be freed here.
    unsafe { SetClipboardData(format, Some(HANDLE(hglobal.0))) }.map_err(err)?;
    Ok(())
}

fn set_text(text: &str) -> Result<(), InjectError> {
    let mut utf16: Vec<u16> = text.encode_utf16().collect();
    utf16.push(0); // clipboard text is null-terminated
    // SAFETY: reinterpreting a `u16` slice as bytes. The length is scaled accordingly and
    // `u16` has no padding or invalid bit patterns.
    let bytes: &[u8] =
        unsafe { std::slice::from_raw_parts(utf16.as_ptr() as *const u8, utf16.len() * 2) };
    put_global(CF_UNICODETEXT, bytes)
}

fn restore(entry: &mut SavedFormat) -> Result<(), InjectError> {
    match &mut entry.payload {
        Payload::Bytes(bytes) => put_global(entry.format, bytes),
        Payload::Meta(meta) => {
            let Some(h) = meta.0.take() else {
                return Ok(());
            };
            // SAFETY: the clipboard is open. On success ownership of `h` passes to the
            // system, so it is not kept; on failure it is put back so Drop frees it.
            match unsafe { SetClipboardData(entry.format, Some(HANDLE(h.0))) } {
                Ok(_) => Ok(()),
                Err(e) => {
                    meta.0 = Some(h);
                    Err(err(e))
                }
            }
        }
    }
}

/// Send Ctrl+V, first releasing any modifier the user may still be holding.
///
/// This matters here specifically: the dictate binding is itself a Ctrl+Shift chord, so if
/// the user has not let go, the paste becomes Ctrl+Shift+V — "paste without formatting" in
/// some applications and something else entirely in others.
fn send_paste_keystroke() -> Result<(), InjectError> {
    let mut inputs = Vec::with_capacity(8);
    for vk in [VK_LSHIFT, VK_RSHIFT, VK_MENU] {
        inputs.push(key(vk, KEYEVENTF_KEYUP));
    }
    inputs.push(key(VK_CONTROL, KEYBD_EVENT_FLAGS(0)));
    inputs.push(key(VK_V, KEYBD_EVENT_FLAGS(0)));
    inputs.push(key(VK_V, KEYEVENTF_KEYUP));
    inputs.push(key(VK_CONTROL, KEYEVENTF_KEYUP));

    // SAFETY: valid INPUT slice and the documented size argument.
    let sent = unsafe { SendInput(&inputs, std::mem::size_of::<INPUT>() as i32) };
    if sent as usize != inputs.len() {
        return Err(InjectError::Failed(
            "the paste keystroke was blocked; the target window is likely elevated".into(),
        ));
    }
    Ok(())
}

fn key(vk: VIRTUAL_KEY, flags: KEYBD_EVENT_FLAGS) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: 0,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

fn err(e: windows::core::Error) -> InjectError {
    InjectError::Failed(e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kind_table_separates_memory_from_gdi_handles() {
        for f in [1, 13, 8, 17, 15, 0x300] {
            assert_eq!(kind(f), Kind::Memory, "format {f}");
        }
        for f in [2, 3, 9, 0x80, 0x82, 0x83, 0x8E, 0x200, 0x2FF] {
            assert_eq!(kind(f), Kind::Skip, "format {f}");
        }
        assert_eq!(kind(14), Kind::EnhMetafile);
    }

    #[test]
    #[ignore = "overwrites the real clipboard"]
    fn an_image_on_the_clipboard_survives_save_all() {
        use windows::Win32::Graphics::Gdi::CreateBitmap;

        let bits = [0x80u8; 4 * 4 * 4];
        // SAFETY: 4x4, 1 plane, 32 bpp, and `bits` holds exactly that many bytes.
        let bmp = unsafe { CreateBitmap(4, 4, 1, 32, Some(bits.as_ptr() as *const _)) };
        assert!(!bmp.is_invalid());
        with_clipboard(|| {
            // SAFETY: the clipboard is open.
            unsafe { EmptyClipboard() }.map_err(err)?;
            // SAFETY: ownership of the bitmap passes to the clipboard on success.
            unsafe { SetClipboardData(2, Some(HANDLE(bmp.0))) }.map_err(err)?;
            Ok(())
        })
        .unwrap();

        for _ in 0..32 {
            let saved = with_clipboard(save_all).unwrap();
            assert!(
                saved.iter().any(|s| s.format == 8 || s.format == 17),
                "a DIB format should have been saved"
            );
        }
    }
}
