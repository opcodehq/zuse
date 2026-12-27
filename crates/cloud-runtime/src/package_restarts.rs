//! Keeps package installs from restarting Zuse under a running agent.
//!
//! Ubuntu restarts every service that uses a library an install has just
//! replaced (`needrestart`), without asking when nobody is at a terminal. An
//! agent that installed a package which brought a new libc thereby restarted the
//! supervisor, and with it the runtime and itself (KILL-14).
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

const CONFIG: &str = "/etc/needrestart/conf.d/zuse.conf";
/// `0` is "never restart it"; the units and the agents' scopes all start so.
const RULE: &str = "# Zuse updates and restarts its own services.
$nrconf{override_rc}{qr(^zuse-)} = 0;
1;
";
/// Present only on managed bases; never touch a developer machine's settings.
const MANAGED_BASE: &str = "/usr/local/lib/zuse";
/// Replaced in one step, so an install never reads half of it.
const WRITE: &str =
    "set -e; mkdir -p \"${1%/*}\"; cat > \"$1.new\"; chmod 644 \"$1.new\"; mv \"$1.new\" \"$1\"";

/// Write the rule when it is missing. Never fails the caller.
pub fn ensure() {
    if !cfg!(target_os = "linux") || !Path::new(MANAGED_BASE).is_dir() {
        return;
    }
    if std::fs::read_to_string(CONFIG).is_ok_and(|current| current == RULE) {
        return;
    }
    let mut sudo = Command::new("/usr/bin/sudo");
    sudo.args(["-n", "/bin/sh"]);
    match write(sudo, CONFIG) {
        Ok(true) => tracing::info!("Package installs no longer restart Zuse"),
        Ok(false) => tracing::warn!("Package restart rule not written"),
        Err(error) => tracing::warn!(%error, "Package restart rule not written"),
    }
}

fn write(mut shell: Command, path: &str) -> std::io::Result<bool> {
    let mut child = shell
        .args(["-c", WRITE, "sh", path])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(RULE.as_bytes())?;
    }
    Ok(child.wait()?.success())
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[test]
    fn the_rule_is_written_where_the_folder_is_missing_and_replaces_an_older_one() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("needrestart/conf.d/zuse.conf");
        for _ in 0..2 {
            assert!(write(Command::new("/bin/sh"), path.to_str().unwrap()).unwrap());
            assert_eq!(std::fs::read_to_string(&path).unwrap(), RULE);
            std::fs::write(&path, "older").unwrap();
        }
        assert_eq!(
            std::fs::read_dir(path.parent().unwrap()).unwrap().count(),
            1
        );
    }
}
