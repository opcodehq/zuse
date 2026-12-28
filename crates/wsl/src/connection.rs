//! One connection to the engine in a distribution: a process whose stdin and
//! stdout carry RPC frames, one per line.
use crate::install::{Bundle, install, spawn_error};
use crate::{Error, Launcher, failure, tail};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use zuse_rpc::reconnect::Channel;

/// The line the host prints once its engine answers. Anything before it is
/// WSL's own and not a frame.
pub const HOST_READY: &str = "zuse-wsl-host ready 1";

/// Starting the distribution and then the engine, which may first bring its
/// data up to date.
const START_TIMEOUT: Duration = Duration::from_secs(120);
/// How long the engine gets to finish its writes after its stdin closed.
const STOP_TIMEOUT: Duration = Duration::from_secs(15);
/// `env` and shells answer this for a program that is not there.
const NOT_FOUND: i32 = 127;
const KEPT_OUTPUT: usize = 8 * 1024;

/// Open the engine in `distro`, installing it first when it is missing.
///
/// `session` names one run of the app: an engine that has to be started again
/// for the same session answers as the same runtime, so a connection that
/// dropped continues instead of asking to be opened again.
pub async fn connect(
    launcher: &Launcher,
    distro: &str,
    bundle: &Bundle,
    session: &str,
) -> Result<Channel, Error> {
    open(launcher, distro, bundle, &["--session", session]).await
}

/// Run the engine in `distro` until the returned channel is dropped, for
/// every [`connect`] made meanwhile. The channel itself carries nothing.
pub async fn hold(
    launcher: &Launcher,
    distro: &str,
    bundle: &Bundle,
    session: &str,
) -> Result<Channel, Error> {
    open(launcher, distro, bundle, &["--session", session, "--hold"]).await
}

async fn open(
    launcher: &Launcher,
    distro: &str,
    bundle: &Bundle,
    options: &[&str],
) -> Result<Channel, Error> {
    // Straight to the engine: it is there every time but the first.
    match start(launcher, distro, bundle, options).await? {
        Started::Running(channel) => return Ok(channel),
        Started::Missing => install(launcher, distro, bundle).await?,
    }
    match start(launcher, distro, bundle, options).await? {
        Started::Running(channel) => Ok(channel),
        // It ran when it was installed, so its loader and libraries are fine.
        Started::Missing => Err(failure(distro, "the engine is missing after installing it")),
    }
}

enum Started {
    Running(Channel),
    Missing,
}

async fn start(
    launcher: &Launcher,
    distro: &str,
    bundle: &Bundle,
    options: &[&str],
) -> Result<Started, Error> {
    let program = bundle.program();
    // The administrator's rules for this computer hold inside it too.
    let policy = zuse_policy::Policy::machine()
        .handover()
        .map(|(name, value)| format!("{name}={value}"));
    let command: Vec<&str> = std::iter::once("env")
        .chain(policy.as_deref())
        .chain([program.as_str(), "wsl-host"])
        .chain(options.iter().copied())
        .collect();
    let mut child = launcher
        .exec(distro, &command)
        .stdin(Stdio::piped())
        .spawn()
        .map_err(spawn_error)?;
    let stdin = child.stdin.take().expect("stdin is piped");
    let mut stdout = BufReader::new(child.stdout.take().expect("stdout is piped"));
    let stderr = child.stderr.take().expect("stderr is piped");
    // Read for as long as the engine runs, or it blocks on a full pipe.
    let said = Arc::new(Mutex::new(Vec::new()));
    let keep = said.clone();
    let mut errors = tokio::spawn(async move {
        let mut stderr = stderr;
        let mut buffer = [0; 4096];
        while let Ok(read @ 1..) = stderr.read(&mut buffer).await {
            let mut kept = keep.lock().unwrap_or_else(|e| e.into_inner());
            kept.extend_from_slice(&buffer[..read]);
            let extra = kept.len().saturating_sub(KEPT_OUTPUT);
            kept.drain(..extra);
        }
    });
    let mut noise = Vec::new();
    let ready = tokio::time::timeout(START_TIMEOUT, async {
        let mut line = Vec::new();
        loop {
            line.clear();
            if !matches!(stdout.read_until(b'\n', &mut line).await, Ok(1..)) {
                return false;
            }
            if line.trim_ascii() == HOST_READY.as_bytes() {
                return true;
            }
            if noise.len() < KEPT_OUTPUT {
                noise.extend_from_slice(&line);
            }
        }
    })
    .await;
    match ready {
        Ok(true) => Ok(Started::Running(carry(child, stdin, stdout))),
        Ok(false) => {
            let status = tokio::time::timeout(STOP_TIMEOUT, child.wait()).await;
            let _ = tokio::time::timeout(Duration::from_secs(1), &mut errors).await;
            if matches!(&status, Ok(Ok(status)) if status.code() == Some(NOT_FOUND)) {
                return Ok(Started::Missing);
            }
            let mut output = tail(&said.lock().unwrap_or_else(|e| e.into_inner()));
            if output.is_empty() {
                output = tail(&noise);
            }
            Err(failure(distro, &output))
        }
        Err(_) => Err(Error::Unreachable(format!(
            "{distro} took too long to start Zuse."
        ))),
    }
}

/// Move frames between the process and the RPC client until either is done.
fn carry(mut child: Child, stdin: ChildStdin, mut stdout: BufReader<ChildStdout>) -> Channel {
    let (outgoing, mut requests) = mpsc::channel::<String>(256);
    let (replies, incoming) = mpsc::channel::<String>(256);
    let closed = CancellationToken::new();
    let ended = closed.clone();
    let write = async move {
        let mut stdin = stdin;
        while let Some(mut frame) = requests.recv().await {
            frame.push('\n');
            if stdin.write_all(frame.as_bytes()).await.is_err() || stdin.flush().await.is_err() {
                break;
            }
        }
    };
    let finished = closed.clone();
    let read = async move {
        let mut wanted = true;
        let mut line = Vec::new();
        loop {
            line.clear();
            if !matches!(stdout.read_until(b'\n', &mut line).await, Ok(1..)) {
                break;
            }
            // Keep reading once nobody listens, so a stopping engine never
            // blocks on a full pipe.
            if wanted {
                let frame = String::from_utf8_lossy(line.trim_ascii()).into_owned();
                wanted = frame.is_empty() || replies.send(frame).await.is_ok();
            }
        }
        finished.cancel();
    };
    tokio::spawn(async move {
        let mut read = tokio::spawn(read);
        // Either way stdin closes here, which asks the engine to stop.
        tokio::select! {
            _ = write => {}
            _ = ended.cancelled() => {}
        }
        if tokio::time::timeout(STOP_TIMEOUT, &mut read).await.is_err() {
            tracing::warn!("the engine in WSL didn't stop in time; ending it");
        }
        let _ = child.start_kill();
        let _ = child.wait().await;
        read.abort();
    });
    Channel {
        outgoing,
        incoming,
        closed,
        engine_info: None,
    }
}
