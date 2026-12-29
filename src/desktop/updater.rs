//! In-app release downloader, SHA-256 verifier, atomic installer, and relauncher.
//!
//! Downloads official GitHub Release archives over HTTPS via bounded `curl`,
//! verifies SHA-256 before extraction, atomically replaces the installed macOS
//! `.app` bundle or Linux binary with rollback on error, and launches the new
//! build cleanly.

use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use anyhow::{Context, Result, anyhow, bail, ensure};
use radio_slate::infrastructure::{ReleaseAsset, parse_sha256_manifest, process::CurlRequest};

use super::http::USER_AGENT;
#[cfg(target_os = "macos")]
use super::login_item;

const MAX_ARCHIVE_BYTES: u64 = 128 * 1024 * 1024;
const MAX_CHECKSUM_BYTES: u64 = 64 * 1024;
const DOWNLOAD_TIMEOUT_SECS: u64 = 120;
const CHECKSUM_TIMEOUT_SECS: u64 = 15;

/// Target location that can be replaced in place by the updater.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum InstallTarget {
    #[cfg(target_os = "macos")]
    MacOsAppBundle(PathBuf),
    #[cfg(target_os = "linux")]
    LinuxBinary(PathBuf),
}

impl InstallTarget {
    fn path(&self) -> &Path {
        match self {
            #[cfg(target_os = "macos")]
            Self::MacOsAppBundle(path) => path,
            #[cfg(target_os = "linux")]
            Self::LinuxBinary(path) => path,
            #[cfg(not(any(target_os = "macos", target_os = "linux")))]
            _ => unreachable!("no install target exists on this platform"),
        }
    }
}

/// Whether the running copy can replace itself with a new version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum InstallSupport {
    InPlace(InstallTarget),
    /// A package manager owns the files. Replacing them, even as root, would
    /// leave its records wrong.
    PackageManaged,
    /// This user cannot replace files in the folder that holds the app.
    NotWritable(PathBuf),
    /// There is no installed copy that the updater knows how to replace.
    Unsupported,
}

impl InstallSupport {
    /// Look at the running copy. This writes to the disk, so call it off the
    /// main thread.
    pub(crate) fn detect() -> Self {
        std::env::current_exe().map_or(Self::Unsupported, |exe| Self::for_exe(&exe))
    }

    fn for_exe(exe: &Path) -> Self {
        let Some(target) = detect_install_target_for_exe(exe) else {
            return Self::Unsupported;
        };
        let path = target.path();
        // Homebrew links to its files from elsewhere.
        let resolved = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
        if is_package_managed(&resolved) {
            return Self::PackageManaged;
        }
        let Some(folder) = path.parent() else {
            return Self::Unsupported;
        };
        // An install stages the new version here and renames it into place.
        // Trying it covers permissions, access lists and read-only disks.
        if let Err(error) = TempWorkDir::new_in(folder, "write-test") {
            tracing::info!(%error, "this copy cannot be updated in place");
            return Self::NotWritable(folder.to_path_buf());
        }
        Self::InPlace(target)
    }

    /// Whether to offer to install `asset`, which needs a published checksum.
    pub(crate) fn can_install(&self, asset: &ReleaseAsset) -> bool {
        matches!(self, Self::InPlace(_)) && (asset.sha256.is_some() || asset.sha256_url.is_some())
    }

    /// Why this copy cannot update itself, and what to do instead.
    pub(crate) fn hint(&self) -> Option<String> {
        match self {
            Self::InPlace(_) => None,
            Self::PackageManaged => Some(
                "A package manager installed this copy, so update it with a new package. \
                 The release page has one for Fedora."
                    .to_owned(),
            ),
            Self::NotWritable(folder) => Some(format!(
                "ShoutKit can't replace itself in {}. Download the new version from the \
                 release page.",
                folder.display()
            )),
            Self::Unsupported => cfg!(target_os = "macos").then(|| {
                "In-app install requires running from an installed ShoutKit.app bundle.".to_owned()
            }),
        }
    }
}

/// Whether `path` is where only package managers put files: `/usr` apart from
/// `/usr/local`, or Homebrew's Cellar, which the user can often write to.
fn is_package_managed(path: &Path) -> bool {
    (path.starts_with("/usr") && !path.starts_with("/usr/local"))
        || path.components().any(|part| part.as_os_str() == "Cellar")
}

/// The part of an installation that an update replaces.
///
/// On macOS, requires running from an installed `.app` bundle (such as
/// `/Applications/ShoutKit.app` or `/Applications/ShoutKit GPUI.app`).
/// On Linux, updates the running executable in place.
fn detect_install_target_for_exe(exe: &Path) -> Option<InstallTarget> {
    #[cfg(target_os = "macos")]
    {
        login_item::macos_app_bundle_for_exe(exe)
            .map(|bundle| InstallTarget::MacOsAppBundle(bundle.to_path_buf()))
    }
    #[cfg(target_os = "linux")]
    {
        Some(InstallTarget::LinuxBinary(exe.to_path_buf()))
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = exe;
        None
    }
}

static TEMP_DIR_SEQ: AtomicU64 = AtomicU64::new(0);

/// Private temporary directory removed automatically on drop (avoids adding
/// runtime dependencies outside `[dev-dependencies]`).
struct TempWorkDir {
    path: PathBuf,
}

impl TempWorkDir {
    fn new(prefix: &str) -> Result<Self> {
        Self::new_in(&std::env::temp_dir(), prefix)
    }

    fn new_in(base: &Path, prefix: &str) -> Result<Self> {
        let pid = std::process::id();
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        for _ in 0..32 {
            let seq = TEMP_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
            let candidate = base.join(format!(".shoutkit-{prefix}-{pid}-{nanos}-{seq}"));
            match fs::create_dir(&candidate) {
                Ok(()) => return Ok(Self { path: candidate }),
                Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(err) => {
                    return Err(err).with_context(|| {
                        format!(
                            "failed creating temporary directory {}",
                            candidate.display()
                        )
                    });
                }
            }
        }
        bail!("failed allocating unique temporary directory")
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempWorkDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

/// Downloaded release archive staged in a private temporary directory, ready
/// for SHA-256 verification and atomic installation.
pub(crate) struct StagedDownload {
    _work: TempWorkDir,
    archive_path: PathBuf,
    asset_name: String,
    expected_sha256: String,
}

/// Stage 1: Download `asset` and resolve its expected SHA-256 checksum.
pub(crate) fn download_release_archive(asset: &ReleaseAsset) -> Result<StagedDownload> {
    let work = TempWorkDir::new("update-stage")?;
    let archive_name = Path::new(&asset.name)
        .file_name()
        .ok_or_else(|| anyhow!("invalid release asset filename"))?;
    let archive_path = work.path().join(archive_name);

    download_https_to_file(
        &asset.download_url,
        &archive_path,
        MAX_ARCHIVE_BYTES,
        DOWNLOAD_TIMEOUT_SECS,
    )
    .context("failed downloading release archive")?;

    let expected_sha256 = resolve_expected_sha256(asset, work.path())?;

    Ok(StagedDownload {
        _work: work,
        archive_path,
        asset_name: asset.name.clone(),
        expected_sha256,
    })
}

/// Stage 2: Verify SHA-256 of the downloaded archive and atomically install it
/// into `target`. Returns the path to relaunch.
pub(crate) fn verify_and_install_staged(
    staged: &StagedDownload,
    target: &InstallTarget,
) -> Result<PathBuf> {
    let actual_sha256 = compute_file_sha256(&staged.archive_path)?;
    ensure!(
        actual_sha256 == staged.expected_sha256,
        "SHA-256 checksum mismatch for {} (expected {}, got {actual_sha256})",
        staged.asset_name,
        staged.expected_sha256
    );

    install_verified_archive(&staged.archive_path, target)
}

/// Launch the freshly installed app bundle or executable detached from this
/// process. Callers should stop playback and quit the current instance right
/// after this succeeds.
pub(crate) fn relaunch(target: &Path) -> Result<()> {
    #[cfg(target_os = "macos")]
    {
        Command::new("/usr/bin/open")
            .arg("-n")
            .arg(target)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .with_context(|| format!("failed launching {}", target.display()))?;
        Ok(())
    }
    #[cfg(target_os = "linux")]
    {
        Command::new(target)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .with_context(|| format!("failed launching {}", target.display()))?;
        Ok(())
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = target;
        bail!("in-app relaunch is not supported on this platform")
    }
}

fn resolve_expected_sha256(asset: &ReleaseAsset, work_dir: &Path) -> Result<String> {
    if let Some(sha) = &asset.sha256 {
        return Ok(sha.clone());
    }
    let Some(sha_url) = &asset.sha256_url else {
        bail!("release asset is missing a SHA-256 checksum; download manually from GitHub");
    };
    let checksum_path = work_dir.join("checksum.sha256");
    download_https_to_file(
        sha_url,
        &checksum_path,
        MAX_CHECKSUM_BYTES,
        CHECKSUM_TIMEOUT_SECS,
    )
    .context("failed downloading SHA-256 checksum manifest")?;
    let manifest =
        fs::read_to_string(&checksum_path).context("failed reading SHA-256 checksum manifest")?;
    parse_sha256_manifest(&manifest, &asset.name).ok_or_else(|| {
        anyhow!(
            "checksum manifest did not contain an entry for {}",
            asset.name
        )
    })
}

fn download_https_to_file(url: &str, dest: &Path, max_bytes: u64, timeout_secs: u64) -> Result<()> {
    ensure!(
        url.starts_with("https://"),
        "refusing non-HTTPS update download URL"
    );
    let mut cmd = CurlRequest {
        url,
        allow_http: false,
        follow_redirects: true,
        timeout: Duration::from_secs(timeout_secs),
        user_agent: USER_AGENT,
    }
    .command()?;
    cmd.args(["--show-error", "--fail", "--max-filesize"])
        .arg(max_bytes.to_string())
        .arg("--output")
        .arg(dest)
        .stdin(Stdio::null());

    let output = cmd.output().context("failed running curl")?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let detail = stderr.trim();
        if detail.is_empty() {
            bail!("curl exited with {}", output.status);
        }
        bail!("{detail}");
    }
    let meta = fs::metadata(dest).context("downloaded file is missing")?;
    ensure!(
        meta.len() > 0 && meta.len() <= max_bytes,
        "downloaded file size ({} bytes) is outside allowed bounds",
        meta.len()
    );
    Ok(())
}

fn compute_file_sha256(path: &Path) -> Result<String> {
    // Read through stdin: given a path with a backslash, as on Windows, these
    // tools escape the name and put a backslash before the digest.
    let file = fs::File::open(path).context("failed opening update for checksum")?;

    #[cfg(target_os = "macos")]
    let output = Command::new("/usr/bin/shasum")
        .args(["-a", "256"])
        .stdin(file)
        .output()
        .context("failed running shasum")?;

    #[cfg(not(target_os = "macos"))]
    let output = Command::new("sha256sum")
        .stdin(file)
        .output()
        .context("failed running sha256sum")?;

    ensure!(
        output.status.success(),
        "checksum tool exited with {}",
        output.status
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    let digest = stdout
        .split_whitespace()
        .next()
        .ok_or_else(|| anyhow!("checksum tool produced empty output"))?;
    ensure!(
        digest.len() == 64 && digest.bytes().all(|b| b.is_ascii_hexdigit()),
        "checksum tool produced invalid SHA-256 digest"
    );
    Ok(digest.to_ascii_lowercase())
}

fn install_verified_archive(archive_path: &Path, target: &InstallTarget) -> Result<PathBuf> {
    match target {
        #[cfg(target_os = "macos")]
        InstallTarget::MacOsAppBundle(dest_app) => {
            install_macos_app_archive(archive_path, dest_app)?;
            Ok(dest_app.clone())
        }
        #[cfg(target_os = "linux")]
        InstallTarget::LinuxBinary(dest_exe) => {
            install_linux_tarball(archive_path, dest_exe)?;
            Ok(dest_exe.clone())
        }
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        _ => bail!("cannot install {} on this platform", archive_path.display()),
    }
}

#[cfg(target_os = "macos")]
fn install_macos_app_archive(archive_path: &Path, dest_app: &Path) -> Result<()> {
    let extract_dir = TempWorkDir::new("update-extract")?;
    let status = Command::new("/usr/bin/ditto")
        .args(["-x", "-k"])
        .arg(archive_path)
        .arg(extract_dir.path())
        .stdin(Stdio::null())
        .status()
        .context("failed running ditto to extract update")?;
    ensure!(status.success(), "ditto extraction failed with {status}");

    let extracted_app = extract_dir.path().join("ShoutKit").join("ShoutKit.app");
    let extracted_bin = extracted_app
        .join("Contents")
        .join("MacOS")
        .join("shoutkit");
    ensure!(
        extracted_bin.is_file(),
        "update archive is missing ShoutKit.app/Contents/MacOS/shoutkit"
    );

    verify_macos_codesign(&extracted_app)?;

    let parent = dest_app
        .parent()
        .ok_or_else(|| anyhow!("destination app bundle has no parent directory"))?;
    let pid = std::process::id();
    let staged_sibling = parent.join(format!(".ShoutKit-update-{pid}.app"));
    let backup_sibling = parent.join(format!(".ShoutKit-backup-{pid}.app"));

    // Clean up any leftovers from a prior interrupted update.
    let _ = fs::remove_dir_all(&staged_sibling);
    let _ = fs::remove_dir_all(&backup_sibling);

    // Copy extracted bundle onto the same filesystem as `dest_app` so rename is atomic.
    let copy_status = Command::new("/usr/bin/ditto")
        .arg(&extracted_app)
        .arg(&staged_sibling)
        .stdin(Stdio::null())
        .status()
        .context("failed staging updated app bundle")?;
    if !copy_status.success() {
        let _ = fs::remove_dir_all(&staged_sibling);
        bail!("failed staging updated app bundle (ditto exited with {copy_status})");
    }

    if let Err(err) = preserve_macos_bundle_identity(dest_app, &staged_sibling) {
        let _ = fs::remove_dir_all(&staged_sibling);
        return Err(err);
    }

    // Best-effort clear quarantine attributes on the staged bundle.
    let _ = Command::new("/usr/bin/xattr")
        .args(["-cr"])
        .arg(&staged_sibling)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();

    let had_existing = dest_app.exists();
    if had_existing && let Err(err) = fs::rename(dest_app, &backup_sibling) {
        let _ = fs::remove_dir_all(&staged_sibling);
        return Err(err).with_context(|| {
            format!(
                "failed moving existing bundle {} aside (check folder permissions)",
                dest_app.display()
            )
        });
    }

    if let Err(err) = fs::rename(&staged_sibling, dest_app) {
        if had_existing {
            let _ = fs::rename(&backup_sibling, dest_app);
        }
        let _ = fs::remove_dir_all(&staged_sibling);
        return Err(err).with_context(|| {
            format!("failed installing updated bundle at {}", dest_app.display())
        });
    }

    if had_existing {
        let _ = fs::remove_dir_all(&backup_sibling);
    }
    Ok(())
}

/// If the installed bundle uses a custom side-by-side identity (e.g.
/// `ShoutKit GPUI.app` with `io.github.kevintcoughlin.shoutkit.gpui`), keep
/// those Info.plist keys and re-sign ad-hoc so macOS keeps it distinct from
/// TestFlight/App Store `ShoutKit.app`.
#[cfg(target_os = "macos")]
fn preserve_macos_bundle_identity(existing_app: &Path, staged_app: &Path) -> Result<()> {
    let existing_plist = existing_app.join("Contents").join("Info.plist");
    let staged_plist = staged_app.join("Contents").join("Info.plist");
    if !existing_plist.is_file() || !staged_plist.is_file() {
        return Ok(());
    }
    let existing_id = read_plist_string(&existing_plist, "CFBundleIdentifier");
    let staged_id = read_plist_string(&staged_plist, "CFBundleIdentifier");
    if existing_id.is_none() || existing_id == staged_id {
        return Ok(());
    }
    for key in ["CFBundleName", "CFBundleDisplayName", "CFBundleIdentifier"] {
        if let Some(value) = read_plist_string(&existing_plist, key) {
            let status = Command::new("/usr/bin/plutil")
                .args(["-replace", key, "-string", &value])
                .arg(&staged_plist)
                .stdin(Stdio::null())
                .status()
                .context("failed updating Info.plist identity")?;
            ensure!(status.success(), "plutil failed updating {key}");
        }
    }
    let sign_status = Command::new("/usr/bin/codesign")
        .args(["--force", "--deep", "--sign", "-"])
        .arg(staged_app)
        .stdin(Stdio::null())
        .status()
        .context("failed re-signing updated bundle")?;
    ensure!(
        sign_status.success(),
        "codesign failed re-signing updated bundle"
    );
    verify_macos_codesign(staged_app)
}

#[cfg(target_os = "macos")]
fn read_plist_string(plist: &Path, key: &str) -> Option<String> {
    let output = Command::new("/usr/bin/plutil")
        .args(["-extract", key, "raw", "-o", "-"])
        .arg(plist)
        .stdin(Stdio::null())
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let value = String::from_utf8(output.stdout).ok()?.trim().to_owned();
    (!value.is_empty()).then_some(value)
}

#[cfg(target_os = "macos")]
fn verify_macos_codesign(app: &Path) -> Result<()> {
    let status = Command::new("/usr/bin/codesign")
        .args(["--verify", "--deep", "--strict"])
        .arg(app)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .context("failed running codesign verification")?;
    ensure!(
        status.success(),
        "downloaded app bundle failed codesign verification"
    );
    Ok(())
}

#[cfg(target_os = "linux")]
fn install_linux_tarball(archive_path: &Path, dest_exe: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt as _;

    let extract_dir = TempWorkDir::new("update-extract")?;
    let status = Command::new("tar")
        .arg("-xf")
        .arg(archive_path)
        .arg("-C")
        .arg(extract_dir.path())
        .stdin(Stdio::null())
        .status()
        .context("failed running tar to extract update")?;
    ensure!(
        status.success(),
        "tar extraction failed with {status}; updates need tar and xz"
    );

    // The layout made by scripts/package-shoutkit.sh.
    let extracted_bin = extract_dir.path().join("shoutkit/bin/shoutkit");
    ensure!(
        extracted_bin.is_file(),
        "update archive is missing shoutkit/bin/shoutkit"
    );

    let parent = dest_exe
        .parent()
        .ok_or_else(|| anyhow!("destination executable has no parent directory"))?;
    let staged_sibling = parent.join(format!(".shoutkit-update-{}", std::process::id()));
    let _ = fs::remove_file(&staged_sibling);
    fs::copy(&extracted_bin, &staged_sibling).context("failed staging updated binary")?;
    fs::set_permissions(&staged_sibling, fs::Permissions::from_mode(0o755))
        .context("failed setting executable permissions on updated binary")?;

    if let Err(err) = fs::rename(&staged_sibling, dest_exe) {
        let _ = fs::remove_file(&staged_sibling);
        return Err(err)
            .with_context(|| format!("failed replacing executable at {}", dest_exe.display()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compute_file_sha256_matches_known_digest() {
        let dir = tempfile::tempdir().unwrap();
        let name = if cfg!(windows) {
            "sample.bin"
        } else {
            r"sam\ple.bin"
        };
        let file = dir.path().join(name);
        fs::write(&file, b"shoutkit-update-test").unwrap();
        assert_eq!(
            compute_file_sha256(&file).unwrap(),
            "9157ead5c40667ad6fd42ed2756253b0b8a516f114f5f5aa1397cc9fef0971e7"
        );
    }

    #[test]
    fn package_managed_paths_are_recognized() {
        for (path, managed) in [
            ("/usr/bin/shoutkit", true),
            ("/usr/lib/shoutkit/shoutkit", true),
            ("/opt/homebrew/Cellar/shoutkit/0.4.0/ShoutKit.app", true),
            (
                "/home/linuxbrew/.linuxbrew/Cellar/shoutkit/0.4.0/bin/shoutkit",
                true,
            ),
            ("/usr/local/bin/shoutkit", false),
            ("/home/me/.local/bin/shoutkit", false),
            ("/home/me/usr/bin/shoutkit", false),
            ("/opt/shoutkit/shoutkit", false),
            ("/Applications/ShoutKit.app", false),
        ] {
            assert_eq!(is_package_managed(Path::new(path)), managed, "{path}");
        }
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn only_a_copy_that_can_be_replaced_is_updated_in_place() {
        let dir = tempfile::tempdir().unwrap();
        let app = if cfg!(target_os = "macos") {
            "ShoutKit.app/Contents/MacOS/shoutkit"
        } else {
            "shoutkit"
        };
        let install = |folder: &Path| {
            let exe = folder.join(app);
            fs::create_dir_all(exe.parent().unwrap()).unwrap();
            fs::write(&exe, b"old-binary").unwrap();
            exe
        };
        let asset = ReleaseAsset {
            name: "shoutkit.zip".to_owned(),
            download_url: "https://example.test/shoutkit.zip".to_owned(),
            size_bytes: 1,
            sha256: Some("0".repeat(64)),
            sha256_url: None,
        };

        let own = dir.path().join("own");
        let support = InstallSupport::for_exe(&install(&own));
        assert!(matches!(support, InstallSupport::InPlace(_)));
        assert!(support.can_install(&asset));
        assert_eq!(support.hint(), None);
        assert_eq!(fs::read_dir(&own).unwrap().count(), 1, "left a file behind");

        let packaged = InstallSupport::for_exe(&install(&dir.path().join("Cellar/shoutkit")));
        assert_eq!(packaged, InstallSupport::PackageManaged);
        assert!(!packaged.can_install(&asset));
        assert!(packaged.hint().is_some());

        // A folder that is gone refuses new files for every user. A read-only
        // one would not refuse root, which CI containers run as.
        let gone = dir.path().join("gone");
        let blocked = InstallSupport::for_exe(&gone.join(app));
        assert_eq!(blocked, InstallSupport::NotWritable(gone));
        assert!(!blocked.can_install(&asset));
        assert!(blocked.hint().is_some());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_install_replaces_the_binary_from_a_packaged_release() {
        use std::os::unix::fs::PermissionsExt as _;

        for format in ["tar.xz", "tar.gz"] {
            let dir = tempfile::tempdir().unwrap();
            let new_exe = dir.path().join("new-build");
            fs::write(&new_exe, b"new-binary").unwrap();
            let archive = dir.path().join(format!("shoutkit-linux-x86_64.{format}"));
            let packaged = Command::new("bash")
                .arg("scripts/package-shoutkit.sh")
                .args([&new_exe, &archive])
                .current_dir(env!("CARGO_MANIFEST_DIR"))
                .status()
                .unwrap();
            assert!(packaged.success());

            let dest = dir.path().join("shoutkit");
            fs::write(&dest, b"old-binary").unwrap();
            install_linux_tarball(&archive, &dest).unwrap();
            assert_eq!(fs::read(&dest).unwrap(), b"new-binary");
            let mode = fs::metadata(&dest).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o755);
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn detect_install_target_recognizes_macos_app_bundle() {
        let dev_exe = Path::new("/Users/test/repo/target/debug/shoutkit");
        assert!(detect_install_target_for_exe(dev_exe).is_none());

        for non_bundle in [
            "/Users/test/my.app/target/debug/shoutkit",
            "/Users/test/my.app/Contents/Helpers/shoutkit",
            "/Users/test/my.app/Contents/MacOS/nested/shoutkit",
            "/Users/test/shoutkit.app",
        ] {
            assert!(
                detect_install_target_for_exe(Path::new(non_bundle)).is_none(),
                "{non_bundle}"
            );
        }

        let app_exe = Path::new("/Applications/ShoutKit GPUI.app/Contents/MacOS/shoutkit");
        assert_eq!(
            detect_install_target_for_exe(app_exe),
            Some(InstallTarget::MacOsAppBundle(PathBuf::from(
                "/Applications/ShoutKit GPUI.app"
            )))
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_app_archive_install_swaps_bundle_and_preserves_gpui_identity() {
        let dir = tempfile::tempdir().unwrap();

        // Create a mock existing "ShoutKit GPUI.app" bundle.
        let dest_app = dir.path().join("ShoutKit GPUI.app");
        let dest_contents = dest_app.join("Contents");
        fs::create_dir_all(dest_contents.join("MacOS")).unwrap();
        fs::write(dest_contents.join("MacOS").join("shoutkit"), b"old-binary").unwrap();
        fs::write(
            dest_contents.join("Info.plist"),
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>CFBundleName</key><string>ShoutKit GPUI</string>
  <key>CFBundleDisplayName</key><string>ShoutKit GPUI</string>
  <key>CFBundleIdentifier</key><string>io.github.kevintcoughlin.shoutkit.gpui</string>
  <key>CFBundleExecutable</key><string>shoutkit</string>
</dict></plist>"#,
        )
        .unwrap();

        // Create a mock release zip with ShoutKit/ShoutKit.app (signed ad-hoc).
        let stage = dir.path().join("stage");
        let new_app = stage.join("ShoutKit").join("ShoutKit.app");
        fs::create_dir_all(new_app.join("Contents").join("MacOS")).unwrap();
        let new_bin = new_app.join("Contents").join("MacOS").join("shoutkit");
        // Use a real Mach-O binary (`/usr/bin/true`) so `codesign --force --deep --sign -` succeeds.
        fs::copy("/usr/bin/true", &new_bin).unwrap();
        fs::write(
            new_app.join("Contents").join("Info.plist"),
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>CFBundleName</key><string>ShoutKit</string>
  <key>CFBundleDisplayName</key><string>ShoutKit</string>
  <key>CFBundleIdentifier</key><string>io.github.kevintcoughlin.shoutkit</string>
  <key>CFBundleExecutable</key><string>shoutkit</string>
</dict></plist>"#,
        )
        .unwrap();
        assert!(
            Command::new("/usr/bin/codesign")
                .args(["--force", "--deep", "--sign", "-"])
                .arg(&new_app)
                .status()
                .unwrap()
                .success()
        );
        let archive = dir.path().join("shoutkit-v0.2.0-nightly-macos-arm64.zip");
        assert!(
            Command::new("/usr/bin/ditto")
                .args(["-c", "-k", "--keepParent"])
                .arg(stage.join("ShoutKit"))
                .arg(&archive)
                .status()
                .unwrap()
                .success()
        );

        install_macos_app_archive(&archive, &dest_app).unwrap();

        // Binary replaced, identity preserved, and bundle passes strict codesign verify.
        let installed_bytes = fs::read(dest_app.join("Contents/MacOS/shoutkit")).unwrap();
        assert_ne!(installed_bytes, b"old-binary");
        assert_eq!(
            read_plist_string(&dest_app.join("Contents/Info.plist"), "CFBundleIdentifier")
                .as_deref(),
            Some("io.github.kevintcoughlin.shoutkit.gpui")
        );
        verify_macos_codesign(&dest_app).unwrap();
    }

    /// Downloads and installs the latest published release over a stand-in for
    /// an older copy. The Release workflow runs it, with the releases listed in
    /// the file that `SHOUTKIT_RELEASES_JSON` names.
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    #[ignore = "downloads the latest release"]
    fn the_latest_release_installs() {
        use radio_slate::infrastructure::{UpdateCheckState, evaluate_releases_json};

        let list = std::env::var_os("SHOUTKIT_RELEASES_JSON").expect("SHOUTKIT_RELEASES_JSON");
        let json = fs::read_to_string(list).unwrap();
        let UpdateCheckState::UpdateAvailable { latest, .. } =
            evaluate_releases_json(&json, "0.0.1", false).unwrap()
        else {
            panic!("no release is offered");
        };
        let asset = latest.asset.expect("a download for this platform");

        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join(if cfg!(target_os = "macos") {
            "ShoutKit.app/Contents/MacOS/shoutkit"
        } else {
            "shoutkit"
        });
        fs::create_dir_all(exe.parent().unwrap()).unwrap();
        fs::write(&exe, b"old-binary").unwrap();
        let support = InstallSupport::for_exe(&exe);
        assert!(support.can_install(&asset));
        let InstallSupport::InPlace(target) = support else {
            panic!("cannot install: {support:?}");
        };

        let staged = download_release_archive(&asset).unwrap();
        verify_and_install_staged(&staged, &target).unwrap();

        assert!(fs::metadata(&exe).unwrap().len() > 1024 * 1024);
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
        #[cfg(target_os = "macos")]
        {
            verify_macos_codesign(target.path()).unwrap();
            let plist = target.path().join("Contents/Info.plist");
            assert_eq!(
                read_plist_string(&plist, "CFBundleShortVersionString"),
                latest.version.map(|version| version.to_string())
            );
        }
    }
}
