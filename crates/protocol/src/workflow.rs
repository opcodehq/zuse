//! Native workflow runs: a script the agent launches in the background that
//! fans work out to many agents, grouped into phases.
//!
//! A run stays an ordinary [`ToolCall::Unknown`] named [`WORKFLOW_TOOL`] — a
//! new `ToolCall` variant would break every older reader, since the enum has
//! no serde fallback. Its latest phase/agent snapshot rides the call's input
//! under [`WORKFLOW_PROGRESS_KEY`], so each update replaces the previous one
//! in place instead of appending transcript rows.

use serde::{Deserialize, Serialize};

use crate::ToolCall;

/// The tool name a workflow run decodes to.
pub const WORKFLOW_TOOL: &str = "Workflow";
/// Input key carrying the run's latest [`WorkflowProgress`].
pub const WORKFLOW_PROGRESS_KEY: &str = "workflow_progress";
/// Input key carrying the run's name as the harness reported it.
pub const WORKFLOW_NAME_KEY: &str = "workflow_name";

/// Where one workflow agent stands, normalized from the harness's states.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WorkflowAgentState {
    /// Waiting for a concurrency slot.
    Queued,
    Running,
    Done,
    Failed,
}

/// One phase a run declared or entered.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowPhase {
    pub index: u32,
    pub title: String,
}

/// One agent a run started, as last reported. Volatile counters (tokens,
/// heartbeats) are deliberately absent so unchanged runs compare equal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowAgentProgress {
    pub index: u32,
    pub label: String,
    pub state: WorkflowAgentState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phase_index: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phase_title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Epoch milliseconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt_preview: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result_preview: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Latest phase and agent snapshot of a workflow run, both sorted by index.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowProgress {
    #[serde(default)]
    pub phases: Vec<WorkflowPhase>,
    #[serde(default)]
    pub agents: Vec<WorkflowAgentProgress>,
}

impl ToolCall {
    /// A native workflow run (see the module docs).
    pub fn is_workflow_run(&self) -> bool {
        matches!(self, ToolCall::Unknown { name, .. } if name == WORKFLOW_TOOL)
    }

    fn workflow_input(&self) -> Option<&serde_json::Value> {
        match self {
            ToolCall::Unknown { name, input } if name == WORKFLOW_TOOL => input.as_ref(),
            _ => None,
        }
    }

    /// The latest snapshot attached to a workflow run, if any decodes.
    pub fn workflow_progress(&self) -> Option<WorkflowProgress> {
        let value = self.workflow_input()?.get(WORKFLOW_PROGRESS_KEY)?;
        serde_json::from_value(value.clone()).ok()
    }

    /// The run's display name: the harness-reported name, else the name the
    /// launch input gave it.
    pub fn workflow_name(&self) -> Option<&str> {
        let input = self.workflow_input()?;
        [WORKFLOW_NAME_KEY, "name"]
            .iter()
            .find_map(|key| input.get(key).and_then(serde_json::Value::as_str))
            .map(str::trim)
            .filter(|name| !name.is_empty())
    }

    /// A workflow run call: `input` (the launch input, if any) with the
    /// harness-reported name and snapshot layered on top.
    pub fn workflow_run(
        input: Option<&serde_json::Value>,
        name: Option<&str>,
        progress: Option<&WorkflowProgress>,
    ) -> ToolCall {
        let mut map = match input {
            Some(serde_json::Value::Object(map)) => map.clone(),
            _ => serde_json::Map::new(),
        };
        if let Some(name) = name.map(str::trim).filter(|n| !n.is_empty()) {
            map.insert(WORKFLOW_NAME_KEY.into(), name.into());
        }
        if let Some(progress) = progress
            && let Ok(value) = serde_json::to_value(progress)
        {
            map.insert(WORKFLOW_PROGRESS_KEY.into(), value);
        }
        ToolCall::Unknown {
            name: WORKFLOW_TOOL.into(),
            input: (!map.is_empty()).then_some(serde_json::Value::Object(map)),
        }
    }
}
