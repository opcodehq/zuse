//! Zuse on the other computer, driven over SSH: install it when it is missing, start it when it
//! is stopped, and get a pairing code from it. [`connect`] runs those steps in order and reports
//! each one, so the app only shows progress. The checks match the phone's
//! (`apps/ios/Sources/ZuseCore/RemoteSSH.swift`), so both clients say the same thing.
use std::time::Duration;

use zuse_remote::PairedTarget;

use crate::command::{RemoteOutput, Ssh, SshError};
use crate::target::SshTarget;

/// Non-interactive SSH shells skip profiles, so add the usual install locations. The copy
/// [`install`] keeps comes first, so a Zuse installed because the other one was too old wins.
const PATH_PREFIX: &str = r#"PATH="$HOME/.zuse/remote/current/bin:$HOME/.local/bin:$HOME/.zuse/bin:$HOME/.zuse/cli/bin:$HOME/bin:/usr/local/bin:/opt/homebrew/bin:/Applications/Zuse.app/Contents/MacOS:$PATH"; export PATH"#;
const PROBE_TIMEOUT: Duration = Duration::from_secs(30);
const PAIR_TIMEOUT: Duration = Duration::from_secs(45);
const START_TIMEOUT: Duration = Duration::from_secs(60);
/// A cold install downloads the CLI package over the other computer's network.
const INSTALL_TIMEOUT: Duration = Duration::from_secs(600);
const INSTALL_SCRIPT: &str = include_str!("install.sh");
/// Where releases are downloaded from: `<base>/v<version>/<file>`.
pub const RELEASES: &str = "https://github.com/opcodehq/zuse/releases/download";
/// A freshly started `zuse serve` takes a few seconds before it answers `zuse pair`.
const PAIR_ATTEMPTS_AFTER_START: u32 = 15;
const PAIR_RETRY_DELAY: Duration = Duration::from_secs(1);

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RemoteError {
    #[error(transparent)]
    Ssh(#[from] SshError),
    #[error(
        "Zuse isn't installed on {0}. Install the Zuse command there (sh install.sh --cli), then try again."
    )]
    NotInstalled(String),
    #[error("Zuse is installed on {0} but isn't running.")]
    NotRunning(String),
    #[error("Zuse on {0} is too old to pair over SSH. Run `zuse update` there, then try again.")]
    Outdated(String),
    #[error(
        "{0} runs Windows. Zuse can add Linux and macOS computers over SSH; on Windows, open Zuse there and use a pairing link."
    )]
    Unsupported(String),
    #[error("Couldn't install Zuse on {target}: {reason}.")]
    Install { target: String, reason: String },
    #[error("{0}")]
    Failed(String),
}

impl RemoteError {
    /// Starting `zuse serve` would fix it.
    pub fn needs_start(&self) -> bool {
        matches!(self, Self::NotRunning(_))
    }
}

/// How to start Zuse on a computer where it is installed but not running.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Start {
    /// `zuse serve` in the background, until that computer restarts.
    Background,
    /// A service that starts again after a restart (`zuse daemon install --serve`).
    Service,
}

/// The installed version, e.g. `0.28.0`. Fails with [`RemoteError::NotInstalled`] when the
/// `zuse` command is missing.
pub async fn version(ssh: &Ssh, target: &SshTarget) -> Result<String, RemoteError> {
    let output = ssh
        .run(target, &script("zuse --version"), PROBE_TIMEOUT)
        .await?;
    if output.status != 0 {
        return Err(classify(target, &output));
    }
    let line = output.stdout.lines().find(|line| !line.trim().is_empty());
    Ok(line
        .and_then(|line| {
            line.split_whitespace()
                .rfind(|word| word.starts_with(|c: char| c.is_ascii_digit()))
        })
        .or(line)
        .unwrap_or("unknown")
        .trim()
        .to_owned())
}

/// A pairing invitation from the running Zuse, as that computer addresses itself.
pub async fn pair(ssh: &Ssh, target: &SshTarget, label: &str) -> Result<PairedTarget, RemoteError> {
    let label = quote(&safe_label(label));
    let body = format!("ZUSE_LANGUAGE=en zuse pair --json --label {label}");
    let output = ssh.run(target, &script(&body), PAIR_TIMEOUT).await?;
    if output.status != 0 {
        // A Zuse from before `pair --json` rejects the flag: install the current one instead.
        if rejects_json_flag(&output.stderr) {
            return Err(RemoteError::Outdated(target.display()));
        }
        return Err(classify(target, &output));
    }
    invitation(&output.stdout)
        .and_then(|link| PairedTarget::parse_link(&link).ok())
        .ok_or_else(|| RemoteError::Outdated(target.display()))
}

/// Start Zuse on a computer where it is installed but not running.
pub async fn start(ssh: &Ssh, target: &SshTarget, start: Start) -> Result<(), RemoteError> {
    let body = match start {
        Start::Background => r#"nohup zuse serve >"$HOME/.zuse-serve.log" 2>&1 </dev/null &"#,
        Start::Service => "zuse daemon install --serve",
    };
    let output = ssh.run(target, &script(body), START_TIMEOUT).await?;
    if output.status != 0 {
        return Err(classify(target, &output));
    }
    Ok(())
}

/// [`pair`], waiting for a Zuse that was just started to begin answering.
pub async fn pair_when_ready(
    ssh: &Ssh,
    target: &SshTarget,
    label: &str,
) -> Result<PairedTarget, RemoteError> {
    let mut attempt = 0;
    loop {
        attempt += 1;
        match pair(ssh, target, label).await {
            Err(error) if error.needs_start() && attempt < PAIR_ATTEMPTS_AFTER_START => {
                tokio::time::sleep(PAIR_RETRY_DELAY).await;
            }
            result => return result,
        }
    }
}

/// Install the Zuse command `version` for the signed-in user on `target`, from a verified
/// release. Needs only `curl` or `wget`, `tar` and `sha256sum` (or `shasum`) there.
pub async fn install(
    ssh: &Ssh,
    target: &SshTarget,
    version: &str,
    releases: &str,
) -> Result<(), RemoteError> {
    let install = |reason: &str| RemoteError::Install {
        target: target.display(),
        reason: reason.to_owned(),
    };
    // Both are pasted into the script, so only plain version and URL characters pass.
    let plain = |value: &str, extra: &str| {
        !value.is_empty()
            && value
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || ".-".contains(c) || extra.contains(c))
    };
    if !plain(version, "+") || !plain(releases, ":/_") {
        return Err(install("this version of Zuse has no release to install"));
    }
    let body = INSTALL_SCRIPT
        .replace("@@VERSION@@", version)
        .replace("@@BASE@@", releases.trim_end_matches('/'));
    let output = ssh.run(target, &script(&body), INSTALL_TIMEOUT).await?;
    if output.status == 0 {
        return Ok(());
    }
    let reason = output
        .stderr
        .lines()
        .rev()
        .find_map(|line| line.trim().strip_prefix("zuse-install: "))
        .map(str::to_owned)
        .unwrap_or_else(|| match classify(target, &output) {
            RemoteError::Failed(line) => line,
            other => other.to_string(),
        });
    Err(install(&reason))
}

/// One step of [`connect`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Step {
    SignIn,
    Install,
    Start,
    Pair,
}

/// What [`connect`] reports as it goes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Progress {
    Started(Step),
    /// Finished, with a short detail to show (the version found or installed).
    Done(Step, Option<String>),
}

/// Why [`connect`] stopped, and at which step.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConnectError {
    pub step: Step,
    pub error: RemoteError,
}

/// Everything between "the person chose a computer" and "a pairing link for it": sign in,
/// install Zuse when it is missing or too old, start it when it is stopped, and pair.
/// `version` is the Zuse to install, normally this app's own.
pub async fn connect(
    ssh: &Ssh,
    target: &SshTarget,
    label: &str,
    version: &str,
    releases: &str,
    mut progress: impl FnMut(Progress),
) -> Result<PairedTarget, ConnectError> {
    let at = |step: Step| move |error: RemoteError| ConnectError { step, error };
    progress(Progress::Started(Step::SignIn));
    let found = match self::version(ssh, target).await {
        Ok(found) => {
            progress(Progress::Done(Step::SignIn, Some(format!("Zuse {found}"))));
            true
        }
        Err(RemoteError::NotInstalled(_)) => {
            progress(Progress::Done(Step::SignIn, None));
            false
        }
        Err(error) => return Err(at(Step::SignIn)(error)),
    };
    if !found {
        install_step(ssh, target, version, releases, &mut progress).await?;
    }
    progress(Progress::Started(Step::Pair));
    let paired = match pair(ssh, target, label).await {
        // Too old to pair: install this app's version beside it, once.
        Err(RemoteError::Outdated(_)) if found => {
            install_step(ssh, target, version, releases, &mut progress).await?;
            progress(Progress::Started(Step::Pair));
            pair(ssh, target, label).await
        }
        paired => paired,
    };
    let paired = match paired {
        Err(error) if error.needs_start() => {
            progress(Progress::Started(Step::Start));
            start(ssh, target, Start::Background)
                .await
                .map_err(at(Step::Start))?;
            progress(Progress::Done(Step::Start, None));
            progress(Progress::Started(Step::Pair));
            pair_when_ready(ssh, target, label).await
        }
        paired => paired,
    }
    .map_err(at(Step::Pair))?;
    progress(Progress::Done(Step::Pair, None));
    Ok(paired)
}

async fn install_step(
    ssh: &Ssh,
    target: &SshTarget,
    version: &str,
    releases: &str,
    progress: &mut impl FnMut(Progress),
) -> Result<(), ConnectError> {
    progress(Progress::Started(Step::Install));
    install(ssh, target, version, releases)
        .await
        .map_err(|error| ConnectError {
            step: Step::Install,
            error,
        })?;
    progress(Progress::Done(
        Step::Install,
        Some(format!("Zuse {version}")),
    ));
    Ok(())
}

/// The script run for `body`: a profile-free PATH, then the command.
fn script(body: &str) -> String {
    format!("{PATH_PREFIX}\n{body}\n")
}

fn classify(target: &SshTarget, output: &RemoteOutput) -> RemoteError {
    let text = format!("{}\n{}", output.stdout, output.stderr).to_ascii_lowercase();
    // Windows' OpenSSH server runs `cmd` or PowerShell, which can't run the POSIX script.
    if text.contains("is not recognized as an internal or external command")
        || text.contains("is not recognized as the name of a cmdlet")
    {
        return RemoteError::Unsupported(target.display());
    }
    if output.status == 127
        || text.contains("zuse: command not found")
        || text.contains("zuse: not found")
    {
        return RemoteError::NotInstalled(target.display());
    }
    if text.contains("no zuse server is running") || text.contains("start zuse serve") {
        return RemoteError::NotRunning(target.display());
    }
    let last = output
        .stderr
        .lines()
        .chain(output.stdout.lines())
        .map(str::trim)
        .rfind(|line| !line.is_empty())
        .unwrap_or("The command failed on the other computer.");
    RemoteError::Failed(last.chars().take(300).collect())
}

/// Whether the command-line parser refused `--json` (clap: "unexpected argument '--json'").
fn rejects_json_flag(stderr: &str) -> bool {
    let text = stderr.to_ascii_lowercase();
    text.contains("--json")
        && [
            "unexpected argument",
            "unrecognized",
            "unknown option",
            "unknown argument",
        ]
        .iter()
        .any(|marker| text.contains(marker))
}

/// The invitation `zuse pair --json` printed: the last JSON line's `app` link, else `browser`.
fn invitation(stdout: &str) -> Option<String> {
    stdout.lines().rev().find_map(|line| {
        let value: serde_json::Value = serde_json::from_str(line.trim()).ok()?;
        ["app", "browser"]
            .iter()
            .find_map(|key| value[key].as_str().filter(|link| link.contains("#pair=")))
            .map(str::to_owned)
    })
}

/// POSIX single quoting.
fn quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', r"'\''"))
}

/// Device names travel through a shell; keep them to plain, quote-free characters.
fn safe_label(value: &str) -> String {
    let kept: String = value
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || " ._-()".contains(c) {
                c
            } else {
                ' '
            }
        })
        .collect();
    let collapsed = kept.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() {
        "Computer".to_owned()
    } else {
        collapsed.chars().take(64).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn output(stdout: &str, stderr: &str, status: i32) -> RemoteOutput {
        RemoteOutput {
            stdout: stdout.into(),
            stderr: stderr.into(),
            status,
        }
    }

    #[test]
    fn reads_the_json_invitation() {
        let stdout = "Welcome to the box!\n{\"app\":\"http://127.0.0.1:27656/#pair=abc\",\"browser\":null,\"localOnly\":true}\n";
        assert_eq!(
            invitation(stdout).as_deref(),
            Some("http://127.0.0.1:27656/#pair=abc")
        );
        assert_eq!(
            invitation("{\"app\":null,\"browser\":\"https://x/#pair=b\"}").as_deref(),
            Some("https://x/#pair=b")
        );
        assert_eq!(invitation("Browser: https://x/#pair=b"), None);
    }

    #[test]
    fn classifies_remote_failures() {
        let target = SshTarget::parse("me@box").unwrap();
        assert_eq!(
            classify(&target, &output("", "sh: 2: zuse: not found", 127)),
            RemoteError::NotInstalled("me@box".into())
        );
        assert!(
            classify(
                &target,
                &output(
                    "",
                    "Error: No Zuse server is running on agent port 27654. Start zuse serve first, or pass --ipc-port.",
                    1
                )
            )
            .needs_start()
        );
        assert_eq!(
            classify(
                &target,
                &output(
                    "",
                    "'sh' is not recognized as an internal or external command,\r\noperable program or batch file.",
                    1
                )
            ),
            RemoteError::Unsupported("me@box".into())
        );
        assert_eq!(
            classify(&target, &output("", "boom\n", 1)),
            RemoteError::Failed("boom".into())
        );
    }

    #[test]
    fn an_old_zuse_without_pair_json_is_outdated() {
        assert!(rejects_json_flag(
            "error: unexpected argument '--json' found\n\nUsage: zuse pair [OPTIONS]"
        ));
        assert!(!rejects_json_flag("Error: No Zuse server is running"));
    }

    #[test]
    fn labels_are_shell_safe() {
        assert_eq!(
            safe_label("Shashank's MacBook Air"),
            "Shashank s MacBook Air"
        );
        assert_eq!(safe_label("$(rm -rf /)"), "(rm -rf )");
        assert_eq!(safe_label("   "), "Computer");
        assert_eq!(quote("it's"), r"'it'\''s'");
    }

    #[test]
    fn scripts_set_path_first() {
        let script = script("zuse --version");
        assert!(script.starts_with("PATH="));
        assert!(script.ends_with("zuse --version\n"));
    }
}
