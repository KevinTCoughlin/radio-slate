//! Lightweight GitHub Releases version parsing and update checking logic.

use std::{cmp::Ordering, fmt, path::PathBuf};

use serde::Deserialize;

/// GitHub Releases API endpoint for radio-slate / ShoutKit.
pub const RELEASES_API_URL: &str =
    "https://api.github.com/repos/kevintcoughlin/radio-slate/releases";

/// Parsed Semantic Version (`major.minor.patch[-prerelease]`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseVersion {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    pub prerelease: Option<String>,
}

impl ReleaseVersion {
    /// Parse a release tag or version string (e.g., `"v0.2.0"`, `"0.3.0-alpha.1"`).
    ///
    /// Returns `None` for non-semver tags such as `"nightly"`, `"latest"`, or
    /// incomplete versions like `"v1.2"`.
    pub fn parse(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        let without_v = trimmed
            .strip_prefix('v')
            .or_else(|| trimmed.strip_prefix('V'))
            .unwrap_or(trimmed);
        // Build metadata does not affect precedence in SemVer 2.0.0.
        let without_build = without_v
            .split_once('+')
            .map_or(without_v, |(head, _)| head);

        let (core, prerelease) = match without_build.split_once('-') {
            Some((core, pre)) => {
                if !is_valid_prerelease(pre) {
                    return None;
                }
                (core, Some(pre.to_owned()))
            }
            None => (without_build, None),
        };

        let mut parts = core.split('.');
        let major = parse_ascii_u64(parts.next()?)?;
        let minor = parse_ascii_u64(parts.next()?)?;
        let patch = parse_ascii_u64(parts.next()?)?;
        if parts.next().is_some() {
            return None;
        }

        Some(Self {
            major,
            minor,
            patch,
            prerelease,
        })
    }

    #[must_use]
    pub fn is_prerelease(&self) -> bool {
        self.prerelease.is_some()
    }
}

impl fmt::Display for ReleaseVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)?;
        if let Some(pre) = self.prerelease.as_deref() {
            write!(f, "-{pre}")?;
        }
        Ok(())
    }
}

impl PartialOrd for ReleaseVersion {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for ReleaseVersion {
    fn cmp(&self, other: &Self) -> Ordering {
        (self.major, self.minor, self.patch)
            .cmp(&(other.major, other.minor, other.patch))
            .then_with(|| match (&self.prerelease, &other.prerelease) {
                (None, None) => Ordering::Equal,
                // SemVer 2.0.0: a normal release has higher precedence than a
                // prerelease with the same major.minor.patch core.
                (None, Some(_)) => Ordering::Greater,
                (Some(_), None) => Ordering::Less,
                (Some(a), Some(b)) => compare_prerelease(a, b),
            })
    }
}

/// Downloadable release archive matching the current platform.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseAsset {
    pub name: String,
    pub download_url: String,
    pub size_bytes: u64,
    /// Lowercase 64-character hex SHA-256 digest when provided inline by the
    /// GitHub Releases API (`digest: "sha256:..."`).
    pub sha256: Option<String>,
    /// HTTPS URL to a companion `.sha256` manifest when `sha256` is not inline.
    pub sha256_url: Option<String>,
}

/// Metadata for a single qualifying GitHub Release.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseInfo {
    pub tag_name: String,
    /// Parsed semantic version when the release tag is semver; `None` for
    /// rolling preview tags such as `nightly`.
    pub version: Option<ReleaseVersion>,
    pub name: String,
    pub html_url: String,
    pub prerelease: bool,
    pub nightly: bool,
    pub published_at: Option<String>,
    /// Matching downloadable archive for the current OS and CPU architecture.
    pub asset: Option<ReleaseAsset>,
}

/// UI-facing state of an update check or in-app installation.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub enum UpdateCheckState {
    #[default]
    Idle,
    Checking,
    UpToDate {
        current: ReleaseVersion,
    },
    UpdateAvailable {
        current: ReleaseVersion,
        latest: ReleaseInfo,
    },
    Downloading {
        latest: ReleaseInfo,
    },
    Installing {
        latest: ReleaseInfo,
    },
    ReadyToRelaunch {
        latest: ReleaseInfo,
        relaunch_target: PathBuf,
    },
    Failed {
        message: String,
    },
}

#[derive(Debug, Deserialize)]
struct GitHubReleaseAsset {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    size: u64,
    #[serde(default)]
    digest: Option<String>,
}

#[derive(Debug, Deserialize)]
struct GitHubRelease {
    tag_name: String,
    #[serde(default)]
    name: Option<String>,
    html_url: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    published_at: Option<String>,
    #[serde(default)]
    updated_at: Option<String>,
    #[serde(default)]
    assets: Vec<GitHubReleaseAsset>,
}

/// Parse a GitHub Releases API JSON array and determine whether a newer
/// qualifying release exists relative to `current_version`.
///
/// Draft releases, unrecognized non-semver tags, and releases with invalid or
/// non-HTTPS `html_url` values are skipped.
/// Prereleases (marked either by GitHub's `prerelease` flag or by a semver
/// prerelease suffix) and the rolling `nightly` preview tag are ignored unless
/// `include_prereleases` is `true`.
pub fn evaluate_releases_json(
    raw_json: &str,
    current_version: &str,
    include_prereleases: bool,
) -> Result<UpdateCheckState, String> {
    let current = parse_current_version(current_version)
        .ok_or_else(|| format!("Invalid current version: {current_version}"))?;
    let releases: Vec<GitHubRelease> = serde_json::from_str(raw_json)
        .map_err(|err| format!("Failed to parse releases response: {err}"))?;

    let mut latest_semver: Option<(ReleaseVersion, ReleaseInfo)> = None;
    let mut current_published_at: Option<String> = None;
    let mut latest_nightly: Option<ReleaseInfo> = None;

    for release in releases {
        if release.draft {
            continue;
        }
        let Some(html_url) = validate_release_url(&release.html_url) else {
            continue;
        };
        let display_name = release
            .name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map_or_else(|| release.tag_name.clone(), str::to_owned);

        if is_nightly_tag(&release.tag_name) {
            // GitHub preserves the original `published_at` when a rolling tag
            // is edited in place via `gh release edit`; prefer the newer of
            // `updated_at` and `published_at` so rolling nightlies reflect
            // their latest publish time.
            let effective_timestamp = latest_timestamp(
                release.updated_at.as_deref(),
                release.published_at.as_deref(),
            )
            .map(str::to_owned);
            // Record the installed nightly's publish timestamp even when
            // pre-release updates are disabled so a stable release published
            // earlier the same day is not offered as a downgrade.
            if is_same_nightly_build(&current, &display_name)
                && let Some(ts) = &effective_timestamp
                && current_published_at
                    .as_deref()
                    .is_none_or(|existing| ts.as_str() > existing)
            {
                current_published_at = Some(ts.clone());
            }
            if !include_prereleases {
                continue;
            }
            let candidate = ReleaseInfo {
                tag_name: release.tag_name,
                version: None,
                name: display_name,
                html_url,
                prerelease: true,
                nightly: true,
                published_at: effective_timestamp,
                asset: select_platform_asset(
                    &release.assets,
                    std::env::consts::OS,
                    std::env::consts::ARCH,
                ),
            };
            let replace = match &latest_nightly {
                None => true,
                Some(existing) => is_newer_timestamp(
                    candidate.published_at.as_deref(),
                    existing.published_at.as_deref(),
                ),
            };
            if replace {
                latest_nightly = Some(candidate);
            }
            continue;
        }

        let Some(version) = ReleaseVersion::parse(&release.tag_name) else {
            continue;
        };
        if version == current && release.published_at.is_some() {
            current_published_at = release.published_at.clone();
        }
        let is_prerelease = release.prerelease || version.is_prerelease();
        if is_prerelease && !include_prereleases {
            continue;
        }
        let info = ReleaseInfo {
            tag_name: release.tag_name,
            version: Some(version.clone()),
            name: display_name,
            html_url,
            prerelease: is_prerelease,
            nightly: false,
            published_at: release.published_at,
            asset: select_platform_asset(
                &release.assets,
                std::env::consts::OS,
                std::env::consts::ARCH,
            ),
        };
        if latest_semver
            .as_ref()
            .is_none_or(|(best, _)| version > *best)
        {
            latest_semver = Some((version, info));
        }
    }

    let current_matches_nightly = latest_nightly
        .as_ref()
        .is_some_and(|nightly| is_same_nightly_build(&current, &nightly.name));
    if current_matches_nightly && current_published_at.is_none() {
        current_published_at = latest_nightly
            .as_ref()
            .and_then(|nightly| nightly.published_at.clone());
    }
    let current_nightly_start = nightly_build_start(&current);
    if current_published_at.is_none() {
        current_published_at = current_nightly_start.clone();
    }

    let newer_semver = latest_semver.and_then(|(version, info)| {
        if version <= current {
            return None;
        }
        // Nightly builds use `<cargo_core>-nightly.<date>.<sha>`, which SemVer
        // sorts below `<cargo_core>` even when built after that stable tag.
        // If we know the installed nightly's publish timestamp (or build date)
        // and the semver release predates it, don't offer a downgrade.
        if (current_matches_nightly || current_nightly_start.is_some())
            && let (Some(semver_ts), Some(current_ts)) = (
                info.published_at.as_deref(),
                current_published_at.as_deref(),
            )
            && semver_ts <= current_ts
        {
            return None;
        }
        Some(info)
    });

    let qualifying_nightly = latest_nightly.filter(|nightly| {
        if current_matches_nightly {
            return false;
        }
        // If we know when the currently installed release was published and the
        // rolling nightly predates it, don't downgrade to a stale nightly.
        if let (Some(nightly_ts), Some(current_ts)) = (
            nightly.published_at.as_deref(),
            current_published_at.as_deref(),
        ) && nightly_ts <= current_ts
        {
            return false;
        }
        true
    });

    let chosen = match (newer_semver, qualifying_nightly) {
        (Some(semver), Some(nightly)) => {
            if is_newer_timestamp(
                nightly.published_at.as_deref(),
                semver.published_at.as_deref(),
            ) {
                Some(nightly)
            } else {
                Some(semver)
            }
        }
        (Some(semver), None) => Some(semver),
        (None, Some(nightly)) => Some(nightly),
        (None, None) => None,
    };

    Ok(match chosen {
        Some(latest) => UpdateCheckState::UpdateAvailable { current, latest },
        None => UpdateCheckState::UpToDate { current },
    })
}

fn is_nightly_tag(tag_name: &str) -> bool {
    tag_name.trim().eq_ignore_ascii_case("nightly")
}

/// Compare two optional ISO-8601 UTC timestamps (`YYYY-MM-DDTHH:MM:SSZ`).
/// Returns `true` only when both timestamps are present and `candidate > other`.
fn is_newer_timestamp(candidate: Option<&str>, other: Option<&str>) -> bool {
    match (candidate, other) {
        (Some(a), Some(b)) => a > b,
        _ => false,
    }
}

fn latest_timestamp<'a>(a: Option<&'a str>, b: Option<&'a str>) -> Option<&'a str> {
    match (a, b) {
        (Some(x), Some(y)) => Some(if x >= y { x } else { y }),
        (Some(x), None) | (None, Some(x)) => Some(x),
        (None, None) => None,
    }
}

/// Parse the running app's version string.
///
/// Uses strict SemVer via [`ReleaseVersion::parse`], with a fallback for legacy
/// `<core>-nightly.<YYYYMMDD>.<sha>` strings built before the `g` prefix was
/// added (whose 7-character hex SHA can be all digits with a leading zero).
fn parse_current_version(raw: &str) -> Option<ReleaseVersion> {
    if let Some(version) = ReleaseVersion::parse(raw) {
        return Some(version);
    }
    let trimmed = raw.trim();
    let without_v = trimmed
        .strip_prefix('v')
        .or_else(|| trimmed.strip_prefix('V'))
        .unwrap_or(trimmed);
    let without_build = without_v
        .split_once('+')
        .map_or(without_v, |(head, _)| head);
    let (core, pre) = without_build.split_once('-')?;
    let mut parsed = ReleaseVersion::parse(core)?;
    if parsed.is_prerelease() {
        return None;
    }
    parse_nightly_prerelease(pre)?;
    parsed.prerelease = Some(pre.to_owned());
    Some(parsed)
}

/// Parse a nightly prerelease (`nightly.<YYYYMMDD>.<sha>` or
/// `nightly.<YYYYMMDD>.g<sha>`) into its `(date, hex_sha)` pair.
fn parse_nightly_prerelease(pre: &str) -> Option<(&str, &str)> {
    let mut parts = pre.split('.');
    if parts.next() != Some("nightly") {
        return None;
    }
    let date = parts.next()?;
    let raw_sha = parts.next()?;
    if parts.next().is_some() {
        return None;
    }
    if date.len() != 8 || !date.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let month: u8 = date[4..6].parse().ok()?;
    let day: u8 = date[6..8].parse().ok()?;
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let sha = raw_sha.strip_prefix('g').unwrap_or(raw_sha);
    if sha.len() < 7 || !sha.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    Some((date, sha))
}

/// Derive an ISO-8601 UTC start-of-day timestamp (`YYYY-MM-DDT00:00:00Z`) from
/// a nightly prerelease version (`<core>-nightly.<YYYYMMDD>.[g]<sha>`).
fn nightly_build_start(version: &ReleaseVersion) -> Option<String> {
    let (date, _) = parse_nightly_prerelease(version.prerelease.as_deref()?)?;
    Some(format!(
        "{}-{}-{}T00:00:00Z",
        &date[0..4],
        &date[4..6],
        &date[6..8]
    ))
}

/// Detect whether `current` (e.g. `0.2.0-nightly.20261225.ge447f3a` or
/// `0.2.0-nightly.20261225.e447f3a`) matches the rolling nightly release title
/// (`Nightly (20261225 · e447f3a)`).
fn is_same_nightly_build(current: &ReleaseVersion, release_name: &str) -> bool {
    let Some((date, sha)) = current
        .prerelease
        .as_deref()
        .and_then(parse_nightly_prerelease)
    else {
        return false;
    };
    release_name.contains(date) && release_name.contains(sha)
}

/// Parse a standard `shasum -a 256` / `sha256sum` manifest (e.g. `<hex>  <filename>`)
/// and return the lowercase 64-character hex digest for `expected_filename`.
pub fn parse_sha256_manifest(manifest: &str, expected_filename: &str) -> Option<String> {
    let target = expected_filename.trim();
    if target.is_empty() {
        return None;
    }
    for line in manifest.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let Some(hash) = parts.next() else {
            continue;
        };
        let Some(file) = parts.next() else {
            continue;
        };
        let normalized_file = file.trim_start_matches('*');
        if normalized_file == target
            && let Some(valid) = normalize_sha256_hex(hash)
        {
            return Some(valid);
        }
    }
    None
}

fn select_platform_asset(
    assets: &[GitHubReleaseAsset],
    os: &str,
    arch: &str,
) -> Option<ReleaseAsset> {
    let matched = assets
        .iter()
        .find(|asset| matches_platform_asset(&asset.name, os, arch))?;
    let download_url = validate_release_url(&matched.browser_download_url)?;
    let sha256 = matched
        .digest
        .as_deref()
        .and_then(|raw| raw.trim().strip_prefix("sha256:"))
        .and_then(normalize_sha256_hex);
    let sidecar_name = format!("{}.sha256", matched.name);
    let sha256_url = assets
        .iter()
        .find(|asset| asset.name == sidecar_name || asset.name == "SHA256SUMS")
        .and_then(|asset| validate_release_url(&asset.browser_download_url));

    Some(ReleaseAsset {
        name: matched.name.clone(),
        download_url,
        size_bytes: matched.size,
        sha256,
        sha256_url,
    })
}

fn matches_platform_asset(name: &str, os: &str, arch: &str) -> bool {
    match (os, arch) {
        ("macos", "aarch64") => name.starts_with("shoutkit-") && name.ends_with("-macos-arm64.zip"),
        ("linux", "x86_64") => name == "shoutkit-linux-x86_64.tar.gz",
        ("windows", "aarch64") => {
            name.starts_with("shoutkit-") && name.ends_with("-windows-arm64.zip")
        }
        ("windows", "x86_64") => {
            name.starts_with("shoutkit-") && name.ends_with("-windows-x64.zip")
        }
        _ => false,
    }
}

fn normalize_sha256_hex(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.len() == 64 && trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
        Some(trimmed.to_ascii_lowercase())
    } else {
        None
    }
}

/// Validate an HTTPS release URL (no control characters, whitespace,
/// backslashes, or embedded credentials; must have an explicit host).
pub fn validate_release_url(raw: &str) -> Option<String> {
    let sanitized = crate::core::directory::sanitize_http_url(raw)?;
    sanitized.starts_with("https://").then_some(sanitized)
}

fn has_leading_zero(part: &str) -> bool {
    part.len() > 1 && part.starts_with('0')
}

fn parse_ascii_u64(part: &str) -> Option<u64> {
    if part.is_empty() || has_leading_zero(part) || !part.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    part.parse::<u64>().ok()
}

fn is_valid_prerelease(pre: &str) -> bool {
    !pre.is_empty()
        && pre.split('.').all(|ident| {
            !ident.is_empty()
                && ident
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
                && !(has_leading_zero(ident) && ident.bytes().all(|b| b.is_ascii_digit()))
        })
}

fn compare_prerelease(a: &str, b: &str) -> Ordering {
    let mut left = a.split('.');
    let mut right = b.split('.');
    loop {
        match (left.next(), right.next()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(l), Some(r)) => {
                let ord = compare_prerelease_ident(l, r);
                if ord != Ordering::Equal {
                    return ord;
                }
            }
        }
    }
}

fn compare_prerelease_ident(left: &str, right: &str) -> Ordering {
    let left_num = left.bytes().all(|b| b.is_ascii_digit());
    let right_num = right.bytes().all(|b| b.is_ascii_digit());
    match (left_num, right_num) {
        (true, true) => match (left.parse::<u64>(), right.parse::<u64>()) {
            (Ok(l), Ok(r)) => l.cmp(&r),
            _ => left.len().cmp(&right.len()).then_with(|| left.cmp(right)),
        },
        // SemVer 2.0.0 §11.4.4: numeric identifiers have lower precedence than non-numeric.
        (true, false) => Ordering::Less,
        (false, true) => Ordering::Greater,
        (false, false) => left.cmp(right),
    }
}

#[cfg(test)]
mod tests {
    use super::{RELEASES_API_URL, ReleaseVersion, UpdateCheckState, evaluate_releases_json};

    #[test]
    fn releases_api_url_points_to_repository() {
        assert!(RELEASES_API_URL.starts_with("https://api.github.com/repos/"));
        assert!(RELEASES_API_URL.ends_with("/releases"));
    }

    #[test]
    fn version_parser_accepts_semver_and_rejects_non_semver() {
        let v = ReleaseVersion::parse("v0.2.0").unwrap();
        assert_eq!(
            (v.major, v.minor, v.patch, v.prerelease.as_deref()),
            (0, 2, 0, None)
        );
        assert_eq!(v.to_string(), "0.2.0");

        let pre = ReleaseVersion::parse("V1.3.4-alpha.2+build.9").unwrap();
        assert_eq!(pre.to_string(), "1.3.4-alpha.2");
        assert!(pre.is_prerelease());

        for invalid in [
            "",
            "nightly",
            "latest",
            "v1.2",
            "v1.2.3.4",
            "v1.2.3-",
            "v1.2.3-alpha..1",
            "v1.2.3-alpha_1",
            "v+1.2.3",
        ] {
            assert!(
                ReleaseVersion::parse(invalid).is_none(),
                "expected None for {invalid:?}"
            );
        }
    }

    #[test]
    fn version_parser_rejects_leading_zeroes_in_numeric_identifiers() {
        for invalid in ["01.2.3", "1.02.3", "1.2.03", "1.2.3-01", "1.2.3-rc.01"] {
            assert!(
                ReleaseVersion::parse(invalid).is_none(),
                "accepted {invalid}"
            );
        }
        assert!(ReleaseVersion::parse("0.0.0-0.01rc+001").is_some());
    }

    #[test]
    fn version_ordering_follows_semver_precedence() {
        let alpha1 = ReleaseVersion::parse("0.3.0-alpha.1").unwrap();
        let alpha2 = ReleaseVersion::parse("0.3.0-alpha.2").unwrap();
        let alpha10 = ReleaseVersion::parse("0.3.0-alpha.10").unwrap();
        let beta = ReleaseVersion::parse("0.3.0-beta").unwrap();
        let stable = ReleaseVersion::parse("0.3.0").unwrap();
        let next = ReleaseVersion::parse("0.3.1-alpha.1").unwrap();

        assert!(alpha1 < alpha2);
        assert!(alpha2 < alpha10);
        assert!(alpha10 < beta);
        assert!(beta < stable);
        assert!(stable < next);

        // Numeric prerelease identifier < non-numeric identifier.
        let num = ReleaseVersion::parse("1.0.0-1").unwrap();
        let alpha = ReleaseVersion::parse("1.0.0-alpha").unwrap();
        assert!(num < alpha);
    }

    #[test]
    fn evaluate_releases_skips_drafts_non_semver_and_optional_prereleases() {
        let json = r#"[
            {"tag_name": "nightly", "name": "Nightly", "html_url": "https://example.test/nightly", "prerelease": true},
            {"tag_name": "v9.0.0", "name": "Draft", "html_url": "https://example.test/draft", "draft": true},
            {"tag_name": "v0.3.0-alpha.1", "name": "ShoutKit 0.3.0 Alpha 1", "html_url": "https://example.test/alpha1", "prerelease": true, "published_at": "2026-12-01T00:00:00Z"},
            {"tag_name": "v0.2.0", "name": "ShoutKit 0.2.0", "html_url": "https://example.test/0.2.0", "prerelease": false}
        ]"#;

        let stable_check = evaluate_releases_json(json, "0.2.0", false).unwrap();
        assert_eq!(
            stable_check,
            UpdateCheckState::UpToDate {
                current: ReleaseVersion::parse("0.2.0").unwrap(),
            }
        );

        let pre_check = evaluate_releases_json(json, "0.2.0", true).unwrap();
        match pre_check {
            UpdateCheckState::UpdateAvailable { current, latest } => {
                assert_eq!(current, ReleaseVersion::parse("0.2.0").unwrap());
                assert_eq!(latest.tag_name, "v0.3.0-alpha.1");
                assert_eq!(latest.name, "ShoutKit 0.3.0 Alpha 1");
                assert!(latest.prerelease);
            }
            other => panic!("expected UpdateAvailable, got {other:?}"),
        }
    }

    #[test]
    fn evaluate_releases_picks_highest_stable_and_treats_suffix_as_prerelease() {
        let json = r#"[
            {"tag_name": "v0.2.5", "name": "", "html_url": "https://example.test/0.2.5"},
            {"tag_name": "v0.4.0-rc.1", "name": "RC 1", "html_url": "https://example.test/rc1"},
            {"tag_name": "v0.2.1", "name": "0.2.1", "html_url": "https://example.test/0.2.1"}
        ]"#;

        let result = evaluate_releases_json(json, "0.2.0", false).unwrap();
        match result {
            UpdateCheckState::UpdateAvailable { latest, .. } => {
                assert_eq!(latest.tag_name, "v0.2.5");
                // Blank name falls back to tag_name.
                assert_eq!(latest.name, "v0.2.5");
                assert!(!latest.prerelease);
            }
            other => panic!("expected UpdateAvailable, got {other:?}"),
        }
    }

    #[test]
    fn evaluate_releases_reports_errors_for_invalid_inputs() {
        assert!(evaluate_releases_json("[]", "nightly", false).is_err());
        assert!(evaluate_releases_json("{not json", "0.2.0", false).is_err());
    }

    #[test]
    fn evaluate_releases_skips_non_https_and_malformed_urls() {
        let json = r#"[
            {"tag_name": "v9.9.0", "name": "JS", "html_url": "javascript:alert(1)"},
            {"tag_name": "v9.8.0", "name": "HTTP", "html_url": "http://example.test/9.8.0"},
            {"tag_name": "v9.7.0", "name": "File", "html_url": "file:///tmp/release"},
            {"tag_name": "v9.6.0", "name": "UserInfo", "html_url": "https://user:pass@example.test/9.6.0"},
            {"tag_name": "v9.5.0", "name": "NoHost", "html_url": "https:///no-host"},
            {"tag_name": "v0.3.0", "name": "Valid", "html_url": " https://example.test/0.3.0 "}
        ]"#;

        let result = evaluate_releases_json(json, "0.2.0", false).unwrap();
        match result {
            UpdateCheckState::UpdateAvailable { latest, .. } => {
                assert_eq!(latest.tag_name, "v0.3.0");
                assert_eq!(latest.html_url, "https://example.test/0.3.0");
            }
            other => panic!("expected UpdateAvailable for v0.3.0, got {other:?}"),
        }

        let only_bad = r#"[
            {"tag_name": "v1.0.0", "html_url": "http://example.test/1.0.0"},
            {"tag_name": "v1.1.0", "html_url": "javascript:void(0)"}
        ]"#;
        assert_eq!(
            evaluate_releases_json(only_bad, "0.2.0", false).unwrap(),
            UpdateCheckState::UpToDate {
                current: ReleaseVersion::parse("0.2.0").unwrap(),
            }
        );
    }

    #[test]
    fn evaluate_releases_offers_rolling_nightly_only_when_opted_in() {
        let json = r#"[
            {"tag_name": "nightly", "name": "Nightly (20261225 · e447f3a)", "html_url": "https://github.com/KevinTCoughlin/radio-slate/releases/tag/nightly", "prerelease": true, "published_at": "2026-12-25T06:17:00Z"},
            {"tag_name": "v0.2.0", "name": "ShoutKit 0.2.0", "html_url": "https://github.com/KevinTCoughlin/radio-slate/releases/tag/v0.2.0", "prerelease": false, "published_at": "2026-12-22T12:00:00Z"}
        ]"#;

        // Opt-in disabled: rolling nightly is ignored.
        assert_eq!(
            evaluate_releases_json(json, "0.2.0", false).unwrap(),
            UpdateCheckState::UpToDate {
                current: ReleaseVersion::parse("0.2.0").unwrap(),
            }
        );

        // Opt-in enabled: rolling nightly preview is offered.
        match evaluate_releases_json(json, "0.2.0", true).unwrap() {
            UpdateCheckState::UpdateAvailable { current, latest } => {
                assert_eq!(current, ReleaseVersion::parse("0.2.0").unwrap());
                assert_eq!(latest.tag_name, "nightly");
                assert_eq!(latest.version, None);
                assert_eq!(latest.name, "Nightly (20261225 · e447f3a)");
                assert!(latest.prerelease);
                assert!(latest.nightly);
            }
            other => panic!("expected nightly UpdateAvailable, got {other:?}"),
        }
    }

    #[test]
    fn evaluate_releases_handles_same_nightly_stale_nightly_and_newer_semver() {
        let json = r#"[
            {"tag_name": "nightly", "name": "Nightly (20261225 · e447f3a)", "html_url": "https://example.test/nightly", "prerelease": true, "published_at": "2026-12-25T06:17:00Z"},
            {"tag_name": "v0.2.0", "name": "ShoutKit 0.2.0", "html_url": "https://example.test/0.2.0", "prerelease": false, "published_at": "2026-12-22T12:00:00Z"}
        ]"#;

        // Already running this exact nightly build: up to date.
        assert_eq!(
            evaluate_releases_json(json, "0.2.0-nightly.20261225.e447f3a", true).unwrap(),
            UpdateCheckState::UpToDate {
                current: ReleaseVersion::parse("0.2.0-nightly.20261225.e447f3a").unwrap(),
            }
        );

        // Running an older nightly build: newer nightly is offered.
        match evaluate_releases_json(json, "0.2.0-nightly.20261224.1111111", true).unwrap() {
            UpdateCheckState::UpdateAvailable { latest, .. } => {
                assert_eq!(latest.tag_name, "nightly");
                assert!(latest.nightly);
            }
            other => panic!("expected newer nightly UpdateAvailable, got {other:?}"),
        }

        // Stale nightly older than installed stable release is not offered.
        let stale_json = r#"[
            {"tag_name": "nightly", "name": "Nightly (20261220 · 1111111)", "html_url": "https://example.test/nightly", "prerelease": true, "published_at": "2026-12-20T06:17:00Z"},
            {"tag_name": "v0.2.0", "name": "ShoutKit 0.2.0", "html_url": "https://example.test/0.2.0", "prerelease": false, "published_at": "2026-12-22T12:00:00Z"}
        ]"#;
        assert_eq!(
            evaluate_releases_json(stale_json, "0.2.0", true).unwrap(),
            UpdateCheckState::UpToDate {
                current: ReleaseVersion::parse("0.2.0").unwrap(),
            }
        );

        // Newer nightly published after an older alpha wins when opted in.
        let nightly_after_alpha = r#"[
            {"tag_name": "nightly", "name": "Nightly (20261225 · e447f3a)", "html_url": "https://example.test/nightly", "prerelease": true, "published_at": "2026-12-25T06:17:00Z"},
            {"tag_name": "v0.3.0-alpha.1", "name": "Alpha 1", "html_url": "https://example.test/alpha1", "prerelease": true, "published_at": "2026-12-01T00:00:00Z"}
        ]"#;
        match evaluate_releases_json(nightly_after_alpha, "0.2.0", true).unwrap() {
            UpdateCheckState::UpdateAvailable { latest, .. } => {
                assert_eq!(latest.tag_name, "nightly");
                assert!(latest.nightly);
            }
            other => panic!("expected nightly UpdateAvailable, got {other:?}"),
        }

        // Rolling nightly edited in place keeps its original `published_at`
        // while advancing `updated_at`; `updated_at` determines freshness.
        let edited_nightly = r#"[
            {"tag_name": "nightly", "name": "Nightly (20261227 · 8f22c84)", "html_url": "https://example.test/nightly", "prerelease": true, "published_at": "2026-12-23T06:42:17Z", "updated_at": "2026-12-27T06:48:49Z"},
            {"tag_name": "v0.3.0", "name": "v0.3.0", "html_url": "https://example.test/0.3.0", "prerelease": false, "published_at": "2026-12-26T00:00:00Z"}
        ]"#;
        match evaluate_releases_json(edited_nightly, "0.3.0", true).unwrap() {
            UpdateCheckState::UpdateAvailable { latest, .. } => {
                assert_eq!(latest.tag_name, "nightly");
                assert!(latest.nightly);
                assert_eq!(latest.published_at.as_deref(), Some("2026-12-27T06:48:49Z"));
            }
            other => panic!("expected updated nightly UpdateAvailable, got {other:?}"),
        }
    }

    #[test]
    fn select_platform_asset_tells_windows_architectures_apart() {
        use super::{GitHubReleaseAsset, select_platform_asset};

        let assets = ["arm64", "x64"].map(|arch| {
            let name = format!("shoutkit-v0.3.0-windows-{arch}.zip");
            GitHubReleaseAsset {
                browser_download_url: format!("https://example.test/{name}"),
                name,
                size: 1,
                digest: None,
            }
        });
        for (arch, expected) in [
            ("aarch64", "shoutkit-v0.3.0-windows-arm64.zip"),
            ("x86_64", "shoutkit-v0.3.0-windows-x64.zip"),
        ] {
            let asset = select_platform_asset(&assets, "windows", arch).unwrap();
            assert_eq!(asset.name, expected);
        }
    }

    #[test]
    fn select_platform_asset_extracts_digest_and_sidecar_url() {
        use super::{GitHubReleaseAsset, parse_sha256_manifest, select_platform_asset};

        let digest = "a".repeat(64);
        let assets = vec![
            GitHubReleaseAsset {
                name: "shoutkit-v0.2.0-nightly.20261225.8f22c84-macos-arm64.zip".to_owned(),
                browser_download_url: "https://github.com/KevinTCoughlin/radio-slate/releases/download/nightly/shoutkit-v0.2.0-nightly.20261225.8f22c84-macos-arm64.zip".to_owned(),
                size: 12_345_678,
                digest: Some(format!("sha256:{}", digest.to_uppercase())),
            },
            GitHubReleaseAsset {
                name: "shoutkit-v0.2.0-nightly.20261225.8f22c84-macos-arm64.zip.sha256".to_owned(),
                browser_download_url: "https://github.com/KevinTCoughlin/radio-slate/releases/download/nightly/shoutkit-v0.2.0-nightly.20261225.8f22c84-macos-arm64.zip.sha256".to_owned(),
                size: 120,
                digest: None,
            },
            GitHubReleaseAsset {
                name: "shoutkit-linux-x86_64.tar.gz".to_owned(),
                browser_download_url: "https://github.com/KevinTCoughlin/radio-slate/releases/download/nightly/shoutkit-linux-x86_64.tar.gz".to_owned(),
                size: 9_876_543,
                digest: None,
            },
            GitHubReleaseAsset {
                name: "SHA256SUMS".to_owned(),
                browser_download_url: "https://github.com/KevinTCoughlin/radio-slate/releases/download/nightly/SHA256SUMS".to_owned(),
                size: 512,
                digest: None,
            },
        ];

        let mac = select_platform_asset(&assets, "macos", "aarch64").unwrap();
        assert_eq!(mac.sha256.as_deref(), Some(digest.as_str()));
        assert!(mac.sha256_url.as_deref().unwrap().ends_with(".sha256"));
        assert_eq!(mac.size_bytes, 12_345_678);

        let linux = select_platform_asset(&assets, "linux", "x86_64").unwrap();
        assert_eq!(linux.name, "shoutkit-linux-x86_64.tar.gz");
        assert!(linux.sha256.is_none());
        assert!(
            linux
                .sha256_url
                .as_deref()
                .unwrap()
                .ends_with("/SHA256SUMS")
        );

        assert!(select_platform_asset(&assets, "freebsd", "x86_64").is_none());

        let manifest = format!(
            "{}  other.tar.gz\n{} *shoutkit-linux-x86_64.tar.gz\n",
            "b".repeat(64),
            digest.to_uppercase()
        );
        assert_eq!(
            parse_sha256_manifest(&manifest, "shoutkit-linux-x86_64.tar.gz").as_deref(),
            Some(digest.as_str())
        );
        assert!(parse_sha256_manifest(&manifest, "missing.tar.gz").is_none());
    }

    #[test]
    fn evaluate_releases_rejects_control_chars_whitespace_and_backslashes_in_url() {
        let bad_urls = [
            "https://\n/no-host",
            "https://example.test/release\n/injected",
            "https://example.test/release\r\n--flag",
            "https://example.test/release\t/tab",
            "https://example.test/release\0evil",
            "https://example.test/release with spaces",
            r"https://example.test\@evil.test/v9.3.0",
            "https://@example.test/v9.2.0",
        ];

        for bad_url in bad_urls {
            let json = serde_json::json!([
                {"tag_name": "v9.9.0", "html_url": bad_url}
            ])
            .to_string();
            assert_eq!(
                evaluate_releases_json(&json, "0.2.0", false).unwrap(),
                UpdateCheckState::UpToDate {
                    current: ReleaseVersion::parse("0.2.0").unwrap(),
                },
                "expected malformed release URL to be rejected: {bad_url:?}"
            );
        }

        let mixed = serde_json::json!([
            {"tag_name": "v9.9.0", "html_url": "https://\n/no-host"},
            {"tag_name": "v9.8.0", "html_url": "https://example.test/release\0evil"},
            {"tag_name": "v0.3.0", "html_url": "https://github.com/KevinTCoughlin/radio-slate/releases/tag/v0.3.0"}
        ])
        .to_string();
        match evaluate_releases_json(&mixed, "0.2.0", false).unwrap() {
            UpdateCheckState::UpdateAvailable { latest, .. } => {
                assert_eq!(latest.tag_name, "v0.3.0");
                assert_eq!(
                    latest.html_url,
                    "https://github.com/KevinTCoughlin/radio-slate/releases/tag/v0.3.0"
                );
            }
            other => panic!("expected UpdateAvailable for v0.3.0, got {other:?}"),
        }
    }

    #[test]
    fn evaluate_releases_does_not_downgrade_nightly_to_older_stable_or_stale_nightly() {
        let json = r#"[
            {"tag_name": "nightly", "name": "Nightly (20261225 · e447f3a)", "html_url": "https://example.test/nightly", "prerelease": true, "published_at": "2026-12-25T06:17:00Z"},
            {"tag_name": "v0.2.0", "name": "ShoutKit 0.2.0", "html_url": "https://example.test/0.2.0", "prerelease": false, "published_at": "2026-12-22T12:00:00Z"}
        ]"#;

        // Running a nightly built after v0.2.0 with prereleases disabled must
        // not offer the older v0.2.0 stable release as an upgrade.
        assert_eq!(
            evaluate_releases_json(json, "0.2.0-nightly.20261226.abcdef1", false).unwrap(),
            UpdateCheckState::UpToDate {
                current: ReleaseVersion::parse("0.2.0-nightly.20261226.abcdef1").unwrap(),
            }
        );

        // Running a newer nightly (2026-12-26) with prereleases enabled must
        // not downgrade to an older day's nightly (2026-12-25) or v0.2.0.
        assert_eq!(
            evaluate_releases_json(json, "0.2.0-nightly.20261226.abcdef1", true).unwrap(),
            UpdateCheckState::UpToDate {
                current: ReleaseVersion::parse("0.2.0-nightly.20261226.abcdef1").unwrap(),
            }
        );

        // A genuinely newer stable release published after the nightly is
        // still offered even with prereleases disabled.
        let newer_stable = r#"[
            {"tag_name": "v0.3.0", "name": "ShoutKit 0.3.0", "html_url": "https://example.test/0.3.0", "prerelease": false, "published_at": "2026-12-28T12:00:00Z"},
            {"tag_name": "v0.2.0", "name": "ShoutKit 0.2.0", "html_url": "https://example.test/0.2.0", "prerelease": false, "published_at": "2026-12-22T12:00:00Z"}
        ]"#;
        match evaluate_releases_json(newer_stable, "0.2.0-nightly.20261226.abcdef1", false).unwrap()
        {
            UpdateCheckState::UpdateAvailable { latest, .. } => {
                assert_eq!(latest.tag_name, "v0.3.0");
            }
            other => panic!("expected v0.3.0 UpdateAvailable, got {other:?}"),
        }

        // A same-day newer nightly build (different commit) is still offered
        // because its publish timestamp is after 00:00:00Z on that date.
        match evaluate_releases_json(json, "0.2.0-nightly.20261225.1111111", true).unwrap() {
            UpdateCheckState::UpdateAvailable { latest, .. } => {
                assert_eq!(latest.tag_name, "nightly");
                assert!(latest.nightly);
            }
            other => panic!("expected same-day newer nightly UpdateAvailable, got {other:?}"),
        }
    }

    #[test]
    fn evaluate_releases_handles_nightly_leading_zero_and_g_prefixed_shas() {
        let json = r#"[
            {"tag_name": "nightly", "name": "Nightly (20261226 · 0123456)", "html_url": "https://example.test/nightly", "prerelease": true, "published_at": "2026-12-26T06:17:00Z"},
            {"tag_name": "v0.3.0", "name": "ShoutKit 0.3.0", "html_url": "https://example.test/0.3.0", "prerelease": false, "published_at": "2026-12-25T12:00:00Z"}
        ]"#;

        // Strict SemVer parsing still rejects leading-zero numeric identifiers,
        // while update checks still accept legacy unprefixed nightly versions
        // whose 7-char short SHA is all digits with a leading zero.
        assert!(ReleaseVersion::parse("0.3.0-nightly.20261226.0123456").is_none());
        assert!(evaluate_releases_json(json, "1.2.3-rc.01", false).is_err());
        assert!(evaluate_releases_json(json, "0.3.0-nightly.20261226.01", false).is_err());

        let legacy_same =
            evaluate_releases_json(json, "0.3.0-nightly.20261226.0123456", true).unwrap();
        assert!(
            matches!(legacy_same, UpdateCheckState::UpToDate { .. }),
            "expected UpToDate for same leading-zero nightly, got {legacy_same:?}"
        );
        let legacy_stable_only =
            evaluate_releases_json(json, "0.3.0-nightly.20261226.0123456", false).unwrap();
        assert!(
            matches!(legacy_stable_only, UpdateCheckState::UpToDate { .. }),
            "expected UpToDate for leading-zero nightly with prereleases disabled, got {legacy_stable_only:?}"
        );

        // SemVer-safe `g<sha>` nightly versions must also match the published
        // `Nightly (YYYYMMDD · <sha>)` title without re-offering themselves.
        let prefixed_same =
            evaluate_releases_json(json, "0.3.0-nightly.20261226.g0123456", true).unwrap();
        assert_eq!(
            prefixed_same,
            UpdateCheckState::UpToDate {
                current: ReleaseVersion::parse("0.3.0-nightly.20261226.g0123456").unwrap(),
            }
        );

        // Older leading-zero or g-prefixed nightly still receives the newer nightly.
        for older in [
            "0.3.0-nightly.20261225.0012345",
            "0.3.0-nightly.20261225.g0012345",
        ] {
            match evaluate_releases_json(json, older, true).unwrap() {
                UpdateCheckState::UpdateAvailable { latest, .. } => {
                    assert_eq!(latest.tag_name, "nightly");
                    assert!(latest.nightly);
                }
                other => panic!("expected nightly UpdateAvailable for {older}, got {other:?}"),
            }
        }
    }

    #[test]
    fn evaluate_releases_does_not_downgrade_same_day_nightly_when_prereleases_disabled() {
        let json = r#"[
            {"tag_name": "nightly", "name": "Nightly (20261226 · e447f3a)", "html_url": "https://example.test/nightly", "prerelease": true, "published_at": "2026-12-23T06:42:17Z", "updated_at": "2026-12-26T06:48:49Z"},
            {"tag_name": "v0.3.0", "name": "ShoutKit 0.3.0", "html_url": "https://example.test/0.3.0", "prerelease": false, "published_at": "2026-12-26T02:00:00Z"}
        ]"#;

        // Running the nightly built at 06:48Z on 2026-12-26 with pre-releases
        // turned off must not downgrade to v0.3.0 published earlier that day.
        assert_eq!(
            evaluate_releases_json(json, "0.3.0-nightly.20261226.e447f3a", false).unwrap(),
            UpdateCheckState::UpToDate {
                current: ReleaseVersion::parse("0.3.0-nightly.20261226.e447f3a").unwrap(),
            }
        );

        // A stable release published later the same day (after 06:48Z) is still offered.
        let newer_same_day = r#"[
            {"tag_name": "nightly", "name": "Nightly (20261226 · e447f3a)", "html_url": "https://example.test/nightly", "prerelease": true, "published_at": "2026-12-23T06:42:17Z", "updated_at": "2026-12-26T06:48:49Z"},
            {"tag_name": "v0.3.0", "name": "ShoutKit 0.3.0", "html_url": "https://example.test/0.3.0", "prerelease": false, "published_at": "2026-12-26T12:00:00Z"}
        ]"#;
        match evaluate_releases_json(newer_same_day, "0.3.0-nightly.20261226.e447f3a", false)
            .unwrap()
        {
            UpdateCheckState::UpdateAvailable { latest, .. } => {
                assert_eq!(latest.tag_name, "v0.3.0");
            }
            other => panic!("expected v0.3.0 UpdateAvailable, got {other:?}"),
        }
    }
}
