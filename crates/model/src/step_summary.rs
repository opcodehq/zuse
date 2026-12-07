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
/// which is read rather than looked up, and the live checklist, which is never finished.
fn is_finished_step(part: &MessagePart) -> bool {
    matches!(part, MessagePart::Tool { resolved: true, subagent_status, call, id, .. }
        if id != zuse_protocol::LIVE_PLAN_TOOL_ID
            && *subagent_status != Some(SubagentStatus::Running)
            && !crate::plan_review::is_plan_exit(call))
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

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(parts: serde_json::Value) -> SessionMessageEntry {
        serde_json::from_value(serde_json::json!({
            "id": "reply", "role": "assistant", "parts": parts, "createdAt": 1, "deviceId": "host",
        }))
        .unwrap()
    }

    #[test]
    fn finished_steps_keep_only_what_names_them() {
        let command = format!("cat <<'E' {}", "本".repeat(4000));
        let full = entry(serde_json::json!([
            {"kind": "text", "id": "t", "text": "The answer"},
            {"kind": "reasoning", "id": "r", "text": "Thinking it over"},
            {"kind": "tool", "id": "run", "resolved": true, "isError": true,
             "call": {"kind": "exec", "command": command},
             "output": "error: long", "outputRef": "chat/run", "outputBytes": 9000},
            {"kind": "tool", "id": "edit", "resolved": true,
             "call": {"kind": "editFile", "path": "/a.rs", "old_string": "x", "new_string": "y"},
             "diff": {"path": "/a.rs", "oldText": "x\n", "newText": "y\nz\n"},
             "diffRef": "chat/edit.diff"},
            {"kind": "tool", "id": "mcp", "resolved": true,
             "call": {"kind": "mcp", "server": "s", "tool": "t", "input": {"body": "b".repeat(5000)}}},
            {"kind": "tool", "id": "live", "resolved": false,
             "call": {"kind": "exec", "command": "sleep 9 && echo every word"}, "output": "so far"},
        ]));
        let short = summarize_steps(&full);
        // The conversation and whatever is still running are untouched.
        assert_eq!(short.parts[0], full.parts[0]);
        assert_eq!(short.parts[1], full.parts[1]);
        assert_eq!(short.parts[5], full.parts[5]);
        let value = serde_json::to_value(&short).unwrap();
        let run = &value["parts"][2];
        assert_eq!(
            run["call"]["command"].as_str().unwrap().chars().count(),
            LABEL_CHARS + 1
        );
        assert_eq!(run["isError"], true);
        assert!(run.get("output").is_none() && run.get("outputRef").is_none());
        let edit = &value["parts"][3];
        assert_eq!(edit["diffStats"][0]["additions"], 2);
        assert_eq!(edit["diffRef"], "chat/edit.diff");
        assert!(edit.get("diff").is_none());
        assert!(value["parts"][4]["call"].get("input").is_none());
        assert!(serde_json::to_vec(&short).unwrap().len() < 2048);
        // Reading it back and summarizing again changes nothing, so a phone's hint keeps matching.
        assert_eq!(
            summarize_steps(&serde_json::from_value(value).unwrap()),
            short
        );
    }

    #[test]
    fn the_live_checklist_is_sent_whole() {
        let list = entry(serde_json::json!([{
            "kind": "tool", "id": zuse_protocol::LIVE_PLAN_TOOL_ID, "resolved": true,
            "call": {"kind": "todo", "items": [{"text": "Inspect", "done": true}]},
        }]));
        assert_eq!(summarize_steps(&list), list);
    }

    #[test]
    fn a_running_agent_keeps_its_details_until_it_ends() {
        let agent = |status: &str| {
            entry(serde_json::json!([{
                "kind": "tool", "id": "a", "resolved": true, "output": "Started",
                "call": {"kind": "unknown", "name": "Agent: look", "input": {"prompt": "p"}},
                "subagentRef": "doc", "subagentStatus": status,
            }]))
        };
        let running = agent("running");
        assert_eq!(summarize_steps(&running), running);
        let done = serde_json::to_value(summarize_steps(&agent("done"))).unwrap();
        assert_eq!(done["parts"][0]["subagentRef"], "doc");
        assert!(done["parts"][0].get("output").is_none());
    }
}
