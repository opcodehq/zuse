//! One finished tool call with its page, kept on the computer that ran it.
use crate::{Error, Resource, Tool, result, tool};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The page's limit plus room for a large result.
pub const MAX_SNAPSHOT_BYTES: usize = 9 * 1024 * 1024;

/// Everything needed to show a view again without its server.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    /// The server's name in the agent's settings.
    pub server: String,
    pub tool: String,
    pub title: String,
    /// The tool's definition, which a page may ask for.
    pub definition: Value,
    pub arguments: Value,
    /// The result as the standard shapes it.
    pub result: Value,
    #[serde(flatten)]
    pub page: Resource,
    /// Policy for the page, ready for the shell.
    pub policy: String,
}

impl Snapshot {
    pub fn new(
        server: String,
        called: &Tool,
        definition: Value,
        arguments: Option<Value>,
        reported: &Value,
        page: Resource,
    ) -> Self {
        Self {
            server,
            tool: called.name.clone(),
            title: called.title.clone(),
            definition: tool::standard(&definition),
            arguments: arguments
                .filter(Value::is_object)
                .unwrap_or_else(|| serde_json::json!({})),
            result: result::standard(reported),
            policy: page.domains.content_security_policy(),
            page,
        }
    }

    pub fn encode(&self) -> Result<String, Error> {
        let text = serde_json::to_string(self).map_err(|_| Error::Unreadable)?;
        if text.len() > MAX_SNAPSHOT_BYTES {
            return Err(Error::TooLarge);
        }
        Ok(text)
    }

    /// Read a kept view. Its origins and policy are worked out again, so a file
    /// changed on disk can't widen what the page reaches.
    pub fn decode(text: &str) -> Result<Self, Error> {
        let mut snapshot: Self = serde_json::from_str(text).map_err(|_| Error::Unreadable)?;
        snapshot.page.domains = snapshot.page.domains.checked();
        snapshot.policy = snapshot.page.domains.content_security_policy();
        Ok(snapshot)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn snapshot() -> Snapshot {
        let definition = json!({ "name": "show", "inputSchema": { "type": "object" } });
        let page = Resource::from_contents(
            "ui://a",
            &json!({ "contents": [{
                "uri": "ui://a", "mimeType": crate::MIME_TYPE, "text": "<p>",
                "_meta": { "ui": { "csp": { "connectDomains": ["https://api.example.com"] } } },
            }]}),
        )
        .unwrap();
        Snapshot::new(
            "board".into(),
            &Tool::from_definition(&definition).unwrap(),
            definition,
            None,
            &json!({ "content": [{ "type": "text", "text": "ok" }], "structuredContent": null }),
            page,
        )
    }

    #[test]
    fn a_kept_view_opens_unchanged() {
        let kept = snapshot();
        assert_eq!(Snapshot::decode(&kept.encode().unwrap()), Ok(kept));
    }

    #[test]
    fn an_edited_file_cannot_reach_further() {
        let mut value: Value = serde_json::from_str(&snapshot().encode().unwrap()).unwrap();
        value["policy"] = json!("default-src *");
        value["domains"]["connect"] = json!(["https://api.example.com", "http://127.0.0.1"]);
        assert_eq!(Snapshot::decode(&value.to_string()), Ok(snapshot()));
        assert_eq!(Snapshot::decode("{}"), Err(Error::Unreadable));
    }

    #[test]
    fn a_huge_result_keeps_the_plain_one() {
        let mut kept = snapshot();
        kept.result = json!({ "content": "x".repeat(MAX_SNAPSHOT_BYTES) });
        assert_eq!(kept.encode(), Err(Error::TooLarge));
    }
}
