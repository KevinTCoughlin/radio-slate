//! Shared bounded `curl` subprocess adapter for desktop directory & artwork fetches.
//!
//! Owns the child process and its pipe-reader thread, enforces strict timeouts,
//! protocol restrictions, redirect limits, and maximum response byte caps, and
//! guarantees kill + reap on cancel or drop.

use std::{
    io::Read,
    process::{Child, Command, Stdio},
    sync::mpsc::{self, Receiver, TryRecvError},
};

use anyhow::{Result, ensure};
use radio_slate::infrastructure::process::curl_command;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct FetchPolicy {
    pub max_bytes: usize,
    pub timeout_secs: u64,
    pub allow_http: bool,
    pub follow_redirects: bool,
    pub accept: Option<&'static str>,
}

impl FetchPolicy {
    pub(crate) const JSON_HTTPS: Self = Self {
        max_bytes: 1024 * 1024,
        timeout_secs: 8,
        allow_http: false,
        follow_redirects: false,
        accept: None,
    };

    pub(crate) const ITUNES_HTTPS: Self = Self {
        max_bytes: 256 * 1024,
        timeout_secs: 8,
        allow_http: false,
        follow_redirects: false,
        accept: None,
    };

    pub(crate) const IMAGE: Self = Self {
        max_bytes: 2 * 1024 * 1024,
        timeout_secs: 8,
        allow_http: true,
        follow_redirects: true,
        accept: None,
    };

    pub(crate) const GITHUB_RELEASES_API: Self = Self {
        max_bytes: 512 * 1024,
        timeout_secs: 10,
        allow_http: false,
        follow_redirects: false,
        accept: Some("application/vnd.github+json"),
    };
}

/// Own the `curl` process, not just the async task waiting for its output.
pub(crate) struct BoundedFetch {
    child: Child,
    output: Receiver<Result<Vec<u8>>>,
    bytes: Option<Vec<u8>>,
}

impl BoundedFetch {
    pub(crate) fn start(url: &str, policy: FetchPolicy) -> Result<Self> {
        let command = Self::command(url, policy)?;
        Self::spawn(command, policy.max_bytes)
    }

    pub(crate) fn command(url: &str, policy: FetchPolicy) -> Result<Command> {
        let mut command = curl_command()?;
        command.args(["--disable", "--silent", "--fail", "--globoff"]);
        let proto = if policy.allow_http {
            "=https,http"
        } else {
            "=https"
        };
        if policy.follow_redirects {
            command.args(["--location", "--max-redirs", "5", "--proto-redir", proto]);
        }
        command.args(["--proto", proto, "--max-time"]);
        command.arg(policy.timeout_secs.to_string());
        command.arg("--max-filesize");
        command.arg(policy.max_bytes.to_string());
        if let Some(accept) = policy.accept {
            command.args(["--header", &format!("Accept: {accept}")]);
        }
        command.args([
            "--user-agent",
            concat!("ShoutKitDesktop/", env!("CARGO_PKG_VERSION")),
        ]);
        command.args(["--url", url]);
        Ok(command)
    }

    fn spawn(mut command: Command, max_bytes: usize) -> Result<Self> {
        let (stdout, writer) = std::io::pipe()?;
        let output = read_bounded(stdout, max_bytes)?;
        let child = command
            .stdin(Stdio::null())
            .stdout(writer)
            .stderr(Stdio::null())
            .spawn()?;
        Ok(Self {
            child,
            output,
            bytes: None,
        })
    }

    pub(crate) fn poll(&mut self) -> Result<Option<Vec<u8>>> {
        if self.bytes.is_none() {
            match self.output.try_recv() {
                Ok(result) => self.bytes = Some(result?),
                Err(TryRecvError::Empty) => return Ok(None),
                Err(TryRecvError::Disconnected) => anyhow::bail!("fetch reader stopped"),
            }
        }
        let Some(status) = self.child.try_wait()? else {
            return Ok(None);
        };
        if !status.success() {
            tracing::warn!(exit_code = ?status.code(), "bounded HTTP fetch failed");
            anyhow::bail!(
                "HTTP fetch failed (curl exit {})",
                status
                    .code()
                    .map_or_else(|| "signal".to_owned(), |c| c.to_string())
            );
        }
        Ok(self.bytes.take())
    }
}

impl Drop for BoundedFetch {
    fn drop(&mut self) {
        // Child::drop neither terminates nor reaps the process.
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Blocking pipe reads stay off the UI thread, and killing curl closes its
/// writer. Read one extra byte to detect overflow without buffering the rest.
pub(crate) fn read_bounded(
    stdout: impl Read + Send + 'static,
    max_bytes: usize,
) -> std::io::Result<Receiver<Result<Vec<u8>>>> {
    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new()
        .name("curl-bounded-output".into())
        .spawn(move || {
            let result = (|| {
                let mut bytes = Vec::with_capacity(max_bytes.min(8192));
                let cap = u64::try_from(max_bytes)
                    .unwrap_or(u64::MAX)
                    .saturating_add(1);
                stdout.take(cap).read_to_end(&mut bytes)?;
                ensure!(bytes.len() <= max_bytes, "response exceeded byte cap");
                Ok(bytes)
            })();
            let _ = tx.send(result);
        })?;
    Ok(rx)
}

#[cfg(test)]
mod tests {
    use std::io::Read;

    use super::*;

    #[test]
    fn github_releases_policy_is_https_bounded_with_accept_header() {
        let policy = FetchPolicy::GITHUB_RELEASES_API;
        assert!(!policy.allow_http);
        assert!(!policy.follow_redirects);
        assert!(policy.max_bytes <= 1024 * 1024);
        assert!(policy.timeout_secs <= 15);
        assert_eq!(policy.accept, Some("application/vnd.github+json"));
    }

    #[test]
    fn reader_rejects_oversized_output() -> Result<()> {
        let input = std::io::repeat(b'a').take((FetchPolicy::JSON_HTTPS.max_bytes + 1) as u64);
        assert!(
            read_bounded(input, FetchPolicy::JSON_HTTPS.max_bytes)?
                .recv_timeout(std::time::Duration::from_secs(5))?
                .is_err()
        );
        Ok(())
    }

    #[test]
    fn curl_command_restricts_redirect_protocols_and_passes_explicit_url_flag() -> Result<()> {
        let cmd = BoundedFetch::command("--output=/tmp/x", FetchPolicy::IMAGE)?;
        let args: Vec<_> = cmd
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        assert!(
            args.windows(2)
                .any(|pair| pair == ["--proto-redir", "=https,http"]),
            "redirect fetches must restrict redirect protocols: {args:?}"
        );
        assert!(
            args.windows(2)
                .any(|pair| pair == ["--url", "--output=/tmp/x"]),
            "URL must follow --url so leading dashes cannot be parsed as curl flags: {args:?}"
        );
        Ok(())
    }
}
