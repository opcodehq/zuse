use crate::{
    local_acceptance::loopback_http,
    providers::{
        ExecResult, Machine, MachineState, ProviderError,
        contract::{Allocation, DesiredState, OperationState, Provider, ProviderOperation},
    },
    runtime::allocation::RuntimeLaunch,
};
use async_trait::async_trait;
use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    io::Write,
    os::unix::fs::OpenOptionsExt,
    path::PathBuf,
    process::Stdio,
    sync::Mutex,
};
use tokio::process::{Child, Command};
use zuse_protocol::cloud_computers::ProviderId;

struct Computer {
    machine: Machine,
    runtime: Option<RunningGuest>,
}

struct RunningGuest {
    child: Child,
    usage: File,
}

impl Drop for RunningGuest {
    fn drop(&mut self) {
        let now = chrono::Utc::now().timestamp_millis();
        if self.child.try_wait().is_ok_and(|status| status.is_none()) {
            let _ = self.child.start_kill();
            let _ = writeln!(self.usage, "stop {now}");
        } else {
            let _ = writeln!(self.usage, "lost {now}");
        }
    }
}

pub struct LocalComputer {
    root: PathBuf,
    guest: PathBuf,
    harness_path: PathBuf,
    cli: PathBuf,
    computers: Mutex<BTreeMap<String, Computer>>,
}

impl LocalComputer {
    pub fn from_env() -> anyhow::Result<Self> {
        let root = PathBuf::from(std::env::var("ZUSE_LOCAL_COMPUTERS")?);
        fs::create_dir_all(&root)?;
        Ok(Self {
            root: root.canonicalize()?,
            guest: PathBuf::from(std::env::var("ZUSE_CLOUD_TEST_GUEST_BIN")?).canonicalize()?,
            harness_path: PathBuf::from(std::env::var("ZUSE_LOCAL_HARNESS_PATH")?)
                .canonicalize()?,
            cli: PathBuf::from(std::env::var("ZUSE_LOCAL_GH_ROOT")?).canonicalize()?,
            computers: Mutex::new(BTreeMap::new()),
        })
    }

    fn transition(
        &self,
        id: &str,
        desired: DesiredState,
    ) -> Result<ProviderOperation, ProviderError> {
        let mut computers = self.computers.lock().unwrap();
        match desired {
            DesiredState::Deleted => {
                computers.remove(id);
            }
            DesiredState::Running | DesiredState::Sleeping => {
                let computer = computers.get_mut(id).ok_or(ProviderError::NotFound)?;
                if desired == DesiredState::Sleeping {
                    computer.runtime.take();
                    computer.machine.state = MachineState::Stopped;
                } else {
                    computer.machine.state = MachineState::Running;
                }
            }
        }
        Ok(ProviderOperation {
            resource_id: id.into(),
            operation_id: None,
            desired,
        })
    }

    fn start(&self, id: &str, launch: &RuntimeLaunch) -> Result<(), ProviderError> {
        if !reqwest::Url::parse(&launch.api_url).is_ok_and(|url| loopback_http(&url)) {
            return Err(ProviderError::Rejected);
        }
        let mut computers = self.computers.lock().unwrap();
        let computer = computers.get_mut(id).ok_or(ProviderError::NotFound)?;
        if computer.machine.state != MachineState::Running {
            return Err(ProviderError::Rejected);
        }
        computer.runtime.take();
        let root = self.root.join(id);
        let checkout = root.join("checkout");
        let data = root.join("data");
        let home = root.join("home");
        for path in [&checkout, &data, &home] {
            fs::create_dir_all(path).map_err(|_| ProviderError::Unavailable)?;
        }
        let boot = root.join("boot");
        OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&boot)
            .and_then(|mut file| file.write_all(launch.boot_token.as_bytes()))
            .map_err(|_| ProviderError::Unavailable)?;
        let log = File::create(root.join("runtime.log")).map_err(|_| ProviderError::Unavailable)?;
        let mut usage = OpenOptions::new()
            .create(true)
            .append(true)
            .open(root.join("usage.log"))
            .map_err(|_| ProviderError::Unavailable)?;
        let path = std::env::join_paths([
            self.harness_path.clone(),
            self.cli.join("bin"),
            PathBuf::from("/usr/bin"),
            PathBuf::from("/bin"),
        ])
        .map_err(|_| ProviderError::Unavailable)?;
        let origin = super::directory_origin().map_err(|_| ProviderError::Rejected)?;
        let child = Command::new(&self.guest)
            .args([
                "--workspace-id",
                &launch.workspace_id,
                "--api-url",
                &launch.api_url,
            ])
            .arg("--storage-incarnation-id")
            .arg(&launch.incarnation)
            .arg("--generation")
            .arg(launch.generation.to_string())
            .arg("--data-dir")
            .arg(&data)
            .arg("--workspace-root")
            .arg(&checkout)
            .arg("--boot-token-file")
            .arg(boot)
            .args(["--ipc-port", "0"])
            .env_clear()
            .env("PATH", path)
            .env("HOME", home)
            .env("RUST_LOG", "info")
            .env("ZUSE_RUNTIME_OPERATION_ID", &launch.operation_id)
            .env("ZUSE_LOCAL_DIRECTORY_ORIGIN", origin.as_str())
            .env("ZUSE_DEPLOYMENT_ENVIRONMENT", "local")
            .env("ZUSE_LOCAL_GH_ROOT", &self.cli)
            .env("GIT_CONFIG_COUNT", "1")
            .env("GIT_CONFIG_KEY_0", format!("url.{}git/.insteadOf", origin))
            .env("GIT_CONFIG_VALUE_0", "https://github.com/")
            .env("NO_PROXY", "127.0.0.1")
            .env("HTTPS_PROXY", "http://127.0.0.1:1")
            .env("HTTP_PROXY", "http://127.0.0.1:1")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(log)
            .kill_on_drop(true)
            .spawn()
            .map_err(|_| ProviderError::Unavailable)?;
        let pid = child.id().ok_or(ProviderError::Unavailable)?;
        let now = chrono::Utc::now().timestamp_millis();
        writeln!(usage, "start {now} {pid}").map_err(|_| ProviderError::Unavailable)?;
        computer.runtime = Some(RunningGuest { child, usage });
        Ok(())
    }
}

#[async_trait]
impl Provider for LocalComputer {
    fn id(&self) -> ProviderId {
        ProviderId::Boxd
    }

    async fn allocate(&self, request: &Allocation<'_>) -> Result<Machine, ProviderError> {
        request.validate()?;
        if request.artifact != "team-live" {
            return Err(ProviderError::Rejected);
        }
        let mut computers = self.computers.lock().unwrap();
        let computer = computers
            .entry(request.name.into())
            .or_insert_with(|| Computer {
                machine: Machine {
                    id: request.name.into(),
                    name: request.name.into(),
                    state: MachineState::Running,
                    vcpu: None,
                    memory_bytes: None,
                },
                runtime: None,
            });
        Ok(computer.machine.clone())
    }

    async fn inspect(&self, id: &str) -> Result<Option<Machine>, ProviderError> {
        Ok(self
            .computers
            .lock()
            .unwrap()
            .get(id)
            .map(|computer| computer.machine.clone()))
    }

    async fn find_allocation(&self, name: &str) -> Result<Option<Machine>, ProviderError> {
        self.inspect(name).await
    }

    async fn launch_local(
        &self,
        id: &str,
        launch: &RuntimeLaunch,
    ) -> Option<Result<(), ProviderError>> {
        Some(self.start(id, launch))
    }

    async fn sleep(&self, id: &str) -> Result<ProviderOperation, ProviderError> {
        self.transition(id, DesiredState::Sleeping)
    }

    async fn resume(&self, id: &str, _: u32) -> Result<ProviderOperation, ProviderError> {
        self.transition(id, DesiredState::Running)
    }

    async fn delete(&self, id: &str) -> Result<ProviderOperation, ProviderError> {
        self.transition(id, DesiredState::Deleted)
    }

    async fn operation(
        &self,
        receipt: &ProviderOperation,
    ) -> Result<OperationState, ProviderError> {
        let machine = self.inspect(&receipt.resource_id).await?;
        Ok(crate::providers::contract::observed(
            receipt,
            machine.as_ref(),
        ))
    }

    async fn execute(&self, _: &str, _: &str) -> Result<ExecResult, ProviderError> {
        Err(ProviderError::Rejected)
    }

    async fn upload(&self, _: &str, _: &str, _: &[u8]) -> Result<(), ProviderError> {
        Err(ProviderError::Rejected)
    }
}
