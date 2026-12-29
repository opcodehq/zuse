//! Saved tool approvals cover one exact input or a named category
//! ([`PermissionGrant`]), scoped to their owning host/project.
use crate::SandboxLevel;
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const LIST: &str = "ListPermissionRules";
pub const UPDATE: &str = "UpdatePermissionRule";
pub const REMOVE: &str = "RemovePermissionRule";
pub const ALLOW_CHAT: &str = "Always allow in this chat";
pub const ALLOW_PROJECT: &str = "Always allow in project";

/// `PermissionRule::tool` of a rule whose input is a [`PermissionGrant`].
pub const GRANT_TOOL: &str = "grant";

/// A category of actions one answer can allow, whichever agent asks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum PermissionGrant {
    /// One command family, such as `git show` or `sed`.
    Command {
        program: String,
    },
    AllCommands,
    Files {
        access: FileAccess,
        scope: FileScope,
    },
    /// Every use of one provider-qualified tool.
    Tool {
        tool: String,
    },
    /// Every tool of one MCP server.
    Server {
        server: String,
    },
    Site {
        host: String,
    },
}

/// Edit access includes reading.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FileAccess {
    Read,
    Edit,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FileScope {
    /// The folder the chat works in, so every worktree of the project.
    Project,
    Folder(String),
    Anywhere,
}

impl PermissionGrant {
    pub fn label(&self) -> String {
        match self {
            Self::Command { program } => format!("{program} commands"),
            Self::AllCommands => "All commands".into(),
            Self::Files { access, scope } => {
                let verb = match access {
                    FileAccess::Read => "Read",
                    FileAccess::Edit => "Edit",
                };
                match scope {
                    FileScope::Project => format!("{verb} files in this project"),
                    FileScope::Folder(folder) => format!("{verb} files in {folder}"),
                    FileScope::Anywhere => format!("{verb} any file"),
                }
            }
            Self::Tool { tool } => tool_name(tool),
            Self::Server { server } => format!("All {} tools", server_name(server)),
            Self::Site { host } => format!("Everything on {host}"),
        }
    }
}

/// One choice of what an answer covers. Its two labels are among the
/// question's options, so a client that only lists options offers it too.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GrantChoice {
    pub label: String,
    pub chat_label: String,
    pub project_label: String,
}
impl GrantChoice {
    /// Only the exact action asked about.
    pub fn exact() -> Self {
        Self {
            label: "Only this one".into(),
            chat_label: ALLOW_CHAT.into(),
            project_label: ALLOW_PROJECT.into(),
        }
    }
    /// All of `grants` with one answer.
    pub fn of(grants: &[PermissionGrant]) -> Self {
        let label = match grants {
            [PermissionGrant::Command { .. }, _, ..] => {
                let programs: Vec<_> = grants
                    .iter()
                    .filter_map(|grant| match grant {
                        PermissionGrant::Command { program } => Some(program.as_str()),
                        _ => None,
                    })
                    .collect();
                format!("{} commands", programs.join(", "))
            }
            grants => grants
                .iter()
                .map(PermissionGrant::label)
                .collect::<Vec<_>>()
                .join(", "),
        };
        Self {
            chat_label: format!("{ALLOW_CHAT}: {label}"),
            project_label: format!("{ALLOW_PROJECT}: {label}"),
            label,
        }
    }
}

/// `mcp__linear__save_issue` reads "Linear: save issue".
fn tool_name(tool: &str) -> String {
    let name = tool.rsplit(':').next().unwrap_or(tool);
    match name
        .strip_prefix("mcp__")
        .and_then(|name| name.split_once("__"))
    {
        Some((server, tool)) => format!("{}: {}", server_name(server), tool.replace('_', " ")),
        None => name.replace('_', " "),
    }
}

fn server_name(server: &str) -> String {
    let name = server.replace('_', " ");
    let mut letters = name.chars();
    letters
        .next()
        .map(|first| first.to_uppercase().chain(letters).collect())
        .unwrap_or_default()
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolApproval {
    /// Provider-qualified tool name, so different harnesses cannot share grants.
    pub tool: String,
    /// Complete input, never a truncated UI preview or a shell prefix.
    pub input: Value,
    pub allow_label: String,
    pub deny_label: String,
    /// Escalations and sensitive operations cannot be silenced by a saved rule.
    #[serde(default)]
    pub force_prompt: bool,
}
impl ToolApproval {
    pub fn new(tool: impl Into<String>, input: Value, allow: &str, deny: &str) -> Self {
        Self {
            tool: tool.into(),
            input,
            allow_label: allow.into(),
            deny_label: deny.into(),
            force_prompt: false,
        }
    }
}

/// Display-only permission context. This never participates in rule evaluation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum PermissionAction {
    FileWrite { path: String },
    Command { command: String },
    Network { url: String },
    Other { tool: String, summary: String },
}
impl PermissionAction {
    pub fn from_tool_input(tool: &str, input: &Value) -> Self {
        if tool == GRANT_TOOL
            && let Ok(grant) = serde_json::from_value::<PermissionGrant>(input.clone())
        {
            let label = grant.label();
            return match grant {
                PermissionGrant::Command { .. } | PermissionGrant::AllCommands => {
                    Self::Command { command: label }
                }
                PermissionGrant::Files {
                    access: FileAccess::Edit,
                    ..
                } => Self::FileWrite { path: label },
                PermissionGrant::Site { .. } => Self::Network { url: label },
                _ => Self::Other {
                    tool: tool.into(),
                    summary: label,
                },
            };
        }
        let input = if input.get("harness").is_some() && input.get("cwd").is_some() {
            input.get("input").unwrap_or(input)
        } else {
            input
        };
        if let Some(command) = input.get("command") {
            let command = command.as_str().map(str::to_owned).or_else(|| {
                let parts = command.as_array()?;
                Some(
                    parts
                        .iter()
                        .map(Value::as_str)
                        .collect::<Option<Vec<_>>>()?
                        .join(" "),
                )
            });
            if let Some(command) = command.filter(|command| !command.is_empty()) {
                return Self::Command { command };
            }
        }
        let name = tool.to_ascii_lowercase();
        if name.contains("write") || name.contains("edit") || name.contains("filechange") {
            if let Some(path) = input
                .get("file_path")
                .or_else(|| input.get("path"))
                .and_then(Value::as_str)
            {
                return Self::FileWrite { path: path.into() };
            }
            if let Some(changes) = input.get("changes").and_then(Value::as_array) {
                let paths: Vec<_> = changes
                    .iter()
                    .filter_map(|change| change.get("path").and_then(Value::as_str))
                    .collect();
                if !paths.is_empty() {
                    return Self::FileWrite {
                        path: paths.join(", "),
                    };
                }
            }
        }
        if let Some(url) = input.get("url").and_then(Value::as_str) {
            return Self::Network { url: url.into() };
        }
        let tool = tool_name(tool);
        let summary = ["summary", "title", "file_path", "path", "pattern"]
            .iter()
            .find_map(|key| input.get(*key)?.as_str())
            .unwrap_or(&tool)
            .to_owned();
        Self::Other { tool, summary }
    }
    pub fn detail(&self) -> &str {
        match self {
            Self::FileWrite { path } => path,
            Self::Command { command } => command,
            Self::Network { url } => url,
            Self::Other { summary, .. } => summary,
        }
    }
    pub fn headline(&self) -> String {
        match self {
            Self::FileWrite { .. } => "Edit this file?".into(),
            Self::Command { .. } => "Run this command?".into(),
            Self::Network { .. } => "Open this page?".into(),
            Self::Other { tool, summary } if reads_file(tool) && summary != tool => {
                "Read this file?".into()
            }
            Self::Other { tool, .. } => match tool.to_ascii_lowercase().as_str() {
                "glob" | "grep" | "ls" | "find" => "Search files?".into(),
                _ => format!("Use {tool}?"),
            },
        }
    }
    /// The title and body of the card for a question the agent worded as
    /// `header` and `question`. Its own words stay when they aren't the raw
    /// call, which comes as JSON after an empty line.
    pub fn card(&self, header: &str, question: &str) -> (String, String) {
        let Self::Other { tool, summary } = self else {
            return (self.headline(), self.detail().to_owned());
        };
        let Some(fields) = question.split_once("\n\n").and_then(|(_, call)| {
            serde_json::from_str::<serde_json::Map<String, Value>>(call).ok()
        }) else {
            return (header.to_owned(), question.to_owned());
        };
        if reads_file(tool) && summary != tool {
            return (self.headline(), summary.clone());
        }
        let text = |value: &Value| {
            value
                .as_str()
                .map_or_else(|| value.to_string(), str::to_owned)
        };
        let body = match fields.values().next() {
            Some(only) if fields.len() == 1 => text(only),
            _ => fields
                .iter()
                .map(|(name, value)| format!("{}: {}", name.replace('_', " "), text(value)))
                .collect::<Vec<_>>()
                .join("\n"),
        };
        (self.headline(), body)
    }
}

fn reads_file(tool: &str) -> bool {
    matches!(
        tool.to_ascii_lowercase().as_str(),
        "read" | "read file" | "read image" | "notebookread"
    )
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApprovalPrompt {
    #[serde(default)]
    pub persistent_allowed: bool,
    pub action: PermissionAction,
    pub allow_label: String,
    pub deny_label: String,
    /// What a lasting answer can cover, the suggested choice first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub choices: Vec<GrantChoice>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RuleEffect {
    Allow,
    Ask,
    Deny,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PermissionRule {
    pub id: String,
    pub project: String,
    /// None means the project default; a chat rule takes precedence.
    pub chat_id: Option<String>,
    pub tool: String,
    pub input: Value,
    pub effect: RuleEffect,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PermissionAudit {
    pub at: i64,
    pub chat_id: String,
    pub tool: String,
    pub decision: String,
    pub source: String,
    pub rule_id: Option<String>,
    /// Input digest and policy, or the scope affected by a rule mutation.
    pub details: Value,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PermissionSnapshot {
    pub project: String,
    pub rules: Vec<PermissionRule>,
    pub activity: Vec<PermissionAudit>,
    /// The access of the chat's running turn, at most what a chat it creates
    /// may have. None when nothing runs, and from older engines.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub running_access: Option<SandboxLevel>,
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn legacy_questions_have_no_approval_authority() {
        let question:crate::UserInputQuestion=serde_json::from_value(serde_json::json!({"id":"q","header":"Approve tool","question":"Yes?","options":["Yes","No"]})).unwrap();
        assert!(question.approval.is_none());
        assert!(
            serde_json::to_value(question)
                .unwrap()
                .get("approval")
                .is_none()
        );
    }
    #[test]
    fn display_actions_preserve_complete_commands() {
        let action = PermissionAction::from_tool_input(
            "pi:bash",
            &serde_json::json!({"command":["cargo","test","--lib"]}),
        );
        assert_eq!(action.detail(), "cargo test --lib");
        let read = PermissionAction::from_tool_input(
            "claude:Read",
            &serde_json::json!({"file_path":"/data/a.csv"}),
        );
        let card = |action: &PermissionAction, call: &str| {
            action.card("Approve it", &format!("Allow this action?\n\n{call}"))
        };
        assert_eq!(
            card(&read, r#"{"file_path":"/data/a.csv","limit":20}"#),
            ("Read this file?".into(), "/data/a.csv".into())
        );
        let outside = PermissionAction::from_tool_input(
            "claude:mcp__linear__save_issue",
            &serde_json::json!({}),
        );
        assert_eq!(
            card(&outside, r#"{"issue_id":7,"title":"Fix it"}"#),
            (
                "Use Linear: save issue?".into(),
                "issue id: 7\ntitle: Fix it".into()
            )
        );
        // Words, or a call that was cut off, stay as they are.
        assert_eq!(
            card(&outside, r#"{"title":"Fi"#),
            (
                "Approve it".into(),
                "Allow this action?\n\n{\"title\":\"Fi".into()
            )
        );
    }
    #[test]
    fn grants_name_what_they_cover() {
        let command = |program: &str| PermissionGrant::Command {
            program: program.into(),
        };
        let choice = GrantChoice::of(&[command("git show"), command("sed")]);
        assert_eq!(choice.label, "git show, sed commands");
        assert_eq!(
            choice.chat_label,
            "Always allow in this chat: git show, sed commands"
        );
        let folder = PermissionGrant::Files {
            access: FileAccess::Read,
            scope: FileScope::Folder("/data".into()),
        };
        assert_eq!(folder.label(), "Read files in /data");
        let saved = serde_json::to_value(&folder).unwrap();
        assert_eq!(
            PermissionAction::from_tool_input(GRANT_TOOL, &saved).detail(),
            "Read files in /data"
        );
        let tool = PermissionGrant::Tool {
            tool: "claude:mcp__linear__save_issue".into(),
        };
        assert_eq!(tool.label(), "Linear: save issue");
    }
}
