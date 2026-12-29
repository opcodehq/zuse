//! Flatten session-doc entries into agent-readable messages.
//!
//! The doc keeps every assistant message as a list of parts (text, thinking,
//! tool chips, input requests, errors) and splits long turns into
//! continuation entries. An agent reading another chat wants prose plus a
//! one-line record of what each tool did — never the raw part map.

use serde::Serialize;
use serde_json::{Value, json};
use zuse_doc::{MessagePart, MessageRole, MessageStatus, SessionMessageEntry};
use zuse_protocol::ToolCall;

#[derive(Debug, Clone, Copy)]
pub struct RenderOptions {
    /// Include model thinking (`reasoning` parts). Off by default: it is
    /// long and rarely what a coordinating agent needs.
    pub include_reasoning: bool,
    /// Include the one-line tool ledger.
    pub include_tools: bool,
}

impl Default for RenderOptions {
    fn default() -> Self {
        Self {
            include_reasoning: false,
            include_tools: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct RenderedMessage {
    pub id: String,
    pub role: MessageRole,
    /// Epoch millis, plus the same instant as RFC 3339 for readability.
    pub created_at: i64,
    pub created_at_iso: String,
    pub device_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<MessageStatus>,
    /// Prose parts joined with blank lines.
    pub text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<String>,
    /// One line per tool call, in order.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tools: Vec<String>,
    /// An unanswered question the agent is blocked on.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pending_input: Option<Value>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub errors: Vec<String>,
}

/// Render entries in order, folding continuation entries into the message
/// they continue.
pub fn render_entries(
    entries: &[SessionMessageEntry],
    options: RenderOptions,
) -> Vec<RenderedMessage> {
    let mut rendered: Vec<RenderedMessage> = Vec::with_capacity(entries.len());
    for entry in entries {
        let mut message = render_one(entry, options);
        if let Some(parent_id) = &entry.continuation_of
            && let Some(parent) = rendered.iter_mut().find(|m| &m.id == parent_id)
        {
            fold_into(parent, message);
            continue;
        }
        // A continuation whose parent is not in the window stands alone;
        // keep its own id so a later `continuation_of` can still find it.
        message.id = entry.id.clone();
        rendered.push(message);
    }
    rendered
}

fn fold_into(parent: &mut RenderedMessage, child: RenderedMessage) {
    if !child.text.is_empty() {
        if !parent.text.is_empty() {
            parent.text.push_str("\n\n");
        }
        parent.text.push_str(&child.text);
    }
    match (&mut parent.reasoning, child.reasoning) {
        (Some(existing), Some(more)) => {
            existing.push_str("\n\n");
            existing.push_str(&more);
        }
        (slot @ None, Some(more)) => *slot = Some(more),
        _ => {}
    }
    parent.tools.extend(child.tools);
    parent.errors.extend(child.errors);
    if child.pending_input.is_some() {
        parent.pending_input = child.pending_input;
    }
    // The continuation carries the live status of the turn.
    if child.status.is_some() {
        parent.status = child.status;
    }
}

fn render_one(entry: &SessionMessageEntry, options: RenderOptions) -> RenderedMessage {
    let mut text_parts: Vec<&str> = Vec::new();
    let mut reasoning_parts: Vec<&str> = Vec::new();
    let mut tools = Vec::new();
    let mut pending_input = None;
    let mut errors = Vec::new();
    for part in &entry.parts {
        match part {
            MessagePart::Text { text, .. } => {
                if !text.trim().is_empty() {
                    text_parts.push(text.as_str());
                }
            }
            MessagePart::Image { name, .. } => tools.push(format!("image: {name}")),
            MessagePart::Visual { title, .. } => tools.push(format!("visual: {title}")),
            MessagePart::UiBlock { spec, .. } => tools.push(format!("ui block:\n{spec}")),
            // The tool call before it says what ran.
            MessagePart::McpApp { .. } => {}
            MessagePart::Reasoning { text, .. } => {
                if options.include_reasoning && !text.trim().is_empty() {
                    reasoning_parts.push(text.as_str());
                }
            }
            MessagePart::Tool {
                call,
                is_error,
                resolved,
                output,
                ..
            } => {
                if options.include_tools {
                    tools.push(tool_line(call, *is_error, *resolved, output.as_deref()));
                }
            }
            MessagePart::Input {
                request_id,
                questions,
                resolved,
                ..
            } => {
                if !*resolved {
                    pending_input = Some(json!({
                        "requestId": request_id,
                        "questions": questions,
                    }));
                }
            }
            MessagePart::Error { message, .. } => errors.push(message.clone()),
            // The fork seam is a transcript marker, not agent content: an
            // orchestrator reads the copied history as ordinary turns.
            MessagePart::Fork { .. }
            | MessagePart::Moved { .. }
            | MessagePart::AgentContext { .. }
            | MessagePart::MessageSource { .. } => {}
        }
    }
    RenderedMessage {
        id: entry.id.clone(),
        role: entry.role,
        created_at: entry.created_at,
        created_at_iso: iso(entry.created_at),
        device_id: entry.device_id.clone(),
        status: entry.status,
        text: text_parts.join("\n\n"),
        reasoning: (!reasoning_parts.is_empty()).then(|| reasoning_parts.join("\n\n")),
        tools,
        pending_input,
        errors,
    }
}

/// `kind: subject → first output line`, capped so a transcript window stays
/// small even when a tool printed a build log.
fn tool_line(call: &ToolCall, is_error: bool, resolved: bool, output: Option<&str>) -> String {
    let mut line = match call {
        ToolCall::Exec { command } => format!("exec: {}", clip(command, 160)),
        ToolCall::ReadFile { path } => format!("read: {path}"),
        ToolCall::WriteFile { path, .. } => format!("write: {path}"),
        ToolCall::EditFile { path, .. } => format!("edit: {path}"),
        ToolCall::ApplyPatch { path } => match path {
            Some(path) => format!("patch: {path}"),
            None => "patch".into(),
        },
        ToolCall::Search { pattern, path } => match path {
            Some(path) => format!("search: {pattern} in {path}"),
            None => format!("search: {pattern}"),
        },
        ToolCall::Glob { pattern } => format!("glob: {pattern}"),
        ToolCall::WebFetch { url, .. } => format!("fetch: {url}"),
        ToolCall::WebSearch { query } => format!("web search: {query}"),
        ToolCall::Todo { items } => {
            let done = items.iter().filter(|i| i.done).count();
            format!("todo: {done}/{} done", items.len())
        }
        ToolCall::Mcp { server, tool, .. } => format!("mcp: {server}/{tool}"),
        ToolCall::Unknown { name, .. } => name.clone(),
    };
    if let Some(output) = output.map(str::trim).filter(|o| !o.is_empty()) {
        let first = output.lines().next().unwrap_or_default();
        line.push_str(" → ");
        line.push_str(&clip(first, 200));
    }
    if is_error {
        line.push_str(" (error)");
    } else if !resolved {
        line.push_str(" (running)");
    }
    line
}

fn clip(text: &str, max: usize) -> String {
    let mut out: String = text.chars().take(max).collect();
    if text.chars().count() > max {
        out.push('…');
    }
    out
}

fn iso(millis: i64) -> String {
    chrono::DateTime::<chrono::Utc>::from_timestamp_millis(millis)
        .map(|t| t.to_rfc3339_opts(chrono::SecondsFormat::Secs, true))
        .unwrap_or_default()
}
