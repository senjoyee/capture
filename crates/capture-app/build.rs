//! Compiles `assets/capture.rc` into the binary, which is how the tray icon and the
//! Explorer file icon get there.
//!
//! ## Why a resource rather than loading the .ico at runtime
//!
//! Reading `capture.ico` from disk next to the executable would need no build step at all.
//! It would also mean `capture.exe` alone is not the program: copy it somewhere without its
//! icon file and the notification area gets a blank gap. A resource is part of the binary,
//! is handed out by the shell for the Explorer icon as well, and cannot be separated from it.
//!
//! ## Why the failure is fatal rather than a warning
//!
//! `manifest_required()` fails the build when the resource compiler is missing, instead of
//! quietly producing an iconless binary. `main` already treats a failed tray icon as fatal —
//! there is no way to quit Capture without it — so a build that silently drops the icon
//! would be a build that silently breaks the only way out. Invariant 17's spirit: platform
//! work fails loudly.

fn main() {
    // `compile` returns `NotWindows` off Windows and this whole file is a no-op there, but
    // the rerun directives would still be printed and would still be harmless. Returning
    // early keeps the intent obvious.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    // embed-resource tracks the .rc itself; the icons it references are ours to declare, and
    // without these a re-run of `make-icons.ps1` would not reach a rebuilt binary.
    println!("cargo:rerun-if-changed=assets/capture.rc");
    println!("cargo:rerun-if-changed=assets/capture.ico");
    println!("cargo:rerun-if-changed=assets/capture-paused.ico");

    embed_resource::compile("assets/capture.rc", embed_resource::NONE)
        .manifest_required()
        .expect("could not compile assets/capture.rc — the tray icon would be missing");
}
