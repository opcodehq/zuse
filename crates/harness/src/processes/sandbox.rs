//! OS-level sandboxing for supervised commands.
//! - Linux: Landlock for files, a seccomp filter for the network (see `linux`).
//! - macOS: Seatbelt through `/usr/bin/sandbox-exec` (see `macos`).
//!
//! The rules are the same on both. Everything on the computer stays readable.
//! Writes are limited to the policy's roots. With the network off, a command
//! can still listen and reach this computer over TCP, and nothing else.
#[cfg(target_os = "linux")]
mod linux;
#[cfg(any(target_os = "macos", test))]
mod macos;
mod report;
mod roots;
pub use report::{Blocked, RUN_AGAIN, SandboxGrant, SandboxReport};
pub use roots::workspace_roots;
use serde::{Deserialize, Serialize};
use std::{
    io,
    path::{Path, PathBuf},
    sync::OnceLock,
};
use tokio::process::Command;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SandboxMode {
    #[default]
    Off,
    /// Allow writes only inside configured writable roots (plus temp dirs); read-only elsewhere.
    WorkspaceWrite,
    /// Disallow filesystem writes everywhere (except `/dev/null`, `/dev/tty`).
    ReadOnly,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SandboxPolicy {
    #[serde(default)]
    pub mode: SandboxMode,
    #[serde(default)]
    pub writable_roots: Vec<PathBuf>,
    #[serde(default)]
    pub allow_network: bool,
    /// Zuse's own ports on this computer. Its local API can start terminals
    /// and change this very setting, so they stay closed with the network on.
    #[serde(default)]
    pub closed_ports: Vec<u16>,
}

/// Shared temporary folders every toolchain expects to write.
#[cfg(target_os = "macos")]
const TEMPORARY: &[&str] = &["/tmp", "/private/tmp", "/private/var/folders"];
#[cfg(not(target_os = "macos"))]
const TEMPORARY: &[&str] = &["/tmp", "/var/tmp", "/dev/shm"];

impl SandboxPolicy {
    pub fn workspace_write(root: PathBuf) -> Self {
        Self::with_roots(vec![root])
    }
    pub fn with_roots(writable_roots: Vec<PathBuf>) -> Self {
        Self {
            mode: SandboxMode::WorkspaceWrite,
            writable_roots,
            allow_network: false,
            closed_ports: vec![],
        }
    }
    pub fn read_only() -> Self {
        Self {
            mode: SandboxMode::ReadOnly,
            writable_roots: vec![],
            allow_network: false,
            closed_ports: vec![],
        }
    }
    pub fn is_enabled(&self) -> bool {
        self.mode != SandboxMode::Off
    }
    /// Widen this policy by what the user allowed.
    pub fn allow(&mut self, grant: &SandboxGrant) {
        match grant {
            _ if !self.is_enabled() => {}
            SandboxGrant::Network => self.allow_network = true,
            SandboxGrant::Write { path } => {
                self.mode = SandboxMode::WorkspaceWrite;
                self.writable_roots.push(path.clone());
            }
            SandboxGrant::Unsandboxed => *self = Self::default(),
        }
    }
    /// The real paths commands may write below, resolved the way the kernel
    /// sees them. A root inside one already listed adds nothing, and is
    /// skipped before it is resolved: a command could have replaced it with a
    /// link to somewhere else.
    fn writable(&self) -> Vec<PathBuf> {
        if self.mode != SandboxMode::WorkspaceWrite {
            return vec![];
        }
        let mut roots = Vec::<PathBuf>::new();
        for root in TEMPORARY
            .iter()
            .map(Path::new)
            .chain(self.writable_roots.iter().map(PathBuf::as_path))
        {
            if !roots.iter().any(|known| root.starts_with(known))
                && let Ok(root) = std::fs::canonicalize(root)
            {
                roots.push(root);
            }
        }
        roots
    }
}

/// A command ready to spawn, and what watches it once it runs.
pub(crate) struct Prepared {
    pub command: Command,
    #[cfg(target_os = "linux")]
    monitor: Option<linux::Monitor>,
}
/// Addresses a running command was refused, in the order it tried them.
pub(crate) type Refused = std::sync::mpsc::Receiver<String>;
impl Prepared {
    /// Call once, after the command was spawned.
    pub fn watch(self) -> io::Result<Option<Refused>> {
        #[cfg(target_os = "linux")]
        return self.monitor.map(linux::Monitor::start).transpose();
        #[cfg(not(target_os = "linux"))]
        Ok(None)
    }
}

/// Build the command for `file` + `args` under `policy`. Fails rather than
/// running a command without the sandbox it was asked to run in.
pub(crate) fn build_command(
    file: PathBuf,
    args: Vec<String>,
    policy: &SandboxPolicy,
) -> io::Result<Prepared> {
    if !policy.is_enabled() {
        let mut command = Command::new(file);
        command.args(args);
        return Ok(Prepared {
            command,
            #[cfg(target_os = "linux")]
            monitor: None,
        });
    }

    #[cfg(target_os = "macos")]
    {
        let mut command = Command::new(macos::SANDBOX_EXEC);
        command
            .arg("-p")
            .arg(macos::seatbelt_profile(policy, &policy.writable()))
            .arg("--")
            .arg(file)
            .args(args);
        Ok(Prepared { command })
    }

    #[cfg(target_os = "linux")]
    {
        let mut command = Command::new(file);
        command.args(args);
        let monitor = linux::restrict(&mut command, policy)?;
        Ok(Prepared { command, monitor })
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        let _ = (file, args);
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "OS sandboxing is only supported on Linux and macOS",
        ))
    }
}

/// Whether this computer can sandbox commands, or why not. The first call
/// starts one short command under the real rules; the answer is then kept.
pub fn support() -> Result<(), String> {
    static SUPPORT: OnceLock<Result<(), String>> = OnceLock::new();
    SUPPORT.get_or_init(probe).clone()
}
#[cfg(target_os = "linux")]
fn probe() -> Result<(), String> {
    linux::probe()
}
#[cfg(target_os = "macos")]
fn probe() -> Result<(), String> {
    macos::probe()
}
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn probe() -> Result<(), String> {
    Err("This operating system has no command sandbox Zuse can use.".into())
}
