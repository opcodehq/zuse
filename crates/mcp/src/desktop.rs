//! Provider-neutral desktop tools use the native harness's schemas and host policy.
use crate::ToolDef;
use serde_json::{Value, json};

pub fn definitions() -> Vec<ToolDef> {
    zuse_harness::native_tools::desktop_tool_definitions()
        .iter()
        .map(|(name, tool)| ToolDef {
            name: name.as_str(),
            description: tool.description.as_str(),
            input_schema: tool.parameters.clone(),
        })
        .collect()
}

/// Restore MCP content from the native pool without turning screenshots into text.
pub fn result(value: &Value) -> Value {
    let content = if value["type"] == "mixed" {
        value["parts"]
            .as_array()
            .map(|parts| {
                parts.iter().map(|part| {
            if part["type"] == "file" {
                json!({"type":"image","mimeType":part["mediaType"],"data":part["data"]["data"]})
            } else { part.clone() }
        }).collect::<Vec<_>>()
            })
            .unwrap_or_default()
    } else {
        let text = value.as_str().unwrap_or_default();
        let decoded: Value = serde_json::from_str(text).unwrap_or(Value::Null);
        decoded["content"]
            .as_array()
            .cloned()
            .unwrap_or_else(|| vec![json!({"type":"text","text":text})])
    };
    json!({"content":content,"isError":false})
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn the_authorized_names_are_exactly_the_tools_offered() {
        let offered: Vec<_> = definitions().iter().map(|tool| tool.name).collect();
        assert_eq!(offered, zuse_protocol::desktop::TOOLS);
    }
    #[test]
    fn desktop_text_results_remain_mcp_content() {
        let value =
            json!(json!({"content":[{"type":"text","text":"permission status"}]}).to_string());
        assert_eq!(result(&value)["content"][0]["text"], "permission status");
        assert_eq!(result(&json!("plain"))["content"][0]["text"], "plain");
    }
}
