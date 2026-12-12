//! Pi coding-agent (pi.dev) session reader.
//!
//! Pi writes one `.jsonl` file per session under:
//!   `~/.pi/agent/sessions/<encoded-cwd>/<timestamp>_<id>.jsonl`
//!
//! Each file starts with a `{"type":"session","id":"…","cwd":"…","timestamp":"…"}`
//! row, followed by `{"type":"message","message":{"role":"user"|"assistant"|"toolResult",
//! "content":[…]}}` rows and bookkeeping rows (`model_change`, `compaction`, etc.).
//!
//! Content blocks are `{"type":"text","text":"…"}`, `{"type":"toolCall",…}`,
//! `{"type":"toolResult",…}`, and `{"type":"thinking",…}`.

use std::{
    fs,
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
};

use chrono::DateTime;
use serde_json::Value;
use zuse_doc::{MessagePart, MessageRole, MessageStatus, SessionMessageEntry};
use zuse_protocol::{AgentEvent, HarnessId, ToolCall};

use super::{Base, Conversation};

/// Return `~/.pi/agent/sessions` (or `PI_DATA_DIR/agent/sessions` override).
pub(crate) fn root() -> PathBuf {
    std::env::var_os("PI_DATA_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            std::env::var_os("HOME")
                .map(PathBuf::from)
                .unwrap_or_default()
                .join(".pi")
        })
        .join("agent")
        .join("sessions")
}

/// Walk `~/.pi/agent/sessions` and return one `Conversation` per `.jsonl`
/// file, skipping subagent session directories (the `<session-id>/` folders).
pub(crate) fn discover(root: &Path) -> Vec<Conversation> {
    let Ok(project_dirs) = fs::read_dir(root) else {
        return vec![];
    };
    let mut out = Vec::new();
    for project_dir in project_dirs.flatten() {
        if !project_dir.file_type().is_ok_and(|k| k.is_dir()) {
            continue;
        }
        let Ok(entries) = fs::read_dir(project_dir.path()) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().is_some_and(|e| e == "jsonl") {
                if let Ok(conv) = read(&path, false) {
                    out.push(conv);
                }
            }
        }
    }
    out
}

/// Parse one Pi session file. When `history` is false only the metadata rows
/// are consumed (fast path used by `discover`).
pub(crate) fn read(source: &Path, history: bool) -> Result<Conversation, String> {
    let metadata = fs::metadata(source).map_err(|_| {
        "This Pi session file is no longer readable. Reopen Import to refresh.".to_owned()
    })?;
    let mut updated = metadata
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |t| t.as_millis() as i64);

    let mut cursor = String::new();
    let mut project = String::new();
    let mut title: Option<String> = None;
    let mut preview: Option<String> = None;
    let mut messages: Vec<SessionMessageEntry> = Vec::new();
    let mut sidecars = Vec::new();

    let file = fs::File::open(source).map_err(|_| "Cannot open Pi session file.".to_owned())?;

    for line in BufReader::new(file).lines().map_while(Result::ok) {
        let Ok(row): Result<Value, _> = serde_json::from_str(&line) else {
            continue;
        };

        // Update the high-water timestamp from every row that carries one.
        if let Some(ts) = row["timestamp"]
            .as_str()
            .and_then(|v| DateTime::parse_from_rfc3339(v).ok())
        {
            updated = updated.max(ts.timestamp_millis());
        }

        match row["type"].as_str() {
            Some("session") => {
                if let Some(id) = row["id"].as_str().filter(|v| !v.is_empty()) {
                    cursor = id.to_owned();
                }
                if let Some(cwd) = row["cwd"].as_str().filter(|v| !v.is_empty()) {
                    project = cwd.to_owned();
                }
            }

            // Compaction summaries make good titles when present.
            Some("compaction") => {
                if title.is_none() {
                    if let Some(summary) = row["summary"].as_str().filter(|v| !v.is_empty()) {
                        // The summary is markdown; take just the first non-empty line.
                        if let Some(first) = summary.lines().find(|l| !l.trim().is_empty()) {
                            let clean = first.trim_start_matches('#').trim();
                            if !clean.is_empty() {
                                title = Some(clean.to_owned());
                            }
                        }
                    }
                }
            }

            Some("message") => {
                let msg = &row["message"];
                let role = msg["role"].as_str().unwrap_or_default();
                let content = &msg["content"];

                // Collect the first meaningful user or assistant text for preview.
                if preview.is_none() && matches!(role, "user" | "assistant") {
                    if let Some(text) = first_text(content) {
                        if !text.trim().is_empty() {
                            preview = Some(text);
                        }
                    }
                }

                if !history {
                    continue;
                }

                let timestamp = row["timestamp"]
                    .as_str()
                    .and_then(|v| DateTime::parse_from_rfc3339(v).ok())
                    .map_or(updated, |v| v.timestamp_millis());

                match role {
                    "user" => {
                        if let Some(text) = first_text(content) {
                            if !text.trim().is_empty() {
                                push_user(&mut messages, text, timestamp);
                            }
                        }
                    }
                    "assistant" => {
                        let events = assistant_events(content);
                        super::append(&mut messages, &mut sidecars, events, timestamp);
                    }
                    "toolResult" => {
                        let events = tool_result_events(content);
                        super::append(&mut messages, &mut sidecars, events, timestamp);
                    }
                    _ => {}
                }
            }

            _ => {}
        }
    }

    if cursor.is_empty() || project.is_empty() {
        return Err("Pi session has no id or cwd — skipping.".into());
    }

    Ok(Base {
        provider: HarnessId::Pi,
        cursor,
        project,
        title,
        preview,
        updated,
    }
    .finish(source, messages, sidecars))
}

// ── content helpers ──────────────────────────────────────────────────────────

/// Return the first plain-text string from a content array (or bare string).
fn first_text(content: &Value) -> Option<String> {
    if let Some(s) = content.as_str() {
        return Some(s.to_owned());
    }
    content.as_array()?.iter().find_map(|block| {
        if block["type"].as_str() == Some("text") {
            block["text"].as_str().map(str::to_owned)
        } else {
            None
        }
    })
}

/// Convert an assistant content array into `AgentEvent`s.
fn assistant_events(content: &Value) -> Vec<AgentEvent> {
    let Some(blocks) = content.as_array() else {
        return vec![];
    };
    let mut events = Vec::new();
    for block in blocks {
        match block["type"].as_str() {
            Some("text") => {
                if let Some(text) = block["text"].as_str() {
                    if !text.is_empty() {
                        events.push(AgentEvent::TextDelta {
                            text: text.to_owned(),
                        });
                    }
                }
            }
            Some("thinking") => {
                if let Some(text) = block["thinking"].as_str() {
                    if !text.is_empty() {
                        events.push(AgentEvent::ReasoningDelta {
                            text: text.to_owned(),
                        });
                    }
                }
            }
            Some("toolCall") => {
                let id = block["id"].as_str().unwrap_or_default().to_owned();
                let name = block["name"].as_str().unwrap_or("tool");
                let args = &block["arguments"];
                let call = match name {
                    "bash" => ToolCall::Exec {
                        command: args["command"].as_str().unwrap_or_default().to_owned(),
                    },
                    _ => ToolCall::Unknown {
                        name: name.to_owned(),
                        input: Some(args.clone()),
                    },
                };
                events.push(AgentEvent::ToolCall { id, call });
            }
            _ => {}
        }
    }
    events
}

/// Convert a `toolResult` content array into `AgentEvent`s.
fn tool_result_events(content: &Value) -> Vec<AgentEvent> {
    let Some(blocks) = content.as_array() else {
        return vec![];
    };
    blocks
        .iter()
        .filter_map(|block| {
            let id = block["toolCallId"].as_str().unwrap_or_default().to_owned();
            let text = block["text"].as_str().map(str::to_owned);
            let is_error = block["isError"].as_bool().unwrap_or(false);
            if id.is_empty() && text.is_none() {
                return None;
            }
            Some(AgentEvent::ToolResult {
                id,
                is_error,
                output: text,
                diff: None,
            })
        })
        .collect()
}

fn push_user(messages: &mut Vec<SessionMessageEntry>, text: String, timestamp: i64) {
    let index = messages.len();
    messages.push(SessionMessageEntry {
        id: format!("pi-import-{index}"),
        role: MessageRole::User,
        parts: vec![MessagePart::Text {
            id: "t0".into(),
            text,
        }],
        created_at: timestamp,
        device_id: String::new(),
        status: Some(MessageStatus::Complete),
        continuation_of: None,
        duration_ms: None,
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    const SESSION: &str = concat!(
        r#"{"type":"session","id":"pi-123","cwd":"/work/app","timestamp":"2026-12-01T10:00:00Z"}"#,
        "\n",
        r#"{"type":"message","timestamp":"2026-12-01T10:00:01Z","message":{"role":"user","content":[{"type":"text","text":"Fix the login page"}]}}"#,
        "\n",
        r#"{"type":"message","timestamp":"2026-12-01T10:00:02Z","message":{"role":"assistant","content":[{"type":"text","text":"Looking at it."},{"type":"toolCall","id":"t1","name":"bash","arguments":{"command":"ls"}}]}}"#,
        "\n",
        r#"{"type":"message","timestamp":"2026-12-01T10:00:03Z","message":{"role":"toolResult","toolCallId":"t1","content":[{"type":"text","text":"src"}]}}"#,
        "\n",
        r#"{"type":"compaction","timestamp":"2026-12-01T10:00:04Z","summary":"\#\# Login page fix\nmore"}"#,
        "\n",
        "not json\n",
    );

    fn write_session(root: &Path) -> PathBuf {
        let dir = root.join("--work-app--");
        fs::create_dir_all(dir.join("pi-123")).unwrap();
        let path = dir.join("2026-12-01T10-00-00_pi-123.jsonl");
        fs::write(&path, SESSION).unwrap();
        path
    }

    #[test]
    fn discovers_sessions_with_their_project_title_and_cursor() {
        let tmp = tempfile::tempdir().unwrap();
        write_session(tmp.path());
        let found = discover(tmp.path());
        assert_eq!(found.len(), 1, "one session, the subagent folder skipped");
        let conversation = &found[0];
        assert_eq!(conversation.cursor, "pi-123");
        assert!(
            conversation.messages.is_empty(),
            "discovery reads metadata only"
        );
    }

    #[test]
    fn reads_full_history_and_skips_bad_rows() {
        let tmp = tempfile::tempdir().unwrap();
        let path = write_session(tmp.path());
        let conversation = read(&path, true).unwrap();
        assert_eq!(conversation.cursor, "pi-123");
        assert!(
            conversation.messages.len() >= 2,
            "user and assistant turns: {:?}",
            conversation.messages.len()
        );
    }

    #[test]
    fn a_missing_file_is_a_readable_error() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(read(&tmp.path().join("gone.jsonl"), true).is_err());
    }
}
