//! Explicit, device-owned setup. Never accept an executable from project text
//! or agent tool arguments; only the authenticated settings RPC uses this path.
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    path::{Path, PathBuf},
    time::Duration,
};
use zuse_protocol::desktop::{Permission, SetupStatus};

fn configuration(profile: &Path) -> anyhow::Result<Value> {
    let path = profile.join("harness/extensions.json");
    let mut options = std::fs::OpenOptions::new();
    use std::os::unix::fs::OpenOptionsExt;
    options.read(true).custom_flags(libc::O_NOFOLLOW);
    match options.open(path) {
        Ok(file) => {
            anyhow::ensure!(
                file.metadata()?.is_file(),
                "Configuration must be a regular file"
            );
            let mut bytes = Vec::new();
            file.take(128 * 1024 + 1).read_to_end(&mut bytes)?;
            anyhow::ensure!(bytes.len() <= 128 * 1024, "Configuration exceeds 128 KiB");
            Ok(serde_json::from_slice(&bytes)?)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(json!({"servers":{}})),
        Err(e) => Err(e.into()),
    }
}

pub(crate) fn configure(
    profile: &Path,
    executable: Option<&str>,
    enabled: bool,
) -> anyhow::Result<()> {
    let mut config = configuration(profile)?;
    let servers = config
        .as_object_mut()
        .ok_or_else(|| anyhow::anyhow!("Invalid configuration"))?
        .entry("servers")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or_else(|| anyhow::anyhow!("Invalid server configuration"))?;
    if let Some(executable) = executable {
        let path = Path::new(executable);
        anyhow::ensure!(
            path.is_absolute(),
            "Choose an absolute installed CU executable"
        );
        let path = path.canonicalize()?;
        use std::os::unix::fs::PermissionsExt;
        let metadata = path.metadata()?;
        anyhow::ensure!(
            metadata.is_file() && metadata.permissions().mode() & 0o111 != 0,
            "Choose an executable file"
        );
        let mut environment = serde_json::Map::new();
        if cfg!(target_os = "linux") {
            for key in [
                "DISPLAY",
                "XAUTHORITY",
                "DBUS_SESSION_BUS_ADDRESS",
                "CU_LINUX_DESKTOP",
            ] {
                if std::env::var_os(key).is_some() {
                    environment.insert(key.into(), json!(key));
                }
            }
        }
        servers.insert("opcode-cu".into(), json!({"trusted":enabled,"protocol":"2025-06-18","readOnlyTools":[],"connection":{"type":"stdio","executable":path,"args":["mcp","--no-preview"],"env_refs":environment}}));
    } else {
        let entry = servers
            .get_mut("opcode-cu")
            .and_then(Value::as_object_mut)
            .ok_or_else(|| anyhow::anyhow!("Choose an installed runtime first"))?;
        entry.insert("trusted".into(), json!(enabled));
    }
    let directory = profile.join("harness");
    std::fs::create_dir_all(&directory)?;
    let target = directory.join("extensions.json");
    // The reader refuses symlinks. Keep exact old bytes independently of JSON merging.
    if target.exists() {
        let mut backup = tempfile::Builder::new()
            .prefix("extensions-before-computer-")
            .tempfile_in(&directory)?;
        backup.write_all(&std::fs::read(&target)?)?;
        backup.as_file().sync_all()?;
        backup.keep()?;
    }
    let mut file = tempfile::NamedTempFile::new_in(directory)?;
    file.write_all(&serde_json::to_vec_pretty(&config)?)?;
    file.as_file().sync_all()?;
    file.persist(target)?;
    Ok(())
}

fn executable(config: &Value) -> Option<PathBuf> {
    let server = &config["servers"]["opcode-cu"];
    (server["connection"]["type"] == "stdio")
        .then(|| {
            server["connection"]["executable"]
                .as_str()
                .map(PathBuf::from)
        })
        .flatten()
}

pub(crate) async fn operation(profile: &Path, operation: &str) -> anyhow::Result<Value> {
    anyhow::ensure!(
        matches!(
            operation,
            "doctor" | "permission" | "capture-permission" | "input-permission" | "install"
        ),
        "Unknown setup operation"
    );
    let config = configuration(profile)?;
    let executable = executable(&config)
        .ok_or_else(|| anyhow::anyhow!("Choose an installed CU runtime first"))?;
    anyhow::ensure!(executable.is_absolute(), "Runtime path must be absolute");
    // A dedicated process group is cleaned up on cancellation and timeout,
    // including children owned by this invocation. The installed Mac helper
    // is a separately owned LaunchServices app.
    let mut command = tokio::process::Command::new(executable);
    command.env_clear();
    for key in ["PATH", "HOME", "LANG", "TMPDIR", "SYSTEMROOT"] {
        if let Some(value) = std::env::var_os(key) {
            command.env(key, value);
        }
    }
    if let Some(references) = config["servers"]["opcode-cu"]["connection"]["env_refs"].as_object() {
        for (key, reference) in references {
            let reference = reference
                .as_str()
                .ok_or_else(|| anyhow::anyhow!("Invalid runtime environment reference"))?;
            anyhow::ensure!(
                !key.is_empty()
                    && key.len() <= 128
                    && key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'),
                "Invalid runtime environment name"
            );
            command.env(
                key,
                std::env::var(reference).map_err(|_| {
                    anyhow::anyhow!("Runtime environment reference {reference} is missing")
                })?,
            );
        }
    }
    let mut command = tokio::task::spawn_blocking(move || {
        zuse_providers::compose_login_shell_path(&mut command);
        command
    })
    .await?;
    command
        .arg(operation)
        .kill_on_drop(true)
        .process_group(0)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null());
    let mut child = command.spawn()?;
    struct Group(u32);
    impl Drop for Group {
        fn drop(&mut self) {
            unsafe {
                libc::kill(-(self.0 as i32), libc::SIGKILL);
            }
        }
    }
    let _group = Group(
        child
            .id()
            .ok_or_else(|| anyhow::anyhow!("Runtime did not start"))?,
    );
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| anyhow::anyhow!("Runtime output unavailable"))?;
    let duration = if operation == "install" { 600 } else { 45 };
    let (status, bytes) = tokio::time::timeout(Duration::from_secs(duration), async {
        use tokio::io::AsyncReadExt;
        let mut bytes = Vec::new();
        stdout.take(256 * 1024 + 1).read_to_end(&mut bytes).await?;
        anyhow::ensure!(bytes.len() <= 256 * 1024, "Runtime response exceeded limit");
        Ok::<_, anyhow::Error>((child.wait().await?, bytes))
    })
    .await
    .map_err(|_| anyhow::anyhow!("Setup timed out. Check permissions and try again."))??;
    // doctor reports unmet readiness with exit 2 and a structured report.
    anyhow::ensure!(
        status.success() || (operation == "doctor" && status.code() == Some(2)),
        "Runtime {operation} failed. Check the installed runtime."
    );
    if operation == "doctor" {
        Ok(serde_json::from_slice(&bytes)?)
    } else {
        Ok(json!({"completed":true}))
    }
}

pub(crate) async fn status(profile: &Path) -> anyhow::Result<SetupStatus> {
    let config = configuration(profile)?;
    let executable = executable(&config);
    let enabled = config["servers"]["opcode-cu"]["trusted"] == true;
    let mut status = SetupStatus {
        platform: std::env::consts::OS.into(),
        configured: executable.is_some(),
        executable: executable.map(|p| p.to_string_lossy().into_owned()),
        enabled,
        ..Default::default()
    };
    // Opening Settings must never start a merely discovered, untrusted program.
    if !enabled {
        return Ok(status);
    }
    match operation(profile, "doctor").await {
        Ok(report) => apply_report(&mut status, &report),
        Err(error) => status.error = Some(error.to_string()),
    }
    Ok(status)
}

fn apply_report(status: &mut SetupStatus, report: &Value) {
    let p = &report["status"]["permissions"];
    if status.platform == "macos" {
        for (key, name, description) in [
            (
                "accessibility",
                "Accessibility",
                "Read app controls and perform actions.",
            ),
            (
                "screenRecording",
                "Screen Recording",
                "Capture the selected window for the agent and preview.",
            ),
            (
                "inputMonitoring",
                "Input Monitoring",
                "Detect physical Escape to pause computer input.",
            ),
        ] {
            status.permissions.push(Permission {
                name: name.into(),
                granted: p[key] == true,
                description: description.into(),
            });
        }
        status.ready = report["nativeDriver"]["executable"] == true
            && p["inputListener"] == true
            && status.permissions.iter().all(|p| p.granted);
        if status.permissions.iter().all(|p| p.granted) && p["inputListener"] != true {
            status.error = Some("Permissions are granted, but the interruption listener is not ready. Check again, or repair and restart the helper.".into());
        }
    } else if status.platform == "linux" {
        status.permissions.push(Permission {
            name: "Isolated desktop".into(),
            granted: p["displayReady"] == true && p["isolated"] == true,
            description: "The runtime must use an explicitly isolated X11 display.".into(),
        });
        status.ready = report["ready"] == true && status.permissions.iter().all(|p| p.granted);
    }
    if let Some(error) = report["error"].as_str() {
        status.error = Some(error.chars().take(1000).collect());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn disabled_runtime_is_not_started_by_opening_settings() {
        let root = tempfile::tempdir().unwrap();
        configure(root.path(), Some("/bin/false"), false).unwrap();
        let status = status(root.path()).await.unwrap();
        assert!(status.configured);
        assert!(!status.enabled);
        assert!(status.error.is_none());
    }
    #[test]
    fn setup_refuses_symlinked_configuration() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join("harness")).unwrap();
        let victim = root.path().join("original.json");
        std::fs::write(&victim, br#"{"servers":{}}"#).unwrap();
        std::os::unix::fs::symlink(&victim, root.path().join("harness/extensions.json")).unwrap();
        assert!(configure(root.path(), Some("/bin/true"), true).is_err());
        assert_eq!(std::fs::read(victim).unwrap(), br#"{"servers":{}}"#);
    }
    #[test]
    fn setup_preserves_other_servers_and_disable_keeps_runtime() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join("harness")).unwrap();
        std::fs::write(
            root.path().join("harness/extensions.json"),
            br#"{"servers":{"other":{"trusted":false}}}"#,
        )
        .unwrap();
        configure(root.path(), Some("/bin/true"), true).unwrap();
        configure(root.path(), None, false).unwrap();
        let config = configuration(root.path()).unwrap();
        assert_eq!(config["servers"]["other"]["trusted"], false);
        assert_eq!(config["servers"]["opcode-cu"]["trusted"], false);
        assert!(executable(&config).is_some());
    }
    #[test]
    fn mac_readiness_requires_all_three_actual_grants() {
        let mut status = SetupStatus {
            platform: "macos".into(),
            ..Default::default()
        };
        apply_report(
            &mut status,
            &json!({"ready":true,"nativeDriver":{"executable":true},"status":{"permissions":{"accessibility":true,"screenRecording":true}}}),
        );
        assert!(!status.ready);
        assert!(!status.permissions[2].granted);
    }
    #[test]
    fn mac_readiness_requires_a_live_interruption_listener() {
        let mut report = json!({"ready":true,"nativeDriver":{"executable":true},"status":{"permissions":{"accessibility":true,"screenRecording":true,"inputMonitoring":true,"inputListener":false}}});
        let mut status = SetupStatus {
            platform: "macos".into(),
            ..Default::default()
        };
        apply_report(&mut status, &report);
        assert!(!status.ready);
        report["status"]["permissions"]["inputListener"] = json!(true);
        let mut status = SetupStatus {
            platform: "macos".into(),
            ..Default::default()
        };
        apply_report(&mut status, &report);
        assert!(status.ready);
    }
}
