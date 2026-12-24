//! Seatbelt profile, applied by the system's own `sandbox-exec`.
#[cfg(target_os = "macos")]
use super::Unavailable;
use super::{SandboxMode, SandboxPolicy};
use std::path::{Path, PathBuf};

#[cfg(target_os = "macos")]
pub(super) const SANDBOX_EXEC: &str = "/usr/bin/sandbox-exec";

fn quoted(path: &Path) -> String {
    let path = path
        .to_string_lossy()
        .replace('\\', "\\\\")
        .replace('"', "\\\"");
    format!("\"{path}\"")
}

/// `roots` are canonical: Seatbelt compares real paths, and `/tmp` is a link.
pub(super) fn seatbelt_profile(policy: &SandboxPolicy, roots: &[PathBuf]) -> String {
    let mut profile = String::from(
        "(version 1)\n\
         (allow default)\n\
         (deny file-write*)\n\
         (allow file-write* (literal \"/dev/null\") (literal \"/dev/zero\") (literal \"/dev/tty\") (literal \"/dev/ptmx\") (regex #\"^/dev/ttys[0-9]+$\") (subpath \"/dev/fd\"))\n",
    );
    if policy.mode == SandboxMode::WorkspaceWrite {
        for root in roots {
            profile.push_str(&format!("(allow file-write* (subpath {}))\n", quoted(root)));
        }
    }
    if policy.isolated {
        profile.push_str("(deny network-outbound)\n");
        return profile;
    }
    // `(local ip)` would match every outgoing connection: it describes this end
    // of it. Only the remote end says where a command connects.
    let reach = if policy.allow_network {
        "*:*"
    } else {
        "localhost:*"
    };
    profile.push_str(&format!(
        "(deny network-outbound)\n(allow network-outbound (remote ip \"{reach}\"))\n"
    ));
    let mut services = roots.to_vec();
    if policy.allow_network {
        // Name lookup, and the agent that holds SSH keys.
        services.push("/private/var/run/mDNSResponder".into());
        services.extend(
            std::env::var_os("SSH_AUTH_SOCK").and_then(|path| std::fs::canonicalize(path).ok()),
        );
    }
    for service in &services {
        profile.push_str(&format!(
            "(allow network-outbound (remote unix-socket (subpath {})))\n",
            quoted(service)
        ));
    }
    // A terminal server in the shared temporary folder runs outside the sandbox
    // and would run anything it is asked to.
    #[cfg(unix)]
    profile.push_str(&format!(
        "(deny network-outbound (remote unix-socket (subpath \"/private/tmp/tmux-{}\")))\n",
        unsafe { libc::getuid() }
    ));
    // The last matching rule wins. A profile can only name this computer as
    // `localhost`, and it has other addresses, so the port closes everywhere.
    for port in &policy.closed_ports {
        profile.push_str(&format!(
            "(deny network-outbound (remote ip \"*:{port}\"))\n"
        ));
    }
    profile
}

#[cfg(target_os = "macos")]
pub(super) fn probe() -> Result<(), Unavailable> {
    let policy = SandboxPolicy::with_roots(vec![]);
    let applied = std::process::Command::new(SANDBOX_EXEC)
        .arg("-p")
        .arg(seatbelt_profile(&policy, &policy.writable()))
        .args(["--", "/usr/bin/true"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|status| status.success());
    applied.then_some(()).ok_or(Unavailable::Refused)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Seatbelt itself only runs on a Mac; this holds the profile to the rules.
    #[test]
    fn the_profile_limits_writes_to_the_roots_and_connections_to_this_computer() {
        let roots = [PathBuf::from("/work/a \"b\"")];
        let policy = SandboxPolicy::with_roots(roots.to_vec());
        let profile = seatbelt_profile(&policy, &roots);
        assert!(profile.contains("(deny file-write*)"));
        assert!(profile.contains(r#"(allow file-write* (subpath "/work/a \"b\""))"#));
        assert!(profile.contains("(deny network-outbound)"));
        assert!(profile.contains(r#"(remote ip "localhost:*")"#));
        assert!(!profile.contains("(local ip)"));

        let read_only = seatbelt_profile(&SandboxPolicy::read_only(), &[]);
        assert!(!read_only.contains("(allow file-write* (subpath \"/work"));

        let mut online = policy;
        online.allow_network = true;
        let profile = seatbelt_profile(&online, &roots);
        assert!(profile.contains(r#"(remote ip "*:*")"#) && profile.contains("mDNSResponder"));
        online.closed_ports = vec![4100];
        assert!(seatbelt_profile(&online, &roots).ends_with("(remote ip \"*:4100\"))\n"));
        online.isolated = true;
        assert!(!seatbelt_profile(&online, &roots).contains("(allow network"));
    }
}
