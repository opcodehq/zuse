//! OS-level sandboxing for supervised commands.
//! - Linux: Landlock for files, a seccomp filter for the network (see `linux`).
//! - macOS: Seatbelt through `/usr/bin/sandbox-exec` (see `macos`).
//!
//! The rules are the same on both. Everything on the computer stays readable.
//! Writes are limited to the policy's roots. With the network off, a command
//! can still listen and reach this computer over TCP, and nothing else. Zuse's
//! own ports stay closed either way.
#[cfg(target_os = "linux")]
mod linux;
#[cfg(any(target_os = "macos", test))]
mod macos;
mod own_ports;
pub mod reachable;
mod report;
mod roots;
pub use report::{Blocked, RUN_AGAIN, SandboxGrant, SandboxReport};
pub(crate) use roots::real;
pub use roots::{checkout_roots, workspace_roots};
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
    /// Ports that stay closed with the network on: Zuse's own, whose API can
    /// start terminals and change this very setting.
    #[serde(default)]
    pub closed_ports: Vec<u16>,
    /// The process whose listening ports are closed even when they open after
    /// the command started. Only Linux can ask while a command runs.
    #[serde(default)]
    pub zuse: Option<u32>,
    /// No connections at all, not even to this computer.
    #[serde(default)]
    pub isolated: bool,
}

/// Why this computer cannot sandbox commands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unavailable {
    /// This Linux was built or started without Landlock.
    Landlock,
    /// The system has a sandbox, and did not let Zuse start it.
    Refused,
    /// Zuse knows no sandbox for this operating system.
    System,
}
impl std::fmt::Display for Unavailable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Landlock => "This Linux was built without Landlock, which the sandbox needs.",
            Self::Refused => "This computer did not let Zuse start its command sandbox.",
            Self::System => "This operating system has no command sandbox Zuse can use.",
        })
    }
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
            ..Self::default()
        }
    }
    pub fn read_only() -> Self {
        Self {
            mode: SandboxMode::ReadOnly,
            ..Self::default()
        }
    }
    pub fn is_enabled(&self) -> bool {
        self.mode != SandboxMode::Off
    }
    /// Close every port this process listens on. Call it in Zuse's own process
    /// just before the command starts: browser access can open one at any time.
    pub(crate) fn close_own_ports(&mut self) {
        if self.is_enabled() {
            self.closed_ports.extend(own_ports::listening());
            self.zuse = Some(std::process::id());
        }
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

/// A program Zuse itself runs over files a sandboxed command may have changed.
/// It may write `roots` and connect to nothing. Add arguments and environment
/// to the result as usual.
pub fn confined(program: &str, roots: Vec<PathBuf>) -> io::Result<std::process::Command> {
    let mut policy = SandboxPolicy::with_roots(roots);
    policy.isolated = true;
    #[cfg(target_os = "macos")]
    {
        let mut command = std::process::Command::new(macos::SANDBOX_EXEC);
        command
            .arg("-p")
            .arg(macos::seatbelt_profile(&policy, &policy.writable()))
            .arg("--")
            .arg(program);
        Ok(command)
    }
    #[cfg(target_os = "linux")]
    {
        let mut command = std::process::Command::new(program);
        linux::confine(&mut command, &policy)?;
        Ok(command)
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        let _ = (program, policy);
        Err(io::ErrorKind::Unsupported.into())
    }
}

/// Whether this computer can sandbox commands, or why not. The first call
/// starts one short command under the real rules; the answer is then kept.
pub fn support() -> Result<(), Unavailable> {
    static SUPPORT: OnceLock<Result<(), Unavailable>> = OnceLock::new();
    *SUPPORT.get_or_init(probe)
}
#[cfg(target_os = "linux")]
fn probe() -> Result<(), Unavailable> {
    linux::probe()
}
#[cfg(target_os = "macos")]
fn probe() -> Result<(), Unavailable> {
    macos::probe()
}
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn probe() -> Result<(), Unavailable> {
    Err(Unavailable::System)
}
