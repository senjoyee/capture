//! A small log of what the microphone did, so a silent failure can be explained afterwards.
//!
//! Capture once recorded silence for days after sleep or docking and nobody could say why.
//! Every line here is one fact about the microphone: a reopen and its reason, a fault, a
//! take judged silent. `%LOCALAPPDATA%\Capture\mic.log`, one line per event:
//!
//! ```text
//! <unix secs> mic <kind> <detail>
//! ```
//!
//! Same style as the overlay's `overlay.log`. Callers pass formats, reasons, device names,
//! counts and error strings only. Never audio, never transcript text.
//!
//! Three limits keep it from growing, none of which can hide a late failure behind early
//! noise: identical `(kind, detail)` lines repeated within [`REPEAT_WINDOW_SECS`] are not
//! written (they are counted, and the next line of that kind written says
//! `(N similar suppressed)`); at most [`MAX_LINES`] lines are written per process run, a
//! safety net only; and a file over [`ROTATE_ABOVE`] bytes is moved to `mic.log.old` at
//! startup and then re-checked every [`ROTATE_CHECK_EVERY`] writes. stderr still gets every
//! line. Errors writing the file are ignored: a logging failure must never break dictation.

use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

/// Safety cap on lines written to the file per process run.
const MAX_LINES: usize = 2000;
/// A log bigger than this (bytes) is rotated to `mic.log.old`.
const ROTATE_ABOVE: u64 = 256 * 1024;
/// Re-check the file size after this many writes, so a long run rotates too.
const ROTATE_CHECK_EVERY: usize = 100;
/// An identical (kind, detail) line within this many seconds is suppressed.
const REPEAT_WINDOW_SECS: u64 = 60;
const FILE_NAME: &str = "mic.log";

/// One log line: `<unix secs> mic <kind> <detail>`. Newlines in `detail` become spaces so
/// one event is always one line.
fn format_line(secs: u64, kind: &str, detail: &str) -> String {
    let detail: String = detail
        .chars()
        .map(|c| if c == '\n' || c == '\r' { ' ' } else { c })
        .collect();
    format!("{secs} mic {kind} {detail}")
}

/// Move `path` to `<path>.old` if it is larger than `limit` bytes. Best effort.
fn rotate_if_large(path: &Path, limit: u64) {
    let Ok(meta) = std::fs::metadata(path) else {
        return;
    };
    if meta.len() <= limit {
        return;
    }
    let old = path.with_extension("log.old");
    let _ = std::fs::remove_file(&old);
    let _ = std::fs::rename(path, old);
}

#[derive(Default)]
struct State {
    /// (kind, detail) -> unix secs of the last line written for it.
    last: HashMap<(String, String), u64>,
    /// kind -> lines suppressed since the last line of that kind was written.
    suppressed: HashMap<String, u32>,
    /// Lines written to the file this run.
    written: usize,
}

/// A log file with per-kind rate limiting. The directory is a parameter so tests can use a
/// temporary one.
struct MicLog {
    dir: Option<PathBuf>,
    cap: usize,
    rotate_above: u64,
    check_every: usize,
    state: Mutex<State>,
}

impl MicLog {
    /// Rotates an oversized file straight away.
    fn new(dir: Option<PathBuf>, cap: usize, rotate_above: u64, check_every: usize) -> Self {
        if let Some(dir) = &dir {
            rotate_if_large(&dir.join(FILE_NAME), rotate_above);
        }
        Self { dir, cap, rotate_above, check_every, state: Mutex::new(State::default()) }
    }

    /// Append one line to the file unless it repeats a recent one or the cap is reached.
    /// Returns the line either way (it is also printed to stderr).
    fn write_at(&self, secs: u64, kind: &str, detail: &str) -> String {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let key = (kind.to_string(), detail.to_string());
        if let Some(&last) = st.last.get(&key)
            && secs.saturating_sub(last) < REPEAT_WINDOW_SECS
        {
            *st.suppressed.entry(kind.to_string()).or_insert(0) += 1;
            return format_line(secs, kind, detail);
        }
        if st.last.len() >= 256 {
            st.last.retain(|_, &mut t| secs.saturating_sub(t) < REPEAT_WINDOW_SECS);
        }
        st.last.insert(key, secs);
        let n = st.suppressed.remove(kind).unwrap_or(0);
        let mut line = format_line(secs, kind, detail);
        if n > 0 {
            line.push_str(&format!(" ({n} similar suppressed)"));
        }
        if st.written < self.cap
            && let Some(dir) = &self.dir
        {
            if st.written > 0 && st.written.is_multiple_of(self.check_every) {
                rotate_if_large(&dir.join(FILE_NAME), self.rotate_above);
            }
            st.written += 1;
            let _ = std::fs::create_dir_all(dir);
            if let Ok(mut f) = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(dir.join(FILE_NAME))
            {
                let _ = writeln!(f, "{line}");
            }
        }
        line
    }
}

fn default_dir() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(|base| Path::new(&base).join("Capture"))
}

static LOG: OnceLock<MicLog> = OnceLock::new();

fn log() -> &'static MicLog {
    LOG.get_or_init(|| MicLog::new(default_dir(), MAX_LINES, ROTATE_ABOVE, ROTATE_CHECK_EVERY))
}

/// Call once at startup so rotation happens before the first line. Writing without it
/// works too; the first write does the same thing.
pub fn init() {
    let _ = log();
}

/// Record one microphone fact. Appends to `mic.log` and prints to stderr.
pub fn write(kind: &str, detail: &str) {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let line = log().write_at(secs, kind, detail);
    eprintln!("{line}");
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static TEMP_ID: AtomicUsize = AtomicUsize::new(0);

    fn temp_dir() -> PathBuf {
        std::env::temp_dir().join(format!(
            "capture-miclog-test-{}-{}",
            std::process::id(),
            TEMP_ID.fetch_add(1, Ordering::SeqCst)
        ))
    }

    #[test]
    fn a_line_is_time_then_mic_then_kind_then_detail() {
        assert_eq!(
            format_line(1_700_000_000, "reopen", "reason=Stalled rate=48000"),
            "1700000000 mic reopen reason=Stalled rate=48000"
        );
    }

    #[test]
    fn a_multi_line_detail_stays_on_one_line() {
        let line = format_line(5, "error", "first\r\nsecond\nthird");
        assert_eq!(line, "5 mic error first  second third");
        assert!(!line.contains('\n') && !line.contains('\r'));
    }

    #[test]
    fn lines_are_appended_and_the_overall_cap_stops_the_file_only() {
        let dir = temp_dir();
        let log = MicLog::new(Some(dir.clone()), 3, ROTATE_ABOVE, 100);
        for i in 0..5 {
            // The line is still produced (and printed) past the cap.
            let line = log.write_at(i, "event", &format!("n={i}"));
            assert_eq!(line, format!("{i} mic event n={i}"));
        }
        let text = std::fs::read_to_string(dir.join(FILE_NAME)).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines, ["0 mic event n=0", "1 mic event n=1", "2 mic event n=2"]);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn identical_lines_within_a_minute_are_suppressed_and_counted() {
        let dir = temp_dir();
        let log = MicLog::new(Some(dir.clone()), 100, ROTATE_ABOVE, 100);
        log.write_at(100, "fault", "DeviceLost");
        log.write_at(110, "fault", "DeviceLost");
        log.write_at(120, "fault", "DeviceLost");
        // A different detail is a different line, and is written. It is the next line of
        // this kind, so it carries the count.
        log.write_at(130, "fault", "Other");
        // Window passed: written again; nothing is left to report.
        log.write_at(161, "fault", "DeviceLost");
        log.write_at(162, "fault", "DeviceLost");
        let text = std::fs::read_to_string(dir.join(FILE_NAME)).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(
            lines,
            [
                "100 mic fault DeviceLost",
                "130 mic fault Other (2 similar suppressed)",
                "161 mic fault DeviceLost",
            ]
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_late_failure_is_still_written_after_a_burst_of_repeats() {
        let dir = temp_dir();
        let log = MicLog::new(Some(dir.clone()), 2000, ROTATE_ABOVE, 100);
        for i in 0..5000 {
            log.write_at(1000 + i % 30, "fault", "noisy");
        }
        log.write_at(9000, "reopen", "the real failure");
        let text = std::fs::read_to_string(dir.join(FILE_NAME)).unwrap();
        assert!(text.lines().count() < 10);
        assert!(text.contains("9000 mic reopen the real failure"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_long_run_rotates_when_the_file_grows_past_the_limit() {
        let dir = temp_dir();
        let log = MicLog::new(Some(dir.clone()), 2000, 400, 5);
        for i in 0..30 {
            log.write_at(i, "event", &format!("distinct line number {i}"));
        }
        assert!(dir.join("mic.log.old").exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_big_log_is_rotated_once_at_first_use() {
        let dir = temp_dir();
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(FILE_NAME), vec![b'x'; 1000]).unwrap();
        let log = MicLog::new(Some(dir.clone()), 10, 500, 100);
        log.write_at(1, "startup", "fresh");
        assert_eq!(std::fs::read(dir.join("mic.log.old")).unwrap().len(), 1000);
        assert_eq!(std::fs::read_to_string(dir.join(FILE_NAME)).unwrap(), "1 mic startup fresh\n");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_small_log_is_not_rotated() {
        let dir = temp_dir();
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(FILE_NAME), "old line\n").unwrap();
        let log = MicLog::new(Some(dir.clone()), 10, 500, 100);
        log.write_at(2, "startup", "again");
        assert!(!dir.join("mic.log.old").exists());
        let text = std::fs::read_to_string(dir.join(FILE_NAME)).unwrap();
        assert_eq!(text, "old line\n2 mic startup again\n");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_log_with_no_directory_still_returns_the_line() {
        let log = MicLog::new(None, 10, ROTATE_ABOVE, 100);
        assert_eq!(log.write_at(9, "k", "d"), "9 mic k d");
    }
}
