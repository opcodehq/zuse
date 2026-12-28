//! Session doc schema over `loro` — Rust port of `packages/session-doc/src/schema.ts`.
//!
//! Container layout (MUST stay shape-compatible with the TS edge/tail materializer):
//! - `meta`:     LoroMap  { chatId: string, schemaVersion: number }         (host-only writer)
//! - `messages`: LoroList of LoroMap {
//!   id, role, parts: LoroList<part map>, createdAt, deviceId, status?,
//!   continuationOf?, durationMs? }
//! - `commands`: LoroList of LoroMap {
//!   id, kind, payload(json), issuedBy, issuedAt, basedOn?, expiresAt?, status, resolution? }
//! - `queue`:    LoroMovableList of LoroMap {
//!   id, text, attachments?, issuedBy, issuedAt, editedAt? }        (any device writes)
//!
//! Part maps: { id, kind: "text"|"reasoning"|"tool"|"input"|"error"|"image", text?: LoroText,
//! reasoning?: LoroText, call?: json, isError?, questions?: json, resolved?, message? }.
//! Text bodies are **LoroText** so streaming appends RLE-merge (1.03x oplog overhead vs
//! 125x for whole-value rewrites).

use std::sync::{Mutex, MutexGuard, PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard};

use loro::{ExportMode, LoroDoc, LoroError, LoroList, LoroMap, LoroText, LoroValue, ToJson};
use serde::{Deserialize, Serialize};

use crate::commands::{SessionCommandEntry, SessionCommandStatus};
use crate::constants::{SESSION_SCHEMA_VERSION, TAIL_MESSAGE_COUNT};
use crate::parts::{MessagePart, MessageStatus, SubagentStatus};

#[derive(Debug, thiserror::Error)]
pub enum DocError {
    #[error("loro: {0}")]
    Loro(#[from] LoroError),
    #[error("schema: {0}")]
    Schema(String),
    #[error("json: {0}")]
    Json(#[from] serde_json::Error),
}

pub use zuse_model::schema::{MessageRole, SessionMessageEntry};

/// The doc-resident flat part map (`DocMessagePart` in TS). Distinct from the app-layer
/// [`MessagePart`]: input parts key on their request id, error parts store `message`.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DocPartJson {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    source: Option<zuse_protocol::slack::MessageSource>,
    id: String,
    kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    mime_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    agent: Option<zuse_model::AgentIdentity>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    previous_agent: Option<zuse_model::AgentIdentity>,
    /// Thinking body for `kind: "reasoning"` (additive). Deliberately NOT the
    /// `text` field: old readers' unknown-kind fallback renders `text` as
    /// prose, so reasoning riding `text` would leak raw thinking into old
    /// transcripts; on this field they degrade to an invisible empty part.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    reasoning: Option<String>,
    /// UI block source for `kind: "uiBlock"` (additive), off `text` for the
    /// same reason as `reasoning`: old readers show an empty part, not code.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    spec: Option<String>,
    /// The call and server behind `kind: "mcpApp"` (additive).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    tool_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    server: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    call: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    is_error: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    questions: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    resolved: Option<bool>,
    /// The chosen answers of a resolved `kind: "input"` part (additive; old
    /// readers ignore it and keep showing the question alone).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    answers: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    message: Option<String>,
    /// Fork seam (`kind: "fork"`, additive): the chat the history above was
    /// copied from, and its title at the time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    source_chat_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    source_title: Option<String>,
    /// Handoff seam (`kind: "moved"`, additive): the computer the chat moved
    /// to, and whether it came back to a device.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    destination: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    back: Option<bool>,
    /// Tool output summary (additive — absent on old rows and old writers;
    /// pre-strip writers stored up to 4KB of capped output here).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    output: Option<String>,
    /// Capped inline tool diff (additive; pre-strip writers only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    diff: Option<serde_json::Value>,
    /// Sidecar key of the full output (additive, docs/chat2-sync.md A1).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    output_ref: Option<String>,
    /// Full-output byte length (additive).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    output_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    computer_label: Option<String>,
    /// Sidecar key of the full diff JSON (additive).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    diff_ref: Option<String>,
    /// Per-file diff stats (additive).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    diff_stats: Option<serde_json::Value>,
    /// Subagent doc/blob ref carried by a spawn chip (additive).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    subagent_ref: Option<String>,
    /// Subagent lifecycle ("running"/"done"/"failed", additive).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    subagent_status: Option<String>,
    /// One-line live tail of the subagent's output (additive).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    subagent_tail: Option<String>,
}

/// App parts → doc part json (mirror of `toDocParts`).
fn to_doc_part(part: &MessagePart) -> Result<DocPartJson, DocError> {
    Ok(match part {
        MessagePart::MessageSource { id, source } => DocPartJson {
            id: id.clone(),
            kind: "messageSource".into(),
            source: Some(source.clone()),
            ..Default::default()
        },
        MessagePart::AgentContext {
            id,
            agent,
            previous_agent,
        } => DocPartJson {
            id: id.clone(),
            kind: "agentContext".into(),
            agent: Some(agent.clone()),
            previous_agent: previous_agent.clone(),
            ..Default::default()
        },
        MessagePart::Image {
            id,
            path,
            name,
            mime_type,
        } => DocPartJson {
            id: id.clone(),
            kind: "image".into(),
            path: Some(path.clone()),
            name: Some(name.clone()),
            mime_type: Some(mime_type.clone()),
            ..Default::default()
        },
        // The script path and title ride `path` and `name`.
        MessagePart::Visual { id, path, title } => DocPartJson {
            id: id.clone(),
            kind: "visual".into(),
            path: Some(path.clone()),
            name: Some(title.clone()),
            ..Default::default()
        },
        MessagePart::UiBlock { id, spec } => DocPartJson {
            id: id.clone(),
            kind: "uiBlock".into(),
            spec: Some(spec.clone()),
            ..Default::default()
        },
        MessagePart::McpApp {
            id,
            tool_id,
            title,
            server,
        } => DocPartJson {
            id: id.clone(),
            kind: "mcpApp".into(),
            name: Some(title.clone()),
            tool_id: Some(tool_id.clone()),
            server: Some(server.clone()),
            ..Default::default()
        },
        MessagePart::Text { id, text } => DocPartJson {
            id: id.clone(),
            kind: "text".into(),
            text: Some(text.clone()),
            ..Default::default()
        },
        MessagePart::Reasoning { id, text } => DocPartJson {
            id: id.clone(),
            kind: "reasoning".into(),
            reasoning: Some(text.clone()),
            ..Default::default()
        },
        MessagePart::Tool {
            id,
            call,
            is_error,
            resolved,
            output,
            diff,
            output_ref,
            output_bytes,
            computer_label,
            diff_ref,
            diff_stats,
            subagent_ref,
            subagent_status,
            subagent_tail,
        } => DocPartJson {
            id: id.clone(),
            kind: "tool".into(),
            call: Some(serde_json::to_value(call)?),
            // TS shape parity: `isError` is written only once the tool result arrived;
            // its presence IS the resolution marker.
            is_error: if *resolved { Some(*is_error) } else { None },
            output: output.clone(),
            diff: diff.as_ref().map(serde_json::to_value).transpose()?,
            output_ref: output_ref.clone(),
            output_bytes: *output_bytes,
            computer_label: computer_label.clone(),
            diff_ref: diff_ref.clone(),
            diff_stats: diff_stats.as_ref().map(serde_json::to_value).transpose()?,
            subagent_ref: subagent_ref.clone(),
            subagent_status: subagent_status.map(|s| {
                match s {
                    SubagentStatus::Running => "running",
                    SubagentStatus::Done => "done",
                    SubagentStatus::Failed => "failed",
                }
                .to_owned()
            }),
            subagent_tail: subagent_tail.clone(),
            ..Default::default()
        },
        MessagePart::Input {
            id: _,
            request_id,
            questions,
            resolved,
            answers,
        } => DocPartJson {
            id: request_id.clone(),
            kind: "input".into(),
            questions: Some(serde_json::to_value(questions)?),
            resolved: Some(*resolved),
            answers: if answers.is_empty() {
                None
            } else {
                Some(serde_json::to_value(answers)?)
            },
            ..Default::default()
        },
        MessagePart::Error { id, message } => DocPartJson {
            id: id.clone(),
            kind: "error".into(),
            message: Some(message.clone()),
            ..Default::default()
        },
        MessagePart::Fork {
            id,
            source_chat_id,
            source_title,
        } => DocPartJson {
            id: id.clone(),
            kind: "fork".into(),
            source_chat_id: Some(source_chat_id.clone()),
            source_title: Some(source_title.clone()),
            ..Default::default()
        },
        MessagePart::Moved {
            id,
            destination,
            back,
        } => DocPartJson {
            id: id.clone(),
            kind: "moved".into(),
            destination: Some(destination.clone()),
            back: back.then_some(true),
            ..Default::default()
        },
    })
}

/// Doc part json → app part (mirror of `fromDocParts`; malformed degrades to empty text).
fn from_doc_part(p: DocPartJson) -> MessagePart {
    match p.kind.as_str() {
        "messageSource" => match p.source {
            Some(source) => MessagePart::MessageSource { id: p.id, source },
            None => MessagePart::Text {
                id: p.id,
                text: String::new(),
            },
        },
        "agentContext" => match p.agent {
            Some(agent) => MessagePart::AgentContext {
                id: p.id,
                agent,
                previous_agent: p.previous_agent,
            },
            None => MessagePart::Text {
                id: p.id,
                text: String::new(),
            },
        },
        "image" => image_part(p.id, p.path, p.name, p.mime_type),
        "visual" => match p.path.filter(|path| !path.is_empty()) {
            Some(path) => MessagePart::Visual {
                id: p.id,
                path,
                title: p.name.unwrap_or_default(),
            },
            None => MessagePart::Error {
                id: p.id,
                message: "Visual unavailable".into(),
            },
        },
        "uiBlock" => match p.spec.filter(|spec| !spec.trim().is_empty()) {
            Some(spec) => MessagePart::UiBlock { id: p.id, spec },
            None => MessagePart::Error {
                id: p.id,
                message: "UI block unavailable".into(),
            },
        },
        "mcpApp" => MessagePart::McpApp {
            id: p.id,
            tool_id: p.tool_id.unwrap_or_default(),
            title: p.name.unwrap_or_default(),
            server: p.server.unwrap_or_default(),
        },
        "tool" => match p.call.and_then(|c| serde_json::from_value(c).ok()) {
            Some(call) => MessagePart::Tool {
                id: p.id,
                call,
                is_error: p.is_error.unwrap_or(false),
                resolved: p.is_error.is_some(),
                output: p.output,
                diff: p.diff.and_then(|d| serde_json::from_value(d).ok()),
                output_ref: p.output_ref,
                output_bytes: p.output_bytes,
                computer_label: p.computer_label,
                diff_ref: p.diff_ref,
                diff_stats: p.diff_stats.and_then(|s| serde_json::from_value(s).ok()),
                subagent_ref: p.subagent_ref,
                subagent_status: p.subagent_status.as_deref().and_then(|s| match s {
                    "running" => Some(SubagentStatus::Running),
                    "done" => Some(SubagentStatus::Done),
                    "failed" => Some(SubagentStatus::Failed),
                    _ => None,
                }),
                subagent_tail: p.subagent_tail,
            },
            None => MessagePart::Text {
                id: p.id,
                text: String::new(),
            },
        },
        "input" => MessagePart::Input {
            id: p.id.clone(),
            request_id: p.id,
            questions: p
                .questions
                .and_then(|q| serde_json::from_value(q).ok())
                .unwrap_or_default(),
            resolved: p.resolved.unwrap_or(false),
            answers: p
                .answers
                .and_then(|a| serde_json::from_value(a).ok())
                .unwrap_or_default(),
        },
        "error" => MessagePart::Error {
            id: p.id,
            message: p.message.unwrap_or_default(),
        },
        "reasoning" => MessagePart::Reasoning {
            id: p.id,
            text: p.reasoning.unwrap_or_default(),
        },
        "fork" => MessagePart::Fork {
            id: p.id,
            source_chat_id: p.source_chat_id.unwrap_or_default(),
            source_title: p.source_title.unwrap_or_default(),
        },
        "moved" => MessagePart::Moved {
            id: p.id,
            destination: p.destination.unwrap_or_default(),
            back: p.back.unwrap_or(false),
        },
        _ => MessagePart::Text {
            id: p.id,
            text: p.text.unwrap_or_default(),
        },
    }
}

fn image_part(
    id: String,
    path: Option<String>,
    name: Option<String>,
    mime_type: Option<String>,
) -> MessagePart {
    match (path, name, mime_type) {
        (Some(path), Some(name), Some(mime_type))
            if !path.is_empty()
                && !name.is_empty()
                && matches!(
                    mime_type.as_str(),
                    "image/png" | "image/jpeg" | "image/webp" | "image/gif"
                ) =>
        {
            MessagePart::Image {
                id,
                path,
                name,
                mime_type,
            }
        }
        _ => MessagePart::Error {
            id,
            message: "Generated image unavailable".into(),
        },
    }
}

/// A session doc handle: typed access over a LoroDoc with the schema above.
pub struct SessionDoc {
    doc: LoroDoc,
    /// One change at a time, held from its first step until its commit and the
    /// commit's callbacks are done. The document has one pending change for
    /// all threads, so any commit, import or export made during a write would
    /// publish its first half.
    turn: Mutex<()>,
    /// Held only while a write is half done, never during a callback. The
    /// document applies every step at once, also when a map is filled before
    /// it is attached, so without this a reader on another thread meets a
    /// message without its status, a part without its text, or a row that
    /// drops out because a part has no id yet. Readers hold it shared.
    /// Callbacks stay outside it because they store the change in a database
    /// that readers may already hold a transaction on.
    steps: RwLock<()>,
}

/// A write in progress; ends with [`SessionDoc::commit`].
pub(crate) struct Writing<'a> {
    steps: RwLockWriteGuard<'a, ()>,
    turn: MutexGuard<'a, ()>,
}

impl SessionDoc {
    /// Wrap an existing doc (e.g. imported from a snapshot).
    pub fn from_doc(doc: LoroDoc) -> Self {
        Self {
            doc,
            turn: Default::default(),
            steps: Default::default(),
        }
    }

    fn turn(&self) -> MutexGuard<'_, ()> {
        self.turn.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn writing(&self) -> Writing<'_> {
        let turn = self.turn();
        let steps = self.steps.write().unwrap_or_else(PoisonError::into_inner);
        Writing { steps, turn }
    }

    pub(crate) fn reading(&self) -> RwLockReadGuard<'_, ()> {
        self.steps.read().unwrap_or_else(PoisonError::into_inner)
    }

    /// Readers continue as soon as the steps are done; the next writer waits
    /// for the callbacks too.
    pub(crate) fn commit(&self, writing: Writing<'_>) {
        let Writing { steps, turn } = writing;
        drop(steps);
        self.doc.commit();
        drop(turn);
    }

    /// Commits a change written outside [`Self::writing`] without cutting
    /// another thread's write in two.
    pub(crate) fn commit_whole(&self) {
        let _turn = self.turn();
        self.doc.commit();
    }

    /// Changes the document itself (an import) between two writes.
    pub fn changing<R>(&self, change: impl FnOnce(&LoroDoc) -> R) -> R {
        let _turn = self.turn();
        change(&self.doc)
    }

    /// Create + initialize a fresh doc for `chat_id` (host-only).
    pub fn init(chat_id: &str) -> Result<Self, DocError> {
        let doc = LoroDoc::new();
        let meta = doc.get_map("meta");
        meta.insert("chatId", chat_id)?;
        meta.insert("schemaVersion", SESSION_SCHEMA_VERSION as i64)?;
        doc.commit();
        Ok(Self::from_doc(doc))
    }

    pub fn doc(&self) -> &LoroDoc {
        &self.doc
    }

    pub fn thread_goal(&self) -> Option<zuse_protocol::ThreadGoal> {
        let loro::ValueOrContainer::Value(LoroValue::String(value)) =
            self.doc.get_map("meta").get("threadGoal")?
        else {
            return None;
        };
        serde_json::from_str(&value).ok()
    }

    pub fn set_thread_goal(
        &self,
        goal: Option<&zuse_protocol::ThreadGoal>,
    ) -> Result<(), DocError> {
        if self.thread_goal().as_ref() == goal {
            return Ok(());
        }
        let meta = self.doc.get_map("meta");
        if let Some(goal) = goal {
            meta.insert("threadGoal", serde_json::to_string(goal)?)?;
        } else {
            meta.delete("threadGoal")?;
        }
        self.commit_whole();
        Ok(())
    }

    /// A single atomic value prevents tokens and capacity from tearing on sync.
    pub fn context_usage(&self) -> Option<zuse_protocol::ContextUsage> {
        let loro::ValueOrContainer::Value(LoroValue::String(value)) =
            self.doc.get_map("meta").get("contextUsage")?
        else {
            return None;
        };
        serde_json::from_str(&value).ok()
    }

    pub fn update_context_usage(
        &self,
        tokens: Option<u64>,
        window: Option<u64>,
    ) -> Result<(), DocError> {
        let previous = self.context_usage().unwrap_or_default();
        self.replace_context_usage(zuse_protocol::ContextUsage {
            tokens: tokens.or(previous.tokens),
            window: window.filter(|n| *n > 0).or(previous.window),
            ..previous
        })
    }

    /// The provider keeps the conversation cached until `at`, in Unix
    /// milliseconds.
    pub fn set_cached_until(&self, at: Option<i64>) -> Result<(), DocError> {
        self.replace_context_usage(zuse_protocol::ContextUsage {
            cached_until: at,
            ..self.context_usage().unwrap_or_default()
        })
    }

    fn replace_context_usage(&self, next: zuse_protocol::ContextUsage) -> Result<(), DocError> {
        if next != self.context_usage().unwrap_or_default() {
            self.doc
                .get_map("meta")
                .insert("contextUsage", serde_json::to_string(&next)?)?;
            self.commit_whole();
        }
        Ok(())
    }

    pub fn clear_context_usage(&self) -> Result<(), DocError> {
        self.doc.get_map("meta").delete("contextUsage")?;
        self.commit_whole();
        Ok(())
    }

    /// The provider session that received a fork's copied history — a side
    /// chat's bootstrap is owed to any other session it continues in.
    pub fn fork_history_session(&self) -> Option<String> {
        match self.doc.get_map("meta").get("forkHistorySession") {
            Some(loro::ValueOrContainer::Value(LoroValue::String(s))) => Some(s.to_string()),
            _ => None,
        }
    }

    pub fn set_fork_history_session(&self, session_id: &str) -> Result<(), DocError> {
        if self.fork_history_session().as_deref() != Some(session_id) {
            self.doc
                .get_map("meta")
                .insert("forkHistorySession", session_id)?;
            self.commit_whole();
        }
        self.set_history_owed(false)
    }

    /// The agent's next session has none of the messages the chat shows, and
    /// gets them in front of its first ordinary prompt.
    pub fn history_owed(&self) -> bool {
        self.doc.get_map("meta").get("historyOwed").is_some()
    }

    pub fn set_history_owed(&self, owed: bool) -> Result<(), DocError> {
        if self.history_owed() != owed {
            let meta = self.doc.get_map("meta");
            if owed {
                meta.insert("historyOwed", true)?;
            } else {
                meta.delete("historyOwed")?;
            }
            self.commit_whole();
        }
        Ok(())
    }

    pub fn chat_id(&self) -> Option<String> {
        match self.doc.get_map("meta").get("chatId") {
            Some(loro::ValueOrContainer::Value(LoroValue::String(s))) => Some(s.to_string()),
            _ => None,
        }
    }

    pub fn slack_turn_results(
        &self,
    ) -> std::collections::BTreeMap<String, zuse_protocol::slack::TurnResult> {
        let values = self
            .doc
            .get_map("slackTurnResults")
            .get_deep_value()
            .to_json_value();
        values
            .as_object()
            .into_iter()
            .flat_map(|values| values.iter())
            .filter_map(|(id, value)| {
                serde_json::from_value(value.clone())
                    .ok()
                    .map(|result| (id.clone(), result))
            })
            .collect()
    }

    /// Runtime-owned, bounded Slack completion receipts. The first terminal
    /// result wins, including when a parked harness emits another Done later.
    pub fn record_slack_turn_result(
        &self,
        message: &str,
        result: &zuse_protocol::slack::TurnResult,
    ) -> Result<(), DocError> {
        let map = self.doc.get_map("slackTurnResults");
        if map.get(message).is_some() {
            return Ok(());
        }
        map.insert(
            message,
            loro_value_from_json(&serde_json::to_value(result)?),
        )?;
        let values = map.get_deep_value().to_json_value();
        if let Some(values) = values.as_object() {
            let mut oldest = values
                .iter()
                .map(|(id, v)| (id, v["completedAt"].as_i64().unwrap_or(0)))
                .collect::<Vec<_>>();
            oldest.sort_by_key(|(_, at)| *at);
            for (id, _) in oldest.iter().take(oldest.len().saturating_sub(128)) {
                map.delete(id)?;
            }
        }
        self.commit_whole();
        Ok(())
    }

    /// Insert a complete message entry (user/system messages, command-side inserts).
    /// Streaming assistant entries go through [`SegmentWriter`].
    pub fn push_message(&self, entry: &SessionMessageEntry) -> Result<(), DocError> {
        let writing = self.writing();
        push_entry(&self.doc.get_list("messages"), entry)?;
        self.commit(writing);
        Ok(())
    }

    /// Read all entries (continuations NOT joined — see `join_continuation_entries`).
    ///
    /// Malformed entries are SKIPPED, not fatal: a torn intermediate state
    /// (an entry map imported before the update that fills its fields) or a
    /// peer on a newer schema must degrade to a missing row, never blank the
    /// whole transcript — one bad entry took down every publish for the chat
    /// (2026-07-31, "missing field `id`" during a multi-update import).
    /// Command admission needs only the latest valid row, not the entire
    /// conversation. Keep the same malformed-row fallback as read_entries.
    pub fn last_entry_id(&self) -> Option<String> {
        let _steps = self.reading();
        let messages = self.doc.get_list("messages");
        (0..messages.len()).rev().find_map(|index| {
            let value = messages.get(index)?;
            entry_from_json(value.get_deep_value().to_json_value())
                .ok()
                .map(|entry| entry.id)
        })
    }

    pub fn read_entries(&self) -> Result<Vec<SessionMessageEntry>, DocError> {
        let _steps = self.reading();
        // Decode one row at a time: expanding the full list first keeps a
        // second JSON transcript alive while the typed entries are collected.
        let messages = self.doc.get_list("messages");
        // Capture the row handles together so concurrent list edits cannot
        // shift indices while we decode. Only one row's deep value is live.
        let mut rows = Vec::with_capacity(messages.len());
        messages.for_each(|row| rows.push(row));
        Ok(rows
            .into_iter()
            .filter_map(
                |value| match entry_from_json(value.get_deep_value().to_json_value()) {
                    Ok(entry) => Some(entry),
                    Err(err) => {
                        tracing::warn!(
                            chat = %self.chat_id().unwrap_or_default(),
                            error = %err,
                            "skipping unsalvageable transcript entry"
                        );
                        None
                    }
                },
            )
            .collect())
    }

    /// Read a bounded suffix directly from the containers, without expanding
    /// the full messages tree. For first paint only: the full watch must follow.
    /// Limits count parts rather than joined messages (one turn can have tens
    /// of thousands of parts). Never truncate a part's text or persisted data.
    pub fn read_opening_tail(
        &self,
        max_parts: usize,
    ) -> Result<Vec<SessionMessageEntry>, DocError> {
        let _steps = self.reading();
        use loro::{Container, ValueOrContainer};
        let messages = self.doc.get_list("messages");
        let mut remaining = max_parts;
        let mut entries = Vec::new();
        for index in (0..messages.len()).rev() {
            if remaining == 0 {
                break;
            }
            let Some(ValueOrContainer::Container(Container::Map(map))) = messages.get(index) else {
                continue;
            };
            let mut value = map.get_value().to_json_value();
            let mut tail = Vec::new();
            if let Some(ValueOrContainer::Container(Container::List(parts))) = map.get("parts") {
                let count = remaining.min(parts.len());
                for part_index in parts.len().saturating_sub(count)..parts.len() {
                    if let Some(part) = parts.get(part_index) {
                        tail.push(part.get_deep_value().to_json_value());
                    }
                }
                remaining -= count.max(1).min(remaining);
            } else {
                remaining -= 1;
            }
            value["parts"] = serde_json::Value::Array(tail);
            if let Ok(entry) = entry_from_json(value) {
                entries.push(entry);
            }
        }
        entries.reverse();
        // Preserve the joined id even when the first included segment's root
        // is outside the window, so its text rows survive the full reset.
        if let Some(first) = entries.first_mut()
            && let Some(root) = first.continuation_of.take()
        {
            first.id = root;
        }
        Ok(join_continuation_entries(entries))
    }

    /// Read the commands ledger.
    ///
    /// Same skip-not-fail policy as `read_entries`: any device can append
    /// here, and one malformed entry must not wedge command draining for the
    /// chat forever (an unparseable command can't be executed anyway).
    pub fn read_commands(&self) -> Result<Vec<SessionCommandEntry>, DocError> {
        let _steps = self.reading();
        // Container-scoped for the same reason as `read_entries`: the drain
        // loop runs this per tick and must not pay for the transcript.
        let commands = self
            .doc
            .get_list("commands")
            .get_deep_value()
            .to_json_value();
        let raw: Vec<serde_json::Value> = serde_json::from_value(commands)?;
        Ok(raw
            .into_iter()
            .filter_map(|v| match serde_json::from_value(v) {
                Ok(entry) => Some(entry),
                Err(err) => {
                    tracing::warn!(error = %err, "skipping malformed command entry");
                    None
                }
            })
            .collect())
    }

    /// Append a command entry (rule 1: own entries only, append-only).
    pub fn queue_command(&self, entry: &SessionCommandEntry) -> Result<(), DocError> {
        let writing = self.writing();
        let commands = self.doc.get_list("commands");
        // Fill the entry while detached and attach it whole, so a concurrent
        // `read_commands` never sees a half-written map (no `id` yet).
        let map = LoroMap::new();
        map.insert("id", entry.id.as_str())?;
        map.insert(
            "kind",
            serde_json::to_value(entry.kind())?
                .as_str()
                .ok_or_else(|| DocError::Schema("kind not a string".into()))?,
        )?;
        map.insert(
            "payload",
            loro_value_from_json(&serde_json::to_value(&entry.payload)?),
        )?;
        map.insert("issuedBy", entry.issued_by.as_str())?;
        map.insert("issuedAt", entry.issued_at)?;
        if let Some(based_on) = &entry.based_on {
            map.insert(
                "basedOn",
                loro_value_from_json(&serde_json::to_value(based_on)?),
            )?;
        }
        if let Some(expires_at) = entry.expires_at {
            map.insert("expiresAt", expires_at)?;
        }
        map.insert(
            "status",
            serde_json::to_value(entry.status)?
                .as_str()
                .ok_or_else(|| DocError::Schema("status not a string".into()))?,
        )?;
        commands.push_container(map)?;
        self.commit(writing);
        Ok(())
    }

    /// Rule 2: host (or the issuing composer, for `cancelled`) writes an outcome.
    pub fn set_command_status(
        &self,
        command_id: &str,
        status: SessionCommandStatus,
        resolution: Option<&str>,
    ) -> Result<(), DocError> {
        let writing = self.writing();
        let commands = self.doc.get_list("commands");
        for i in 0..commands.len() {
            if let Some(loro::ValueOrContainer::Container(loro::Container::Map(map))) =
                commands.get(i)
            {
                let id_matches = matches!(
                    map.get("id"),
                    Some(loro::ValueOrContainer::Value(LoroValue::String(s))) if s.as_str() == command_id
                );
                if id_matches {
                    let status = serde_json::to_value(status)?;
                    let status = status
                        .as_str()
                        .ok_or_else(|| DocError::Schema("status not a string".into()))?;
                    // Each insert is visible to readers on other threads as
                    // soon as it lands, before the commit. Write the reason
                    // first so a reader that sees the outcome also sees why.
                    if let Some(r) = resolution {
                        map.insert("resolution", r)?;
                    }
                    map.insert("status", status)?;
                    self.commit(writing);
                    return Ok(());
                }
            }
        }
        Err(DocError::Schema(format!("command {command_id} not found")))
    }

    /// Stamp a terminal status on an existing message entry by id (recovery:
    /// abandoned `streaming` entries from a dead run are stamped `aborted`).
    /// Returns `false` when no entry with that id exists.
    pub fn set_message_status(
        &self,
        message_id: &str,
        status: MessageStatus,
    ) -> Result<bool, DocError> {
        let writing = self.writing();
        let messages = self.doc.get_list("messages");
        for i in 0..messages.len() {
            if let Some(loro::ValueOrContainer::Container(loro::Container::Map(map))) =
                messages.get(i)
            {
                let id_matches = matches!(
                    map.get("id"),
                    Some(loro::ValueOrContainer::Value(LoroValue::String(s))) if s.as_str() == message_id
                );
                if id_matches {
                    map.insert("status", status_str(status))?;
                    self.commit(writing);
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    /// Append an error part to an existing entry (crash recovery: the aborted
    /// entry must SAY why it ended — "Run interrupted by engine restart…" —
    /// not just truncate silently). Returns `false` when no entry matches.
    pub fn append_error_part(
        &self,
        message_id: &str,
        part_id: &str,
        message: &str,
    ) -> Result<bool, DocError> {
        self.append_message_part(
            message_id,
            &MessagePart::Error {
                id: part_id.into(),
                message: message.into(),
            },
        )
    }

    /// Append host-owned metadata idempotently, including to a queued user entry.
    pub fn append_message_part(
        &self,
        message_id: &str,
        new_part: &MessagePart,
    ) -> Result<bool, DocError> {
        let writing = self.writing();
        let part_id = new_part.id();
        let messages = self.doc.get_list("messages");
        for i in 0..messages.len() {
            let Some(loro::ValueOrContainer::Container(loro::Container::Map(entry))) =
                messages.get(i)
            else {
                continue;
            };
            let id_matches = matches!(
                entry.get("id"),
                Some(loro::ValueOrContainer::Value(LoroValue::String(s))) if s.as_str() == message_id
            );
            if !id_matches {
                continue;
            }
            let Some(loro::ValueOrContainer::Container(loro::Container::List(parts))) =
                entry.get("parts")
            else {
                continue;
            };
            // Idempotent per part id (recovery may re-run on a crash loop).
            for j in 0..parts.len() {
                if let Some(loro::ValueOrContainer::Container(loro::Container::Map(part))) =
                    parts.get(j)
                    && matches!(
                        part.get("id"),
                        Some(loro::ValueOrContainer::Value(LoroValue::String(s))) if s.as_str() == part_id
                    )
                {
                    return Ok(true);
                }
            }
            push_part(&parts, new_part)?;
            self.commit(writing);
            return Ok(true);
        }
        Ok(false)
    }

    /// Put `part` right after the tool part `tool_id`, in the newest entry
    /// holding that call: a tool's view can be ready after its reply finished.
    /// Returns `false` when no entry has the call or the part is there already.
    pub fn insert_after_tool(&self, tool_id: &str, part: &MessagePart) -> Result<bool, DocError> {
        let writing = self.writing();
        let messages = self.doc.get_list("messages");
        for i in (0..messages.len()).rev() {
            let Some(loro::ValueOrContainer::Container(loro::Container::Map(entry))) =
                messages.get(i)
            else {
                continue;
            };
            let Some(loro::ValueOrContainer::Container(loro::Container::List(parts))) =
                entry.get("parts")
            else {
                continue;
            };
            let ids: Vec<Option<String>> = (0..parts.len())
                .map(|j| match parts.get(j) {
                    Some(loro::ValueOrContainer::Container(loro::Container::Map(part))) => {
                        match part.get("id") {
                            Some(loro::ValueOrContainer::Value(LoroValue::String(id))) => {
                                Some(id.to_string())
                            }
                            _ => None,
                        }
                    }
                    _ => None,
                })
                .collect();
            let Some(tool) = ids.iter().position(|id| id.as_deref() == Some(tool_id)) else {
                continue;
            };
            if ids.iter().any(|id| id.as_deref() == Some(part.id())) {
                return Ok(false);
            }
            insert_part(&parts, tool + 1, part)?;
            self.commit(writing);
            return Ok(true);
        }
        Ok(false)
    }

    /// Mark the input part carrying `request_id` resolved, wherever it lives
    /// (input parts store the request id as their part id). The live-run path
    /// resolves through the entry fold; this direct write is for answers to a
    /// question whose run already died — no fold owns the entry anymore.
    /// Returns `false` when no such part exists.
    pub fn resolve_input(
        &self,
        request_id: &str,
        answers: &[zuse_protocol::UserInputAnswer],
    ) -> Result<bool, DocError> {
        let writing = self.writing();
        let messages = self.doc.get_list("messages");
        for i in 0..messages.len() {
            let Some(loro::ValueOrContainer::Container(loro::Container::Map(entry))) =
                messages.get(i)
            else {
                continue;
            };
            let Some(loro::ValueOrContainer::Container(loro::Container::List(parts))) =
                entry.get("parts")
            else {
                continue;
            };
            for j in 0..parts.len() {
                let Some(loro::ValueOrContainer::Container(loro::Container::Map(part))) =
                    parts.get(j)
                else {
                    continue;
                };
                let is_input = matches!(
                    part.get("kind"),
                    Some(loro::ValueOrContainer::Value(LoroValue::String(s))) if s.as_str() == "input"
                );
                let id_matches = matches!(
                    part.get("id"),
                    Some(loro::ValueOrContainer::Value(LoroValue::String(s))) if s.as_str() == request_id
                );
                if is_input && id_matches {
                    part.insert("resolved", true)?;
                    if !answers.is_empty() {
                        part.insert(
                            "answers",
                            loro_value_from_json(&serde_json::to_value(answers)?),
                        )?;
                    }
                    self.commit(writing);
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    /// Update a subagent SPAWN CHIP (a tool part) in place, wherever it
    /// lives: `resolved`-style stamping for the eager-done world, where the
    /// chip's entry is usually already finished by the time the background
    /// subagent produces its lifecycle. Searched from the NEWEST entry back
    /// (the chip belongs to a recent turn). `None` fields are left as-is.
    pub fn update_subagent_chip(
        &self,
        part_id: &str,
        subagent_ref: Option<&str>,
        status: Option<&str>,
        tail: Option<&str>,
    ) -> Result<bool, DocError> {
        let writing = self.writing();
        let messages = self.doc.get_list("messages");
        for i in (0..messages.len()).rev() {
            let Some(loro::ValueOrContainer::Container(loro::Container::Map(entry))) =
                messages.get(i)
            else {
                continue;
            };
            let Some(loro::ValueOrContainer::Container(loro::Container::List(parts))) =
                entry.get("parts")
            else {
                continue;
            };
            for j in 0..parts.len() {
                let Some(loro::ValueOrContainer::Container(loro::Container::Map(part))) =
                    parts.get(j)
                else {
                    continue;
                };
                let is_tool = matches!(
                    part.get("kind"),
                    Some(loro::ValueOrContainer::Value(LoroValue::String(s))) if s.as_str() == "tool"
                );
                let id_matches = matches!(
                    part.get("id"),
                    Some(loro::ValueOrContainer::Value(LoroValue::String(s))) if s.as_str() == part_id
                );
                if is_tool && id_matches {
                    // Genus gate: subagent lifecycle only ever lands on a
                    // SPAWN call. Mis-keyed tagged traffic (a driver bug —
                    // claude's background shells settled through the
                    // subagent subtype, 2026-08-20) must not decorate an
                    // ordinary chip with a ref to a doc it never had.
                    let is_spawn = part
                        .get("call")
                        .and_then(|v| match v {
                            loro::ValueOrContainer::Value(v) => serde_json::to_value(v).ok(),
                            _ => None,
                        })
                        .and_then(|j| serde_json::from_value::<zuse_protocol::ToolCall>(j).ok())
                        // Background workflow runs settle the same way.
                        .is_some_and(|c| c.is_subagent_spawn() || c.is_workflow_run());
                    if !is_spawn {
                        return Ok(false);
                    }
                    if let Some(r) = subagent_ref {
                        part.insert("subagentRef", r)?;
                    }
                    if let Some(s) = status {
                        part.insert("subagentStatus", s)?;
                    }
                    if let Some(t) = tail {
                        part.insert("subagentTail", t)?;
                    }
                    self.commit(writing);
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    /// Replace a tool part's call in place, wherever its entry sits — the
    /// path for calls that change after their segment finished (a background
    /// workflow run's progress snapshot). The call passes the render-parts
    /// privacy policy first. Only a call of the same genus is replaced (a
    /// workflow run by a workflow run, an Exec by an Exec, …), so a mis-keyed
    /// update can never turn one kind of chip into another. An unchanged
    /// call writes nothing, keeping repeated snapshots out of the oplog.
    /// `Ok(true)` when the doc changed.
    pub fn update_tool_call(
        &self,
        part_id: &str,
        call: &zuse_protocol::ToolCall,
    ) -> Result<bool, DocError> {
        let writing = self.writing();
        let call = crate::sanitize_tool_call(call);
        let Ok(next) = serde_json::to_value(&call) else {
            return Ok(false);
        };
        let messages = self.doc.get_list("messages");
        for i in (0..messages.len()).rev() {
            let Some(loro::ValueOrContainer::Container(loro::Container::Map(entry))) =
                messages.get(i)
            else {
                continue;
            };
            let Some(loro::ValueOrContainer::Container(loro::Container::List(parts))) =
                entry.get("parts")
            else {
                continue;
            };
            for j in 0..parts.len() {
                let Some(loro::ValueOrContainer::Container(loro::Container::Map(part))) =
                    parts.get(j)
                else {
                    continue;
                };
                let is_tool = matches!(
                    part.get("kind"),
                    Some(loro::ValueOrContainer::Value(LoroValue::String(s))) if s.as_str() == "tool"
                );
                let id_matches = matches!(
                    part.get("id"),
                    Some(loro::ValueOrContainer::Value(LoroValue::String(s))) if s.as_str() == part_id
                );
                if !(is_tool && id_matches) {
                    continue;
                }
                let current = part.get("call").and_then(|v| match v {
                    loro::ValueOrContainer::Value(v) => serde_json::to_value(v).ok(),
                    _ => None,
                });
                let same_genus = current
                    .as_ref()
                    .and_then(|j| serde_json::from_value::<zuse_protocol::ToolCall>(j.clone()).ok())
                    .is_some_and(|existing| {
                        std::mem::discriminant(&existing) == std::mem::discriminant(&call)
                            && existing.is_workflow_run() == call.is_workflow_run()
                    });
                if !same_genus || current.as_ref() == Some(&next) {
                    return Ok(false);
                }
                part.insert("call", loro_value_from_json(&next))?;
                self.commit(writing);
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Export a snapshot (persistence) — `ExportMode::Snapshot`.
    pub fn export_snapshot(&self) -> Result<Vec<u8>, DocError> {
        // An export commits what is pending, so it takes a turn like a writer.
        let _turn = self.turn();
        self.doc
            .export(ExportMode::Snapshot)
            .map_err(|e| DocError::Schema(e.to_string()))
    }
}

/// Add a whole row, inside the caller's write.
pub(crate) fn push_entry(messages: &LoroList, entry: &SessionMessageEntry) -> Result<(), DocError> {
    let map = messages.push_container(LoroMap::new())?;
    write_entry_scalar_fields(&map, entry)?;
    let parts = map.insert_container("parts", LoroList::new())?;
    for part in &entry.parts {
        push_part(&parts, part)?;
    }
    Ok(())
}

fn write_entry_scalar_fields(map: &LoroMap, entry: &SessionMessageEntry) -> Result<(), DocError> {
    map.insert("id", entry.id.as_str())?;
    map.insert(
        "role",
        match entry.role {
            MessageRole::User => "user",
            MessageRole::Assistant => "assistant",
            MessageRole::System => "system",
        },
    )?;
    map.insert("createdAt", entry.created_at)?;
    map.insert("deviceId", entry.device_id.as_str())?;
    if let Some(status) = entry.status {
        map.insert("status", status_str(status))?;
    }
    if let Some(continuation_of) = &entry.continuation_of {
        map.insert("continuationOf", continuation_of.as_str())?;
    }
    if let Some(duration_ms) = entry.duration_ms {
        map.insert("durationMs", duration_ms)?;
    }
    Ok(())
}

fn status_str(status: MessageStatus) -> &'static str {
    match status {
        MessageStatus::Streaming => "streaming",
        MessageStatus::Complete => "complete",
        MessageStatus::Aborted => "aborted",
    }
}

/// Append one part map to a parts list; text bodies become LoroText containers.
fn push_part(parts: &LoroList, part: &MessagePart) -> Result<(), DocError> {
    insert_part(parts, parts.len(), part)
}

fn insert_part(parts: &LoroList, index: usize, part: &MessagePart) -> Result<(), DocError> {
    let map = parts.insert_container(index, LoroMap::new())?;
    let doc_part = to_doc_part(part)?;
    map.insert("id", doc_part.id.as_str())?;
    map.insert("kind", doc_part.kind.as_str())?;
    if let Some(text) = &doc_part.text {
        let t = map.insert_container("text", LoroText::new())?;
        t.insert(0, text)?;
    }
    if let Some(reasoning) = &doc_part.reasoning {
        // LoroText like `text`: reasoning streams token by token, and
        // whole-value rewrites cost ~125x the oplog of a text append.
        let t = map.insert_container("reasoning", LoroText::new())?;
        t.insert(0, reasoning)?;
    }
    for (key, value) in [
        ("path", &doc_part.path),
        ("name", &doc_part.name),
        ("mimeType", &doc_part.mime_type),
    ] {
        if let Some(value) = value {
            map.insert(key, value.as_str())?;
        }
    }
    if let Some(source) = &doc_part.source {
        map.insert(
            "source",
            loro_value_from_json(&serde_json::to_value(source)?),
        )?;
    }
    if let Some(agent) = &doc_part.agent {
        map.insert("agent", loro_value_from_json(&serde_json::to_value(agent)?))?;
    }
    if let Some(previous) = &doc_part.previous_agent {
        map.insert(
            "previousAgent",
            loro_value_from_json(&serde_json::to_value(previous)?),
        )?;
    }
    if let Some(call) = &doc_part.call {
        map.insert("call", loro_value_from_json(call))?;
    }
    if let Some(is_error) = doc_part.is_error {
        map.insert("isError", is_error)?;
    }
    if let Some(questions) = &doc_part.questions {
        map.insert("questions", loro_value_from_json(questions))?;
    }
    if let Some(resolved) = doc_part.resolved {
        map.insert("resolved", resolved)?;
    }
    if let Some(answers) = &doc_part.answers {
        map.insert("answers", loro_value_from_json(answers))?;
    }
    if let Some(message) = &doc_part.message {
        map.insert("message", message.as_str())?;
    }
    if let Some(spec) = &doc_part.spec {
        map.insert("spec", spec.as_str())?;
    }
    for (key, value) in [
        ("sourceChatId", &doc_part.source_chat_id),
        ("sourceTitle", &doc_part.source_title),
        ("destination", &doc_part.destination),
        ("toolId", &doc_part.tool_id),
        ("server", &doc_part.server),
    ] {
        if let Some(value) = value {
            map.insert(key, value.as_str())?;
        }
    }
    if let Some(back) = doc_part.back {
        map.insert("back", back)?;
    }
    if let Some(output) = &doc_part.output {
        map.insert("output", output.as_str())?;
    }
    if let Some(diff) = &doc_part.diff {
        map.insert("diff", loro_value_from_json(diff))?;
    }
    if let Some(output_ref) = &doc_part.output_ref {
        map.insert("outputRef", output_ref.as_str())?;
    }
    if let Some(output_bytes) = doc_part.output_bytes {
        map.insert("outputBytes", output_bytes as i64)?;
    }
    if let Some(label) = &doc_part.computer_label {
        map.insert("computerLabel", label.as_str())?;
    }
    if let Some(diff_ref) = &doc_part.diff_ref {
        map.insert("diffRef", diff_ref.as_str())?;
    }
    if let Some(diff_stats) = &doc_part.diff_stats {
        map.insert("diffStats", loro_value_from_json(diff_stats))?;
    }
    if let Some(subagent_ref) = &doc_part.subagent_ref {
        map.insert("subagentRef", subagent_ref.as_str())?;
    }
    if let Some(subagent_status) = &doc_part.subagent_status {
        map.insert("subagentStatus", subagent_status.as_str())?;
    }
    if let Some(subagent_tail) = &doc_part.subagent_tail {
        map.insert("subagentTail", subagent_tail.as_str())?;
    }
    Ok(())
}

/// Decode ONE `messages` entry map's deep JSON value (same strict-then-salvage
/// policy as [`SessionDoc::read_entries`]). The per-entry seam for viewers
/// that keep an incremental transcript mirror: they re-decode only the entry
/// maps a commit touched instead of materializing the whole list.
pub fn decode_entry_json(v: serde_json::Value) -> Result<SessionMessageEntry, DocError> {
    entry_from_json(v)
}

fn entry_from_json(v: serde_json::Value) -> Result<SessionMessageEntry, DocError> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct RawEntry {
        id: String,
        role: MessageRole,
        #[serde(default)]
        parts: Vec<DocPartJson>,
        created_at: i64,
        device_id: String,
        #[serde(default)]
        status: Option<MessageStatus>,
        #[serde(default)]
        continuation_of: Option<String>,
        #[serde(default)]
        duration_ms: Option<i64>,
    }
    match RawEntry::deserialize(&v) {
        Ok(raw) => Ok(SessionMessageEntry {
            id: raw.id,
            role: raw.role,
            parts: raw.parts.into_iter().map(from_doc_part).collect(),
            created_at: raw.created_at,
            device_id: raw.device_id,
            status: raw.status,
            continuation_of: raw.continuation_of,
            duration_ms: raw.duration_ms,
        }),
        // 2026-08-10 incident rule: a missing field must cost AT MOST what
        // the field carried — never the entry, never the transcript. Rooms
        // merge writes from every device and app version; one bad writer
        // (or one mangled export) blanking whole sessions for every reader
        // is exactly what tonight looked like.
        Err(strict_err) => salvage_entry(v, strict_err),
    }
}

/// Field-level salvage for entries the strict shape rejects. Missing
/// identity/attribution fields get deterministic stand-ins (content-hashed
/// id, so repeated reads and continuation joins stay stable); parts are
/// salvaged individually — a part missing `kind` is inferred from its
/// content shape, and only truly contentless parts are dropped.
fn salvage_entry(
    v: serde_json::Value,
    strict_err: serde_json::Error,
) -> Result<SessionMessageEntry, DocError> {
    let Some(obj) = v.as_object() else {
        return Err(DocError::Json(strict_err));
    };
    let stable_hash = {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        v.to_string().hash(&mut hasher);
        hasher.finish()
    };
    let str_field = |key: &str| obj.get(key).and_then(|x| x.as_str()).map(str::to_owned);
    let id = str_field("id").unwrap_or_else(|| format!("recovered-{stable_hash:016x}"));
    let role = obj
        .get("role")
        .and_then(|r| serde_json::from_value::<MessageRole>(r.clone()).ok())
        .unwrap_or(MessageRole::Assistant);
    let mut parts = Vec::new();
    let mut dropped_parts = 0usize;
    if let Some(raw_parts) = obj.get("parts").and_then(|p| p.as_array()) {
        for (ix, part) in raw_parts.iter().enumerate() {
            match serde_json::from_value::<DocPartJson>(part.clone()) {
                Ok(p) => parts.push(from_doc_part(p)),
                Err(_) => match salvage_part(part, &id, ix) {
                    Some(p) => parts.push(p),
                    None => dropped_parts += 1,
                },
            }
        }
    }
    tracing::warn!(
        entry = %id,
        error = %strict_err,
        salvaged_parts = parts.len(),
        dropped_parts,
        "transcript entry failed strict parse; salvaged"
    );
    Ok(SessionMessageEntry {
        id,
        role,
        parts,
        created_at: obj.get("createdAt").and_then(|x| x.as_i64()).unwrap_or(0),
        device_id: str_field("deviceId").unwrap_or_default(),
        status: obj
            .get("status")
            .and_then(|s| serde_json::from_value(s.clone()).ok()),
        continuation_of: str_field("continuationOf"),
        duration_ms: obj.get("durationMs").and_then(|x| x.as_i64()),
    })
}

/// Salvage one part whose strict `DocPartJson` parse failed: infer the kind
/// from the content shape (`text` → text part, parseable `call` → tool
/// part). `None` only when nothing renderable survives.
fn salvage_part(part: &serde_json::Value, entry_id: &str, ix: usize) -> Option<MessagePart> {
    let obj = part.as_object()?;
    let id = obj
        .get("id")
        .and_then(|x| x.as_str())
        .map(str::to_owned)
        .unwrap_or_else(|| format!("{entry_id}#recovered-{ix}"));
    if obj.get("kind").and_then(|v| v.as_str()) == Some("image") {
        let field = |key| obj.get(key).and_then(|v| v.as_str()).map(str::to_owned);
        return Some(image_part(
            id,
            field("path"),
            field("name"),
            field("mimeType"),
        ));
    }
    if let Some(reasoning) = obj.get("reasoning").and_then(|x| x.as_str()) {
        return Some(MessagePart::Reasoning {
            id,
            text: reasoning.to_owned(),
        });
    }
    if let Some(text) = obj.get("text").and_then(|x| x.as_str()) {
        return Some(MessagePart::Text {
            id,
            text: text.to_owned(),
        });
    }
    if let Some(call) = obj
        .get("call")
        .and_then(|c| serde_json::from_value(c.clone()).ok())
    {
        return Some(MessagePart::Tool {
            id,
            call,
            is_error: obj
                .get("isError")
                .and_then(|x| x.as_bool())
                .unwrap_or(false),
            resolved: obj
                .get("resolved")
                .and_then(|x| x.as_bool())
                .unwrap_or(true),
            output: obj
                .get("output")
                .and_then(|x| x.as_str())
                .map(str::to_owned),
            diff: None,
            output_ref: None,
            output_bytes: None,
            computer_label: None,
            diff_ref: None,
            diff_stats: None,
            subagent_ref: None,
            subagent_status: None,
            subagent_tail: None,
        });
    }
    if let Some(message) = obj.get("message").and_then(|x| x.as_str()) {
        return Some(MessagePart::Error {
            id,
            message: message.to_owned(),
        });
    }
    None
}

/// Render-time continuation join at the entry level (`joinContinuations` in TS):
/// concatenate continuation entries' parts onto their root, in list order.
pub fn join_continuation_entries(entries: Vec<SessionMessageEntry>) -> Vec<SessionMessageEntry> {
    if !entries.iter().any(|e| e.continuation_of.is_some()) {
        return entries;
    }
    let mut out: Vec<SessionMessageEntry> = Vec::with_capacity(entries.len());
    let mut root_index: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for entry in entries {
        match &entry.continuation_of {
            Some(root_id) => {
                if let Some(&at) = root_index.get(root_id) {
                    out[at].parts.extend(entry.parts);
                    if entry.duration_ms.is_some() {
                        out[at].duration_ms = entry.duration_ms;
                    }
                } else {
                    // Orphan continuation — surface as its own entry rather than dropping.
                    out.push(entry);
                }
            }
            None => {
                root_index.insert(entry.id.clone(), out.len());
                out.push(entry);
            }
        }
    }
    out
}

/// Incremental streaming writer for one assistant entry.
///
/// Port of zuse's `DocSegmentWriter` diff discipline: called with the *folded* parts of the
/// live segment (from `fold_event_into_parts`) at each commit tick, it diffs against what's in
/// the doc and writes only the delta:
/// - trailing text growth → `LoroText` append (RLE-merged),
/// - new parts → pushed,
/// - tool call refresh / resolution / input resolution → in-place map updates.
///
/// Invariant relied upon: the fold only ever APPENDS parts or grows the trailing text; earlier
/// text never mutates. Tool/input parts may update fields in place.
pub struct SegmentWriter<'a> {
    doc: &'a SessionDoc,
    /// Index of this entry in the `messages` list.
    entry_index: usize,
    /// Mirror of what we've written so far (part id → app part).
    written: Vec<MessagePart>,
    created_at: i64,
}

impl<'a> SegmentWriter<'a> {
    /// Begin a streaming assistant entry: pushes the entry with `status: streaming`, no parts.
    pub fn begin(
        doc: &'a SessionDoc,
        entry_id: &str,
        device_id: &str,
        created_at: i64,
    ) -> Result<Self, DocError> {
        let writing = doc.writing();
        let messages = doc.doc.get_list("messages");
        let entry_index = messages.len();
        let map = messages.push_container(LoroMap::new())?;
        write_entry_scalar_fields(
            &map,
            &SessionMessageEntry {
                id: entry_id.into(),
                role: MessageRole::Assistant,
                parts: vec![],
                created_at,
                device_id: device_id.into(),
                status: Some(MessageStatus::Streaming),
                continuation_of: None,
                duration_ms: None,
            },
        )?;
        map.insert_container("parts", LoroList::new())?;
        doc.commit(writing);
        Ok(Self {
            doc,
            entry_index,
            written: Vec::new(),
            created_at,
        })
    }

    /// Reattach to a streaming entry a prior [`Self::begin`] pushed on the
    /// same doc, with the caller-held mirror of what was already written —
    /// the seam that lets a sink hold `(entry_index, written)` between
    /// coalesced flushes instead of a doc-borrowing writer.
    pub fn resume(doc: &'a SessionDoc, entry_index: usize, written: Vec<MessagePart>) -> Self {
        let created_at = match doc.doc.get_list("messages").get(entry_index) {
            Some(loro::ValueOrContainer::Container(loro::Container::Map(map))) => {
                match map.get("createdAt") {
                    Some(loro::ValueOrContainer::Value(LoroValue::I64(ms))) => ms,
                    _ => 0,
                }
            }
            _ => 0,
        };
        Self {
            doc,
            entry_index,
            written,
            created_at,
        }
    }

    /// The state a later [`Self::resume`] needs.
    pub fn into_state(self) -> (usize, Vec<MessagePart>) {
        (self.entry_index, self.written)
    }

    fn entry_map(&self) -> Result<LoroMap, DocError> {
        let messages = self.doc.doc.get_list("messages");
        match messages.get(self.entry_index) {
            Some(loro::ValueOrContainer::Container(loro::Container::Map(map))) => Ok(map),
            _ => Err(DocError::Schema("streaming entry map missing".into())),
        }
    }

    fn parts_list(&self) -> Result<LoroList, DocError> {
        match self.entry_map()?.get("parts") {
            Some(loro::ValueOrContainer::Container(loro::Container::List(list))) => Ok(list),
            _ => Err(DocError::Schema(
                "streaming entry parts list missing".into(),
            )),
        }
    }

    /// Diff `folded` (the full folded segment so far) into the doc.
    pub fn sync(&mut self, folded: &[MessagePart]) -> Result<(), DocError> {
        let doc = self.doc;
        let writing = doc.writing();
        if self.write_parts(folded)? {
            doc.commit(writing);
        }
        Ok(())
    }

    /// Whether anything was written; the caller holds the write and commits.
    fn write_parts(&mut self, folded: &[MessagePart]) -> Result<bool, DocError> {
        let parts = self.parts_list()?;
        let mut dirty = false;

        for (i, part) in folded.iter().enumerate() {
            match self.written.get(i) {
                None => {
                    push_part(&parts, part)?;
                    self.written.push(part.clone());
                    dirty = true;
                }
                Some(prev) if prev == part => {}
                // A tool's view comes in after its call, ahead of what the
                // agent has said since.
                Some(prev)
                    if matches!(part, MessagePart::McpApp { .. }) && prev.id() != part.id() =>
                {
                    insert_part(&parts, i, part)?;
                    self.written.insert(i, part.clone());
                    dirty = true;
                }
                Some(prev) => {
                    // Trailing growth of a text-bodied part appends into its
                    // LoroText container instead of rewriting the map value.
                    let grown = match (prev, part) {
                        (
                            MessagePart::Text { text: old, .. },
                            MessagePart::Text { text: new, .. },
                        ) if new.starts_with(old.as_str()) => Some(("text", old, new)),
                        (
                            MessagePart::Reasoning { text: old, .. },
                            MessagePart::Reasoning { text: new, .. },
                        ) if new.starts_with(old.as_str()) => Some(("reasoning", old, new)),
                        _ => None,
                    };
                    match grown {
                        Some((field, old, new)) => {
                            let delta = &new[old.len()..];
                            if !delta.is_empty() {
                                let part_map = part_map_at(&parts, i)?;
                                match part_map.get(field) {
                                    Some(loro::ValueOrContainer::Container(
                                        loro::Container::Text(t),
                                    )) => {
                                        let len = t.len_unicode();
                                        t.insert(len, delta)?;
                                    }
                                    _ => {
                                        return Err(DocError::Schema(format!(
                                            "{field} part missing LoroText"
                                        )));
                                    }
                                }
                                dirty = true;
                            }
                        }
                        None => {
                            // Field-level update (tool refresh/resolve, input resolve, or a
                            // non-append text rewrite, which the fold shouldn't produce —
                            // rewrite the part map fields defensively).
                            let part_map = part_map_at(&parts, i)?;
                            update_part_fields(&part_map, part)?;
                            dirty = true;
                        }
                    }
                    self.written[i] = part.clone();
                }
            }
        }

        Ok(dirty)
    }

    /// Finish the stream: sync final parts, stamp a terminal status, and
    /// record how long the turn ran (`now - createdAt`).
    pub fn finish(mut self, folded: &[MessagePart], status: MessageStatus) -> Result<(), DocError> {
        let doc = self.doc;
        let writing = doc.writing();
        self.write_parts(folded)?;
        let map = self.entry_map()?;
        map.insert("status", status_str(status))?;
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(self.created_at);
        if self.created_at > 0 {
            map.insert("durationMs", (now - self.created_at).max(0))?;
        }
        doc.commit(writing);
        Ok(())
    }
}

fn part_map_at(parts: &LoroList, index: usize) -> Result<LoroMap, DocError> {
    match parts.get(index) {
        Some(loro::ValueOrContainer::Container(loro::Container::Map(map))) => Ok(map),
        _ => Err(DocError::Schema(format!("part map missing at {index}"))),
    }
}

/// In-place field refresh for tool/input parts (and defensive text rewrite).
fn update_part_fields(map: &LoroMap, part: &MessagePart) -> Result<(), DocError> {
    let doc_part = to_doc_part(part)?;
    for (key, value) in [
        ("path", &doc_part.path),
        ("name", &doc_part.name),
        ("mimeType", &doc_part.mime_type),
    ] {
        if let Some(value) = value {
            map.insert(key, value.as_str())?;
        }
    }
    if let Some(call) = &doc_part.call {
        map.insert("call", loro_value_from_json(call))?;
    }
    if let Some(is_error) = doc_part.is_error {
        map.insert("isError", is_error)?;
    }
    if let Some(questions) = &doc_part.questions {
        map.insert("questions", loro_value_from_json(questions))?;
    }
    if let Some(resolved) = doc_part.resolved {
        map.insert("resolved", resolved)?;
    }
    if let Some(answers) = &doc_part.answers {
        map.insert("answers", loro_value_from_json(answers))?;
    }
    if let Some(message) = &doc_part.message {
        map.insert("message", message.as_str())?;
    }
    if let Some(spec) = &doc_part.spec {
        map.insert("spec", spec.as_str())?;
    }
    if let Some(output) = &doc_part.output {
        map.insert("output", output.as_str())?;
    }
    if let Some(diff) = &doc_part.diff {
        map.insert("diff", loro_value_from_json(diff))?;
    }
    if let Some(output_ref) = &doc_part.output_ref {
        map.insert("outputRef", output_ref.as_str())?;
    }
    if let Some(output_bytes) = doc_part.output_bytes {
        map.insert("outputBytes", output_bytes as i64)?;
    }
    if let Some(label) = &doc_part.computer_label {
        map.insert("computerLabel", label.as_str())?;
    }
    if let Some(diff_ref) = &doc_part.diff_ref {
        map.insert("diffRef", diff_ref.as_str())?;
    }
    if let Some(diff_stats) = &doc_part.diff_stats {
        map.insert("diffStats", loro_value_from_json(diff_stats))?;
    }
    if let Some(subagent_ref) = &doc_part.subagent_ref {
        map.insert("subagentRef", subagent_ref.as_str())?;
    }
    if let Some(subagent_status) = &doc_part.subagent_status {
        map.insert("subagentStatus", subagent_status.as_str())?;
    }
    if let Some(subagent_tail) = &doc_part.subagent_tail {
        map.insert("subagentTail", subagent_tail.as_str())?;
    }
    if let Some(text) = &doc_part.text {
        // Defensive path only — the fold never rewrites earlier text.
        if let Some(loro::ValueOrContainer::Container(loro::Container::Text(t))) = map.get("text") {
            t.update(text, Default::default())
                .map_err(|e| DocError::Schema(e.to_string()))?;
        }
    }
    if let Some(reasoning) = &doc_part.reasoning {
        // Same defensive rewrite for the reasoning body.
        if let Some(loro::ValueOrContainer::Container(loro::Container::Text(t))) =
            map.get("reasoning")
        {
            t.update(reasoning, Default::default())
                .map_err(|e| DocError::Schema(e.to_string()))?;
        }
    }
    Ok(())
}

pub(crate) fn loro_value_from_json(v: &serde_json::Value) -> LoroValue {
    LoroValue::from(v.clone())
}

/// Tail sidecar shape (`SessionTail` in TS).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionTail {
    pub chat_id: String,
    pub schema_version: u32,
    pub messages: Vec<SessionMessageEntry>,
    pub total_messages: usize,
    pub updated_at: i64,
}

/// Materialize the last-N joined messages (`materializeTail` in TS).
pub fn materialize_tail(
    doc: &SessionDoc,
    now: i64,
    tail_count: usize,
) -> Result<SessionTail, DocError> {
    let all = join_continuation_entries(doc.read_entries()?);
    let total = all.len();
    let start = total.saturating_sub(if tail_count == 0 {
        TAIL_MESSAGE_COUNT
    } else {
        tail_count
    });
    Ok(SessionTail {
        chat_id: doc.chat_id().unwrap_or_default(),
        schema_version: SESSION_SCHEMA_VERSION,
        messages: all[start..].to_vec(),
        total_messages: total,
        updated_at: now,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parts::fold_event_into_parts;

    use zuse_protocol::{AgentEvent, ToolCall};

    #[test]
    fn legacy_todo_part_without_status_still_reads() {
        // Written by a build that only knew `done`.
        let part: DocPartJson = serde_json::from_value(serde_json::json!({
            "id": "t", "kind": "tool", "isError": false,
            "call": { "kind": "todo", "items": [
                { "text": "a", "done": true }, { "text": "b", "done": false }
            ]}
        }))
        .unwrap();
        let MessagePart::Tool {
            call: ToolCall::Todo { items },
            ..
        } = from_doc_part(part)
        else {
            panic!("a legacy todo part must still decode");
        };
        assert_eq!(items[0].status(), zuse_protocol::TodoStatus::Completed);
        assert_eq!(items[1].status(), zuse_protocol::TodoStatus::Pending);
    }

    fn saved_answers(doc: &SessionDoc) -> Vec<(bool, Vec<zuse_protocol::UserInputAnswer>)> {
        doc.read_entries()
            .unwrap()
            .into_iter()
            .flat_map(|entry| entry.parts)
            .filter_map(|part| match part {
                MessagePart::Input {
                    resolved, answers, ..
                } => Some((resolved, answers)),
                _ => None,
            })
            .collect()
    }

    /// An answered question keeps its answers in the doc, from the live run
    /// (folded event) and from a dead run's answer (`resolve_input`), so a
    /// reload or a cloud transcript still shows what the user chose.
    #[test]
    fn an_answered_question_keeps_its_answers_in_the_doc() {
        let question = zuse_protocol::UserInputQuestion {
            approval_prompt: None,
            approval: None,
            id: "q".into(),
            header: "Pick".into(),
            question: "Which one?".into(),
            options: vec!["A".into(), "B".into()],
            multi_select: false,
            prefill: None,
            multiline: false,
            takes_files: false,
        };
        let answer = vec![zuse_protocol::UserInputAnswer {
            question_id: "q".into(),
            labels: vec!["B".into()],
            attachments: Vec::new(),
        }];
        let entry = |parts| SessionMessageEntry {
            id: "a".into(),
            role: MessageRole::Assistant,
            parts,
            created_at: 1,
            device_id: "dev".into(),
            status: Some(MessageStatus::Complete),
            continuation_of: None,
            duration_ms: None,
        };
        let mut parts = Vec::new();
        for event in [
            AgentEvent::InputRequested {
                request_id: "r1".into(),
                questions: vec![question.clone()],
            },
            AgentEvent::InputResolved {
                request_id: "r1".into(),
                answers: answer.clone(),
            },
        ] {
            fold_event_into_parts(&mut parts, &event);
        }
        let live = SessionDoc::init("chat-1").unwrap();
        live.push_message(&entry(parts)).unwrap();
        assert_eq!(saved_answers(&live), [(true, answer.clone())]);

        let orphan = SessionDoc::init("chat-2").unwrap();
        let mut parts = Vec::new();
        fold_event_into_parts(
            &mut parts,
            &AgentEvent::InputRequested {
                request_id: "r2".into(),
                questions: vec![question],
            },
        );
        orphan.push_message(&entry(parts)).unwrap();
        assert_eq!(saved_answers(&orphan), [(false, vec![])]);
        assert!(orphan.resolve_input("r2", &answer).unwrap());
        assert_eq!(saved_answers(&orphan), [(true, answer)]);
    }

    #[test]
    fn a_handoff_seam_round_trips_through_the_doc() {
        let doc = SessionDoc::init("chat-1").unwrap();
        for (id, destination, back) in [("m1", "Cloud", false), ("m2", "Studio Linux", true)] {
            doc.push_message(&SessionMessageEntry {
                id: id.into(),
                role: MessageRole::System,
                parts: vec![MessagePart::Moved {
                    id: id.into(),
                    destination: destination.into(),
                    back,
                }],
                created_at: 1,
                device_id: "dev".into(),
                status: Some(MessageStatus::Complete),
                continuation_of: None,
                duration_ms: None,
            })
            .unwrap();
        }
        let parts: Vec<_> = doc
            .read_entries()
            .unwrap()
            .into_iter()
            .flat_map(|entry| entry.parts)
            .collect();
        assert_eq!(
            parts,
            [
                MessagePart::Moved {
                    id: "m1".into(),
                    destination: "Cloud".into(),
                    back: false
                },
                MessagePart::Moved {
                    id: "m2".into(),
                    destination: "Studio Linux".into(),
                    back: true
                },
            ]
        );
    }

    #[test]
    fn a_tools_view_is_written_under_its_call_during_and_after_the_reply() {
        let doc = SessionDoc::init("chat-1").unwrap();
        let mut writer = SegmentWriter::begin(&doc, "a1", "dev-a", 5).unwrap();
        let call = |id: &str| AgentEvent::ToolCall {
            id: id.into(),
            call: ToolCall::Exec {
                command: "ls".into(),
            },
        };
        let view = |tool: &str| AgentEvent::McpApp {
            id: format!("{tool}:view"),
            tool_id: tool.into(),
            title: "Board".into(),
            server: "my board".into(),
        };
        let text = |text: &str| AgentEvent::TextDelta { text: text.into() };
        let mut folded = Vec::new();
        for event in [
            call("t1"),
            text("Here "),
            view("t1"),
            text("it is."),
            call("t2"),
        ] {
            fold_event_into_parts(&mut folded, &event);
            writer.sync(&folded).unwrap();
        }
        writer.finish(&folded, MessageStatus::Complete).unwrap();
        assert_eq!(doc.read_entries().unwrap()[0].parts, folded);

        // This one's page came in after the reply had finished.
        let late = MessagePart::mcp_app(&view("t2")).unwrap();
        assert!(doc.insert_after_tool("t2", &late).unwrap());
        assert!(!doc.insert_after_tool("t2", &late).unwrap());
        assert!(!doc.insert_after_tool("t9", &late).unwrap());
        folded.push(late);
        assert_eq!(doc.read_entries().unwrap()[0].parts, folded);
    }

    #[test]
    fn segment_writer_streams_text_incrementally() {
        let doc = SessionDoc::init("chat-1").unwrap();
        let mut writer = SegmentWriter::begin(&doc, "a1", "dev-a", 5).unwrap();

        let mut folded = Vec::new();
        fold_event_into_parts(&mut folded, &AgentEvent::TextDelta { text: "Hel".into() });
        writer.sync(&folded).unwrap();
        fold_event_into_parts(&mut folded, &AgentEvent::TextDelta { text: "lo".into() });
        writer.sync(&folded).unwrap();
        fold_event_into_parts(
            &mut folded,
            &AgentEvent::ToolCall {
                id: "tool-1".into(),
                call: ToolCall::Exec {
                    command: "ls".into(),
                },
            },
        );
        writer.sync(&folded).unwrap();
        fold_event_into_parts(
            &mut folded,
            &AgentEvent::ToolResult {
                id: "tool-1".into(),
                is_error: false,
                output: None,
                diff: None,
            },
        );
        writer.sync(&folded).unwrap();
        writer.finish(&folded, MessageStatus::Complete).unwrap();

        let entries = doc.read_entries().unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].status, Some(MessageStatus::Complete));
        assert!(
            entries[0].duration_ms.is_some(),
            "finish stamps how long the turn ran"
        );
        assert_eq!(entries[0].parts.len(), 2);
        match &entries[0].parts[0] {
            MessagePart::Text { text, .. } => assert_eq!(text, "Hello"),
            other => panic!("unexpected {other:?}"),
        }
        match &entries[0].parts[1] {
            MessagePart::Tool {
                resolved, is_error, ..
            } => {
                assert!(*resolved);
                assert!(!*is_error);
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    /// Old pre-strip docs carry inline `output`/`diff` — they must still read
    /// back (schema changes are serde-additive ONLY; old readers, old docs).
    #[test]
    fn pre_strip_doc_parts_still_round_trip() {
        let doc = SessionDoc::init("chat-3").unwrap();
        doc.push_message(&SessionMessageEntry {
            id: "m1".into(),
            role: MessageRole::Assistant,
            parts: vec![MessagePart::Tool {
                id: "t1".into(),
                call: ToolCall::Exec {
                    command: "ls".into(),
                },
                is_error: false,
                resolved: true,
                output: Some("full inline output\nline 2".into()),
                diff: Some(zuse_protocol::ToolDiff {
                    path: "/w/a.rs".into(),
                    old_text: Some("old".into()),
                    new_text: "new".into(),
                }),
                output_ref: None,
                output_bytes: None,
                computer_label: None,
                diff_ref: None,
                diff_stats: None,
                subagent_ref: None,
                subagent_status: None,
                subagent_tail: None,
            }],
            created_at: 1,
            device_id: "dev-a".into(),
            status: Some(MessageStatus::Complete),
            continuation_of: None,
            duration_ms: None,
        })
        .unwrap();
        let entries = doc.read_entries().unwrap();
        match &entries[0].parts[0] {
            MessagePart::Tool { output, diff, .. } => {
                assert_eq!(output.as_deref(), Some("full inline output\nline 2"));
                assert_eq!(diff.as_ref().unwrap().new_text, "new");
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    /// 2026-08-10 incident: entries/parts missing strict fields must salvage
    /// field-by-field — a fresh reader importing a room's merged doc must
    /// never render a BLANK transcript because some writer (old app version,
    /// other-platform client, mangled export) omitted metadata.
    #[test]
    fn malformed_entries_salvage_instead_of_vanishing() {
        // Entry missing `id` + `deviceId`; one part missing `kind` but
        // carrying text; one part contentless (dropped).
        let v = serde_json::json!({
            "role": "assistant",
            "createdAt": 123,
            "parts": [
                { "id": "p1", "text": "still readable" },
                { "opaque": true },
                { "id": "p3", "kind": "text", "text": "well-formed" }
            ]
        });
        let entry = entry_from_json(v.clone()).expect("salvaged");
        assert!(
            entry.id.starts_with("recovered-"),
            "deterministic stand-in id"
        );
        let again = entry_from_json(v).expect("salvaged again");
        assert_eq!(entry.id, again.id, "recovered id is stable across reads");
        assert_eq!(entry.role, MessageRole::Assistant);
        assert_eq!(entry.created_at, 123);
        assert_eq!(
            entry.parts.len(),
            2,
            "text parts survive, contentless part dropped"
        );
        match &entry.parts[0] {
            MessagePart::Text { text, .. } => assert_eq!(text, "still readable"),
            other => panic!("unexpected {other:?}"),
        }

        // Tool part missing `kind` but with a parseable call salvages as Tool.
        let v = serde_json::json!({
            "role": "assistant",
            "createdAt": 1,
            "parts": [ { "id": "t1", "call": { "kind": "exec", "command": "ls" }, "output": "x" } ]
        });
        let entry = entry_from_json(v).expect("salvaged");
        assert!(matches!(
            &entry.parts[0],
            MessagePart::Tool { resolved: true, .. }
        ));

        // Only non-objects are truly unsalvageable.
        assert!(entry_from_json(serde_json::json!("garbage")).is_err());
        assert!(entry_from_json(serde_json::json!(42)).is_err());

        // Well-formed entries take the strict path unchanged.
        let v = serde_json::json!({
            "id": "m1", "role": "user", "createdAt": 5, "deviceId": "d",
            "parts": [ { "id": "p", "kind": "text", "text": "hi" } ]
        });
        let entry = entry_from_json(v).expect("strict");
        assert_eq!(entry.id, "m1");
    }
}
