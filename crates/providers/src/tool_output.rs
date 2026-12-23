//! Recognized text results are capped before entering provider events.
use serde_json::Value;
use zuse_protocol::AgentEvent;
use zuse_protocol::turn_evidence::RESULT_IMAGE;
const LIMIT: usize = 256 * 1024;
pub(crate) fn text(value: &Value) -> Option<String> {
    let joined = match value {
        Value::String(text) => text.clone(),
        Value::Array(parts) => parts
            .iter()
            .filter_map(|part| {
                (part["type"] == "text")
                    .then(|| part["text"].as_str())
                    .flatten()
            })
            .collect::<Vec<_>>()
            .join("\n"),
        Value::Object(object) => {
            if let Some(content) = object.get("content").and_then(text) {
                return Some(content);
            }
            if let Some(message) = object.get("message").and_then(Value::as_str) {
                return text(&Value::String(message.into()));
            }
            if let Some(structured) = object.get("structuredContent").filter(|v| !v.is_null()) {
                serde_json::to_string_pretty(structured).ok()?
            } else {
                return None;
            }
        }
        _ => return None,
    };
    if joined.trim().is_empty() {
        return None;
    }
    let mut end = LIMIT.min(joined.len());
    while !joined.is_char_boundary(end) {
        end -= 1;
    }
    Some(if end < joined.len() {
        format!("{}\n[Output truncated at 256 KiB.]", &joined[..end])
    } else {
        joined
    })
}

const MAX_IMAGES: usize = 4;
const IMAGE_LIMIT: usize = 32 * 1024 * 1024;

/// Pictures a tool returned in its result, such as a browser or simulator
/// screenshot, as events belonging to that call. `generated` pictures are
/// what the call was for; without them it failed.
pub(crate) fn images(id: &str, generated: bool, result: &Value) -> Vec<AgentEvent> {
    let content = match result {
        Value::Object(object) => object.get("content").unwrap_or(&Value::Null),
        other => other,
    };
    let mark = if generated { ":image" } else { RESULT_IMAGE };
    let mut remaining = IMAGE_LIMIT;
    content
        .as_array()
        .into_iter()
        .flatten()
        .filter(|block| block["type"] == "image")
        .filter_map(|block| {
            // A model API's shape, then the tool protocol's own.
            let source = &block["source"];
            let data = source["data"].as_str().or(block["data"].as_str())?;
            let mime = source["media_type"]
                .as_str()
                .or(block["mimeType"].as_str())?;
            let known = matches!(
                mime,
                "image/png" | "image/jpeg" | "image/webp" | "image/gif"
            );
            if !known || data.is_empty() || data.len() > remaining {
                return None;
            }
            remaining -= data.len();
            Some((data.to_owned(), mime.to_owned()))
        })
        .take(MAX_IMAGES)
        .enumerate()
        .map(
            |(index, (data, mime_type))| AgentEvent::GeneratedImageData {
                id: if index == 0 {
                    format!("{id}{mark}")
                } else {
                    format!("{id}{mark}:{index}")
                },
                data,
                mime_type,
            },
        )
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_tool_result_yields_its_pictures_in_either_shape() {
        let content = json!([
            {"type": "text", "text": "Captured"},
            {"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": "aaaa"}},
            {"type": "image", "mimeType": "image/jpeg", "data": "bbbb"},
            {"type": "image", "mimeType": "image/svg+xml", "data": "cccc"},
        ]);
        let ids = |value: &Value| {
            images("call", false, value)
                .into_iter()
                .map(|event| match event {
                    AgentEvent::GeneratedImageData { id, data, .. } => (id, data),
                    other => panic!("unexpected {other:?}"),
                })
                .collect::<Vec<_>>()
        };
        let expected = vec![
            ("call:image-result".to_owned(), "aaaa".to_owned()),
            ("call:image-result:1".to_owned(), "bbbb".to_owned()),
        ];
        assert_eq!(ids(&content), expected);
        assert_eq!(ids(&json!({"content": content})), expected);
        assert!(ids(&json!("plain text")).is_empty());
    }
}
