//! Shared cross-platform storage paths and crash-safe atomic file writes.

use std::{
    env, fs,
    io::{ErrorKind, Write},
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
/// parent directory fsync on Unix, where the permissions are kept.
///
/// If `path` is a link, as dotfile managers make, the file it names is
/// replaced and the link stays. A link that leads nowhere, or to a folder that
/// cannot be written to, is itself replaced.
pub(crate) fn atomic_write(path: &Path, bytes: &[u8]) -> anyhow::Result<()> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }
    if path.is_symlink()
        && let Ok(target) = fs::canonicalize(path)
    {
        match replace_file(&target, bytes) {
            Err(error)
                if matches!(
                    error.kind(),
                    ErrorKind::PermissionDenied | ErrorKind::ReadOnlyFilesystem
                ) => {}
            result => return Ok(result?),
        }
    }
    Ok(replace_file(path, bytes)?)
}

fn replace_file(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let tmp_path = temporary_sibling(path);
    let mut guard = RemoveOnDrop::arm(&tmp_path);
    {
        let mut file = fs::File::create(&tmp_path)?;
        // Before the contents, which can hold a login. A file system that
        // refuses must not stop the save.
        #[cfg(unix)]
        if let Ok(old) = fs::symlink_metadata(path)
            && old.is_file()
        {
            let _ = file.set_permissions(old.permissions());
        }
        file.write_all(bytes)?;
        file.sync_all()?;
    }
    fs::rename(&tmp_path, path)?;
    guard.disarm();
    sync_parent_dir(path)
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

#[cfg(all(test, unix))]
mod tests {
    use std::os::unix::fs::{PermissionsExt as _, symlink};

    use super::*;

    #[test]
    fn atomic_write_keeps_a_link_and_updates_the_file_it_names() {
        let dir = tempfile::TempDir::new().unwrap();
        let dotfiles = dir.path().join("dotfiles");
        let app = dir.path().join("radio-slate");
        fs::create_dir_all(&dotfiles).unwrap();
        fs::create_dir_all(&app).unwrap();
        let real = dotfiles.join("config.json");
        let link = app.join("config.json");
        fs::write(&real, "old").unwrap();
        symlink("../dotfiles/config.json", &link).unwrap();

        atomic_write(&link, b"new").unwrap();

        assert!(fs::symlink_metadata(&link).unwrap().is_symlink());
        assert_eq!(fs::read_to_string(&real).unwrap(), "new");
        for folder in [&dotfiles, &app] {
            assert_eq!(fs::read_dir(folder).unwrap().count(), 1, "no temp files");
        }
    }

    #[test]
    fn atomic_write_replaces_a_link_to_nothing() {
        let dir = tempfile::TempDir::new().unwrap();
        let link = dir.path().join("config.json");
        symlink("gone/config.json", &link).unwrap();

        atomic_write(&link, b"new").unwrap();

        assert_eq!(fs::read_to_string(&link).unwrap(), "new");
    }

    /// Nix's home-manager links to a read-only store. Root can write anywhere,
    /// so there the linked file changes instead; the save works either way.
    #[test]
    fn atomic_write_saves_over_a_link_into_a_read_only_folder() {
        let dir = tempfile::TempDir::new().unwrap();
        let store = dir.path().join("store");
        fs::create_dir(&store).unwrap();
        fs::write(store.join("config.json"), "old").unwrap();
        let link = dir.path().join("config.json");
        symlink("store/config.json", &link).unwrap();
        fs::set_permissions(&store, fs::Permissions::from_mode(0o555)).unwrap();

        let saved = atomic_write(&link, b"new");
        fs::set_permissions(&store, fs::Permissions::from_mode(0o755)).unwrap();

        saved.unwrap();
        assert_eq!(fs::read_to_string(&link).unwrap(), "new");
    }

    /// Stream URLs can hold a login, so a library made private stays private.
    #[test]
    fn atomic_write_keeps_the_permissions_of_the_file() {
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join("stations.json");
        fs::write(&path, "old").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();

        atomic_write(&path, b"new").unwrap();

        let mode = fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        assert_eq!(fs::read_to_string(&path).unwrap(), "new");
    }
}
