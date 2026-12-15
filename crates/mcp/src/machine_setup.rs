//! The image tools of a setup chat (see `zuse_protocol::machine_setup`).
//!
//! Reading and proposing go to the cloud through the engine, like the
//! computer tools. Testing a script is the one tool that runs something
//! here: this server lives on the setup computer, which is exactly where the
//! script should be tried before it is built into an image.

use std::time::Duration;

use anyhow::Context as _;
use serde_json::{Value, json};
use zuse_protocol::machine_setup::{DEFAULT_TEST_TIMEOUT_SECS, MAX_TEST_TIMEOUT_SECS};

use crate::tools::ToolDef;

pub const GET: &str = "get_machine_image_config";
pub const PROPOSE: &str = "propose_machine_image_config";
pub const TEST: &str = "test_setup_script";
pub const NAMES: [&str; 3] = [GET, PROPOSE, TEST];

/// Bytes of script output a test returns: the end, where failures are.
const OUTPUT_TAIL: usize = 12 * 1024;

pub fn definitions() -> Vec<ToolDef> {
    vec![
        ToolDef {
            name: GET,
            description: "Read this account's machine image configuration: the setup script every image build runs, the repositories baked into the image (github.com/owner/name, with whether the current image carries them) and the image state. Call it before proposing changes.",
            input_schema: json!({"type":"object","properties":{},"additionalProperties":false}),
        },
        ToolDef {
            name: PROPOSE,
            description: "Update this setup chat's draft of the machine image configuration. Pass the COMPLETE setup script (it replaces the current one) and the COMPLETE list of repositories the image should carry; each call replaces the previous draft. Test the script with test_setup_script first and call this after each tested change. The user rebuilds from the draft when they are done; never ask them to apply each change. Never include secrets. Returns the proposal id; don't describe the draft row.",
            input_schema: json!({"type":"object","additionalProperties":false,"required":["setup_script","repositories"],"properties":{
                "setup_script":{"type":"string","maxLength":65536,"description":"The full bash setup script. It runs once per image build as zuse with sudo, so make it idempotent and non-interactive (set -euo pipefail, apt-get install -y, DEBIAN_FRONTEND=noninteractive, command -v checks) and put user tools on PATH for login shells via /etc/profile.d."},
                "repositories":{"type":"array","maxItems":zuse_protocol::machine_setup::MAX_REPOSITORIES,"items":{"type":"string"},"description":"Every repository the image should carry, as github.com/owner/name. Omitting a current one removes it; add only ones the user asks for."},
                "notes":{"type":"string","maxLength":zuse_protocol::machine_setup::MAX_NOTES,"description":"One or two sentences for the user: what changes and why."}
            }}),
        },
        ToolDef {
            name: TEST,
            description: "Run a setup script on this setup computer with bash -euo pipefail, as the image build would, and wait for it. Returns the exit code, whether it timed out, the end of its combined output (secrets redacted) and a warning for each agent folder (~/.codex, ~/.claude...) left in a state agents refuse. Changes it makes stay on this computer only; the image changes only when the user applies a proposal.",
            input_schema: json!({"type":"object","additionalProperties":false,"required":["setup_script"],"properties":{
                "setup_script":{"type":"string","maxLength":65536,"description":"The complete script you plan to propose."},
                "timeout_seconds":{"type":"integer","minimum":1,"maximum":MAX_TEST_TIMEOUT_SECS,"default":DEFAULT_TEST_TIMEOUT_SECS}
            }}),
        },
    ]
}

/// The card a proposal shows in the calling chat.
pub fn proposal_spec(id: &str) -> String {
    let quote = serde_json::to_string(id).expect("strings serialize");
    format!("root = MachineImageProposal({quote})")
}

/// Plain words for a refused proposal, so the agent can fix it.
pub fn explain(error: anyhow::Error) -> anyhow::Error {
    let text = format!("{error:#}");
    let hint = [
        (
            "machine_setup_script_contains_secret",
            "The script contains what looks like a credential. Remove it: images must never carry secrets.",
        ),
        (
            "machine_setup_repository_invalid",
            "A repository is not in the form github.com/owner/name.",
        ),
        (
            "machine_setup_too_many_repositories",
            "Too many repositories: an image carries at most 50.",
        ),
        (
            "machine_setup_notes_too_long",
            "Keep the notes to a few sentences.",
        ),
        (
            "machine_recipe_text_too_large",
            "The setup script is over 64 KiB. Shorten it.",
        ),
        (
            "machine_setup_chat_required",
            "This chat is not a setup chat; image tools only work in one started from Settings.",
        ),
    ]
    .into_iter()
    .find(|(code, _)| text.contains(code));
    match hint {
        Some((_, hint)) => anyhow::anyhow!(hint),
        None => error,
    }
}

/// Lines that look like they carry a credential are replaced.
fn redact(output: &str) -> String {
    output
        .lines()
        .map(|line| {
            if zuse_protocol::machine_setup::secret_in_script(line) {
                "[redacted]"
            } else {
                line
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn tail(text: &str) -> (String, bool) {
    if text.len() <= OUTPUT_TAIL {
        return (text.to_owned(), false);
    }
    let mut start = text.len() - OUTPUT_TAIL;
    while !text.is_char_boundary(start) {
        start += 1;
    }
    (text[start..].to_owned(), true)
}

/// Stops a test run's process group and removes its script when dropped.
struct Cleanup {
    path: std::path::PathBuf,
    group: Option<u32>,
}

impl Drop for Cleanup {
    fn drop(&mut self) {
        #[cfg(unix)]
        if let Some(group) = self.group {
            // Harmless when the group already exited.
            if let Ok(group) = libc::pid_t::try_from(group) {
                // SAFETY: kill(2) with a negative pid signals that process
                // group; it touches no memory of ours.
                unsafe {
                    libc::kill(-group, libc::SIGKILL);
                }
            }
        }
        let _ = std::fs::remove_file(&self.path);
    }
}

/// How a test run starts the script. The image build runs it under the same
/// `umask 022`, so what a test leaves in `~/.codex` matches the image.
const SCRIPT_SHELL: &str = "exec 2>&1; umask 022; exec bash -euo pipefail \"$0\"";

/// Agent profiles under the home directory. Codex refuses to start on a
/// profile it doesn't own, that another user can write or that is reached
/// through a link; the others share the rule. Mirrors `AGENT_PROFILES` and
/// `profile_problem` in infra/cloud/user-image-guest.py, which checks every
/// image after its build.
#[cfg_attr(not(unix), allow(dead_code))]
const AGENT_PROFILES: [&str; 7] = [
    ".codex",
    ".claude",
    ".agents",
    ".grok",
    ".cursor",
    ".gemini",
    ".config/grok",
];

/// Home, the folders above each profile, then each profile, as labels.
#[cfg_attr(not(unix), allow(dead_code))]
fn profile_labels() -> Vec<String> {
    let mut labels = vec!["~".to_owned()];
    for name in AGENT_PROFILES {
        let parts: Vec<&str> = name.split('/').collect();
        for depth in 1..=parts.len() {
            labels.push(format!("~/{}", parts[..depth].join("/")));
        }
    }
    labels
}

/// Every agent profile (or folder above one) under `home` that agents would
/// refuse, as a sentence. Missing ones are fine.
#[cfg(unix)]
fn profile_warnings(home: &std::path::Path, uid: u32) -> Vec<String> {
    use std::os::unix::fs::MetadataExt;
    let mut warnings = Vec::new();
    // Like the build's `no_symlink`: the folders above home are not links.
    for ancestor in home.ancestors().skip(1) {
        if std::fs::symlink_metadata(ancestor).is_ok_and(|meta| meta.file_type().is_symlink()) {
            warnings.push(format!(
                "WARNING: {} is a link. Agents refuse a profile reached through a link.",
                ancestor.display()
            ));
        }
    }
    for label in profile_labels() {
        let path = match label.strip_prefix("~/") {
            Some(rest) => home.join(rest),
            None => home.to_path_buf(),
        };
        let meta = match std::fs::symlink_metadata(&path) {
            Ok(meta) => meta,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => {
                warnings.push(format!(
                    "WARNING: {label} could not be checked. Agents need to reach and read it."
                ));
                continue;
            }
        };
        let problem = if meta.file_type().is_symlink() {
            "is a link. Agents refuse a profile reached through a link"
        } else if !meta.is_dir() {
            "is a file. Agents need it to be a folder"
        } else if meta.uid() != uid {
            "is owned by another user. Agents need it owned by this user"
        } else if meta.mode() & 0o022 != 0 {
            "is writable by group or others. Agents refuse a profile other users can change"
        } else {
            continue;
        };
        warnings.push(format!("WARNING: {label} {problem}."));
    }
    warnings
}

#[cfg(not(unix))]
fn profile_warnings(_home: &std::path::Path, _uid: u32) -> Vec<String> {
    Vec::new()
}

fn current_uid() -> u32 {
    #[cfg(unix)]
    // SAFETY: geteuid(2) has no preconditions and touches no memory.
    return unsafe { libc::geteuid() };
    #[cfg(not(unix))]
    return 0;
}

/// Run `script` here and report how it went, with any agent profile the
/// run left in a state agents refuse.
pub async fn test_script(script: &str, timeout_seconds: Option<u64>) -> anyhow::Result<Value> {
    let home = std::env::var_os("HOME")
        .map(std::path::PathBuf::from)
        .filter(|home| home.is_absolute());
    run_script(script, timeout_seconds, home.as_deref()).await
}

async fn run_script(
    script: &str,
    timeout_seconds: Option<u64>,
    home: Option<&std::path::Path>,
) -> anyhow::Result<Value> {
    anyhow::ensure!(!script.trim().is_empty(), "setup_script is empty");
    anyhow::ensure!(
        script.len() <= 64 * 1024 && !script.contains('\0'),
        "setup_script must be text under 64 KiB"
    );
    let seconds = timeout_seconds.unwrap_or(u64::from(DEFAULT_TEST_TIMEOUT_SECS));
    anyhow::ensure!(
        (1..=u64::from(MAX_TEST_TIMEOUT_SECS)).contains(&seconds),
        "timeout_seconds must be between 1 and {MAX_TEST_TIMEOUT_SECS}"
    );
    let path = std::env::temp_dir().join(format!(
        "zuse-setup-test-{}.sh",
        uuid::Uuid::new_v4().simple()
    ));
    let mut cleanup = Cleanup {
        path: path.clone(),
        group: None,
    };
    {
        use tokio::io::AsyncWriteExt as _;
        let mut options = tokio::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        options.mode(0o600);
        let mut file = options.open(&path).await?;
        file.write_all(script.as_bytes()).await?;
        file.flush().await?;
    }
    let started = std::time::Instant::now();
    let mut command = tokio::process::Command::new("bash");
    // One stream, in order, like the build log, and the build's umask:
    // agents refuse profiles a group-writable umask would leave behind.
    command
        .arg("-c")
        .arg(SCRIPT_SHELL)
        .arg(&path)
        .env("DEBIAN_FRONTEND", "noninteractive")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .kill_on_drop(true);
    #[cfg(unix)]
    command.process_group(0);
    // From here on, a cancelled call (the agent stopped) or a deadline
    // still stops the script's whole process group and removes the file.
    let mut child = command.spawn()?;
    cleanup.group = child.id();
    let mut stdout = child.stdout.take().context("script output unavailable")?;
    // Only the end is kept, so a chatty script can't fill memory.
    let mut kept: Vec<u8> = Vec::new();
    let mut dropped = false;
    let run = async {
        use tokio::io::AsyncReadExt;
        let mut chunk = [0u8; 8192];
        loop {
            let n = stdout.read(&mut chunk).await?;
            if n == 0 {
                break;
            }
            kept.extend_from_slice(&chunk[..n]);
            if kept.len() > 2 * OUTPUT_TAIL {
                kept.drain(..kept.len() - OUTPUT_TAIL);
                dropped = true;
            }
        }
        child.wait().await
    };
    let outcome = tokio::time::timeout(Duration::from_secs(seconds), run).await;
    let (exit_code, timed_out) = match outcome {
        Ok(status) => (status?.code(), false),
        Err(_) => (None, true),
    };
    drop(cleanup);
    let mut output = String::from_utf8_lossy(&kept).into_owned();
    if dropped {
        // The first kept line may be cut; start at a whole line.
        if let Some(at) = output.find('\n') {
            output.drain(..=at);
        }
    }
    let (mut output, cut) = tail(&redact(&output));
    let truncated = cut || dropped;
    // After the output, so a long log never hides them.
    let warnings = home
        .map(|home| profile_warnings(home, current_uid()))
        .unwrap_or_default();
    if !warnings.is_empty() {
        if !output.is_empty() {
            output.push('\n');
        }
        output.push_str(&warnings.join("\n"));
        output.push_str(
            "\nWARNING: Agents refuse to start with these folders. Change the script so agent folders stay real folders owned by this user with no group or other write.",
        );
    }
    Ok(json!({
        "exitCode": exit_code,
        "succeeded": exit_code == Some(0),
        "timedOut": timed_out,
        "seconds": started.elapsed().as_secs(),
        "output": output,
        "outputTruncated": truncated,
        "agentFolderWarnings": warnings,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A run without the agent folder check, so the host's own profiles
    /// never change what these tests see.
    async fn try_script(script: &str, timeout_seconds: Option<u64>) -> anyhow::Result<Value> {
        run_script(script, timeout_seconds, None).await
    }

    #[tokio::test]
    async fn a_test_run_reports_exit_code_and_redacted_output_in_order() {
        let ok = try_script("echo one\necho two >&2\n", Some(30))
            .await
            .unwrap();
        assert_eq!(ok["succeeded"], true);
        assert_eq!(ok["output"], "one\ntwo");
        let failed = try_script(
            "echo NPM_TOKEN=abcdefghijklmnopqrstuvwxyz\nfalse\necho never\n",
            Some(30),
        )
        .await
        .unwrap();
        assert_eq!(failed["exitCode"], 1);
        assert_eq!(failed["output"], "[redacted]", "pipefail stops at false");
        let unset = try_script("echo \"$NOT_SET_ANYWHERE\"", Some(30))
            .await
            .unwrap();
        assert_eq!(unset["succeeded"], false, "-u catches unset variables");
    }
}
