//! This computer's command sandbox: its setting, what it can do, and what
//! each chat already allowed. The harness enforces it; the access level of
//! the chat decides how strictly.
use crate::{EngineError, sessions::SessionsEngine};
use serde::{Deserialize, Serialize};
use std::{
    io::Write,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, OnceLock, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
};
use zuse_harness::{
    native_tools::sandboxed::SavedGrant,
    processes::{
        SandboxGrant,
        sandbox::{self, Unavailable},
    },
};
use zuse_protocol::{
    command_sandbox::{CommandSandboxStatus, SandboxUnavailable, TOOL},
    permission::{PermissionRule, RuleEffect},
};

#[derive(Serialize, Deserialize)]
struct Saved {
    enabled: bool,
}

type Grants = Box<dyn Fn(&str, &str) -> Vec<SavedGrant> + Send + Sync>;

#[derive(Clone)]
pub struct CommandSandboxes(Arc<Inner>);
struct Inner {
    path: PathBuf,
    enabled: Mutex<bool>,
    hosted: AtomicBool,
    grants: OnceLock<Grants>,
}

impl CommandSandboxes {
    pub fn open(data_dir: &Path) -> Self {
        let path = data_dir.join("command-sandbox.json");
        let saved = std::fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok());
        sandbox::reachable::remember_in(data_dir.join("command-sandbox-folders.json"));
        Self(Arc::new(Inner {
            path,
            enabled: Mutex::new(saved.is_none_or(|saved: Saved| saved.enabled)),
            hosted: AtomicBool::new(false),
            grants: OnceLock::new(),
        }))
    }
    /// This is a cloud computer, isolated as a whole. It has no setting, and
    /// its commands need the network to do anything there.
    pub(crate) fn set_hosted(&self) {
        self.0.hosted.store(true, Ordering::Release);
    }

    /// Saved permissions live with the chat's other approval rules.
    pub fn read_permissions_from(&self, sessions: &SessionsEngine) {
        let sessions = sessions.downgrade();
        let _ = self.0.grants.set(Box::new(move |chat, cwd| {
            sessions()
                .map(|sessions| saved_grants(&sessions, chat, cwd))
                .unwrap_or_default()
        }));
    }
    pub(crate) fn grants(&self, chat: &str, cwd: &str) -> Vec<SavedGrant> {
        self.0
            .grants
            .get()
            .map(|grants| grants(chat, cwd))
            .unwrap_or_default()
    }

    fn enabled(&self) -> bool {
        !self.0.hosted.load(Ordering::Acquire)
            && *self
                .0
                .enabled
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
    }
    /// Whether commands are sandboxed at the levels that call for it. Checking
    /// the computer starts a process the first time, so not on an async thread.
    pub(crate) fn active(&self) -> bool {
        self.enabled() && sandbox::support().is_ok()
    }

    /// `intern` when the question is about a chat an Intern runs.
    pub fn status(&self, intern: bool) -> CommandSandboxStatus {
        CommandSandboxStatus {
            enabled: self.enabled(),
            unavailable: sandbox::support().err().map(|why| match why {
                Unavailable::Landlock => SandboxUnavailable::Landlock,
                Unavailable::Refused => SandboxUnavailable::Refused,
                Unavailable::System => SandboxUnavailable::System,
            }),
            intern,
        }
    }

    pub fn change(&self, enabled: bool) -> Result<(), EngineError> {
        let mut current = self
            .0
            .enabled
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let parent = self.0.path.parent().expect("settings have a data folder");
        std::fs::create_dir_all(parent)?;
        let mut file = tempfile::NamedTempFile::new_in(parent)?;
        serde_json::to_writer(&mut file, &Saved { enabled })
            .map_err(|error| EngineError::Other(error.to_string()))?;
        file.flush()?;
        file.persist(&self.0.path)
            .map_err(|error| EngineError::Io(error.error))?;
        *current = enabled;
        Ok(())
    }
}

/// What this chat or its project allows for good. The chat's own rule for the
/// same thing wins, as it does for every other approval.
fn saved_grants(sessions: &SessionsEngine, chat: &str, cwd: &str) -> Vec<SavedGrant> {
    let Some((project, _, _)) = sessions.permission_context(chat, None) else {
        return vec![];
    };
    let rules = match sessions.permission_rules().snapshot(&project, chat) {
        Ok(snapshot) => snapshot.rules,
        Err(error) => {
            tracing::warn!(%error, "sandbox permissions could not be read; asking again");
            return vec![];
        }
    };
    allowed(rules, cwd)
}
fn allowed(mut rules: Vec<PermissionRule>, cwd: &str) -> Vec<SavedGrant> {
    rules.retain(|rule| rule.tool == TOOL && rule.input["cwd"] == cwd);
    let overridden = |input: &serde_json::Value| {
        rules.iter().any(|rule| {
            rule.chat_id.is_some() && rule.effect != RuleEffect::Allow && rule.input == *input
        })
    };
    rules
        .iter()
        .filter(|rule| rule.effect == RuleEffect::Allow && !overridden(&rule.input))
        .filter_map(|rule| serde_json::from_value(rule.input["input"].clone()).ok())
        .collect()
}

/// How an approval for `input` reads: a title, and why it is being asked. The
/// command already ran up to where it was blocked, so say it starts over, and
/// what a saved answer covers beside it.
pub(crate) fn prompt(input: &serde_json::Value) -> Option<(String, String)> {
    let grant: SandboxGrant = serde_json::from_value(input.clone()).ok()?;
    let (title, covers) = match grant {
        SandboxGrant::Network => (
            "Allow network access?",
            " Allowing it for the chat lets every command here use the network.",
        ),
        SandboxGrant::Write { .. } => (
            "Allow writing to this folder?",
            " Allowing it for the chat lets every command here write there.",
        ),
        SandboxGrant::Unsandboxed => ("Run without the sandbox?", ""),
    };
    let blocked = input["reason"].as_str().unwrap_or_default();
    Some((
        title.into(),
        format!("{blocked} If you allow it, the command runs again from the start.{covers}")
            .trim_start()
            .into(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_setting_starts_on_and_survives_a_restart() {
        let dir = tempfile::tempdir().unwrap();
        let sandboxes = CommandSandboxes::open(dir.path());
        assert!(sandboxes.status(false).enabled);
        sandboxes.change(false).unwrap();
        assert!(!sandboxes.active());
        assert!(!CommandSandboxes::open(dir.path()).status(false).enabled);
    }

    #[test]
    fn a_cloud_computer_runs_commands_as_before() {
        let dir = tempfile::tempdir().unwrap();
        let sandboxes = CommandSandboxes::open(dir.path());
        sandboxes.set_hosted();
        assert!(!sandboxes.active() && !sandboxes.status(false).enabled);
    }

    #[test]
    fn a_prompt_says_what_it_grants_and_that_the_command_starts_over() {
        let ask = |input| prompt(&input).unwrap();
        let (title, reason) = ask(serde_json::json!({
            "allow": "network", "command": "npm ci", "reason": "The sandbox blocked it."
        }));
        assert_eq!(title, "Allow network access?");
        assert!(reason.contains("again from the start") && reason.contains("every command"));
        let (title, reason) = ask(serde_json::json!({
            "allow": "write", "path": "/shared", "reason": "The sandbox blocked it."
        }));
        assert!(title.contains("folder") && reason.contains("again from the start"));
        // Leaving the sandbox is for this command alone, saved or not.
        let (_, reason) = ask(serde_json::json!({"allow": "unsandboxed", "command": "docker ps"}));
        assert!(!reason.contains("every command"));
    }

    #[test]
    fn a_saved_permission_covers_later_commands_until_it_is_revoked() {
        let dir = tempfile::tempdir().unwrap();
        let rules = crate::permission_rules::PermissionRules::new(dir.path().join("rules.sqlite"));
        let ask = |input: serde_json::Value| {
            zuse_protocol::permission::ToolApproval::new(
                TOOL,
                serde_json::json!({"harness": "zuse", "cwd": "/work", "input": input}),
                "Allow once",
                "Deny",
            )
        };
        let network = ask(serde_json::json!({
            "allow": "network", "command": "npm install", "reason": "The sandbox blocked it."
        }));
        let alone = ask(serde_json::json!({
            "allow": "unsandboxed", "command": "docker ps", "reason": "The sandbox blocked it."
        }));
        rules.save("p", Some("c"), &network).unwrap();
        rules.save("p", Some("c"), &alone).unwrap();
        let saved = |chat: &str, cwd: &str| allowed(rules.snapshot("p", chat).unwrap().rules, cwd);

        let grants = saved("c", "/work");
        assert_eq!(grants.len(), 2);
        for saved in &grants {
            // The network is for every command; leaving the sandbox for one.
            match saved.grant {
                SandboxGrant::Network => assert_eq!(saved.command, None),
                _ => assert_eq!(saved.command.as_deref(), Some("docker ps")),
            }
        }
        assert!(saved("another chat", "/work").is_empty());
        assert!(saved("c", "/elsewhere").is_empty());

        for rule in rules.snapshot("p", "c").unwrap().rules {
            rules.remove("p", "c", &rule.id).unwrap();
        }
        assert!(saved("c", "/work").is_empty());
    }
}
