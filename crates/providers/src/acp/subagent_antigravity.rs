//! Antigravity subagent & `/swarm` visualization on the ACP path.
//!
//! Antigravity (`agy` 1.5+) runs `invoke_subagent` / `start_subagent` /
//! `swarm(action: "add")` children asynchronously in the background: the parent
//! ACP wire call resolves immediately once the child launches, while the
//! child's actual thinking, tool calls, and replies are written incrementally
//! under `~/.gemini/antigravity-acp/brain/`:
//!
//! - `brain/<root>/.system_generated/subagents/<child>.json` — child registry
//!   (`conversationId`, `subagentDescriptor: { typeName, role }`, `state`).
//! - `brain/<child>/.system_generated/messages/*.json` — parent→child inbox;
//!   `sourceMetadata.tool.toolCall.id` correlates 1-to-1 with the parent ACP
//!   wire `toolCallId`, and newer messages detect `send_message` revivals.
//! - `brain/<child>/.system_generated/logs/transcript.jsonl` — child's live
//!   model, thinking, text, and tool call/result steps.
//! - `brain/<root>/.system_generated/messages/*.json` — child→parent inbox;
//!   a report from `sender == <child>` marks the child complete.
//!
//! Every disk parse fails soft so vendor layout tweaks degrade cleanly to the
//! spawn chip rather than breaking the run.

use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Map, Value};
use tokio::sync::{mpsc, oneshot};
use zuse_protocol::{AgentEvent, DoneStatus, ToolCall};

use crate::HarnessError;

use super::antigravity_paths;
use super::normalize::{
    OUTPUT_CAP, antigravity_subagent_spawn_call, antigravity_tool_name, cap_text,
    is_antigravity_mcp_tool, typed_call_from_name_and_args,
};

const POLL_INTERVAL: Duration = Duration::from_millis(300);

pub(crate) fn default_brain_root() -> Option<PathBuf> {
    antigravity_paths::home()
        .ok()
        .map(|home| home.join("antigravity-acp").join("brain"))
}

fn tag(parent: &str, event: AgentEvent) -> AgentEvent {
    AgentEvent::Subagent {
        parent_tool_use_id: parent.to_owned(),
        event: Box::new(event),
    }
}

#[derive(Debug, Clone)]
struct ParentSpawn {
    tool_call_id: String,
    /// Latest normalized spawn chip call (used to refresh the chip in place
    /// once a child's `PLANNER_RESPONSE.model` reveals the concrete model).
    call: ToolCall,
    /// Number of children expected from this spawn call (1 for single/swarm,
    /// `Subagents.len()` for batch calls).
    expected_children: usize,
    /// Optional explicit child ids discovered on the wire (`swarm` `rawOutput.conversation_id`).
    explicit_child_ids: HashSet<String>,
    /// Child conversation ids bound to this parent spawn chip.
    bound_children: Vec<String>,
    /// Whether we already updated the parent chip with a concrete child model.
    model_updated: bool,
    /// Whether this parent chip is currently settled (`Done` emitted).
    settled: bool,
    /// Expected role names (lowercase) for fallback matching when inbox metadata
    /// is missing `toolCall.id`.
    expected_roles: Vec<String>,
}

#[derive(Debug, Default)]
struct ChildTailState {
    parent_tool_call_id: String,
    role: String,
    /// Highest `step_index` already processed from `transcript.jsonl`.
    last_step_index: Option<i64>,
    /// Byte offset cursor into `transcript.jsonl` to avoid re-reading from 0.
    file_offset: u64,
    /// Whether we have already seen at least one `PLANNER_RESPONSE` for this child.
    saw_planner_response: bool,
    /// Pending tool calls emitted from `PLANNER_RESPONSE.tool_calls` awaiting
    /// their matching tool-result steps (FIFO, matching Antigravity's step order).
    pending_tools: VecDeque<String>,
    /// Last observed child->parent report timestamp (RFC3339 or lexical ISO).
    last_report_ts: Option<String>,
    /// Last observed parent->child dispatch timestamp.
    last_dispatch_ts: Option<String>,
    /// Terminal completion state of this child (`None` while running).
    completed: Option<DoneStatus>,
    /// Final drain polls remaining after completion was detected so trailing
    /// `transcript.jsonl` flushes land before `Done`.
    drain_ticks_left: u8,
}

#[derive(Default)]
struct TrackerState {
    spawns: Vec<ParentSpawn>,
    /// `child_conversation_id -> ChildTailState`
    children: HashMap<String, ChildTailState>,
    /// Spawn toolCallIds already observed on the wire (dedup).
    seen_spawns: HashSet<String>,
}

pub(crate) struct AntigravityTracker {
    session_id: String,
    brain_root: Option<PathBuf>,
    event_tx: mpsc::Sender<Result<AgentEvent, HarnessError>>,
    state: Arc<Mutex<TrackerState>>,
    stop_tx: Option<oneshot::Sender<()>>,
}

impl AntigravityTracker {
    pub(crate) fn new(
        session_id: String,
        event_tx: mpsc::Sender<Result<AgentEvent, HarnessError>>,
        brain_root: Option<PathBuf>,
    ) -> Self {
        Self {
            session_id,
            brain_root: brain_root.or_else(default_brain_root),
            event_tx,
            state: Arc::new(Mutex::new(TrackerState::default())),
            stop_tx: None,
        }
    }

    /// Inspect one ACP `session/update` payload for Antigravity subagent /
    /// swarm launches. Returns any immediate lifecycle events (e.g. initial
    /// `Subagent(UserMessage)` so the spawn chip enters `Running` before the
    /// parent's `invoke_subagent` `ToolResult` arrives).
    pub(crate) fn observe(&mut self, update: &Value) -> Vec<AgentEvent> {
        let Some(kind) = update.get("sessionUpdate").and_then(Value::as_str) else {
            return Vec::new();
        };
        if !matches!(kind, "tool_call" | "tool_call_update") {
            return Vec::new();
        }
        if is_antigravity_mcp_tool(update) {
            return Vec::new();
        }
        let id = update
            .get("toolCallId")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if id.is_empty() {
            return Vec::new();
        }
        if update.get("status").and_then(Value::as_str) == Some("failed") {
            let mut state = self.state.lock().expect("antigravity subagent lock");
            if let Some(existing) = state.spawns.iter_mut().find(|s| s.tool_call_id == id)
                && existing.bound_children.is_empty()
                && !existing.settled
            {
                existing.settled = true;
                return vec![tag(
                    id,
                    AgentEvent::Done {
                        status: DoneStatus::Errored,
                        result: None,
                        error: None,
                        session_id: None,
                    },
                )];
            }
            return Vec::new();
        }
        let Some(tool_name) = antigravity_tool_name(update) else {
            return Vec::new();
        };
        let raw = update
            .get("rawInput")
            .filter(|v| !v.is_null())
            .or_else(|| update.get("args").filter(|v| !v.is_null()));
        let raw_output = update.get("rawOutput").filter(|v| !v.is_null());

        let Some(spawn_call) = antigravity_subagent_spawn_call(tool_name, raw, raw_output) else {
            return Vec::new();
        };

        let explicit_child_id = raw_output
            .and_then(|o| o.get("conversation_id"))
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);

        let mut immediate_events = Vec::new();
        {
            let mut state = self.state.lock().expect("antigravity subagent lock");
            if let Some(existing) = state.spawns.iter_mut().find(|s| s.tool_call_id == id) {
                if let Some(cid) = explicit_child_id {
                    existing.explicit_child_ids.insert(cid);
                }
                if spawn_call.subagent_model().is_some() && existing.call.subagent_model().is_none()
                {
                    existing.call = spawn_call;
                    existing.model_updated = true;
                }
            } else if state.seen_spawns.insert(id.to_owned()) {
                let (expected_children, expected_roles, initial_prompt) =
                    extract_spawn_metadata(tool_name, raw);
                let mut explicit_child_ids = HashSet::new();
                if let Some(cid) = explicit_child_id {
                    explicit_child_ids.insert(cid);
                }
                let model_updated = spawn_call.subagent_model().is_some();
                state.spawns.push(ParentSpawn {
                    tool_call_id: id.to_owned(),
                    call: spawn_call,
                    expected_children,
                    explicit_child_ids,
                    bound_children: Vec::new(),
                    model_updated,
                    settled: false,
                    expected_roles,
                });
                // Emit an immediate subagent lifecycle event so Zuse marks the
                // chip `Running` even when `invoke_subagent`'s parent ToolResult
                // returns right away.
                let init_event = match initial_prompt {
                    Some(text) => AgentEvent::UserMessage { text },
                    None => AgentEvent::Notice {
                        message: Some("Starting subagent…".into()),
                    },
                };
                immediate_events.push(tag(id, init_event));
            }
        }

        self.ensure_poller_running();
        immediate_events
    }

    fn ensure_poller_running(&mut self) {
        if self.stop_tx.is_some() {
            return;
        }
        let Some(brain_root) = self.brain_root.clone() else {
            return;
        };
        let (stop_tx, mut stop_rx) = oneshot::channel();
        self.stop_tx = Some(stop_tx);

        let session_id = self.session_id.clone();
        let event_tx = self.event_tx.clone();
        let state = Arc::clone(&self.state);

        tokio::spawn(async move {
            loop {
                let brain_for_poll = brain_root.clone();
                let session_for_poll = session_id.clone();
                let state_for_poll = Arc::clone(&state);
                let events = tokio::task::spawn_blocking(move || {
                    let mut guard = state_for_poll.lock().expect("antigravity subagent lock");
                    poll_once(&brain_for_poll, &session_for_poll, &mut guard)
                })
                .await
                .unwrap_or_default();
                for ev in events {
                    if event_tx.send(Ok(ev)).await.is_err() {
                        return;
                    }
                }
                tokio::select! {
                    _ = &mut stop_rx => {
                        // One final blocking drain before exiting.
                        let brain_for_poll = brain_root.clone();
                        let session_for_poll = session_id.clone();
                        let state_for_poll = Arc::clone(&state);
                        let final_events = tokio::task::spawn_blocking(move || {
                            let mut guard = state_for_poll.lock().expect("antigravity subagent lock");
                            poll_once(&brain_for_poll, &session_for_poll, &mut guard)
                        })
                        .await
                        .unwrap_or_default();
                        for ev in final_events {
                            let _ = event_tx.send(Ok(ev)).await;
                        }
                        return;
                    }
                    _ = tokio::time::sleep(POLL_INTERVAL) => {}
                }
            }
        });
    }

    /// Settle any still-open subagent chips when the session stops, interrupts,
    /// or crashes.
    pub(crate) fn finish_open(&mut self, status: DoneStatus) -> Vec<AgentEvent> {
        if let Some(stop) = self.stop_tx.take() {
            let _ = stop.send(());
        }
        let mut state = self.state.lock().expect("antigravity subagent lock");
        let mut events = Vec::new();
        for spawn in &mut state.spawns {
            if !spawn.settled {
                spawn.settled = true;
                events.push(tag(
                    &spawn.tool_call_id,
                    AgentEvent::Done {
                        status,
                        result: None,
                        error: None,
                        session_id: None,
                    },
                ));
            }
        }
        events
    }
}

impl Drop for AntigravityTracker {
    fn drop(&mut self) {
        if let Some(stop) = self.stop_tx.take() {
            let _ = stop.send(());
        }
    }
}

fn extract_spawn_metadata(
    tool_name: &str,
    raw: Option<&Value>,
) -> (usize, Vec<String>, Option<String>) {
    let Some(raw) = raw else {
        return (1, Vec::new(), None);
    };
    if matches!(tool_name, "invoke_subagent" | "start_subagent")
        && let Some(subs) = raw
            .get("Subagents")
            .or_else(|| raw.get("subagents"))
            .and_then(Value::as_array)
        && !subs.is_empty()
    {
        let roles: Vec<String> = subs
            .iter()
            .filter_map(|entry| {
                entry
                    .get("Role")
                    .or_else(|| entry.get("role"))
                    .or_else(|| entry.get("TypeName"))
                    .and_then(Value::as_str)
                    .map(|s| s.trim().to_ascii_lowercase())
                    .filter(|s| !s.is_empty())
            })
            .collect();
        let prompt = if subs.len() == 1 {
            subs[0]
                .get("Prompt")
                .or_else(|| subs[0].get("prompt"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
        } else {
            let summary: Vec<String> = subs
                .iter()
                .enumerate()
                .filter_map(|(i, entry)| {
                    let role = entry
                        .get("Role")
                        .or_else(|| entry.get("role"))
                        .or_else(|| entry.get("TypeName"))
                        .and_then(Value::as_str)
                        .unwrap_or("Subagent");
                    let prompt = entry
                        .get("Prompt")
                        .or_else(|| entry.get("prompt"))
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())?;
                    Some(format!("{}. **{}**: {}", i + 1, role.trim(), prompt))
                })
                .collect();
            (!summary.is_empty()).then(|| summary.join("\n\n"))
        };
        return (subs.len(), roles, prompt);
    }

    let role = raw
        .get("Role")
        .or_else(|| raw.get("role"))
        .or_else(|| raw.get("name"))
        .or_else(|| raw.get("TypeName"))
        .and_then(Value::as_str)
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty());
    let prompt = raw
        .get("Prompt")
        .or_else(|| raw.get("prompt"))
        .or_else(|| raw.get("brief"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    (1, role.into_iter().collect(), prompt)
}

#[derive(Debug)]
struct SubagentRecord {
    conversation_id: String,
    role: String,
    killed: bool,
}

#[derive(Debug)]
struct InboxMessage {
    sender: String,
    timestamp: String,
    tool_call_id: Option<String>,
}

fn read_subagent_records(brain_root: &Path, session_id: &str) -> Vec<SubagentRecord> {
    let dir = brain_root
        .join(session_id)
        .join(".system_generated")
        .join("subagents");
    let Ok(entries) = fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let Ok(raw) = fs::read_to_string(&path) else {
            continue;
        };
        let Ok(v) = serde_json::from_str::<Value>(&raw) else {
            continue;
        };
        let Some(cid) = v
            .get("conversationId")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let desc = v.get("subagentDescriptor");
        let role = desc
            .and_then(|d| d.get("role").or_else(|| d.get("typeName")))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("Subagent")
            .to_owned();
        let killed = v
            .get("state")
            .and_then(Value::as_str)
            .is_some_and(|s| s.eq_ignore_ascii_case("SUBAGENT_STATE_KILLED"));
        out.push(SubagentRecord {
            conversation_id: cid.to_owned(),
            role,
            killed,
        });
    }
    out
}

fn read_swarm_member_states(
    brain_root: &Path,
    session_id: &str,
) -> HashMap<String, (String, Option<DoneStatus>)> {
    let path = brain_root
        .join(session_id)
        .join("swarm")
        .join("members.json");
    let Ok(raw) = fs::read_to_string(&path) else {
        return HashMap::new();
    };
    let Ok(v) = serde_json::from_str::<Value>(&raw) else {
        return HashMap::new();
    };
    let mut map = HashMap::new();
    let members = v
        .as_array()
        .or_else(|| v.get("members").and_then(Value::as_array));
    if let Some(members) = members {
        for member in members {
            let Some(cid) = member
                .get("conversation_id")
                .or_else(|| member.get("conversationId"))
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            let name = member
                .get("name")
                .or_else(|| member.get("role"))
                .and_then(Value::as_str)
                .unwrap_or("Swarm worker")
                .to_owned();
            let status = member
                .get("status")
                .or_else(|| member.get("state"))
                .and_then(Value::as_str)
                .and_then(|s| match s.to_ascii_lowercase().as_str() {
                    "killed" | "stopped" | "cancelled" | "canceled" => {
                        Some(DoneStatus::Interrupted)
                    }
                    "failed" | "error" | "errored" => Some(DoneStatus::Errored),
                    "done" | "completed" | "parked" => Some(DoneStatus::Completed),
                    _ => None,
                });
            map.insert(cid.to_owned(), (name, status));
        }
    }
    map
}

fn read_inbox_messages(brain_root: &Path, conversation_id: &str) -> Vec<InboxMessage> {
    let dir = brain_root
        .join(conversation_id)
        .join(".system_generated")
        .join("messages");
    let Ok(entries) = fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        if path.file_name().and_then(|n| n.to_str()) == Some("read.json") {
            continue;
        }
        let Ok(raw) = fs::read_to_string(&path) else {
            continue;
        };
        let Ok(v) = serde_json::from_str::<Value>(&raw) else {
            continue;
        };
        let sender = v
            .get("sender")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let timestamp = v
            .get("timestamp")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let tool_call_id = v
            .get("sourceMetadata")
            .and_then(|m| m.get("tool"))
            .and_then(|t| t.get("toolCall"))
            .and_then(|tc| tc.get("id"))
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        out.push(InboxMessage {
            sender,
            timestamp,
            tool_call_id,
        });
    }
    out
}

/// Core synchronous poll tick: discover/bind children, tail their
/// `transcript.jsonl`, detect completions and `send_message` revivals, and
/// return all resulting [`AgentEvent`]s in order.
fn poll_once(brain_root: &Path, session_id: &str, state: &mut TrackerState) -> Vec<AgentEvent> {
    if state.spawns.is_empty() {
        return Vec::new();
    }
    let mut events = Vec::new();

    let records = read_subagent_records(brain_root, session_id);
    let swarm_members = read_swarm_member_states(brain_root, session_id);
    let parent_inbox = read_inbox_messages(brain_root, session_id);

    // Latest report timestamp from each child in the parent's inbox.
    let mut latest_report_by_child: HashMap<String, String> = HashMap::new();
    for msg in &parent_inbox {
        if msg.sender.is_empty() {
            continue;
        }
        latest_report_by_child
            .entry(msg.sender.clone())
            .and_modify(|prev| {
                if msg.timestamp > *prev {
                    *prev = msg.timestamp.clone();
                }
            })
            .or_insert_with(|| msg.timestamp.clone());
    }

    // 1. Bind explicit swarm children (`rawOutput.conversation_id`).
    for spawn in &mut state.spawns {
        let explicit: Vec<String> = spawn.explicit_child_ids.iter().cloned().collect();
        for cid in explicit {
            if !state.children.contains_key(&cid) {
                let role = swarm_members
                    .get(&cid)
                    .map(|(n, _)| n.clone())
                    .unwrap_or_else(|| "Swarm worker".into());
                spawn.bound_children.push(cid.clone());
                state.children.insert(
                    cid,
                    ChildTailState {
                        parent_tool_call_id: spawn.tool_call_id.clone(),
                        role,
                        ..Default::default()
                    },
                );
            }
        }
    }

    // 2. Discover and bind registry children (`subagents/*.json`) via exact
    // `sourceMetadata.tool.toolCall.id`, falling back to role/slot matching.
    for rec in &records {
        if state.children.contains_key(&rec.conversation_id) {
            continue;
        }
        let child_inbox = read_inbox_messages(brain_root, &rec.conversation_id);
        let wire_tool_call_id = child_inbox.iter().find_map(|m| m.tool_call_id.as_deref());

        let matched_idx = match wire_tool_call_id {
            Some(tcid) => state.spawns.iter().position(|s| s.tool_call_id == tcid),
            None => {
                let role_lower = rec.role.to_ascii_lowercase();
                state
                    .spawns
                    .iter()
                    .position(|s| {
                        !s.settled
                            && s.bound_children.len() < s.expected_children
                            && s.expected_roles.iter().any(|r| r == &role_lower)
                    })
                    .or_else(|| {
                        state.spawns.iter().position(|s| {
                            !s.settled && s.bound_children.len() < s.expected_children
                        })
                    })
            }
        };

        if let Some(idx) = matched_idx {
            let parent_id = state.spawns[idx].tool_call_id.clone();
            let last_dispatch_ts = child_inbox
                .iter()
                .filter(|m| m.sender == session_id)
                .map(|m| m.timestamp.clone())
                .max();
            state.spawns[idx]
                .bound_children
                .push(rec.conversation_id.clone());
            state.children.insert(
                rec.conversation_id.clone(),
                ChildTailState {
                    parent_tool_call_id: parent_id,
                    role: rec.role.clone(),
                    last_dispatch_ts,
                    ..Default::default()
                },
            );
        }
    }

    // Build quick lookup of killed registry children.
    let killed_set: HashSet<&str> = records
        .iter()
        .filter(|r| r.killed)
        .map(|r| r.conversation_id.as_str())
        .collect();

    // 3. Tail each bound child's transcript and check completion / revival.
    let child_ids: Vec<String> = state.children.keys().cloned().collect();
    for cid in child_ids {
        let parent_id = state.children[&cid].parent_tool_call_id.clone();
        let multi_child = state
            .spawns
            .iter()
            .find(|s| s.tool_call_id == parent_id)
            .is_some_and(|s| s.expected_children > 1 || s.bound_children.len() > 1);

        // Check for revival (parent sent a newer message to child inbox after last processed report).
        let child_inbox = read_inbox_messages(brain_root, &cid);
        let newest_dispatch = child_inbox
            .iter()
            .filter(|m| m.sender == session_id)
            .map(|m| m.timestamp.clone())
            .max();
        let newest_report = latest_report_by_child.get(&cid).cloned();

        let child = state.children.get_mut(&cid).expect("checked");
        if let Some(ref dispatch_ts) = newest_dispatch {
            let is_revival = child.completed.is_some()
                && child
                    .last_dispatch_ts
                    .as_ref()
                    .is_none_or(|prev| dispatch_ts > prev)
                && child
                    .last_report_ts
                    .as_ref()
                    .is_none_or(|rep| dispatch_ts > rep);
            if is_revival {
                child.completed = None;
                child.drain_ticks_left = 0;
                child.saw_planner_response = false;
                child.last_dispatch_ts = Some(dispatch_ts.clone());
                events.push(tag(
                    &parent_id,
                    AgentEvent::Steered {
                        assistant_message_id: None,
                        next_assistant_message_id: None,
                        message_id: None,
                    },
                ));
                if let Some(spawn) = state
                    .spawns
                    .iter_mut()
                    .find(|s| s.tool_call_id == parent_id)
                {
                    spawn.settled = false;
                }
            } else if child.last_dispatch_ts.is_none() {
                child.last_dispatch_ts = Some(dispatch_ts.clone());
            }
        }

        // Tail transcript.jsonl incrementally.
        let child = state.children.get_mut(&cid).expect("checked");
        let transcript_path = brain_root
            .join(&cid)
            .join(".system_generated")
            .join("logs")
            .join("transcript.jsonl");
        let (tail_events, discovered_model) =
            tail_child_transcript(&transcript_path, &cid, child, multi_child);

        // If the child revealed a concrete model (e.g. gemini-4-hydrogen) and
        // the parent spawn chip didn't have one yet, refresh the parent chip
        // in place so Zuse renders the real model badge.
        if let Some(model) = discovered_model
            && let Some(spawn) = state
                .spawns
                .iter_mut()
                .find(|s| s.tool_call_id == parent_id)
            && !spawn.model_updated
        {
            spawn.model_updated = true;
            if let ToolCall::Unknown { ref mut input, .. } = spawn.call {
                let mut obj = input
                    .as_ref()
                    .and_then(Value::as_object)
                    .cloned()
                    .unwrap_or_else(Map::new);
                obj.insert("model".into(), Value::String(model));
                *input = Some(Value::Object(obj));
            }
            events.push(AgentEvent::ToolCall {
                id: spawn.tool_call_id.clone(),
                call: spawn.call.clone(),
            });
        }

        events.extend(tail_events);

        // Determine if child has reached a terminal state.
        let child = state.children.get_mut(&cid).expect("checked");
        if child.completed.is_none() {
            let terminal = if killed_set.contains(cid.as_str()) {
                Some(DoneStatus::Interrupted)
            } else if let Some((_, Some(swarm_status))) = swarm_members.get(&cid) {
                Some(*swarm_status)
            } else if let Some(ref rep_ts) = newest_report {
                let after_dispatch = child.last_dispatch_ts.as_ref().is_none_or(|d| rep_ts >= d);
                let newer_than_prev = child
                    .last_report_ts
                    .as_ref()
                    .is_none_or(|prev| rep_ts > prev);
                if after_dispatch && newer_than_prev {
                    child.last_report_ts = Some(rep_ts.clone());
                    Some(DoneStatus::Completed)
                } else {
                    None
                }
            } else {
                None
            };
            if let Some(status) = terminal {
                child.completed = Some(status);
                // Give one extra poll tick for any trailing transcript flush,
                // unless we already saw the planner response / error.
                child.drain_ticks_left = if child.saw_planner_response { 0 } else { 1 };
            }
        } else if child.drain_ticks_left > 0 {
            child.drain_ticks_left -= 1;
        }
    }

    // 4. Settle parent spawn chips once all their bound children have finished
    // and drained.
    for spawn in &mut state.spawns {
        if spawn.settled || spawn.bound_children.is_empty() {
            continue;
        }
        if spawn.bound_children.len() < spawn.expected_children {
            continue;
        }
        let all_done = spawn.bound_children.iter().all(|cid| {
            state
                .children
                .get(cid)
                .is_some_and(|c| c.completed.is_some() && c.drain_ticks_left == 0)
        });
        if !all_done {
            continue;
        }
        let status = if spawn.bound_children.iter().any(|cid| {
            state.children.get(cid).and_then(|c| c.completed) == Some(DoneStatus::Errored)
        }) {
            DoneStatus::Errored
        } else if spawn.bound_children.iter().all(|cid| {
            state.children.get(cid).and_then(|c| c.completed) == Some(DoneStatus::Interrupted)
        }) {
            DoneStatus::Interrupted
        } else {
            DoneStatus::Completed
        };
        spawn.settled = true;
        events.push(tag(
            &spawn.tool_call_id,
            AgentEvent::Done {
                status,
                result: None,
                error: None,
                session_id: None,
            },
        ));
    }

    events
}

fn tail_child_transcript(
    path: &Path,
    child_id: &str,
    child: &mut ChildTailState,
    multi_child: bool,
) -> (Vec<AgentEvent>, Option<String>) {
    use std::io::{Read as _, Seek as _, SeekFrom};

    let Ok(mut file) = fs::File::open(path) else {
        return (Vec::new(), None);
    };
    let Ok(meta) = file.metadata() else {
        return (Vec::new(), None);
    };
    if meta.len() <= child.file_offset {
        return (Vec::new(), None);
    }
    if file.seek(SeekFrom::Start(child.file_offset)).is_err() {
        return (Vec::new(), None);
    }
    let mut slice = Vec::new();
    if file.read_to_end(&mut slice).is_err() || slice.is_empty() {
        return (Vec::new(), None);
    }
    // Only consume complete newline-terminated lines so a partial concurrent
    // write never drops a step.
    let Some(last_nl) = slice.iter().rposition(|&b| b == b'\n') else {
        return (Vec::new(), None);
    };
    let complete = &slice[..=last_nl];
    child.file_offset = child.file_offset.saturating_add(complete.len() as u64);

    let text = String::from_utf8_lossy(complete);
    let mut events = Vec::new();
    let mut discovered_model: Option<String> = None;

    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(step) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        let step_index = step.get("step_index").and_then(Value::as_i64).unwrap_or(-1);
        if let Some(prev) = child.last_step_index
            && step_index >= 0
            && step_index <= prev
        {
            continue;
        }
        if step_index >= 0 {
            child.last_step_index = Some(step_index);
        }

        let step_type = step.get("type").and_then(Value::as_str).unwrap_or("");
        let status = step.get("status").and_then(Value::as_str).unwrap_or("");
        let parent = &child.parent_tool_call_id;

        match step_type {
            "PLANNER_RESPONSE" => {
                child.saw_planner_response = true;
                if discovered_model.is_none()
                    && let Some(model) = step
                        .get("model")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                {
                    discovered_model = Some(model.to_owned());
                }
                if let Some(thinking) = step
                    .get("thinking")
                    .and_then(Value::as_str)
                    .filter(|s| !s.trim().is_empty())
                {
                    events.push(tag(
                        parent,
                        AgentEvent::ReasoningDelta {
                            text: thinking.to_owned(),
                        },
                    ));
                }
                if let Some(content) = step
                    .get("content")
                    .and_then(Value::as_str)
                    .filter(|s| !s.trim().is_empty())
                {
                    let text = if multi_child {
                        format!("**{}**\n\n{content}\n\n", child.role)
                    } else {
                        content.to_owned()
                    };
                    events.push(tag(parent, AgentEvent::TextDelta { text }));
                }
                if let Some(tool_calls) = step.get("tool_calls").and_then(Value::as_array) {
                    for (idx, tc) in tool_calls.iter().enumerate() {
                        let name = tc.get("name").and_then(Value::as_str).unwrap_or("tool");
                        let args = tc.get("args").or_else(|| tc.get("arguments"));
                        let call = typed_call_from_name_and_args(name, args, None, None, name)
                            .unwrap_or_else(|| {
                                let label = args
                                    .and_then(|a| {
                                        a.get("toolSummary")
                                            .or_else(|| a.get("toolAction"))
                                            .and_then(Value::as_str)
                                    })
                                    .filter(|s| !s.trim().is_empty())
                                    .unwrap_or(name);
                                ToolCall::Unknown {
                                    name: label.to_owned(),
                                    input: args.cloned(),
                                }
                            });
                        let tool_id = format!("{child_id}:s{step_index}:t{idx}");
                        child.pending_tools.push_back(tool_id.clone());
                        events.push(tag(parent, AgentEvent::ToolCall { id: tool_id, call }));
                    }
                }
            }
            "ERROR_MESSAGE" => {
                let message = step
                    .get("error")
                    .or_else(|| step.get("content"))
                    .and_then(Value::as_str)
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or("Subagent error");
                events.push(tag(
                    parent,
                    AgentEvent::Error {
                        message: cap_text(message, OUTPUT_CAP),
                    },
                ));
            }
            "USER_INPUT" | "SYSTEM_MESSAGE" => {
                // Only emit follow-up messages after the child has already
                // begun working (step 0 is the initial prompt already emitted).
                if child.saw_planner_response
                    && let Some(content) = step
                        .get("content")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                {
                    events.push(tag(
                        parent,
                        AgentEvent::UserMessage {
                            text: cap_text(content, OUTPUT_CAP),
                        },
                    ));
                }
            }
            "EPHEMERAL_MESSAGE" | "CONVERSATION_HISTORY" | "CHECKPOINT" | "" => {}
            _ => {
                // Tool execution result step — pair with the oldest pending
                // tool_call emitted from the preceding PLANNER_RESPONSE.
                if let Some(tool_id) = child.pending_tools.pop_front() {
                    let is_error = status.eq_ignore_ascii_case("ERROR")
                        || step
                            .get("error")
                            .and_then(Value::as_str)
                            .is_some_and(|e| !e.trim().is_empty());
                    let output = step
                        .get("error")
                        .and_then(Value::as_str)
                        .filter(|s| !s.trim().is_empty())
                        .or_else(|| {
                            step.get("content")
                                .and_then(Value::as_str)
                                .filter(|s| !s.trim().is_empty() && s.trim() != "Tool execution")
                        })
                        .map(|s| cap_text(s, OUTPUT_CAP));
                    events.push(tag(
                        parent,
                        AgentEvent::ToolResult {
                            id: tool_id,
                            is_error,
                            output,
                            diff: None,
                        },
                    ));
                }
            }
        }
    }

    (events, discovered_model)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn write_json(path: &Path, value: &Value) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, serde_json::to_string_pretty(value).unwrap()).unwrap();
    }

    fn append_jsonl(path: &Path, value: &Value) {
        use std::io::Write;
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut f = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .unwrap();
        writeln!(f, "{}", serde_json::to_string(value).unwrap()).unwrap();
    }

    #[tokio::test]
    async fn single_subagent_tails_transcript_updates_model_and_completes() {
        let dir = tempfile::tempdir().unwrap();
        let brain = dir.path();
        let (tx, _rx) = mpsc::channel(64);
        let mut tracker = AntigravityTracker::new("root-1".into(), tx, Some(brain.to_path_buf()));

        // Observe invoke_subagent with Model = "inherit" (concrete model discovered from transcript).
        let init_events = tracker.observe(&json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "call-sub-1",
            "name": "invoke_subagent",
            "title": "Run invoke_subagent",
            "rawInput": {
                "Subagents": [{
                    "TypeName": "research",
                    "Role": "Codebase Researcher",
                    "Prompt": "Inspect normalize.rs",
                    "Model": "inherit",
                }],
            },
        }));
        assert_eq!(
            init_events,
            vec![tag(
                "call-sub-1",
                AgentEvent::UserMessage {
                    text: "Inspect normalize.rs".into(),
                }
            )]
        );

        // Write registry + child inbox + transcript on disk.
        write_json(
            &brain.join("root-1/.system_generated/subagents/child-a.json"),
            &json!({
                "conversationId": "child-a",
                "subagentDescriptor": { "typeName": "research", "role": "Codebase Researcher" },
                "state": "SUBAGENT_STATE_ALIVE",
                "spawnStepIndex": 2,
            }),
        );
        write_json(
            &brain.join("child-a/.system_generated/messages/m1.json"),
            &json!({
                "sender": "root-1",
                "timestamp": "2026-12-08T10:00:00Z",
                "content": "Inspect normalize.rs",
                "sourceMetadata": {
                    "tool": {
                        "conversationId": "root-1",
                        "stepIndex": 2,
                        "toolCall": { "id": "call-sub-1", "name": "invoke_subagent" },
                    }
                }
            }),
        );
        let transcript = brain.join("child-a/.system_generated/logs/transcript.jsonl");
        append_jsonl(
            &transcript,
            &json!({
                "step_index": 1,
                "type": "PLANNER_RESPONSE",
                "model": "gemini-4-hydrogen",
                "thinking": "Let me read normalize.rs",
                "content": "Checking normalize.rs now.",
                "tool_calls": [{
                    "name": "read_file",
                    "args": { "Path": "/repo/normalize.rs", "StartLine": 1, "EndLine": 50 }
                }],
            }),
        );
        append_jsonl(
            &transcript,
            &json!({
                "step_index": 2,
                "type": "READ_FILE",
                "status": "DONE",
                "content": "fn map_update() {}",
            }),
        );

        let events = {
            let mut state = tracker.state.lock().unwrap();
            poll_once(brain, "root-1", &mut state)
        };
        // Parent chip refreshed with discovered model gemini-4-hydrogen.
        assert!(events.iter().any(|ev| matches!(
            ev,
            AgentEvent::ToolCall { id, call }
                if id == "call-sub-1" && call.subagent_model() == Some("gemini-4-hydrogen")
        )));
        assert!(events.contains(&tag(
            "call-sub-1",
            AgentEvent::ReasoningDelta {
                text: "Let me read normalize.rs".into(),
            }
        )));
        assert!(events.contains(&tag(
            "call-sub-1",
            AgentEvent::TextDelta {
                text: "Checking normalize.rs now.".into(),
            }
        )));
        assert!(events.contains(&tag(
            "call-sub-1",
            AgentEvent::ToolCall {
                id: "child-a:s1:t0".into(),
                call: ToolCall::ReadFile {
                    path: "/repo/normalize.rs:1-50".into(),
                },
            }
        )));
        assert!(events.contains(&tag(
            "call-sub-1",
            AgentEvent::ToolResult {
                id: "child-a:s1:t0".into(),
                is_error: false,
                output: Some("fn map_update() {}".into()),
                diff: None,
            }
        )));

        // Child reports back to parent inbox -> Done emitted.
        write_json(
            &brain.join("root-1/.system_generated/messages/rep1.json"),
            &json!({
                "sender": "child-a",
                "timestamp": "2026-12-08T10:01:00Z",
                "content": "Finished inspecting",
            }),
        );
        let done_events = {
            let mut state = tracker.state.lock().unwrap();
            poll_once(brain, "root-1", &mut state)
        };
        assert_eq!(
            done_events,
            vec![tag(
                "call-sub-1",
                AgentEvent::Done {
                    status: DoneStatus::Completed,
                    result: None,
                    error: None,
                    session_id: None,
                }
            )]
        );

        // Parent revives child with a follow-up send_message -> Steered + resumed tailing!
        write_json(
            &brain.join("child-a/.system_generated/messages/m2.json"),
            &json!({
                "sender": "root-1",
                "timestamp": "2026-12-08T10:02:00Z",
                "content": "Also check mod.rs",
            }),
        );
        append_jsonl(
            &transcript,
            &json!({
                "step_index": 3,
                "type": "PLANNER_RESPONSE",
                "content": "Checking mod.rs too.",
            }),
        );
        let revived = {
            let mut state = tracker.state.lock().unwrap();
            poll_once(brain, "root-1", &mut state)
        };
        assert!(revived.iter().any(|ev| matches!(
            ev,
            AgentEvent::Subagent { parent_tool_use_id, event }
                if parent_tool_use_id == "call-sub-1" && matches!(event.as_ref(), AgentEvent::Steered { .. })
        )));
        assert!(revived.contains(&tag(
            "call-sub-1",
            AgentEvent::TextDelta {
                text: "Checking mod.rs too.".into(),
            }
        )));
    }

    #[tokio::test]
    async fn killed_subagent_settles_as_interrupted() {
        let dir = tempfile::tempdir().unwrap();
        let brain = dir.path();
        let (tx, _rx) = mpsc::channel(16);
        let mut tracker = AntigravityTracker::new("root-2".into(), tx, Some(brain.to_path_buf()));

        tracker.observe(&json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "call-kill",
            "name": "invoke_subagent",
            "rawInput": { "Role": "Worker", "Prompt": "Do work" },
        }));
        write_json(
            &brain.join("root-2/.system_generated/subagents/child-k.json"),
            &json!({
                "conversationId": "child-k",
                "subagentDescriptor": { "typeName": "self", "role": "Worker" },
                "state": "SUBAGENT_STATE_KILLED",
            }),
        );
        write_json(
            &brain.join("child-k/.system_generated/messages/m1.json"),
            &json!({
                "sender": "root-2",
                "timestamp": "2026-12-08T10:00:00Z",
                "sourceMetadata": { "tool": { "toolCall": { "id": "call-kill" } } }
            }),
        );

        let mut state = tracker.state.lock().unwrap();
        let first = poll_once(brain, "root-2", &mut state);
        let second = poll_once(brain, "root-2", &mut state);
        let all: Vec<AgentEvent> = first.into_iter().chain(second).collect();
        assert!(all.contains(&tag(
            "call-kill",
            AgentEvent::Done {
                status: DoneStatus::Interrupted,
                result: None,
                error: None,
                session_id: None,
            }
        )));
    }

    #[tokio::test]
    async fn mismatched_wire_tool_call_id_never_falls_back_to_new_spawn() {
        let dir = tempfile::tempdir().unwrap();
        let brain = dir.path();
        let (tx, _rx) = mpsc::channel(16);
        let mut tracker = AntigravityTracker::new("root-3".into(), tx, Some(brain.to_path_buf()));

        // Historical child from an earlier turn names call-old in its inbox.
        write_json(
            &brain.join("root-3/.system_generated/subagents/child-old.json"),
            &json!({
                "conversationId": "child-old",
                "subagentDescriptor": { "typeName": "research", "role": "Researcher" },
                "state": "SUBAGENT_STATE_IDLE",
            }),
        );
        write_json(
            &brain.join("child-old/.system_generated/messages/m1.json"),
            &json!({
                "sender": "root-3",
                "timestamp": "2026-12-08T09:00:00Z",
                "sourceMetadata": { "tool": { "toolCall": { "id": "call-old" } } }
            }),
        );

        // New spawn in the current turn has the same role, different toolCallId.
        tracker.observe(&json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "call-new",
            "name": "invoke_subagent",
            "rawInput": { "Role": "Researcher", "Prompt": "Fresh search" },
        }));

        let mut state = tracker.state.lock().unwrap();
        let events = poll_once(brain, "root-3", &mut state);
        assert!(events.is_empty());
        assert!(!state.children.contains_key("child-old"));
        assert!(state.spawns[0].bound_children.is_empty());
    }

    #[tokio::test]
    async fn revival_triggers_when_followup_dispatch_and_reply_arrive_between_polls() {
        let dir = tempfile::tempdir().unwrap();
        let brain = dir.path();
        let (tx, _rx) = mpsc::channel(16);
        let mut tracker = AntigravityTracker::new("root-4".into(), tx, Some(brain.to_path_buf()));

        tracker.observe(&json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "call-fast",
            "name": "invoke_subagent",
            "rawInput": { "Role": "Worker", "Prompt": "First pass" },
        }));
        write_json(
            &brain.join("root-4/.system_generated/subagents/child-fast.json"),
            &json!({
                "conversationId": "child-fast",
                "subagentDescriptor": { "typeName": "self", "role": "Worker" },
                "state": "SUBAGENT_STATE_IDLE",
            }),
        );
        write_json(
            &brain.join("child-fast/.system_generated/messages/m1.json"),
            &json!({
                "sender": "root-4",
                "timestamp": "2026-12-08T10:00:00Z",
                "sourceMetadata": { "tool": { "toolCall": { "id": "call-fast" } } }
            }),
        );
        let transcript = brain.join("child-fast/.system_generated/logs/transcript.jsonl");
        append_jsonl(
            &transcript,
            &json!({ "step_index": 1, "type": "PLANNER_RESPONSE", "content": "First result." }),
        );
        write_json(
            &brain.join("root-4/.system_generated/messages/rep1.json"),
            &json!({ "sender": "child-fast", "timestamp": "2026-12-08T10:01:00Z", "content": "Done 1" }),
        );
        {
            let mut state = tracker.state.lock().unwrap();
            let first = poll_once(brain, "root-4", &mut state);
            assert!(first.contains(&tag(
                "call-fast",
                AgentEvent::Done {
                    status: DoneStatus::Completed,
                    result: None,
                    error: None,
                    session_id: None,
                }
            )));
        }

        // Follow-up dispatch AND fast completion reply both land before the next poll.
        write_json(
            &brain.join("child-fast/.system_generated/messages/m2.json"),
            &json!({ "sender": "root-4", "timestamp": "2026-12-08T10:02:00Z", "content": "Second pass" }),
        );
        append_jsonl(
            &transcript,
            &json!({ "step_index": 2, "type": "PLANNER_RESPONSE", "content": "Second result." }),
        );
        write_json(
            &brain.join("root-4/.system_generated/messages/rep2.json"),
            &json!({ "sender": "child-fast", "timestamp": "2026-12-08T10:02:05Z", "content": "Done 2" }),
        );

        let revived = {
            let mut state = tracker.state.lock().unwrap();
            poll_once(brain, "root-4", &mut state)
        };
        assert!(revived.iter().any(|ev| matches!(
            ev,
            AgentEvent::Subagent { parent_tool_use_id, event }
                if parent_tool_use_id == "call-fast" && matches!(event.as_ref(), AgentEvent::Steered { .. })
        )));
        assert!(revived.contains(&tag(
            "call-fast",
            AgentEvent::TextDelta {
                text: "Second result.".into(),
            }
        )));
        assert!(revived.contains(&tag(
            "call-fast",
            AgentEvent::Done {
                status: DoneStatus::Completed,
                result: None,
                error: None,
                session_id: None,
            }
        )));
    }

    #[tokio::test]
    async fn failed_invoke_subagent_settles_provisional_spawn_and_ignores_unseen_failure() {
        let dir = tempfile::tempdir().unwrap();
        let (tx, _rx) = mpsc::channel(16);
        let mut tracker =
            AntigravityTracker::new("root-5".into(), tx, Some(dir.path().to_path_buf()));

        // Unseen failed invoke_subagent creates no spawn and emits no event.
        assert!(
            tracker
                .observe(&json!({
                    "sessionUpdate": "tool_call",
                    "toolCallId": "call-dead-early",
                    "name": "invoke_subagent",
                    "status": "failed",
                    "rawInput": { "Role": "Worker", "Prompt": "Bad args" },
                }))
                .is_empty()
        );
        assert!(tracker.state.lock().unwrap().spawns.is_empty());

        // Provisional spawn followed by a stripped failed update settles as Errored.
        let started = tracker.observe(&json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "call-fail-later",
            "name": "invoke_subagent",
            "status": "pending",
            "rawInput": { "Role": "Worker", "Prompt": "Try work" },
        }));
        assert_eq!(started.len(), 1);
        let failed = tracker.observe(&json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "call-fail-later",
            "status": "failed",
        }));
        assert_eq!(
            failed,
            vec![tag(
                "call-fail-later",
                AgentEvent::Done {
                    status: DoneStatus::Errored,
                    result: None,
                    error: None,
                    session_id: None,
                }
            )]
        );
    }
}
