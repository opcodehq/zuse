//! The scheduled task that starts the supervisor.

use std::fs::File;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use anyhow::{Context, ensure};

use super::CREATE_NO_WINDOW;
use crate::daemon::xml_escape;

pub struct Task {
    /// Names are shared by every account on the computer.
    pub name: String,
    sid: String,
}

impl Task {
    pub fn of_this_user() -> anyhow::Result<Self> {
        let output = checked(system("whoami.exe")?.args(["/user", "/fo", "csv", "/nh"]))?;
        let sid = sid_from(&String::from_utf8_lossy(&output.stdout))
            .context("could not determine the current user")?;
        Ok(Self {
            name: format!("Zuse-{sid}"),
            sid,
        })
    }

    pub fn register(&self, program: &Path, description: &str) -> anyhow::Result<()> {
        let has_window =
            is_windowed(program).with_context(|| format!("reading {}", program.display()))?;
        let definition = task_xml(&self.sid, program, has_window, description);
        // The task scheduler reads UTF-16 with a byte order mark.
        let bytes: Vec<u8> = std::iter::once(0xfeff)
            .chain(definition.encode_utf16())
            .flat_map(u16::to_le_bytes)
            .collect();
        let folder = tempfile::tempdir()?;
        let file = folder.path().join("task.xml");
        std::fs::write(&file, bytes)?;
        self.schtasks("/Create", &["/F", "/XML", &file.to_string_lossy()])
    }

    pub fn registered(&self) -> anyhow::Result<bool> {
        let query = system("schtasks.exe")?
            .args(["/Query", "/TN", &self.name])
            .output()
            .context("running schtasks")?;
        Ok(query.status.success())
    }

    pub fn enable(&self, enabled: bool) -> anyhow::Result<()> {
        self.schtasks("/Change", &[if enabled { "/ENABLE" } else { "/DISABLE" }])
    }

    pub fn run(&self) -> anyhow::Result<()> {
        self.schtasks("/Run", &[])
    }

    pub fn end(&self) -> anyhow::Result<()> {
        self.schtasks("/End", &[])
    }

    pub fn delete(&self) -> anyhow::Result<()> {
        self.schtasks("/Delete", &["/F"])
    }

    fn schtasks(&self, action: &str, options: &[&str]) -> anyhow::Result<()> {
        checked(
            system("schtasks.exe")?
                .args([action, "/TN", &self.name])
                .args(options),
        )
        .map(drop)
    }
}

/// Ends the program even if it no longer listens, and what it started.
pub fn end_process_tree(pid: u32) -> anyhow::Result<()> {
    checked(system("taskkill.exe")?.args(["/T", "/F", "/PID", &pid.to_string()])).map(drop)
}

/// `"machine\user","S-1-5-21-…"`
fn sid_from(whoami: &str) -> Option<String> {
    let sid = whoami.trim().rsplit(',').next()?.trim_matches('"');
    sid.starts_with("S-1-").then(|| sid.to_owned())
}

/// The standalone command is a console program, which Windows would give a
/// window at every sign-in; the console host runs it without one. The desktop
/// app's executable never gets one.
fn task_xml(sid: &str, program: &Path, windowed: bool, description: &str) -> String {
    let program = program.to_string_lossy();
    let (command, arguments) = if windowed {
        (program.into_owned(), "daemon run".to_owned())
    } else {
        (
            r"%SystemRoot%\System32\conhost.exe".to_owned(),
            format!(r#"--headless "{program}" daemon run"#),
        )
    };
    format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo>
    <Author>Zuse</Author>
    <Description>{description}. Manage it with: zuse daemon</Description>
  </RegistrationInfo>
  <Triggers>
    <LogonTrigger>
      <UserId>{sid}</UserId>
    </LogonTrigger>
    <TimeTrigger>
      <Repetition>
        <Interval>PT1M</Interval>
      </Repetition>
      <StartBoundary>2026-01-01T00:00:00</StartBoundary>
    </TimeTrigger>
  </Triggers>
  <Principals>
    <Principal id="User">
      <UserId>{sid}</UserId>
      <LogonType>InteractiveToken</LogonType>
      <RunLevel>LeastPrivilege</RunLevel>
    </Principal>
  </Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
    <Priority>5</Priority>
  </Settings>
  <Actions Context="User">
    <Exec>
      <Command>{command}</Command>
      <Arguments>{arguments}</Arguments>
      <WorkingDirectory>%USERPROFILE%</WorkingDirectory>
    </Exec>
  </Actions>
</Task>
"#,
        description = xml_escape(description),
        command = xml_escape(&command),
        arguments = xml_escape(&arguments),
    )
}

/// Whether Windows treats the program as one with windows of its own, from
/// the subsystem in its header, rather than as a console program.
fn is_windowed(program: &Path) -> std::io::Result<bool> {
    use std::io::{Read, Seek, SeekFrom};
    const HEADER_OFFSET: u64 = 0x3c;
    const SUBSYSTEM: u64 = 0x5c;
    const WINDOWS_GUI: u16 = 2;
    let mut file = File::open(program)?;
    let mut offset = [0; 4];
    file.seek(SeekFrom::Start(HEADER_OFFSET))?;
    file.read_exact(&mut offset)?;
    let mut subsystem = [0; 2];
    file.seek(SeekFrom::Start(
        u64::from(u32::from_le_bytes(offset)) + SUBSYSTEM,
    ))?;
    file.read_exact(&mut subsystem)?;
    Ok(u16::from_le_bytes(subsystem) == WINDOWS_GUI)
}

/// Windows' own program, not one of the same name on `PATH`.
fn system(program: &str) -> anyhow::Result<Command> {
    let root = std::env::var_os("SystemRoot").context("SystemRoot is not set")?;
    let mut command = Command::new(PathBuf::from(root).join("System32").join(program));
    command.creation_flags(CREATE_NO_WINDOW);
    Ok(command)
}

fn checked(command: &mut Command) -> anyhow::Result<Output> {
    let program = PathBuf::from(command.get_program());
    let name = program.file_stem().unwrap_or_default().to_string_lossy();
    let output = command
        .output()
        .with_context(|| format!("running {name}"))?;
    ensure!(
        output.status.success(),
        "{name} failed ({}): {}",
        output.status,
        String::from_utf8_lossy(&output.stderr).trim()
    );
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_console_program_starts_without_a_window() {
        let program = Path::new(r"C:\Tools & more\zuse.exe");
        let xml = task_xml("S-1-5-21-1", program, false, "Zuse server");
        assert!(xml.contains(r"<Command>%SystemRoot%\System32\conhost.exe</Command>"));
        assert!(xml.contains(
            r#"<Arguments>--headless "C:\Tools &amp; more\zuse.exe" daemon run</Arguments>"#
        ));
        let xml = task_xml("S-1-5-21-1", program, true, "Zuse server");
        assert!(xml.contains(r"<Command>C:\Tools &amp; more\zuse.exe</Command>"));
        assert!(xml.contains("<Arguments>daemon run</Arguments>"));
    }

    #[test]
    fn windowed_and_console_programs_differ() {
        let windows = PathBuf::from(std::env::var_os("SystemRoot").unwrap());
        assert!(is_windowed(&windows.join("explorer.exe")).unwrap());
        assert!(!is_windowed(&windows.join(r"System32\schtasks.exe")).unwrap());
    }

    #[test]
    fn the_account_comes_from_whoami() {
        assert_eq!(
            sid_from("\"pc\\sam, the first\",\"S-1-5-21-1-2-1001\"\r\n").as_deref(),
            Some("S-1-5-21-1-2-1001")
        );
        assert_eq!(sid_from("ERROR"), None);
    }
}
