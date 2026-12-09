//! Restarts only explicit, revisioned preview commands; never terminal history.
use crate::Authority;
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, VecDeque},
    fs::File,
    path::{Component, Path, PathBuf},
    process::Stdio,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    io::{AsyncRead, AsyncReadExt},
    process::{Child, Command},
    sync::watch,
    time::Instant,
};
use tokio_util::sync::CancellationToken;
use zuse_engine::EngineCore;
use zuse_protocol::cloud::CloudRuntimeBootstrap;

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct Service {
    id: String,
    #[serde(alias = "port")]
    app_port: u16,
    start_command: String,
    relative_cwd: String,
    revision: i64,
}
#[derive(Deserialize)]
struct Config {
    services: Vec<Service>,
}
struct Entry {
    config: Service,
    process: Option<OwnedProcess>,
    attempts: u32,
    retry_at: Instant,
}
struct OwnedProcess {
    child: Child,
    pid: u32,
    readers: Vec<tokio::task::JoinHandle<()>>,
    _logs: Arc<Mutex<VecDeque<u8>>>,
}
impl OwnedProcess {
    async fn stop(&mut self) {
        unsafe {
            libc::kill(-(self.pid as i32), libc::SIGTERM);
        }
        let _ = tokio::time::timeout(Duration::from_millis(500), self.child.wait()).await;
        unsafe {
            libc::kill(-(self.pid as i32), libc::SIGKILL);
        }
        let _ = self.child.wait().await;
        for reader in self.readers.drain(..) {
            reader.abort();
            let _ = reader.await;
        }
        self.pid = 0;
    }
}
impl Drop for OwnedProcess {
    fn drop(&mut self) {
        if self.pid != 0 {
            unsafe {
                libc::kill(-(self.pid as i32), libc::SIGKILL);
            }
        }
        for reader in &self.readers {
            reader.abort();
        }
    }
}
fn cwd(root: &Path, relative: &str) -> Result<File> {
    let relative = if relative.is_empty() { "." } else { relative };
    ensure!(
        !relative.is_empty()
            && (relative == "."
                || Path::new(relative)
                    .components()
                    .all(|c| matches!(c, Component::Normal(_)))),
        "Preview startup directory must stay inside the checkout"
    );
    let file = crate::publications::open_beneath(
        root,
        if relative == "." {
            Path::new("")
        } else {
            Path::new(relative)
        },
    )?;
    ensure!(
        file.metadata()?.is_dir(),
        "Preview startup directory is unavailable"
    );
    Ok(file)
}
fn spawn(
    root: &Path,
    config: &Service,
    environment: &BTreeMap<String, zeroize::Zeroizing<String>>,
) -> Result<OwnedProcess> {
    use std::os::fd::AsRawFd;
    ensure!(
        !config.start_command.trim().is_empty()
            && config.start_command.len() <= 8192
            && !config.start_command.contains('\0'),
        "Preview startup command is invalid"
    );
    let directory = cwd(root, &config.relative_cwd)?;
    let home = std::env::var_os("HOME").unwrap_or_else(|| "/home/zuse".into());
    let mut command = Command::new("/bin/bash");
    command
        .args(["--noprofile", "--norc", "-c", &config.start_command])
        .env_clear()
        .env("HOME", &home)
        .env(
            "PATH",
            format!(
                "{}/.local/bin:/usr/local/bin:/usr/bin:/bin",
                Path::new(&home).display()
            ),
        )
        .env("LANG", "C.UTF-8")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .process_group(0);
    for (name, value) in environment {
        if !name.starts_with("ZUSE_")
            && !name.starts_with("LD_")
            && !matches!(name.as_str(), "BASH_ENV" | "ENV")
        {
            command.env(name, value.as_str());
        }
    }
    unsafe {
        command.pre_exec(move || {
            if libc::fchdir(directory.as_raw_fd()) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut child = command
        .spawn()
        .context("Preview startup command could not start")?;
    let pid = child
        .id()
        .context("Preview startup process is unavailable")?;
    let logs = Arc::new(Mutex::new(VecDeque::new()));
    let readers = vec![
        tokio::spawn(drain(child.stdout.take().unwrap(), logs.clone())),
        tokio::spawn(drain(child.stderr.take().unwrap(), logs.clone())),
    ];
    Ok(OwnedProcess {
        child,
        pid,
        readers,
        _logs: logs,
    })
}
async fn drain(mut stream: impl AsyncRead + Unpin, logs: Arc<Mutex<VecDeque<u8>>>) {
    let mut bytes = [0; 4096];
    while let Ok(count) = stream.read(&mut bytes).await {
        if count == 0 {
            break;
        }
        let mut tail = logs.lock().unwrap();
        tail.extend(&bytes[..count]);
        while tail.len() > 16 * 1024 {
            tail.pop_front();
        }
    }
}
async fn listening(port: u16) -> bool {
    if port == 0 {
        return false;
    }
    matches!(
        tokio::time::timeout(
            Duration::from_millis(200),
            tokio::net::TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, port))
        )
        .await,
        Ok(Ok(_))
    )
}
async fn stop_all(entries: &mut BTreeMap<String, Entry>) {
    let processes: Vec<_> = entries
        .values_mut()
        .filter_map(|entry| entry.process.take())
        .collect();
    futures::future::join_all(
        processes
            .into_iter()
            .map(|mut process| async move { process.stop().await }),
    )
    .await;
}

pub async fn run(
    core: Arc<EngineCore>,
    authority: Authority,
    credentials: watch::Receiver<CloudRuntimeBootstrap>,
    checkout: PathBuf,
    stop: CancellationToken,
) -> Result<()> {
    let initial = credentials.borrow().clone();
    let identity = (
        initial.workspace_id,
        initial.zuse_account_id,
        initial.runtime_generation,
    );
    let checkout = checkout.canonicalize()?;
    let mut entries = BTreeMap::<String, Entry>::new();
    let mut last_authority = Instant::now();
    let mut timer = tokio::time::interval(Duration::from_secs(5));
    timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut next_poll = Instant::now();
    loop {
        tokio::select! { biased;
            _ = stop.cancelled() => break,
            _ = tokio::time::sleep_until(last_authority + Duration::from_secs(60)), if entries.values().any(|entry| entry.process.is_some()) => { stop_all(&mut entries).await; continue; },
            _ = timer.tick() => {}
        }
        let boot = credentials.borrow().clone();
        if credentials.has_changed().is_err()
            || (
                boot.workspace_id.clone(),
                boot.zuse_account_id.clone(),
                boot.runtime_generation,
            ) != identity
            || boot.runtime_credential_expires_at <= crate::now_ms()
        {
            break;
        }
        if Instant::now() >= next_poll {
            next_poll = Instant::now() + Duration::from_secs(20);
            let fetch = authority.get(
                &boot.workspace_id,
                &["runtime", "previews", "startup"],
                &boot.runtime_credential,
            );
            let response = tokio::select! { biased;
                _ = stop.cancelled() => break,
                _ = tokio::time::sleep_until(last_authority + Duration::from_secs(60)), if entries.values().any(|entry| entry.process.is_some()) => { stop_all(&mut entries).await; Err(anyhow::anyhow!("Preview startup authority lease expired")) },
                value = fetch => value
            };
            if response
                .as_ref()
                .err()
                .and_then(|error| error.downcast_ref::<crate::authority::Failure>())
                .is_some_and(|failure| !failure.retryable)
            {
                break;
            }
            if let Ok(config) =
                response.and_then(|value| Ok(serde_json::from_value::<Config>(value)?))
            {
                if config.services.len() <= 128
                    && config
                        .services
                        .iter()
                        .all(|s| !s.id.is_empty() && s.app_port > 0 && s.revision > 0)
                {
                    last_authority = Instant::now();
                    let active: std::collections::BTreeSet<_> =
                        config.services.iter().map(|s| s.id.clone()).collect();
                    let removed: Vec<_> = entries
                        .keys()
                        .filter(|id| !active.contains(*id))
                        .cloned()
                        .collect();
                    for id in removed {
                        if let Some(mut entry) = entries.remove(&id) {
                            if let Some(mut process) = entry.process.take() {
                                process.stop().await;
                            }
                        }
                    }
                    for service in config.services {
                        if entries
                            .get(&service.id)
                            .is_some_and(|entry| entry.config == service)
                        {
                            continue;
                        }
                        if let Some(mut previous) = entries.remove(&service.id) {
                            if let Some(mut process) = previous.process.take() {
                                process.stop().await;
                            }
                        }
                        entries.insert(
                            service.id.clone(),
                            Entry {
                                config: service,
                                process: None,
                                attempts: 0,
                                retry_at: Instant::now(),
                            },
                        );
                    }
                }
            }
        }
        if last_authority.elapsed() >= Duration::from_secs(60) {
            stop_all(&mut entries).await;
            continue;
        }
        let services = core.previews.catalog().local_services();
        for entry in entries.values_mut() {
            if stop.is_cancelled() || last_authority.elapsed() >= Duration::from_secs(60) {
                break;
            }
            if let Some(process) = entry.process.as_mut() {
                if matches!(process.child.try_wait(), Ok(None)) {
                    continue;
                }
                let mut process = entry.process.take().unwrap();
                process.stop().await;
                entry.retry_at = Instant::now()
                    + Duration::from_secs((5 * (1u64 << entry.attempts.min(4))).min(60));
                core.previews.catalog().set_cloud_error(&entry.config.id, Some("Configured preview command exited; retrying. Check the app's startup command.".into()));
            }
            if entry.attempts >= 5 {
                core.previews.catalog().set_cloud_error(&entry.config.id, Some("Preview command stopped after five starts. Correct the command and save a new startup configuration.".into()));
                continue;
            }
            if Instant::now() < entry.retry_at
                || services.iter().any(|service| service.id == entry.config.id)
                || listening(entry.config.app_port).await
            {
                continue;
            }
            entry.attempts += 1;
            match spawn(&checkout, &entry.config, &core.terminals.host_environment()) {
                Ok(process) => {
                    entry.process = Some(process);
                    core.previews
                        .catalog()
                        .set_cloud_error(&entry.config.id, None);
                }
                Err(_) => {
                    entry.retry_at = Instant::now() + Duration::from_secs(60);
                    core.previews.catalog().set_cloud_error(&entry.config.id, Some("Preview startup failed. Check the configured command and checkout directory.".into()));
                }
            }
        }
    }
    stop_all(&mut entries).await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn service(command: &str) -> Service {
        Service {
            id: "app".into(),
            app_port: 5173,
            start_command: command.into(),
            relative_cwd: "app".into(),
            revision: 1,
        }
    }
    async fn wait_file(path: &Path) {
        tokio::time::timeout(Duration::from_secs(3), async {
            while !path.exists() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
    }
    #[tokio::test]
    async fn explicit_process_uses_selected_cwd_workload_environment_and_owned_group_cleanup() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join("app")).unwrap();
        let config = service(
            "pwd > cwd.txt; printf '%s:%s' \"$APP_VALUE\" \"${ZUSE_RUNTIME_CREDENTIAL-unset}\" > env.txt; sleep 300 & echo $! > child.pid; wait",
        );
        let environment = BTreeMap::from([
            (
                "APP_VALUE".into(),
                zeroize::Zeroizing::new("workload".into()),
            ),
            (
                "ZUSE_RUNTIME_CREDENTIAL".into(),
                zeroize::Zeroizing::new("private".into()),
            ),
        ]);
        let mut process = spawn(root.path(), &config, &environment).unwrap();
        wait_file(&root.path().join("app/child.pid")).await;
        assert_eq!(
            std::fs::read_to_string(root.path().join("app/cwd.txt"))
                .unwrap()
                .trim(),
            root.path().join("app").to_str().unwrap()
        );
        assert_eq!(
            std::fs::read_to_string(root.path().join("app/env.txt")).unwrap(),
            "workload:unset"
        );
        let child: i32 = std::fs::read_to_string(root.path().join("app/child.pid"))
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        process.stop().await;
        assert!(process.child.try_wait().unwrap().is_some());
        tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                let dead = std::fs::read_to_string(format!("/proc/{child}/stat"))
                    .map(|s| {
                        s.rsplit_once(") ")
                            .is_some_and(|(_, fields)| fields.starts_with("Z "))
                    })
                    .unwrap_or(true);
                if dead {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
    }
    #[tokio::test]
    async fn startup_cwd_cannot_escape_or_follow_symlinks() {
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(outside.path(), root.path().join("link")).unwrap();
        for relative in ["..", "../outside", "/tmp", "link", "link/nested"] {
            let mut config = service("touch escaped");
            config.relative_cwd = relative.into();
            assert!(
                spawn(root.path(), &config, &BTreeMap::new()).is_err(),
                "{relative}"
            );
        }
        assert!(!outside.path().join("escaped").exists());
    }
    #[tokio::test(start_paused = true)]
    async fn executor_avoids_duplicates_retries_after_exit_and_stops_on_cancellation() {
        use axum::{Json, Router, routing::get};
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join("app")).unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let service = serde_json::json!({"id":"app","port":5173,"startCommand":"echo $$ > parent.pid; echo started >> starts; sleep 300","relativeCwd":"app","revision":1});
        let app = Router::new().route(
            "/v1/cloud/workspaces/workspace/runtime/previews/startup",
            get(move || {
                let service = service.clone();
                async move { Json(serde_json::json!({"services":[service]})) }
            }),
        );
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let core = Arc::new(
            EngineCore::assemble(
                &root.path().join("engine"),
                Arc::new(zuse_engine::HarnessRegistry::new()),
                zuse_protocol::HarnessId::Mock,
                None,
            )
            .unwrap(),
        );
        let bootstrap = serde_json::from_value(serde_json::json!({"workspaceId":"workspace","zuseAccountId":"owner","chatId":"chat","initialSessionId":"session","runtimeCredential":"first","runtimeGeneration":1,"gatewayEpoch":1,"runtimeCredentialExpiresAt":crate::now_ms()+600_000,"gatewayUrl":"wss://api.test.example","gatewayProtocol":"fixture","rpcProtocol":"zuse-rpc-v1","sealedTranscriptKey":"fixture"})).unwrap();
        let (_credentials, updates) = watch::channel(bootstrap);
        let stop = CancellationToken::new();
        let task = tokio::spawn(run(
            core.clone(),
            Authority::new(&origin).unwrap(),
            updates,
            root.path().to_path_buf(),
            stop.clone(),
        ));
        // Yield real process scheduling without letting paused Tokio time leap.
        tokio::time::resume();
        wait_file(&root.path().join("app/starts")).await;
        tokio::time::pause();
        tokio::time::advance(Duration::from_secs(20)).await;
        tokio::task::yield_now().await;
        assert_eq!(
            std::fs::read_to_string(root.path().join("app/starts"))
                .unwrap()
                .lines()
                .count(),
            1
        );
        let parent: i32 = std::fs::read_to_string(root.path().join("app/parent.pid"))
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        unsafe {
            libc::kill(-parent, libc::SIGTERM);
        }
        tokio::time::resume();
        tokio::time::sleep(Duration::from_millis(30)).await;
        tokio::time::pause();
        tokio::time::advance(Duration::from_secs(5)).await;
        tokio::task::yield_now().await;
        tokio::time::advance(Duration::from_secs(20)).await;
        tokio::task::yield_now().await;
        tokio::time::resume();
        tokio::time::timeout(Duration::from_secs(3), async {
            while std::fs::read_to_string(root.path().join("app/starts"))
                .unwrap()
                .lines()
                .count()
                < 2
            {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        stop.cancel();
        tokio::time::timeout(Duration::from_secs(3), task)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        core.terminals.shutdown();
        server.abort();
    }
}
