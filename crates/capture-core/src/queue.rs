//! Durable encrypted recordings. The append log is authoritative; SQLite is a rebuildable
//! index containing only IDs and states. No persisted window handle can authorize delivery.
//! Each authenticated DPAPI record is flushed before returning. A killed recording recovers
//! only its committed prefix, explicitly marked incomplete; it is never uploaded on open.

use crate::audio::{DeviceFormat, FrameSink, Outcome, SinkError};
use serde::{Deserialize, Serialize};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

const MAGIC: &[u8; 8] = b"CAPQUE02";
const MAX_RECORD: usize = 4 * 1024 * 1024;
static NEXT_ID: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, thiserror::Error)]
pub enum QueueError {
    #[error("queue I/O: {0}")]
    Io(#[from] std::io::Error),
    #[error("queue index: {0}")]
    Sql(#[from] rusqlite::Error),
    #[error("queue record: {0}")]
    Record(String),
    #[error("queue protection: {0}")]
    Protection(String),
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum Status {
    Recording,
    Ready,
    Failed,
    Preview,
    Blocked,
    Cancelled,
    Delivering,
    Complete,
    Discarded,
}

#[derive(Debug, Serialize, Deserialize)]
enum Record {
    Header {
        rate: u32,
        channels: u16,
        app: String,
    },
    Interrupted,
    Finished {
        samples: usize,
    },
    State {
        status: Status,
        text: Option<String>,
        error: Option<String>,
    },
}

#[derive(Debug, Clone)]
pub struct Item {
    pub id: String,
    pub app: String,
    pub status: Status,
    pub text: Option<String>,
    pub error: Option<String>,
    pub incomplete: bool,
    pub samples: Option<usize>,
}

#[derive(Debug)]
pub struct Recovered {
    pub item: Item,
    pub format: DeviceFormat,
    pub audio: Vec<f32>,
    valid_len: u64,
}

#[derive(Debug, Clone)]
pub struct Queue {
    root: PathBuf,
}

impl Queue {
    pub fn default_path() -> Result<PathBuf, QueueError> {
        let base = std::env::var_os("LOCALAPPDATA")
            .ok_or_else(|| QueueError::Record("LOCALAPPDATA is missing".into()))?;
        Ok(PathBuf::from(base).join("Capture").join("queue"))
    }

    /// Connect to an existing live queue without reconciliation or cleanup. The running
    /// capture app owns open/recovery; settings and CLI readers must use attach.
    pub fn attach(root: impl AsRef<Path>) -> Self {
        Self {
            root: root.as_ref().to_owned(),
        }
    }

    /// Does local recovery only. Warnings are returned for the UI, never suppressed.
    pub fn open(root: impl AsRef<Path>) -> Result<(Self, Vec<String>), QueueError> {
        fs::create_dir_all(root.as_ref())?;
        let q = Self {
            root: root.as_ref().to_owned(),
        };
        let mut warnings = Vec::new();
        let index = q.root.join("index.sqlite3");
        if index.exists() {
            let healthy = rusqlite::Connection::open(&index)
                .and_then(|c| c.query_row("PRAGMA quick_check", [], |r| r.get::<_, String>(0)))
                .is_ok_and(|v| v == "ok");
            if !healthy {
                let backup = q
                    .root
                    .join(format!("index-corrupt-{}.sqlite3", unique_id()));
                fs::rename(&index, backup)?;
                warnings.push(
                    "Damaged queue index preserved; rebuilt from encrypted recordings".into(),
                );
            }
        }
        let mut c = q.connection()?;
        let tx = c.transaction()?;
        tx.execute("DELETE FROM queue", [])?;
        for path in q.paths()? {
            let id = path.file_stem().unwrap().to_string_lossy().into_owned();
            match q.scan(&id, false) {
                Ok(r) => {
                    if matches!(r.item.status, Status::Complete | Status::Discarded) {
                        // A crash after committing the terminal marker but before cleanup.
                        q.erase_artifacts(&id)?;
                        continue;
                    }
                    if r.item.incomplete {
                        warnings.push(format!("Recording {id}: interrupted or damaged; only the saved prefix is recoverable"));
                    }
                    tx.execute(
                        "INSERT INTO queue(id,status) VALUES (?1,?2)",
                        rusqlite::params![id, format!("{:?}", r.item.status)],
                    )?;
                }
                Err(e) => {
                    warnings.push(format!("Recording {id} preserved but unreadable: {e}"));
                    tx.execute("INSERT INTO queue(id,status) VALUES (?1,'Failed')", [&id])?;
                }
            }
        }
        tx.commit()?;
        Ok((q, warnings))
    }

    fn connection(&self) -> Result<rusqlite::Connection, QueueError> {
        let c = rusqlite::Connection::open(self.root.join("index.sqlite3"))?;
        c.busy_timeout(std::time::Duration::from_secs(2))?;
        c.execute_batch("PRAGMA journal_mode=DELETE; PRAGMA synchronous=FULL; CREATE TABLE IF NOT EXISTS queue(id TEXT PRIMARY KEY, status TEXT NOT NULL);")?;
        Ok(c)
    }

    fn paths(&self) -> Result<Vec<PathBuf>, QueueError> {
        let mut paths = Vec::new();
        for entry in fs::read_dir(&self.root)? {
            let p = entry?.path();
            if p.extension().is_some_and(|s| s == "cap") {
                paths.push(p);
            }
        }
        paths.sort();
        Ok(paths)
    }

    fn path(&self, id: &str) -> Result<PathBuf, QueueError> {
        if id.is_empty() || !id.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-') {
            return Err(QueueError::Record("invalid recording ID".into()));
        }
        Ok(self.root.join(format!("{id}.cap")))
    }

    /// Header is durable before the sink can be attached. The native format is fixed
    /// from the opened device, and checked again in FrameSink::begin.
    pub fn begin(
        &self,
        format: DeviceFormat,
        app: &str,
    ) -> Result<(String, Box<dyn FrameSink>), QueueError> {
        let id = unique_id();
        let mut file = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(self.path(&id)?)?;
        file.write_all(MAGIC)?;
        append(
            &mut file,
            &Record::Header {
                rate: format.sample_rate,
                channels: format.channels,
                app: app.into(),
            },
        )?;
        self.connection()?.execute(
            "INSERT INTO queue(id,status) VALUES (?1,'Recording')",
            [&id],
        )?;
        Ok((
            id.clone(),
            Box::new(Spool {
                queue: self.clone(),
                id,
                file,
                format,
                samples: 0,
            }),
        ))
    }

    pub fn list(&self) -> Result<Vec<Item>, QueueError> {
        let index = self.root.join("index.sqlite3");
        if !index.exists() {
            return Ok(Vec::new());
        }
        let c = rusqlite::Connection::open_with_flags(
            index,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )?;
        c.busy_timeout(std::time::Duration::from_secs(2))?;
        let mut s = c.prepare("SELECT id FROM queue ORDER BY id")?;
        let ids = s
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(ids
            .iter()
            .map(|id| {
                self.summary(id).unwrap_or_else(|e| Item {
                    id: id.clone(),
                    app: "unreadable recording".into(),
                    status: Status::Failed,
                    text: None,
                    error: Some(e.to_string()),
                    incomplete: true,
                    samples: None,
                })
            })
            .collect())
    }

    pub fn summary(&self, id: &str) -> Result<Item, QueueError> {
        self.scan(id, false).map(|r| r.item)
    }

    pub fn read(&self, id: &str) -> Result<Recovered, QueueError> {
        self.scan(id, true)
    }

    fn scan(&self, id: &str, load_audio: bool) -> Result<Recovered, QueueError> {
        let mut file = File::open(self.path(id)?)?;
        let mut magic = [0; 8];
        file.read_exact(&mut magic)?;
        if &magic != MAGIC {
            return Err(QueueError::Record("unrecognized spool version".into()));
        }
        let mut recovered: Option<Recovered> = None;
        let mut valid_len = 8;
        let mut clean_end = false;
        let mut damaged = false;
        let mut interrupted = false;
        loop {
            let mut size = [0; 4];
            match file.read(&mut size[..1]) {
                Ok(0) => break,
                Ok(_) => (),
                Err(e) => return Err(e.into()),
            }
            if file.read_exact(&mut size[1..]).is_err() {
                damaged = true;
                break;
            }
            let n = u32::from_le_bytes(size) as usize;
            if n == 0 || n > MAX_RECORD {
                damaged = true;
                break;
            }
            let mut tag_byte = [0];
            if file.read_exact(&mut tag_byte).is_err() {
                damaged = true;
                break;
            }
            if tag_byte[0] == 1 && !load_audio {
                if recovered.is_none()
                    || clean_end
                    || file.stream_position()? + (n - 1) as u64 > file.metadata()?.len()
                {
                    damaged = true;
                    break;
                }
                file.seek(SeekFrom::Current((n - 1) as i64))?;
                valid_len += 4 + n as u64;
                continue;
            }
            let mut blob = vec![0; n];
            blob[0] = tag_byte[0];
            if file.read_exact(&mut blob[1..]).is_err() {
                damaged = true;
                break;
            }
            let Some((&tag, cipher)) = blob.split_first() else {
                damaged = true;
                break;
            };
            if tag == 1 {
                if recovered.is_none() || clean_end {
                    damaged = true;
                    break;
                }
                if load_audio {
                    let plain = match unprotect(cipher) {
                        Ok(p) => p,
                        Err(_) => {
                            damaged = true;
                            break;
                        }
                    };
                    if plain.len() % 4 != 0 {
                        damaged = true;
                        break;
                    }
                    let samples = plain
                        .chunks_exact(4)
                        .map(|v| f32::from_le_bytes(v.try_into().unwrap()));
                    recovered.as_mut().unwrap().audio.extend(samples);
                }
                valid_len += 4 + n as u64;
                continue;
            }
            if tag != 2 {
                damaged = true;
                break;
            }
            let record = unprotect(cipher).and_then(|v| {
                serde_json::from_slice::<Record>(&v).map_err(|e| QueueError::Record(e.to_string()))
            });
            let record = match record {
                Ok(r) => r,
                Err(_) => {
                    damaged = true;
                    break;
                }
            };
            match record {
                Record::Header {
                    rate,
                    channels,
                    app,
                } if recovered.is_none() && rate > 0 && channels > 0 => {
                    recovered = Some(Recovered {
                        item: Item {
                            id: id.into(),
                            app,
                            status: Status::Recording,
                            text: None,
                            error: None,
                            incomplete: true,
                            samples: None,
                        },
                        format: DeviceFormat::new(rate, channels),
                        audio: Vec::new(),
                        valid_len: 0,
                    });
                }
                Record::Interrupted => interrupted = true,
                Record::Finished { samples } if recovered.is_some() => {
                    clean_end = true;
                    let r = recovered.as_mut().unwrap();
                    r.item.status = Status::Ready;
                    r.item.samples = Some(samples);
                }
                Record::State {
                    status,
                    text,
                    error,
                } if recovered.is_some() => {
                    let r = recovered.as_mut().unwrap();
                    r.item.status = status;
                    if text.is_some() {
                        r.item.text = text;
                    }
                    r.item.error = error;
                }
                _ => {
                    damaged = true;
                    break;
                }
            }
            valid_len += 4 + n as u64;
        }
        let mut r = recovered
            .ok_or_else(|| QueueError::Record("no decryptable recording header".into()))?;
        if load_audio {
            r.item.samples = Some(r.audio.len());
        }
        r.item.incomplete = !clean_end || damaged || interrupted;
        r.valid_len = valid_len;
        Ok(r)
    }

    /// Explicit recovery may repair a truncated/authentication-failed tail. Preserve the
    /// original encrypted artifact, and mark the retained prefix permanently incomplete.
    pub fn recover_audio(&self, id: &str) -> Result<Recovered, QueueError> {
        let r = self.read(id)?;
        let path = self.path(id)?;
        if fs::metadata(&path)?.len() > r.valid_len {
            fs::copy(
                &path,
                self.root
                    .join(format!("{id}-damaged-{}.backup", unique_id())),
            )?;
            let f = OpenOptions::new().write(true).open(&path)?;
            f.set_len(r.valid_len)?;
            f.sync_all()?;
            drop(f);
            let mut f = OpenOptions::new().append(true).open(&path)?;
            append(&mut f, &Record::Interrupted)?;
        }
        Ok(r)
    }

    /// Preserve an interrupted tail separately before appending state. This makes future
    /// valid records readable without silently overwriting the original damaged bytes.
    pub fn state(
        &self,
        id: &str,
        status: Status,
        text: Option<&str>,
        error: Option<&str>,
    ) -> Result<(), QueueError> {
        let r = self.scan(id, false)?;
        let path = self.path(id)?;
        let f = OpenOptions::new().read(true).write(true).open(&path)?;
        let repair = f.metadata()?.len() > r.valid_len;
        if repair {
            fs::copy(
                &path,
                self.root
                    .join(format!("{id}-damaged-{}.backup", unique_id())),
            )?;
            f.set_len(r.valid_len)?;
            f.sync_all()?;
        }
        drop(f);
        let mut f = OpenOptions::new().append(true).open(&path)?;
        if repair {
            append(&mut f, &Record::Interrupted)?;
        }
        append(
            &mut f,
            &Record::State {
                status,
                text: text.map(str::to_owned),
                error: error.map(str::to_owned),
            },
        )?;
        self.connection()?.execute(
            "INSERT OR REPLACE INTO queue(id,status) VALUES (?1,?2)",
            rusqlite::params![id, format!("{status:?}")],
        )?;
        Ok(())
    }

    /// Call only after confirmed insertion, or a user's explicit discard. A terminal
    /// marker commits before deletion, so restart never offers a successfully sent item.
    pub fn remove(&self, id: &str, inserted: bool) -> Result<(), QueueError> {
        if inserted {
            self.state(id, Status::Complete, None, None)?;
        } else {
            let _ = self.state(id, Status::Discarded, None, None);
        } // explicit discard can remove an unreadable recording too
        self.erase_artifacts(id)?;
        self.connection()?
            .execute("DELETE FROM queue WHERE id=?1", [id])?;
        Ok(())
    }
    fn erase_artifacts(&self, id: &str) -> Result<(), QueueError> {
        for entry in fs::read_dir(&self.root)? {
            let p = entry?.path();
            if p.file_name()
                .is_some_and(|n| n.to_string_lossy().starts_with(&format!("{id}-damaged-")))
                && p.extension().is_some_and(|e| e == "backup")
            {
                fs::remove_file(p)?;
            }
        }
        // Delete the authoritative terminal marker last. If killed while deleting
        // backups, startup still finds it and completes the remaining cleanup.
        fs::remove_file(self.path(id)?)?;
        Ok(())
    }

}

fn unique_id() -> String {
    let ticks = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    format!(
        "{ticks:032x}-{:x}-{:x}",
        std::process::id(),
        NEXT_ID.fetch_add(1, Ordering::Relaxed)
    )
}

fn append(file: &mut File, record: &Record) -> Result<(), QueueError> {
    let plain = serde_json::to_vec(record).map_err(|e| QueueError::Record(e.to_string()))?;
    append_blob(file, 2, &plain)
}

fn append_blob(file: &mut File, tag: u8, plain: &[u8]) -> Result<(), QueueError> {
    let cipher = protect(plain)?;
    if cipher.len() + 1 > MAX_RECORD {
        return Err(QueueError::Record("record exceeds spool limit".into()));
    }
    file.write_all(&((cipher.len() + 1) as u32).to_le_bytes())?;
    file.write_all(&[tag])?;
    file.write_all(&cipher)?;
    file.sync_data()?;
    Ok(())
}

#[derive(Debug)]
struct Spool {
    queue: Queue,
    id: String,
    file: File,
    format: DeviceFormat,
    samples: usize,
}
impl FrameSink for Spool {
    fn name(&self) -> &'static str {
        "durable-spool"
    }
    fn begin(&mut self, format: DeviceFormat) -> Result<(), SinkError> {
        if self.format != format {
            return Err(SinkError::new(
                self.name(),
                "device format changed before spool attachment",
            ));
        }
        Ok(())
    }
    fn on_frames(&mut self, frames: &[f32]) -> Result<(), SinkError> {
        // Bound record size even for a long native-format pre-roll. No callback changes.
        for chunk in frames.chunks(4096) {
            let bytes: Vec<u8> = chunk.iter().flat_map(|s| s.to_le_bytes()).collect();
            append_blob(&mut self.file, 1, &bytes)
                .map_err(|e| SinkError::new("durable-spool", e))?;
        }
        self.samples += frames.len();
        Ok(())
    }
    fn finish(&mut self, outcome: Outcome) -> Result<(), SinkError> {
        match outcome {
            Outcome::Discard => self.queue.remove(&self.id, false),
            Outcome::Process => append(
                &mut self.file,
                &Record::Finished {
                    samples: self.samples,
                },
            )
            .and_then(|()| self.queue.state(&self.id, Status::Ready, None, None)),
        }
        .map_err(|e| SinkError::new("durable-spool", e))
    }
}

#[cfg(windows)]
fn crypt(input: &[u8], encrypt: bool) -> Result<Vec<u8>, QueueError> {
    use windows::Win32::Foundation::{HLOCAL, LocalFree};
    use windows::Win32::Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
    };
    let input = CRYPT_INTEGER_BLOB {
        cbData: u32::try_from(input.len())
            .map_err(|_| QueueError::Protection("input too large".into()))?,
        pbData: input.as_ptr().cast_mut(),
    };
    let mut output = CRYPT_INTEGER_BLOB::default();
    // SAFETY: input is borrowed for the call; output receives a LocalAlloc-owned buffer.
    // Default DPAPI scope is the current user. No UI or machine-wide scope is allowed.
    let result = unsafe {
        if encrypt {
            CryptProtectData(
                &input,
                windows::core::PCWSTR::null(),
                None,
                None,
                None,
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        } else {
            CryptUnprotectData(
                &input,
                None,
                None,
                None,
                None,
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        }
    };
    result.map_err(|e| QueueError::Protection(e.to_string()))?;
    // SAFETY: successful DPAPI call returned cbData readable bytes, released exactly once.
    let bytes =
        unsafe { std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec() };
    // SAFETY: DPAPI allocated this pointer with LocalAlloc.
    unsafe { LocalFree(Some(HLOCAL(output.pbData.cast()))) };
    Ok(bytes)
}
fn protect(input: &[u8]) -> Result<Vec<u8>, QueueError> {
    crypt(input, true)
}
fn unprotect(input: &[u8]) -> Result<Vec<u8>, QueueError> {
    crypt(input, false)
}
#[cfg(not(windows))]
fn crypt(_: &[u8], _: bool) -> Result<Vec<u8>, QueueError> {
    Err(QueueError::Protection(
        "durable capture requires Windows DPAPI; plaintext fallback refused".into(),
    ))
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    struct Temp(PathBuf);
    impl Temp {
        fn new() -> Self {
            Self(std::env::temp_dir().join(format!("capture-queue-test-{}", unique_id())))
        }
        fn open(&self) -> Queue {
            Queue::open(&self.0).unwrap().0
        }
    }
    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    fn recording(q: &Queue) -> String {
        let (id, mut sink) = q
            .begin(DeviceFormat::new(16_000, 1), "test-private-app")
            .unwrap();
        sink.begin(DeviceFormat::new(16_000, 1)).unwrap();
        sink.on_frames(&[0.25, -0.5, 0.75]).unwrap();
        sink.finish(Outcome::Process).unwrap();
        id
    }

    #[test]
    fn reopen_preserves_audio_transcript_and_all_nonterminal_states() {
        for status in [
            Status::Failed,
            Status::Preview,
            Status::Blocked,
            Status::Cancelled,
            Status::Delivering,
        ] {
            let t = Temp::new();
            let q = t.open();
            let id = recording(&q);
            q.state(
                &id,
                status,
                Some("private transcript"),
                Some("network failed"),
            )
            .unwrap();
            drop(q);
            let (q, warnings) = Queue::open(&t.0).unwrap();
            assert!(warnings.is_empty());
            let r = q.read(&id).unwrap();
            assert_eq!(r.audio, [0.25, -0.5, 0.75]);
            assert!(!r.item.incomplete);
            assert_eq!(r.item.status, status);
            assert_eq!(r.item.text.as_deref(), Some("private transcript"));
            assert_eq!(r.item.error.as_deref(), Some("network failed"));
            let disk = fs::read(q.path(&id).unwrap()).unwrap();
            assert!(!disk.windows(18).any(|w| w == b"private transcript"));
            assert!(
                !fs::read(t.0.join("index.sqlite3"))
                    .unwrap()
                    .windows(18)
                    .any(|w| w == b"private transcript")
            );
        }
    }
    #[test]
    fn new_recordings_do_not_overwrite_pending_work_and_terminal_states_clean_up() {
        let t = Temp::new();
        let q = t.open();
        let first = recording(&q);
        let second = recording(&q);
        assert_ne!(first, second);
        assert_eq!(q.list().unwrap().len(), 2);
        q.remove(&first, true).unwrap();
        assert!(!q.path(&first).unwrap().exists());
        assert_eq!(q.list().unwrap().len(), 1);
        q.remove(&second, false).unwrap();
        assert!(q.list().unwrap().is_empty());
    }
    #[test]
    fn truncated_tail_preserves_saved_prefix_and_is_not_a_complete_recording() {
        let t = Temp::new();
        let q = t.open();
        let id = recording(&q);
        OpenOptions::new()
            .append(true)
            .open(q.path(&id).unwrap())
            .unwrap()
            .write_all(&[200, 0])
            .unwrap();
        let (q, warnings) = Queue::open(&t.0).unwrap();
        assert!(!warnings.is_empty());
        let r = q.recover_audio(&id).unwrap();
        assert!(r.item.incomplete);
        assert_eq!(r.audio.len(), 3);
        q.state(&id, Status::Preview, Some("prefix transcript"), None)
            .unwrap();
        let r = q.read(&id).unwrap();
        assert!(r.item.incomplete);
        assert_eq!(r.item.text.as_deref(), Some("prefix transcript"));
        assert!(
            fs::read_dir(&t.0).unwrap().any(|p| p
                .unwrap()
                .path()
                .extension()
                .is_some_and(|e| e == "backup"))
        );
        q.remove(&id, false).unwrap();
        assert!(
            !fs::read_dir(&t.0).unwrap().any(|p| p
                .unwrap()
                .path()
                .extension()
                .is_some_and(|e| e == "backup"))
        );
    }
    #[test]
    fn damaged_index_is_preserved_and_rebuilt_without_losing_recordings() {
        let t = Temp::new();
        let q = t.open();
        let id = recording(&q);
        fs::write(t.0.join("index.sqlite3"), b"broken index").unwrap();
        let (q, warnings) = Queue::open(&t.0).unwrap();
        assert!(!warnings.is_empty());
        assert_eq!(q.list().unwrap()[0].id, id);
        assert_eq!(q.read(&id).unwrap().audio.len(), 3);
    }
    #[test]
    fn one_unreadable_item_does_not_hide_healthy_items_and_can_be_explicitly_discarded() {
        let t = Temp::new();
        let q = t.open();
        let bad = recording(&q);
        let good = recording(&q);
        fs::write(q.path(&bad).unwrap(), b"damaged spool").unwrap();
        let items = q.list().unwrap();
        assert_eq!(items.len(), 2);
        assert!(items.iter().find(|i| i.id == bad).unwrap().error.is_some());
        assert_eq!(q.read(&good).unwrap().audio.len(), 3);
        q.remove(&bad, false).unwrap();
        assert_eq!(q.list().unwrap().len(), 1);
    }
    #[test]
    fn failed_write_keeps_previous_authenticated_frames() {
        let t = Temp::new();
        let q = t.open();
        let id = recording(&q);
        let mut readonly = File::open(q.path(&id).unwrap()).unwrap();
        assert!(append_blob(&mut readonly, 1, &[0; 4]).is_err());
        assert_eq!(q.read(&id).unwrap().audio, [0.25, -0.5, 0.75]);
    }
    #[test]
    fn path_traversal_is_refused() {
        let t = Temp::new();
        let q = t.open();
        assert!(q.read("../key").is_err());
        assert!(q.remove("C:\\secret", false).is_err());
    }
    #[test]
    fn queue_recovers_after_child_process_exits_without_destructors() {
        let t = Temp::new();
        let result = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "queue::tests::crash_child", "--ignored"])
            .env("CAPTURE_QUEUE_CRASH_TEST", &t.0)
            .status()
            .unwrap();
        assert_eq!(result.code(), Some(37));
        let (q, warnings) = Queue::open(&t.0).unwrap();
        assert!(!warnings.is_empty());
        let items = q.list().unwrap();
        assert_eq!(items.len(), 1);
        assert!(items[0].incomplete);
        assert_eq!(q.read(&items[0].id).unwrap().audio, [0.25, -0.5]);
    }
    #[test]
    #[ignore = "child process helper, invoked with a private temporary directory"]
    fn crash_child() {
        let Ok(root) = std::env::var("CAPTURE_QUEUE_CRASH_TEST") else {
            return;
        };
        let q = Queue::open(root).unwrap().0;
        let (_, mut sink) = q.begin(DeviceFormat::new(48_000, 2), "test").unwrap();
        sink.on_frames(&[0.25, -0.5]).unwrap();
        std::process::exit(37);
    }
    #[test]
    fn independent_spool_keeps_audio_when_other_sink_fails_and_reports_drop_count() {
        use crate::audio::AudioEngine;
        use crate::audio::engine::FakeSource;
        use crate::audio::sink::{FailingSink, MonoAudio};
        let t = Temp::new();
        let q = t.open();
        let format = DeviceFormat::new(48_000, 4);
        let source = FakeSource {
            format,
            samples: vec![0.2; 4096],
            repeat: true,
        };
        let mut engine =
            AudioEngine::start(Box::new(source), std::time::Duration::from_millis(100)).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(30));
        let (id, spool) = q.begin(format, "fake sustained audio").unwrap();
        let mono = MonoAudio::new();
        engine
            .begin(vec![spool, mono.sink(), Box::new(FailingSink)])
            .unwrap();
        let start = std::time::Instant::now();
        std::thread::sleep(std::time::Duration::from_secs(2));
        let done = engine.end(Outcome::Process).unwrap();
        eprintln!(
            "durable native fake capture: {} samples in {:?}, {} dropped, {} sink errors",
            done.samples,
            start.elapsed(),
            done.dropped,
            done.errors.len()
        );
        assert_eq!(done.dropped, 0);
        assert_eq!(done.errors.len(), 1);
        assert!(done.samples > 192_000);
        assert_eq!(q.read(&id).unwrap().audio.len(), done.samples);
        assert!(!mono.is_empty());
    }
    #[test]
    fn encrypted_sync_spool_throughput_is_measured_at_native_four_channel_format() {
        let t = Temp::new();
        let q = t.open();
        let (id, mut sink) = q
            .begin(DeviceFormat::new(48_000, 4), "native throughput")
            .unwrap();
        let chunk = vec![0.2; 4096];
        let start = std::time::Instant::now();
        for _ in 0..128 {
            sink.on_frames(&chunk).unwrap();
        }
        sink.finish(Outcome::Process).unwrap();
        let elapsed = start.elapsed();
        eprintln!(
            "DPAPI+sync native spool: {} samples in {:?} ({:.0} samples/sec); native 48kHz x4 requires 192000/sec",
            128 * 4096,
            elapsed,
            (128 * 4096) as f64 / elapsed.as_secs_f64()
        );
        assert_eq!(q.summary(&id).unwrap().samples, Some(128 * 4096));
        assert_eq!(q.read(&id).unwrap().audio.len(), 128 * 4096);
    }
    #[test]
    fn read_only_attach_does_not_create_a_queue_or_reconcile_a_live_recording() {
        let t = Temp::new();
        assert!(Queue::attach(&t.0).list().unwrap().is_empty());
        assert!(!t.0.exists());
        let q = t.open();
        let (id, mut sink) = q.begin(DeviceFormat::new(16_000, 1), "active").unwrap();
        sink.on_frames(&[0.2; 64]).unwrap();
        let before = fs::read(q.path(&id).unwrap()).unwrap();
        let reader = Queue::attach(&t.0);
        assert_eq!(reader.list().unwrap().len(), 1);
        assert_eq!(fs::read(q.path(&id).unwrap()).unwrap(), before);
        sink.on_frames(&[0.3; 64]).unwrap();
        sink.finish(Outcome::Process).unwrap();
        assert_eq!(q.read(&id).unwrap().audio.len(), 128);
    }
}
