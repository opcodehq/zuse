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
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::{Path, PathBuf},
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
    /// Asleep with its memory: every process stopped where it was.
    frozen: bool,
}

impl RunningGuest {
    /// Freeze or thaw the whole computer, as a provider that hibernates does.
    fn freeze(&mut self, frozen: bool) {
        if self.frozen == frozen {
            return;
        }
        self.signal(if frozen { "STOP" } else { "CONT" });
        self.frozen = frozen;
        let now = chrono::Utc::now().timestamp_millis();
        let _ = if frozen {
            writeln!(self.usage, "stop {now}")
        } else {
            writeln!(self.usage, "start {now} {}", self.child.id().unwrap_or(0))
        };
    }

    fn signal(&self, signal: &str) {
        let Some(pid) = self.child.id() else { return };
        let _ = std::process::Command::new("kill")
            .arg(format!("-{signal}"))
            .args(process_tree(pid).iter().map(u32::to_string))
            .stderr(Stdio::null())
            .status();
    }
}

/// What a computer here starts with because it is not alone on its host.
///
/// A runtime keeps its agents in one slice of the host's system manager, and
/// as it starts it stops whatever is still in there: on a real computer, work
/// a killed runtime left behind. Every computer of a stack, and of the stacks
/// beside it, is on this one host and would share that slice, so each
/// starting runtime killed the agents of all the others, mid-turn or under a
/// question waiting for its answer. Without scopes an agent stays in its
/// computer's own process tree, which is what sleeps and powers off here.
const SHARED_HOST: [(&str, &str); 1] = [("ZUSE_NO_AGENT_SCOPES", "1")];

/// `root` and every process below it. A computer's supervisor adopts orphans,
/// so nothing it started is outside this tree.
fn process_tree(root: u32) -> Vec<u32> {
    let mut parents = BTreeMap::<u32, Vec<u32>>::new();
    for entry in fs::read_dir("/proc").into_iter().flatten().flatten() {
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|name| name.parse().ok())
        else {
            continue;
        };
        // "pid (name) state parent …": the name may hold spaces.
        let parent = fs::read_to_string(entry.path().join("stat"))
            .ok()
            .and_then(|stat| {
                let (_, rest) = stat.rsplit_once(')')?;
                rest.split_whitespace().nth(1)?.parse::<u32>().ok()
            });
        if let Some(parent) = parent {
            parents.entry(parent).or_default().push(pid);
        }
    }
    let mut tree = vec![root];
    let mut next = 0;
    while next < tree.len() {
        tree.extend(parents.remove(&tree[next]).unwrap_or_default());
        next += 1;
    }
    tree
}

impl Drop for RunningGuest {
    fn drop(&mut self) {
        let now = chrono::Utc::now().timestamp_millis();
        if self.child.try_wait().is_ok_and(|status| status.is_none()) {
            // Power off: nothing on the computer gets to finish anything.
            self.signal("STOP");
            self.signal("KILL");
            let _ = self.child.start_kill();
            if !self.frozen {
                let _ = writeln!(self.usage, "stop {now}");
            }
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
    /// `scripts/acceptance/team-live/computer.py`: boots a computer under the
    /// real runtime supervisor and hands launches to it, so a killed runtime
    /// is relaunched and a sleeping one is woken as on a real computer. Unset
    /// (no `/proc`): the runtime runs bare and a slept computer never wakes.
    supervisor: Option<PathBuf>,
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
            supervisor: std::env::var_os("ZUSE_LOCAL_COMPUTER").map(PathBuf::from),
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
                    if let Some(running) = &mut computer.runtime {
                        running.freeze(false);
                    } else if let Some(supervisor) = &self.supervisor {
                        computer.runtime = Some(self.boot(id, supervisor)?);
                    }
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
        let mut command = Command::new(&self.guest);
        command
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
            .args(["--ipc-port", "0"]);
        self.environment(&mut command, id)?;
        command
            .env("ZUSE_RUNTIME_OPERATION_ID", &launch.operation_id)
            .stderr(log);
        computer.runtime = Some(self.run(id, command)?);
        Ok(())
    }

    /// What every process of the computer `id` starts with, and nothing else.
    fn environment(&self, command: &mut Command, id: &str) -> Result<(), ProviderError> {
        let origin = super::directory_origin().map_err(|_| ProviderError::Rejected)?;
        self.environment_at(command, id, &origin)
    }

    /// [`Self::environment`], with the stack's directory at `origin`.
    fn environment_at(
        &self,
        command: &mut Command,
        id: &str,
        origin: &reqwest::Url,
    ) -> Result<(), ProviderError> {
        let path = std::env::join_paths([
            self.harness_path.clone(),
            self.cli.join("bin"),
            PathBuf::from("/usr/bin"),
            PathBuf::from("/bin"),
        ])
        .map_err(|_| ProviderError::Unavailable)?;
        command
            .env_clear()
            .env("PATH", path)
            .env("HOME", self.root.join(id).join("home"))
            .env("RUST_LOG", "info")
            .envs(SHARED_HOST)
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
            .stdout(Stdio::null());
        Ok(())
    }

    /// Run `command` as the computer's own process, metered from now.
    fn run(&self, id: &str, mut command: Command) -> Result<RunningGuest, ProviderError> {
        let mut usage = OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.root.join(id).join("usage.log"))
            .map_err(|_| ProviderError::Unavailable)?;
        let child = command
            .kill_on_drop(true)
            .spawn()
            .map_err(|_| ProviderError::Unavailable)?;
        let pid = child.id().ok_or(ProviderError::Unavailable)?;
        let now = chrono::Utc::now().timestamp_millis();
        writeln!(usage, "start {now} {pid}").map_err(|_| ProviderError::Unavailable)?;
        Ok(RunningGuest {
            child,
            usage,
            frozen: false,
        })
    }

    /// Power the computer on: its resident supervisor, no runtime yet.
    fn boot(&self, id: &str, supervisor: &Path) -> Result<RunningGuest, ProviderError> {
        let root = self.root.join(id);
        fs::create_dir_all(&root).map_err(|_| ProviderError::Unavailable)?;
        let log = OpenOptions::new()
            .create(true)
            .append(true)
            .open(root.join("supervisor.log"))
            .map_err(|_| ProviderError::Unavailable)?;
        let mut command = Command::new("python3");
        command.arg(supervisor).arg("boot").arg(&root);
        self.environment(&mut command, id)?;
        command.env("ZUSE_LOCAL_GUEST", &self.guest).stderr(log);
        self.run(id, command)
    }

    /// Hand a launch to the computer's supervisor, as the installed launcher
    /// does, with the launcher's own `NAME=value` words.
    async fn hand_over(
        &self,
        id: &str,
        supervisor: &Path,
        words: &[String],
    ) -> Result<ExecResult, ProviderError> {
        let mut command = Command::new("python3");
        command
            .arg(supervisor)
            .arg("launch")
            .arg(self.root.join(id))
            .args(words);
        self.environment(&mut command, id)?;
        let output = tokio::time::timeout(
            std::time::Duration::from_secs(20),
            command
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .kill_on_drop(true)
                .output(),
        )
        .await
        .map_err(|_| ProviderError::Unavailable)?
        .map_err(|_| ProviderError::Unavailable)?;
        Ok(ExecResult {
            stdout: output.stdout,
            stderr: output.stderr,
            exit_code: output.status.code().unwrap_or(-1),
        })
    }

    /// First start under the supervisor: power on, then hand over the launch.
    async fn start_supervised(
        &self,
        id: &str,
        supervisor: &Path,
        launch: &RuntimeLaunch,
    ) -> Result<(), ProviderError> {
        if !reqwest::Url::parse(&launch.api_url).is_ok_and(|url| loopback_http(&url)) {
            return Err(ProviderError::Rejected);
        }
        {
            let mut computers = self.computers.lock().unwrap();
            let computer = computers.get_mut(id).ok_or(ProviderError::NotFound)?;
            if computer.machine.state != MachineState::Running {
                return Err(ProviderError::Rejected);
            }
            if computer.runtime.is_none() {
                computer.runtime = Some(self.boot(id, supervisor)?);
            }
        }
        // The supervisor accepts a boot token only at this path.
        let status = self.root.join(id).join("status");
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&status)
            .map_err(|_| ProviderError::Unavailable)?;
        let token = status.join(format!("rust-boot-{}", launch.operation_id));
        OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&token)
            .and_then(|mut file| file.write_all(launch.boot_token.as_bytes()))
            .map_err(|_| ProviderError::Unavailable)?;
        let words = [
            format!("ZUSE_CLOUD_WORKSPACE_ID={}", launch.workspace_id),
            format!("ZUSE_API_URL={}", launch.api_url),
            format!("ZUSE_RUNTIME_GENERATION={}", launch.generation),
            format!("ZUSE_STORAGE_INCARNATION_ID={}", launch.incarnation),
            format!("ZUSE_RUNTIME_OPERATION_ID={}", launch.operation_id),
            format!("ZUSE_RUNTIME_BOOT_TOKEN_FILE={}", token.display()),
        ];
        let result = self.hand_over(id, supervisor, &words).await?;
        if result.exit_code == 0 {
            Ok(())
        } else {
            tracing::warn!(
                reason = %String::from_utf8_lossy(&result.stderr),
                "The local computer's supervisor refused the launch"
            );
            Err(ProviderError::Unavailable)
        }
    }
}

/// The `NAME='value'` words of `retained_launch_command`; `None` for any
/// other command. No value it carries holds a space or a quote.
fn retained_launch_words(command: &str) -> Option<Vec<String>> {
    let words: Vec<String> = command
        .split_whitespace()
        .filter(|word| word.starts_with("ZUSE_") && word.contains('='))
        .map(|word| word.replace('\'', ""))
        .collect();
    words
        .iter()
        .any(|word| word == "ZUSE_RUNTIME_RETAINED=true")
        .then_some(words)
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
        Some(match &self.supervisor {
            Some(supervisor) => self.start_supervised(id, supervisor, launch).await,
            None => self.start(id, launch),
        })
    }

    async fn sleep(&self, id: &str) -> Result<ProviderOperation, ProviderError> {
        self.transition(id, DesiredState::Sleeping)
    }

    async fn sleep_memory(&self, id: &str) -> Result<ProviderOperation, ProviderError> {
        let mut computers = self.computers.lock().unwrap();
        let computer = computers.get_mut(id).ok_or(ProviderError::NotFound)?;
        let running = computer.runtime.as_mut().ok_or(ProviderError::Rejected)?;
        running.freeze(true);
        computer.machine.state = MachineState::Paused;
        Ok(ProviderOperation {
            resource_id: id.into(),
            operation_id: None,
            desired: DesiredState::Sleeping,
        })
    }

    async fn memory_operation(
        &self,
        receipt: &ProviderOperation,
    ) -> Result<OperationState, ProviderError> {
        self.operation(receipt).await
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

    /// The one command a local computer runs for the server: the launch of a
    /// retained runtime after a wake.
    async fn execute(&self, id: &str, command: &str) -> Result<ExecResult, ProviderError> {
        let supervisor = self.supervisor.as_ref().ok_or(ProviderError::Rejected)?;
        let words = retained_launch_words(command).ok_or(ProviderError::Rejected)?;
        let running = self
            .computers
            .lock()
            .unwrap()
            .get(id)
            .is_some_and(|computer| computer.machine.state == MachineState::Running);
        if !running {
            return Err(ProviderError::Unavailable);
        }
        self.hand_over(id, supervisor, &words).await
    }

    async fn upload(&self, _: &str, _: &str, _: &[u8]) -> Result<(), ProviderError> {
        Err(ProviderError::Rejected)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 2026-12-23: flows 6, 13 and 15 lost an Intern's question, or the reply
    /// to its answer, whenever another computer of the run started meanwhile:
    /// that runtime stopped the host's agent slice, and with it this agent.
    #[test]
    fn a_computer_keeps_its_agents_out_of_the_slice_the_host_shares() {
        let root = tempfile::tempdir().unwrap();
        let computers = LocalComputer {
            root: root.path().into(),
            guest: root.path().join("guest"),
            harness_path: root.path().join("harness"),
            cli: root.path().join("cli"),
            supervisor: None,
            computers: Mutex::new(BTreeMap::new()),
        };
        let mut command = Command::new("true");
        let origin = reqwest::Url::parse("http://127.0.0.1:1/").unwrap();
        computers
            .environment_at(&mut command, "computer", &origin)
            .unwrap();
        let scopes = command
            .as_std()
            .get_envs()
            .find(|(name, _)| *name == "ZUSE_NO_AGENT_SCOPES")
            .and_then(|(_, value)| value);
        assert_eq!(
            scopes.and_then(|value| value.to_str()),
            Some("1"),
            "a starting computer would stop every other computer's agents"
        );
    }
}
