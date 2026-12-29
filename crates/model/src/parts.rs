//! Message parts: the event fold, the render-only privacy policy, and continuation splitting.
//!
//! Ports of `packages/control/src/parts.ts` (fold) and
//! `packages/session-doc/src/{render-parts,messages}.ts`.

use serde::{Deserialize, Serialize};

use zuse_protocol::{
    AgentEvent, SUBAGENT_INPUT_KEEP, ToolCall, ToolDiff, UserInputAnswer, UserInputQuestion,
};

use crate::constants::MSG_INLINE_MAX;

/// Char cap for the tool-output SUMMARY persisted into the doc: first
/// non-empty line, nothing more. The per-part 4KB cap (c951c3e) bounded each
/// part but not the session — chat 1b65e93d measured 917KB (85%) of a 1MB doc
/// in capped outputs across 426 tool parts (docs/chat2-sync.md). Full outputs
/// live in the R2 sidecar behind `output_ref`; an 84-char summary is
/// typical, so 160 is generous.
pub const TOOL_OUTPUT_SUMMARY_MAX: usize = 160;

/// The doc-resident form of a tool output (docs/chat2-sync.md A1; the R2
/// sidecar is PARKED as of 2026-08-10, so this IS the whole record in the
/// doc — the full text survives only in the host's local run journal):
///
/// - Markdown code fences are stripped first — ACP harnesses fence every
///   output, so the fence is transport wrapping, never content (pre-fix,
///   every summary read "```console…").
/// - Outputs that fit [`TOOL_OUTPUT_SUMMARY_MAX`] chars ride whole — a
///   summary of a two-line output is more UI than the output.
/// - Bigger outputs keep the first non-empty line, capped, with a `…`
///   marker meaning "there was more".
///
/// `None` for blank output.
pub fn summarize_tool_output(text: &str) -> Option<String> {
    let kept: Vec<&str> = text
        .lines()
        .filter(|l| !l.trim_start().starts_with("```"))
        .collect();
    let stripped = kept.join("\n");
    let stripped = stripped.trim();
    if stripped.is_empty() {
        return None;
    }
    if stripped.chars().count() <= TOOL_OUTPUT_SUMMARY_MAX {
        return Some(stripped.to_owned());
    }
    // Too big to inline: first non-empty line, capped. There is always more
    // than the summary here (whole output exceeded the budget), so the
    // marker is unconditional.
    let line = stripped
        .lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or(stripped)
        .trim_end();
    let mut chars = 0usize;
    let mut end = line.len();
    for (i, _) in line.char_indices() {
        if chars == TOOL_OUTPUT_SUMMARY_MAX {
            end = i;
            break;
        }
        chars += 1;
    }
    let mut out = line[..end].to_owned();
    out.push('…');
    Some(out)
}

/// Per-file diff stats persisted in place of inline diff text.
/// The inline diff was the bigger bomb than outputs — 32KB/edit, unexercised
/// only because the claude harness emits none. Full diff text lives in the
/// sidecar behind `diff_ref`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolDiffStat {
    pub path: String,
    pub additions: u64,
    pub deletions: u64,
}

/// Line-level add/delete counts for one file's diff.
pub fn diff_stat(diff: &ToolDiff) -> ToolDiffStat {
    let (additions, deletions) = match &diff.old_text {
        None => (diff.new_text.lines().count() as u64, 0),
        Some(old) => {
            let text_diff = similar::TextDiff::from_lines(old.as_str(), diff.new_text.as_str());
            let mut additions = 0u64;
            let mut deletions = 0u64;
            for change in text_diff.iter_all_changes() {
                match change.tag() {
                    similar::ChangeTag::Insert => additions += 1,
                    similar::ChangeTag::Delete => deletions += 1,
                    similar::ChangeTag::Equal => {}
                }
            }
            (additions, deletions)
        }
    };
    ToolDiffStat {
        path: diff.path.clone(),
        additions,
        deletions,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MessageStatus {
    Streaming,
    Complete,
    Aborted,
}

/// Lifecycle of a spawned subagent, carried on its spawn chip.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SubagentStatus {
    Running,
    Done,
    Failed,
}

/// Provider/model selected for one dispatched user message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentIdentity {
    pub harness: zuse_protocol::HarnessId,
    pub model: Option<String>,
}

impl AgentIdentity {
    /// Model providers can differ while using the same engine adapter.
    pub fn brand(&self) -> zuse_protocol::HarnessId {
        let model = self
            .model
            .as_deref()
            .unwrap_or("")
            .rsplit('/')
            .next()
            .unwrap_or("");
        if model.starts_with("claude-") {
            zuse_protocol::HarnessId::ClaudeCode
        } else if model.starts_with("gpt-")
            || model.starts_with("o1")
            || model.starts_with("o3")
            || model.starts_with("o4")
        {
            zuse_protocol::HarnessId::Codex
        } else {
            self.harness
        }
    }

    pub fn label(&self) -> String {
        let Some(model) = self.model.as_deref().filter(|name| !name.is_empty()) else {
            return String::from(self.harness)
                .split('-')
                .map(title_case)
                .collect::<Vec<_>>()
                .join(" ");
        };
        let model = model.rsplit('/').next().unwrap_or(model);
        if let Some(name) = model.strip_prefix("claude-") {
            let mut parts = name.split('-');
            let family = parts.next().unwrap_or(name);
            let version = parts
                .take_while(|part| part.len() <= 2 && part.chars().all(|c| c.is_ascii_digit()))
                .collect::<Vec<_>>()
                .join(".");
            let mut title = family.to_owned();
            if let Some(first) = title.get_mut(..1) {
                first.make_ascii_uppercase();
            }
            return if version.is_empty() {
                title
            } else {
                format!("{title} {version}")
            };
        }
        if let Some(name) = model.strip_prefix("gpt-") {
            let mut parts = name.split('-');
            let version = parts.next().unwrap_or(name);
            let suffix = parts.map(title_case).collect::<Vec<_>>().join(" ");
            return format!("GPT-{version} {suffix}").trim_end().to_owned();
        }
        model.to_owned()
    }
}

fn title_case(value: &str) -> String {
    let mut value = value.to_owned();
    if let Some(first) = value.get_mut(..1) {
        first.make_ascii_uppercase();
    }
    value
}

impl Serialize for MessagePart {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        MessagePart::serialize(self, serializer)
    }
}
impl<'de> Deserialize<'de> for MessagePart {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = serde_json::Value::deserialize(deserializer)?;
        match MessagePart::deserialize(&value) {
            Ok(part) => Ok(part),
            Err(_) if value["kind"].is_string() => Ok(MessagePart::Text {
                id: value["id"].as_str().unwrap_or_default().to_owned(),
                text: String::new(),
            }),
            Err(error) => Err(serde::de::Error::custom(error)),
        }
    }
}

/// One rendered part of an assistant message.
///
/// A part this build can't read (a kind a newer runtime or app added) reads
/// as an empty text part, which renders as nothing: the same fallback the
/// document path has, so a newer computer's history always opens.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(remote = "Self")]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum MessagePart {
    /// Slack attribution; the Text part retains the complete provider prompt.
    MessageSource {
        id: String,
        source: zuse_protocol::slack::MessageSource,
    },
    /// Invisible dispatch metadata; a changed identity renders above the user message.
    #[serde(rename_all = "camelCase")]
    AgentContext {
        id: String,
        agent: AgentIdentity,
        previous_agent: Option<AgentIdentity>,
    },
    Text {
        id: String,
        text: String,
    },
    #[serde(rename_all = "camelCase")]
    Image {
        id: String,
        path: String,
        name: String,
        mime_type: String,
    },
    /// An agent-authored visual (`show_visual`): a Luau script stored on the
    /// host at `path`, rendered natively. Old desktop builds' unknown-kind
    /// fallback yields an empty text part (invisible); iOS drops unknown kinds.
    Visual {
        id: String,
        path: String,
        title: String,
    },
    /// An agent-authored UI block (`show_ui`): a validated component spec,
    /// rendered natively inline in the transcript. Rides its own doc field (`spec`),
    /// so older builds degrade to an invisible empty part.
    UiBlock {
        id: String,
        spec: String,
    },
    /// An MCP tool's interactive view, right after its tool part. The page and
    /// its last result stay on the host, found by `id`. Builds that don't know
    /// it show the plain tool call alone.
    #[serde(rename_all = "camelCase")]
    McpApp {
        id: String,
        tool_id: String,
        title: String,
        server: String,
    },
    /// Model thinking. Carries its body in a dedicated doc field (`reasoning`,
    /// never `text`) so pre-reasoning desktop builds — whose unknown-kind
    /// fallback renders `text` as prose — degrade to an invisible empty text
    /// part instead of leaking raw thinking into the transcript. iOS drops
    /// unknown kinds entirely.
    Reasoning {
        id: String,
        text: String,
    },
    #[serde(rename_all = "camelCase")]
    Tool {
        id: String,
        call: ToolCall,
        #[serde(default)]
        is_error: bool,
        /// True once a ToolResult arrived.
        #[serde(default)]
        resolved: bool,
        /// One-line tool output summary ([`summarize_tool_output`]). Old
        /// entries (pre-strip) still carry up to 4KB here; old app versions
        /// render this field either way, so the strip is invisible to them.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        output: Option<String>,
        /// The owner and device named by a completed computer bridge call.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        computer_label: Option<String>,
        /// Inline file diff — written by pre-strip app versions only; new
        /// folds persist [`Self::Tool::diff_stats`] + `diff_ref` instead.
        /// Kept so old docs render their diffs.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        diff: Option<ToolDiff>,
        /// Sidecar key (`{chatId}/{partId}`) of the full output — additive;
        /// stamped by [`apply_sidecar_refs`] (the fold is chat-agnostic).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        output_ref: Option<String>,
        /// Full-output byte length, so the UI can say "Show full output (12 KB)".
        #[serde(default, skip_serializing_if = "Option::is_none")]
        output_bytes: Option<u64>,
        /// Sidecar key (`{chatId}/{partId}.diff`) of the full diff JSON.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        diff_ref: Option<String>,
        /// Per-file diff stats (additive replacement for inline `diff`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        diff_stats: Option<Vec<ToolDiffStat>>,
        /// The SUBAGENT doc id this spawn chip indexes (additive; stamped by
        /// the engine like the sidecar refs — the fold is chat-agnostic).
        /// The chip IS the index: the client learns the doc/blob id from it,
        /// there is no listing endpoint.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        subagent_ref: Option<String>,
        /// Subagent lifecycle, DISTINCT from `resolved`: under the eager-done
        /// policy the spawn tool's own result lands while the subagent still
        /// runs. `running` → the ref is a live doc (watch it); `done`/
        /// `failed` → frozen (blob first, doc as fallback).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        subagent_status: Option<SubagentStatus>,
        /// One-line live tail of the subagent's latest output, folded from
        /// its tagged text deltas (capped; display-only).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        subagent_tail: Option<String>,
    },
    #[serde(rename_all = "camelCase")]
    Input {
        id: String,
        request_id: String,
        questions: Vec<UserInputQuestion>,
        #[serde(default)]
        resolved: bool,
        /// The user's answers once resolved (additive; empty while pending, on
        /// auto-declines and on rows written before answers were kept).
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        answers: Vec<UserInputAnswer>,
    },
    Error {
        id: String,
        message: String,
    },
    /// The seam in a forked chat's transcript: everything above was copied
    /// from `source_chat_id` when the fork was cut, everything below is this
    /// chat's own. Written once by the fork RPC; renders as a labeled
    /// divider. Old desktop builds' unknown-kind fallback yields an empty
    /// text part (invisible); iOS drops unknown kinds.
    #[serde(rename_all = "camelCase")]
    Fork {
        id: String,
        source_chat_id: String,
        /// The source's title as of the fork — the transcript reads it
        /// without a registry lookup, and a later rename or delete of the
        /// source does not rewrite history.
        source_title: String,
    },
    /// Where the chat moved between computers: everything above ran on the
    /// computer it came from, everything below runs on `destination`
    /// ("Moved to Cloud", or "Moved back to <device>" when `back`). Written
    /// once by the handoff; renders as a labeled divider. Old desktop
    /// builds' unknown-kind fallback yields an empty text part (invisible).
    Moved {
        id: String,
        destination: String,
        #[serde(default)]
        back: bool,
    },
}

impl MessagePart {
    /// The part an [`AgentEvent::McpApp`] adds.
    pub fn mcp_app(event: &AgentEvent) -> Option<Self> {
        let AgentEvent::McpApp {
            id,
            tool_id,
            title,
            server,
        } = event
        else {
            return None;
        };
        Some(Self::McpApp {
            id: id.clone(),
            tool_id: tool_id.clone(),
            title: title.clone(),
            server: server.clone(),
        })
    }

    pub fn id(&self) -> &str {
        match self {
            MessagePart::MessageSource { id, .. }
            | MessagePart::AgentContext { id, .. }
            | MessagePart::Text { id, .. }
            | MessagePart::Image { id, .. }
            | MessagePart::Visual { id, .. }
            | MessagePart::UiBlock { id, .. }
            | MessagePart::McpApp { id, .. }
            | MessagePart::Reasoning { id, .. }
            | MessagePart::Tool { id, .. }
            | MessagePart::Input { id, .. }
            | MessagePart::Error { id, .. }
            | MessagePart::Fork { id, .. }
            | MessagePart::Moved { id, .. } => id,
        }
    }

    pub fn byte_len(&self) -> usize {
        struct CountingWriter(usize);

        impl std::io::Write for CountingWriter {
            fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
                self.0 += buf.len();
                Ok(buf.len())
            }

            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }

        fn json_byte_len<T: Serialize + ?Sized>(value: &T) -> usize {
            let mut writer = CountingWriter(0);
            serde_json::to_writer(&mut writer, value).map_or(0, |()| writer.0)
        }

        match self {
            MessagePart::MessageSource { source, .. } => json_byte_len(source),
            MessagePart::AgentContext {
                agent,
                previous_agent,
                ..
            } => json_byte_len(&(agent, previous_agent)),
            MessagePart::Text { text, .. } | MessagePart::Reasoning { text, .. } => text.len(),
            MessagePart::Tool {
                call,
                output,
                diff,
                diff_stats,
                ..
            } => {
                json_byte_len(call)
                    + output.as_ref().map_or(0, String::len)
                    + diff.as_ref().map_or(0, json_byte_len)
                    + diff_stats.as_ref().map_or(0, json_byte_len)
            }
            MessagePart::Input {
                questions, answers, ..
            } => json_byte_len(questions) + json_byte_len(answers),
            MessagePart::Image {
                id,
                path,
                name,
                mime_type,
            } => id.len() + path.len() + name.len() + mime_type.len(),
            MessagePart::Visual { id, path, title } => id.len() + path.len() + title.len(),
            MessagePart::UiBlock { id, spec } => id.len() + spec.len(),
            MessagePart::McpApp {
                id,
                tool_id,
                title,
                server,
            } => id.len() + tool_id.len() + title.len() + server.len(),
            MessagePart::Error { message, .. } => message.len(),
            MessagePart::Fork {
                source_chat_id,
                source_title,
                ..
            } => source_chat_id.len() + source_title.len(),
            MessagePart::Moved { destination, .. } => destination.len(),
        }
    }
}

/// Fold one agent event into a parts accumulator, in place.
///
/// In place because the fold runs once per streamed event: rebuilding the
/// accumulator each time made long turns O(n²) in allocations.
///
/// Semantics from zuse `foldEventIntoParts`:
/// - `SessionStarted` / `Steered` reset the accumulator (turn boundary — makes replay safe).
/// - `TextDelta` appends to the trailing text part, or starts a new one if the trail is not text
///   (a tool call in between breaks the text block).
/// - `ToolCall` appends, or refreshes in place when the id already exists (SDK retry idempotence).
/// - `ToolResult` marks the matching tool part resolved / errored in place.
/// - `InputRequested` appends an input part; `InputResolved` marks it resolved.
/// - `Error` and `Done{error}` become visible error parts.
pub fn fold_event_into_parts(out: &mut Vec<MessagePart>, event: &AgentEvent) {
    match event {
        AgentEvent::SessionStarted { .. }
        | AgentEvent::Steered { .. }
        | AgentEvent::SteerBoundary { .. } => {
            out.clear();
        }
        AgentEvent::TextDelta { text } => {
            if let Some(MessagePart::Text { text: tail, .. }) = out.last_mut() {
                tail.push_str(text);
            } else {
                let id = format!("t{}", out.len());
                out.push(MessagePart::Text {
                    id,
                    text: text.clone(),
                });
            }
        }
        AgentEvent::GeneratedImage {
            id,
            path,
            name,
            mime_type,
        } => {
            let image = MessagePart::Image {
                id: id.clone(),
                path: path.clone(),
                name: name.clone(),
                mime_type: mime_type.clone(),
            };
            if let Some(existing) = out.iter_mut().find(|p| p.id() == id) {
                *existing = image;
            } else {
                out.push(image);
            }
        }
        AgentEvent::Visual { id, path, title } => {
            let visual = MessagePart::Visual {
                id: id.clone(),
                path: path.clone(),
                title: title.clone(),
            };
            if let Some(existing) = out.iter_mut().find(|p| p.id() == id) {
                *existing = visual;
            } else {
                out.push(visual);
            }
        }
        AgentEvent::UiBlock { id, spec } => {
            let block = MessagePart::UiBlock {
                id: id.clone(),
                spec: spec.clone(),
            };
            if let Some(existing) = out.iter_mut().find(|p| p.id() == id) {
                *existing = block;
            } else {
                out.push(block);
            }
        }
        AgentEvent::McpApp { id, tool_id, .. } => {
            // A view belongs to its call. Other calls and text may already
            // follow it, so it goes in between rather than at the end.
            if let Some(view) = MessagePart::mcp_app(event)
                && let Some(call) = out
                    .iter()
                    .position(|p| matches!(p, MessagePart::Tool { id, .. } if id == tool_id))
                && !out.iter().any(|p| p.id() == id)
            {
                out.insert(call + 1, view);
            }
        }
        AgentEvent::ReasoningDelta { text } => {
            // Empty deltas are liveness heartbeats (redacted thinking) — the
            // engine drops them before the fold, but stay tolerant here too.
            if text.is_empty() {
                return;
            }
            if let Some(MessagePart::Reasoning { text: tail, .. }) = out.last_mut() {
                tail.push_str(text);
            } else {
                let id = format!("r{}", out.len());
                out.push(MessagePart::Reasoning {
                    id,
                    text: text.clone(),
                });
            }
        }
        AgentEvent::ToolCall { id, call } => {
            if let Some(existing) = out.iter_mut().find_map(|p| match p {
                MessagePart::Tool {
                    id: pid, call: c, ..
                } if pid == id => Some(c),
                _ => None,
            }) {
                *existing = call.clone();
            } else {
                out.push(MessagePart::Tool {
                    id: id.clone(),
                    call: call.clone(),
                    is_error: false,
                    resolved: false,
                    output: None,
                    computer_label: None,
                    diff: None,
                    output_ref: None,
                    output_bytes: None,
                    diff_ref: None,
                    diff_stats: None,
                    subagent_ref: None,
                    subagent_status: None,
                    subagent_tail: None,
                });
            }
        }
        AgentEvent::ToolResult {
            id,
            is_error,
            output,
            diff,
        } => {
            for p in out.iter_mut() {
                if let MessagePart::Tool {
                    id: pid,
                    is_error: e,
                    resolved,
                    call,
                    output: out_slot,
                    computer_label,
                    diff: diff_slot,
                    output_bytes,
                    diff_stats,
                    ..
                } = p
                    && pid == id
                {
                    *e = *is_error;
                    *resolved = true;
                    // Full output stays outside compact transcript snapshots.
                    // The host may persist a local payload and add a durable ref
                    // after this pure fold; raw text never enters this record.
                    *computer_label = output
                        .as_deref()
                        .and_then(|output| computer_result_label(call, output));
                    if let Some(output) = output.as_deref() {
                        merge_child_chat_result(call, output);
                        if !*is_error {
                            merge_automation_result(call, output);
                        }
                    }
                    // The line a compaction draws shows this one sentence.
                    *out_slot = output.clone().filter(|_| crate::is_compaction(call));
                    *output_bytes = None;
                    *diff_slot = None;
                    *diff_stats = diff.as_ref().map(|d| vec![diff_stat(d)]);
                }
            }
        }
        AgentEvent::InputRequested {
            request_id,
            questions,
        } => {
            let id = format!("in-{request_id}");
            if !out.iter().any(|p| p.id() == id) {
                out.push(MessagePart::Input {
                    id,
                    request_id: request_id.clone(),
                    questions: questions.clone(),
                    resolved: false,
                    answers: Vec::new(),
                });
            }
        }
        AgentEvent::InputResolved {
            request_id,
            answers: given,
        } => {
            for p in out.iter_mut() {
                if let MessagePart::Input {
                    request_id: rid,
                    resolved,
                    answers,
                    ..
                } = p
                    && rid == request_id
                {
                    *resolved = true;
                    if !given.is_empty() {
                        *answers = given.clone();
                    }
                }
            }
        }
        AgentEvent::Error { message } => {
            let id = format!("e{}", out.len());
            out.push(MessagePart::Error {
                id,
                message: message.clone(),
            });
        }
        AgentEvent::Done { error, .. } => {
            // A driver that reported the failure as it happened and then
            // ends the turn with the same text (Codex after its retries run
            // out) shows it once.
            let repeated = matches!(
                (error, out.last()),
                (Some(message), Some(MessagePart::Error { message: last, .. })) if last == message
            );
            if let Some(message) = error.as_ref().filter(|_| !repeated) {
                let id = format!("e{}", out.len());
                out.push(MessagePart::Error {
                    id,
                    message: message.clone(),
                });
            }
        }
        // Subagent-attributed CONTENT belongs to the subagent's own doc (the
        // engine routes it there); the parent doc keeps only the spawn chip —
        // which these events refresh in place: LIFECYCLE ONLY. A live tail
        // was tried and rejected: rewriting the chip per delta batch grew
        // the parent doc's oplog for the whole subagent run and rendered as
        // distracting mid-stream fragments (user call, 2026-08-18). The
        // `subagent_tail` field stays in the schema for docs that carry it.
        AgentEvent::Subagent {
            parent_tool_use_id,
            event,
        } => {
            let status = match event.as_ref() {
                AgentEvent::Done { status, .. } => Some(match status {
                    zuse_protocol::DoneStatus::Errored => SubagentStatus::Failed,
                    _ => SubagentStatus::Done,
                }),
                // A new assignment reopens a settled chip. Providers may
                // announce it with user text or a confirmed turn boundary.
                AgentEvent::UserMessage { .. } | AgentEvent::Steered { .. } => {
                    Some(SubagentStatus::Running)
                }
                _ => None,
            };
            for p in out.iter_mut() {
                if let MessagePart::Tool {
                    id,
                    call,
                    subagent_status,
                    ..
                } = p
                    && id == parent_tool_use_id
                    // Genus gate: only a SPAWN call (or a background workflow
                    // run, which settles the same way) ever carries subagent
                    // lifecycle. A driver keying bug (claude's background
                    // shells settled through the subagent subtype,
                    // 2026-08-20) must not decorate an ordinary chip.
                    && (call.is_subagent_spawn() || call.is_workflow_run())
                {
                    match status {
                        Some(s) => *subagent_status = Some(s),
                        // Any tagged traffic proves the subagent is live;
                        // never regress a terminal state.
                        None if !matches!(
                            subagent_status,
                            Some(SubagentStatus::Done) | Some(SubagentStatus::Failed)
                        ) =>
                        {
                            *subagent_status = Some(SubagentStatus::Running);
                        }
                        None => {}
                    }
                }
            }
        }
        // A workflow run's refreshed snapshot replaces its own chip's call in
        // place — never a new part: a refresh for a chip this fold doesn't
        // hold belongs to an earlier segment (the engine writes it there).
        AgentEvent::WorkflowProgress { tool_use_id, call } => {
            for p in out.iter_mut() {
                if let MessagePart::Tool {
                    id,
                    call: c,
                    subagent_status,
                    ..
                } = p
                    && id == tool_use_id
                    && c.is_workflow_run()
                    && call.is_workflow_run()
                {
                    *c = call.clone();
                    // Reporting progress proves the run is live (its launch
                    // ack already resolved the call); a settled run stays so.
                    subagent_status.get_or_insert(SubagentStatus::Running);
                }
            }
        }
        // AvailableCommands and McpServers feed engine caches, not the
        // transcript. UserMessage becomes its own doc ENTRY (the engine's
        // subagent sink writes it), never a part of the assistant message.
        // A Notice is live working-row status on the session row only.
        AgentEvent::GeneratedImageData { .. }
        | AgentEvent::McpToolReply { .. }
        | AgentEvent::Notice { .. }
        | AgentEvent::PromptSuggestion { .. }
        | AgentEvent::AssistantMessageCompleted { .. }
        | AgentEvent::Usage { .. }
        | AgentEvent::RequestUsage { .. }
        | AgentEvent::ThreadGoal { .. }
        | AgentEvent::ContextUsage { .. }
        | AgentEvent::PromptCache { .. }
        | AgentEvent::AvailableCommands { .. }
        | AgentEvent::McpServers { .. }
        | AgentEvent::UsageLimit { .. }
        | AgentEvent::DeliveryAcknowledged { .. }
        | AgentEvent::UserMessage { .. } => {}
    }
}

/// Stamp sidecar keys onto resolved tool parts that have sidecar content.
///
/// Separate from the fold because the fold is chat-agnostic and pure; the
/// caller (who knows the chat id) runs this right after each fold step, before
/// the parts hit the doc. Idempotent. Key shape `{chatId}/{partId}` (+
/// `.diff`) matches the edge's `/blob/{chatId}/{partId}` route.
pub fn apply_sidecar_refs(chat_id: &str, parts: &mut [MessagePart]) {
    for part in parts.iter_mut() {
        if let MessagePart::Tool {
            id,
            resolved: true,
            output_ref,
            output_bytes,
            diff_ref,
            diff_stats,
            ..
        } = part
        {
            if output_ref.is_none() && output_bytes.is_some() {
                *output_ref = Some(format!("{chat_id}/{id}"));
            }
            if diff_ref.is_none() && diff_stats.is_some() {
                *diff_ref = Some(format!("{chat_id}/{id}.diff"));
            }
        }
    }
}

/// What a [`AgentEvent::ToolResult`] owes the sidecar: the full output text
/// and/or the full diff (as JSON), keyed by part id. `None` when the event
/// carries nothing worth uploading.
#[derive(Debug, Clone, PartialEq)]
pub struct SidecarPayload {
    pub part_id: String,
    pub output: Option<String>,
    pub diff: Option<ToolDiff>,
}

pub fn sidecar_payload(event: &AgentEvent) -> Option<SidecarPayload> {
    let AgentEvent::ToolResult {
        id, output, diff, ..
    } = event
    else {
        return None;
    };
    let output = output.clone().filter(|o| !o.trim().is_empty());
    if output.is_none() && diff.is_none() {
        return None;
    }
    Some(SidecarPayload {
        part_id: id.clone(),
        output,
        diff: diff.clone(),
    })
}

/// Render-only privacy policy — strip heavy/sensitive tool inputs before a call enters the doc.
///
/// Keeps: command / path / pattern / url / query / todo items / server+tool names,
/// and a subagent spawn's model/type (see [`spawn_badge`] — a couple of short
/// identifiers the chip names the child by), a computer command's target, and
/// the fixed action name for Intern progress.
/// Drops: WriteFile content, EditFile old/new strings, WebFetch prompt, and
/// Mcp/Unknown input beyond the short identifiers above.
/// Full inputs remain only in the host's local run journal. Idempotent.
pub fn sanitize_tool_call(call: &ToolCall) -> ToolCall {
    match call {
        ToolCall::WriteFile { path, .. } => ToolCall::WriteFile {
            path: path.clone(),
            content: None,
        },
        ToolCall::EditFile { path, .. } => ToolCall::EditFile {
            path: path.clone(),
            old_string: None,
            new_string: None,
        },
        ToolCall::WebFetch { url, .. } => ToolCall::WebFetch {
            url: url.clone(),
            prompt: None,
        },
        ToolCall::Mcp { server, tool, .. } => ToolCall::Mcp {
            server: server.clone(),
            tool: tool.clone(),
            input: intern_badge(call)
                .or_else(|| automation_badge(call))
                .or_else(|| computer_badge(call))
                .or_else(|| child_chat_badge(call))
                .or_else(|| spawn_badge(call)),
        },
        ToolCall::Unknown { name, .. } if call.is_workflow_run() => ToolCall::Unknown {
            name: name.clone(),
            input: workflow_badge(call),
        },
        ToolCall::Unknown { name, .. } => ToolCall::Unknown {
            name: name.clone(),
            input: automation_badge(call)
                .or_else(|| computer_badge(call))
                .or_else(|| child_chat_badge(call))
                .or_else(|| spawn_badge(call)),
        },
        other => other.clone(),
    }
}

// Keep only known display categories, and the id of the thread a delegation
// started, which its line opens. Never forward issue content, file paths,
// worker prompts, or arbitrary model-provided labels.
fn intern_badge(call: &ToolCall) -> Option<serde_json::Value> {
    let ToolCall::Mcp {
        server,
        tool,
        input: Some(input),
    } = call
    else {
        return None;
    };
    if server != "zuse" || current_tool(tool) != "intern_command" {
        return None;
    }
    let action = input.get("action")?;
    let decoded;
    let action = if let Some(raw) = action.as_str() {
        decoded = serde_json::from_str::<serde_json::Value>(raw).ok()?;
        &decoded
    } else {
        action
    };
    let kind = action.get("type")?.as_str()?;
    let thread = action["worker"]["chatId"].as_str().filter(|id| {
        let plain = |c: u8| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_');
        (1..=128).contains(&id.len()) && id.bytes().all(plain)
    });
    match kind {
        "delegate" if thread.is_some() => {
            Some(serde_json::json!({"action":{"type":kind,"worker":{"chatId":thread}}}))
        }
        "createIssue" | "editIssue" | "commentIssue" | "linkIssueThread" | "delegate"
        | "messageWorker" | "writeFile" => Some(serde_json::json!({"action":{"type":kind}})),
        _ => None,
    }
}

/// A Zuse tool's current name: transcripts saved before Zappers were renamed
/// Interns, and agents on older engines, name Intern tools `zapper_*`.
fn current_tool(tool: &str) -> &str {
    zuse_protocol::interns::legacy::current_tool(tool).unwrap_or(tool)
}

/// Whether `call` is an Intern's `intern_automation` tool, under any
/// harness's naming and either name.
fn is_automation_call(call: &ToolCall) -> bool {
    match call {
        ToolCall::Mcp { server, tool, .. } => {
            server == "zuse"
                && tool.rsplit("__").next().map(current_tool) == Some("intern_automation")
        }
        ToolCall::Unknown { name, .. } => ["mcp__zuse__", "zuse_"]
            .iter()
            .any(|prefix| name.strip_prefix(prefix).map(current_tool) == Some("intern_automation")),
        _ => false,
    }
}

fn automation_input(call: &ToolCall) -> Option<&serde_json::Value> {
    match call {
        ToolCall::Mcp { input, .. } | ToolCall::Unknown { input, .. } => input.as_ref(),
        _ => None,
    }
}

/// A short display string: trimmed, bounded, no control characters.
fn display_field(value: &serde_json::Value, max_len: usize) -> Option<serde_json::Value> {
    let text = value.as_str()?.trim();
    (!text.is_empty() && text.len() <= max_len && !text.chars().any(char::is_control))
        .then(|| serde_json::Value::from(text))
}

/// Keep only what the transcript's "Created automation" row shows from a
/// `intern_automation` save: the action and the saved automation's id, name,
/// revision and whether it is on. The prompt, triggers and description never
/// stay in the transcript. Idempotent.
fn automation_badge(call: &ToolCall) -> Option<serde_json::Value> {
    if !is_automation_call(call) {
        return None;
    }
    let input = automation_input(call)?;
    if input.get("action")?.as_str()? != "save" {
        return None;
    }
    let mut kept = serde_json::Map::new();
    kept.insert("action".into(), "save".into());
    if let Some(saved) = input.get("saved") {
        let mut clean = serde_json::Map::new();
        for (key, max_len) in [("id", 256), ("name", 256)] {
            if let Some(value) = saved.get(key).and_then(|v| display_field(v, max_len)) {
                clean.insert(key.into(), value);
            }
        }
        for key in ["enabled", "needsApproval"] {
            if let Some(flag) = saved.get(key).and_then(serde_json::Value::as_bool) {
                clean.insert(key.into(), flag.into());
            }
        }
        if let Some(revision) = saved.get("revision").and_then(serde_json::Value::as_u64) {
            clean.insert("revision".into(), revision.into());
        }
        if clean.contains_key("id") && clean.contains_key("name") {
            kept.insert("saved".into(), clean.into());
        }
    }
    Some(kept.into())
}

/// Stamp the automation a successful `intern_automation` save returned onto
/// the call's badge (see [`automation_badge`]).
fn merge_automation_result(call: &mut ToolCall, output: &str) {
    if automation_badge(call).is_none() {
        return;
    }
    let Some(result) = decode_mcp_json_output(output) else {
        return;
    };
    let saved = serde_json::json!({
        "id": result["id"],
        "name": result["config"]["name"],
        "enabled": result["config"]["enabled"],
        "needsApproval": result["needsApproval"].as_bool().unwrap_or(false),
        "revision": result["revision"],
    });
    let next = automation_badge(&ToolCall::Mcp {
        server: "zuse".into(),
        tool: "intern_automation".into(),
        input: Some(serde_json::json!({"action": "save", "saved": saved})),
    });
    if let (Some(next), ToolCall::Mcp { input, .. } | ToolCall::Unknown { input, .. }) =
        (next.filter(|n| n.get("saved").is_some()), call)
    {
        *input = Some(next);
    }
}

/// An automation an Intern saved with its `intern_automation` tool, as the
/// transcript shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedAutomation {
    pub id: String,
    pub name: String,
    /// On when saved. What an Intern creates is on unless its cloud server
    /// can't run automations yet.
    pub enabled: bool,
    pub revision: Option<u64>,
}

/// The automation a resolved `intern_automation` save created or changed;
/// `None` for any other call, a failed save, or a save without its result.
pub fn saved_automation(call: &ToolCall) -> Option<SavedAutomation> {
    if !is_automation_call(call) {
        return None;
    }
    let saved = automation_input(call)?.get("saved")?;
    Some(SavedAutomation {
        id: saved.get("id")?.as_str()?.to_owned(),
        name: saved.get("name")?.as_str()?.to_owned(),
        enabled: saved.get("enabled").and_then(serde_json::Value::as_bool) == Some(true),
        revision: saved.get("revision").and_then(serde_json::Value::as_u64),
    })
}

/// Decode a JSON payload from a tool result, unwrapping optional markdown
/// code fences and MCP `content[0].text` / `[0].text` envelopes.
fn decode_mcp_json_output(output: &str) -> Option<serde_json::Value> {
    let output = output.trim();
    let output = if let Some(fenced) = output.strip_prefix("```") {
        fenced.split_once('\n')?.1.strip_suffix("```")?.trim()
    } else {
        output
    };
    let envelope: serde_json::Value = serde_json::from_str(output).ok()?;
    let decoded = envelope["content"][0]["text"]
        .as_str()
        .or_else(|| envelope[0]["text"].as_str())
        .and_then(|text| serde_json::from_str(text).ok());
    Some(decoded.unwrap_or(envelope))
}

/// Read a bounded display label from a bridge result, including MCP-wrapped
/// results. Do not retain the command or its output in the transcript part.
pub fn computer_result_label(call: &ToolCall, output: &str) -> Option<String> {
    let name = match call {
        ToolCall::Mcp { tool, .. } => tool,
        ToolCall::Unknown { name, .. } => name,
        _ => return None,
    };
    if !matches!(
        name.rsplit("__").next()?,
        "run_on_computer" | "run_computer_task"
    ) {
        return None;
    }
    let result = decode_mcp_json_output(output)?;
    result["requestId"].as_str()?;
    let label = |field: &str| {
        let value = result[field].as_str()?.trim();
        (!value.is_empty() && value.len() <= 256 && !value.chars().any(char::is_control))
            .then_some(value)
    };
    Some(format!("{}'s {}", label("owner")?, label("computer")?))
}

fn zuse_create_chat_kind(call: &ToolCall) -> Option<(&'static str, Option<&serde_json::Value>)> {
    match call {
        ToolCall::Mcp {
            server,
            tool,
            input,
        } if server == "zuse" => match tool.rsplit("__").next()? {
            "create_chat" => Some(("create_chat", input.as_ref())),
            "create_chats" => Some(("create_chats", input.as_ref())),
            _ => None,
        },
        ToolCall::Unknown { name, input } => match name.as_str() {
            "mcp__zuse__create_chat" | "zuse_create_chat" => Some(("create_chat", input.as_ref())),
            "mcp__zuse__create_chats" | "zuse_create_chats" => {
                Some(("create_chats", input.as_ref()))
            }
            _ => None,
        },
        _ => None,
    }
}

fn sanitize_child_chat_entry(
    value: &serde_json::Value,
) -> serde_json::Map<String, serde_json::Value> {
    let mut kept = serde_json::Map::new();
    for (key, max_len) in [
        ("chatId", 256usize),
        ("title", 256),
        ("harness", 64),
        ("model", 128),
    ] {
        if let Some(raw) = value.get(key).and_then(serde_json::Value::as_str) {
            let trimmed = raw.trim();
            if !trimmed.is_empty()
                && trimmed.len() <= max_len
                && !trimmed.chars().any(char::is_control)
            {
                kept.insert(key.to_owned(), serde_json::Value::from(trimmed));
            }
        }
    }
    if let Some(kind) = value
        .get("kind")
        .and_then(serde_json::Value::as_str)
        .filter(|kind| matches!(*kind, "side" | "chat"))
    {
        kept.insert("kind".to_owned(), serde_json::Value::from(kind));
    }
    if value.get("isError").and_then(serde_json::Value::as_bool) == Some(true) {
        kept.insert("isError".to_owned(), serde_json::Value::Bool(true));
    }
    kept
}

/// Keep only the short display identifiers (`chatId`, `title`, `harness`,
/// `model`, `kind`, `isError`) for Zuse MCP `create_chat` / `create_chats`
/// calls so the transcript can render them as subagent chips without retaining
/// prompts or workspace paths. Idempotent.
fn child_chat_badge(call: &ToolCall) -> Option<serde_json::Value> {
    let (kind, input) = zuse_create_chat_kind(call)?;
    let input = input?;
    match kind {
        "create_chat" => {
            let kept = sanitize_child_chat_entry(input);
            (!kept.is_empty()).then(|| serde_json::Value::Object(kept))
        }
        "create_chats" => {
            let requests = input.get("requests")?.as_array()?;
            if requests.is_empty() {
                return None;
            }
            let sanitized: Vec<serde_json::Value> = requests
                .iter()
                .take(32)
                .map(|entry| serde_json::Value::Object(sanitize_child_chat_entry(entry)))
                .collect();
            Some(serde_json::json!({ "requests": sanitized }))
        }
        _ => None,
    }
}

/// Stamp the created child chat id(s) and display metadata from a Zuse MCP
/// `create_chat` / `create_chats` result onto the tool call's sanitized badge.
fn merge_child_chat_result(call: &mut ToolCall, output: &str) {
    let Some((kind, existing_input)) = zuse_create_chat_kind(call) else {
        return;
    };
    let existing_input = existing_input.cloned();
    let Some(result) = decode_mcp_json_output(output) else {
        return;
    };
    let next = match kind {
        "create_chat" => {
            let mut merged = existing_input
                .as_ref()
                .map(sanitize_child_chat_entry)
                .unwrap_or_default();
            for (k, v) in sanitize_child_chat_entry(&result) {
                merged.insert(k, v);
            }
            (!merged.is_empty()).then(|| serde_json::Value::Object(merged))
        }
        "create_chats" => {
            let Some(results) = result.get("results").and_then(serde_json::Value::as_array) else {
                return;
            };
            if results.is_empty() {
                return;
            }
            let existing_requests = existing_input
                .as_ref()
                .and_then(|v| v.get("requests"))
                .and_then(serde_json::Value::as_array);
            let merged: Vec<serde_json::Value> = results
                .iter()
                .take(32)
                .enumerate()
                .map(|(ix, item)| {
                    let index = item
                        .get("index")
                        .and_then(serde_json::Value::as_u64)
                        .map(|n| n as usize)
                        .unwrap_or(ix);
                    let mut entry = existing_requests
                        .and_then(|reqs| reqs.get(index))
                        .map(sanitize_child_chat_entry)
                        .unwrap_or_default();
                    if let Some(res) = item.get("result") {
                        for (k, v) in sanitize_child_chat_entry(res) {
                            entry.insert(k, v);
                        }
                    }
                    if item.get("isError").and_then(serde_json::Value::as_bool) == Some(true) {
                        entry.insert("isError".to_owned(), serde_json::Value::Bool(true));
                    }
                    serde_json::Value::Object(entry)
                })
                .collect();
            Some(serde_json::json!({ "requests": merged }))
        }
        _ => None,
    };
    if let Some(next) = next {
        match call {
            ToolCall::Mcp { input, .. } | ToolCall::Unknown { input, .. } => *input = Some(next),
            _ => {}
        }
    }
}

/// Keep only the computer selector for transcript labels, never the command
/// body or other arguments. Reject oversized selectors instead of changing
/// which computer their text identifies.
fn computer_badge(call: &ToolCall) -> Option<serde_json::Value> {
    let (name, input) = match call {
        ToolCall::Mcp { tool, input, .. } => (tool.as_str(), input.as_ref()?),
        ToolCall::Unknown { name, input } => (name.as_str(), input.as_ref()?),
        _ => return None,
    };
    if !matches!(
        name.rsplit("__").next()?,
        "run_on_computer" | "run_computer_task"
    ) {
        return None;
    }
    let kept: serde_json::Map<String, serde_json::Value> = ["device_id", "computer"]
        .into_iter()
        .filter_map(|key| {
            let value = input.get(key)?.as_str()?.trim();
            (!value.is_empty() && value.len() <= 256)
                .then(|| (key.to_owned(), serde_json::Value::from(value)))
        })
        .collect();
    (!kept.is_empty()).then(|| serde_json::Value::Object(kept))
}

/// Char cap for each preview a workflow snapshot carries into the doc. The
/// harness already sends short previews; this bounds a run of many agents
/// (the snapshot is rewritten in place on every change).
pub const WORKFLOW_PREVIEW_MAX: usize = 240;

/// What a workflow run keeps in the doc: its name and latest phase/agent
/// snapshot (previews capped). The script itself — the bulk of the launch
/// input — stays in the host's run journal like every other tool input.
/// Idempotent: the kept keys survive a second pass unchanged.
fn workflow_badge(call: &ToolCall) -> Option<serde_json::Value> {
    let mut progress = call.workflow_progress();
    if let Some(progress) = progress.as_mut() {
        for agent in &mut progress.agents {
            for preview in [
                &mut agent.prompt_preview,
                &mut agent.result_preview,
                &mut agent.error,
            ] {
                if let Some(text) = preview.as_mut()
                    && text.chars().count() > WORKFLOW_PREVIEW_MAX
                {
                    let mut capped: String = text.chars().take(WORKFLOW_PREVIEW_MAX).collect();
                    capped.push('…');
                    *text = capped;
                }
            }
        }
    }
    // A script FILE is named by a short path: keep it so the board can say
    // where the run's source lives. An inline script body never enters.
    let script_path = match call {
        ToolCall::Unknown {
            input: Some(input), ..
        } => input
            .get("scriptPath")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|path| !path.is_empty() && path.len() <= 1024)
            .map(|path| serde_json::json!({ "scriptPath": path })),
        _ => None,
    };
    match ToolCall::workflow_run(
        script_path.as_ref(),
        call.workflow_name(),
        progress.as_ref(),
    ) {
        ToolCall::Unknown { input, .. } => input,
        _ => None,
    }
}

/// The only slice of a tool input allowed into the doc: a subagent spawn's
/// [`SUBAGENT_INPUT_KEEP`] keys, so the chip can say WHICH model the child
/// runs on (`Agent · haiku`) without the reader opening the subagent tab.
///
/// Everything else — the prompt above all — stays in the host's run journal,
/// so this stays a whitelist of short identifiers rather than a size cap.
/// `None` for anything that is not a spawn, and for a spawn that named
/// neither, which keeps it idempotent: re-sanitizing a sanitized call is a
/// fixpoint (the kept keys are themselves kept).
fn spawn_badge(call: &ToolCall) -> Option<serde_json::Value> {
    if !call.is_subagent_spawn() {
        return None;
    }
    let input = match call {
        ToolCall::Unknown { input, .. } | ToolCall::Mcp { input, .. } => input.as_ref()?,
        _ => return None,
    };
    let kept: serde_json::Map<String, serde_json::Value> = SUBAGENT_INPUT_KEEP
        .iter()
        .filter_map(|key| {
            let value = input.get(key)?.as_str()?.trim();
            (!value.is_empty()).then(|| ((*key).to_owned(), serde_json::Value::from(value)))
        })
        .collect();
    (!kept.is_empty()).then(|| serde_json::Value::Object(kept))
}

/// Deterministic continuation id: `"{root}#c{n}"`.
pub fn continuation_id(root: &str, index: usize) -> String {
    format!("{root}#c{index}")
}

/// Split an oversized parts list into chunks each under `MSG_INLINE_MAX` bytes.
///
/// Splitting happens at part boundaries; an oversized text part is itself chunked at char
/// boundaries. Returns one Vec per resulting entry — the first keeps the root id, the rest are
/// continuations (`continuation_id(root, i)`), matching `splitMessageEntry` in zuse.
pub fn split_parts(parts: &[MessagePart]) -> Vec<Vec<MessagePart>> {
    let mut chunks: Vec<Vec<MessagePart>> = vec![Vec::new()];
    let mut current_bytes = 0usize;

    let push_part = |chunks: &mut Vec<Vec<MessagePart>>, current: &mut usize, part: MessagePart| {
        let len = part.byte_len();
        if *current > 0 && *current + len > MSG_INLINE_MAX {
            chunks.push(Vec::new());
            *current = 0;
        }
        *current += len;
        chunks.last_mut().unwrap().push(part);
    };

    for part in parts {
        // Both text-bodied kinds chunk the same way; extended thinking can
        // exceed the cap just as easily as a long reply.
        let (id, text, reasoning) = match part {
            MessagePart::Text { id, text } if text.len() > MSG_INLINE_MAX => (id, text, false),
            MessagePart::Reasoning { id, text } if text.len() > MSG_INLINE_MAX => (id, text, true),
            other => {
                push_part(&mut chunks, &mut current_bytes, other.clone());
                continue;
            }
        };
        // Chunk oversized text at char boundaries.
        let mut start = 0usize;
        let mut piece = 0usize;
        while start < text.len() {
            let mut end = (start + MSG_INLINE_MAX).min(text.len());
            while end < text.len() && !text.is_char_boundary(end) {
                end -= 1;
            }
            // Guard: ensure forward progress on pathological boundaries.
            if end <= start {
                end = text.len();
            }
            let sub_id = if piece == 0 {
                id.clone()
            } else {
                format!("{id}~{piece}")
            };
            let body = text[start..end].to_string();
            let sub = if reasoning {
                MessagePart::Reasoning {
                    id: sub_id,
                    text: body,
                }
            } else {
                MessagePart::Text {
                    id: sub_id,
                    text: body,
                }
            };
            push_part(&mut chunks, &mut current_bytes, sub);
            start = end;
            piece += 1;
        }
    }
    chunks
}

/// Render-time inverse of splitting: concatenate continuation entries' parts in list order.
pub fn join_continuations(entries: Vec<Vec<MessagePart>>) -> Vec<MessagePart> {
    entries.into_iter().flatten().collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn delivery_receipt_preserves_in_progress_content() {
        let mut parts = vec![];
        super::fold_event_into_parts(
            &mut parts,
            &zuse_protocol::AgentEvent::TextDelta {
                text: "In progress".into(),
            },
        );
        super::fold_event_into_parts(
            &mut parts,
            &zuse_protocol::AgentEvent::DeliveryAcknowledged {
                message_id: "saved-delivery".into(),
            },
        );
        assert!(
            matches!(&parts[..], [super::MessagePart::Text { text, .. }] if text == "In progress")
        );
    }
    use super::*;

    /// A newer runtime's history: a part kind and a tool kind this build
    /// doesn't know read as nothing and a named chip, never a failed load.
    #[test]
    fn parts_from_a_newer_peer_read_instead_of_failing_the_history() {
        let parts: Vec<MessagePart> = serde_json::from_value(serde_json::json!([
            {"kind":"text","id":"a","text":"Done"},
            {"kind":"hologram","id":"b","scene":{"x":1}},
            {"kind":"tool","id":"c","call":{"kind":"teleport","to":"mars"},"resolved":true}
        ]))
        .unwrap();
        assert_eq!(
            parts[0],
            MessagePart::Text {
                id: "a".into(),
                text: "Done".into()
            }
        );
        assert_eq!(
            parts[1],
            MessagePart::Text {
                id: "b".into(),
                text: String::new()
            }
        );
        assert!(matches!(
            &parts[2],
            MessagePart::Tool { call: ToolCall::Unknown { name, .. }, .. } if name == "teleport"
        ));
        // Known parts still write the same JSON.
        assert_eq!(
            serde_json::to_value(&parts[0]).unwrap(),
            serde_json::json!({"kind":"text","id":"a","text":"Done"})
        );
    }

    fn text_delta(s: &str) -> AgentEvent {
        AgentEvent::TextDelta { text: s.into() }
    }

    #[test]
    fn text_deltas_merge_until_broken_by_tool() {
        let mut parts = Vec::new();
        fold_event_into_parts(&mut parts, &text_delta("Hello "));
        fold_event_into_parts(&mut parts, &text_delta("world"));
        assert_eq!(parts.len(), 1);
        fold_event_into_parts(
            &mut parts,
            &AgentEvent::ToolCall {
                id: "tool-1".into(),
                call: ToolCall::Exec {
                    command: "ls".into(),
                },
            },
        );
        fold_event_into_parts(&mut parts, &text_delta("after"));
        assert_eq!(parts.len(), 3);
        match &parts[2] {
            MessagePart::Text { text, .. } => assert_eq!(text, "after"),
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn a_tools_view_stays_with_its_call() {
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
            server: "board".into(),
        };
        let mut parts = Vec::new();
        // The agent has moved on by the time the page is read.
        for event in [call("t1"), call("t2"), text_delta("Done."), view("t1")] {
            fold_event_into_parts(&mut parts, &event);
        }
        // Twice, or for a call that isn't here: nothing to add.
        fold_event_into_parts(&mut parts, &view("t1"));
        fold_event_into_parts(&mut parts, &view("t9"));
        let ids: Vec<_> = parts.iter().map(MessagePart::id).collect();
        assert_eq!(ids[..3], ["t1", "t1:view", "t2"]);
        assert_eq!(ids.len(), 4);
        // Text goes on where it was.
        fold_event_into_parts(&mut parts, &text_delta(" Bye."));
        assert!(matches!(&parts[3], MessagePart::Text { text, .. } if text == "Done. Bye."));
    }

    #[test]
    fn sanitize_strips_heavy_inputs_and_is_idempotent() {
        let call = ToolCall::WriteFile {
            path: "/x".into(),
            content: Some("secret".into()),
        };
        let clean = sanitize_tool_call(&call);
        assert_eq!(
            clean,
            ToolCall::WriteFile {
                path: "/x".into(),
                content: None
            }
        );
        assert_eq!(sanitize_tool_call(&clean), clean);
    }

    #[test]
    fn intern_badge_only_keeps_known_actions() {
        let call = |action| ToolCall::Mcp {
            server: "zuse".into(),
            tool: "intern_command".into(),
            input: Some(serde_json::json!({"action":action,"commandId":"private"})),
        };
        let action = serde_json::json!({"type":"delegate","prompt":"private"});
        for value in [
            action.clone(),
            serde_json::Value::String(action.to_string()),
        ] {
            let clean = sanitize_tool_call(&call(value));
            assert_eq!(sanitize_tool_call(&clean), clean);
            assert!(
                matches!(clean, ToolCall::Mcp { input:Some(v), .. } if v == serde_json::json!({"action":{"type":"delegate"}}))
            );
        }
        // The thread it started, and nothing else of it.
        let started = |id: &str| {
            let clean = sanitize_tool_call(&call(serde_json::json!({"type":"delegate",
                "issueId":"private","worker":{"chatId":id,"objective":"private"}})));
            assert_eq!(sanitize_tool_call(&clean), clean);
            match clean {
                ToolCall::Mcp { input, .. } => input.unwrap(),
                _ => panic!("another call"),
            }
        };
        assert_eq!(
            started("zapper-worker-7"),
            serde_json::json!({"action":{"type":"delegate","worker":{"chatId":"zapper-worker-7"}}})
        );
        assert_eq!(
            started("words, not an id"),
            serde_json::json!({"action":{"type":"delegate"}})
        );
        assert!(matches!(
            sanitize_tool_call(&call(serde_json::json!({"type":"private"}))),
            ToolCall::Mcp { input: None, .. }
        ));
    }

    /// Agents on older engines, and transcripts saved before the rename,
    /// name the Intern tools `zapper_*`.
    #[test]
    fn intern_tools_keep_their_badges_under_pre_rename_names() {
        let command = ToolCall::Mcp {
            server: "zuse".into(),
            tool: "zapper_command".into(),
            input: Some(serde_json::json!({"action":{"type":"delegate"},"commandId":"private"})),
        };
        assert!(
            matches!(sanitize_tool_call(&command), ToolCall::Mcp { input: Some(v), .. } if v == serde_json::json!({"action":{"type":"delegate"}}))
        );
        for name in ["mcp__zuse__zapper_automation", "zuse_zapper_automation"] {
            assert!(is_automation_call(&ToolCall::Unknown {
                name: name.into(),
                input: None,
            }));
        }
    }

    #[test]
    fn computer_label_allowlist_does_not_keep_unrelated_or_unbounded_input() {
        for (tool, input) in [
            (
                "other_tool",
                serde_json::json!({"computer":"private","device_id":"mac"}),
            ),
            (
                "run_on_computer",
                serde_json::json!({"computer":"x".repeat(257),"device_id":" "}),
            ),
            (
                "run_on_computer",
                serde_json::json!({"computer":true,"device_id":42,"command":"private"}),
            ),
        ] {
            let call = ToolCall::Mcp {
                server: "zuse".into(),
                tool: tool.into(),
                input: Some(input),
            };
            assert!(matches!(
                sanitize_tool_call(&call),
                ToolCall::Mcp { input: None, .. }
            ));
        }
    }

    #[test]
    fn a_saved_automation_keeps_its_name_and_state_and_never_its_prompt() {
        let save = |id: &str| AgentEvent::ToolCall {
            id: id.into(),
            call: ToolCall::Mcp {
                server: "zuse".into(),
                tool: "intern_automation".into(),
                input: Some(serde_json::json!({
                    "internId": "z1",
                    "action": "save",
                    "automation": {
                        "name": "Hourly SEO check",
                        "prompt": "secret prompt",
                        "triggers": [{"_tag":"schedule","cron":"0 * * * *"}]
                    }
                })),
            },
        };
        let automation = serde_json::json!({
            "id": "auto-1", "revision": 1, "createdAt": 1, "updatedAt": 1,
            "nextRunAt": null, "needsApproval": true,
            "config": {"name": "Hourly SEO check", "enabled": false, "prompt": "secret prompt"}
        });
        // As an MCP server returns it.
        let output = serde_json::json!({"content":[{"type":"text","text":automation.to_string()}]})
            .to_string();
        let mut parts = Vec::new();
        fold_event_into_parts(&mut parts, &save("t1"));
        fold_event_into_parts(
            &mut parts,
            &AgentEvent::ToolResult {
                id: "t1".into(),
                is_error: false,
                output: Some(output.clone()),
                diff: None,
            },
        );
        let MessagePart::Tool { call, .. } = &parts[0] else {
            panic!("tool part");
        };
        let clean = sanitize_tool_call(call);
        assert_eq!(sanitize_tool_call(&clean), clean);
        assert!(!serde_json::to_string(&clean).unwrap().contains("secret"));
        assert_eq!(
            saved_automation(&clean),
            Some(SavedAutomation {
                id: "auto-1".into(),
                name: "Hourly SEO check".into(),
                enabled: false,
                revision: Some(1),
            })
        );
        // Under the Claude name too.
        let ToolCall::Mcp { input, .. } = &clean else {
            panic!("mcp call");
        };
        let claude = ToolCall::Unknown {
            name: "mcp__zuse__intern_automation".into(),
            input: input.clone(),
        };
        assert_eq!(
            saved_automation(&claude).map(|a| a.id),
            Some("auto-1".into())
        );

        // Before its result, or when the save failed, there is nothing to show.
        let mut failed = Vec::new();
        fold_event_into_parts(&mut failed, &save("t2"));
        let MessagePart::Tool { call, .. } = &failed[0] else {
            panic!("tool part");
        };
        assert_eq!(saved_automation(&sanitize_tool_call(call)), None);
        fold_event_into_parts(
            &mut failed,
            &AgentEvent::ToolResult {
                id: "t2".into(),
                is_error: true,
                output: Some(output),
                diff: None,
            },
        );
        let MessagePart::Tool { call, .. } = &failed[0] else {
            panic!("tool part");
        };
        assert_eq!(saved_automation(call), None);
        // Other actions keep no badge.
        let list = ToolCall::Mcp {
            server: "zuse".into(),
            tool: "intern_automation".into(),
            input: Some(serde_json::json!({"internId":"z1","action":"list"})),
        };
        assert!(matches!(
            sanitize_tool_call(&list),
            ToolCall::Mcp { input: None, .. }
        ));
    }

    #[test]
    fn child_chat_badge_keeps_display_fields_and_merges_result() {
        let call = ToolCall::Mcp {
            server: "zuse".into(),
            tool: "create_chat".into(),
            input: Some(serde_json::json!({
                "title": "Council 1",
                "harness": "codex",
                "model": "gpt-5.3",
                "prompt": "secret prompt",
                "cwd": "/private/path"
            })),
        };
        let clean = sanitize_tool_call(&call);
        assert_eq!(sanitize_tool_call(&clean), clean);
        assert!(matches!(
            &clean,
            ToolCall::Mcp { input: Some(v), .. }
                if v == &serde_json::json!({
                    "title": "Council 1",
                    "harness": "codex",
                    "model": "gpt-5.3"
                })
        ));

        let mut parts = Vec::new();
        fold_event_into_parts(
            &mut parts,
            &AgentEvent::ToolCall {
                id: "t1".into(),
                call: ToolCall::Mcp {
                    server: "zuse".into(),
                    tool: "create_chats".into(),
                    input: Some(serde_json::json!({
                        "requests": [
                            { "title": "Council 1", "harness": "codex", "model": "gpt-5.3", "prompt": "secret" },
                            { "title": "Council 2", "harness": "claude", "model": "claude-sonnet-4-6", "prompt": "secret" }
                        ]
                    })),
                },
            },
        );
        let result_payload = serde_json::json!({
            "results": [
                { "index": 0, "isError": false, "result": { "chatId": "c-1", "kind": "side", "title": "Council 1", "harness": "codex", "model": "gpt-5.3" } },
                { "index": 1, "isError": true, "error": "boom" }
            ]
        });
        let wrapped = serde_json::json!({
            "content": [{ "type": "text", "text": result_payload.to_string() }]
        });
        fold_event_into_parts(
            &mut parts,
            &AgentEvent::ToolResult {
                id: "t1".into(),
                is_error: false,
                output: Some(wrapped.to_string()),
                diff: None,
            },
        );
        let MessagePart::Tool { call, .. } = &parts[0] else {
            panic!("expected tool part");
        };
        let sanitized = sanitize_tool_call(call);
        assert_eq!(sanitize_tool_call(&sanitized), sanitized);
        assert!(matches!(
            sanitized,
            ToolCall::Mcp { input: Some(v), .. }
                if v == serde_json::json!({
                    "requests": [
                        { "chatId": "c-1", "kind": "side", "title": "Council 1", "harness": "codex", "model": "gpt-5.3" },
                        { "title": "Council 2", "harness": "claude", "model": "claude-sonnet-4-6", "isError": true }
                    ]
                })
        ));
    }

    #[test]
    fn split_and_join_round_trip() {
        let big = "x".repeat(MSG_INLINE_MAX * 2 + 100);
        let parts = vec![
            MessagePart::Text {
                id: "t0".into(),
                text: big.clone(),
            },
            MessagePart::Tool {
                id: "tool-1".into(),
                call: ToolCall::Exec {
                    command: "ls".into(),
                },
                is_error: false,
                resolved: true,
                output: None,
                diff: None,
                output_ref: None,
                output_bytes: None,
                computer_label: None,
                diff_ref: None,
                diff_stats: None,
                subagent_ref: None,
                subagent_status: None,
                subagent_tail: None,
            },
        ];
        let chunks = split_parts(&parts);
        assert!(
            chunks.len() >= 3,
            "expected >=3 chunks, got {}",
            chunks.len()
        );
        for chunk in &chunks {
            let bytes: usize = chunk.iter().map(|p| p.byte_len()).sum();
            assert!(bytes <= MSG_INLINE_MAX, "chunk over cap: {bytes}");
        }
        let joined = join_continuations(chunks);
        let text: String = joined
            .iter()
            .filter_map(|p| match p {
                MessagePart::Text { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(text, big);
        assert!(matches!(joined.last().unwrap(), MessagePart::Tool { .. }));
    }

    // ── A1 strip (docs/chat2-sync.md) ───────────────────────────────────────

    #[test]
    fn sidecar_refs_stamp_once_and_only_where_content_exists() {
        let mut parts = Vec::new();
        fold_event_into_parts(
            &mut parts,
            &AgentEvent::ToolCall {
                id: "t1".into(),
                call: ToolCall::Exec {
                    command: "ls".into(),
                },
            },
        );
        // Unresolved: no refs yet.
        apply_sidecar_refs("chat-9", &mut parts);
        assert!(matches!(
            &parts[0],
            MessagePart::Tool {
                output_ref: None,
                diff_ref: None,
                ..
            }
        ));
        fold_event_into_parts(
            &mut parts,
            &AgentEvent::ToolResult {
                id: "t1".into(),
                is_error: false,
                output: Some("hello".into()),
                diff: Some(ToolDiff {
                    path: "/w/a".into(),
                    old_text: None,
                    new_text: "x\n".into(),
                }),
            },
        );
        apply_sidecar_refs("chat-9", &mut parts);
        apply_sidecar_refs("chat-9", &mut parts); // idempotent
        match &parts[0] {
            MessagePart::Tool {
                output_ref,
                diff_ref,
                ..
            } => {
                // One-liner fold: outputs never reach the doc, so there is
                // no output content to key even after resolution; diff
                // STATS exist, so the diff ref still stamps.
                assert_eq!(output_ref.as_deref(), None);
                assert_eq!(diff_ref.as_deref(), Some("chat-9/t1.diff"));
            }
            other => panic!("unexpected {other:?}"),
        }
    }
}
