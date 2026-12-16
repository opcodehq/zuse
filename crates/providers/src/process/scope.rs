//! Linux: each agent CLI runs in its own transient systemd scope.
//!
//! Without this, an agent and everything it starts (shells, `cargo build`,
//! test runners) are charged to the app's own cgroup. Under memory pressure
//! systemd-oomd kills the biggest leaf cgroup under the user manager, and
//! that was the whole app: every chat, the UI and the engine, because one
//! agent's build used 20+ GB. Once each agent has its own scope, oomd (and
//! the engine's memory watchdog, which reads the same cgroup) charge the
//! memory to the agent that used it and stop only that agent.
//!
//! The scope is a child of `app-zuse.slice` and is bound to the unit the
//! engine runs in (`BindsTo=`), so stopping or killing the app still stops
//! its agents, as it did when they shared its cgroup.
//!
//! A cloud computer's runtime runs in a system service
//! (`zuse-runtime-supervisor.service`) and opts in with
//! [`use_system_manager`]: its agents get scopes of the system manager in
//! [`SYSTEM_SLICE`], outside the service. An agent's command that kills
//! "its own" cgroup or unit, or an OOM kill in agent work, then reaches only
//! agent work, never the supervisor or the runtime (2026-12-16: a test an
//! agent ran swept the service's cgroup and took both down). Stopping the
//! service still stops the scopes (`BindsTo=`), and the runtime still ends
//! each agent's process group itself.
//!
//! Best effort: no systemd (macOS, containers, an engine started outside a
//! user session or a service, `busctl` or passwordless `sudo` missing)
//! leaves the agent where it was.

/// Slice that groups every agent scope.
const SLICE: &str = "app-zuse.slice";
/// Slice of the system manager that groups a cloud runtime's agent scopes.
/// `zuse-agents.slice` nests under `zuse.slice`, beside `system.slice`.
pub const SYSTEM_SLICE: &str = "zuse-agents.slice";
/// Unit-name prefix the watchdog uses to recognise an agent scope.
pub(crate) const UNIT_PREFIX: &str = "zuse-agent-";

static SYSTEM: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Cloud runtime: give agents scopes of the system manager when this process
/// runs in a system service. Call before the first agent starts.
pub fn use_system_manager() {
    SYSTEM.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// Which systemd instance owns this process, and the unit agent scopes bind to.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Manager {
    /// The user's manager; the unit can be unnamed.
    User(Option<String>),
    /// The system manager (a cloud computer's runtime service).
    System(String),
}

/// Move `pid` (a freshly spawned agent) into a new scope of its own. Returns
/// once systemd has accepted the request, or immediately when there is no
/// manager to ask.
pub async fn adopt(pid: u32) {
    use std::sync::atomic::{AtomicBool, Ordering};
    // Set once busctl is missing or the bus doesn't answer: later agents
    // shouldn't each wait on it.
    static UNAVAILABLE: AtomicBool = AtomicBool::new(false);
    // Set when the system manager refuses OOMPolicy= on scopes (older systemd).
    static NO_OOM_POLICY: AtomicBool = AtomicBool::new(false);
    static ADOPTED: AtomicBool = AtomicBool::new(false);
    if UNAVAILABLE.load(Ordering::Relaxed) {
        return;
    }
    let Some(manager) = manager() else { return };
    let system = matches!(manager, Manager::System(_));
    let unit = format!(
        "{UNIT_PREFIX}{pid}-{}.scope",
        &uuid::Uuid::new_v4().simple().to_string()[..8]
    );
    let outcome = loop {
        let oom_policy = system && !NO_OOM_POLICY.load(Ordering::Relaxed);
        let (program, args) = busctl(&manager, &unit, pid, oom_policy, system_bus_present());
        let result = tokio::process::Command::new(program)
            .args(&args)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true)
            .output();
        // sudo (PAM) on a cold computer is slower than a user bus call.
        let limit = std::time::Duration::from_secs(if system { 5 } else { 1 });
        match tokio::time::timeout(limit, result).await {
            Ok(Ok(out)) if !out.status.success() && oom_policy => {
                let stderr = String::from_utf8_lossy(&out.stderr);
                if !stderr.contains("OOMPolicy") {
                    break Ok(Ok(out));
                }
                NO_OOM_POLICY.store(true, Ordering::Relaxed);
            }
            other => break other,
        }
    };
    match outcome {
        Ok(Ok(out)) if out.status.success() => {
            if system && !ADOPTED.swap(true, Ordering::Relaxed) {
                tracing::info!(
                    slice = SYSTEM_SLICE,
                    "agents run in their own systemd scopes"
                );
            }
        }
        Ok(Ok(out)) => {
            let stderr = String::from_utf8_lossy(&out.stderr);
            if system {
                // Without passwordless sudo nothing later will work either.
                if stderr.contains("password") {
                    UNAVAILABLE.store(true, Ordering::Relaxed);
                }
                tracing::warn!(
                    unit,
                    stderr = %stderr.trim(),
                    "agent scope not created; the agent shares the runtime's cgroup"
                );
            } else {
                tracing::debug!(unit, stderr = %stderr.trim(), "agent scope not created");
            }
        }
        Ok(Err(e)) => {
            UNAVAILABLE.store(true, Ordering::Relaxed);
            if system {
                tracing::warn!(unit, "agent scopes disabled: {e}");
            } else {
                tracing::debug!(unit, "agent scopes disabled: {e}");
            }
        }
        Err(_) => {
            UNAVAILABLE.store(true, Ordering::Relaxed);
            if system {
                tracing::warn!(unit, "agent scopes disabled: busctl timed out");
            } else {
                tracing::debug!(unit, "agent scopes disabled: busctl timed out");
            }
        }
    }
}

/// Cloud runtime, holding its instance lock: stop agent scopes a previous
/// runtime left behind. They outlive a killed runtime and supervisor (their
/// processes reparent to init), and must not keep writing to the checkout
/// next to the agents this runtime starts. Nothing of this runtime's runs
/// there yet, and a computer runs one runtime.
pub async fn retire_stale() {
    let Some(Manager::System(_)) = manager() else {
        return;
    };
    let slice = std::path::Path::new("/sys/fs/cgroup/zuse.slice").join(SYSTEM_SLICE);
    if !occupied(&slice) {
        return;
    }
    // SAFETY: geteuid has no preconditions and cannot fail.
    let mut command = if unsafe { libc::geteuid() } == 0 {
        tokio::process::Command::new("systemctl")
    } else {
        let mut sudo = tokio::process::Command::new("sudo");
        sudo.args(["-n", "systemctl"]);
        sudo
    };
    let result = command
        .args(["stop", SYSTEM_SLICE])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true)
        .output();
    match tokio::time::timeout(std::time::Duration::from_secs(20), result).await {
        Ok(Ok(out)) if out.status.success() => {
            tracing::warn!(
                slice = SYSTEM_SLICE,
                "stopped agent work a previous runtime left running"
            );
        }
        Ok(Ok(out)) => tracing::warn!(
            stderr = %String::from_utf8_lossy(&out.stderr).trim(),
            "could not stop agent work a previous runtime left running"
        ),
        Ok(Err(error)) => {
            tracing::warn!(%error, "could not stop agent work a previous runtime left running")
        }
        Err(_) => tracing::warn!("stopping agent work a previous runtime left running timed out"),
    }
}

/// Whether any process runs in `cgroup` or below it.
fn occupied(cgroup: &std::path::Path) -> bool {
    let Ok(entries) = std::fs::read_dir(cgroup) else {
        return false;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if entry.file_name() == "cgroup.procs" {
            if std::fs::read_to_string(&path).is_ok_and(|p| !p.trim().is_empty()) {
                return true;
            }
        } else if entry.file_type().is_ok_and(|t| t.is_dir()) && occupied(&path) {
            return true;
        }
    }
    false
}

fn system_bus_present() -> bool {
    std::path::Path::new("/run/dbus/system_bus_socket").exists()
}

/// The program and arguments that ask `manager` to start scope `unit` for
/// `pid`.
fn busctl(
    manager: &Manager,
    unit: &str,
    pid: u32,
    oom_policy: bool,
    system_bus: bool,
) -> (&'static str, Vec<String>) {
    let mut args: Vec<String> = Vec::new();
    let program = match manager {
        Manager::User(_) => {
            args.push("--user".into());
            "busctl"
        }
        Manager::System(_) => {
            // SAFETY: geteuid has no preconditions and cannot fail.
            let root = unsafe { libc::geteuid() } == 0;
            if !root {
                // The runtime's user has passwordless sudo on cloud computers;
                // the system manager only creates units for root.
                args.extend(["-n".into(), "busctl".into()]);
            }
            // Without a D-Bus daemon, root talks to systemd directly.
            args.push(if system_bus {
                "--system".into()
            } else {
                "--address=unix:path=/run/systemd/private".into()
            });
            if root { "busctl" } else { "sudo" }
        }
    };
    args.extend(
        [
            "--quiet",
            "call",
            "org.freedesktop.systemd1",
            "/org/freedesktop/systemd1",
            "org.freedesktop.systemd1.Manager",
            "StartTransientUnit",
            "ssa(sv)a(sa(sv))",
            unit,
            "fail",
        ]
        .map(String::from),
    );
    let (slice, owner) = match manager {
        Manager::User(owner) => (SLICE, owner.as_deref()),
        Manager::System(owner) => (SYSTEM_SLICE, Some(owner.as_str())),
    };
    let pid = pid.to_string();
    let mut props: Vec<Vec<&str>> = vec![
        vec!["PIDs", "au", "1", &pid],
        vec!["Slice", "s", slice],
        vec!["CollectMode", "s", "inactive-or-failed"],
        vec!["Description", "s", "Zuse agent"],
    ];
    if let Some(owner) = owner {
        props.push(vec!["BindsTo", "as", "1", owner]);
        props.push(vec!["After", "as", "1", owner]);
    }
    if oom_policy {
        // A build the kernel kills for memory ends that build, not the agent.
        props.push(vec!["OOMPolicy", "s", "continue"]);
    }
    args.push(props.len().to_string());
    for prop in &props {
        args.extend(prop.iter().map(|v| v.to_string()));
    }
    args.push("0".into()); // no auxiliary units
    (program, args)
}

/// The manager to ask for agent scopes, or `None` to not create scopes.
fn manager() -> Option<Manager> {
    static MANAGER: std::sync::OnceLock<Option<Manager>> = std::sync::OnceLock::new();
    MANAGER
        .get_or_init(|| {
            if std::env::var_os("ZUSE_NO_AGENT_SCOPES").is_some() {
                return None;
            }
            let system = SYSTEM.load(std::sync::atomic::Ordering::Relaxed);
            let cgroup = std::fs::read_to_string("/proc/self/cgroup").ok();
            // SAFETY: getuid has no preconditions and cannot fail.
            let manager = cgroup
                .as_deref()
                .and_then(|c| manager_from_cgroup(c, unsafe { libc::getuid() }, system));
            if system && !matches!(manager, Some(Manager::System(_))) {
                tracing::warn!(
                    cgroup = cgroup.as_deref().unwrap_or("").trim(),
                    "agent scopes unavailable: the runtime is not in a systemd service; \
                     agents share its cgroup"
                );
                return None;
            }
            manager
        })
        .clone()
}

fn manager_from_cgroup(cgroup: &str, uid: u32, system: bool) -> Option<Manager> {
    // cgroup v2 only: a single "0::/path" line.
    let path = cgroup.lines().find_map(|l| l.strip_prefix("0::"))?;
    if system {
        // `/system.slice/<unit>.service`, possibly in a sub-cgroup of it.
        let unit = path.strip_prefix("/system.slice/")?.split('/').next()?;
        return unit
            .ends_with(".service")
            .then(|| Manager::System(unit.to_string()));
    }
    let manager = format!("/user@{uid}.service/");
    let (_, inside) = path.split_once(&manager)?;
    let leaf = inside.rsplit('/').next()?;
    let unit = (leaf.ends_with(".scope") || leaf.ends_with(".service")).then(|| leaf.to_string());
    Some(Manager::User(unit))
}

/// The agent scope `pid` runs in, as a cgroup directory, if it has one.
pub fn cgroup_of(pid: u32) -> Option<std::path::PathBuf> {
    let cgroup = std::fs::read_to_string(format!("/proc/{pid}/cgroup")).ok()?;
    let path = cgroup.lines().find_map(|l| l.strip_prefix("0::"))?;
    let leaf = path.rsplit('/').next()?;
    leaf.starts_with(UNIT_PREFIX)
        .then(|| std::path::Path::new("/sys/fs/cgroup").join(path.trim_start_matches('/')))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_agents_use_the_user_manager_only() {
        let app = "0::/user.slice/user-1000.slice/user@1000.service/app.slice/app-zuse.scope\n";
        assert_eq!(
            manager_from_cgroup(app, 1000, false),
            Some(Manager::User(Some("app-zuse.scope".into())))
        );
        // A system service without the cloud runtime's opt-in: no scopes.
        let service = "0::/system.slice/zuse-runtime-supervisor.service\n";
        assert_eq!(manager_from_cgroup(service, 1001, false), None);
    }

    #[test]
    fn cloud_runtime_agents_use_the_system_manager_from_its_service() {
        for cgroup in [
            "0::/system.slice/zuse-runtime-supervisor.service\n",
            "0::/system.slice/zuse-runtime-supervisor.service/runtime\n",
        ] {
            assert_eq!(
                manager_from_cgroup(cgroup, 1001, true),
                Some(Manager::System("zuse-runtime-supervisor.service".into()))
            );
        }
        // Outside systemd (an OCI base's boot command, a container): fall back.
        for cgroup in [
            "0::/\n",
            "0::/init.scope\n",
            "0::/zuse.slice/zuse-agents.slice/x.scope\n",
        ] {
            assert_eq!(manager_from_cgroup(cgroup, 1001, true), None, "{cgroup}");
        }
    }

    #[test]
    fn system_scopes_sit_in_the_agent_slice_bound_to_the_runtime_service() {
        let manager = Manager::System("zuse-runtime-supervisor.service".into());
        let (program, args) = busctl(&manager, "zuse-agent-42-abcd.scope", 42, true, true);
        // SAFETY: geteuid has no preconditions and cannot fail.
        if unsafe { libc::geteuid() } == 0 {
            assert_eq!((program, args[0].as_str()), ("busctl", "--system"));
        } else {
            assert_eq!(program, "sudo");
            assert_eq!(&args[..3], ["-n", "busctl", "--system"]);
        }
        let joined = args.join(" ");
        assert!(
            joined.contains("StartTransientUnit ssa(sv)a(sa(sv)) zuse-agent-42-abcd.scope fail 7 "),
            "{joined}"
        );
        for prop in [
            "PIDs au 1 42",
            "Slice s zuse-agents.slice",
            "BindsTo as 1 zuse-runtime-supervisor.service",
            "After as 1 zuse-runtime-supervisor.service",
            "OOMPolicy s continue",
        ] {
            assert!(joined.contains(prop), "{prop} missing from {joined}");
        }
        assert!(joined.ends_with(" 0"));
        // No D-Bus daemon: the manager's private socket; older systemd: no OOMPolicy.
        let (_, args) = busctl(&manager, "zuse-agent-42-abcd.scope", 42, false, false);
        let joined = args.join(" ");
        assert!(joined.contains("--address=unix:path=/run/systemd/private"));
        assert!(
            joined.contains(" fail 6 ") && !joined.contains("OOMPolicy"),
            "{joined}"
        );
    }

    #[test]
    fn only_a_cgroup_tree_with_processes_is_occupied() {
        let root = tempfile::tempdir().unwrap();
        let scope = root.path().join("zuse-agent-1-abcd.scope");
        std::fs::create_dir_all(&scope).unwrap();
        std::fs::write(root.path().join("cgroup.procs"), "").unwrap();
        std::fs::write(scope.join("cgroup.procs"), "\n").unwrap();
        assert!(!occupied(root.path()));
        assert!(!occupied(&root.path().join("missing")));
        std::fs::write(scope.join("cgroup.procs"), "4242\n").unwrap();
        assert!(occupied(root.path()));
    }

    #[test]
    fn user_scopes_are_unchanged() {
        let (program, args) = busctl(
            &Manager::User(Some("app-zuse.scope".into())),
            "zuse-agent-7-abcd.scope",
            7,
            false,
            true,
        );
        assert_eq!(program, "busctl");
        assert_eq!(
            args.join(" "),
            "--user --quiet call org.freedesktop.systemd1 /org/freedesktop/systemd1 \
             org.freedesktop.systemd1.Manager StartTransientUnit ssa(sv)a(sa(sv)) \
             zuse-agent-7-abcd.scope fail 6 PIDs au 1 7 Slice s app-zuse.slice \
             CollectMode s inactive-or-failed Description s Zuse agent \
             BindsTo as 1 app-zuse.scope After as 1 app-zuse.scope 0"
        );
    }
}
