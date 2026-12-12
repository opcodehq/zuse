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
