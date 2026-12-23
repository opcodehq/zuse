//! This computer's command sandbox: its setting, what it can do, and what
//! each chat already allowed. The harness enforces it; the access level of
//! the chat decides how strictly.
use crate::{EngineError, now_ms, sessions::SessionsEngine};
use serde::{Deserialize, Serialize};
use std::{
    io::Write,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError},
};
use zuse_harness::{
    native_tools::sandboxed::SavedGrant,
    processes::{SandboxGrant, sandbox},
};
use zuse_protocol::{
    Chat, HarnessId, SandboxLevel,
    command_sandbox::{CommandSandboxChange, CommandSandboxStatus, TOOL},
    permission::{PermissionRule, RuleEffect},
};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Saved {
    enabled: bool,
    /// When this computer first ran with the sandbox. Older chats changed.
    since: i64,
    introduced: bool,
}

type Grants = Box<dyn Fn(&str, &str) -> Vec<SavedGrant> + Send + Sync>;

#[derive(Clone)]
pub struct CommandSandboxes(Arc<Inner>);
struct Inner {
    path: PathBuf,
    saved: Mutex<Saved>,
    grants: OnceLock<Grants>,
}

impl CommandSandboxes {
    pub fn open(data_dir: &Path) -> Self {
        let path = data_dir.join("command-sandbox.json");
        let read = std::fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok());
        let known = read.is_some();
        let sandboxes = Self(Arc::new(Inner {
            path,
            saved: Mutex::new(read.unwrap_or(Saved {
                enabled: true,
                since: now_ms(),
                introduced: false,
            })),
            grants: OnceLock::new(),
        }));
        if !known && let Err(error) = sandboxes.save(&sandboxes.saved()) {
            tracing::warn!(%error, "command sandbox setting could not be saved");
        }
        sandboxes
    }
    fn saved(&self) -> MutexGuard<'_, Saved> {
        self.0.saved.lock().unwrap_or_else(PoisonError::into_inner)
    }
    fn save(&self, saved: &Saved) -> Result<(), EngineError> {
        let parent = self.0.path.parent().expect("settings have a data folder");
        std::fs::create_dir_all(parent)?;
        let mut file = tempfile::NamedTempFile::new_in(parent)?;
        serde_json::to_writer(&mut file, saved)
            .map_err(|error| EngineError::Other(error.to_string()))?;
        file.flush()?;
        file.persist(&self.0.path)
            .map_err(|error| EngineError::Io(error.error))?;
        Ok(())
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

    /// Whether commands are sandboxed at the levels that call for it. Checking
    /// the computer starts a process the first time, so not on an async thread.
    pub(crate) fn active(&self) -> bool {
        self.saved().enabled && sandbox::support().is_ok()
    }

    pub fn status(&self, chats: &[Chat]) -> CommandSandboxStatus {
        let unavailable = sandbox::support().err();
        let saved = self.saved().clone();
        CommandSandboxStatus {
            introduce: saved.enabled
                && !saved.introduced
                && unavailable.is_none()
                && chats.iter().any(|chat| changed(chat, saved.since)),
            enabled: saved.enabled,
            unavailable,
        }
    }

    pub fn change(&self, change: &CommandSandboxChange) -> Result<(), EngineError> {
        let mut current = self.saved();
        let mut next = current.clone();
        next.enabled = change.enabled.unwrap_or(next.enabled);
        // Someone who found the setting knows about it.
        next.introduced |= change.introduced || change.enabled.is_some();
        self.save(&next)?;
        *current = next;
        Ok(())
    }
}

/// Whether the sandbox changed what this chat's commands may do.
fn changed(chat: &Chat, since: i64) -> bool {
    !chat.archived
        && chat.created_at.timestamp_millis() < since
        && chat.config.as_ref().is_some_and(|config| {
            config.harness == HarnessId::Zuse && config.sandbox != SandboxLevel::DangerFullAccess
        })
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

/// How an approval for `input` reads: a title, and why it is being asked.
pub(crate) fn prompt(input: &serde_json::Value) -> Option<(String, String)> {
    let grant: SandboxGrant = serde_json::from_value(input.clone()).ok()?;
    let title = match grant {
        SandboxGrant::Network => "Allow network access?",
        SandboxGrant::Write { .. } => "Allow writing here?",
        SandboxGrant::Unsandboxed => "Run without the sandbox?",
    };
    Some((
        title.into(),
        input["reason"].as_str().unwrap_or_default().into(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chat(harness: &str, access: &str, created: &str) -> Chat {
        serde_json::from_value(serde_json::json!({
            "id": "c", "deviceId": "d", "archived": false, "createdAt": created,
            "config": {"harness": harness, "sandbox": access}
        }))
        .unwrap()
    }

    #[test]
    fn the_setting_starts_on_and_survives_a_restart() {
        let dir = tempfile::tempdir().unwrap();
        let sandboxes = CommandSandboxes::open(dir.path());
        assert!(sandboxes.status(&[]).enabled);
        let off = CommandSandboxChange {
            enabled: Some(false),
            introduced: false,
        };
        sandboxes.change(&off).unwrap();
        assert!(!sandboxes.active());
        assert!(!CommandSandboxes::open(dir.path()).status(&[]).enabled);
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

    #[test]
    fn only_older_chats_it_changed_are_introduced_and_only_once() {
        let since = now_ms();
        let old = "2020-01-01T00:00:00Z";
        assert!(changed(&chat("zuse", "workspace-write", old), since));
        assert!(!changed(&chat("zuse", "danger-full-access", old), since));
        assert!(!changed(&chat("codex", "workspace-write", old), since));
        let new = "2999-01-01T00:00:00Z";
        assert!(!changed(&chat("zuse", "workspace-write", new), since));

        let dir = tempfile::tempdir().unwrap();
        let sandboxes = CommandSandboxes::open(dir.path());
        let chats = [chat("zuse", "workspace-write", old)];
        // Nothing changed on a computer that cannot sandbox commands.
        assert_eq!(
            sandboxes.status(&chats).introduce,
            sandbox::support().is_ok()
        );
        let seen = CommandSandboxChange {
            enabled: None,
            introduced: true,
        };
        sandboxes.change(&seen).unwrap();
        let status = CommandSandboxes::open(dir.path()).status(&chats);
        assert!(status.enabled && !status.introduce);
    }
}
