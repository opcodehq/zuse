//! Whether commands run by Zuse's own agent are sandboxed on a computer, and
//! how each access level says so. The access level itself is still the only
//! thing a chat chooses.
use crate::{HarnessId, SandboxLevel};
use serde::{Deserialize, Serialize};

/// The approval tool a blocked command asks through.
pub const TOOL: &str = "zuse:sandbox";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommandSandboxStatus {
    /// The computer's setting. On unless someone turned it off.
    pub enabled: bool,
    /// Why this computer cannot sandbox commands. Commands then run as they
    /// did before, after the approvals the chat asks for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unavailable: Option<String>,
    /// Chats from before the sandbox now use it, and nobody was told yet.
    #[serde(default)]
    pub introduce: bool,
}

/// `SetCommandSandbox` parameters. Omitted fields stay as they are.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct CommandSandboxChange {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    /// The note about existing chats was shown.
    pub introduced: bool,
}

/// The access menu's line for `level`, with what holds commands back there.
/// `None` leaves the level's ordinary description: nothing is known yet.
pub fn access_description(
    level: SandboxLevel,
    harness: &HarnessId,
    status: Option<&CommandSandboxStatus>,
) -> Option<&'static str> {
    if level == SandboxLevel::DangerFullAccess {
        return Some("No approvals, no sandbox.");
    }
    let sandboxed = match harness {
        // Codex brings its own, set by the same access level.
        HarnessId::Codex => true,
        HarnessId::Zuse => {
            let status = status?;
            if status.unavailable.is_some() {
                return Some("Asks first. Sandbox unavailable.");
            }
            if !status.enabled {
                return Some("Asks first. Sandbox is off.");
            }
            true
        }
        _ => false,
    };
    Some(match (level, sandboxed) {
        (SandboxLevel::Auto, true) => "Reviews actions. Sandboxed.",
        (SandboxLevel::Auto, false) => "Reviews actions. No sandbox.",
        (_, true) => "Asks first. Commands are sandboxed.",
        (_, false) => "Asks first. No sandbox.",
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_level_says_what_holds_commands_back() {
        let status = |enabled, unavailable: Option<&str>| CommandSandboxStatus {
            enabled,
            unavailable: unavailable.map(str::to_owned),
            introduce: false,
        };
        let on = status(true, None);
        let ask = SandboxLevel::WorkspaceWrite;
        for (status, says) in [
            (&on, "Commands are sandboxed"),
            (&status(false, None), "is off"),
            (&status(true, Some("no Landlock")), "unavailable"),
        ] {
            let line = access_description(ask, &HarnessId::Zuse, Some(status)).unwrap();
            assert!(line.contains(says), "{line}");
        }
        assert_eq!(access_description(ask, &HarnessId::Zuse, None), None);
        for harness in [HarnessId::Zuse, HarnessId::Codex, HarnessId::ClaudeCode] {
            let full = access_description(SandboxLevel::DangerFullAccess, &harness, Some(&on));
            assert!(full.unwrap().contains("no sandbox"));
        }
        // This computer's setting says nothing about another agent's commands.
        let other = access_description(ask, &HarnessId::ClaudeCode, Some(&on)).unwrap();
        assert!(other.contains("No sandbox"));
    }
}
