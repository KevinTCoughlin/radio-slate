//! Structured logging, persistent rotating log file, and recent-log reader.

use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard},
};

use tracing_subscriber::{
    EnvFilter,
    fmt::{MakeWriter, writer::MakeWriterExt},
};

use crate::infrastructure::{
    recover_lock,
    storage::{APP_DIR, state_root},
};

/// Active log file name inside `<state_root>/radio-slate/logs/`.
pub const LOG_FILE_NAME: &str = "shoutkit.log";

/// Backup log file name written when [`LOG_FILE_NAME`] reaches [`MAX_LOG_BYTES`].
pub const ROTATED_LOG_FILE_NAME: &str = "shoutkit.log.1";

/// Maximum size in bytes of the active log file before rotating to `.1` (512 KiB).
pub const MAX_LOG_BYTES: u64 = 512 * 1024;

/// Resolve the persistent rotating log file path under the platform state directory.
///
/// Returns `None` if the platform state root cannot be resolved from the environment.
pub fn log_file_path() -> Option<PathBuf> {
    state_root()
        .ok()
        .map(|root| root.join(APP_DIR).join("logs").join(LOG_FILE_NAME))
}

/// Read up to the trailing `max_bytes` bytes of the active persistent log file
/// (prepending from the rotated `.1` backup when the active file is shorter).
pub fn read_recent_logs(max_bytes: usize) -> String {
    log_file_path().map_or_else(String::new, |path| read_recent_logs_from(&path, max_bytes))
}

/// Read up to the trailing `max_bytes` bytes from `path`, prepending bytes from
/// its `.1` rotated sibling when `path` alone is shorter than `max_bytes`.
pub fn read_recent_logs_from(path: &Path, max_bytes: usize) -> String {
    if max_bytes == 0 {
        return String::new();
    }

    let current = read_tail_bytes(path, max_bytes).unwrap_or_default();
    let combined = if current.len() < max_bytes {
        let remaining = max_bytes - current.len();
        let mut previous = read_tail_bytes(&rotated_path(path), remaining).unwrap_or_default();
        previous.extend_from_slice(&current);
        previous
    } else {
        current
    };

    // Trim any leading UTF-8 continuation bytes so slicing mid-character never
    // produces a stray replacement glyph at the beginning of the tail.
    let start = combined
        .iter()
        .position(|byte| (*byte & 0b1100_0000) != 0b1000_0000)
        .unwrap_or(combined.len());
    String::from_utf8_lossy(&combined[start..]).into_owned()
}

/// Initialize process-wide structured logging once.
///
/// Honors `RUST_LOG` when present; otherwise defaults to debug-level crate
/// logs when `verbose` is true or `warn` during normal CLI/desktop runs.
/// Tees log output to `stderr` and the persistent rotating log file when
/// writable, degrading cleanly to `stderr`-only otherwise.
pub fn init_tracing(verbose: bool) {
    let default_directive = if verbose {
        "radio_slate=debug,shoutkit=debug,info"
    } else {
        "warn"
    };
    let filter =
        EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(default_directive));

    let file_writer = log_file_path().and_then(|path| RotatingLogWriter::open(path, MAX_LOG_BYTES));

    if let Some(file_writer) = file_writer {
        let _ = tracing_subscriber::fmt()
            .with_env_filter(filter)
            .with_target(true)
            .with_ansi(false)
            .with_writer(std::io::stderr.and(file_writer))
            .try_init();
    } else {
        let _ = tracing_subscriber::fmt()
            .with_env_filter(filter)
            .with_target(true)
            .with_writer(std::io::stderr)
            .try_init();
    }
}

fn rotated_path(path: &Path) -> PathBuf {
    let mut name = path
        .file_name()
        .map_or_else(|| LOG_FILE_NAME.into(), ToOwned::to_owned);
    name.push(".1");
    match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.join(name),
        _ => PathBuf::from(name),
    }
}

fn read_tail_bytes(path: &Path, max_bytes: usize) -> std::io::Result<Vec<u8>> {
    let mut file = File::open(path)?;
    let len = file.metadata()?.len();
    let max_u64 = u64::try_from(max_bytes).unwrap_or(u64::MAX);
    if len > max_u64 {
        let offset = i64::try_from(max_u64).unwrap_or(i64::MAX);
        file.seek(SeekFrom::End(-offset))?;
    }
    let mut buf = Vec::with_capacity(usize::try_from(len.min(max_u64)).unwrap_or(max_bytes));
    file.read_to_end(&mut buf)?;
    if buf.len() > max_bytes {
        buf.drain(..buf.len() - max_bytes);
    }
    Ok(buf)
}

#[derive(Clone)]
struct RotatingLogWriter {
    state: Arc<Mutex<RotatingLogState>>,
}

struct RotatingLogState {
    path: PathBuf,
    max_bytes: u64,
    file: Option<File>,
    len: u64,
}

impl RotatingLogWriter {
    fn open(path: PathBuf, max_bytes: u64) -> Option<Self> {
        let (file, len) = open_append(&path).ok()?;
        Some(Self {
            state: Arc::new(Mutex::new(RotatingLogState {
                path,
                max_bytes,
                file: Some(file),
                len,
            })),
        })
    }

    fn lock(&self) -> MutexGuard<'_, RotatingLogState> {
        recover_lock(&self.state)
    }
}

impl<'a> MakeWriter<'a> for RotatingLogWriter {
    type Writer = RotatingLogGuard<'a>;

    fn make_writer(&'a self) -> Self::Writer {
        RotatingLogGuard { state: self.lock() }
    }
}

struct RotatingLogGuard<'a> {
    state: MutexGuard<'a, RotatingLogState>,
}

impl Write for RotatingLogGuard<'_> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        // Swallow disk errors so the stderr tee stays healthy even if storage
        // fills up or becomes read-only after startup.
        let _ = self.state.write_bytes(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        if let Some(file) = self.state.file.as_mut() {
            let _ = file.flush();
        }
        Ok(())
    }
}

impl RotatingLogState {
    fn write_bytes(&mut self, buf: &[u8]) -> std::io::Result<()> {
        if buf.is_empty() {
            return Ok(());
        }
        let incoming = u64::try_from(buf.len()).unwrap_or(u64::MAX);
        if self.len > 0 && self.len.saturating_add(incoming) > self.max_bytes {
            self.rotate()?;
        }
        if self.file.is_none() {
            let (file, len) = open_append(&self.path)?;
            self.file = Some(file);
            self.len = len;
        }
        if let Some(file) = self.file.as_mut() {
            file.write_all(buf)?;
            self.len = self.len.saturating_add(incoming);
        }
        Ok(())
    }

    fn rotate(&mut self) -> std::io::Result<()> {
        self.file.take();
        let backup = rotated_path(&self.path);
        // Remove any previous backup first so rename succeeds on Windows too.
        let remove_err = fs::remove_file(&backup)
            .err()
            .filter(|err| err.kind() != std::io::ErrorKind::NotFound);
        let rename_err = if remove_err.is_none() {
            fs::rename(&self.path, &backup)
                .err()
                .filter(|err| err.kind() != std::io::ErrorKind::NotFound)
        } else {
            None
        };
        if remove_err.is_some() || rename_err.is_some() {
            // Transient rotation failure (e.g. backup locked by an indexer):
            // truncate the active log so logging recovers instead of staying dead.
            let file = OpenOptions::new()
                .create(true)
                .write(true)
                .truncate(true)
                .open(&self.path)?;
            self.file = Some(file);
            self.len = 0;
            return Ok(());
        }
        let (file, len) = open_append(&self.path)?;
        self.file = Some(file);
        self.len = len;
        Ok(())
    }
}

fn open_append(path: &Path) -> std::io::Result<(File, u64)> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }
    let file = OpenOptions::new().create(true).append(true).open(path)?;
    let len = file.metadata()?.len();
    Ok((file, len))
}

#[cfg(test)]
mod tests {
    use super::{
        LOG_FILE_NAME, ROTATED_LOG_FILE_NAME, RotatingLogWriter, read_recent_logs_from,
        rotated_path,
    };
    use std::{fs, io::Write};
    use tempfile::TempDir;
    use tracing_subscriber::fmt::MakeWriter;

    #[test]
    fn rotated_path_appends_dot_one_next_to_log_file() {
        let dir = TempDir::new().unwrap();
        let active = dir.path().join(LOG_FILE_NAME);
        assert_eq!(
            rotated_path(&active),
            dir.path().join(ROTATED_LOG_FILE_NAME)
        );
    }

    #[test]
    fn rotating_writer_rotates_when_max_bytes_exceeded() {
        let dir = TempDir::new().unwrap();
        let log_path = dir.path().join("logs").join(LOG_FILE_NAME);
        let writer = RotatingLogWriter::open(log_path.clone(), 32).unwrap();

        writer
            .make_writer()
            .write_all(b"01234567890123456789\n")
            .unwrap(); // 21 bytes
        writer
            .make_writer()
            .write_all(b"abcdefghijklmnopqrst\n")
            .unwrap(); // triggers rotate

        let backup_path = rotated_path(&log_path);
        assert!(backup_path.is_file());
        assert_eq!(
            fs::read_to_string(&backup_path).unwrap(),
            "01234567890123456789\n"
        );
        assert_eq!(
            fs::read_to_string(&log_path).unwrap(),
            "abcdefghijklmnopqrst\n"
        );

        let combined = read_recent_logs_from(&log_path, 64);
        assert_eq!(combined, "01234567890123456789\nabcdefghijklmnopqrst\n");

        let capped = read_recent_logs_from(&log_path, 10);
        assert_eq!(capped, "lmnopqrst\n");
    }

    #[test]
    fn rotating_writer_replaces_existing_backup_on_second_rotation() {
        let dir = TempDir::new().unwrap();
        let log_path = dir.path().join(LOG_FILE_NAME);
        let writer = RotatingLogWriter::open(log_path.clone(), 12).unwrap();

        writer.make_writer().write_all(b"first-line\n").unwrap();
        writer.make_writer().write_all(b"second-lin\n").unwrap();
        writer.make_writer().write_all(b"third-line\n").unwrap();

        assert_eq!(
            fs::read_to_string(rotated_path(&log_path)).unwrap(),
            "second-lin\n"
        );
        assert_eq!(fs::read_to_string(&log_path).unwrap(), "third-line\n");
    }

    #[test]
    fn open_fails_cleanly_when_target_is_a_directory() {
        let dir = TempDir::new().unwrap();
        let result = RotatingLogWriter::open(dir.path().to_path_buf(), 1024);
        assert!(result.is_none());
    }

    #[test]
    fn read_recent_logs_from_missing_file_returns_empty() {
        let dir = TempDir::new().unwrap();
        let missing = dir.path().join("missing.log");
        assert_eq!(read_recent_logs_from(&missing, 1024), "");
        assert_eq!(read_recent_logs_from(&missing, 0), "");
    }

    #[test]
    fn rotating_writer_recovers_when_backup_path_cannot_be_removed() {
        let dir = TempDir::new().unwrap();
        let log_path = dir.path().join(LOG_FILE_NAME);
        let backup_dir = rotated_path(&log_path);
        // A non-empty directory at `.1` causes `remove_file` to fail.
        fs::create_dir_all(backup_dir.join("locked")).unwrap();
        let writer = RotatingLogWriter::open(log_path.clone(), 16).unwrap();

        writer.make_writer().write_all(b"0123456789\n").unwrap();
        writer.make_writer().write_all(b"after-fail\n").unwrap();

        assert_eq!(fs::read_to_string(&log_path).unwrap(), "after-fail\n");
    }
}
