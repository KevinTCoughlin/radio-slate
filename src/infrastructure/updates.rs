//! Lightweight GitHub Releases version parsing and update checking logic.

use std::{cmp::Ordering, fmt};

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

/// Metadata for a single qualifying GitHub Release.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseInfo {
    pub tag_name: String,
    pub version: ReleaseVersion,
    pub name: String,
    pub html_url: String,
    pub prerelease: bool,
    pub published_at: Option<String>,
}

/// UI-facing state of an update check.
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
    Failed {
        message: String,
    },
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
}

/// Parse a GitHub Releases API JSON array and determine whether a newer
/// qualifying release exists relative to `current_version`.
///
/// Draft releases, non-semver tags (such as `nightly`), and releases with
/// invalid or non-HTTPS `html_url` values are skipped.
/// Prereleases (marked either by GitHub's `prerelease` flag or by a semver
/// prerelease suffix) are ignored unless `include_prereleases` is `true`.
pub fn evaluate_releases_json(
    raw_json: &str,
    current_version: &str,
    include_prereleases: bool,
) -> Result<UpdateCheckState, String> {
    let current = ReleaseVersion::parse(current_version)
        .ok_or_else(|| format!("Invalid current version: {current_version}"))?;
    let releases: Vec<GitHubRelease> = serde_json::from_str(raw_json)
        .map_err(|err| format!("Failed to parse releases response: {err}"))?;

    let latest = releases
        .into_iter()
        .filter(|release| !release.draft)
        .filter_map(|release| {
            let version = ReleaseVersion::parse(&release.tag_name)?;
            let html_url = validate_release_url(&release.html_url)?;
            let is_prerelease = release.prerelease || version.is_prerelease();
            if is_prerelease && !include_prereleases {
                return None;
            }
            let display_name = release
                .name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map_or_else(|| release.tag_name.clone(), str::to_owned);
            Some(ReleaseInfo {
                tag_name: release.tag_name,
                version,
                name: display_name,
                html_url,
                prerelease: is_prerelease,
                published_at: release.published_at,
            })
        })
        .max_by(|a, b| a.version.cmp(&b.version));

    Ok(match latest {
        Some(latest) if latest.version > current => {
            UpdateCheckState::UpdateAvailable { current, latest }
        }
        _ => UpdateCheckState::UpToDate { current },
    })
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
}
