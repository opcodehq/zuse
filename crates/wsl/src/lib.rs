//! A Zuse engine inside a Windows Subsystem for Linux distribution.
//!
//! The Windows app carries a Linux build of the engine ([`Bundle`]). Opening
//! a distribution starts `zuse wsl-host` in it through `wsl.exe`, putting the
//! bundled engine there first when it is missing, and speaks the engine's RPC
//! over that process's stdin and stdout. Nothing listens on a network
//! address, and the engine ends when its stdin does, so nobody has to start,
//! stop or update anything inside the distribution. Agents, terminals, git
//! and files are the distribution's own because the engine is.
mod connection;
mod distro;
mod install;
mod path;

pub use connection::{HOST_READY, connect, hold};
pub use distro::{Distro, installed, list, valid_name};
pub use install::Bundle;
pub use path::{DistroPath, parse_unc, to_unc};

use std::ffi::OsStr;
use std::path::PathBuf;

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    /// It may work the next time: the distribution is starting or stopped.
    #[error("{0}")]
    Unreachable(String),
    /// Trying again changes nothing until somebody changes something.
    #[error("{0}")]
    Unsupported(String),
}

/// How `wsl.exe` is started.
#[derive(Clone, Debug)]
pub struct Launcher {
    program: PathBuf,
}

/// A development build can run against a stand-in for `wsl.exe`.
fn stand_in() -> Option<PathBuf> {
    cfg!(debug_assertions)
        .then(|| std::env::var_os("ZUSE_WSL_LAUNCHER"))
        .flatten()
        .map(PathBuf::from)
}

impl Default for Launcher {
    /// By its full path, so a `wsl.exe` in the working directory never runs.
    fn default() -> Self {
        if let Some(program) = stand_in() {
            return Self::at(program);
        }
        let program = std::env::var_os("SystemRoot").map_or_else(
            || PathBuf::from("wsl.exe"),
            |root| PathBuf::from(root).join("System32").join("wsl.exe"),
        );
        Self { program }
    }
}

impl Launcher {
    /// A stand-in for `wsl.exe` that takes the same arguments.
    pub fn at(program: impl Into<PathBuf>) -> Self {
        Self {
            program: program.into(),
        }
    }

    fn command<S: AsRef<OsStr>>(
        &self,
        arguments: impl IntoIterator<Item = S>,
    ) -> tokio::process::Command {
        let mut command = tokio::process::Command::new(&self.program);
        command
            .args(arguments)
            // Its own messages in UTF-8, where it knows how.
            .env("WSL_UTF8", "1")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true);
        #[cfg(windows)]
        {
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            command.creation_flags(CREATE_NO_WINDOW);
        }
        command
    }

    /// Run a program in `distro` from the user's home, without a shell in
    /// between: `wsl.exe` changes the quoting of what it hands to one.
    fn exec(&self, distro: &str, program: &[&str]) -> tokio::process::Command {
        let mut command = self.command(["-d", distro, "--cd", "~", "--exec"]);
        command.args(program);
        command
    }
}

/// The end of a program's output, for a message somebody reads.
fn tail(bytes: &[u8]) -> String {
    let text = distro::decode(bytes);
    let lines: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    let text = lines[lines.len().saturating_sub(4)..].join(" ");
    let skip = text.chars().count().saturating_sub(400);
    text.chars().skip(skip).collect()
}

/// What a failed start or install in `distro` means.
fn failure(distro: &str, output: &str) -> Error {
    if output.contains("WSL_E_DISTRO_NOT_FOUND") {
        return Error::Unsupported(format!(
            "{distro} is no longer installed. Choose another Linux distribution in Settings."
        ));
    }
    // Libraries that are too old, or no glibc at all: its loader is missing,
    // which reads as the program itself not being there.
    if ["GLIBC_", "GLIBCXX_", "zuse: not found"]
        .iter()
        .any(|sign| output.contains(sign))
    {
        return Error::Unsupported(format!(
            "{distro} can't run Zuse. Use Ubuntu 22.04, Debian 12 or something newer."
        ));
    }
    Error::Unreachable(if output.is_empty() {
        format!("{distro} stopped before Zuse could start in it.")
    } else {
        format!("Zuse couldn't start in {distro}: {output}")
    })
}
