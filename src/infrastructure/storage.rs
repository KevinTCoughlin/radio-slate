//! Shared cross-platform storage paths and crash-safe atomic file writes.

use std::{
    env, fs,
    io::Write,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

pub(crate) const APP_DIR: &str = "radio-slate";

/// Distinguishes temp files from concurrent [`atomic_write`] calls.
static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// Resolve the base directory for user configuration/library files:
/// an absolute `$XDG_CONFIG_HOME`, else `~/Library/Application Support` (macOS),
/// `%APPDATA%` (Windows), or `~/.config` (Linux/other Unix).
pub(crate) fn config_root() -> anyhow::Result<PathBuf> {
    if let Some(xdg) = env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
    {
        return Ok(xdg);
    }
    let root_var = if cfg!(windows) { "APPDATA" } else { "HOME" };
    let root = env::var_os(root_var)
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .ok_or_else(|| anyhow::anyhow!("{root_var} must be set to an absolute path"))?;
    if cfg!(windows) {
        Ok(root)
    } else if cfg!(target_os = "macos") {
        Ok(root.join("Library").join("Application Support"))
    } else {
        Ok(root.join(".config"))
    }
}

/// Resolve the base directory for runtime state/cache files:
/// an absolute `$XDG_STATE_HOME`, else `~/Library/Application Support` (macOS),
/// `%APPDATA%` (Windows), or `~/.local/state` (Linux/other Unix).
pub(crate) fn state_root() -> anyhow::Result<PathBuf> {
    if let Some(xdg) = env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
    {
        return Ok(xdg);
    }
    if cfg!(any(target_os = "macos", windows)) {
        return config_root();
    }
    let home = env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .ok_or_else(|| anyhow::anyhow!("HOME must be set to an absolute path"))?;
    Ok(home.join(".local").join("state"))
}

/// Replace `path` atomically via a sibling temp file, `sync_all`, rename, and
/// parent directory fsync on Unix.
pub(crate) fn atomic_write(path: &Path, bytes: &[u8]) -> anyhow::Result<()> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }
    let tmp_path = temporary_sibling(path);
    let mut guard = RemoveOnDrop::arm(&tmp_path);
    {
        let mut file = fs::File::create(&tmp_path)?;
        file.write_all(bytes)?;
        file.sync_all()?;
    }
    fs::rename(&tmp_path, path)?;
    guard.disarm();
    sync_parent_dir(path)?;
    Ok(())
}

/// Rename `path` to `<path>.bak`, or to a timestamped `.bak` when that name is
/// taken, and return the new name.
pub(crate) fn move_aside(path: &Path) -> anyhow::Result<PathBuf> {
    let backup = unique_backup_path(path);
    fs::rename(path, &backup)?;
    Ok(backup)
}

fn unique_backup_path(path: &Path) -> PathBuf {
    let primary = append_suffix(path, ".bak");
    if !primary.exists() {
        return primary;
    }
    let millis = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |duration| duration.as_millis());
    for n in 0..10_000 {
        let suffix = if n == 0 {
            format!(".{millis}.bak")
        } else {
            format!(".{millis}.{n}.bak")
        };
        let candidate = append_suffix(path, &suffix);
        if !candidate.exists() {
            return candidate;
        }
    }
    append_suffix(path, &format!(".{millis}.bak"))
}

fn append_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut backed = path.as_os_str().to_owned();
    backed.push(suffix);
    PathBuf::from(backed)
}

pub(crate) fn temporary_sibling(path: &Path) -> PathBuf {
    let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let file_name = path
        .file_name()
        .unwrap_or(std::ffi::OsStr::new("store.json"));
    let mut name = file_name.to_os_string();
    name.push(format!(".{}.{seq}.tmp", std::process::id()));
    parent_dir(path).join(name)
}

fn parent_dir(path: &Path) -> &Path {
    match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        _ => Path::new("."),
    }
}

fn sync_parent_dir(path: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        let dir = fs::File::open(parent_dir(path))?;
        dir.sync_all()?;
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
    Ok(())
}

#[must_use = "disarm after a successful rename, or the temp file is removed"]
struct RemoveOnDrop {
    path: PathBuf,
    armed: bool,
}

impl RemoveOnDrop {
    fn arm(path: &Path) -> Self {
        Self {
            path: path.to_path_buf(),
            armed: true,
        }
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for RemoveOnDrop {
    fn drop(&mut self) {
        if self.armed {
            let _ = fs::remove_file(&self.path);
        }
    }
}
