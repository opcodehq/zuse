//! Widgets agents make for the Home Screen of a phone.
//!
//! A widget is a described layout, never code: each client draws the same
//! few kinds of items with its own controls. The computer whose agent saved
//! it keeps it, the chat shows it as a card, and phones copy the ones a
//! person adds. Readers skip items of a kind they don't know.
use serde::{Deserialize, Serialize};

/// Widgets one computer keeps.
pub const MAX_WIDGETS: usize = 50;
pub const MAX_TITLE: usize = 60;
pub const MAX_ITEMS: usize = 12;
pub const MAX_ROW: usize = 4;
pub const MAX_LIST: usize = 8;
pub const MAX_TEXT: usize = 200;
pub const MAX_BUTTON: usize = 40;
const MAX_LINK: usize = 2_000;
/// One widget as JSON.
pub const MAX_BYTES: usize = 8 * 1024;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PhoneWidget {
    pub id: String,
    pub title: String,
    pub items: Vec<WidgetItem>,
    /// The chat that last saved it. Tapping the widget opens it.
    pub chat_id: String,
    /// Milliseconds since 1970. A later save always has a later time.
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum WidgetItem {
    Text {
        text: String,
        #[serde(default, skip_serializing_if = "is_default")]
        style: TextStyle,
        #[serde(default, skip_serializing_if = "is_default")]
        tone: Tone,
    },
    /// A large value with what it counts below it.
    Number {
        value: String,
        label: String,
        #[serde(default, skip_serializing_if = "is_default")]
        tone: Tone,
    },
    Gauge {
        label: String,
        /// From 0 to 1.
        value: f64,
        /// Shown instead of the percentage.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text: Option<String>,
        #[serde(default, skip_serializing_if = "is_default")]
        tone: Tone,
    },
    List {
        items: Vec<ListItem>,
    },
    Button {
        label: String,
        /// Without one it opens the chat.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        link: Option<String>,
    },
    /// Side by side, in equal widths. Holds no lists and no rows.
    Row {
        items: Vec<WidgetItem>,
    },
    /// Of a kind a newer Zuse added.
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ListItem {
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// Draws a checkbox.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub done: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link: Option<String>,
    #[serde(default, skip_serializing_if = "is_default")]
    pub tone: Tone,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TextStyle {
    Title,
    Caption,
    #[default]
    #[serde(other)]
    Body,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Tone {
    Good,
    Warn,
    Bad,
    #[default]
    #[serde(other)]
    Neutral,
}

fn is_default<T: Default + PartialEq>(value: &T) -> bool {
    *value == T::default()
}

/// Saves a widget from a running turn, which shows it in its chat.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveWidget {
    pub chat_id: String,
    /// Replaces that widget, also when another computer made it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    pub title: String,
    pub items: Vec<WidgetItem>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeleteWidget {
    pub id: String,
}

/// A computer's widgets, the last saved first.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct WidgetList {
    pub widgets: Vec<PhoneWidget>,
}

impl SaveWidget {
    /// The first thing wrong with it, in words an agent can act on.
    pub fn check(&self) -> Result<(), String> {
        if self.id.as_deref().is_some_and(|id| !valid_id(id)) {
            return Err("Not a widget id. Leave it out to make a new widget.".into());
        }
        check_text("The title", &self.title, MAX_TITLE)?;
        check_count("A widget", self.items.len(), 1, MAX_ITEMS)?;
        for (index, item) in self.items.iter().enumerate() {
            item.check(false)
                .map_err(|problem| format!("Item {}: {problem}", index + 1))?;
        }
        let bytes = serde_json::to_vec(self).map_or(usize::MAX, |json| json.len());
        if bytes > MAX_BYTES {
            return Err(format!(
                "The widget takes {bytes} bytes, more than {MAX_BYTES}. Shorten it."
            ));
        }
        Ok(())
    }
}

/// As the engine makes them: `widget-` and a UUID.
pub fn valid_id(id: &str) -> bool {
    id.strip_prefix("widget-")
        .is_some_and(|rest| uuid::Uuid::parse_str(rest).is_ok())
}

/// Links open in a browser: nothing else a phone could be asked to open.
pub fn valid_link(link: &str) -> bool {
    link.len() <= MAX_LINK
        && url::Url::parse(link)
            .is_ok_and(|url| url.scheme() == "https" && url.host_str().is_some())
}

impl WidgetItem {
    fn check(&self, in_row: bool) -> Result<(), String> {
        match self {
            Self::Text { text, .. } => check_text("Its text", text, MAX_TEXT),
            Self::Number { value, label, .. } => {
                check_text("Its value", value, MAX_BUTTON)?;
                check_text("Its label", label, MAX_TEXT)
            }
            Self::Gauge {
                label, value, text, ..
            } => {
                check_text("Its label", label, MAX_TEXT)?;
                if !(0. ..=1.).contains(value) {
                    return Err(format!("A gauge goes from 0 to 1, not {value}."));
                }
                text.as_deref()
                    .map_or(Ok(()), |text| check_text("Its text", text, MAX_BUTTON))
            }
            Self::Button { label, link } => {
                check_text("Its label", label, MAX_BUTTON)?;
                check_link(link.as_deref())
            }
            Self::List { .. } | Self::Row { .. } if in_row => {
                Err("A row holds text, numbers, gauges and buttons only.".into())
            }
            Self::List { items } => {
                check_count("A list", items.len(), 1, MAX_LIST)?;
                items.iter().try_for_each(|item| {
                    check_text("A list item's text", &item.text, MAX_TEXT)?;
                    if let Some(detail) = &item.detail {
                        check_text("A list item's detail", detail, MAX_TEXT)?;
                    }
                    check_link(item.link.as_deref())
                })
            }
            Self::Row { items } => {
                check_count("A row", items.len(), 1, MAX_ROW)?;
                items.iter().try_for_each(|item| item.check(true))
            }
            Self::Unknown => {
                Err("Unknown type. Use text, number, gauge, list, button or row.".into())
            }
        }
    }
}

fn check_text(what: &str, text: &str, most: usize) -> Result<(), String> {
    let length = text.chars().count();
    if text.trim().is_empty() {
        Err(format!("{what} is empty."))
    } else if length > most {
        Err(format!("{what} has {length} characters, more than {most}."))
    } else if text.chars().any(char::is_control) {
        Err(format!("{what} must be one line."))
    } else {
        Ok(())
    }
}

fn check_count(what: &str, count: usize, least: usize, most: usize) -> Result<(), String> {
    if (least..=most).contains(&count) {
        Ok(())
    } else {
        Err(format!(
            "{what} holds {least} to {most} items, not {count}."
        ))
    }
}

fn check_link(link: Option<&str>) -> Result<(), String> {
    match link {
        Some(link) if !valid_link(link) => Err("Links must be whole https addresses.".into()),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn widget(items: serde_json::Value) -> SaveWidget {
        serde_json::from_value(json!({"chatId": "chat", "title": "Pull requests", "items": items}))
            .unwrap()
    }

    fn problem(items: serde_json::Value) -> String {
        widget(items).check().unwrap_err()
    }

    #[test]
    fn every_kind_of_item_survives_the_trip() {
        let items = json!([
            {"type": "text", "text": "This week", "style": "title"},
            {"type": "row", "items": [
                {"type": "number", "value": "3", "label": "Open", "tone": "good"},
                {"type": "gauge", "label": "Tests", "value": 0.75, "text": "3 of 4"},
            ]},
            {"type": "list", "items": [
                {"text": "Fix the login page", "detail": "Checks failed", "link": "https://example.com/1", "tone": "bad"},
                {"text": "Update the docs", "done": true},
            ]},
            {"type": "button", "label": "Open all", "link": "https://example.com"},
            {"type": "button", "label": "Ask for more"},
        ]);
        let widget = widget(items.clone());
        widget.check().unwrap();
        assert_eq!(serde_json::to_value(&widget.items).unwrap(), items);
    }

    #[test]
    fn a_reader_keeps_what_it_knows_of_a_newer_widget() {
        let widget = widget(json!([
            {"type": "map", "places": [1, 2]},
            {"type": "text", "text": "Known", "tone": "sparkling", "glow": true},
        ]));
        assert_eq!(widget.items[0], WidgetItem::Unknown);
        assert_eq!(
            widget.items[1],
            WidgetItem::Text {
                text: "Known".into(),
                style: TextStyle::Body,
                tone: Tone::Neutral
            }
        );
    }

    #[test]
    fn an_agent_hears_what_to_change() {
        let text = |text: &str| json!({"type": "text", "text": text});
        for (items, words) in [
            (json!([]), "1 to 12 items"),
            (json!(vec![text("a"); 13]), "not 13"),
            (json!([text("ok"), text(" ")]), "Item 2: Its text is empty"),
            (json!([text("two\nlines")]), "one line"),
            (json!([text(&"a".repeat(201))]), "201 characters"),
            (
                json!([{"type": "gauge", "label": "Disk", "value": 72}]),
                "0 to 1, not 72",
            ),
            (json!([{"type": "map"}]), "Unknown type"),
            (
                json!([{"type": "row", "items": [{"type": "list", "items": []}]}]),
                "A row holds",
            ),
            (json!([{"type": "list", "items": []}]), "A list holds"),
            (
                json!([{"type": "button", "label": "Go", "link": "http://example.com"}]),
                "https",
            ),
            (
                json!([{"type": "list", "items": [{"text": "a", "link": "tel:112"}]}]),
                "https",
            ),
        ] {
            let problem = problem(items);
            assert!(problem.contains(words), "{problem:?} should say {words:?}");
        }
        let long = json!({"type": "text", "text": "é".repeat(200)});
        let list = json!({"type": "list", "items": vec![json!({"text": "é".repeat(200)}); 8]});
        assert!(problem(json!([list, list, list, long])).contains("bytes"));
    }

    #[test]
    fn only_ids_the_engine_makes_are_replaced() {
        let mut save = widget(json!([{"type": "text", "text": "a"}]));
        for (id, fine) in [
            ("widget-018f3f3e-9a7b-7c3e-8f51-1f2d3c4b5a69", true),
            ("my widget", false),
            ("widget-../../etc", false),
        ] {
            save.id = Some(id.into());
            assert_eq!(save.check().is_ok(), fine, "{id}");
        }
    }
}
