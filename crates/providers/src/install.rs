//! Explicit, user-requested CLI installation. Catalog probes never call this module's executor.
use std::{
    collections::HashSet,
    ffi::OsString,
    path::{Path, PathBuf},
    process::ExitStatus,
    time::{Duration, Instant},
};

use tokio::io::{AsyncRead, AsyncReadExt};
use zuse_protocol::HarnessId;

use crate::{
    CancellationToken, Harness, HarnessError, StderrTail,
    process::{Command, Stdio},
};

const DEADLINE: Duration = Duration::from_secs(15 * 60);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Platform {
    Unix,
    Mac,
    Windows,
}
impl Platform {
    fn current() -> Self {
        if cfg!(windows) {
            Self::Windows
        } else if cfg!(target_os = "macos") {
            Self::Mac
        } else {
            Self::Unix
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Method {
    Archive,
    Shell {
        url: &'static str,
        shell: &'static str,
    },
    Npm(&'static str, bool),
    PowerShell(&'static str),
    Brew,
}

impl Method {
    fn label(self) -> &'static str {
        match self {
            Self::Archive => "archive installer",
            Self::Shell { .. } => "shell installer",
            Self::Npm(..) => "npm installer",
            Self::PowerShell(_) => "PowerShell installer",
            Self::Brew => "Homebrew installer",
        }
    }
}

// Commands verified against these vendor pages with curl -fsSL on 2026-09-21.
// https://code.claude.com/docs/en/setup
// https://github.com/openai/codex/blob/main/README.md
// https://cursor.com/docs/cli/installation
// https://opencode.ai/docs/
// https://pi.dev/docs/latest
// https://docs.x.ai/developers/release-notes and https://docs.x.ai/build/enterprise
// https://hermes-agent.nousresearch.com/docs/getting-started/installation
// https://cli.devin.ai/
// https://dev.meta.ai/install.sh
fn methods(id: HarnessId, platform: Platform) -> Vec<Method> {
    use HarnessId::*;
    use Method::*;
    let windows = platform == Platform::Windows;
    match id {
        // omp installs through omp.sh's shell script, which zuse does not drive.
        Zuse | Mock | Kiro | OhMyPi | ClaudeProxy | CustomAcp(_) => vec![],
        Gemini => vec![Npm("@google/gemini-cli", false)],
        Antigravity => vec![Archive],
        ClaudeCode if windows => vec![PowerShell("https://claude.ai/install.ps1")],
        ClaudeCode => vec![Shell {
            url: "https://claude.ai/install.sh",
            shell: "bash",
        }],
        Codex if windows => vec![
            PowerShell("https://chatgpt.com/codex/install.ps1"),
            Npm("@openai/codex", false),
        ],
        Codex => vec![
            Shell {
                url: "https://chatgpt.com/codex/install.sh",
                shell: "sh",
            },
            Npm("@openai/codex", false),
        ],
        Cursor if windows => vec![PowerShell("https://cursor.com/install?win32=true")],
        Cursor => vec![Shell {
            url: "https://cursor.com/install",
            shell: "bash",
        }],
        Opencode if windows => vec![Npm("@opencode/cli", false)],
        Opencode => vec![
            Shell {
                url: "https://opencode.ai/install",
                shell: "bash",
            },
            Npm("@opencode/cli", false),
        ],
        Pi if windows => vec![Npm("@earendil-works/pi-coding-agent", true)],
        Pi => vec![
            Shell {
                url: "https://pi.dev/install.sh",
                shell: "sh",
            },
            Npm("@earendil-works/pi-coding-agent", true),
        ],
        Grok if windows => vec![Npm("@xai-official/grok", false)],
        Grok => vec![
            Shell {
                url: "https://x.ai/cli/install.sh",
                shell: "bash",
            },
            Npm("@xai-official/grok", false),
        ],
        Hermes if windows => vec![PowerShell(
            "https://hermes-agent.nousresearch.com/install.ps1",
        )],
        Hermes => vec![Shell {
            url: "https://hermes-agent.nousresearch.com/install.sh",
            shell: "bash",
        }],
        Devin if windows => vec![PowerShell("https://static.devin.ai/cli/setup.ps1")],
        Devin if platform == Platform::Mac => vec![
            Brew,
            Shell {
                url: "https://cli.devin.ai/install.sh",
                shell: "bash",
            },
        ],
        Devin => vec![Shell {
            url: "https://cli.devin.ai/install.sh",
            shell: "bash",
        }],
        Muse if windows => vec![PowerShell("https://dev.meta.ai/install.ps1")],
        Muse => vec![Shell {
            url: "https://dev.meta.ai/install.sh",
            shell: "bash",
        }],
    }
}

fn resolve(name: &str) -> Option<PathBuf> {
    if name == "npm" {
        crate::adapter_install::find_npm()
    } else {
        crate::executable::find_on_paths(name, vec![])
    }
}

fn available(
    method: Method,
    _platform: Platform,
    has: &impl Fn(&str) -> bool,
    archive: bool,
) -> bool {
    match method {
        Method::Archive => archive,
        Method::Shell { shell, .. } => has("sh") && has("curl") && has(shell),
        Method::Npm(..) => has("npm"),
        Method::PowerShell(_) => has("powershell"),
        Method::Brew => has("brew") && has("sh"),
    }
}

fn available_methods(id: HarnessId) -> Vec<Method> {
    let platform = Platform::current();
    let archive = crate::acp::can_install(id);
    methods(id, platform)
        .into_iter()
        .filter(|method| available(*method, platform, &|name| resolve(name).is_some(), archive))
        .collect()
}

pub fn can_install(id: HarnessId) -> bool {
    !available_methods(id).is_empty()
}

/// Portable documented fallback for viewers of a device without installer prerequisites.
pub use zuse_protocol::provider_setup::manual_command;

fn cli_and_dir(id: HarnessId) -> (&'static str, &'static str) {
    use HarnessId::*;
    match id {
        ClaudeCode | ClaudeProxy => ("claude", "~/.local/bin"),
        Codex => ("codex", "~/.local/bin or the npm global bin"),
        Cursor => ("cursor-agent", "~/.local/bin or ~/.cursor/bin"),
        Opencode => ("opencode", "~/.opencode/bin or the npm global bin"),
        Pi => ("pi", "~/.pi/agent/bin or the npm global bin"),
        OhMyPi => ("omp", "~/.local/bin or the mise shims"),
        Grok => ("grok", "~/.grok/bin or the npm global bin"),
        Hermes => ("hermes", "~/.local/bin or ~/.hermes/bin"),
        Devin => ("devin", "~/.local/bin"),
        Antigravity => ("agy_acp_server", "~/.zuse/adapters"),
        Gemini => ("gemini", "the npm global bin"),
        Kiro => ("kiro-cli", "~/.local/bin"),
        Muse => ("muse", "~/.local/bin"),
        Zuse => ("zuse", "built in"),
        Mock => ("mock", "PATH"),
        CustomAcp(_) => ("ACP executable", "its configured location"),
    }
}

pub fn installed(id: HarnessId) -> bool {
    use HarnessId::*;
    match id {
        ClaudeCode | ClaudeProxy => crate::ClaudeHarness::new().installed(),
        Codex => crate::CodexHarness::new().installed(),
        Cursor => crate::CursorHarness::new().installed(),
        Opencode => crate::OpencodeHarness::new().installed(),
        Pi => crate::PiHarness::new().installed(),
        OhMyPi => crate::AcpHarness::omp().installed(),
        Grok => crate::AcpHarness::grok().installed(),
        Hermes => crate::AcpHarness::hermes().installed(),
        Devin => crate::AcpHarness::devin().installed(),
        Antigravity => crate::AcpHarness::antigravity().installed(),
        Gemini => crate::AcpHarness::gemini().installed(),
        Kiro => crate::AcpHarness::kiro().installed(),
        Muse => crate::MuseHarness::new().installed(),
        Zuse => cfg!(unix),
        Mock | CustomAcp(_) => false,
    }
}

/// Refresh executable discovery after an installer or updater may have changed a CLI.
pub fn invalidate_versions(id: HarnessId) {
    let (cli, _) = cli_and_dir(id);
    if id == HarnessId::Cursor {
        crate::executable::invalidate_versions(&[cli, "agent"]);
    } else {
        crate::executable::invalidate_versions(&[cli]);
    }
}

async fn post_install(id: HarnessId, output_tail: Option<&str>) -> Result<(), HarnessError> {
    if installed(id) {
        return Ok(());
    }
    // The installer may have appended a new bin directory to the user's shell
    // profile; re-capture the login-shell PATH before declaring it missing.
    let _ = tokio::task::spawn_blocking(crate::shell_env::refresh).await;
    if installed(id) {
        return Ok(());
    }
    let (cli, dir) = cli_and_dir(id);
    let mut message = format!(
        "installer finished but `{cli}` was not found on PATH; open a new terminal or add {dir} to PATH"
    );
    if let Some(tail) = output_tail.filter(|s| !s.is_empty()) {
        message.push('\n');
        message.push_str(tail);
    }
    Err(HarnessError::Install(message))
}

fn configure(command: &mut Command) {
    crate::acp::child::configure(command);
    for (key, _) in std::env::vars_os() {
        if key.to_string_lossy().starts_with("ZUSE_") {
            command.env_remove(key);
        }
    }
    // Preserve explicit PATH additions and include the user's login-shell toolchains.
    let mut paths: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).collect())
        .unwrap_or_default();
    if let Some(path) = crate::shell_env::login_shell_path() {
        paths.extend(std::env::split_paths(&path));
    }
    // npm (and on Windows, its sibling node.exe) can be found in a managed
    // toolchain even when shell startup was disabled or timed out.
    if let Some(npm) = crate::adapter_install::find_npm() {
        if let Some(node_dir) = crate::adapter_install::node_sibling_for_npm(
            &npm,
            crate::executable::Platform::current(),
        )
        .and_then(|node| node.parent().map(PathBuf::from))
        {
            paths.push(node_dir);
        }
        if let Some(npm_dir) = npm.parent().map(PathBuf::from) {
            paths.push(npm_dir);
        }
    }
    // Standard user/Homebrew bin directories as a fallback when GUI launch
    // lacked a login-shell PATH snapshot.
    #[cfg(unix)]
    {
        if let Some(home) = crate::executable::home_dir() {
            paths.push(home.join(".local").join("bin"));
        }
        paths.push(PathBuf::from("/opt/homebrew/bin"));
        paths.push(PathBuf::from("/usr/local/bin"));
    }
    let mut seen = HashSet::new();
    paths.retain(|p| !p.as_os_str().is_empty() && seen.insert(p.clone()));
    if let Ok(path) = std::env::join_paths(paths) {
        command.env("PATH", path);
    }
    command
        .env("CI", "1")
        .env("NONINTERACTIVE", "1")
        .env("TERM", "dumb")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
}

/// Download into a temporary file before invoking the shell so a failed `curl`
/// exits immediately with its own status/stderr instead of piping EOF into
/// `sh`/`bash` (POSIX `sh` has no `pipefail`, so `curl ... | bash` silently
/// exits 0 on network/HTTP failure).
fn shell_download_script(url: &str, shell: &str) -> String {
    format!(
        "tmp=$(mktemp \"${{TMPDIR:-/tmp}}/zuse-install.XXXXXX\") || exit 1\n\
         trap 'rm -f \"$tmp\"' EXIT\n\
         curl -fsSL --connect-timeout 30 -o \"$tmp\" '{url}' || exit $?\n\
         {shell} \"$tmp\""
    )
}

/// Stop immediately if `irm` fails so `iex` never runs on empty input.
fn powershell_download_script(url: &str) -> String {
    format!("$script = irm -ErrorAction Stop '{url}'; iex $script")
}

/// Resolve the executable and arguments for `npm install -g`.
/// On Windows, `adapter_install::find_npm()` returns `npm-cli.js`, which must
/// be launched via its sibling `node.exe` rather than executed directly.
fn npm_plan(
    npm: &Path,
    package: &str,
    ignore_scripts: bool,
    platform: Platform,
) -> Result<(PathBuf, Vec<OsString>), HarnessError> {
    let is_js = npm
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("js"));
    let (program, mut args) = if platform == Platform::Windows && is_js {
        let node = crate::adapter_install::node_sibling_for_npm(
            npm,
            crate::executable::Platform::Windows,
        )
        .ok_or_else(|| {
            HarnessError::Install(format!(
                "node.exe was not found beside npm ({}); reinstall Node.js to install {package}",
                npm.display()
            ))
        })?;
        (node, vec![npm.as_os_str().to_owned()])
    } else {
        (npm.to_path_buf(), Vec::new())
    };
    args.extend(
        ["install", "-g", "--no-audit", "--no-fund", "--no-progress"]
            .into_iter()
            .map(OsString::from),
    );
    if ignore_scripts {
        args.push(OsString::from("--ignore-scripts"));
    }
    args.push(OsString::from(package));
    Ok((program, args))
}

fn command(method: Method) -> Result<Command, HarnessError> {
    let missing = || HarnessError::Install("installer prerequisite is no longer available".into());
    let mut command = match method {
        Method::PowerShell(url) => {
            let mut cmd = Command::new(resolve("powershell").ok_or_else(missing)?);
            cmd.args([
                "-NoProfile",
                "-NonInteractive",
                "-ExecutionPolicy",
                "Bypass",
                "-Command",
                &powershell_download_script(url),
            ]);
            cmd
        }
        Method::Npm(package, ignore_scripts) => {
            let npm = resolve("npm").ok_or_else(missing)?;
            let (program, args) = npm_plan(&npm, package, ignore_scripts, Platform::current())?;
            let mut cmd = Command::new(program);
            cmd.args(args);
            cmd
        }
        Method::Shell { url, shell } => shell_command(&shell_download_script(url, shell))?,
        Method::Brew => shell_command("brew install --cask devin-cli")?,
        Method::Archive => unreachable!("archives have a separate executor"),
    };
    configure(&mut command);
    Ok(command)
}

fn shell_command(script: &str) -> Result<Command, HarnessError> {
    let mut cmd =
        Command::new(resolve("sh").ok_or_else(|| HarnessError::Install("sh not found".into()))?);
    cmd.args(["-c", script]);
    Ok(cmd)
}

#[derive(Debug)]
enum RunFailure {
    Cancelled,
    TimedOut,
    Failed(String),
}

impl RunFailure {
    fn into_error(self) -> HarnessError {
        match self {
            Self::Cancelled => HarnessError::Install("installation cancelled".into()),
            Self::TimedOut => {
                HarnessError::Install("installation timed out after 15 minutes".into())
            }
            Self::Failed(message) => HarnessError::Install(message),
        }
    }
}

fn format_exit_error(method: Option<Method>, status: ExitStatus, tail: Option<&str>) -> String {
    let is_npm = matches!(method, Some(Method::Npm(..)));
    let exit_desc = if is_npm {
        crate::adapter_install::describe_npm_exit(Some(status))
    } else {
        format!("exited with {status}")
    };
    let lower_tail = tail.unwrap_or_default().to_ascii_lowercase();
    let hint = if is_npm
        && (status.code() == Some(243)
            || lower_tail.contains("eacces")
            || lower_tail.contains("permission denied"))
    {
        Some(
            "npm could not write to its global directory — configure a user-writable prefix \
             (e.g. `npm config set prefix ~/.npm-global`) or use a Node version manager (nvm/fnm/volta)",
        )
    } else if lower_tail.contains("could not resolve host")
        || lower_tail.contains("failed to connect")
        || lower_tail.contains("connection timed out")
        || lower_tail.contains("curl: (6)")
        || lower_tail.contains("curl: (7)")
        || lower_tail.contains("curl: (28)")
        || lower_tail.contains("curl: (35)")
        || lower_tail.contains("curl: (60)")
        || lower_tail.contains("ssl certificate")
    {
        Some("check your internet connection, VPN, or proxy settings and try again")
    } else if lower_tail.contains("eacces") || lower_tail.contains("permission denied") {
        Some(
            "the installer lacked filesystem permissions; run the command in a terminal to inspect",
        )
    } else {
        None
    };

    let mut message = format!("installer {exit_desc}");
    if let Some(hint) = hint {
        message.push_str(" — ");
        message.push_str(hint);
    }
    if let Some(tail) = tail.filter(|s| !s.is_empty()) {
        message.push('\n');
        message.push_str(tail);
    }
    message
}

async fn run_methods<F, Fut>(
    candidates: Vec<Method>,
    cancel: CancellationToken,
    deadline: Duration,
    mut execute: F,
) -> Result<(), HarnessError>
where
    F: FnMut(Method, CancellationToken, Duration) -> Fut,
    Fut: std::future::Future<Output = Result<(), RunFailure>>,
{
    if candidates.is_empty() {
        return Err(HarnessError::Install(
            "No supported installer or required tools available on this device".into(),
        ));
    }
    let deadline_at = Instant::now() + deadline;
    let mut failures: Vec<(&'static str, String)> = Vec::new();
    for method in candidates {
        if cancel.is_cancelled() {
            return Err(RunFailure::Cancelled.into_error());
        }
        let Some(remaining) = deadline_at.checked_duration_since(Instant::now()) else {
            return Err(RunFailure::TimedOut.into_error());
        };
        if remaining.is_zero() {
            return Err(RunFailure::TimedOut.into_error());
        }
        match execute(method, cancel.clone(), remaining).await {
            Ok(()) => return Ok(()),
            Err(RunFailure::Cancelled) => return Err(RunFailure::Cancelled.into_error()),
            Err(RunFailure::TimedOut) => return Err(RunFailure::TimedOut.into_error()),
            Err(RunFailure::Failed(message)) => failures.push((method.label(), message)),
        }
    }
    if failures.len() == 1 {
        return Err(HarnessError::Install(failures.remove(0).1));
    }
    let summary = failures
        .into_iter()
        .map(|(label, msg)| format!("[{label}] {msg}"))
        .collect::<Vec<_>>()
        .join("\n\n");
    Err(HarnessError::Install(summary))
}

/// Only the explicit Install RPC may call this; dropping the future also kills its process group.
pub async fn install_harness(id: HarnessId, cancel: CancellationToken) -> Result<(), HarnessError> {
    let candidates = available_methods(id);
    run_methods(candidates, cancel, DEADLINE, |method, cancel, remaining| async move {
        let output_tail = if method == Method::Archive {
            let outcome = tokio::select! {
                biased;
                _ = cancel.cancelled() => Err(RunFailure::Cancelled),
                result = tokio::time::timeout(remaining, crate::acp::install_harness(id)) => match result {
                    Ok(Ok(())) => Ok(None),
                    Ok(Err(error)) => Err(RunFailure::Failed(error.to_string())),
                    Err(_) => Err(RunFailure::TimedOut),
                },
            };
            invalidate_versions(id);
            outcome?
        } else {
            let cmd = command(method).map_err(|e| RunFailure::Failed(e.to_string()))?;
            let outcome = run(cmd, Some(method), cancel, remaining).await;
            invalidate_versions(id);
            outcome?
        };
        post_install(id, output_tail.as_deref())
            .await
            .map_err(|e| RunFailure::Failed(e.to_string()))
    })
    .await
}

/// Injection seam for integration tests; unavailable in production builds.
#[cfg(feature = "installer-fixture")]
pub async fn install_with_command(
    id: HarnessId,
    script: &str,
    cancel: CancellationToken,
) -> Result<(), HarnessError> {
    let mut cmd = shell_command(script)?;
    configure(&mut cmd);
    let outcome = run(cmd, None, cancel, DEADLINE).await;
    invalidate_versions(id);
    let output_tail = outcome.map_err(RunFailure::into_error)?;
    post_install(id, output_tail.as_deref()).await
}

async fn capture(mut pipe: impl AsyncRead + Unpin, tail: StderrTail) {
    // Fixed-size chunks also bound memory for installers emitting an enormous line.
    // Retain a partial line until newline, and discard overflow until that newline so
    // a credential split across reads can never leak as an unmarked continuation.
    let mut chunk = [0; 1024];
    let mut line = Vec::new();
    loop {
        match pipe.read(&mut chunk).await {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                for byte in &chunk[..n] {
                    if *byte == b'\n' || *byte == b'\r' {
                        tail.push(&crate::redact_secrets(&String::from_utf8_lossy(&line)));
                        line.clear();
                    } else if line.len() < 4096 {
                        line.push(*byte);
                    }
                }
            }
        }
    }
    tail.push(&crate::redact_secrets(&String::from_utf8_lossy(&line)));
}

async fn run(
    mut command: Command,
    method: Option<Method>,
    cancel: CancellationToken,
    deadline: Duration,
) -> Result<Option<String>, RunFailure> {
    if cancel.is_cancelled() {
        return Err(RunFailure::Cancelled);
    }
    let mut child = crate::acp::child::Child::new(
        command
            .spawn()
            .map_err(|e| RunFailure::Failed(e.to_string()))?,
    );
    let tail = StderrTail::default();
    let stdout = capture(child.stdout.take().expect("piped stdout"), tail.clone());
    let stderr = capture(child.stderr.take().expect("piped stderr"), tail.clone());
    let result = tokio::select! {
        biased;
        _ = cancel.cancelled() => Err(RunFailure::Cancelled),
        _ = tokio::time::sleep(deadline) => Err(RunFailure::TimedOut),
        result = async { let (status, (), ()) = tokio::join!(child.wait(), stdout, stderr); status } => {
            match result {
                Ok(status) if status.success() => Ok(()),
                Ok(status) => Err(RunFailure::Failed(format_exit_error(
                    method,
                    status,
                    tail.snapshot().as_deref(),
                ))),
                Err(e) => {
                    let mut msg = e.to_string();
                    if let Some(s) = tail.snapshot() {
                        msg.push('\n');
                        msg.push_str(&s);
                    }
                    Err(RunFailure::Failed(msg))
                }
            }
        }
    };
    child.shutdown(Duration::from_millis(100)).await;
    result.map(|()| tail.snapshot())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn output_is_bounded_and_redacted_across_reads() {
        let tail = StderrTail::default();
        let mut bytes = vec![b'x'; 200_000];
        bytes.extend_from_slice(b"\nAuthorization: Bearer private-token\napi_key=secret\n");
        capture(bytes.as_slice(), tail.clone()).await;
        let text = tail.snapshot().unwrap();
        assert!(text.len() <= 1400);
        assert!(!text.contains("private-token"));
        assert!(!text.contains("secret"));
        assert!(text.contains("[REDACTED]"));
    }

    #[test]
    fn windows_npm_plan_launches_node_with_npm_cli_js() {
        let dir = tempfile::tempdir().unwrap();
        let node = dir.path().join("node.exe");
        let npm_cli = dir
            .path()
            .join("node_modules")
            .join("npm")
            .join("bin")
            .join("npm-cli.js");
        std::fs::create_dir_all(npm_cli.parent().unwrap()).unwrap();
        std::fs::write(&node, b"").unwrap();
        std::fs::write(&npm_cli, b"").unwrap();

        let (program, args) = npm_plan(&npm_cli, "@google/gemini-cli", false, Platform::Windows)
            .expect("windows npm plan should resolve sibling node.exe");
        assert_eq!(program, node);
        assert_eq!(args[0], npm_cli.as_os_str());
        assert!(args.iter().any(|a| a == "install"));
        assert!(args.iter().any(|a| a == "-g"));
        assert!(args.iter().any(|a| a == "@google/gemini-cli"));
        assert!(!args.iter().any(|a| a == "--ignore-scripts"));
    }

    #[test]
    fn unix_npm_plan_invokes_npm_directly_with_ignore_scripts() {
        let npm = Path::new("/usr/local/bin/npm");
        let (program, args) =
            npm_plan(npm, "@earendil-works/pi-coding-agent", true, Platform::Unix)
                .expect("unix npm plan");
        assert_eq!(program, npm);
        assert_eq!(
            args,
            vec![
                OsString::from("install"),
                OsString::from("-g"),
                OsString::from("--no-audit"),
                OsString::from("--no-fund"),
                OsString::from("--no-progress"),
                OsString::from("--ignore-scripts"),
                OsString::from("@earendil-works/pi-coding-agent"),
            ]
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn shell_download_script_surfaces_curl_failure_instead_of_exiting_zero() {
        // Point curl at a local port with nothing listening so it fails fast
        // without touching the network.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        let url = format!("http://127.0.0.1:{port}/install.sh");
        let script = shell_download_script(&url, "sh");
        let mut cmd = shell_command(&script).unwrap();
        configure(&mut cmd);
        let err = run(
            cmd,
            Some(Method::Shell {
                url: "http://127.0.0.1/install.sh",
                shell: "sh",
            }),
            CancellationToken::new(),
            Duration::from_secs(10),
        )
        .await
        .expect_err("failed curl download must not exit 0");
        match err {
            RunFailure::Failed(message) => {
                assert!(
                    message.contains("curl") || message.contains("exited with"),
                    "expected curl failure detail, got: {message}"
                );
                assert!(
                    message.contains("internet connection") || message.contains("proxy"),
                    "expected actionable network hint, got: {message}"
                );
            }
            other => panic!("expected RunFailure::Failed, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn run_methods_falls_back_when_primary_fails() {
        let mut tried = Vec::new();
        let candidates = vec![
            Method::Shell {
                url: "https://example.invalid/install.sh",
                shell: "sh",
            },
            Method::Npm("@openai/codex", false),
        ];
        run_methods(
            candidates,
            CancellationToken::new(),
            Duration::from_secs(30),
            |method, _, _| {
                tried.push(method);
                async move {
                    match method {
                        Method::Shell { .. } => Err(RunFailure::Failed("network error".into())),
                        Method::Npm(..) => Ok(()),
                        _ => unreachable!(),
                    }
                }
            },
        )
        .await
        .expect("fallback method should succeed");
        assert_eq!(tried.len(), 2);
        assert!(matches!(tried[0], Method::Shell { .. }));
        assert!(matches!(tried[1], Method::Npm(..)));
    }

    #[tokio::test]
    async fn run_methods_does_not_fallback_on_cancellation() {
        let mut tried = 0;
        let candidates = vec![Method::Brew, Method::Npm("@openai/codex", false)];
        let err = run_methods(
            candidates,
            CancellationToken::new(),
            Duration::from_secs(30),
            |_, _, _| {
                tried += 1;
                async { Err(RunFailure::Cancelled) }
            },
        )
        .await
        .expect_err("cancelled install must fail");
        assert_eq!(tried, 1);
        assert!(err.to_string().contains("cancelled"));
    }

    #[tokio::test]
    async fn run_methods_combines_errors_when_all_methods_fail() {
        let candidates = vec![Method::Brew, Method::Npm("@openai/codex", false)];
        let err = run_methods(
            candidates,
            CancellationToken::new(),
            Duration::from_secs(30),
            |method, _, _| async move {
                match method {
                    Method::Brew => Err(RunFailure::Failed("cask missing".into())),
                    Method::Npm(..) => Err(RunFailure::Failed("EACCES".into())),
                    _ => unreachable!(),
                }
            },
        )
        .await
        .expect_err("all methods failed");
        let text = err.to_string();
        assert!(text.contains("[Homebrew installer] cask missing"), "{text}");
        assert!(text.contains("[npm installer] EACCES"), "{text}");
    }

    #[cfg(unix)]
    #[test]
    fn format_exit_error_adds_actionable_npm_eacces_hint() {
        use std::os::unix::process::ExitStatusExt;
        let status = ExitStatus::from_raw(243 << 8);
        let msg = format_exit_error(
            Some(Method::Npm("@google/gemini-cli", false)),
            status,
            Some("npm error code EACCES"),
        );
        assert!(msg.contains("EACCES"), "{msg}");
        assert!(msg.contains("npm config set prefix"), "{msg}");
    }
}
