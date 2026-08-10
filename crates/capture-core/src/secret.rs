//! Secret storage, backed by the Windows Credential Manager.
//!
//! **Charter invariant 11: secrets never touch plaintext storage.** The prototype wrote the
//! API key into a JSON file in `%APPDATA%` (`store.rs:77`). This module is what replaces
//! that, and it is deliberately the only place in Capture that knows how a secret is
//! persisted.
//!
//! ## Why this exists now rather than in Phase 6
//!
//! Until Capture became a double-clickable binary, the key came from `AZURE_API_KEY` in the
//! environment, set by `load-env.cmd`. That script sets the variable *in the command window
//! that ran it* — a process started from Explorer, from the Start menu, or at login inherits
//! nothing from it. The environment path is not merely insecure, it does not function for a
//! background tray utility. So the credential store lands with the app shell, not with the
//! settings UI that will eventually offer a text box for it.
//!
//! ## The lookup order, and why the environment still wins
//!
//! [`resolve`] checks the environment first and the credential store second. That ordering
//! looks backwards for a security module and is deliberate:
//!
//! - It keeps every existing test, example and `cargo run` invocation working unchanged. A
//!   developer exporting a key for one shell session should not have to write it into the
//!   user's permanent credential store to do so.
//! - It gives a per-run override for testing a second key or a second resource without
//!   disturbing the stored one.
//!
//! The security property invariant 11 actually asks for is *"not plaintext on disk"*. An
//! environment variable is not on disk; a JSON file is. Preferring the environment does not
//! weaken that, because Capture never writes the environment.
//!
//! ## Scope
//!
//! Generic credentials, `CRED_PERSIST_LOCAL_MACHINE`, one target name per secret. No
//! roaming (`CRED_PERSIST_ENTERPRISE`) — an API key for a resource this machine talks to has
//! no reason to follow the user to another machine, and the prototype's habit of syncing
//! more than it needed is what this rebuild exists to avoid.

use std::fmt;

/// The credential target for the Azure key — what appears in Credential Manager's list.
///
/// User-visible: it is the string shown under "Generic Credentials" in the Windows control
/// panel, so it names the product and the secret rather than being an opaque GUID. Someone
/// auditing their own machine should be able to tell what this is and delete it.
pub const AZURE_KEY_TARGET: &str = "Capture/AzureApiKey";

/// Why a secret could not be read or written.
///
/// Deliberately does not carry the secret, and deliberately does not carry the raw Win32
/// error text for the not-found case: "Element not found" is what the OS says when a key was
/// simply never set, and surfacing that verbatim sends the user looking for a bug.
#[derive(Debug)]
pub enum SecretError {
    /// No credential is stored under that target. The expected state on a first run.
    NotFound,
    /// The stored blob is not valid UTF-8, so something other than Capture wrote it.
    NotText,
    /// The Credential Manager refused the operation.
    Os(String),
}

impl fmt::Display for SecretError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFound => write!(f, "no secret stored"),
            Self::NotText => write!(f, "the stored secret is not valid UTF-8"),
            Self::Os(e) => write!(f, "Credential Manager: {e}"),
        }
    }
}

impl std::error::Error for SecretError {}

/// Resolve a secret: environment variable first, then the credential store.
///
/// See the module docs for why the environment wins. Both sources are cleaned the same way
/// — trimmed, and unwrapped from surrounding quotes — because a key pasted into a `.env`
/// file and a key pasted into a `--set-key` prompt pick up the same stray characters, and
/// the resulting 401 reads as a wrong key rather than a quoting problem.
pub fn resolve(env_var: &str, target: &str) -> Option<String> {
    if let Ok(raw) = std::env::var(env_var)
        && let Some(clean) = clean(&raw)
    {
        return Some(clean);
    }
    read(target).ok().as_deref().and_then(clean)
}

/// Strip whitespace and one layer of matching quotes; `None` if nothing is left.
///
/// Shells disagree about whether they strip quotes on load, so the same `.env` file yields
/// `sk-...` under bash and `"sk-..."` under PowerShell. Trailing whitespace survives a
/// copy-paste and is invisible.
fn clean(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let unquoted = trimmed
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .or_else(|| trimmed.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')))
        .unwrap_or(trimmed);
    // Trim a second time, inside the quotes. `AZURE_API_KEY=" abc "` is a real shape — the
    // space is invisible in an editor and survives into the request as part of the key,
    // producing a 401 that looks like a wrong key. Trimming only before unquoting would
    // leave it.
    let unquoted = unquoted.trim();
    (!unquoted.is_empty()).then(|| unquoted.to_owned())
}

#[cfg(windows)]
mod imp {
    use super::SecretError;
    use windows::Win32::Foundation::ERROR_NOT_FOUND;
    use windows::Win32::Security::Credentials::{
        CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC, CREDENTIALW, CredDeleteW, CredFree,
        CredReadW, CredWriteW,
    };
    use windows::core::PWSTR;

    /// A NUL-terminated UTF-16 buffer, kept alive for as long as the pointer into it is.
    ///
    /// `CREDENTIALW` holds raw pointers, so the buffers it points at must outlive the call.
    /// Binding them to named locals is what guarantees that; building the string inline in
    /// the struct literal would drop it at the end of the statement.
    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    pub fn write(target: &str, secret: &str) -> Result<(), SecretError> {
        let mut target_w = wide(target);
        // The username field is required to be non-empty for some credential types and is
        // shown in Credential Manager's UI. It is not a secret and not used for auth.
        let mut user_w = wide("Capture");
        let mut blob = secret.as_bytes().to_vec();

        let cred = CREDENTIALW {
            Type: CRED_TYPE_GENERIC,
            TargetName: PWSTR(target_w.as_mut_ptr()),
            // CredentialBlobSize is in BYTES, not characters — the classic mistake here is
            // passing a UTF-16 length. The blob is UTF-8 precisely so the two cannot be
            // confused: there is no character count to reach for.
            CredentialBlobSize: blob.len() as u32,
            CredentialBlob: blob.as_mut_ptr(),
            Persist: CRED_PERSIST_LOCAL_MACHINE,
            UserName: PWSTR(user_w.as_mut_ptr()),
            ..Default::default()
        };

        // SAFETY: every pointer in `cred` refers to a local buffer that is still in scope,
        // and CredWriteW copies what it needs before returning. The flags argument is 0,
        // the only value documented for generic credentials.
        let result = unsafe { CredWriteW(&cred, 0) };

        // The blob held the key. Zero it rather than letting the allocator recycle a page
        // still containing it. Not a strong guarantee — the compiler may elide this and the
        // string it came from is untouched — but it costs nothing.
        blob.iter_mut().for_each(|b| *b = 0);

        result.map_err(|e| SecretError::Os(e.message()))
    }

    pub fn read(target: &str) -> Result<String, SecretError> {
        let target_w = wide(target);
        let mut ptr: *mut CREDENTIALW = std::ptr::null_mut();

        // SAFETY: `target_w` is a valid NUL-terminated wide string, and `ptr` is a valid
        // writable out-parameter. On success CredReadW allocates, and the CredFree below
        // is the matching release.
        unsafe { CredReadW(PWSTR(target_w.as_ptr() as *mut u16), CRED_TYPE_GENERIC, None, &mut ptr) }
            .map_err(|e| {
                if e.code() == ERROR_NOT_FOUND.to_hresult() {
                    SecretError::NotFound
                } else {
                    SecretError::Os(e.message())
                }
            })?;

        if ptr.is_null() {
            return Err(SecretError::NotFound);
        }

        // SAFETY: CredReadW reported success and left a valid CREDENTIALW at `ptr`. The
        // blob is `CredentialBlobSize` bytes and is not NUL-terminated, so the length must
        // come from the struct rather than from a string scan.
        let bytes = unsafe {
            let cred = &*ptr;
            if cred.CredentialBlob.is_null() || cred.CredentialBlobSize == 0 {
                Vec::new()
            } else {
                std::slice::from_raw_parts(cred.CredentialBlob, cred.CredentialBlobSize as usize)
                    .to_vec()
            }
        };

        // SAFETY: `ptr` came from CredReadW and is not used after this point.
        unsafe { CredFree(ptr as *const core::ffi::c_void) };

        if bytes.is_empty() {
            return Err(SecretError::NotFound);
        }
        String::from_utf8(bytes).map_err(|_| SecretError::NotText)
    }

    pub fn delete(target: &str) -> Result<(), SecretError> {
        let target_w = wide(target);
        // SAFETY: a valid NUL-terminated wide string; flags 0 per the documentation.
        unsafe { CredDeleteW(PWSTR(target_w.as_ptr() as *mut u16), CRED_TYPE_GENERIC, None) }
            .map_err(|e| {
                if e.code() == ERROR_NOT_FOUND.to_hresult() {
                    SecretError::NotFound
                } else {
                    SecretError::Os(e.message())
                }
            })
    }
}

// INVARIANT 17: platform-specific code fails loudly, not silently. A non-Windows stub that
// returned `Ok(())` from `write` would produce a key-setup flow that appears to succeed and
// stores nothing — exactly the defect the prototype shipped in `foreground.rs:78`.
#[cfg(not(windows))]
mod imp {
    use super::SecretError;

    const MSG: &str = "secret storage is implemented for Windows only (charter invariant 17)";

    pub fn write(_: &str, _: &str) -> Result<(), SecretError> {
        Err(SecretError::Os(MSG.into()))
    }
    pub fn read(_: &str) -> Result<String, SecretError> {
        Err(SecretError::Os(MSG.into()))
    }
    pub fn delete(_: &str) -> Result<(), SecretError> {
        Err(SecretError::Os(MSG.into()))
    }
}

/// Store `secret` under `target`, replacing any existing value.
pub fn write(target: &str, secret: &str) -> Result<(), SecretError> {
    imp::write(target, secret)
}

/// Read the secret stored under `target`.
pub fn read(target: &str) -> Result<String, SecretError> {
    imp::read(target)
}

/// Remove the secret stored under `target`.
pub fn delete(target: &str) -> Result<(), SecretError> {
    imp::delete(target)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quotes_and_whitespace_come_off() {
        assert_eq!(clean("  abc  ").unwrap(), "abc");
        assert_eq!(clean("\"abc\"").unwrap(), "abc");
        assert_eq!(clean("'abc'").unwrap(), "abc");
        assert_eq!(clean(" \"abc\" ").unwrap(), "abc");
    }

    #[test]
    fn an_unbalanced_quote_is_part_of_the_key() {
        // Only a *matching* pair is stripped. A key that genuinely starts with a quote is
        // not silently truncated.
        assert_eq!(clean("\"abc").unwrap(), "\"abc");
        assert_eq!(clean("abc\"").unwrap(), "abc\"");
    }

    #[test]
    fn only_one_layer_of_quotes_comes_off() {
        assert_eq!(clean("\"\"abc\"\"").unwrap(), "\"abc\"");
    }

    #[test]
    fn empty_and_whitespace_only_are_nothing() {
        assert!(clean("").is_none());
        assert!(clean("   ").is_none());
        assert!(clean("\"\"").is_none());
    }

    #[test]
    fn the_error_display_never_contains_a_secret() {
        // The type has no field that could hold one; this pins that it stays that way.
        let rendered = format!("{}", SecretError::NotFound);
        assert_eq!(rendered, "no secret stored");
    }

    #[test]
    fn resolve_prefers_the_environment() {
        // SAFETY: single-threaded test, and the variable name is unique to this test.
        unsafe { std::env::set_var("CAPTURE_TEST_SECRET_PREF", "\" from-env \"") };
        let got = resolve("CAPTURE_TEST_SECRET_PREF", "Capture/NoSuchTargetExists");
        // SAFETY: as above.
        unsafe { std::env::remove_var("CAPTURE_TEST_SECRET_PREF") };
        assert_eq!(got.unwrap(), "from-env");
    }

    #[test]
    fn resolve_is_none_when_neither_source_has_it() {
        assert!(resolve("CAPTURE_TEST_SECRET_ABSENT", "Capture/NoSuchTargetExists").is_none());
    }

    #[test]
    fn an_empty_environment_value_falls_through_rather_than_winning() {
        // The failure this prevents: an empty AZURE_API_KEY left over in a shell profile
        // masking a perfectly good stored key, producing a "no API key" error next to a
        // credential the user can see in Credential Manager.
        // SAFETY: single-threaded test with a unique variable name.
        unsafe { std::env::set_var("CAPTURE_TEST_SECRET_EMPTY", "   ") };
        let got = resolve("CAPTURE_TEST_SECRET_EMPTY", "Capture/NoSuchTargetExists");
        // SAFETY: as above.
        unsafe { std::env::remove_var("CAPTURE_TEST_SECRET_EMPTY") };
        assert!(got.is_none());
    }

    /// The full round trip against the real Credential Manager.
    ///
    /// Ignored by default: it writes to the developer's actual credential store. Run it
    /// deliberately with `cargo test -- --ignored round_trip`.
    #[test]
    #[ignore = "writes to the real Credential Manager"]
    fn round_trip_through_the_credential_manager() {
        const T: &str = "Capture/TestOnly/RoundTrip";
        write(T, "test-value-123").unwrap();
        assert_eq!(read(T).unwrap(), "test-value-123");
        // Overwrite rather than erroring on an existing target.
        write(T, "replaced").unwrap();
        assert_eq!(read(T).unwrap(), "replaced");
        delete(T).unwrap();
        assert!(matches!(read(T), Err(SecretError::NotFound)));
    }
}
