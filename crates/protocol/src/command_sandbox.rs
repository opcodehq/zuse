//! Whether commands run by the Zuse agent are sandboxed on a computer, and how
//! each access level says so. The access level itself is still the only thing
//! a chat chooses.
use crate::{HarnessId, SandboxLevel};
use serde::{Deserialize, Serialize};

/// The approval tool a blocked command asks through.
pub const TOOL: &str = "zuse:sandbox";

/// Why a computer cannot sandbox commands. Clients put it in words.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SandboxUnavailable {
    /// Its Linux was built or started without Landlock.
    Landlock,
    /// It has a sandbox, and did not let Zuse start it.
    Refused,
    /// Zuse knows no sandbox for its operating system.
    #[serde(other)]
    System,
}

/// `GetCommandSandbox` parameters.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct CommandSandboxQuery {
    /// The chat the answer is about, when there is one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chat_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommandSandboxStatus {
    /// The computer's setting. On unless someone turned it off.
    pub enabled: bool,
    /// Commands then run as they did before, after the approvals the chat
    /// asks for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unavailable: Option<SandboxUnavailable>,
    /// An Intern runs the chat asked about, so its commands have no sandbox.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub intern: bool,
}

/// `SetCommandSandbox` parameters.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommandSandboxChange {
    pub enabled: bool,
}

/// The access menu's line for `level` in a chat whose commands Zuse knows the
/// limits of. `None` leaves the level's ordinary description: for an agent
/// that keeps its own limits, and while nothing is known yet.
pub fn access_description(
    level: SandboxLevel,
    harness: &HarnessId,
    status: Option<&CommandSandboxStatus>,
) -> Option<&'static str> {
    // Codex brings its own sandbox, set by the same access level.
    let codex = *harness == HarnessId::Codex;
    if !codex && *harness != HarnessId::Zuse {
        return None;
    }
    let status = if codex { None } else { Some(status?) };
    if level == SandboxLevel::DangerFullAccess {
        return Some("No approvals and no sandbox.");
    }
    if level == SandboxLevel::Auto {
        return codex.then_some("Reviews actions in a sandbox.");
    }
    Some(match status {
        Some(status) if status.intern => "Interns run without a sandbox.",
        Some(status) if status.unavailable.is_some() => "No sandbox on this computer.",
        Some(status) if !status.enabled => "The sandbox is off.",
        _ => "Commands run in a sandbox.",
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_level_says_what_holds_commands_back() {
        let on = CommandSandboxStatus {
            enabled: true,
            unavailable: None,
            intern: false,
        };
        let off = CommandSandboxStatus {
            enabled: false,
            ..on.clone()
        };
        let missing = CommandSandboxStatus {
            unavailable: Some(SandboxUnavailable::Landlock),
            ..on.clone()
        };
        let intern = CommandSandboxStatus {
            intern: true,
            ..on.clone()
        };
        let ask = SandboxLevel::WorkspaceWrite;
        for (status, says) in [
            (&on, "in a sandbox."),
            (&off, "sandbox is off."),
            (&missing, "No sandbox on this computer."),
            (&intern, "without a sandbox."),
        ] {
            let line = access_description(ask, &HarnessId::Zuse, Some(status)).unwrap();
            assert!(line.ends_with(says), "{line}");
        }
        let full = SandboxLevel::DangerFullAccess;
        for harness in [HarnessId::Zuse, HarnessId::Codex] {
            let line = access_description(full, &harness, Some(&on)).unwrap();
            assert!(line.contains("no sandbox"));
        }
        for level in [ask, full] {
            assert_eq!(access_description(level, &HarnessId::Zuse, None), None);
            // Zuse knows nothing about the limits other agents keep.
            let other = access_description(level, &HarnessId::ClaudeCode, Some(&on));
            assert_eq!(other, None);
        }
    }

    #[test]
    fn a_reason_from_a_newer_engine_is_still_a_reason() {
        let status: CommandSandboxStatus =
            serde_json::from_str(r#"{"enabled":true,"unavailable":"somethingNew"}"#).unwrap();
        assert_eq!(status.unavailable, Some(SandboxUnavailable::System));
    }
}
