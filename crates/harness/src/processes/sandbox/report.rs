//! Turns a refusal into something a person can act on: what the sandbox
//! blocked, and the smallest permission that would let it through.
//!
//! Refused connections are known exactly on Linux, and read from the command's
//! error text elsewhere. Refused writes are read from that text too, and only
//! reported when the path really
//! is outside the sandbox and this user could otherwise write it, so ordinary
//! permission errors are never blamed on the sandbox.
use super::{SandboxMode, SandboxPolicy};
use serde::{Deserialize, Serialize};
use std::{
    net::SocketAddr,
    path::{Component, Path, PathBuf},
};

/// Follows a report about a command nobody is waiting for any more.
pub const RUN_AGAIN: &str = "Run the same command again to ask the user to allow it.";
/// How the supervisor names a refused connection to Zuse's own local API.
pub(super) const ZUSE: &str = "zuse";
/// Comes before the name of a refused service on this computer.
pub(super) const SERVICE: &str = "service ";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Blocked {
    Write {
        path: PathBuf,
    },
    Network {
        /// An address or a host name.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        target: Option<String>,
    },
    /// A program on this computer that runs outside the sandbox and could act
    /// for the command there, such as a container engine.
    Service {
        name: String,
    },
    /// Zuse's local API, which could switch the sandbox off.
    Zuse,
    /// Permission was denied, without a path that settles why.
    Unknown,
}

/// What the user can allow. Serialized into the saved permission rule.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "allow", rename_all = "camelCase")]
pub enum SandboxGrant {
    Network,
    /// This file, or everything below this folder.
    Write {
        path: PathBuf,
    },
    /// One command, without the sandbox.
    Unsandboxed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SandboxReport {
    pub blocked: Vec<Blocked>,
    /// The same in plain words, for the agent and the transcript.
    pub message: String,
}

impl Blocked {
    pub fn describe(&self) -> String {
        match self {
            Self::Write { path } => {
                format!("The sandbox blocked writing to {}.", path.display())
            }
            Self::Network {
                target: Some(target),
            } => {
                format!("The sandbox blocked connecting to {target}.")
            }
            Self::Network { target: None } => "The sandbox blocked using the network.".into(),
            Self::Service { name } => {
                format!("The sandbox blocked connecting to {name}, which runs outside it.")
            }
            Self::Zuse => "The sandbox blocked connecting to Zuse itself.".into(),
            Self::Unknown => {
                "This command was denied permission. The sandbox may be the reason.".into()
            }
        }
    }
    /// The same for a prompt, which shows the folder by itself.
    pub fn summary(&self) -> String {
        match self {
            Self::Write { path } => match path.file_name() {
                Some(name) => {
                    format!("The sandbox blocked a write to {}.", name.to_string_lossy())
                }
                None => self.describe(),
            },
            _ => self.describe(),
        }
    }
    /// The narrowest permission that covers this. Opening the whole home
    /// folder for one file in it would undo the sandbox for every later
    /// command, so that asks about the one command instead.
    pub fn grant(&self, home: Option<&Path>) -> SandboxGrant {
        match self {
            Self::Network { .. } => SandboxGrant::Network,
            Self::Service { .. } | Self::Zuse | Self::Unknown => SandboxGrant::Unsandboxed,
            Self::Write { path } => {
                let folder = if path.is_dir() {
                    Some(path.as_path())
                } else {
                    existing(path.parent().unwrap_or(path))
                };
                let broad = |folder: &Path| {
                    folder.parent().is_none() || home.is_some_and(|home| home.starts_with(folder))
                };
                match folder.and_then(|folder| std::fs::canonicalize(folder).ok()) {
                    Some(path) if !broad(&path) => SandboxGrant::Write { path },
                    _ => SandboxGrant::Unsandboxed,
                }
            }
        }
    }
}

impl SandboxReport {
    fn new(blocked: Vec<Blocked>) -> Option<Self> {
        let message = blocked
            .iter()
            .map(Blocked::describe)
            .collect::<Vec<_>>()
            .join(" ");
        (!blocked.is_empty()).then_some(Self { blocked, message })
    }
    /// `output` is the end of what the command printed, `refused` the
    /// connections the supervisor turned down, or `None` where it cannot see
    /// them.
    pub(crate) fn explain(
        policy: &SandboxPolicy,
        cwd: &Path,
        exit_code: Option<i32>,
        output: &str,
        refused: Option<Vec<String>>,
    ) -> Option<Self> {
        let failed = exit_code != Some(0);
        let watched = refused.is_some();
        let refused = refused.unwrap_or_default();
        let mut blocked = Vec::new();
        let (zuse, refused): (Vec<_>, Vec<_>) =
            refused.into_iter().partition(|target| target == ZUSE);
        if !zuse.is_empty() {
            blocked.push(Blocked::Zuse);
        }
        let (services, refused): (Vec<_>, Vec<_>) = refused
            .into_iter()
            .partition(|target| target.starts_with(SERVICE));
        if let Some(service) = services.first() {
            let name = service[SERVICE.len()..].to_owned();
            blocked.push(Blocked::Service { name });
        }
        let roots = policy.writable();
        let lines: Vec<&str> = output.lines().collect();
        let mut denied = false;
        let mut named = false;
        let mut unreachable = None;
        for (index, line) in lines.iter().enumerate() {
            let before = &lines[index.saturating_sub(4)..index];
            if !watched
                && failed
                && let Some(target) = failed_connection(line, before)
            {
                let port = |target: &String| target.rsplit_once(':')?.1.parse().ok();
                let zuse = target
                    .as_ref()
                    .and_then(port)
                    .is_some_and(|port| policy.closed_ports.contains(&port));
                if zuse && blocked.is_empty() {
                    blocked.push(Blocked::Zuse);
                } else if unreachable.is_none() {
                    unreachable = Some(target);
                }
                continue;
            }
            if !denies(line) {
                continue;
            }
            denied = true;
            // Some tools name the file a few lines before the reason.
            for (distance, line) in lines[index.saturating_sub(4)..=index]
                .iter()
                .rev()
                .enumerate()
            {
                for path in paths(line, cwd) {
                    named |= distance == 0;
                    // Git tidies its shared list of refs after a commit in a
                    // linked worktree, and carries on when it cannot.
                    if !failed && path.ends_with("packed-refs.lock") {
                        continue;
                    }
                    if outside(&path, &roots) && writable_without_sandbox(&path) {
                        let found = Blocked::Write { path };
                        if blocked.len() < 4 && !blocked.contains(&found) {
                            blocked.push(found);
                        }
                    }
                }
            }
        }
        if !policy.allow_network {
            let lookup = lines.iter().rev().find_map(|line| failed_lookup(line));
            if let Some(target) = refused.into_iter().next() {
                // The name the command asked for says more than its address.
                let target = lookup.flatten().unwrap_or(target);
                blocked.push(Blocked::Network {
                    target: Some(target),
                });
            } else if failed && let Some(target) = lookup.or(unreachable) {
                blocked.push(Blocked::Network { target });
            }
        }
        if blocked.is_empty() && failed && denied && !named && policy.mode != SandboxMode::Off {
            blocked.push(Blocked::Unknown);
        }
        Self::new(blocked)
    }
}

fn denies(line: &str) -> bool {
    let line = line.to_ascii_lowercase();
    [
        "permission denied",
        "operation not permitted",
        "eacces",
        "eperm",
    ]
    .iter()
    .any(|reason| line.contains(reason))
}

/// `Some` when this line says a name could not be looked up, with the name
/// when it gives one. Lookups fail before there is an address to refuse.
fn failed_lookup(line: &str) -> Option<Option<String>> {
    let lower = line.to_ascii_lowercase();
    let reason = [
        "could not resolve host",
        "couldn't resolve host",
        "temporary failure in name resolution",
        "name or service not known",
        "nodename nor servname",
        "failed to lookup address",
        "eai_again",
        "enotfound",
        "dns error",
        "name resolution",
    ]
    .into_iter()
    .find(|reason| lower.contains(reason))?;
    let after = &line[lower.find(reason).unwrap_or(0) + reason.len()..];
    let host = |word: &str| {
        let word = word.trim_matches(|c: char| !c.is_ascii_alphanumeric());
        let valid = word.contains('.')
            && word.len() < 254
            && word
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-'))
            && word.chars().any(|c| c.is_ascii_alphabetic());
        valid.then(|| word.to_owned())
    };
    Some(
        after
            .split([' ', '/', ':', '\'', '"', '(', ')'])
            .find_map(host),
    )
}

/// `Some` when this line says the system refused a connection to somewhere
/// else, with the address when it gives one. `before` holds the lines above
/// it: some languages only name the call there.
fn failed_connection(line: &str, before: &[&str]) -> Option<Option<String>> {
    let lower = line.to_ascii_lowercase();
    // Curl leaves the reason out, so its wording has to be enough.
    let curl = lower.contains("failed to connect to");
    let connects = |line: &str| {
        let line = line.to_ascii_lowercase();
        [
            "connect to ",
            "connect eperm",
            "connect eacces",
            "connect: ",
            "connect(",
            "create_connection",
            "dial tcp",
            "tcp connect error",
        ]
        .iter()
        .any(|call| line.contains(call))
    };
    if !curl && !(denies(line) && (connects(line) || before.iter().any(|line| connects(line)))) {
        return None;
    }
    let words: Vec<&str> = line
        .split_whitespace()
        .map(|word| word.trim_matches(|c| matches!(c, ',' | ';' | '(' | ')' | '\'' | '"')))
        .collect();
    let mut address = None;
    for (index, word) in words.iter().enumerate() {
        let word = word.trim_end_matches(':');
        if let Ok(found) = word.parse::<SocketAddr>() {
            address = Some((found.ip().is_loopback(), found.to_string()));
        } else if let [host, "port", port, ..] = &words[index..]
            && let Ok(port) = port.trim_end_matches(':').parse::<u16>()
        {
            let here = *host == "localhost"
                || host
                    .parse::<std::net::IpAddr>()
                    .is_ok_and(|ip| ip.is_loopback());
            address = Some((here, format!("{host}:{port}")));
        }
        if address.is_some() {
            break;
        }
    }
    match address {
        // Nobody listening there explains that better, unless it was denied.
        Some((true, _)) if curl && !denies(line) => None,
        Some((_, address)) => Some(Some(address)),
        None => (!curl).then_some(None),
    }
}

/// The files a line of error text names: quoted, or as a word with a folder.
fn paths(line: &str, cwd: &Path) -> Vec<PathBuf> {
    let quotes = ['\'', '"', '`', '‘', '’', '“', '”'];
    let quoted = line.split(quotes).skip(1).step_by(2);
    let words = line
        .split(|c: char| c.is_whitespace() || quotes.contains(&c))
        .map(|word| word.trim_matches(|c| matches!(c, ':' | ',' | ';' | '(' | ')' | '[' | ']')));
    let mut found = Vec::new();
    for text in quoted.chain(words) {
        if !text.contains('/') || text.contains("://") || text.len() > 4096 {
            continue;
        }
        let path = tidy(&cwd.join(text));
        if !found.contains(&path) {
            found.push(path);
        }
    }
    found
}
/// Resolve `.` and `..` by name; the file may not exist.
fn tidy(path: &Path) -> PathBuf {
    let mut result = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                result.pop();
            }
            part => result.push(part),
        }
    }
    result
}
fn existing(path: &Path) -> Option<&Path> {
    path.ancestors().find(|path| path.exists())
}
fn outside(path: &Path, roots: &[PathBuf]) -> bool {
    existing(path)
        .and_then(|path| std::fs::canonicalize(path).ok())
        .is_some_and(|real| !roots.iter().any(|root| real.starts_with(root)))
}
#[cfg(unix)]
fn writable_without_sandbox(path: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    existing(path)
        .and_then(|path| std::ffi::CString::new(path.as_os_str().as_bytes()).ok())
        .is_some_and(|path| unsafe { libc::access(path.as_ptr(), libc::W_OK) } == 0)
}
#[cfg(not(unix))]
fn writable_without_sandbox(_: &Path) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder the sandbox's temporary folders do not cover.
    fn home() -> tempfile::TempDir {
        let base = std::env::current_exe().unwrap();
        tempfile::tempdir_in(base.parent().unwrap()).unwrap()
    }
    fn explain(policy: &SandboxPolicy, cwd: &Path, output: &str, refused: &[&str]) -> Vec<Blocked> {
        let refused = refused.iter().map(|target| (*target).to_owned()).collect();
        SandboxReport::explain(policy, cwd, Some(1), output, Some(refused))
            .map(|report| report.blocked)
            .unwrap_or_default()
    }

    #[test]
    fn a_blocked_write_names_its_file_in_every_tool_s_wording() {
        let home = home();
        let cwd = home.path().join("work");
        let other = home.path().join("other");
        std::fs::create_dir_all(&cwd).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        let policy = SandboxPolicy::workspace_write(cwd.clone());
        let file = other.join("notes.txt");
        let shown = file.display();
        for output in [
            format!("bash: line 1: {shown}: Permission denied"),
            format!("touch: cannot touch '{shown}': Permission denied"),
            "touch: cannot touch '../other/notes.txt': Permission denied".to_owned(),
            format!("PermissionError: [Errno 13] Permission denied: '{shown}'"),
            format!("Error: EACCES: permission denied, open '{shown}'"),
            format!(
                "error: failed to write `{shown}`\n\nCaused by:\n  Permission denied (os error 13)"
            ),
            format!("zsh: operation not permitted: {shown}"),
        ] {
            assert_eq!(
                explain(&policy, &cwd, &output, &[]),
                [Blocked::Write { path: file.clone() }],
                "{output}"
            );
        }
    }

    #[test]
    fn ordinary_permission_errors_are_not_blamed_on_the_sandbox() {
        let home = home();
        let cwd = home.path().to_owned();
        let policy = SandboxPolicy::workspace_write(cwd.clone());
        // Inside the checkout the sandbox allows writing, so it is not why.
        let inside = format!("bash: {}/run.sh: Permission denied", cwd.display());
        assert!(explain(&policy, &cwd, &inside, &[]).is_empty());
        // Not this user's file, with or without the sandbox.
        if unsafe { libc::geteuid() } != 0 {
            let system = "cat: /etc/shadow: Permission denied";
            assert!(explain(&policy, &cwd, system, &[]).is_empty());
        }
        assert!(explain(&policy, &cwd, "3 tests failed", &[]).is_empty());
        // Nothing to go on: say so without claiming to know.
        assert_eq!(
            explain(&policy, &cwd, "Permission denied", &[]),
            [Blocked::Unknown]
        );
    }

    #[test]
    fn a_blocked_connection_prefers_the_name_the_command_used() {
        let home = home();
        let cwd = home.path().to_owned();
        let mut policy = SandboxPolicy::workspace_write(cwd.clone());
        let network = |target: Option<&str>| {
            [Blocked::Network {
                target: target.map(str::to_owned),
            }]
        };
        for (output, refused, expected) in [
            ("", &["93.184.216.34:443"][..], Some("93.184.216.34:443")),
            (
                "curl: (6) Could not resolve host: example.com",
                &[],
                Some("example.com"),
            ),
            (
                "fatal: unable to access 'https://github.com/a/b/': Could not resolve host: github.com",
                &[],
                Some("github.com"),
            ),
            (
                "npm error request to https://registry.npmjs.org/x failed, reason: getaddrinfo EAI_AGAIN registry.npmjs.org",
                &[],
                Some("registry.npmjs.org"),
            ),
            ("ping: Temporary failure in name resolution", &[], None),
        ] {
            assert_eq!(
                explain(&policy, &cwd, output, refused),
                network(expected),
                "{output}"
            );
        }
        policy.allow_network = true;
        assert!(explain(&policy, &cwd, "Could not resolve host: example.com", &[]).is_empty());
    }

    #[test]
    fn a_refused_connection_is_read_from_its_error_where_nobody_watched() {
        let home = home();
        let cwd = home.path().to_owned();
        let mut policy = SandboxPolicy::workspace_write(cwd.clone());
        policy.closed_ports = vec![4100];
        let explain = |output: &str, watched: bool| {
            let refused = watched.then(Vec::new);
            SandboxReport::explain(&policy, &cwd, Some(1), output, refused)
                .map(|report| report.blocked)
                .unwrap_or_default()
        };
        for (output, target) in [
            (
                "Error: connect EPERM 93.184.215.14:443 - Local (undefined:undefined)",
                Some("93.184.215.14:443"),
            ),
            (
                "curl: (7) Failed to connect to 93.184.215.14 port 443 after 0 ms: Couldn't connect to server",
                Some("93.184.215.14:443"),
            ),
            (
                "ssh: connect to host 93.184.215.14 port 22: Operation not permitted",
                Some("93.184.215.14:22"),
            ),
            (
                "Get \"https://93.184.215.14\": dial tcp 93.184.215.14:443: connect: operation not permitted",
                Some("93.184.215.14:443"),
            ),
            (
                "    sock.connect(sa)\nPermissionError: [Errno 1] Operation not permitted",
                None,
            ),
        ] {
            let network = Blocked::Network {
                target: target.map(str::to_owned),
            };
            assert_eq!(network.grant(None), SandboxGrant::Network);
            assert_eq!(explain(output, false), [network], "{output}");
        }
        assert_eq!(
            explain("Error: connect EPERM 127.0.0.1:4100", false),
            [Blocked::Zuse]
        );
        // Nothing listens there. The sandbox had no part in it.
        for watched in [true, false] {
            let local = "curl: (7) Failed to connect to localhost port 3000: Connection refused";
            assert!(explain(local, watched).is_empty());
        }
        let watched = "curl: (7) Failed to connect to 93.184.215.14 port 443: Timed out";
        assert!(explain(watched, true).is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn a_home_reached_through_a_link_is_never_offered_either() {
        let place = home();
        let real = std::fs::canonicalize(place.path()).unwrap().join("var");
        std::fs::create_dir(&real).unwrap();
        let link = place.path().join("home");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let home = crate::processes::sandbox::real(link.clone());
        let blocked = Blocked::Write {
            path: link.join(".profile"),
        };
        assert_eq!(blocked.grant(Some(&home)), SandboxGrant::Unsandboxed);
        // Nor does a variable naming it by its real path make it a cache.
        let env = [("HOME", &link), ("XDG_CACHE_HOME", &real)]
            .map(|(name, path)| (name.to_owned(), path.display().to_string()));
        let roots = crate::processes::sandbox::workspace_roots(
            &place.path().join("work"),
            &env.into_iter().collect(),
        );
        assert!(
            !roots.iter().any(|root| real.starts_with(root)),
            "{roots:?}"
        );
    }

    #[test]
    fn a_permission_never_opens_the_whole_home_folder() {
        let home = home();
        let real = std::fs::canonicalize(home.path()).unwrap();
        let project = real.join("other/deep");
        std::fs::create_dir_all(&project).unwrap();
        let grant = |path: PathBuf| Blocked::Write { path }.grant(Some(&real));
        assert_eq!(
            grant(project.join("new/file")),
            SandboxGrant::Write {
                path: project.clone()
            }
        );
        assert_eq!(grant(real.join(".profile")), SandboxGrant::Unsandboxed);
        assert_eq!(grant("/file".into()), SandboxGrant::Unsandboxed);
        assert_eq!(
            Blocked::Network { target: None }.grant(None),
            SandboxGrant::Network
        );
    }
}
