//! Keeps name resolution working when a provider DNS server flakes.
//!
//! Some provider DNS servers answer a share of lookups with SERVFAIL. The
//! embedded helper (infra/cloud/cloud-dns.py) keeps the provider server first
//! in /etc/resolv.conf and adds public resolvers after it; every common
//! resolver moves on to the next server on SERVFAIL or no reply. Providers put
//! their own file back on boot and snapshot restore, so the runtime checks at
//! startup and then periodically, and only runs the root helper when the file
//! lost the fallback.
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// The helper, piped to `python3 -` so older bases need no extra file.
pub const HELPER: &str = include_str!("../../../infra/cloud/cloud-dns.py");
/// First line the helper writes; must match `MARKER` in the helper.
pub const MARKER: &str = "# zuse-cloud-dns v1";
pub const RESOLV_CONF: &str = "/etc/resolv.conf";
/// Present only on managed bases; never touch a developer machine's resolver.
const MANAGED_BASE: &str = "/usr/local/lib/zuse";
const RECHECK: Duration = Duration::from_secs(60);
const HELPER_TIMEOUT: Duration = Duration::from_secs(20);

/// True when the file holds plain provider nameservers without the fallback.
/// Local resolvers (any loopback nameserver) own their retries already.
pub fn needs_repair(resolv_conf: &str) -> bool {
    if resolv_conf.lines().any(|line| line.starts_with(MARKER)) {
        return false;
    }
    let servers: Vec<&str> = resolv_conf
        .lines()
        .filter_map(|line| {
            let mut words = line.split_whitespace();
            (words.next() == Some("nameserver"))
                .then(|| words.next())
                .flatten()
        })
        .collect();
    !servers.is_empty()
        && !servers.iter().any(|server| {
            server
                .split('%')
                .next()
                .and_then(|address| address.parse::<std::net::IpAddr>().ok())
                .is_some_and(|address| address.is_loopback())
        })
}

/// Run the helper (`apply` or `certify ...`) as root and return its JSON line
/// and exit code. The runtime user reaches root through its sudo rule.
pub fn run_helper(arguments: &[&str]) -> std::io::Result<(i32, String)> {
    #[cfg(unix)]
    let root = unsafe { libc::geteuid() } == 0;
    #[cfg(not(unix))]
    let root = false;
    let mut command = if root {
        Command::new("/usr/bin/python3")
    } else {
        let mut sudo = Command::new("/usr/bin/sudo");
        sudo.args(["-n", "/usr/bin/python3"]);
        sudo
    };
    let mut child = command
        .args(["-I", "-B", "-"])
        .args(arguments)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("LANG", "C.UTF-8")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(HELPER.as_bytes())?;
    }
    let started = Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            let mut output = String::new();
            if let Some(stdout) = child.stdout.take() {
                use std::io::Read;
                stdout.take(65536).read_to_string(&mut output)?;
            }
            return Ok((status.code().unwrap_or(-1), output.trim().to_owned()));
        }
        if started.elapsed() > HELPER_TIMEOUT {
            let _ = child.kill();
            let _ = child.wait();
            return Err(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "cloud_dns_helper_timeout",
            ));
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Repair /etc/resolv.conf when it lost the fallback. Never fails the caller.
pub fn ensure() {
    if !cfg!(target_os = "linux") || !Path::new(MANAGED_BASE).is_dir() {
        return;
    }
    let Ok(current) = std::fs::read_to_string(RESOLV_CONF) else {
        return;
    };
    if !needs_repair(&current) {
        return;
    }
    match run_helper(&["apply"]) {
        Ok((0, result)) => tracing::info!(%result, "Cloud DNS fallback applied"),
        Ok((code, result)) => tracing::warn!(code, %result, "Cloud DNS fallback not applied"),
        Err(error) => tracing::warn!(%error, "Cloud DNS fallback unavailable"),
    }
}

/// Check now, then keep checking for the life of the process.
pub async fn maintain() {
    loop {
        let _ = tokio::task::spawn_blocking(ensure).await;
        tokio::time::sleep(RECHECK).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marker_matches_the_helper() {
        assert!(HELPER.contains(&format!("MARKER = '{MARKER}'")));
    }

    #[test]
    fn repairs_only_plain_provider_files() {
        assert!(needs_repair("nameserver 10.122.0.1\n"));
        assert!(needs_repair(
            "search internal\nnameserver 10.0.0.2\nnameserver 10.0.0.3\n"
        ));
        assert!(!needs_repair(&format!(
            "{MARKER}: provider DNS first\nnameserver 10.122.0.1\nnameserver 1.1.1.1\n"
        )));
        assert!(!needs_repair("nameserver 127.0.0.53\noptions edns0\n"));
        assert!(!needs_repair("nameserver 127.0.0.11\n"));
        assert!(!needs_repair("nameserver 10.0.0.2\nnameserver ::1\n"));
        assert!(!needs_repair("# empty\n"));
        assert!(!needs_repair(""));
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn embedded_helper_runs_from_stdin() {
        if !Path::new("/usr/bin/python3").exists() {
            return;
        }
        // Exercise the stdin delivery without root: a certification of a
        // name that never leaves the machine.
        let mut child = Command::new("/usr/bin/python3")
            .args([
                "-I",
                "-B",
                "-",
                "certify",
                "--host",
                "localhost",
                "--count",
                "3",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(HELPER.as_bytes())
            .unwrap();
        let output = child.wait_with_output().unwrap();
        let result: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(result["status"], "certified", "{result}");
        assert_eq!(result["failures"], 0);
    }
}
