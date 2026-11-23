//! What a model row runs on, derived only from data the picker already has.
//! Both shells use it for the trailing model-picker badge and the selected-model tooltip.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A sign-in or subscription the person owns (CLI login, Codex, SuperGrok).
    Subscription,
    /// An API key: the person's own or the workspace's server-side key.
    Key,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunsOn {
    pub kind: Kind,
    /// Icon asset name without the `icons/` prefix or `.svg` suffix.
    pub glyph: &'static str,
    pub tooltip: String,
}

impl RunsOn {
    fn subscription(glyph: &'static str, tooltip: String) -> Self {
        Self {
            kind: Kind::Subscription,
            glyph,
            tooltip,
        }
    }
    fn key(tooltip: String) -> Self {
        Self {
            kind: Kind::Key,
            glyph: "key-minimalistic",
            tooltip,
        }
    }
}

fn workspace_key(workspace: Option<&str>) -> String {
    match workspace.map(str::trim).filter(|name| !name.is_empty()) {
        Some(name) => format!("Runs on the {name} workspace key"),
        None => "Runs on a workspace key".into(),
    }
}

/// Models offered by an engine harness (`provider` is the harness id, such as
/// `claude-code` or `zuse`). Returns `None` when the source can't be told apart.
pub fn harness(provider: &str, model: &str, workspace: Option<&str>) -> Option<RunsOn> {
    if provider == "zuse" {
        let mut parts = model.splitn(3, '/');
        return match (parts.next(), parts.next(), parts.next()) {
            (Some("workspace"), Some(_), Some(_)) => Some(RunsOn::key(workspace_key(workspace))),
            (Some("api"), Some(_), Some(_)) => {
                Some(RunsOn::key("Runs on your own API connection".into()))
            }
            (Some("chatgpt"), Some(_), None) => Some(RunsOn::subscription(
                "codex-mark",
                "Runs on your Codex subscription".into(),
            )),
            (Some("supergrok"), Some(_), None) => Some(RunsOn::subscription(
                "grok-mark",
                "Runs on your SuperGrok subscription".into(),
            )),
            (Some("local"), Some(name), Some(_)) => {
                let (glyph, label) = login(name)?;
                Some(RunsOn::subscription(
                    glyph,
                    format!("Runs on your {label} login on this computer"),
                ))
            }
            _ => None,
        };
    }
    let (glyph, label) = login(provider)?;
    Some(RunsOn::subscription(
        glyph,
        format!("Runs on your {label} login"),
    ))
}

/// Harnesses whose models run on that tool's own sign-in. Harnesses that route
/// through their own provider configuration (OpenCode, Pi, Hermes, custom ACP)
/// are not distinguishable here and get no badge.
fn login(id: &str) -> Option<(&'static str, &'static str)> {
    Some(match id {
        "claude-code" | "claude" => ("claude-mark", "Claude Code"),
        "codex" => ("codex-mark", "Codex"),
        "cursor" => ("cursor-mark", "Cursor"),
        "gemini" | "acp-gemini" => ("gemini-mark", "Gemini"),
        "grok" => ("grok-mark", "Grok"),
        "kiro" => ("kiro-mark", "Kiro"),
        "devin" => ("devin-mark", "Devin"),
        "antigravity" => ("antigravity-mark", "Antigravity"),
        _ => return None,
    })
}

/// Cloud chats run on the connection chosen in the creation picker.
/// `scope` is the connection's `connectionScope` (`organization` or personal).
pub fn cloud_connection(
    agent: &str,
    method: Option<&str>,
    scope: Option<&str>,
    workspace: Option<&str>,
) -> RunsOn {
    let workspace_scope = scope == Some("organization");
    if method == Some("api-key") || workspace_scope {
        return RunsOn::key(if workspace_scope {
            workspace_key(workspace)
        } else {
            "Runs on your personal key".into()
        });
    }
    let (glyph, label) = login(agent).unwrap_or(("zuse-logo", "agent"));
    RunsOn::subscription(glyph, format!("Runs on your {label} subscription"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::prelude::v1::test;

    #[test]
    fn harness_sources_are_named_by_model_namespace() {
        assert_eq!(
            harness("zuse", "workspace/claude/claude-test", Some("Acme"))
                .map(|r| (r.kind, r.tooltip)),
            Some((Kind::Key, "Runs on the Acme workspace key".into()))
        );
        assert_eq!(
            harness("zuse", "workspace/codex/gpt", None)
                .unwrap()
                .tooltip,
            "Runs on a workspace key"
        );
        assert_eq!(
            harness("zuse", "chatgpt/gpt-test", None).unwrap().tooltip,
            "Runs on your Codex subscription"
        );
        assert_eq!(
            harness("zuse", "local/claude/claude-opus", None)
                .unwrap()
                .tooltip,
            "Runs on your Claude Code login on this computer"
        );
        assert_eq!(
            harness("zuse", "api/conn/model", None).unwrap().kind,
            Kind::Key
        );
        assert_eq!(
            harness("claude-code", "opus", None).unwrap().tooltip,
            "Runs on your Claude Code login"
        );
        assert!(harness("opencode", "anthropic/claude", None).is_none());
        assert!(harness("zuse", "default", None).is_none());
    }

    #[test]
    fn cloud_connections_follow_their_scope_and_method() {
        assert_eq!(
            cloud_connection(
                "claude",
                Some("api-key"),
                Some("organization"),
                Some("Acme")
            )
            .tooltip,
            "Runs on the Acme workspace key"
        );
        assert_eq!(
            cloud_connection("codex", Some("api-key"), None, None).tooltip,
            "Runs on your personal key"
        );
        assert_eq!(
            cloud_connection("codex", Some("device-code"), Some("personal"), None).tooltip,
            "Runs on your Codex subscription"
        );
    }
}
