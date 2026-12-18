//! Running the system `ssh`: every call gets the same hardened options, and every failure
//! becomes an [`SshError`] that says what to do next.
//!
//! The system binary is used on purpose: the person's keys, agent, `~/.ssh/config`,
//! `ProxyJump` and known hosts all apply exactly as they do in a terminal. Zuse never answers a
//! prompt: `BatchMode` makes `ssh` fail instead of asking for a password or to trust a key.
#[cfg(unix)]
use std::path::Path;
use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;

use crate::target::SshTarget;

/// Output kept from one remote command. Enough for `zuse pair --json`; bounded so a chatty
/// login banner or a misbehaving host cannot grow memory.
const MAX_OUTPUT_BYTES: usize = 256 * 1024;
/// How long an idle shared connection stays up after its last use.
const CONTROL_PERSIST_SECONDS: u32 = 300;
/// Unix socket paths are limited to 104 bytes. The socket name (`%C`) adds 41, and ssh adds a
/// 17-byte temporary suffix while it creates the socket, so the directory gets what is left.
#[cfg(unix)]
const MAX_CONTROL_DIR_LEN: usize = 44;
/// `CREATE_NO_WINDOW`: run `ssh.exe` without a console window.
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// How to run `ssh`. Cheap to clone; holds no connection.
#[derive(Clone, Debug)]
pub struct Ssh {
    program: PathBuf,
    /// Where shared connections keep their sockets. `None` turns sharing off (Windows, or no
    /// private directory short enough for a socket path).
    control_dir: Option<PathBuf>,
}

/// One finished remote command.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemoteOutput {
    pub stdout: String,
    pub stderr: String,
    /// The remote command's exit status.
    pub status: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SshError {
    #[error("{}", MISSING_SSH)]
    Missing,
    #[error(
        "{destination} didn't accept your SSH keys. Zuse signs in with your SSH agent and keys, never a password. Check that `{command}` works in a terminal without asking for one."
    )]
    Auth {
        destination: String,
        command: String,
    },
    #[error(
        "SSH doesn't trust {destination} yet. Run `{command}` in a terminal, check the host key fingerprint, accept it, then try again."
    )]
    UnknownHostKey {
        destination: String,
        command: String,
    },
    #[error(
        "{destination} is presenting a different host key than before, so Zuse stopped. If you reinstalled or reset that computer, remove the old key with `ssh-keygen -R {host}` and run `{command}` to check the new one. Otherwise someone may be intercepting the connection."
    )]
    ChangedHostKey {
        destination: String,
        host: String,
        command: String,
    },
    #[error("Couldn't reach {destination}: {detail}.")]
    Unreachable { destination: String, detail: String },
    #[error(
        "{destination} doesn't allow SSH port forwarding. Set AllowTcpForwarding yes in its sshd_config, restart sshd, then reconnect."
    )]
    ForwardingDisabled { destination: String },
    #[error(
        "Zuse on {destination} isn't answering. Open Zuse there or run `zuse serve`, then reconnect."
    )]
    NotAnswering { destination: String },
    #[error("{destination} didn't answer in time.")]
    Timeout { destination: String },
    #[error("{0}")]
    Failed(String),
}

/// What to do when there is no `ssh` to run, in this platform's terms.
const MISSING_SSH: &str = if cfg!(windows) {
    "OpenSSH isn't installed on this computer. Add \"OpenSSH Client\" in Settings → System → Optional features, then try again."
} else if cfg!(target_os = "macos") {
    "OpenSSH isn't available on this computer, so Zuse can't connect over SSH."
} else {
    "OpenSSH isn't installed on this computer. Install your distribution's openssh-client package, then try again."
};

impl Ssh {
    /// The `ssh` on PATH, sharing one connection per computer where the platform allows it.
    pub fn system() -> Self {
        let program = if cfg!(windows) { "ssh.exe" } else { "ssh" };
        Self {
            program: PathBuf::from(program),
            control_dir: control_dir(),
        }
    }

    /// A specific program and no connection sharing, for tests.
    pub fn with_program(program: impl Into<PathBuf>) -> Self {
        Self {
            program: program.into(),
            control_dir: None,
        }
    }

    /// The effective `HostName`, `User` and `Port` for `target`, as `ssh -G` reports them.
    /// Reads configuration only; nothing connects.
    pub async fn resolve(&self, target: &SshTarget) -> Result<Resolved, SshError> {
        let mut command = self.command(target);
        command.arg("-G").arg("--").arg(target.destination());
        let output = collect(command, None, Duration::from_secs(5), target).await?;
        if output.status != 0 {
            return Err(classify(target, &output.stderr));
        }
        Ok(Resolved::parse(target, &output.stdout))
    }

    /// Run a POSIX `sh` script on `target`. The script travels on stdin, so neither the remote
    /// login shell's syntax nor quoting matters. A non-zero exit of the script is returned as
    /// output; only `ssh` failing to connect is an error.
    pub async fn run(
        &self,
        target: &SshTarget,
        script: &str,
        timeout: Duration,
    ) -> Result<RemoteOutput, SshError> {
        let mut command = self.command(target);
        command
            .arg("-T")
            .arg("--")
            .arg(target.destination())
            .arg("sh -s");
        let output = collect(command, Some(script), timeout, target).await?;
        // 255 is ssh's own failure; anything else is the script's status.
        if output.status == 255 {
            return Err(classify(target, &output.stderr));
        }
        Ok(output)
    }

    /// A command that joins its stdin and stdout to `host:port` as `target` sees it
    /// (`ssh -W`). The caller pipes a local socket through it.
    pub(crate) fn stdio_forward(&self, target: &SshTarget, host: &str, port: u16) -> Command {
        let mut command = self.command(target);
        command
            .arg("-W")
            .arg(forward_address(host, port))
            .arg("--")
            .arg(target.destination());
        command
    }

    /// `ssh` with the options every call shares.
    fn command(&self, target: &SshTarget) -> Command {
        let mut command = Command::new(&self.program);
        command
            .args(["-o", "BatchMode=yes"])
            .args(["-o", "ConnectTimeout=10"])
            // A dropped network fails a connection in about 45 seconds.
            .args(["-o", "ServerAliveInterval=15"])
            .args(["-o", "ServerAliveCountMax=3"])
            // Zuse supplies its own command or forward; an alias's RemoteCommand, RequestTTY
            // or LocalForward lines must not hijack or collide with it.
            .args(["-o", "RemoteCommand=none"])
            .args(["-o", "RequestTTY=no"])
            .args(["-o", "ClearAllForwardings=yes"])
            .args(["-o", "LogLevel=ERROR"]);
        if let Some(port) = target.port {
            command.arg("-p").arg(port.to_string());
        }
        if let Some(dir) = &self.control_dir {
            // One signed-in connection per computer, reused by every later command and socket.
            command
                .args(["-o", "ControlMaster=auto"])
                .arg("-o")
                .arg(format!("ControlPath={}", dir.join("%C").display()))
                .arg("-o")
                .arg(format!("ControlPersist={CONTROL_PERSIST_SECONDS}"));
        }
        command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        // A desktop app must not flash a console window for every connection.
        #[cfg(windows)]
        command.creation_flags(CREATE_NO_WINDOW);
        command
    }
}

/// What `ssh -G` says it would connect to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Resolved {
    pub hostname: String,
    pub user: Option<String>,
    pub port: u16,
}

impl Resolved {
    fn parse(target: &SshTarget, text: &str) -> Self {
        let value = |key: &str| {
            text.lines().find_map(|line| {
                let (name, value) = line.trim().split_once(' ')?;
                name.eq_ignore_ascii_case(key)
                    .then(|| value.trim().to_owned())
            })
        };
        Self {
            hostname: value("hostname").unwrap_or_else(|| target.host.clone()),
            user: value("user").or_else(|| target.user.clone()),
            port: value("port")
                .and_then(|port| port.parse().ok())
                .or(target.port)
                .unwrap_or(22),
        }
    }

    /// `user@hostname`, with the port when it is not 22.
    pub fn display(&self) -> String {
        SshTarget {
            host: self.hostname.clone(),
            user: self.user.clone(),
            port: Some(self.port),
        }
        .display()
    }
}

fn forward_address(host: &str, port: u16) -> String {
    if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}

/// Spawn, feed stdin, read bounded output and wait, all under one deadline.
async fn collect(
    mut command: Command,
    stdin: Option<&str>,
    timeout: Duration,
    target: &SshTarget,
) -> Result<RemoteOutput, SshError> {
    if stdin.is_some() {
        command.stdin(Stdio::piped());
    }
    let mut child = command.spawn().map_err(|error| match error.kind() {
        std::io::ErrorKind::NotFound => SshError::Missing,
        _ => SshError::Failed(format!("Couldn't start ssh: {error}")),
    })?;
    let input = child.stdin.take();
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let script = stdin.map(str::to_owned);
    let work = async {
        let feed = async {
            if let (Some(mut input), Some(script)) = (input, script) {
                // A host that closes early (wrong shell, refused login) is reported by status.
                let _ = input.write_all(script.as_bytes()).await;
                let _ = input.shutdown().await;
            }
        };
        let ((), stdout, stderr, status) = tokio::join!(
            feed,
            read_bounded(stdout),
            read_bounded(stderr),
            child.wait()
        );
        let status = status
            .map_err(|error| SshError::Failed(format!("ssh stopped unexpectedly: {error}")))?;
        Ok(RemoteOutput {
            stdout,
            stderr,
            // Killed by a signal: report it the way ssh reports its own failures.
            status: status.code().unwrap_or(255),
        })
    };
    match tokio::time::timeout(timeout, work).await {
        Ok(result) => result,
        Err(_) => Err(SshError::Timeout {
            destination: target.display(),
        }),
    }
}

async fn read_bounded(stream: Option<impl AsyncRead + Unpin>) -> String {
    let Some(stream) = stream else {
        return String::new();
    };
    let mut bytes = Vec::new();
    let mut limited = stream.take(MAX_OUTPUT_BYTES as u64);
    let _ = limited.read_to_end(&mut bytes).await;
    // Drain the rest so the process is never blocked on a full pipe.
    let _ = tokio::io::copy(&mut limited.into_inner(), &mut tokio::io::sink()).await;
    String::from_utf8_lossy(&bytes).into_owned()
}

/// Turn ssh's own stderr into an error that says what to do next.
pub(crate) fn classify(target: &SshTarget, stderr: &str) -> SshError {
    let text = stderr.to_ascii_lowercase();
    let destination = target.display();
    let mut terminal = vec!["ssh".to_owned()];
    if let Some(port) = target.port {
        terminal.extend(["-p".to_owned(), port.to_string()]);
    }
    terminal.push(target.destination());
    let command = terminal.join(" ");
    if text.contains("remote host identification has changed")
        || text.contains("host key for") && text.contains("has changed")
    {
        // known_hosts files a non-22 port's key under `[host]:port`.
        let host = match target.port.filter(|port| *port != 22) {
            Some(port) => format!("[{}]:{port}", target.host),
            None => target.host.clone(),
        };
        return SshError::ChangedHostKey {
            destination,
            host,
            command,
        };
    }
    if text.contains("host key verification failed") || text.contains("no host key is known") {
        return SshError::UnknownHostKey {
            destination,
            command,
        };
    }
    if text.contains("permission denied") || text.contains("too many authentication failures") {
        return SshError::Auth {
            destination: target.destination(),
            command,
        };
    }
    // Signed in, but the forward behind a tunnel was refused.
    if text.contains("administratively prohibited") {
        return SshError::ForwardingDisabled { destination };
    }
    if text.contains("session open refused") || text.contains("connect failed") {
        return SshError::NotAnswering { destination };
    }
    const UNREACHABLE: [(&str, &str); 7] = [
        (
            "could not resolve hostname",
            "the host name doesn't resolve",
        ),
        ("name or service not known", "the host name doesn't resolve"),
        (
            "connection refused",
            "nothing accepts SSH connections on that port",
        ),
        ("timed out", "the connection timed out"),
        ("no route to host", "there is no network route to it"),
        ("network is unreachable", "the network is unreachable"),
        ("connection closed by", "it closed the connection"),
    ];
    if let Some((_, detail)) = UNREACHABLE.iter().find(|(needle, _)| text.contains(needle)) {
        return SshError::Unreachable {
            destination,
            detail: (*detail).to_owned(),
        };
    }
    let last = stderr
        .lines()
        .map(str::trim)
        .rfind(|line| !line.is_empty())
        .unwrap_or("SSH could not connect.");
    SshError::Failed(last.chars().take(300).collect())
}

/// A private directory with a path short enough for socket names, or `None` to skip sharing.
fn control_dir() -> Option<PathBuf> {
    #[cfg(unix)]
    {
        // SAFETY: getuid has no preconditions and cannot fail.
        let uid = unsafe { libc::getuid() };
        let bases = [std::env::temp_dir(), PathBuf::from("/tmp")];
        bases
            .iter()
            .map(|base| base.join(format!("zuse-ssh-{uid}")))
            .find(|dir| {
                // ControlPath is parsed as ssh config, where a space ends the value.
                let plain = !dir.to_string_lossy().contains(char::is_whitespace);
                plain
                    && dir.as_os_str().len() <= MAX_CONTROL_DIR_LEN
                    && private_dir(dir, uid).is_ok()
            })
    }
    #[cfg(not(unix))]
    {
        // Win32-OpenSSH has no connection sharing.
        None
    }
}

/// Create `dir` for this user only, or accept it when it already is exactly that. Refuses a
/// symlink or a directory anyone else can reach, so another account cannot hijack a socket.
#[cfg(unix)]
fn private_dir(dir: &Path, uid: u32) -> std::io::Result<()> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt};
    match std::fs::DirBuilder::new().mode(0o700).create(dir) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error),
    }
    let metadata = std::fs::symlink_metadata(dir)?;
    if metadata.file_type().is_dir() && metadata.uid() == uid && metadata.mode() & 0o077 == 0 {
        Ok(())
    } else {
        Err(std::io::Error::other("not a private directory"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target() -> SshTarget {
        SshTarget::parse("me@box:2222").unwrap()
    }

    #[test]
    fn classifies_what_ssh_prints() {
        assert!(matches!(
            classify(&target(), "me@box: Permission denied (publickey)."),
            SshError::Auth { .. }
        ));
        assert!(matches!(
            classify(&target(), "Host key verification failed."),
            SshError::UnknownHostKey { .. }
        ));
        assert!(matches!(
            classify(
                &target(),
                "@@@ WARNING: REMOTE HOST IDENTIFICATION HAS CHANGED! @@@\nHost key verification failed."
            ),
            SshError::ChangedHostKey { .. }
        ));
        assert_eq!(
            classify(
                &target(),
                "ssh: Could not resolve hostname box: nodename nor servname provided"
            ),
            SshError::Unreachable {
                destination: "me@box:2222".into(),
                detail: "the host name doesn't resolve".into()
            }
        );
        assert!(matches!(
            classify(
                &target(),
                "Stdio forwarding request failed: Session open refused by peer"
            ),
            SshError::NotAnswering { .. }
        ));
        assert!(matches!(
            classify(
                &target(),
                "channel 0: open failed: administratively prohibited: open failed"
            ),
            SshError::ForwardingDisabled { .. }
        ));
        assert_eq!(
            classify(&target(), "kex_exchange_identification: weird\n\n"),
            SshError::Failed("kex_exchange_identification: weird".into())
        );
    }

    #[test]
    fn host_key_guidance_names_the_exact_command() {
        let message = classify(&target(), "Host key verification failed.").to_string();
        assert!(message.contains("`ssh -p 2222 me@box`"), "{message}");
        let changed = classify(&target(), "REMOTE HOST IDENTIFICATION HAS CHANGED").to_string();
        assert!(changed.contains("`ssh-keygen -R [box]:2222`"), "{changed}");
        let auth = classify(&target(), "Permission denied (publickey).").to_string();
        assert!(auth.contains("`ssh -p 2222 me@box`"), "{auth}");
    }

    #[test]
    fn resolves_ssh_g_output() {
        let alias = SshTarget::parse("devbox").unwrap();
        let resolved = Resolved::parse(&alias, "user root\nhostname 10.0.0.4\nport 2200\n");
        assert_eq!(resolved.display(), "root@10.0.0.4:2200");
        assert_eq!(Resolved::parse(&alias, "").display(), "devbox");
    }

    #[test]
    fn forwards_bracket_ipv6() {
        assert_eq!(forward_address("::1", 27656), "[::1]:27656");
        assert_eq!(forward_address("127.0.0.1", 27656), "127.0.0.1:27656");
    }

    #[cfg(unix)]
    #[test]
    fn refuses_a_shared_control_directory() {
        use std::os::unix::fs::PermissionsExt;
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("shared");
        std::fs::create_dir(&dir).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o777)).unwrap();
        // SAFETY: getuid has no preconditions.
        let uid = unsafe { libc::getuid() };
        assert!(private_dir(&dir, uid).is_err());
        let fresh = root.path().join("fresh");
        assert!(private_dir(&fresh, uid).is_ok());
        assert!(private_dir(&fresh, uid).is_ok());
    }
}
