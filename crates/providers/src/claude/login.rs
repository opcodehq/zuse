//! Renewing a Claude Code login through Claude Code itself.

use std::path::Path;
use std::time::Duration;

use zeroize::Zeroizing;

use super::ClaudeHarness;
use crate::credentials::ChildEnvironment;
use crate::process::{Command, Stdio};
use crate::{HarnessError, shutdown_child};

/// A session makes one attempt and gives the token server 30 seconds to answer
/// (measured, 2.1.128 to 2.1.358). The rest is for a slow start.
const RENEW_TIMEOUT: Duration = Duration::from_secs(40);
const EXIT_TIMEOUT: Duration = Duration::from_secs(5);

impl ClaudeHarness {
    /// Have Claude Code renew the expired login in `config_dir` (`None`: the
    /// one it uses by default). `renewed` resolves once new tokens are stored.
    ///
    /// The CLI renews such a login whenever a session starts, under its own
    /// lock, and saves the new tokens itself, so chats and terminals on that
    /// login carry on with them. This only holds a session open meanwhile,
    /// without a prompt. Ending it early would sign the account out: the old
    /// tokens are dead once the server has answered. `claude auth status`
    /// does just that, before a slow answer or (older releases) any answer.
    pub async fn renew_login<T>(
        &self,
        config_dir: Option<&Path>,
        renewed: impl Future<Output = T>,
    ) -> Result<T, HarnessError> {
        let exe = self.resolve_executable()?;
        let mut cmd = Command::new(&exe);
        // The default login is never named: `CLAUDE_CONFIG_DIR` picks another
        // identity file and Keychain item, even when it says `~/.claude`.
        let environment = match config_dir {
            Some(dir) => ChildEnvironment::new(
                "CLAUDE_CONFIG_DIR",
                Zeroizing::new(dir.to_string_lossy().into_owned()),
            ),
            None => ChildEnvironment::empty(),
        };
        environment.apply(&mut cmd);
        crate::compose_child_path(&mut cmd, &exe);
        cmd.args([
            "--print",
            "--verbose",
            "--input-format",
            "stream-json",
            "--output-format",
            "stream-json",
            // Nobody is there for the user's hooks and MCP servers.
            "--strict-mcp-config",
            "--settings",
            r#"{"disableAllHooks":true}"#,
        ])
        .env("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
        let mut child = cmd.spawn()?;
        // The session ends when this closes.
        let stdin = child.stdin.take();
        let result = tokio::select! {
            renewed = renewed => Ok(renewed),
            _ = child.wait() => Err("Claude Code quit without renewing its login"),
            _ = tokio::time::sleep(RENEW_TIMEOUT) => Err("Claude Code did not renew its login"),
        };
        drop(stdin);
        if tokio::time::timeout(EXIT_TIMEOUT, child.wait())
            .await
            .is_err()
        {
            shutdown_child(&mut child, self.kill_grace).await;
        }
        result.map_err(|error| HarnessError::Protocol(error.into()))
    }
}

#[cfg(all(test, unix))]
mod tests {
    use std::path::PathBuf;

    use super::*;

    /// A stand-in for the CLI whose output lands in the returned file. It must
    /// not write where `CLAUDE_CONFIG_DIR` points: the tests may inherit a
    /// real login.
    fn cli(dir: &Path, script: &str) -> (ClaudeHarness, PathBuf) {
        let (source, exe, log) = (dir.join("source"), dir.join("claude"), dir.join("log"));
        let script = format!("#!/bin/sh\nexec >> '{}'\n{script}\n", log.display());
        std::fs::write(&source, script).unwrap();
        // Copied by another process: one a parallel test starts would inherit
        // this one's open file, and Linux doesn't run a file open for writing.
        let mut install = std::process::Command::new("install");
        let install = install.args(["-m", "755"]).args([&source, &exe]);
        assert!(install.status().unwrap().success());
        (ClaudeHarness::new().with_executable(&exe), log)
    }

    /// Resolves to all of `log` once `line` is in it.
    async fn logged(log: &Path, line: &str) -> String {
        loop {
            let text = std::fs::read_to_string(log).unwrap_or_default();
            if text.contains(line) {
                return text;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }

    #[tokio::test]
    async fn a_session_stays_open_until_the_login_is_renewed() {
        let dir = tempfile::tempdir().unwrap();
        let (harness, log) = cli(
            dir.path(),
            "echo started; (sleep 0.3; echo renewed) & cat; echo ended",
        );
        let renewed = harness.renew_login(None, logged(&log, "renewed\n"));
        assert_eq!(renewed.await.unwrap(), "started\nrenewed\n");
        // Asked to leave, not killed.
        assert_eq!(
            std::fs::read_to_string(&log).unwrap(),
            "started\nrenewed\nended\n"
        );
    }

    #[tokio::test]
    async fn only_a_relocated_login_is_named_to_the_cli() {
        // Whatever this process was started with: the CLI's default login.
        let inherited = std::env::var("CLAUDE_CONFIG_DIR").unwrap_or("default".into());
        for (home, named) in [
            (Some(Path::new("/chat homes/one")), "/chat homes/one"),
            (None, inherited.as_str()),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let (harness, log) = cli(dir.path(), "echo \"${CLAUDE_CONFIG_DIR-default}\"; cat");
            let renewed = harness.renew_login(home, logged(&log, "\n"));
            assert_eq!(renewed.await.unwrap(), format!("{named}\n"));
        }
    }

    #[tokio::test]
    async fn a_cli_that_quits_is_not_waited_for() {
        let dir = tempfile::tempdir().unwrap();
        let (harness, _) = cli(dir.path(), "exit 1");
        let renewed = harness.renew_login(None, std::future::pending::<()>());
        let answered = tokio::time::timeout(RENEW_TIMEOUT / 2, renewed).await;
        assert!(answered.unwrap().is_err());
    }
}
