//! What an MCP tool's definition says about its view.
use serde_json::Value;

/// A tool as its server lists it.
#[derive(Debug, Clone, PartialEq)]
pub struct Tool {
    pub name: String,
    pub title: String,
    /// The tool only reads. Servers say so themselves; without it a call
    /// counts as one that changes something.
    pub read_only: bool,
    /// The server says the tool may delete or overwrite.
    pub destructive: bool,
    /// The `ui://` page showing this tool's results.
    pub view: Option<String>,
    /// The tool may be called from a view.
    pub callable_by_view: bool,
}

impl Tool {
    /// Read a `tools/list` entry. `None` when it has no name.
    pub fn from_definition(definition: &Value) -> Option<Self> {
        let name = text(&definition["name"])?;
        let annotations = &definition["annotations"];
        let ui = &definition["_meta"]["ui"];
        let view = ui["resourceUri"]
            .as_str()
            // The name used before the standard settled on `ui`.
            .or_else(|| definition["_meta"]["ui/resourceUri"].as_str())
            .filter(|uri| uri.starts_with("ui://") && uri.len() <= 2048)
            .map(str::to_owned);
        Some(Self {
            title: text(&definition["title"])
                .or_else(|| text(&annotations["title"]))
                .unwrap_or_else(|| name.clone()),
            read_only: annotations["readOnlyHint"] == true || annotations["readOnly"] == true,
            destructive: annotations["destructiveHint"] == true,
            view,
            // Without a list, both the model and the view may call it.
            callable_by_view: ui["visibility"]
                .as_array()
                .is_none_or(|who| who.iter().any(|who| who == "app")),
            name,
        })
    }
}

fn text(value: &Value) -> Option<String> {
    let text = value.as_str()?.trim();
    (!text.is_empty()).then(|| text.chars().take(200).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reads_the_view_and_who_may_call_the_tool() {
        let tool = Tool::from_definition(&json!({
            "name": "show_board",
            "title": "Show the board",
            "annotations": { "readOnlyHint": true, "destructiveHint": false },
            "_meta": { "ui": { "resourceUri": "ui://board/view.html", "visibility": ["model"] } },
        }))
        .unwrap();
        assert_eq!(tool.view.as_deref(), Some("ui://board/view.html"));
        assert_eq!(tool.title, "Show the board");
        assert!(tool.read_only);
        assert!(!tool.callable_by_view);
    }

    #[test]
    fn a_bare_tool_changes_things_and_has_no_view() {
        let tool = Tool::from_definition(&json!({ "name": "save" })).unwrap();
        assert_eq!(
            tool,
            Tool {
                name: "save".into(),
                title: "save".into(),
                read_only: false,
                destructive: false,
                view: None,
                callable_by_view: true,
            }
        );
        assert_eq!(Tool::from_definition(&json!({ "title": "Nameless" })), None);
    }

    #[test]
    fn older_servers_name_the_view_flat() {
        let tool = |uri: &str| {
            Tool::from_definition(&json!({ "name": "t", "_meta": { "ui/resourceUri": uri } }))
                .unwrap()
                .view
        };
        assert_eq!(tool("ui://a/b").as_deref(), Some("ui://a/b"));
        assert_eq!(tool("https://example.com/page"), None);
    }
}
