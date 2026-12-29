//! The page behind a `ui://` address.
use crate::{Domains, Error};
use serde::{Deserialize, Serialize};
use serde_json::Value;

const MAX_HTML_BYTES: usize = 5 * 1024 * 1024;

/// An HTML page and what it asked for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Resource {
    pub html: String,
    #[serde(default)]
    pub domains: Domains,
    /// The page draws no edge of its own and wants the host's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub border: Option<bool>,
}

impl Resource {
    /// Read the reply to `resources/read` for `uri`.
    pub fn from_contents(uri: &str, reply: &Value) -> Result<Self, Error> {
        let content = reply["contents"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|content| content["uri"] == uri && is_page(&content["mimeType"]))
            .ok_or(Error::NoPage)?;
        let html = match (&content["text"], &content["blob"]) {
            (Value::String(html), _) => html.clone(),
            (_, Value::String(blob)) => {
                // Up to two of these bytes are padding.
                if blob.len() / 4 * 3 > MAX_HTML_BYTES + 2 {
                    return Err(Error::TooLarge);
                }
                decode_base64(blob)
                    .and_then(|bytes| String::from_utf8(bytes).ok())
                    .ok_or(Error::NoPage)?
            }
            _ => return Err(Error::NoPage),
        };
        if html.len() > MAX_HTML_BYTES {
            return Err(Error::TooLarge);
        }
        if html.trim().is_empty() {
            return Err(Error::NoPage);
        }
        let ui = &content["_meta"]["ui"];
        Ok(Self {
            html,
            domains: Domains::from_meta(&ui["csp"]),
            border: ui["prefersBorder"].as_bool(),
        })
    }
}

/// `text/html;profile=mcp-app`, however the server spaces and cases it.
fn is_page(mime: &Value) -> bool {
    let mime: String = mime
        .as_str()
        .unwrap_or_default()
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '"')
        .collect();
    mime.eq_ignore_ascii_case(crate::MIME_TYPE)
}

fn decode_base64(text: &str) -> Option<Vec<u8>> {
    use base64::Engine as _;
    base64::engine::general_purpose::STANDARD.decode(text).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const URI: &str = "ui://board/view.html";

    fn read(content: Value) -> Result<Resource, Error> {
        Resource::from_contents(URI, &json!({ "contents": [content] }))
    }

    #[test]
    fn reads_the_page_and_its_origins() {
        let page = read(json!({
            "uri": URI,
            "mimeType": "text/html; profile=\"mcp-app\"",
            "text": "<p>Board</p>",
            "_meta": { "ui": {
                "prefersBorder": false,
                "csp": { "resourceDomains": ["https://cdn.example.com", "http://10.0.0.1"] },
            }},
        }))
        .unwrap();
        assert_eq!(page.html, "<p>Board</p>");
        assert_eq!(page.border, Some(false));
        assert_eq!(page.domains.resource, ["https://cdn.example.com"]);
    }

    #[test]
    fn reads_an_encoded_page() {
        let page =
            read(json!({ "uri": URI, "mimeType": crate::MIME_TYPE, "blob": "PHA+SGk8L3A+" }));
        assert_eq!(page.unwrap().html, "<p>Hi</p>");
    }

    #[test]
    fn anything_else_shows_the_plain_result() {
        let page = |mime: &str, uri: &str, text: &str| {
            read(json!({ "uri": uri, "mimeType": mime, "text": text })).unwrap_err()
        };
        assert_eq!(page("text/html", URI, "<p>"), Error::NoPage);
        assert_eq!(page(crate::MIME_TYPE, "ui://other", "<p>"), Error::NoPage);
        assert_eq!(page(crate::MIME_TYPE, URI, "  "), Error::NoPage);
        assert_eq!(
            page(crate::MIME_TYPE, URI, &"x".repeat(MAX_HTML_BYTES + 1)),
            Error::TooLarge
        );
        assert_eq!(
            Resource::from_contents(URI, &json!({ "error": "gone" })),
            Err(Error::NoPage)
        );
    }
}
