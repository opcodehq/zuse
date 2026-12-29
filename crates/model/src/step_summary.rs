//! What a finished tool call needs to name itself on a small screen. The rest of it stays with
//! the host until the reader opens the step (`ReadMessagePart`).
use crate::SessionMessageEntry;
use crate::parts::{MessagePart, SubagentStatus, diff_stat};
use zuse_protocol::ToolCall;

/// Commands and patterns show on one line; past this they are cut off there anyway.
const LABEL_CHARS: usize = 80;

/// The entry with its finished tool calls reduced to their names, subjects and line counts.
/// Depends only on the entry, so a resume hint taken from a summary still matches later.
pub fn summarize_steps(entry: &SessionMessageEntry) -> SessionMessageEntry {
    let mut entry = entry.clone();
    entry.parts.iter_mut().for_each(summarize);
    entry
}

/// A finished call. One still working (or whose agent is) keeps everything, and so do a plan,
/// which is read rather than looked up, a compaction, whose line shows its sizes, and the live
/// checklist, which is never finished.
fn is_finished_step(part: &MessagePart) -> bool {
    matches!(part, MessagePart::Tool { resolved: true, subagent_status, call, id, .. }
        if id != zuse_protocol::LIVE_PLAN_TOOL_ID
            && *subagent_status != Some(SubagentStatus::Running)
            && !crate::plan_review::is_plan_exit(call)
            && !crate::is_compaction(call))
}

fn summarize(part: &mut MessagePart) {
    if !is_finished_step(part) {
        return;
    }
    let MessagePart::Tool {
        call,
        output,
        diff,
        output_ref,
        output_bytes,
        diff_stats,
        ..
    } = part
    else {
        return;
    };
    *output = None;
    *output_ref = None;
    *output_bytes = None;
    if let Some(full) = diff.take()
        && diff_stats.is_none()
    {
        *diff_stats = Some(vec![diff_stat(&full)]);
    }
    match call {
        ToolCall::Exec { command } => shorten(command),
        ToolCall::WriteFile { content, .. } => *content = None,
        ToolCall::EditFile {
            old_string,
            new_string,
            ..
        } => {
            *old_string = None;
            *new_string = None;
        }
        ToolCall::Search { pattern, .. } | ToolCall::Glob { pattern } => shorten(pattern),
        ToolCall::WebFetch { prompt, .. } => *prompt = None,
        ToolCall::WebSearch { query } => shorten(query),
        // Its line only counts how many are done.
        ToolCall::Todo { items } => items.iter_mut().for_each(|item| item.text.clear()),
        ToolCall::Mcp { input, .. } | ToolCall::Unknown { input, .. } => *input = None,
        ToolCall::ReadFile { .. } | ToolCall::ApplyPatch { .. } => {}
    }
}

fn shorten(text: &mut String) {
    if let Some((end, _)) = text.char_indices().nth(LABEL_CHARS) {
        text.truncate(end);
        text.push('…');
    }
}
