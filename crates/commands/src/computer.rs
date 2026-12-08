//! Profile-owned setup. Project text cannot register a desktop executable.
use crate::{cli::ComputerCommand, paths};
use anyhow::{Context, bail};
use serde_json::{Value, json};
use std::{io::Write, path::Path};

pub(crate) async fn run(command: ComputerCommand) -> anyhow::Result<()> {
    let path = paths::data_dir().join("harness/extensions.json");
    match command {
        ComputerCommand::Setup { cu, install } => {
            if !cu.is_absolute() {
                bail!("--cu must be an absolute installed executable path");
            }
            let cu = cu.canonicalize().context("CU executable is missing")?;
            if !cu.is_file() {
                bail!("CU must be an installed executable file");
            }
            if install {
                execute(&cu, "install").await?;
            }
            configure(&path, &cu)?;
            println!(
                "Computer use runtime configured for this profile. Restart Zuse to load it, then turn it on in Settings → Computer use. Run `zuse computer status` to check permissions."
            );
            Ok(())
        }
        ComputerCommand::Status | ComputerCommand::Permission { .. } => {
            let config: Value = serde_json::from_slice(&std::fs::read(&path).context(
                "Computer use is not configured. Run zuse computer setup --cu /absolute/path/to/cu",
            )?)?;
            let executable = config["servers"]["opcode-cu"]["connection"]["executable"]
                .as_str()
                .context("No Opcode runtime configured")?;
            let operation = match command {
                ComputerCommand::Permission { kind } => match kind.as_str() {
                    "accessibility" => "permission",
                    "capture" => "capture-permission",
                    _ => "input-permission",
                },
                _ => "doctor",
            };
            execute(Path::new(executable), operation).await
        }
    }
}

async fn execute(executable: &Path, operation: &str) -> anyhow::Result<()> {
    let status = tokio::process::Command::new(executable)
        .arg(operation)
        .kill_on_drop(true)
        .status()
        .await
        .context("Could not start the installed CU runtime")?;
    if !status.success() {
        bail!("CU {operation} exited with {status}");
    }
    Ok(())
}

fn configure(path: &Path, executable: &Path) -> anyhow::Result<()> {
    if path
        .symlink_metadata()
        .is_ok_and(|m| m.file_type().is_symlink())
    {
        bail!("Refusing to replace a symlinked desktop configuration");
    }
    let mut value: Value = match std::fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .context("Existing configuration is invalid; nothing changed")?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => json!({"servers":{}}),
        Err(error) => return Err(error.into()),
    };
    let servers = value
        .as_object_mut()
        .context("Configuration must be an object")?
        .entry("servers")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .context("servers must be an object")?;
    // Settings → Computer use is the only switch: choosing a runtime here keeps
    // its current position and never turns it on.
    let trusted = servers
        .get("opcode-cu")
        .is_some_and(|server| server["trusted"] == true);
    servers.insert(
        "opcode-cu".into(),
        json!({"trusted":trusted,"protocol":"2025-06-18","readOnlyTools":[],
        "connection":{"type":"stdio","executable":executable,"args":["mcp","--no-preview"]}}),
    );
    let parent = path.parent().context("Missing profile directory")?;
    std::fs::create_dir_all(parent)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700))?;
    }
    if path.exists() {
        // Keep the exact previous bytes, independently of the parsed merge.
        let mut backup = tempfile::Builder::new()
            .prefix("extensions-before-computer-")
            .tempfile_in(parent)?;
        backup.write_all(&std::fs::read(path)?)?;
        backup.as_file().sync_all()?;
        backup.keep()?;
    }
    let mut temporary = tempfile::NamedTempFile::new_in(parent)?;
    temporary.write_all(&serde_json::to_vec_pretty(&value)?)?;
    temporary.as_file().sync_all()?;
    temporary.persist(path).map_err(|error| error.error)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn setup_preserves_other_servers_and_rejects_invalid_existing_configuration() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("harness/extensions.json");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, br#"{"servers":{"other":{"trusted":false}}}"#).unwrap();
        configure(&path, Path::new("/installed/cu")).unwrap();
        let value: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(value["servers"]["other"]["trusted"], false);
        assert_eq!(
            value["servers"]["opcode-cu"]["connection"]["args"],
            json!(["mcp", "--no-preview"])
        );
        assert_eq!(value["servers"]["opcode-cu"]["trusted"], false);
        std::fs::write(&path, "invalid").unwrap();
        assert!(configure(&path, Path::new("/installed/cu")).is_err());
        assert_eq!(std::fs::read_to_string(path).unwrap(), "invalid");
    }
}
