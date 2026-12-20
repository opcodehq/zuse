//! A selected computer's existing authenticated SSH transport carries both the
//! viewer handshake and the loopback video stream. Dropping the view kills SSH.
use std::{net::TcpListener, process::Stdio, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, BufReader},
    process::{Child, Command},
};

/// The guest command the viewer attaches with. Images built before Desktop
/// don't have it; the shell then exits 127 (command not found).
const ATTACH: &str = "/usr/local/bin/zuse-monitor attach-control";

pub(super) struct Connection {
    _transport: Transport,
    pub(super) url: String,
}

enum Transport {
    /// Direct raw-binary proxy over the existing cloud gateway WebSocket.
    Direct {
        _client: zuse_rpc::RpcClient,
        _subscription: zuse_rpc::RpcSubscription,
    },
    /// Legacy fallback over `ssh -L` -> `zuse ssh-proxy`.
    Ssh(Child),
}

/// Outcome of attempting the direct binary Poof transport before falling back to SSH.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum DirectError {
    /// Guest has no `zuse-monitor` installed.
    Missing,
    /// Guest runtime predates direct binary Poof (`PoofAttach`); fall back to SSH.
    Unsupported,
    /// Direct binary Poof failed on a capable guest.
    Failed(AttachError),
}

/// Why the desktop did not attach.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::shell) enum AttachError {
    /// This computer's image has no `zuse-monitor`.
    Missing,
    /// SSH itself failed: no connection, or the key or host key was refused.
    Ssh,
    /// The handshake didn't arrive in time.
    Timeout,
    /// `zuse-monitor` ran but the desktop didn't start.
    Failed,
}

impl AttachError {
    /// One plain sentence for the Desktop pane.
    pub(in crate::shell) fn message(&self) -> &'static str {
        match self {
            Self::Missing => "Desktop isn't on this computer yet.",
            Self::Ssh => "Couldn't connect to the computer over SSH.",
            Self::Timeout => "The desktop took too long to start.",
            Self::Failed => "The desktop couldn't start on this computer.",
        }
    }
}

/// Map how `ssh … zuse-monitor attach-control` ended to an [`AttachError`].
/// `ssh` exits 255 for its own failures and otherwise with the remote
/// command's status; a shell that can't find the command exits 127, or 126
/// when it isn't executable.
pub(in crate::shell) fn classify(exit: Option<i32>, stderr: &str) -> AttachError {
    let stderr = stderr.to_ascii_lowercase();
    let not_found = stderr.contains("zuse-monitor")
        && (stderr.contains("not found") || stderr.contains("no such file"));
    match exit {
        Some(127 | 126) => AttachError::Missing,
        _ if not_found => AttachError::Missing,
        Some(255) => AttachError::Ssh,
        _ => AttachError::Failed,
    }
}

impl Connection {
    /// Try opening Poof directly over the cloud gateway's raw binary channel,
    /// bypassing `ssh`, `sshd`, `zuse ssh-proxy`, Base64/JSON, and Python
    /// `control.py` on video frames.
    pub(super) async fn open_direct(
        ipc_port: u16,
        workspace: &str,
        subject: &str,
        organization: Option<&str>,
    ) -> Result<Self, DirectError> {
        let client = zuse_rpc::connect_ws(&format!("ws://127.0.0.1:{ipc_port}"))
            .await
            .map_err(|_| DirectError::Unsupported)?;
        let params = serde_json::json!({
            "workspaceId": workspace,
            "expectedAccountId": subject,
            "expectedOrganizationId": organization,
        });
        let mut subscription = match tokio::time::timeout(
            Duration::from_secs(45),
            client.subscribe_checked(zuse_rpc::methods::CLOUD_POOF_OPEN, params),
        )
        .await
        {
            Err(_) => return Err(DirectError::Failed(AttachError::Timeout)),
            Ok(Ok(sub)) => sub,
            Ok(Err(zuse_rpc::RpcError::Capability(code))) if code == "poof_missing" => {
                return Err(DirectError::Missing);
            }
            Ok(Err(zuse_rpc::RpcError::Capability(code))) if code == "poof_direct_unsupported" => {
                return Err(DirectError::Unsupported);
            }
            Ok(Err(zuse_rpc::RpcError::UnknownMethod(_))) => {
                return Err(DirectError::Unsupported);
            }
            Ok(Err(zuse_rpc::RpcError::Failed(msg)))
                if msg.contains("Unknown method") || msg.contains("PoofAttach") =>
            {
                return Err(DirectError::Unsupported);
            }
            Ok(Err(_)) => return Err(DirectError::Unsupported),
        };
        let first = tokio::time::timeout(Duration::from_secs(5), subscription.recv())
            .await
            .map_err(|_| DirectError::Failed(AttachError::Timeout))?
            .ok_or(DirectError::Failed(AttachError::Failed))?;
        let url = first["url"]
            .as_str()
            .filter(|u| u.starts_with("http://127.0.0.1:"))
            .ok_or(DirectError::Failed(AttachError::Failed))?
            .to_owned();
        Ok(Self {
            _transport: Transport::Direct {
                _client: client,
                _subscription: subscription,
            },
            url,
        })
    }

    pub(super) async fn open(host: &str) -> Result<Self, AttachError> {
        let port = TcpListener::bind(("127.0.0.1", 0))
            .and_then(|listener| listener.local_addr())
            .map_err(|_| AttachError::Failed)?
            .port();
        let forward = format!("127.0.0.1:{port}:127.0.0.1:6912");
        let mut ssh = Command::new("ssh")
            .args([
                "-T",
                "-o",
                "BatchMode=yes",
                "-o",
                "StrictHostKeyChecking=yes",
                "-o",
                "ExitOnForwardFailure=yes",
                "-o",
                "ControlMaster=no",
                "-S",
                "none",
                "-L",
                &forward,
                "--",
                host,
                ATTACH,
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(|_| AttachError::Ssh)?;
        let output = ssh.stdout.take().ok_or(AttachError::Failed)?;
        let errors = ssh.stderr.take();
        let mut token = String::new();
        let read = tokio::time::timeout(
            Duration::from_secs(45),
            BufReader::new(output.take(64)).read_line(&mut token),
        )
        .await;
        if read.is_err() {
            return Err(AttachError::Timeout);
        }
        let token = token.trim_end();
        if token.len() != 43
            || !token
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        {
            // The remote side ended without a handshake: its status and
            // first error lines say whether the monitor exists at all.
            let mut stderr = String::new();
            if let Some(errors) = errors {
                let _ = tokio::time::timeout(
                    Duration::from_secs(2),
                    errors.take(4096).read_to_string(&mut stderr),
                )
                .await;
            }
            let exit = tokio::time::timeout(Duration::from_secs(2), ssh.wait())
                .await
                .ok()
                .and_then(Result::ok)
                .and_then(|status| status.code());
            return Err(classify(exit, &stderr));
        }
        // Keep draining SSH's diagnostics so a full pipe never stalls it.
        if let Some(mut errors) = errors {
            tokio::spawn(async move {
                let _ = tokio::io::copy(&mut errors, &mut tokio::io::sink()).await;
            });
        }
        Ok(Self {
            _transport: Transport::Ssh(ssh),
            url: format!("http://127.0.0.1:{port}/#{token}"),
        })
    }
}
