//! Restarts only explicit, revisioned preview commands; never terminal history.
use crate::{
    Authority,
    authority::{Failure, Pinned},
    publications::open_beneath,
};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use std::{
    collections::BTreeMap,
    os::fd::AsRawFd,
    path::{Path, PathBuf},
    process::Stdio,
    sync::Arc,
    time::Duration,
};
use tokio::{
    process::{Child, Command},
    sync::watch,
    time::Instant,
};
use tokio_util::sync::CancellationToken;
use zeroize::Zeroizing;
use zuse_engine::EngineCore;
use zuse_protocol::cloud::CloudRuntimeBootstrap;

/// Saved commands keep running only while the cloud API keeps confirming them.
const LEASE: Duration = Duration::from_secs(60);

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
    process: Option<Process>,
    attempts: u32,
    retry_at: Instant,
}
/// A started command's whole process group, killed when dropped.
struct Process {
    child: Child,
    group: i32,
}
impl Process {
    fn signal(&self, signal: i32) {
        unsafe {
            libc::kill(-self.group, signal);
        }
    }
    async fn stop(mut self) {
        self.signal(libc::SIGTERM);
        let _ = tokio::time::timeout(Duration::from_millis(500), self.child.wait()).await;
        self.signal(libc::SIGKILL);
        let _ = self.child.wait().await;
        self.group = 0;
    }
}
impl Drop for Process {
    fn drop(&mut self) {
        if self.group != 0 {
            self.signal(libc::SIGKILL);
        }
    }
}
fn spawn(
    root: &Path,
    config: &Service,
    environment: &BTreeMap<String, Zeroizing<String>>,
) -> Result<Process> {
    let relative = match config.relative_cwd.as_str() {
        "." => "",
        relative => relative,
    };
    let directory = open_beneath(root, Path::new(relative))?;
    ensure!(
        directory.metadata()?.is_dir(),
        "Preview startup directory is unavailable"
    );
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
        .envs(
            environment
                .iter()
                .filter(|(name, _)| {
                    !name.starts_with("ZUSE_")
                        && !name.starts_with("LD_")
                        && !matches!(name.as_str(), "BASH_ENV" | "ENV")
                })
                .map(|(name, value)| (name, value.as_str())),
        )
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .process_group(0);
    unsafe {
        command.pre_exec(move || {
            if libc::fchdir(directory.as_raw_fd()) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let child = command
        .spawn()
        .context("Preview startup command could not start")?;
    let group = child
        .id()
        .context("Preview startup process is unavailable")? as i32;
    Ok(Process { child, group })
}
async fn listening(port: u16) -> bool {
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
    futures::future::join_all(
        entries
            .values_mut()
            .filter_map(|entry| entry.process.take())
            .map(Process::stop),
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
    let api = Pinned::new(authority, credentials);
    let checkout = checkout.canonicalize()?;
    let catalog = core.previews.catalog();
    let mut entries = BTreeMap::<String, Entry>::new();
    let mut confirmed = Instant::now();
    let mut next_poll = Instant::now();
    let mut timer = tokio::time::interval(Duration::from_secs(5));
    timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        let running = entries.values().any(|entry| entry.process.is_some());
        tokio::select! { biased;
            _ = stop.cancelled() => break,
            _ = tokio::time::sleep_until(confirmed + LEASE), if running => {}
            _ = timer.tick() => {}
        }
        if api.current().is_none() {
            break;
        }
        if Instant::now() >= next_poll {
            next_poll = Instant::now() + Duration::from_secs(20);
            let response = tokio::select! { biased;
                _ = stop.cancelled() => break,
                _ = tokio::time::sleep_until(confirmed + LEASE), if running => None,
                response = api.call(&["runtime", "previews", "startup"], None) => Some(response),
            };
            match response {
                Some(Err(error))
                    if error
                        .downcast_ref::<Failure>()
                        .is_some_and(|failure| !failure.retryable) =>
                {
                    break;
                }
                Some(Ok(value)) => {
                    if let Ok(config) = serde_json::from_value::<Config>(value)
                        && config
                            .services
                            .iter()
                            .all(|s| !s.id.is_empty() && s.app_port > 0)
                    {
                        confirmed = Instant::now();
                        let stale: Vec<_> = entries
                            .iter()
                            .filter(|(_, entry)| !config.services.contains(&entry.config))
                            .map(|(id, _)| id.clone())
                            .collect();
                        for id in stale {
                            if let Some(process) = entries.remove(&id).and_then(|e| e.process) {
                                process.stop().await;
                            }
                        }
                        for service in config.services {
                            entries.entry(service.id.clone()).or_insert(Entry {
                                config: service,
                                process: None,
                                attempts: 0,
                                retry_at: Instant::now(),
                            });
                        }
                    }
                }
                _ => {}
            }
        }
        if confirmed.elapsed() >= LEASE {
            stop_all(&mut entries).await;
            continue;
        }
        let services = catalog.local_services();
        for entry in entries.values_mut() {
            if stop.is_cancelled() || confirmed.elapsed() >= LEASE {
                break;
            }
            let id = &entry.config.id;
            if let Some(process) = entry.process.as_mut() {
                if matches!(process.child.try_wait(), Ok(None)) {
                    continue;
                }
                entry.process.take().unwrap().stop().await;
                entry.retry_at =
                    Instant::now() + Duration::from_secs((5 << entry.attempts.min(4)).min(60));
                catalog.set_cloud_error(id, Some("Configured preview command exited; retrying. Check the app's startup command.".into()));
            }
            if entry.attempts >= 5 {
                catalog.set_cloud_error(id, Some("Preview command stopped after five starts. Correct the command and save a new startup configuration.".into()));
                continue;
            }
            if Instant::now() < entry.retry_at
                || services.iter().any(|service| &service.id == id)
                || listening(entry.config.app_port).await
            {
                continue;
            }
            entry.attempts += 1;
            match spawn(&checkout, &entry.config, &core.terminals.host_environment()) {
                Ok(process) => {
                    entry.process = Some(process);
                    catalog.set_cloud_error(id, None);
                }
                Err(_) => {
                    entry.retry_at = Instant::now() + Duration::from_secs(60);
                    catalog.set_cloud_error(id, Some("Preview startup failed. Check the configured command and checkout directory.".into()));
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
    async fn wait_until(mut done: impl FnMut() -> bool) {
        tokio::time::timeout(Duration::from_secs(3), async {
            while !done() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
    }
    fn read(path: PathBuf) -> String {
        std::fs::read_to_string(path).unwrap_or_default()
    }
    #[tokio::test]
    async fn explicit_process_uses_selected_cwd_workload_environment_and_owned_group_cleanup() {
        let root = tempfile::tempdir().unwrap();
        let app = root.path().join("app");
        std::fs::create_dir(&app).unwrap();
        let config = service(
            "pwd > cwd.txt; printf '%s:%s' \"$APP_VALUE\" \"${ZUSE_RUNTIME_CREDENTIAL-unset}\" > env.txt; sleep 300 & echo $! > child.pid; wait",
        );
        let environment = BTreeMap::from([
            ("APP_VALUE".into(), Zeroizing::new("workload".into())),
            (
                "ZUSE_RUNTIME_CREDENTIAL".into(),
                Zeroizing::new("private".into()),
            ),
        ]);
        let process = spawn(root.path(), &config, &environment).unwrap();
        wait_until(|| read(app.join("child.pid")).ends_with('\n')).await;
        assert_eq!(read(app.join("cwd.txt")).trim(), app.to_str().unwrap());
        assert_eq!(read(app.join("env.txt")), "workload:unset");
        let child: i32 = read(app.join("child.pid")).trim().parse().unwrap();
        process.stop().await;
        // The backgrounded grandchild dies with its group (a zombie counts as gone).
        wait_until(|| {
            read(PathBuf::from(format!("/proc/{child}/stat")))
                .rsplit_once(") ")
                .is_none_or(|(_, fields)| fields.starts_with("Z "))
        })
        .await;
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
        let app = root.path().join("app");
        std::fs::create_dir(&app).unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let service = serde_json::json!({"id":"app","port":5173,"startCommand":"echo $$ > parent.pid; echo started >> starts; sleep 300","relativeCwd":"app","revision":1});
        let router = Router::new().route(
            "/v1/cloud/workspaces/workspace/runtime/previews/startup",
            get(move || {
                let service = service.clone();
                async move { Json(serde_json::json!({"services":[service]})) }
            }),
        );
        let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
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
        let starts = || read(app.join("starts")).lines().count();
        // Real process scheduling runs on resumed time; Tokio time only leaps while paused.
        tokio::time::resume();
        wait_until(|| starts() == 1).await;
        tokio::time::pause();
        tokio::time::advance(Duration::from_secs(20)).await;
        tokio::task::yield_now().await;
        assert_eq!(starts(), 1);
        let parent: i32 = read(app.join("parent.pid")).trim().parse().unwrap();
        unsafe {
            libc::kill(-parent, libc::SIGTERM);
        }
        tokio::time::resume();
        tokio::time::sleep(Duration::from_millis(30)).await;
        tokio::time::pause();
        for seconds in [5, 20] {
            tokio::time::advance(Duration::from_secs(seconds)).await;
            tokio::task::yield_now().await;
        }
        tokio::time::resume();
        wait_until(|| starts() == 2).await;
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
