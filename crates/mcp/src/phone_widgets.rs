//! The tool that makes widgets for the Home Screen of the user's phone.

use crate::tools::ToolDef;
use crate::zuse::Zuse;
use anyhow::Context;
use serde::Deserialize;
use serde_json::{Value, json};
use zuse_protocol::phone_widgets::{
    MAX_BUTTON, MAX_ITEMS, MAX_LIST, MAX_ROW, MAX_TEXT, MAX_TITLE, SaveWidget, WidgetItem,
};
use zuse_rpc::methods;

pub const NAME: &str = "phone_widget";

pub fn definition() -> ToolDef {
    ToolDef {
        name: NAME,
        description: "Make, change, list or delete widgets for the Home Screen of the user's phone. save shows the widget as a card in this chat; the user adds it from the Zuse app on their phone. With the id of a widget, save replaces its title and items. A widget holds fixed text: it changes only when you save it again, and the phone takes the change over when Zuse is open there. To keep one current, save an automation whose prompt names the widget's id. Items are drawn top to bottom and a small widget may show only the first number or gauge, so what matters most comes first. A button opens its https link, or this chat without one; a list item can have a link too. Nothing on a widget runs code or sends a message. delete removes it from the user's phone as well.",
        input_schema: schema(),
    }
}

fn schema() -> Value {
    let text = |most: usize, about: &str| json!({"type":"string","minLength":1,"maxLength":most,"description":about});
    let link = json!({"type":"string","description":"A whole https address."});
    let tone = json!({"type":"string","enum":["neutral","good","warn","bad"]});
    json!({"type":"object","additionalProperties":false,"required":["action"],"properties":{
        "action":{"type":"string","enum":["save","list","delete"]},
        "id":{"type":"string","description":"For save: the widget to replace; leave out to make one. For delete: required."},
        "title":text(MAX_TITLE, "For save."),
        "items":{"type":"array","minItems":1,"maxItems":MAX_ITEMS,"description":"For save. Each type uses only its own fields. text: text, style, tone. number: value, label, tone. gauge: label, value, text, tone. list: items. button: label, link. row: items side by side; text, number, gauge and button only.","items":{
            "type":"object","additionalProperties":false,"required":["type"],"properties":{
                "type":{"type":"string","enum":["text","number","gauge","list","button","row"]},
                "text":text(MAX_TEXT, "For a gauge: shown instead of the percentage."),
                "style":{"type":"string","enum":["title","body","caption"]},
                "value":{"type":["string","number"],"description":"number: a short text such as \"12\" or \"$4.2k\". gauge: a number from 0 to 1."},
                "label":text(MAX_TEXT, &format!("At most {MAX_BUTTON} characters on a button.")),
                "link":link,
                "tone":tone,
                "items":{"type":"array","minItems":1,"maxItems":MAX_LIST,"description":format!("list: up to {MAX_LIST} of {{text, detail, done, link, tone}}; done draws a checkbox. row: up to {MAX_ROW} items."),"items":{"type":"object"}}
            }
        }}
    }})
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "lowercase")]
enum Args {
    Save {
        id: Option<String>,
        title: String,
        items: Value,
    },
    List {},
    Delete {
        id: String,
    },
}

pub async fn call(zuse: &Zuse, args: Value) -> anyhow::Result<Value> {
    let chat_id = zuse
        .origin()
        .chat_id
        .clone()
        .context("phone_widget only works from an agent Zuse launched in a chat")?;
    match serde_json::from_value(args)? {
        Args::Save { id, title, items } => {
            // Checked here first: the engine checks again.
            let save = SaveWidget {
                chat_id,
                id,
                title,
                items: read_items(items)?,
            };
            save.check().map_err(anyhow::Error::msg)?;
            let widget = zuse
                .call_once(methods::SAVE_PHONE_WIDGET, serde_json::to_value(&save)?)
                .await?;
            Ok(json!({
                "id": widget["id"],
                "message": "Shown in the chat, with how to add it to the Home Screen. Don't restate it.",
            }))
        }
        Args::List {} => zuse.call(methods::LIST_PHONE_WIDGETS, json!({})).await,
        Args::Delete { id } => {
            zuse.call(methods::DELETE_PHONE_WIDGET, json!({"id": id}))
                .await?;
            Ok(json!({"deleted": id}))
        }
    }
}

/// The items, or what the agent has to change. Fields no item of that type
/// has would be lost without a word, so they are refused.
fn read_items(items: Value) -> anyhow::Result<Vec<WidgetItem>> {
    let list = items.as_array().context("items must be a list.")?;
    list.iter()
        .enumerate()
        .map(|(index, item)| {
            let place = || format!("Item {}", index + 1);
            let read: WidgetItem = serde_json::from_value(item.clone()).with_context(place)?;
            if read != WidgetItem::Unknown
                && let Some(field) = lost_field(item, &serde_json::to_value(&read)?)
            {
                return Err(anyhow::anyhow!("It has no field \"{field}\".")).with_context(place);
            }
            Ok(read)
        })
        .collect()
}

/// A field of `given` that `read` left out, other than one with nothing in it
/// or a default.
fn lost_field(given: &Value, read: &Value) -> Option<String> {
    match (given, read) {
        (Value::Object(given), Value::Object(read)) => {
            given
                .iter()
                .find_map(|(field, value)| match read.get(field) {
                    Some(kept) => lost_field(value, kept),
                    None if value.is_null() || matches!(field.as_str(), "style" | "tone") => None,
                    None => Some(field.clone()),
                })
        }
        (Value::Array(given), Value::Array(read)) => given
            .iter()
            .zip(read)
            .find_map(|(given, read)| lost_field(given, read)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn items_are_read_as_the_schema_describes_them() {
        let items = read_items(json!([
            {"type": "number", "value": "3", "label": "Open", "tone": "neutral"},
            {"type": "list", "items": [{"text": "Fix the login page", "done": false, "detail": null}]},
        ]))
        .unwrap();
        assert_eq!(items.len(), 2);
    }

    #[test]
    fn a_field_that_would_be_lost_is_named() {
        let problem = |items: Value| format!("{:#}", read_items(items).unwrap_err());
        assert_eq!(
            problem(json!([
                {"type": "text", "text": "a"},
                {"type": "button", "label": "Open", "url": "https://example.com"},
            ])),
            "Item 2: It has no field \"url\"."
        );
        assert_eq!(
            problem(json!([{"type": "list", "items": [{"text": "a", "checked": true}]}])),
            "Item 1: It has no field \"checked\"."
        );
        assert!(
            problem(json!([{"type": "number", "value": 3, "label": "Open"}])).contains("string")
        );
    }
}
