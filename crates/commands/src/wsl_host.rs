//! `zuse wsl-host`: the engine the Windows app runs inside a WSL
//! distribution.
//!
//! The app starts it through `wsl.exe` and speaks the engine's RPC over its
//! stdin and stdout, one frame per line, after the line
//! [`zuse_wsl::HOST_READY`]. It runs the distribution's own profile (the one
//! `zuse serve` uses there) and ends when stdin closes. When an engine
//! already runs that profile it passes the frames on to it instead: a second
//! connection of the same app, or a `zuse serve` somebody started.
//!
//! With `--hold` it answers nothing itself and only runs the engine. An app
//! whose own engine this is opens one of those first: a connection that
//! carries requests ends when the account signs out, and the engine must not
//! end with it.
use crate::serve::{IpcPortRecord, bind_ipc, identify_engine, recorded_ipc_port};
use anyhow::Context;
use std::fs::File;
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::time::{Duration, Instant};
use tokio::sync::mpsc;
use zuse_engine::{Engine, InstanceLock, runtime_host::NativeRuntimeHost};

/// How long an engine that is stopping, or starting, may hold the profile.
const PROFILE_WAIT: Duration = Duration::from_secs(45);
/// `zuse headless` doesn't record its port; ask the usual one after this.
const UNRECORDED_AFTER: Duration = Duration::from_secs(3);

type Frames = (mpsc::Sender<String>, mpsc::Receiver<String>);

pub(crate) fn main(session: &str, hold: bool, ipc_port: Option<u16>) -> anyhow::Result<()> {
    // SAFETY: no thread but this one uses the environment yet.
    unsafe { zuse_providers::shell_env::set_windows_dirs_aside() };
    let (input, output) = take_stdio()?;
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .thread_stack_size(zuse_engine::RUNTIME_STACK_SIZE)
        .enable_all()
        .build()?;
    let result = runtime.block_on(host(session, hold, ipc_port, input, output));
    // The thread reading stdin may still wait there; never wait for it.
    runtime.shutdown_background();
    result
}

/// Keep stdin and stdout for frames alone: anything else that prints, here
/// or in a child, goes to stderr, and children read nothing from the app.
fn take_stdio() -> anyhow::Result<(File, File)> {
    use std::os::fd::{AsRawFd, FromRawFd};
    let keep = |fd: i32| -> std::io::Result<File> {
        // SAFETY: F_DUPFD_CLOEXEC returns a new descriptor nobody else owns.
        let copy = unsafe { libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 3) };
        if copy < 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(unsafe { File::from_raw_fd(copy) })
    };
    let replace = |with: i32, fd: i32| -> std::io::Result<()> {
        // SAFETY: both are open descriptors of this process.
        if unsafe { libc::dup2(with, fd) } < 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(())
    };
    let input = keep(libc::STDIN_FILENO).context("stdin is closed")?;
    let output = keep(libc::STDOUT_FILENO).context("stdout is closed")?;
    replace(File::open("/dev/null")?.as_raw_fd(), libc::STDIN_FILENO)?;
    replace(libc::STDERR_FILENO, libc::STDOUT_FILENO)?;
    Ok((input, output))
}

/// Carry lines between the two files and channels, on threads of their own:
/// what `wsl.exe` hands over is not always a pipe tokio can poll.
fn frames(input: File, mut output: File) -> std::io::Result<Frames> {
    let (requests, inbound) = mpsc::channel(256);
    let (out, mut replies) = mpsc::channel::<String>(256);
    std::thread::Builder::new()
        .name("wsl-host-in".into())
        .spawn(move || {
            for line in BufReader::new(input).lines() {
                let Ok(line) = line else { return };
                if requests.blocking_send(line).is_err() {
                    return;
                }
            }
        })?;
    std::thread::Builder::new()
        .name("wsl-host-out".into())
        .spawn(move || {
            while let Some(mut frame) = replies.blocking_recv() {
                frame.push('\n');
                if output.write_all(frame.as_bytes()).is_err() {
                    return;
                }
            }
        })?;
    Ok((out, inbound))
}

async fn host(
    session: &str,
    hold: bool,
    ipc_port: Option<u16>,
    input: File,
    output: File,
) -> anyhow::Result<()> {
    let data_dir = crate::paths::default_data_dir().context("HOME is not set")?;
    std::fs::create_dir_all(&data_dir).context("Couldn't create Zuse's data folder")?;
    let data_dir = std::fs::canonicalize(data_dir)?;
    let started = Instant::now();
    loop {
        let error = match InstanceLock::acquire(&data_dir) {
            Ok(lock) => {
                return run_engine(session, hold, ipc_port, &data_dir, lock, input, output).await;
            }
            Err(error) => error,
        };
        if InstanceLock::holder(&data_dir).is_some() {
            let port = recorded_ipc_port(&data_dir).or_else(|| {
                (started.elapsed() > UNRECORDED_AFTER)
                    .then(|| ipc_port.unwrap_or(crate::DEFAULT_IPC_PORT))
            });
            if let Some(port) = port {
                match identify_engine(&data_dir, port).await {
                    Ok(_) => return join_engine(port, input, output).await,
                    Err(error) => tracing::info!(%error, port, "the running engine didn't answer"),
                }
            }
        }
        if started.elapsed() > PROFILE_WAIT {
            return Err(error.into());
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

async fn ready(out: &mpsc::Sender<String>) -> anyhow::Result<()> {
    out.send(zuse_wsl::HOST_READY.to_owned())
        .await
        .context("The app went away")
}

async fn run_engine(
    session: &str,
    hold: bool,
    requested_port: Option<u16>,
    data_dir: &Path,
    lock: InstanceLock,
    input: File,
    output: File,
) -> anyhow::Result<()> {
    let ipc = bind_ipc(requested_port, crate::DEFAULT_IPC_PORT)
        .await
        .context("Couldn't open the engine's local port")?;
    let ipc_port = ipc.local_addr()?.port();
    let mut config = crate::config::engine_config(ipc_port);
    config.data_dir = data_dir.to_owned();
    let auth = Engine::build_auth(&config).await;
    let profile = Engine::resolve_profile(&config)?;
    let runtime = Engine::assemble_runtime_with_lock(&config, auth.clone(), profile, lock).await?;
    let host = NativeRuntimeHost::new_in_session(config, auth, runtime, Some(session)).await?;
    let ipc_task = tokio::spawn(zuse_rpc::serve_ws_listener(ipc, host.clone()));
    let served = async {
        let record = IpcPortRecord::publish(data_dir, ipc_port)?;
        let (out, mut inbound) = frames(input, output)?;
        ready(&out).await?;
        let connection = async {
            if hold {
                while inbound.recv().await.is_some() {}
            } else {
                zuse_rpc::serve_connection(host.clone(), out, inbound).await;
            }
        };
        tokio::select! {
            _ = connection => {}
            _ = asked_to_stop() => {}
        }
        // Before the engine stops, so the app's next connection waits for
        // the profile instead of joining an engine on its way out.
        drop(record);
        anyhow::Ok(())
    }
    .await;
    ipc_task.abort();
    host.shutdown().await;
    served
}

/// `wsl --shutdown` and `wsl --terminate` end the distribution's processes.
async fn asked_to_stop() {
    use tokio::signal::unix::{SignalKind, signal};
    let (Ok(mut terminate), Ok(mut hangup), Ok(mut interrupt)) = (
        signal(SignalKind::terminate()),
        signal(SignalKind::hangup()),
        signal(SignalKind::interrupt()),
    ) else {
        return std::future::pending().await;
    };
    tokio::select! {
        _ = terminate.recv() => {}
        _ = hangup.recv() => {}
        _ = interrupt.recv() => {}
    }
}

async fn join_engine(port: u16, input: File, output: File) -> anyhow::Result<()> {
    let (outgoing, mut incoming) =
        zuse_rpc::connect_ws_frames(&format!("ws://127.0.0.1:{port}")).await?;
    let (out, mut inbound) = frames(input, output)?;
    ready(&out).await?;
    let requests = async {
        while let Some(frame) = inbound.recv().await {
            if outgoing.send(frame).await.is_err() {
                return;
            }
        }
    };
    let replies = async {
        while let Some(frame) = incoming.recv().await {
            if out.send(frame).await.is_err() {
                return;
            }
        }
    };
    tokio::select! {
        _ = requests => {}
        _ = replies => {}
    }
    Ok(())
}
