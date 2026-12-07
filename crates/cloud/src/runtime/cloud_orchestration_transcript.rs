//! Agent reads expose bounded visible messages, never projection keys or model state.
use crate::error::ApiError;
use serde_json::{Value, json};
use zuse_cloud_projection::{Cursor, FORMAT, TranscriptKey};

const MAX_REPLY_BYTES: usize = 64 * 1024;
const MAX_TEXT_BYTES: usize = 8 * 1024;

fn invalid() -> ApiError {
    ApiError::unavailable("cloud_orchestration_transcript_invalid")
}
fn text(value: &str, limit: usize) -> (&str, bool) {
    let mut end = value.len().min(limit);
    while !value.is_char_boundary(end) {
        end -= 1;
    }
    (&value[..end], end != value.len())
}
fn visible(entry: &Value) -> Value {
    let mut prose = String::new();
    let mut truncated = false;
    let mut pending = Value::Null;
    for part in entry["parts"].as_array().into_iter().flatten() {
        match part["kind"].as_str() {
            Some("text" | "error") => {
                let value = part[if part["kind"] == "error" {
                    "message"
                } else {
                    "text"
                }]
                .as_str()
                .unwrap_or_default();
                if !prose.is_empty() && prose.len() < MAX_TEXT_BYTES {
                    prose.push('\n');
                }
                let (value, cut) = text(value, MAX_TEXT_BYTES.saturating_sub(prose.len()));
                prose.push_str(value);
                truncated |= cut;
            }
            Some("input") if part["resolved"] != true => {
                let input = json!({"requestId":part["requestId"],"questions":part["questions"]});
                if serde_json::to_vec(&input).is_ok_and(|v| v.len() <= MAX_TEXT_BYTES) {
                    pending = input;
                } else {
                    truncated = true;
                }
            }
            _ => {}
        }
    }
    json!({"id":entry["id"],"role":entry["role"],"createdAt":entry["createdAt"],"status":entry["status"],"text":prose,"textTruncated":truncated,"pendingInput":pending})
}

pub(crate) fn decode(
    workspace: &str,
    session: &str,
    response: Value,
    page: bool,
) -> Result<Value, ApiError> {
    let envelope = &response[if page { "page" } else { "checkpoint" }];
    if envelope.is_null() {
        return Ok(json!({"messages":[],"available":false}));
    }
    let cursor: Cursor = serde_json::from_value(if page {
        envelope["cursor"].clone()
    } else {
        envelope["metadata"]["cursor"].clone()
    })
    .map_err(|_| invalid())?;
    let before = if page {
        Some(envelope["beforeSequence"].as_i64().ok_or_else(invalid)?)
    } else {
        None
    };
    let key = TranscriptKey::parse(envelope["transcriptKey"].as_str().ok_or_else(invalid)?)
        .map_err(|_| invalid())?;
    let value: Value = key
        .open(
            workspace,
            session,
            &cursor,
            before,
            envelope["ciphertext"].as_str().ok_or_else(invalid)?,
        )
        .map_err(|_| invalid())?;
    if value["schemaVersion"] != 1
        || value["payloadFormat"] != FORMAT
        || value["workspaceId"] != workspace
        || value["sessionId"] != session
        || value["cursor"] != serde_json::to_value(&cursor).map_err(|_| invalid())?
    {
        return Err(invalid());
    }
    let entries = if page {
        value["entries"].as_array()
    } else {
        value["transcript"]["reset"].as_array()
    }
    .ok_or_else(invalid)?;
    let start = entries.len().saturating_sub(64);
    let mut messages: Vec<Value> = entries[start..].iter().map(visible).collect();
    let mut truncated = start > 0;
    let mut result = json!({"workspaceId":workspace,"sessionId":session,"cursor":cursor,"olderMessageSequence":value["olderMessageSequence"],"available":true});
    loop {
        result["messages"] = json!(messages);
        result["truncated"] = json!(truncated);
        if serde_json::to_vec(&result).map_err(|_| invalid())?.len() <= MAX_REPLY_BYTES {
            return Ok(result);
        }
        if messages.is_empty() {
            return Err(invalid());
        }
        messages.remove(0);
        truncated = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sealed() -> (Value, String) {
        let encoded = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
        let key = TranscriptKey::parse(encoded).unwrap();
        let cursor = Cursor {
            epoch: "epoch".into(),
            version: 1,
        };
        let value = json!({"schemaVersion":1,"payloadFormat":FORMAT,"workspaceId":"workspace","sessionId":"session","cursor":cursor,"olderMessageSequence":null,"transcript":{"reset":[{"id":"message","role":"assistant","createdAt":1,"status":"complete","parts":[{"kind":"text","text":"visible"},{"kind":"reasoning","text":"private reasoning"},{"kind":"agentContext","state":"private state"},{"kind":"input","requestId":"question","resolved":false,"questions":[{"id":"q","question":"Visible question?"}]}]}]}});
        let upload = key
            .seal("workspace", "session", &cursor, None, &value)
            .unwrap();
        (
            json!({"checkpoint":{"metadata":{"cursor":cursor},"transcriptKey":encoded,"ciphertext":upload.ciphertext}}),
            encoded.into(),
        )
    }
    #[test]
    fn decrypted_agent_read_excludes_keys_and_hidden_state_and_preserves_input() {
        let (encrypted, key) = sealed();
        let response = decode("workspace", "session", encrypted, false).unwrap();
        assert_eq!(response["messages"][0]["text"], "visible");
        assert_eq!(
            response["messages"][0]["pendingInput"]["requestId"],
            "question"
        );
        let encoded = response.to_string();
        for secret in [
            key.as_str(),
            "private reasoning",
            "private state",
            "ciphertext",
            "transcriptKey",
        ] {
            assert!(!encoded.contains(secret));
        }
    }
    #[test]
    fn encrypted_read_cannot_be_rebound_to_another_workspace_or_session() {
        let (encrypted, _) = sealed();
        assert!(decode("other", "session", encrypted.clone(), false).is_err());
        assert!(decode("workspace", "other", encrypted, false).is_err());
    }
    #[test]
    fn visible_text_is_bounded_at_unicode_boundaries() {
        let message = visible(&json!({"parts":[{"kind":"text","text":"🦀".repeat(10_000)}]}));
        assert!(message["text"].as_str().unwrap().len() <= MAX_TEXT_BYTES);
        assert_eq!(message["textTruncated"], true);
    }
}
