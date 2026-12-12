//! Per-chat desktop activity and the exact observed target. Images are fetched separately.
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Permission {
    pub name: String,
    pub granted: bool,
    pub description: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetupStatus {
    pub platform: String,
    pub executable: Option<String>,
    pub configured: bool,
    pub enabled: bool,
    pub ready: bool,
    pub permissions: Vec<Permission>,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct State {
    pub revision: u64,
    /// The agent turn this belongs to. Zero between turns.
    #[serde(default)]
    pub turn: u64,
    pub phase: String,
    pub tool: Option<String>,
    /// Display name of the watched app. `pid` identifies it.
    pub app: Option<String>,
    #[serde(default)]
    pub pid: Option<u64>,
    pub window_id: Option<u64>,
    pub title: Option<String>,
    pub updated_at: Option<String>,
    pub captured_at: Option<String>,
    pub error: Option<String>,
}

impl State {
    /// The process and window the agent has actually observed. There is
    /// nothing to watch until this exists.
    pub fn target(&self) -> Option<(u64, u64)> {
        self.pid.zip(self.window_id)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Preview {
    #[serde(default)]
    pub streaming: bool,
    pub state: State,
    pub frame: Option<crate::simulators::Frame>,
    pub live: bool,
}

/// Set to `1` on the injected MCP server while Settings → Computer use is on.
pub const MCP_ENV: &str = "ZUSE_COMPUTER_USE";

/// Every desktop tool Zuse offers. The native schemas define them; a test in
/// `zuse-mcp` keeps the two lists equal.
pub const TOOLS: &[&str] = &[
    "desktop_apps",
    "desktop_batch",
    "desktop_browser",
    "desktop_capture",
    "desktop_click",
    "desktop_execute",
    "desktop_input",
    "desktop_installed_apps",
    "desktop_key",
    "desktop_launch",
    "desktop_menu",
    "desktop_observe",
    "desktop_paste",
    "desktop_pause",
    "desktop_pointer",
    "desktop_resume",
    "desktop_scroll",
    "desktop_select_text",
    "desktop_status",
    "desktop_type",
    "desktop_wait",
    "desktop_windows",
];

impl crate::McpServer {
    /// Settings → Computer use is the user's authorization for desktop tools
    /// in every chat, so agents' own approval requests for them need no card.
    /// Only for Zuse's injected server, and only to skip the question: the
    /// host checks the switch, plan mode and the live turn on every call.
    pub fn authorizes_desktop_tool(&self, tool: &str) -> bool {
        self.name == "zuse"
            && self.env.get(MCP_ENV).is_some_and(|value| value == "1")
            && TOOLS.contains(&tool)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_injected_server_with_computer_use_on_authorizes_known_tools() {
        let server = |name: &str, env: Option<&str>| crate::McpServer {
            name: name.into(),
            env: env
                .map(|value| (MCP_ENV.to_owned(), value.to_owned()))
                .into_iter()
                .collect(),
            ..Default::default()
        };
        let on = server("zuse", Some("1"));
        assert!(TOOLS.iter().all(|tool| on.authorizes_desktop_tool(tool)));
        for tool in ["desktop_act", "desktop_", "create_chat", "desktop_click "] {
            assert!(!on.authorizes_desktop_tool(tool), "{tool}");
        }
        for other in [
            server("zuse", None),
            server("zuse", Some("0")),
            server("zuse", Some("true")),
            server("zuse2", Some("1")),
        ] {
            assert!(!other.authorizes_desktop_tool("desktop_click"), "{other:?}");
        }
    }
}
