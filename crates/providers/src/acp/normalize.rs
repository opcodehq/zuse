//! ACP `session/update` → [`AgentEvent`] mapping (protocol v1, the line the
//! claude/codex adapters and Grok Build speak today).
//!
//! Tolerant by construction, like the codex normalizer: decoded from raw
//! [`Value`]s, unknown `sessionUpdate` kinds and content types map to nothing,
//! and missing fields degrade to empty strings rather than errors. Wire shapes
//! verified against `agent-client-protocol-schema` 1.3.0 (`SessionUpdate` is
//! tagged `sessionUpdate`/snake_case; structs are camelCase; tool kinds and
//! statuses are snake_case).

use std::collections::{HashMap, HashSet};

use serde_json::Value;
use zuse_protocol::{AgentEvent, SlashCommand, TodoItem, TodoStatus, ToolCall, ToolDiff};

/// Byte cap applied to tool output text at the harness boundary. The doc-side
/// fold applies its own (smaller) cap before anything persists; this one only
/// bounds what crosses the event stream.
pub(crate) const OUTPUT_CAP: usize = 16 * 1024;

/// Byte cap for each side of an inline diff crossing the event stream.
pub(crate) const DIFF_TEXT_CAP: usize = 64 * 1024;

/// Byte cap for a command line shown on an Exec chip (keeps head, where program + target live).
const COMMAND_LINE_CAP: usize = 8 * 1024;

fn str_field(v: &Value, key: &str) -> String {
    v.get(key).and_then(Value::as_str).unwrap_or("").to_owned()
}

fn first_nonempty_str<'a>(v: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter().find_map(|key| {
        v.get(*key)
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
    })
}

/// Truncate on a char boundary, marking the cut so the UI can say "truncated".
pub(crate) fn cap_text(text: &str, cap: usize) -> String {
    if text.len() <= cap {
        return text.to_owned();
    }
    let mut end = cap;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let mut out = text[..end].to_owned();
    out.push_str("\n… [truncated]");
    out
}

/// Keep the head of a long shell command line (program and target live at the start).
fn cap_command_line(text: &str) -> String {
    if text.len() <= COMMAND_LINE_CAP {
        return text.to_owned();
    }
    let mut end = COMMAND_LINE_CAP;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let mut out = text[..end].to_owned();
    out.push_str("\n\n[Command truncated]");
    out
}

/// The text of a `ContentBlock` (`{type: "text", text}`); non-text blocks
/// (image, audio, resource, resource_link) render as nothing.
fn content_block_text(block: &Value) -> Option<&str> {
    (block.get("type").and_then(Value::as_str) == Some("text"))
        .then(|| block.get("text").and_then(Value::as_str))
        .flatten()
}

/// A `ContentChunk`'s streamed text (`{content: {type: "text", ...}}`).
pub(crate) fn chunk_text(update: &Value) -> Option<String> {
    let text = content_block_text(update.get("content")?)?;
    (!text.is_empty()).then(|| text.to_owned())
}

/// Joined text of a tool call's `content` array, capped; `None` when empty.
fn tool_output(update: &Value) -> Option<String> {
    let parts: Vec<&str> = update
        .get("content")?
        .as_array()?
        .iter()
        .filter(|c| c.get("type").and_then(Value::as_str) == Some("content"))
        .filter_map(|c| content_block_text(c.get("content")?))
        .filter(|t| !t.is_empty())
        .collect();
    if parts.is_empty() {
        return None;
    }
    Some(cap_text(&parts.join("\n"), OUTPUT_CAP))
}

/// Fallback text extracted from Antigravity/ACP `rawOutput` when `content` has no text.
fn raw_output_text(update: &Value) -> Option<String> {
    let raw = update.get("rawOutput")?;
    if let Some(s) = raw.as_str() {
        let trimmed = s.trim();
        // Antigravity emits the literal placeholder `"Tool execution"` on completed edits.
        if trimmed.is_empty() || trimmed == "Tool execution" {
            return None;
        }
        return Some(cap_text(trimmed, OUTPUT_CAP));
    }
    let obj = raw.as_object()?;
    if let Some(combined) = first_nonempty_str(
        raw,
        &[
            "combinedOutput",
            "combined_output",
            "aggregatedOutput",
            "output",
        ],
    ) {
        return Some(cap_text(combined, OUTPUT_CAP));
    }
    let stdout = obj
        .get("stdout")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty());
    let stderr = obj
        .get("stderr")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty());
    match (stdout, stderr) {
        (Some(out), Some(err)) => Some(cap_text(&format!("{out}\n{err}"), OUTPUT_CAP)),
        (Some(out), None) => Some(cap_text(out, OUTPUT_CAP)),
        (None, Some(err)) => Some(cap_text(err, OUTPUT_CAP)),
        (None, None) => None,
    }
}

/// Antigravity `run_command` reports `status: "completed"` even on non-zero exit codes.
fn raw_output_nonzero_exit(update: &Value) -> bool {
    let Some(raw) = update.get("rawOutput").and_then(Value::as_object) else {
        return false;
    };
    raw.get("exitCode")
        .or_else(|| raw.get("exit_code"))
        .and_then(Value::as_i64)
        .is_some_and(|code| code != 0)
}

/// First `{type: "diff"}` entry of a tool call's `content` array.
fn tool_diff(update: &Value) -> Option<ToolDiff> {
    let diff = update
        .get("content")?
        .as_array()?
        .iter()
        .find(|c| c.get("type").and_then(Value::as_str) == Some("diff"))?;
    let path = str_field(diff, "path");
    if path.is_empty() {
        return None;
    }
    Some(ToolDiff {
        path,
        old_text: diff
            .get("oldText")
            .and_then(Value::as_str)
            .map(|t| cap_text(t, DIFF_TEXT_CAP)),
        new_text: cap_text(
            diff.get("newText").and_then(Value::as_str).unwrap_or(""),
            DIFF_TEXT_CAP,
        ),
    })
}

/// Synthesize a [`ToolDiff`] from Antigravity native edit `rawInput` payloads
/// (`replace_file_content`, `multi_replace_file_content`, `write_to_file`) when
/// the ACP frame omits `{type: "diff"}` content.
fn raw_input_diff(update: &Value) -> Option<ToolDiff> {
    let raw = update.get("rawInput").filter(|v| v.is_object())?;
    let path = first_nonempty_str(
        raw,
        &[
            "TargetFile",
            "target_file",
            "path",
            "file_path",
            "filePath",
            "AbsolutePath",
            "absolute_path",
        ],
    )
    .map(str::to_owned)
    .or_else(|| first_location(update))?;

    if let Some(chunks) = raw
        .get("ReplacementChunks")
        .or_else(|| raw.get("replacement_chunks"))
        .and_then(Value::as_array)
        && !chunks.is_empty()
    {
        let mut old_parts = Vec::with_capacity(chunks.len());
        let mut new_parts = Vec::with_capacity(chunks.len());
        for chunk in chunks {
            let target = chunk
                .get("TargetContent")
                .or_else(|| chunk.get("target_content"))
                .and_then(Value::as_str)?;
            let replacement = chunk
                .get("ReplacementContent")
                .or_else(|| chunk.get("replacement_content"))
                .and_then(Value::as_str)?;
            old_parts.push(target);
            new_parts.push(replacement);
        }
        return Some(ToolDiff {
            path,
            old_text: Some(cap_text(&old_parts.join("\n"), DIFF_TEXT_CAP)),
            new_text: cap_text(&new_parts.join("\n"), DIFF_TEXT_CAP),
        });
    }

    if let (Some(target), Some(replacement)) = (
        raw.get("TargetContent")
            .or_else(|| raw.get("target_content"))
            .and_then(Value::as_str),
        raw.get("ReplacementContent")
            .or_else(|| raw.get("replacement_content"))
            .and_then(Value::as_str),
    ) {
        return Some(ToolDiff {
            path,
            old_text: Some(cap_text(target, DIFF_TEXT_CAP)),
            new_text: cap_text(replacement, DIFF_TEXT_CAP),
        });
    }

    if let Some(code) = raw
        .get("CodeContent")
        .or_else(|| raw.get("code_content"))
        .and_then(Value::as_str)
    {
        return Some(ToolDiff {
            path,
            old_text: None,
            new_text: cap_text(code, DIFF_TEXT_CAP),
        });
    }

    None
}

fn extract_tool_diff(update: &Value) -> Option<ToolDiff> {
    tool_diff(update).or_else(|| raw_input_diff(update))
}

/// The grok-native tool name stamped on a tool call's `_meta` (`x.ai/tool`,
/// present on every grok tool_call — verified live, 1.0.4).
pub(crate) fn xai_tool_name(update: &Value) -> Option<&str> {
    update.get("_meta")?.get("x.ai/tool")?.get("name")?.as_str()
}

/// First location path (`locations: [{path, line?}]`), for read/edit calls.
fn first_location(update: &Value) -> Option<String> {
    let path = update.get("locations")?.as_array()?.first()?.get("path")?;
    path.as_str().filter(|p| !p.is_empty()).map(str::to_owned)
}

/// Cursor (and similar ACP agents) put a human summary in `title` — generic
/// labels ("Read File", "grep") before args arrive, or a markdown-wrapped
/// command (`` `ls -la` `` with inner backticks escaped as `\``). Those are
/// display strings, not typed arguments; using them as path/pattern/command
/// dumps the label (and its escapes) into the transcript chip.
fn is_placeholder_title(title: &str) -> bool {
    matches!(
        title.trim(),
        "grep"
            | "Find"
            | "Terminal"
            | "Read File"
            | "Edit File"
            | "Delete File"
            | "Web Search"
            | "Web Fetch"
            | "Codebase Search"
            | "Read TODOs"
            | "Update TODOs"
            | "Read Lints"
            | "Task: Subagent task"
            | "Subagent task"
            | "List MCP Resources"
            | "Fetch MCP Resource"
    )
}

/// Unwrap a single markdown code span used as an ACP exec title.
fn unwrap_command_title(title: &str) -> Option<String> {
    let inner = title.trim().strip_prefix('`')?.strip_suffix('`')?;
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' && chars.peek() == Some(&'`') {
            chars.next();
            out.push('`');
        } else {
            out.push(c);
        }
    }
    let out = out.trim();
    if out.is_empty() || is_placeholder_title(out) {
        None
    } else {
        Some(out.to_owned())
    }
}

fn arg_from_title(title: &str) -> Option<String> {
    let t = title.trim();
    if t.is_empty() || is_placeholder_title(t) {
        None
    } else {
        Some(t.to_owned())
    }
}

/// Whether an Antigravity tool frame represents an external MCP tool call
/// (whose name could collide with built-in names like `swarm` or `invoke_subagent`).
pub(crate) fn is_antigravity_mcp_tool(update: &Value) -> bool {
    update
        .get("_meta")
        .and_then(|m| m.get("is_mcp_tool_call"))
        .and_then(Value::as_bool)
        == Some(true)
}

/// Extract the native Antigravity tool name from `name`, `_meta.antigravity.swarm.tool`,
/// or a `"Run <tool>"` / `"Running <tool>"` title.
pub(crate) fn antigravity_tool_name(update: &Value) -> Option<&str> {
    if let Some(name) = update
        .get("name")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    {
        return Some(name);
    }
    if let Some(tool) = update
        .get("_meta")
        .and_then(|m| m.get("antigravity"))
        .and_then(|a| a.get("swarm"))
        .and_then(|s| s.get("tool"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    {
        return Some(tool);
    }
    let title = update.get("title").and_then(Value::as_str)?.trim();
    let stripped = title
        .strip_prefix("Running ")
        .or_else(|| title.strip_prefix("Run "))?;
    let candidate = stripped.strip_suffix('?').unwrap_or(stripped).trim();
    if !candidate.is_empty()
        && candidate
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
    {
        Some(candidate)
    } else {
        None
    }
}

fn raw_u64(raw: Option<&Value>, keys: &[&str]) -> Option<u64> {
    let raw = raw?;
    keys.iter()
        .find_map(|key| raw.get(*key).and_then(Value::as_u64))
        .filter(|n| *n > 0)
}

/// Append `:start-end` or `:start` when `rawInput` explicitly requests a line
/// slice so chunked reads of one file stay visually distinct (`mod.rs:1-200`,
/// `mod.rs:201-400`) while remaining clickable via `workspace_links::split_line_suffix`.
fn format_read_path(path: String, raw: Option<&Value>) -> String {
    if path.is_empty() {
        return path;
    }
    // Avoid double-appending if the path already ends with a line suffix.
    if let Some((_, tail)) = path.rsplit_once(':')
        && !tail.is_empty()
        && tail.bytes().all(|b| b.is_ascii_digit() || b == b'-')
        && tail.bytes().any(|b| b.is_ascii_digit())
    {
        return path;
    }
    let start = raw_u64(raw, &["StartLine", "start_line", "startLine", "line"]);
    let end = raw_u64(raw, &["EndLine", "end_line", "endLine"]);
    let limit = raw_u64(raw, &["limit", "Limit"]);
    match (start, end, limit) {
        (Some(s), Some(e), _) if e >= s => format!("{path}:{s}-{e}"),
        (Some(s), _, Some(l)) => format!("{path}:{s}-{}", s.saturating_add(l).saturating_sub(1)),
        (Some(s), _, _) => format!("{path}:{s}"),
        (None, Some(e), _) => format!("{path}:1-{e}"),
        _ => path,
    }
}

fn non_inherit_model(raw: &Value) -> Option<&str> {
    first_nonempty_str(raw, &["model", "Model", "modelId", "model_id"])
        .map(str::trim)
        .filter(|m| !m.is_empty() && !m.eq_ignore_ascii_case("inherit"))
}

fn first_line_trimmed(text: &str) -> Option<&str> {
    text.lines().map(str::trim).find(|l| !l.is_empty())
}

/// Build a normalized `ToolCall::Unknown { name: "Agent: ...", input }` for an
/// Antigravity `invoke_subagent` / `start_subagent` / `swarm(add)` launch.
/// Lowercases `Model` → `model` in `input` so [`ToolCall::subagent_model`]
/// surfaces the child model badge automatically.
pub(crate) fn antigravity_subagent_spawn_call(
    tool_name: &str,
    raw: Option<&Value>,
    raw_output: Option<&Value>,
) -> Option<ToolCall> {
    match tool_name {
        "invoke_subagent" | "start_subagent" => {
            let mut input_obj = raw.and_then(Value::as_object).cloned().unwrap_or_default();
            if let Some(subs) = raw
                .and_then(|r| r.get("Subagents").or_else(|| r.get("subagents")))
                .and_then(Value::as_array)
                && !subs.is_empty()
            {
                let labels: Vec<String> = subs
                    .iter()
                    .filter_map(|entry| {
                        first_nonempty_str(
                            entry,
                            &["Role", "role", "TypeName", "typeName", "type_name"],
                        )
                        .map(|s| s.trim().to_owned())
                        .filter(|s| !s.is_empty())
                    })
                    .collect();
                let name = match labels.as_slice() {
                    [] => "Agent".into(),
                    [one] => format!("Agent: {one}"),
                    [a, b] => format!("Agent: {a}, {b}"),
                    [a, b, c] => format!("Agent: {a}, {b}, {c}"),
                    [a, b, rest @ ..] => format!("Agent: {a}, {b} (+{} more)", rest.len()),
                };
                // If every child in the batch uses the same concrete model,
                // attach it so the chip displays the model badge.
                let mut concrete_models: Vec<&str> =
                    subs.iter().filter_map(non_inherit_model).collect();
                concrete_models.sort_unstable();
                concrete_models.dedup();
                if concrete_models.len() == 1 {
                    input_obj.insert("model".into(), Value::String(concrete_models[0].to_owned()));
                }
                if subs.len() == 1
                    && let Some(kind) =
                        first_nonempty_str(&subs[0], &["TypeName", "typeName", "type_name"])
                {
                    input_obj
                        .entry("subagent_type".to_owned())
                        .or_insert_with(|| Value::String(kind.to_owned()));
                }
                return Some(ToolCall::Unknown {
                    name,
                    input: Some(Value::Object(input_obj)),
                });
            }

            let label = raw
                .and_then(|r| {
                    first_nonempty_str(
                        r,
                        &[
                            "Role",
                            "role",
                            "toolSummary",
                            "TypeName",
                            "typeName",
                            "type_name",
                        ],
                    )
                    .or_else(|| {
                        first_nonempty_str(r, &["Prompt", "prompt"]).and_then(first_line_trimmed)
                    })
                })
                .map(|s| s.trim());
            let name = match label {
                Some(l) if !l.is_empty() => format!("Agent: {l}"),
                _ => "Agent".into(),
            };
            if let Some(raw) = raw {
                if let Some(model) = non_inherit_model(raw) {
                    input_obj.insert("model".into(), Value::String(model.to_owned()));
                }
                if let Some(kind) = first_nonempty_str(raw, &["TypeName", "typeName", "type_name"])
                {
                    input_obj
                        .entry("subagent_type".to_owned())
                        .or_insert_with(|| Value::String(kind.to_owned()));
                }
            }
            Some(ToolCall::Unknown {
                name,
                input: (!input_obj.is_empty()).then_some(Value::Object(input_obj)),
            })
        }
        "swarm" => {
            let is_add = raw
                .and_then(|r| r.get("action").and_then(Value::as_str))
                .is_some_and(|a| a.eq_ignore_ascii_case("add"))
                || raw_output
                    .and_then(|o| o.get("conversation_id").and_then(Value::as_str))
                    .is_some_and(|id| !id.is_empty());
            if !is_add {
                return None;
            }
            let mut input_obj = raw.and_then(Value::as_object).cloned().unwrap_or_default();
            let label = raw
                .and_then(|r| {
                    first_nonempty_str(r, &["name", "role", "Role"])
                        .or_else(|| first_nonempty_str(r, &["brief"]).and_then(first_line_trimmed))
                })
                .map(str::trim);
            let name = match label {
                Some(l) if !l.is_empty() => format!("Agent: {l}"),
                _ => "Agent: Swarm worker".into(),
            };
            let model = raw
                .and_then(non_inherit_model)
                .or_else(|| raw_output.and_then(non_inherit_model));
            if let Some(model) = model {
                input_obj.insert("model".into(), Value::String(model.to_owned()));
            }
            input_obj
                .entry("subagent_type".to_owned())
                .or_insert_with(|| Value::String("swarm".into()));
            Some(ToolCall::Unknown {
                name,
                input: Some(Value::Object(input_obj)),
            })
        }
        _ => None,
    }
}

/// Extract todo items from Antigravity's `update_steps` payload (`steps: [{title, status}]`).
fn antigravity_update_steps_items(update: &Value) -> Option<Vec<TodoItem>> {
    let steps = update
        .get("rawInput")
        .and_then(|r| r.get("steps"))
        .or_else(|| update.get("args").and_then(|a| a.get("steps")))
        .and_then(Value::as_array)?;
    let items = steps
        .iter()
        .filter_map(|step| {
            let title = first_nonempty_str(step, &["title", "content", "step"])?;
            let status_raw = step
                .get("status")
                .and_then(Value::as_str)
                .unwrap_or("pending");
            let status = match status_raw.to_ascii_lowercase().as_str() {
                "done" | "completed" => TodoStatus::Completed,
                "in_progress" | "inprogress" | "running" => TodoStatus::InProgress,
                _ => TodoStatus::Pending,
            };
            Some(TodoItem::new(title.to_owned(), status))
        })
        .collect();
    Some(items)
}

/// Human-friendly display title for Antigravity native tools that stay `ToolCall::Unknown`.
fn antigravity_clean_unknown_name(tool_name: &str, raw: Option<&Value>, title: &str) -> String {
    let raw_str = |key: &str| -> Option<&str> {
        raw.and_then(|r| r.get(key))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
    };
    match tool_name {
        "post_message" => match raw_str("channel") {
            Some(ch) => format!("Post to #{}", ch.trim_start_matches('#')),
            None => "Post to swarm".into(),
        },
        "read_board" => match raw_str("channel") {
            Some(ch) => format!("Read #{}", ch.trim_start_matches('#')),
            None => "Read swarm board".into(),
        },
        "swarm_wait" => match raw_str("channel") {
            Some(ch) => format!("Wait on #{}", ch.trim_start_matches('#')),
            None => "Wait for swarm".into(),
        },
        "swarm" => {
            if let Some(summary) = raw_str("toolSummary") {
                return summary.to_owned();
            }
            match raw_str("action") {
                Some(action) => format!("Swarm: {action}"),
                None => "Swarm".into(),
            }
        }
        _ => {
            if let Some(summary) = raw_str("toolSummary").or_else(|| raw_str("toolAction")) {
                return summary.to_owned();
            }
            if !title.is_empty() && title != "other" {
                title.to_owned()
            } else {
                tool_name.to_owned()
            }
        }
    }
}

/// Map a native Antigravity tool name + `rawInput`/`args` object to a typed
/// [`ToolCall`]. Shared by both the ACP wire normalizer and the Antigravity
/// subagent `transcript.jsonl` tailer so child transcripts render with the
/// exact same native chips as the lead agent.
pub(crate) fn typed_call_from_name_and_args(
    tool_name: &str,
    raw: Option<&Value>,
    raw_output: Option<&Value>,
    locations_path: Option<String>,
    title: &str,
) -> Option<ToolCall> {
    let raw_str = |key: &str| -> Option<String> {
        raw.and_then(|r| r.get(key))
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    };
    if let Some(spawn) = antigravity_subagent_spawn_call(tool_name, raw, raw_output) {
        return Some(spawn);
    }
    match tool_name {
        "call_mcp_tool" => {
            let server = raw_str("ServerName").or_else(|| raw_str("serverName"))?;
            let tool = raw_str("ToolName").or_else(|| raw_str("toolName"))?;
            let input = raw
                .and_then(|r| r.get("Arguments").or_else(|| r.get("arguments")))
                .cloned();
            Some(ToolCall::Mcp {
                server,
                tool,
                input,
            })
        }
        "read_file" | "view_file" | "client_view_file" | "view_file_outline" | "view_code_item" => {
            let path = raw_str("Path")
                .or_else(|| raw_str("AbsolutePath"))
                .or_else(|| raw_str("File"))
                .or_else(|| raw_str("path"))
                .or_else(|| raw_str("file_path"))
                .or_else(|| raw_str("filePath"))
                .or_else(|| raw_str("TargetFile"))
                .or_else(|| raw_str("target_file"))
                .or(locations_path)
                .or_else(|| arg_from_title(title))
                .unwrap_or_default();
            Some(ToolCall::ReadFile {
                path: format_read_path(path, raw),
            })
        }
        "list_dir" => {
            let dir = raw_str("DirectoryPath")
                .or_else(|| raw_str("Path"))
                .or_else(|| raw_str("path"))
                .or(locations_path)
                .unwrap_or_default();
            Some(ToolCall::Glob { pattern: dir })
        }
        "find_by_name" => {
            let pat = raw_str("Pattern").or_else(|| raw_str("pattern"));
            let dir = raw_str("SearchDirectory").or_else(|| raw_str("DirectoryPath"));
            let pattern = match (pat, dir) {
                (Some(p), Some(d)) if !p.contains('/') && !d.is_empty() => format!("{d}/{p}"),
                (Some(p), _) => p,
                (None, Some(d)) => d,
                (None, None) => arg_from_title(title).unwrap_or_default(),
            };
            Some(ToolCall::Glob { pattern })
        }
        "grep_search" => Some(ToolCall::Search {
            pattern: raw_str("Query")
                .or_else(|| raw_str("query"))
                .or_else(|| raw_str("Pattern"))
                .or_else(|| raw_str("pattern"))
                .or_else(|| arg_from_title(title))
                .unwrap_or_default(),
            path: raw_str("SearchPath")
                .or_else(|| raw_str("search_path"))
                .or_else(|| raw_str("DirectoryPath"))
                .or_else(|| raw_str("path")),
        }),
        "search_web" => Some(ToolCall::WebSearch {
            query: raw_str("query")
                .or_else(|| raw_str("Query"))
                .or_else(|| arg_from_title(title))
                .unwrap_or_default(),
        }),
        "read_url_content" => Some(ToolCall::WebFetch {
            url: raw_str("Url")
                .or_else(|| raw_str("url"))
                .or_else(|| arg_from_title(title))
                .unwrap_or_default(),
            prompt: None,
        }),
        "run_command" => Some(ToolCall::Exec {
            command: raw_str("CommandLine")
                .or_else(|| raw_str("command_line"))
                .or_else(|| raw_str("commandLine"))
                .or_else(|| raw_str("command"))
                .or_else(|| unwrap_command_title(title))
                .or_else(|| arg_from_title(title))
                .map(|c| cap_command_line(&c))
                .unwrap_or_default(),
        }),
        "write_to_file" => {
            let path = raw_str("TargetFile")
                .or_else(|| raw_str("target_file"))
                .or_else(|| raw_str("Path"))
                .or_else(|| raw_str("path"))
                .or(locations_path)
                .unwrap_or_default();
            Some(ToolCall::WriteFile {
                path,
                content: None,
            })
        }
        "replace_file_content" | "multi_replace_file_content" | "edit_file" => {
            let path = raw_str("TargetFile")
                .or_else(|| raw_str("target_file"))
                .or_else(|| raw_str("Path"))
                .or_else(|| raw_str("path"))
                .or(locations_path)
                .unwrap_or_default();
            Some(ToolCall::EditFile {
                path,
                old_string: None,
                new_string: None,
            })
        }
        "post_message" | "read_board" | "swarm_wait" | "swarm" => Some(ToolCall::Unknown {
            name: antigravity_clean_unknown_name(tool_name, raw, title),
            input: raw.cloned(),
        }),
        _ => None,
    }
}

/// Reduce an ACP tool call (kind + title + rawInput + locations + diff
/// content) to the typed [`ToolCall`] zuse renders. Best-effort: agents vary
/// in how much structure they put in `rawInput`, so every arm has a fallback.
/// Title is only used when it looks like a real arg — never a placeholder
/// label or markdown-escaped summary.
fn typed_call(update: &Value) -> ToolCall {
    typed_call_with_fallback(update, None)
}

fn typed_call_with_fallback(update: &Value, fallback_kind: Option<&str>) -> ToolCall {
    let kind = update
        .get("kind")
        .and_then(Value::as_str)
        .or(fallback_kind)
        .unwrap_or("other");
    let title = str_field(update, "title");
    let raw = update
        .get("rawInput")
        .filter(|v| !v.is_null())
        .or_else(|| update.get("args").filter(|v| !v.is_null()));
    let raw_output = update.get("rawOutput").filter(|v| !v.is_null());
    let raw_str = |key: &str| -> Option<String> {
        raw.and_then(|r| r.get(key))
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    };
    if !is_antigravity_mcp_tool(update)
        && let Some(ag_name) = antigravity_tool_name(update)
        && let Some(call) =
            typed_call_from_name_and_args(ag_name, raw, raw_output, first_location(update), &title)
    {
        return call;
    }
    match kind {
        "execute" => ToolCall::Exec {
            command: raw_str("command")
                .or_else(|| raw_str("CommandLine"))
                .or_else(|| raw_str("command_line"))
                .or_else(|| raw_str("commandLine"))
                .or_else(|| unwrap_command_title(&title))
                .or_else(|| arg_from_title(&title))
                .map(|c| cap_command_line(&c))
                .unwrap_or_default(),
        },
        "read" => {
            let path = raw_str("path")
                .or_else(|| raw_str("Path"))
                .or_else(|| raw_str("file_path"))
                .or_else(|| raw_str("filePath"))
                .or_else(|| raw_str("AbsolutePath"))
                .or_else(|| raw_str("absolute_path"))
                .or_else(|| raw_str("File"))
                .or_else(|| raw_str("TargetFile"))
                .or_else(|| raw_str("target_file"))
                .or_else(|| raw_str("DirectoryPath"))
                .or_else(|| first_location(update))
                .or_else(|| arg_from_title(&title))
                .unwrap_or_default();
            ToolCall::ReadFile {
                path: format_read_path(path, raw),
            }
        }
        "edit" | "delete" | "move" => {
            // A diff (or Antigravity rawInput edit payload) pins down the file
            // and shape; otherwise fall back to the location/rawInput path.
            if let Some(diff) = extract_tool_diff(update) {
                if diff.old_text.is_none() {
                    ToolCall::WriteFile {
                        path: diff.path,
                        content: None,
                    }
                } else {
                    ToolCall::EditFile {
                        path: diff.path,
                        old_string: None,
                        new_string: None,
                    }
                }
            } else {
                match raw_str("TargetFile")
                    .or_else(|| raw_str("target_file"))
                    .or_else(|| raw_str("path"))
                    .or_else(|| raw_str("Path"))
                    .or_else(|| raw_str("file_path"))
                    .or_else(|| raw_str("filePath"))
                    .or_else(|| raw_str("AbsolutePath"))
                    .or_else(|| raw_str("absolute_path"))
                    .or_else(|| first_location(update))
                {
                    Some(path) if kind == "edit" => ToolCall::EditFile {
                        path,
                        old_string: None,
                        new_string: None,
                    },
                    path => ToolCall::ApplyPatch { path },
                }
            }
        }
        "search" => {
            // Cursor web search is kind "search" + rawInput.searchTerm; grep
            // / glob / codebase search use pattern or query.
            if let Some(query) = raw_str("searchTerm") {
                ToolCall::WebSearch { query }
            } else {
                ToolCall::Search {
                    pattern: raw_str("pattern")
                        .or_else(|| raw_str("Pattern"))
                        .or_else(|| raw_str("globPattern"))
                        .or_else(|| raw_str("query"))
                        .or_else(|| raw_str("Query"))
                        .or_else(|| arg_from_title(&title))
                        .unwrap_or_default(),
                    path: raw_str("path")
                        .or_else(|| raw_str("SearchPath"))
                        .or_else(|| raw_str("search_path"))
                        .or_else(|| raw_str("DirectoryPath")),
                }
            }
        }
        "fetch" => match raw_str("url").or_else(|| raw_str("Url")) {
            Some(url) => ToolCall::WebFetch { url, prompt: None },
            None => ToolCall::WebSearch {
                query: raw_str("searchTerm")
                    .or_else(|| raw_str("query"))
                    .or_else(|| raw_str("Query"))
                    .or_else(|| arg_from_title(&title))
                    .unwrap_or_default(),
            },
        },
        // Kindless (or unknown-kind) update carrying a diff: an edit in all
        // but name — some agents only attach the diff on one frame without
        // repeating the kind.
        _ if extract_tool_diff(update).is_some() => {
            let diff = extract_tool_diff(update).expect("guarded");
            if diff.old_text.is_none() {
                ToolCall::WriteFile {
                    path: diff.path,
                    content: None,
                }
            } else {
                ToolCall::EditFile {
                    path: diff.path,
                    old_string: None,
                    new_string: None,
                }
            }
        }
        // Grok's subagent spawn: name the chip — and the subagent tab it
        // opens — after the task, matching the claude driver's "Agent: {d}"
        // (the bare tool name says nothing in a tab strip).
        _ if xai_tool_name(update) == Some("spawn_subagent") => ToolCall::Unknown {
            name: raw_str("description")
                .map(|d| format!("Agent: {d}"))
                .unwrap_or_else(|| "Agent".into()),
            input: raw.cloned(),
        },
        // Devin's run_subagent tool uses a coarse ACP kind; its private meta
        // field is the stable identity across pending/in-progress frames.
        _ if update
            .get("_meta")
            .and_then(|m| m.get("cognition.ai/inferenceToolName"))
            .and_then(Value::as_str)
            == Some("run_subagent") =>
        {
            ToolCall::Unknown {
                name: raw_str("title")
                    .map(|d| format!("Agent: {d}"))
                    .unwrap_or_else(|| "Agent".into()),
                input: raw.cloned(),
            }
        }
        // opencode's subagent spawn (`task` tool — rawInput carries
        // description/prompt/subagent_type): same naming as grok's, so the
        // chip and its subagent tab say what the agent is doing.
        _ if raw.is_some_and(|r| r.get("subagent_type").is_some() && r.get("prompt").is_some()) => {
            ToolCall::Unknown {
                name: raw_str("description")
                    .map(|d| format!("Agent: {d}"))
                    .unwrap_or_else(|| "Agent".into()),
                input: raw.cloned(),
            }
        }
        // Its completion drops rawInput but keeps a title (the description),
        // which would re-type the chip to a bare Unknown and cost it the
        // Agent icon/label. The rawOutput metadata (child + parent session
        // ids) still marks the spawn — keep the naming.
        _ if update
            .get("rawOutput")
            .and_then(|r| r.get("metadata"))
            .is_some_and(|m| {
                m.get("sessionId").is_some() && m.get("parentSessionId").is_some()
            }) =>
        {
            ToolCall::Unknown {
                name: if title.is_empty() {
                    "Agent".into()
                } else {
                    format!("Agent: {title}")
                },
                input: raw.cloned(),
            }
        }
        _ if raw_str("_toolName").as_deref() == Some("task") => ToolCall::Unknown {
            name: raw_str("description")
                .filter(|d| d != "Subagent task")
                .map(|d| format!("Task: {d}"))
                .or_else(|| arg_from_title(&title))
                .unwrap_or_else(|| {
                    if title.is_empty() {
                        "Task".into()
                    } else {
                        title
                    }
                }),
            input: raw.cloned(),
        },
        _ => ToolCall::Unknown {
            name: xai_tool_name(update)
                .filter(|name| {
                    matches!(
                        *name,
                        "generate_image" | "image_generation" | "imagegen" | "edit_image"
                    )
                })
                .map(str::to_owned)
                .or_else(|| {
                    // Prefer Antigravity's human-readable toolSummary / toolAction
                    // over raw `"Run foo_tool"` / `"other"` labels.
                    let generic_title = title.is_empty()
                        || title == "other"
                        || title.starts_with("Run ")
                        || title.starts_with("Running ");
                    generic_title
                        .then(|| raw_str("toolSummary").or_else(|| raw_str("toolAction")))
                        .flatten()
                })
                .unwrap_or_else(|| if title.is_empty() { kind.into() } else { title }),
            input: raw.cloned(),
        },
    }
}

/// Inline image results are transient events, never tool-output text or doc JSON.
/// Traverse only result containers, cap both count and total encoded bytes.
fn inline_images(update: &Value) -> Vec<AgentEvent> {
    if update.get("status").and_then(Value::as_str) != Some("completed") {
        return Vec::new();
    }
    fn collect(
        value: &Value,
        depth: usize,
        remaining: &mut usize,
        out: &mut Vec<(String, String)>,
    ) {
        if depth > 6 || out.len() >= 4 {
            return;
        }
        if let Some(array) = value.as_array() {
            for v in array {
                collect(v, depth + 1, remaining, out);
            }
            return;
        }
        let Some(object) = value.as_object() else {
            return;
        };
        if object.get("type").and_then(Value::as_str) == Some("image") {
            if let (Some(data), Some(mime)) = (
                object.get("data").and_then(Value::as_str),
                object.get("mimeType").and_then(Value::as_str),
            ) {
                if !data.is_empty()
                    && data.len() <= *remaining
                    && matches!(
                        mime,
                        "image/png" | "image/jpeg" | "image/webp" | "image/gif"
                    )
                {
                    *remaining -= data.len();
                    out.push((data.into(), mime.into()));
                }
            }
            return;
        }
        for key in ["content", "output", "result", "rawOutput"] {
            if let Some(v) = object.get(key) {
                collect(v, depth + 1, remaining, out);
            }
        }
    }
    let id = str_field(update, "toolCallId");
    if id.is_empty() {
        return Vec::new();
    }
    let mut images = Vec::new();
    collect(update, 0, &mut (32 * 1024 * 1024), &mut images);
    images
        .into_iter()
        .enumerate()
        .map(
            |(index, (data, mime_type))| AgentEvent::GeneratedImageData {
                id: if index == 0 {
                    format!("{id}:image")
                } else {
                    format!("{id}:image:{index}")
                },
                data,
                mime_type,
            },
        )
        .collect()
}

#[derive(Debug, Clone)]
struct UrlArtifactBookmark {
    url: String,
    title: Option<String>,
    user_facing: bool,
}

#[derive(Debug, Clone)]
enum UrlArtifactState {
    Pending(UrlArtifactBookmark),
    Suppressed,
    Emitted,
}

/// Detect an Antigravity `write_to_file` call targeting a `.url.json` URL
/// artifact (`{"url": "https://...", "title": "..."}`). Zuse has no IDE URL
/// artifact card surface, so actionable bookmarks (`UserFacing != false`) are
/// emitted as clickable chat links instead of raw `WriteFile` JSON diffs, while
/// passive background bookmarks (`UserFacing == false`) are suppressed.
fn antigravity_url_artifact(update: &Value) -> Option<UrlArtifactBookmark> {
    if is_antigravity_mcp_tool(update) {
        return None;
    }
    let tool_name = antigravity_tool_name(update);
    if tool_name.is_some() && tool_name != Some("write_to_file") {
        return None;
    }
    let raw = update.get("rawInput").filter(|v| v.is_object())?;
    let target = raw
        .get("TargetFile")
        .or_else(|| raw.get("target_file"))
        .or_else(|| raw.get("Path"))
        .or_else(|| raw.get("path"))
        .and_then(Value::as_str)
        .map(str::to_owned)
        .or_else(|| first_location(update))?;
    if !target.to_ascii_lowercase().ends_with(".url.json") {
        return None;
    }
    let content = raw
        .get("CodeContent")
        .or_else(|| raw.get("code_content"))
        .or_else(|| raw.get("content"))
        .and_then(Value::as_str)
        .or_else(|| {
            update
                .get("content")
                .and_then(Value::as_array)
                .and_then(|arr| {
                    arr.iter().find_map(|item| {
                        (item.get("type").and_then(Value::as_str) == Some("diff"))
                            .then(|| item.get("newText").and_then(Value::as_str))
                            .flatten()
                    })
                })
        })?;
    let parsed: Value = serde_json::from_str(content).ok()?;
    let url = parsed.get("url").and_then(Value::as_str)?.trim();
    let lower_url = url.to_ascii_lowercase();
    if !(lower_url.starts_with("https://") || lower_url.starts_with("http://"))
        || url.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return None;
    }
    let title = parsed
        .get("title")
        .and_then(Value::as_str)
        .map(|s| s.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|s| !s.is_empty() && s != url);
    let user_facing = raw
        .get("ArtifactMetadata")
        .or_else(|| raw.get("artifact_metadata"))
        .and_then(|m| m.get("UserFacing").or_else(|| m.get("user_facing")))
        .and_then(Value::as_bool)
        .unwrap_or(true);
    Some(UrlArtifactBookmark {
        url: url.to_owned(),
        title,
        user_facing,
    })
}

/// Per-session ACP update normalizer.
///
/// Antigravity (and similar ACP servers) emit `{type: "diff"}` and full edit
/// `rawInput` on the opening `pending` frame, strip them on `in_progress`, and
/// send only `status: "completed"` + `rawOutput: "Tool execution"` when the
/// edit finishes. Carrying diff & call state across frames keyed by `toolCallId`
/// ensures `ToolResult.diff` (and therefore `+X -Y` line counts and sidecar
/// diffs) survives to completion.
struct ServedClientRead {
    paths: Vec<String>,
    start_line: Option<usize>,
    limit: Option<usize>,
}

/// Split an optional trailing `:start` or `:start-end` range from a `ReadFile` path.
fn parse_read_path_range(path: &str) -> (&str, Option<usize>, Option<usize>) {
    let Some((base, suffix)) = path.rsplit_once(':') else {
        return (path, None, None);
    };
    if base.is_empty() || suffix.is_empty() {
        return (path, None, None);
    }
    if let Some((s, e)) = suffix.split_once('-')
        && let (Ok(start), Ok(end)) = (s.parse::<usize>(), e.parse::<usize>())
        && start >= 1
        && end >= start
    {
        return (base, Some(start), Some(end));
    }
    if let Ok(start) = suffix.parse::<usize>()
        && start >= 1
    {
        return (base, Some(start), None);
    }
    (path, None, None)
}

#[derive(Default)]
pub(crate) struct UpdateNormalizer {
    /// Cached diff per `toolCallId`, paired with `is_protocol` (`true` for
    /// structured protocol `{type: "diff"}`, `false` for synthetic `rawInput` diffs).
    diffs: HashMap<String, (ToolDiff, bool)>,
    calls: HashMap<String, ToolCall>,
    /// Wire `toolCallId`s belonging to Antigravity `update_steps` calls,
    /// folded into `LIVE_PLAN_TOOL_ID` so stripped completion frames are dropped.
    update_steps_ids: HashSet<String>,
    /// Wire `toolCallId`s belonging to Antigravity `.url.json` bookmark writes.
    url_artifacts: HashMap<String, UrlArtifactState>,
    /// Open `client_view_file` tool calls (`toolCallId -> path`) awaiting
    /// completion; Antigravity occasionally forgets to close these after
    /// `fs/read_text_file` returns.
    pending_client_reads: HashMap<String, String>,
    /// Completed `fs/read_text_file` requests served in the current turn.
    served_client_reads: Vec<ServedClientRead>,
}

impl UpdateNormalizer {
    /// Record one succeeded `fs/read_text_file` request (with its raw and
    /// canonicalized paths and optional 1-indexed `line`/`limit` range).
    pub(crate) fn record_client_read(
        &mut self,
        raw_path: &str,
        canonical_path: &str,
        start_line: Option<usize>,
        limit: Option<usize>,
    ) {
        let mut paths = Vec::new();
        if !raw_path.is_empty() {
            paths.push(raw_path.to_owned());
        }
        if !canonical_path.is_empty() && canonical_path != raw_path {
            paths.push(canonical_path.to_owned());
        }
        if !paths.is_empty() {
            self.served_client_reads.push(ServedClientRead {
                paths,
                start_line,
                limit,
            });
        }
    }

    /// Close any open `client_view_file` tool calls whose path (and line range
    /// when present) unambiguously matches a completed `fs/read_text_file`
    /// request, consuming each served read at most once and clearing turn state.
    pub(crate) fn repair_open_client_reads(&mut self) -> Vec<AgentEvent> {
        let mut events = Vec::new();
        let served = std::mem::take(&mut self.served_client_reads);
        if served.is_empty() || self.pending_client_reads.is_empty() {
            self.pending_client_reads.clear();
            return events;
        }

        let mut pending: Vec<(String, String)> = self.pending_client_reads.drain().collect();
        pending.sort_by(|a, b| a.0.cmp(&b.0));
        let mut served_used = vec![false; served.len()];
        let mut pending_repaired = vec![false; pending.len()];

        let exact_match = |pending_path: &str, read: &ServedClientRead| -> bool {
            let (base, start, end) = parse_read_path_range(pending_path);
            if !read.paths.iter().any(|p| p == base) {
                return false;
            }
            match (start, end) {
                (Some(s), Some(e)) => {
                    let expected_limit = e.saturating_sub(s).saturating_add(1);
                    read.start_line == Some(s) && read.limit == Some(expected_limit)
                }
                (Some(s), None) => read.start_line == Some(s) && read.limit.is_none(),
                (None, None) => read.start_line.is_none() && read.limit.is_none(),
                (None, Some(_)) => false,
            }
        };

        let full_read_fallback_match = |pending_path: &str, read: &ServedClientRead| -> bool {
            let (base, _, _) = parse_read_path_range(pending_path);
            read.start_line.is_none()
                && read.limit.is_none()
                && read.paths.iter().any(|p| p == base)
        };

        // Pass 1: exact path + range matches. Only repair a group when there are
        // at least as many matching served reads as matching pending reads so a
        // failed sibling read is never falsely marked completed.
        let mut repaired_ids = Vec::new();
        for (p_idx, (id, path)) in pending.iter().enumerate() {
            if pending_repaired[p_idx] {
                continue;
            }
            let matching_served: Vec<usize> = served
                .iter()
                .enumerate()
                .filter(|(s_idx, r)| !served_used[*s_idx] && exact_match(path, r))
                .map(|(s_idx, _)| s_idx)
                .collect();
            if matching_served.is_empty() {
                continue;
            }
            let competing_pending = pending
                .iter()
                .enumerate()
                .filter(|(other_idx, (_, other_path))| {
                    !pending_repaired[*other_idx]
                        && matching_served
                            .iter()
                            .any(|&s_idx| exact_match(other_path, &served[s_idx]))
                })
                .count();
            if competing_pending <= matching_served.len() {
                served_used[matching_served[0]] = true;
                pending_repaired[p_idx] = true;
                repaired_ids.push(id.clone());
            }
        }

        // Pass 2: unambiguous fallback for full-file served reads matching a
        // single remaining ranged pending read on the same file.
        for (p_idx, (id, path)) in pending.iter().enumerate() {
            if pending_repaired[p_idx] {
                continue;
            }
            let matching_served: Vec<usize> = served
                .iter()
                .enumerate()
                .filter(|(s_idx, r)| !served_used[*s_idx] && full_read_fallback_match(path, r))
                .map(|(s_idx, _)| s_idx)
                .collect();
            if matching_served.is_empty() {
                continue;
            }
            let competing_pending = pending
                .iter()
                .enumerate()
                .filter(|(other_idx, (_, other_path))| {
                    !pending_repaired[*other_idx]
                        && matching_served
                            .iter()
                            .any(|&s_idx| full_read_fallback_match(other_path, &served[s_idx]))
                })
                .count();
            if competing_pending <= matching_served.len() {
                served_used[matching_served[0]] = true;
                pending_repaired[p_idx] = true;
                repaired_ids.push(id.clone());
            }
        }

        for id in repaired_ids {
            self.calls.remove(&id);
            self.diffs.remove(&id);
            events.push(AgentEvent::ToolResult {
                id,
                is_error: false,
                output: None,
                diff: None,
            });
        }
        events
    }

    fn remember_diff(&mut self, id: &str, update: &Value) {
        if id.is_empty() {
            return;
        }
        if let Some(diff) = tool_diff(update) {
            self.diffs.insert(id.to_owned(), (diff, true));
        } else if let Some(diff) = raw_input_diff(update) {
            let has_protocol_diff = self
                .diffs
                .get(id)
                .is_some_and(|(_, is_protocol)| *is_protocol);
            if !has_protocol_diff {
                self.diffs.insert(id.to_owned(), (diff, false));
            }
        }
    }

    fn merge_call(&mut self, id: &str, call: ToolCall) -> ToolCall {
        if id.is_empty() {
            return call;
        }
        let merged = match (self.calls.get(id), call) {
            // Do not downgrade an earlier WriteFile into an EditFile when a
            // follow-up in_progress frame omits CodeContent / diff.
            (
                Some(ToolCall::WriteFile { path: prev, .. }),
                ToolCall::EditFile {
                    path,
                    old_string: None,
                    new_string: None,
                },
            ) if prev == &path => ToolCall::WriteFile {
                path,
                content: None,
            },
            // Do not clobber a non-empty Exec command with an empty one on a
            // stripped follow-up frame.
            (Some(ToolCall::Exec { command: prev }), ToolCall::Exec { command })
                if command.is_empty() && !prev.is_empty() =>
            {
                ToolCall::Exec {
                    command: prev.clone(),
                }
            }
            // Keep line-ranged or non-empty ReadFile path when a follow-up frame
            // drops StartLine/EndLine or rawInput.
            (Some(ToolCall::ReadFile { path: prev }), ToolCall::ReadFile { path })
                if !prev.is_empty()
                    && (path.is_empty()
                        || (prev.starts_with(&path)
                            && prev.as_bytes().get(path.len()) == Some(&b':'))) =>
            {
                ToolCall::ReadFile { path: prev.clone() }
            }
            // Preserve earlier Search pattern/path when a follow-up Search frame
            // drops one or both fields while allowing populated fields to update.
            (
                Some(ToolCall::Search {
                    pattern: prev_pattern,
                    path: prev_path,
                }),
                ToolCall::Search { pattern, path },
            ) => ToolCall::Search {
                pattern: if pattern.is_empty() {
                    prev_pattern.clone()
                } else {
                    pattern
                },
                path: path.or_else(|| prev_path.clone()),
            },
            // Never downgrade a named subagent spawn chip ("Agent: ...") to a
            // generic Unknown or bare "Agent" when a follow-up frame strips rawInput.
            (
                Some(
                    prev @ ToolCall::Unknown {
                        name: prev_name,
                        input: prev_input,
                    },
                ),
                ToolCall::Unknown { name, input },
            ) if prev.is_subagent_spawn() => {
                let keep_name = if name.starts_with("Agent: ") {
                    name
                } else {
                    prev_name.clone()
                };
                let mut merged_input = prev_input
                    .as_ref()
                    .and_then(Value::as_object)
                    .cloned()
                    .unwrap_or_default();
                if let Some(next_obj) = input.as_ref().and_then(Value::as_object) {
                    for (k, v) in next_obj {
                        merged_input.insert(k.clone(), v.clone());
                    }
                }
                ToolCall::Unknown {
                    name: keep_name,
                    input: (!merged_input.is_empty()).then_some(Value::Object(merged_input)),
                }
            }
            // Never clobber a typed Search/Glob/Mcp/Web call with a generic
            // Unknown when a follow-up frame drops rawInput/name.
            (
                Some(
                    prev @ (ToolCall::Search { .. }
                    | ToolCall::Glob { .. }
                    | ToolCall::Mcp { .. }
                    | ToolCall::WebSearch { .. }
                    | ToolCall::WebFetch { .. }),
                ),
                ToolCall::Unknown { .. },
            ) => prev.clone(),
            // Keep a clean human toolSummary on Unknown if a stripped completion
            // frame reverts to `"other"` or `"Run <tool>"`.
            (
                Some(ToolCall::Unknown {
                    name: prev_name,
                    input: prev_input,
                }),
                ToolCall::Unknown { name, input },
            ) if !prev_name.is_empty()
                && !prev_name.starts_with("Run ")
                && !prev_name.starts_with("Running ")
                && prev_name != "other"
                && (name.is_empty()
                    || name == "other"
                    || name.starts_with("Run ")
                    || name.starts_with("Running ")) =>
            {
                ToolCall::Unknown {
                    name: prev_name.clone(),
                    input: input.or_else(|| prev_input.clone()),
                }
            }
            (_, next) => next,
        };
        self.calls.insert(id.to_owned(), merged.clone());
        merged
    }

    fn maybe_update_steps(&mut self, id: &str, update: &Value) -> Option<Vec<AgentEvent>> {
        let is_steps = (!is_antigravity_mcp_tool(update)
            && antigravity_tool_name(update) == Some("update_steps"))
            || (!id.is_empty() && self.update_steps_ids.contains(id));
        if !is_steps {
            return None;
        }
        if !id.is_empty() {
            if matches!(
                update.get("status").and_then(Value::as_str),
                Some("completed" | "failed")
            ) {
                self.update_steps_ids.remove(id);
            } else {
                self.update_steps_ids.insert(id.to_owned());
            }
        }
        let Some(items) = antigravity_update_steps_items(update) else {
            return Some(Vec::new());
        };
        Some(vec![
            AgentEvent::ToolCall {
                id: zuse_protocol::LIVE_PLAN_TOOL_ID.into(),
                call: ToolCall::Todo { items },
            },
            AgentEvent::ToolResult {
                id: zuse_protocol::LIVE_PLAN_TOOL_ID.into(),
                is_error: false,
                output: None,
                diff: None,
            },
        ])
    }

    fn maybe_url_artifact(&mut self, id: &str, update: &Value) -> Option<Vec<AgentEvent>> {
        let parsed = antigravity_url_artifact(update);
        let tracked = !id.is_empty() && self.url_artifacts.contains_key(id);
        if parsed.is_none() && !tracked {
            return None;
        }
        if let Some(bookmark) = parsed {
            let next_state = if bookmark.user_facing {
                UrlArtifactState::Pending(bookmark)
            } else {
                UrlArtifactState::Suppressed
            };
            if id.is_empty() {
                // Single-shot nameless update: emit immediately if actionable and completed.
                if update.get("status").and_then(Value::as_str) == Some("completed")
                    && let UrlArtifactState::Pending(b) = next_state
                {
                    let text = match b.title {
                        Some(title) => format!("\n\n{title}: {}\n\n", b.url),
                        None => format!("\n\n{}\n\n", b.url),
                    };
                    return Some(vec![AgentEvent::TextDelta { text }]);
                }
                return Some(Vec::new());
            }
            if !matches!(self.url_artifacts.get(id), Some(UrlArtifactState::Emitted)) {
                self.url_artifacts.insert(id.to_owned(), next_state);
            }
        }

        let status = update.get("status").and_then(Value::as_str);
        match status {
            Some("completed") => {
                let prev = self
                    .url_artifacts
                    .insert(id.to_owned(), UrlArtifactState::Emitted);
                if let Some(UrlArtifactState::Pending(b)) = prev {
                    let text = match b.title {
                        Some(title) => format!("\n\n{title}: {}\n\n", b.url),
                        None => format!("\n\n{}\n\n", b.url),
                    };
                    Some(vec![AgentEvent::TextDelta { text }])
                } else {
                    Some(Vec::new())
                }
            }
            Some("failed") => {
                self.url_artifacts
                    .insert(id.to_owned(), UrlArtifactState::Suppressed);
                Some(Vec::new())
            }
            _ => Some(Vec::new()),
        }
    }

    /// Map one `session/update` payload's `update` object to events.
    pub(crate) fn map_update(&mut self, update: &Value) -> Vec<AgentEvent> {
        let kind = update
            .get("sessionUpdate")
            .and_then(Value::as_str)
            .unwrap_or("");
        match kind {
            "agent_message_chunk" => chunk_text(update)
                .map(|text| vec![AgentEvent::TextDelta { text }])
                .unwrap_or_default(),
            "agent_thought_chunk" => chunk_text(update)
                .map(|text| vec![AgentEvent::ReasoningDelta { text }])
                .unwrap_or_default(),
            // Replayed history on session/load is filtered by the session loop
            // before this map; a live user chunk is our own prompt echoed back.
            "user_message_chunk" => Vec::new(),
            "tool_call" => {
                let id = str_field(update, "toolCallId");
                if let Some(steps_events) = self.maybe_update_steps(&id, update) {
                    return steps_events;
                }
                if let Some(url_events) = self.maybe_url_artifact(&id, update) {
                    return url_events;
                }
                self.remember_diff(&id, update);
                let call = self.merge_call(&id, typed_call(update));
                if !id.is_empty()
                    && antigravity_tool_name(update) == Some("client_view_file")
                    && let ToolCall::ReadFile { path } = &call
                    && !path.is_empty()
                {
                    self.pending_client_reads.insert(id.clone(), path.clone());
                }
                let mut events = vec![AgentEvent::ToolCall {
                    id: id.clone(),
                    call,
                }];
                // Some agents send a single terminal-status `tool_call` with the
                // result inline instead of a follow-up update.
                if let Some(resolved) = self.resolved_result(update, id) {
                    events.push(resolved);
                }
                events.extend(inline_images(update));
                events
            }
            "tool_call_update" => {
                let id = str_field(update, "toolCallId");
                if let Some(steps_events) = self.maybe_update_steps(&id, update) {
                    return steps_events;
                }
                if let Some(url_events) = self.maybe_url_artifact(&id, update) {
                    return url_events;
                }
                self.remember_diff(&id, update);
                let mut events = Vec::new();
                // Refresh the call only when the update carries new SHAPE — kind,
                // title, rawInput, or a diff. Result-only content (output text)
                // must not re-type the call: a kindless completion update would
                // clobber the opening call's `Exec` into `Unknown`.
                if update.get("kind").is_some()
                    || update.get("title").is_some()
                    || update.get("rawInput").is_some()
                    || update.get("args").is_some_and(|v| !v.is_null())
                    || update.get("name").is_some()
                    || extract_tool_diff(update).is_some()
                {
                    let fallback_kind = self.calls.get(&id).and_then(|prev| match prev {
                        ToolCall::Exec { .. } => Some("execute"),
                        ToolCall::ReadFile { .. } => Some("read"),
                        ToolCall::EditFile { .. } | ToolCall::WriteFile { .. } => Some("edit"),
                        ToolCall::Search { .. } => Some("search"),
                        ToolCall::WebFetch { .. } | ToolCall::WebSearch { .. } => Some("fetch"),
                        _ => None,
                    });
                    let call =
                        self.merge_call(&id, typed_call_with_fallback(update, fallback_kind));
                    if !id.is_empty()
                        && antigravity_tool_name(update) == Some("client_view_file")
                        && let ToolCall::ReadFile { path } = &call
                        && !path.is_empty()
                    {
                        self.pending_client_reads.insert(id.clone(), path.clone());
                    }
                    events.push(AgentEvent::ToolCall {
                        id: id.clone(),
                        call,
                    });
                }
                if let Some(resolved) = self.resolved_result(update, id) {
                    events.push(resolved);
                }
                events.extend(inline_images(update));
                events
            }
            "plan" => {
                let items = update
                    .get("entries")
                    .and_then(Value::as_array)
                    .map(|a| a.as_slice())
                    .unwrap_or_default()
                    .iter()
                    .map(|e| {
                        TodoItem::new(
                            str_field(e, "content"),
                            TodoStatus::parse(
                                e.get("status").and_then(Value::as_str).unwrap_or(""),
                            ),
                        )
                    })
                    .collect();
                // The plan has no wire id; a stable synthetic id makes every
                // update refresh the same chip (fold refreshes in place by id).
                vec![
                    AgentEvent::ToolCall {
                        id: zuse_protocol::LIVE_PLAN_TOOL_ID.into(),
                        call: ToolCall::Todo { items },
                    },
                    AgentEvent::ToolResult {
                        id: zuse_protocol::LIVE_PLAN_TOOL_ID.into(),
                        is_error: false,
                        output: None,
                        diff: None,
                    },
                ]
            }
            "available_commands_update" => {
                let commands = parse_commands(update.get("availableCommands"));
                vec![AgentEvent::AvailableCommands { commands }]
            }
            "prompt_suggestions_update" => {
                let text = update
                    .get("suggestions")
                    .and_then(Value::as_array)
                    .and_then(|arr| arr.first())
                    .and_then(|first| first.get("prompt"))
                    .and_then(Value::as_array)
                    .map(|blocks| {
                        blocks
                            .iter()
                            .filter_map(|b| b.get("text").and_then(Value::as_str))
                            .collect::<String>()
                    })
                    .unwrap_or_default();
                crate::prompt_suggestion::offerable_prompt_suggestion(&text, "", false)
                    .map(|text| vec![AgentEvent::PromptSuggestion { text }])
                    .unwrap_or_default()
            }
            "usage_update" => {
                let tokens = update.get("used").and_then(Value::as_u64);
                let window = ["max", "limit", "size", "contextWindow", "context_window"]
                    .iter()
                    .find_map(|key| update.get(*key).and_then(Value::as_u64))
                    .filter(|n| *n > 0);
                if tokens.is_some() || window.is_some() {
                    vec![AgentEvent::ContextUsage { tokens, window }]
                } else {
                    Vec::new()
                }
            }
            "current_mode_update" | "config_option_update" | "session_info_update" => Vec::new(),
            _ => Vec::new(),
        }
    }

    /// A terminal `status` on a tool_call/tool_call_update resolves the call:
    /// `completed`/`failed` → ToolResult with capped output + inline diff.
    fn resolved_result(&mut self, update: &Value, id: String) -> Option<AgentEvent> {
        let status = update.get("status").and_then(Value::as_str)?;
        let is_error = match status {
            "completed" => raw_output_nonzero_exit(update),
            "failed" => true,
            _ => return None,
        };
        let cached_diff = self.diffs.remove(&id).map(|(diff, _)| diff);
        self.calls.remove(&id);
        self.pending_client_reads.remove(&id);
        let explicit_diff = tool_diff(update);
        let diff = if is_error {
            explicit_diff
        } else {
            explicit_diff
                .or(cached_diff)
                .or_else(|| raw_input_diff(update))
        };
        Some(AgentEvent::ToolResult {
            id,
            is_error,
            output: tool_output(update).or_else(|| raw_output_text(update)),
            diff,
        })
    }
}

/// Stateless convenience wrapper for single-frame mapping (tests and simple callers).
pub(crate) fn map_update(update: &Value) -> Vec<AgentEvent> {
    UpdateNormalizer::default().map_update(update)
}

/// Decode an `availableCommands` array (`{name, description, input: {hint}}`).
pub(crate) fn parse_commands(value: Option<&Value>) -> Vec<SlashCommand> {
    value
        .and_then(Value::as_array)
        .map(|a| a.as_slice())
        .unwrap_or_default()
        .iter()
        .filter_map(|c| {
            let name = str_field(c, "name");
            (!name.is_empty()).then(|| SlashCommand {
                name,
                description: str_field(c, "description"),
                input_hint: c
                    .get("input")
                    .and_then(|i| i.get("hint"))
                    .and_then(Value::as_str)
                    .map(str::to_owned),
            })
        })
        .collect()
}

/// `session/request_permission` options (`{optionId, name, kind}`) → the
/// least-persistent advertised allow choice; never fall back to an unknown kind.
pub(crate) fn preferred_allow_option(options: &[Value]) -> Option<String> {
    let by_kind = |kind: &str| {
        options
            .iter()
            .find(|o| o.get("kind").and_then(Value::as_str) == Some(kind))
    };
    by_kind("allow_once")
        .or_else(|| by_kind("allow_always"))
        .map(|o| str_field(o, "optionId"))
        .filter(|id| !id.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn execute_tool_call_with_terminal_status_resolves_inline() {
        let update = json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "t1",
            "title": "ls -la",
            "kind": "execute",
            "status": "completed",
            "rawInput": { "command": "ls -la" },
            "content": [
                { "type": "content", "content": { "type": "text", "text": "total 0" } },
            ],
        });
        assert_eq!(
            map_update(&update),
            vec![
                AgentEvent::ToolCall {
                    id: "t1".into(),
                    call: ToolCall::Exec {
                        command: "ls -la".into()
                    },
                },
                AgentEvent::ToolResult {
                    id: "t1".into(),
                    is_error: false,
                    output: Some("total 0".into()),
                    diff: None,
                },
            ]
        );
    }

    #[test]
    fn edit_with_diff_content_maps_to_edit_file_and_carries_diff() {
        let update = json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "t2",
            "kind": "edit",
            "status": "completed",
            "content": [{
                "type": "diff",
                "path": "/w/src/main.rs",
                "oldText": "fn old() {}",
                "newText": "fn new() {}",
            }],
        });
        let events = map_update(&update);
        assert_eq!(events.len(), 2);
        assert_eq!(
            events[0],
            AgentEvent::ToolCall {
                id: "t2".into(),
                call: ToolCall::EditFile {
                    path: "/w/src/main.rs".into(),
                    old_string: None,
                    new_string: None,
                },
            }
        );
        assert_eq!(
            events[1],
            AgentEvent::ToolResult {
                id: "t2".into(),
                is_error: false,
                output: None,
                diff: Some(ToolDiff {
                    path: "/w/src/main.rs".into(),
                    old_text: Some("fn old() {}".into()),
                    new_text: "fn new() {}".into(),
                }),
            }
        );
    }

    #[test]
    fn antigravity_multiframe_edit_preserves_pending_diff_on_completion() {
        let mut norm = UpdateNormalizer::default();
        let pending = json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "edit-1",
            "kind": "edit",
            "status": "pending",
            "locations": [{ "path": "/repo/app.rs", "line": 10 }],
            "content": [{
                "type": "diff",
                "path": "/repo/app.rs",
                "oldText": "let a = 1;\nlet b = 2;",
                "newText": "let a = 1;\nlet b = 20;\nlet c = 30;",
            }],
        });
        assert_eq!(norm.map_update(&pending).len(), 1);

        let in_progress = json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "edit-1",
            "kind": "edit",
            "status": "in_progress",
            "rawInput": { "file_path": "/repo/app.rs" },
        });
        assert_eq!(norm.map_update(&in_progress).len(), 1);

        let completed = json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "edit-1",
            "status": "completed",
            "rawOutput": "Tool execution",
        });
        assert_eq!(
            norm.map_update(&completed),
            vec![AgentEvent::ToolResult {
                id: "edit-1".into(),
                is_error: false,
                output: None,
                diff: Some(ToolDiff {
                    path: "/repo/app.rs".into(),
                    old_text: Some("let a = 1;\nlet b = 2;".into()),
                    new_text: "let a = 1;\nlet b = 20;\nlet c = 30;".into(),
                }),
            }]
        );
    }

    #[test]
    fn antigravity_raw_input_replacement_chunks_and_write_to_file_produce_diffs() {
        let mut norm = UpdateNormalizer::default();
        let multi = json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "multi-1",
            "kind": "edit",
            "status": "pending",
            "rawInput": {
                "TargetFile": "/repo/lib.rs",
                "ReplacementChunks": [
                    { "TargetContent": "old1", "ReplacementContent": "new1\nnew2" },
                    { "TargetContent": "old2", "ReplacementContent": "new3" },
                ],
            },
        });
        norm.map_update(&multi);
        let done = json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "multi-1",
            "status": "completed",
        });
        assert_eq!(
            norm.map_update(&done),
            vec![AgentEvent::ToolResult {
                id: "multi-1".into(),
                is_error: false,
                output: None,
                diff: Some(ToolDiff {
                    path: "/repo/lib.rs".into(),
                    old_text: Some("old1\nold2".into()),
                    new_text: "new1\nnew2\nnew3".into(),
                }),
            }]
        );

        let write = json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "write-1",
            "kind": "edit",
            "status": "pending",
            "rawInput": {
                "TargetFile": "/repo/new.rs",
                "CodeContent": "fn main() {}\n",
            },
        });
        assert_eq!(
            norm.map_update(&write),
            vec![AgentEvent::ToolCall {
                id: "write-1".into(),
                call: ToolCall::WriteFile {
                    path: "/repo/new.rs".into(),
                    content: None,
                },
            }]
        );
        let write_in_progress = json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "write-1",
            "kind": "edit",
            "status": "in_progress",
            "rawInput": { "file_path": "/repo/new.rs" },
        });
        // Keeps WriteFile instead of downgrading to EditFile.
        assert_eq!(
            norm.map_update(&write_in_progress),
            vec![AgentEvent::ToolCall {
                id: "write-1".into(),
                call: ToolCall::WriteFile {
                    path: "/repo/new.rs".into(),
                    content: None,
                },
            }]
        );
        let write_done = json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "write-1",
            "status": "completed",
        });
        assert_eq!(
            norm.map_update(&write_done),
            vec![AgentEvent::ToolResult {
                id: "write-1".into(),
                is_error: false,
                output: None,
                diff: Some(ToolDiff {
                    path: "/repo/new.rs".into(),
                    old_text: None,
                    new_text: "fn main() {}\n".into(),
                }),
            }]
        );
    }

    #[test]
    fn antigravity_failed_edit_drops_pending_diff_and_nonzero_exit_marks_error() {
        let mut norm = UpdateNormalizer::default();
        norm.map_update(&json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "fail-edit",
            "kind": "edit",
            "status": "pending",
            "content": [{ "type": "diff", "path": "/repo/a.rs", "oldText": "a", "newText": "b" }],
        }));
        assert_eq!(
            norm.map_update(&json!({
                "sessionUpdate": "tool_call_update",
                "toolCallId": "fail-edit",
                "status": "failed",
            })),
            vec![AgentEvent::ToolResult {
                id: "fail-edit".into(),
                is_error: true,
                output: None,
                diff: None,
            }]
        );

        let shell = json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "sh-1",
            "kind": "execute",
            "status": "completed",
            "rawInput": { "CommandLine": "cargo test" },
            "rawOutput": { "exitCode": 1, "combinedOutput": "test failed" },
        });
        assert_eq!(
            norm.map_update(&shell),
            vec![
                AgentEvent::ToolCall {
                    id: "sh-1".into(),
                    call: ToolCall::Exec {
                        command: "cargo test".into()
                    },
                },
                AgentEvent::ToolResult {
                    id: "sh-1".into(),
                    is_error: true,
                    output: Some("test failed".into()),
                    diff: None,
                },
            ]
        );
    }

    #[test]
    fn permission_options_prefer_one_time_allow_and_reject_unknown_kinds() {
        let options = vec![
            json!({ "optionId": "once", "name": "Allow once", "kind": "allow_once" }),
            json!({ "optionId": "always", "name": "Always", "kind": "allow_always" }),
            json!({ "optionId": "no", "name": "Reject", "kind": "reject_once" }),
        ];
        assert_eq!(preferred_allow_option(&options), Some("once".into()));
        let only_reject = vec![json!({ "optionId": "no", "kind": "reject_once" })];
        assert_eq!(preferred_allow_option(&only_reject), None);
        assert_eq!(preferred_allow_option(&[]), None);
    }

    /// Cursor ACP opens tool cards with a display `title` before `rawInput`
    /// is filled (Search "grep", Read "Read File", Web "Web Fetch"). Those
    /// labels must not become typed args.
    #[test]
    fn cursor_placeholder_titles_are_not_typed_args() {
        let grep = json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "t1",
            "title": "grep",
            "kind": "search",
            "rawInput": {},
        });
        assert_eq!(
            map_update(&grep),
            vec![AgentEvent::ToolCall {
                id: "t1".into(),
                call: ToolCall::Search {
                    pattern: String::new(),
                    path: None,
                },
            }]
        );

        let read = json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "t2",
            "title": "Read File",
            "kind": "read",
            "rawInput": {},
        });
        assert_eq!(
            map_update(&read),
            vec![AgentEvent::ToolCall {
                id: "t2".into(),
                call: ToolCall::ReadFile {
                    path: String::new(),
                },
            }]
        );

        let fetch = json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "t3",
            "title": "Web Fetch",
            "kind": "fetch",
            "rawInput": {},
        });
        assert_eq!(
            map_update(&fetch),
            vec![AgentEvent::ToolCall {
                id: "t3".into(),
                call: ToolCall::WebSearch {
                    query: String::new(),
                },
            }]
        );

        let web = json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "t4",
            "title": "Web Search",
            "kind": "search",
            "rawInput": {},
        });
        assert_eq!(
            map_update(&web),
            vec![AgentEvent::ToolCall {
                id: "t4".into(),
                call: ToolCall::Search {
                    pattern: String::new(),
                    path: None,
                },
            }]
        );
    }

    #[test]
    fn opencode_task_keeps_agent_naming_across_frames() {
        // The rawInput frame (in_progress) names the chip off the spawn args.
        let update = json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "t1",
            "status": "in_progress",
            "kind": "think",
            "title": "Viz probe",
            "rawInput": {
                "description": "Viz probe",
                "prompt": "run the probe",
                "subagent_type": "general",
            },
        });
        assert!(matches!(
            map_update(&update).as_slice(),
            [AgentEvent::ToolCall { call: ToolCall::Unknown { name, .. }, .. }]
                if name == "Agent: Viz probe"
        ));
        // The completion drops rawInput (title = the bare description); the
        // rawOutput metadata still marks the spawn — naming survives.
        let update = json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "t1",
            "status": "completed",
            "title": "Viz probe",
            "content": [{"type": "content", "content": {"type": "text",
                "text": "<task id=\"ses_c\" state=\"completed\">\n<task_result>\nfinished\n</task_result>\n</task>"}}],
            "rawOutput": {
                "output": "<task id=\"ses_c\" state=\"completed\">\n<task_result>\nfinished\n</task_result>\n</task>",
                "metadata": {"parentSessionId": "ses_p", "sessionId": "ses_c"},
            },
        });
        assert!(matches!(
            map_update(&update).as_slice(),
            [
                AgentEvent::ToolCall { call: ToolCall::Unknown { name, .. }, .. },
                AgentEvent::ToolResult { is_error: false, .. },
            ] if name == "Agent: Viz probe"
        ));
    }

    #[test]
    fn antigravity_native_read_search_glob_mcp_and_summary_tools() {
        let mut norm = UpdateNormalizer::default();

        // read_file with capital Path + StartLine/EndLine keeps line range across stripped follow-up.
        let read_open = json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "r1",
            "name": "read_file",
            "kind": "read",
            "title": "Read file",
            "rawInput": { "Path": "/repo/src/mod.rs", "StartLine": 1, "EndLine": 200 },
        });
        assert_eq!(
            norm.map_update(&read_open),
            vec![AgentEvent::ToolCall {
                id: "r1".into(),
                call: ToolCall::ReadFile {
                    path: "/repo/src/mod.rs:1-200".into(),
                },
            }]
        );
        let read_followup = json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "r1",
            "kind": "read",
            "status": "in_progress",
            "rawInput": { "Path": "/repo/src/mod.rs" },
        });
        assert_eq!(
            norm.map_update(&read_followup),
            vec![AgentEvent::ToolCall {
                id: "r1".into(),
                call: ToolCall::ReadFile {
                    path: "/repo/src/mod.rs:1-200".into(),
                },
            }]
        );

        // list_dir -> Glob, grep_search -> Search, call_mcp_tool -> Mcp
        assert_eq!(
            norm.map_update(&json!({
                "sessionUpdate": "tool_call",
                "toolCallId": "ls1",
                "name": "list_dir",
                "kind": "read",
                "rawInput": { "DirectoryPath": "/repo/crates" },
            })),
            vec![AgentEvent::ToolCall {
                id: "ls1".into(),
                call: ToolCall::Glob {
                    pattern: "/repo/crates".into(),
                },
            }]
        );
        assert_eq!(
            norm.map_update(&json!({
                "sessionUpdate": "tool_call",
                "toolCallId": "g1",
                "name": "grep_search",
                "kind": "search",
                "rawInput": { "Query": "UpdateNormalizer", "SearchPath": "/repo/crates" },
            })),
            vec![AgentEvent::ToolCall {
                id: "g1".into(),
                call: ToolCall::Search {
                    pattern: "UpdateNormalizer".into(),
                    path: Some("/repo/crates".into()),
                },
            }]
        );
        assert_eq!(
            norm.map_update(&json!({
                "sessionUpdate": "tool_call",
                "toolCallId": "m1",
                "name": "call_mcp_tool",
                "kind": "other",
                "rawInput": {
                    "ServerName": "zuse",
                    "ToolName": "list_chats",
                    "Arguments": { "limit": 5 },
                },
            })),
            vec![AgentEvent::ToolCall {
                id: "m1".into(),
                call: ToolCall::Mcp {
                    server: "zuse".into(),
                    tool: "list_chats".into(),
                    input: Some(json!({ "limit": 5 })),
                },
            }]
        );

        // Generic Antigravity tool uses toolSummary instead of "Run manage_task".
        assert!(matches!(
            norm.map_update(&json!({
                "sessionUpdate": "tool_call",
                "toolCallId": "u1",
                "title": "Run manage_task",
                "kind": "other",
                "rawInput": { "Action": "list", "toolSummary": "Check background tasks" },
            }))
            .as_slice(),
            [AgentEvent::ToolCall {
                call: ToolCall::Unknown { name, .. },
                ..
            }] if name == "Check background tasks"
        ));
    }

    #[test]
    fn antigravity_update_steps_maps_to_live_todo_and_drops_empty_completion() {
        let mut norm = UpdateNormalizer::default();
        let events = norm.map_update(&json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "steps-1",
            "title": "Running update_steps",
            "kind": "other",
            "rawInput": {
                "steps": [
                    { "title": "Inspect ACP wire", "status": "done" },
                    { "title": "Implement tracker", "status": "in_progress" },
                    { "title": "Run tests", "status": "pending" },
                ],
            },
        }));
        assert_eq!(
            events,
            vec![
                AgentEvent::ToolCall {
                    id: zuse_protocol::LIVE_PLAN_TOOL_ID.into(),
                    call: ToolCall::Todo {
                        items: vec![
                            TodoItem::new("Inspect ACP wire", TodoStatus::Completed),
                            TodoItem::new("Implement tracker", TodoStatus::InProgress),
                            TodoItem::new("Run tests", TodoStatus::Pending),
                        ],
                    },
                },
                AgentEvent::ToolResult {
                    id: zuse_protocol::LIVE_PLAN_TOOL_ID.into(),
                    is_error: false,
                    output: None,
                    diff: None,
                },
            ]
        );
        // Follow-up stripped completion frame is silently dropped.
        assert!(
            norm.map_update(&json!({
                "sessionUpdate": "tool_call_update",
                "toolCallId": "steps-1",
                "status": "completed",
            }))
            .is_empty()
        );
    }

    #[test]
    fn antigravity_subagent_and_swarm_spawns_normalize_model_and_preserve_identity() {
        let mut norm = UpdateNormalizer::default();
        let spawn = json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "sub-1",
            "name": "invoke_subagent",
            "title": "Run invoke_subagent",
            "kind": "other",
            "rawInput": {
                "Subagents": [{
                    "TypeName": "research",
                    "Role": "Codebase Explorer",
                    "Prompt": "Find all ACP handlers",
                    "Model": "gemini-4-hydrogen",
                }],
            },
        });
        let events = norm.map_update(&spawn);
        let [AgentEvent::ToolCall { id, call }] = events.as_slice() else {
            panic!("expected single ToolCall, got {events:?}");
        };
        assert_eq!(id, "sub-1");
        assert!(call.is_subagent_spawn());
        assert_eq!(call.subagent_model(), Some("gemini-4-hydrogen"));
        assert!(
            matches!(call, ToolCall::Unknown { name, .. } if name == "Agent: Codebase Explorer")
        );

        // Stripped follow-up frame must preserve "Agent: Codebase Explorer" + model.
        let stripped = json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "sub-1",
            "title": "Run invoke_subagent",
            "status": "completed",
            "rawOutput": "Subagent launched",
        });
        let events2 = norm.map_update(&stripped);
        assert!(matches!(
            events2.as_slice(),
            [
                AgentEvent::ToolCall { call, .. },
                AgentEvent::ToolResult { is_error: false, .. },
            ] if call.is_subagent_spawn()
                && call.subagent_model() == Some("gemini-4-hydrogen")
                && matches!(call, ToolCall::Unknown { name, .. } if name == "Agent: Codebase Explorer")
        ));

        // MCP tool named `swarm` must NOT be treated as a native subagent spawn.
        let mcp_swarm = json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "mcp-swarm",
            "name": "swarm",
            "title": "swarm",
            "kind": "other",
            "_meta": { "is_mcp_tool_call": true },
            "rawInput": { "action": "add", "name": "Not a subagent" },
        });
        let mcp_events = norm.map_update(&mcp_swarm);
        assert!(matches!(
            mcp_events.as_slice(),
            [AgentEvent::ToolCall { call, .. }] if !call.is_subagent_spawn()
        ));
    }

    #[test]
    fn antigravity_client_read_repair_completes_hanging_client_view_file() {
        let mut norm = UpdateNormalizer::default();
        norm.map_update(&json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "cvf-1",
            "name": "client_view_file",
            "kind": "read",
            "status": "in_progress",
            "rawInput": { "Path": "/repo/README.md", "StartLine": 1, "EndLine": 40 },
        }));
        norm.map_update(&json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "cvf-2",
            "name": "client_view_file",
            "kind": "read",
            "status": "in_progress",
            "rawInput": { "Path": "/repo/README.md", "StartLine": 41, "EndLine": 80 },
        }));
        // Only the 1..=40 range succeeded; cvf-2 (41..=80) must NOT be falsely repaired.
        norm.record_client_read("/repo/README.md", "/repo/README.md", Some(1), Some(40));
        assert_eq!(
            norm.repair_open_client_reads(),
            vec![AgentEvent::ToolResult {
                id: "cvf-1".into(),
                is_error: false,
                output: None,
                diff: None,
            }]
        );

        // Two identical pending reads competing for one served read are ambiguous and stay unrepaired.
        norm.map_update(&json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "cvf-a",
            "name": "client_view_file",
            "kind": "read",
            "status": "in_progress",
            "rawInput": { "Path": "/repo/README.md" },
        }));
        norm.map_update(&json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "cvf-b",
            "name": "client_view_file",
            "kind": "read",
            "status": "in_progress",
            "rawInput": { "Path": "/repo/README.md" },
        }));
        norm.record_client_read("/repo/README.md", "/repo/README.md", None, None);
        assert!(norm.repair_open_client_reads().is_empty());
    }

    #[test]
    fn search_merge_preserves_pattern_and_path_and_args_only_update_refreshes() {
        let mut norm = UpdateNormalizer::default();
        norm.map_update(&json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "grep-1",
            "kind": "search",
            "status": "pending",
            "rawInput": { "Query": "needle", "SearchPath": "src/" },
        }));
        // Stripped follow-up Search frame omits path and query -> preserves both.
        let stripped = norm.map_update(&json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "grep-1",
            "kind": "search",
            "status": "in_progress",
        }));
        assert!(matches!(
            stripped.as_slice(),
            [AgentEvent::ToolCall {
                call: ToolCall::Search { pattern, path },
                ..
            }] if pattern == "needle" && path.as_deref() == Some("src/")
        ));

        // Args-only follow-up frame updates an empty opening call.
        norm.map_update(&json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "cmd-1",
            "kind": "execute",
            "status": "pending",
        }));
        let refreshed = norm.map_update(&json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "cmd-1",
            "args": { "command": "cargo test" },
            "status": "in_progress",
        }));
        assert!(matches!(
            refreshed.as_slice(),
            [AgentEvent::ToolCall {
                call: ToolCall::Exec { command },
                ..
            }] if command == "cargo test"
        ));
    }

    #[test]
    fn synthetic_diff_updates_until_protocol_diff_arrives() {
        let mut norm = UpdateNormalizer::default();
        norm.map_update(&json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "edit-1",
            "kind": "edit",
            "status": "pending",
            "rawInput": {
                "TargetFile": "src/lib.rs",
                "TargetContent": "old1",
                "ReplacementContent": "new1"
            }
        }));
        // Newer synthetic rawInput diff replaces older synthetic diff.
        norm.map_update(&json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "edit-1",
            "status": "in_progress",
            "rawInput": {
                "TargetFile": "src/lib.rs",
                "TargetContent": "old2",
                "ReplacementContent": "new2"
            }
        }));
        // Protocol diff overrides synthetic diff and cannot be overwritten by a later synthetic diff.
        norm.map_update(&json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "edit-1",
            "status": "in_progress",
            "content": [{
                "type": "diff",
                "path": "src/lib.rs",
                "oldText": "proto_old",
                "newText": "proto_new"
            }]
        }));
        norm.map_update(&json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "edit-1",
            "status": "in_progress",
            "rawInput": {
                "TargetFile": "src/lib.rs",
                "TargetContent": "stale",
                "ReplacementContent": "stale2"
            }
        }));
        let done = norm.map_update(&json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "edit-1",
            "status": "completed",
        }));
        assert!(matches!(
            done.as_slice(),
            [AgentEvent::ToolResult {
                diff: Some(ToolDiff { old_text, new_text, .. }),
                ..
            }] if old_text.as_deref() == Some("proto_old") && new_text == "proto_new"
        ));
    }

    #[test]
    fn antigravity_url_artifact_renders_actionable_links_and_suppresses_passive_bookmarks() {
        let mut norm = UpdateNormalizer::default();

        // Actionable PR URL artifact: suppressed on pending/in_progress, emitted as a clickable link on completed.
        assert!(norm
            .map_update(&json!({
                "sessionUpdate": "tool_call",
                "toolCallId": "url-1",
                "name": "write_to_file",
                "kind": "edit",
                "status": "pending",
                "rawInput": {
                    "TargetFile": "/Users/me/.gemini/antigravity-acp/brain/abc/PR 689.url.json",
                    "CodeContent": "{\"url\":\"https://github.com/opcodehq/zuse/pull/689\",\"title\":\"Improve Antigravity (#689)\"}",
                    "ArtifactMetadata": { "UserFacing": true, "Summary": "PR", "RequestFeedback": false }
                }
            }))
            .is_empty());

        assert!(
            norm.map_update(&json!({
                "sessionUpdate": "tool_call_update",
                "toolCallId": "url-1",
                "status": "in_progress"
            }))
            .is_empty()
        );

        let completed = norm.map_update(&json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "url-1",
            "status": "completed"
        }));
        assert_eq!(
            completed,
            vec![AgentEvent::TextDelta {
                text:
                    "\n\nImprove Antigravity (#689): https://github.com/opcodehq/zuse/pull/689\n\n"
                        .into(),
            }]
        );

        // Duplicate completed frame does not double-emit.
        assert!(
            norm.map_update(&json!({
                "sessionUpdate": "tool_call_update",
                "toolCallId": "url-1",
                "status": "completed"
            }))
            .is_empty()
        );

        // Passive reference bookmark (UserFacing: false) is completely suppressed.
        assert!(norm
            .map_update(&json!({
                "sessionUpdate": "tool_call",
                "toolCallId": "url-2",
                "name": "write_to_file",
                "kind": "edit",
                "status": "pending",
                "rawInput": {
                    "TargetFile": "/Users/me/.gemini/antigravity-acp/brain/abc/Docs.url.json",
                    "CodeContent": "{\"url\":\"https://example.com/docs\",\"title\":\"Docs\"}",
                    "ArtifactMetadata": { "UserFacing": false, "Summary": "Docs", "RequestFeedback": false }
                }
            }))
            .is_empty());
        assert!(
            norm.map_update(&json!({
                "sessionUpdate": "tool_call_update",
                "toolCallId": "url-2",
                "status": "completed"
            }))
            .is_empty()
        );

        // Non-http(s) URLs are not turned into chat links.
        let unsafe_events = norm.map_update(&json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "url-3",
            "name": "write_to_file",
            "kind": "edit",
            "status": "completed",
            "rawInput": {
                "TargetFile": "/Users/me/.gemini/antigravity-acp/brain/abc/Bad.url.json",
                "CodeContent": "{\"url\":\"javascript:alert(1)\",\"title\":\"Bad\"}"
            }
        }));
        assert!(
            unsafe_events
                .iter()
                .all(|ev| !matches!(ev, AgentEvent::TextDelta { .. }))
        );
    }
}
