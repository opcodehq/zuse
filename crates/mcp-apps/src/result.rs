//! Tool results in the exact shape a page's SDK accepts.
use serde_json::{Map, Value, json};

/// Rebuild what an agent reported as a standard `tools/call` result.
///
/// Page SDKs check a result strictly and drop all of it over one odd field, so
/// this leaves out empty fields and kinds of content the standard doesn't
/// have, and turns an agent's own image blocks back into the standard's. Text
/// an agent added about where it saved a file on this computer goes too.
pub fn standard(reported: &Value) -> Value {
    let mut result = Map::new();
    let content = match &reported["content"] {
        Value::String(text) => vec![json!({ "type": "text", "text": text })],
        Value::Array(blocks) => blocks.iter().filter_map(block).collect(),
        _ => Vec::new(),
    };
    result.insert("content".into(), Value::Array(content));
    for key in ["structuredContent", "_meta"] {
        if reported[key].is_object() {
            result.insert(key.into(), reported[key].clone());
        }
    }
    if reported["isError"] == true {
        result.insert("isError".into(), Value::Bool(true));
    }
    Value::Object(result)
}

fn block(reported: &Value) -> Option<Value> {
    let kind = reported["type"].as_str()?;
    let source = &reported["source"];
    if kind == "image" && source["type"] == "base64" {
        return Some(json!({
            "type": "image",
            "data": source["data"].as_str()?,
            "mimeType": source["media_type"].as_str()?,
        }));
    }
    let required: &[&str] = match kind {
        "text" => &["text"],
        "image" | "audio" => &["data", "mimeType"],
        "resource_link" => &["uri", "name"],
        "resource" if reported["resource"].is_object() => &[],
        _ => return None,
    };
    if !required.iter().all(|key| reported[*key].is_string()) || names_a_saved_file(reported) {
        return None;
    }
    let kept = reported
        .as_object()?
        .iter()
        .filter(|(_, value)| !value.is_null())
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect();
    Some(Value::Object(kept))
}

fn names_a_saved_file(block: &Value) -> bool {
    block["text"]
        .as_str()
        .is_some_and(|text| text.starts_with("[Image: source: "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_standard_result_passes_through() {
        let result = json!({
            "content": [
                { "type": "text", "text": "3 open" },
                { "type": "resource_link", "uri": "ui://a", "name": "a" },
            ],
            "structuredContent": { "open": 3 },
            "_meta": { "page": 2 },
        });
        assert_eq!(standard(&result), result);
    }

    #[test]
    fn empty_and_unknown_parts_are_left_out() {
        let reported = json!({
            "content": [
                { "type": "text", "text": "ok", "annotations": null },
                { "type": "tool_reference", "name": "x" },
                { "type": "image", "data": null, "mimeType": "image/png" },
                "stray",
            ],
            "structuredContent": null,
            "_meta": null,
            "isError": false,
        });
        assert_eq!(
            standard(&reported),
            json!({ "content": [{ "type": "text", "text": "ok" }] })
        );
    }

    #[test]
    fn an_agents_own_blocks_become_standard_ones() {
        let reported = json!({ "content": [
            { "type": "image", "source": { "type": "base64", "media_type": "image/png", "data": "AAAA" } },
            { "type": "text", "text": "[Image: source: /tmp/shot.png]" },
        ]});
        assert_eq!(
            standard(&reported)["content"],
            json!([{ "type": "image", "data": "AAAA", "mimeType": "image/png" }])
        );
        assert_eq!(
            standard(&json!({ "content": "plain" }))["content"],
            json!([{ "type": "text", "text": "plain" }])
        );
        assert_eq!(standard(&json!(null)), json!({ "content": [] }));
    }
}
