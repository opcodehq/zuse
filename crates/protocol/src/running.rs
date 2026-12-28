//! What Zuse is running on one computer right now, for Settings → Diagnostics.
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Kind {
    /// Zuse itself and its helpers.
    Zuse,
    Agent,
    McpServer,
    /// A command an agent runs.
    Tool,
    Terminal,
    DevServer,
    /// What a newer engine calls something else.
    #[serde(other)]
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatName {
    pub id: String,
    pub title: Option<String>,
}

/// One thing that runs, with the processes that belong to it. Every process
/// is counted in one item only, so the items add up.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Item {
    /// Names this item and never a later one that got the same process id.
    pub id: String,
    /// The item that started it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    pub kind: Kind,
    /// Which agent it is, as a [`crate::HarnessId`]. Text, so that a client
    /// can read a list with an agent it doesn't know.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat: Option<ChatName>,
    /// Where a dev server answers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    /// Percent of one processor, so it can be above 100.
    pub cpu: f32,
    pub memory_bytes: u64,
}

impl Item {
    /// Zuse cannot stop itself from here.
    pub fn can_stop(&self) -> bool {
        !matches!(self.kind, Kind::Zuse | Kind::Other)
    }
}

/// `RunningNow` reply.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Running {
    pub measured_at: DateTime<Utc>,
    pub processors: usize,
    pub memory_total_bytes: u64,
    /// An item comes after the one that started it.
    pub items: Vec<Item>,
}

/// `StopRunning` request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StopRequest {
    pub id: String,
    /// The person was told what ends with it and still wants to stop it.
    #[serde(default)]
    pub confirmed: bool,
}

/// `StopRunning` reply.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Stopped {
    Stopped,
    /// It had already ended.
    Gone,
    /// Nothing was stopped: it would end an agent's run. Ask, then confirm.
    EndsRun,
    /// Nothing was stopped: a program still runs in the terminal.
    EndsProgram,
}

/// `RecentErrors` reply, the newest first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunError {
    pub at: DateTime<Utc>,
    pub chat: ChatName,
    pub message: String,
}
