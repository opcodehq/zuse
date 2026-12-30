//! Prompt accounting and compaction boundaries preserve complete tool exchanges.
use crate::{Compaction, Message, Messages, Role, Trim};
use serde::Serialize;
use serde_json::{Map, Value, json};
use std::{borrow::Cow, io};

pub fn render(history: &[Message], checkpoint: Option<&Compaction>, trim: Trim) -> Messages {
    context(history, checkpoint, trim)
        .map(Cow::into_owned)
        .collect()
}

// Rendering and accounting must retain exactly the same context. Borrow the
// history for accounting; model requests share the immutable message contents.
fn context<'a>(
    history: &'a [Message],
    checkpoint: Option<&Compaction>,
    trim: Trim,
) -> impl Iterator<Item = Cow<'a, Message>> {
    let split = checkpoint.map_or(0, |c| c.covered.min(history.len()));
    let mut covered = history[..split].iter();
    let task = covered.find(|m| m.role == Role::User);
    // Kept word for word, the first task needs the note if its turn was stopped.
    let called_off = covered
        .find(|m| m.is_called_off() || m.is_answer())
        .filter(|m| m.is_called_off());
    let summary = checkpoint.map(|c| {
        Message::text(
            Role::User,
            format!("Durable context summary:\n{}", c.summary),
        )
    });
    history[..split]
        .iter()
        .filter(|m| m.role == Role::System)
        .chain(task)
        .chain(called_off)
        .map(Cow::Borrowed)
        .chain(summary.map(Cow::Owned))
        .chain(
            history[split..]
                .iter()
                .enumerate()
                .map(move |(i, m)| trimmed(m, split + i, trim)),
        )
}

pub fn estimate_context(history: &[Message], checkpoint: Option<&Compaction>, trim: Trim) -> u64 {
    context(history, checkpoint, trim)
        .map(|m| estimate_message(&m))
        .sum()
}
pub fn boundary(history: &[Message]) -> usize {
    history
        .iter()
        .enumerate()
        .rev()
        .filter(|(_, m)| m.role == Role::User || m.role == Role::Assistant)
        .nth(1)
        .map_or(0, |(i, _)| i)
}
pub fn complete_prefix(history: &[Message]) -> Messages {
    let end = history
        .iter()
        .rposition(|message| message.has_tool_calls())
        .unwrap_or(history.len());
    history[..end].to_vec()
}
pub struct Limits {
    pub window: u64,
    pub usable: u64,
    pub compact_at: u64,
}

pub const DEFAULT_WINDOW_TOKENS: u64 = 32_000;

/// Model fallbacks for catalogs that omit context metadata. Explicit catalog
/// limits always take precedence over these defaults.
pub fn default_window(model: &str) -> u64 {
    let model = model.rsplit('/').next().unwrap_or(model);
    if model.starts_with("claude-") {
        let base = model.strip_suffix("[1m]").unwrap_or(model);
        if base != model
            || [
                "claude-fable-5",
                "claude-mythos-5",
                "claude-mythos-preview",
                "claude-opus-5",
                "claude-opus-4-8",
                "claude-opus-4-7",
                "claude-opus-4-6",
                "claude-sonnet-5",
                "claude-sonnet-4-6",
                "claude-haiku-5-5",
            ]
            .iter()
            .any(|prefix| {
                base == *prefix
                    || base
                        .strip_prefix(*prefix)
                        .is_some_and(|suffix| suffix.starts_with('-'))
            })
        {
            return 1_000_000;
        }
        return 200_000;
    }
    if model.starts_with("gpt-6.1-sol") || model.starts_with("gpt-6.1-terra") {
        return 500_000;
    }
    if model.starts_with("gpt-5") || model.starts_with("gpt-6") || model.starts_with("codex-") {
        return 272_000;
    }
    DEFAULT_WINDOW_TOKENS
}

pub fn limits(window: u64, cap: Option<u64>, percent: f64) -> Limits {
    let window = if window == 0 {
        DEFAULT_WINDOW_TOKENS
    } else {
        window
    };
    let percent = if !percent.is_finite() || percent <= 0. || percent > 100. {
        95.
    } else {
        percent
    };
    let threshold = window / 10 * 9 + window % 10 * 9 / 10;
    Limits {
        window,
        usable: ((window as f64 * (percent / 100.)).floor() as u64).min(window),
        compact_at: cap
            .filter(|v| *v > 0)
            .map_or(threshold, |v| v.min(threshold)),
    }
}
pub fn estimate(messages: &[Message]) -> u64 {
    messages
        .iter()
        .map(|message| estimate_message(message))
        .sum()
}

// Count the same JSON bytes as the wire estimate without copying messages or
// scanning inline image payloads that are charged at a fixed token allowance.
struct ByteCount(usize);
impl io::Write for ByteCount {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0 += bytes.len();
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn json_len(value: &(impl Serialize + ?Sized)) -> usize {
    let mut count = ByteCount(0);
    // Only JSON values and strings reach this helper; the writer cannot fail.
    serde_json::to_writer(&mut count, value).expect("JSON byte counting is infallible");
    count.0
}

fn replaced_len(value: &Value, key: &str, replacement: usize) -> usize {
    let Some(object) = value.as_object() else {
        return if value.is_null() {
            2 + json_len(key) + 1 + replacement
        } else {
            json_len(value)
        };
    };
    let missing = !object.contains_key(key);
    let fields = object.len() + usize::from(missing);
    2 + fields.saturating_sub(1)
        + object
            .iter()
            .map(|(name, value)| {
                json_len(name)
                    + 1
                    + if name == key {
                        replacement
                    } else {
                        json_len(value)
                    }
            })
            .sum::<usize>()
        + if missing {
            json_len(key) + 1 + replacement
        } else {
            0
        }
}

fn part_len(part: &Value, images: &mut u64) -> usize {
    if part["type"] == "image" {
        *images += 8192;
        return replaced_len(part, "image", 2);
    }
    if part["type"] == "tool-result"
        && matches!(part["output"]["type"].as_str(), Some("content" | "mixed"))
        && let Some(files) = part["output"][if part["output"]["type"] == "mixed" {
            "parts"
        } else {
            "value"
        }]
        .as_array()
    {
        let length = 2
            + files.len().saturating_sub(1)
            + files
                .iter()
                .map(|file| {
                    if file["mediaType"]
                        .as_str()
                        .is_some_and(|s| s.starts_with("image/"))
                    {
                        *images += 8192;
                        replaced_len(file, "data", replaced_len(&file["data"], "data", 2))
                    } else {
                        json_len(file)
                    }
                })
                .sum::<usize>();
        return replaced_len(
            part,
            "output",
            replaced_len(
                &part["output"],
                if part["output"]["type"] == "mixed" {
                    "parts"
                } else {
                    "value"
                },
                length,
            ),
        );
    }
    json_len(part)
}

fn estimate_message(message: &Message) -> u64 {
    let mut images = 0;
    // Flattened metadata has the same last-field-wins behavior as to_value.
    let content = message.metadata.get("content").unwrap_or(&message.content);
    let content_len = content.as_array().map_or_else(
        || json_len(content),
        |parts| {
            2 + parts.len().saturating_sub(1)
                + parts
                    .iter()
                    .map(|part| part_len(part, &mut images))
                    .sum::<usize>()
        },
    );
    let role_len = message
        .metadata
        .get("role")
        .map_or_else(|| json_len(&message.role), json_len);
    let extra = message
        .metadata
        .iter()
        .filter(|(key, _)| key.as_str() != "role" && key.as_str() != "content")
        .map(|(key, value)| 1 + json_len(key) + 1 + json_len(value))
        .sum::<usize>();
    (20 + role_len + content_len + extra).div_ceil(3) as u64 + 8 + images
}

/// The newest tool results stay whole up to this many tokens together.
const KEPT_TOKENS: u64 = 20_000;
/// Anything shorter than this stays whole.
const LIGHT_BYTES: usize = 1_000;
/// What is left of a longer text at each end. Errors are often at its end.
const END_BYTES: usize = 300;
const PICTURE: &str = "[Older picture left out. Open it again if you need it.]";

/// The most that could be left out now, before the newest message.
pub fn trim(history: &[Message], now: Trim) -> Trim {
    let turn = history
        .iter()
        .rposition(|m| m.role != Role::User)
        .map_or(0, |i| i + 1);
    let mut room = KEPT_TOKENS;
    let outputs = history[..turn]
        .iter()
        .rposition(|m| {
            let size = if m.role == Role::Tool {
                estimate_message(m)
            } else {
                0
            };
            let fits = size <= room;
            room = room.saturating_sub(size);
            !fits
        })
        .map_or(0, |i| i + 1);
    Trim {
        outputs: outputs.max(now.outputs),
        thinking: turn.max(now.thinking),
    }
}

/// The message as it is sent: always the same for the same `trim`, so the
/// provider can keep it.
fn trimmed(message: &Message, at: usize, trim: Trim) -> Cow<'_, Message> {
    let mut message = Cow::Borrowed(message);
    if at < trim.outputs
        && let Some(content) = shortened(&message)
    {
        message.to_mut().content = content.into();
    }
    if at < trim.thinking && message.role == Role::Assistant {
        message = Cow::Owned(crate::broker::without_private(message.into_owned()));
    }
    message
}

fn shortened(message: &Message) -> Option<Value> {
    let parts = message.content.as_array()?;
    let lighter = parts.iter().map(lighter_part).collect::<Vec<_>>();
    lighter.iter().any(Option::is_some).then(|| {
        parts
            .iter()
            .zip(lighter)
            .map(|(part, lighter)| lighter.unwrap_or_else(|| part.clone()))
            .collect()
    })
}

fn lighter_part(part: &Value) -> Option<Value> {
    match part["type"].as_str()? {
        "tool-result" => {
            let output = &part["output"];
            let call = part["toolCallId"].as_str()?;
            let text = match output["type"].as_str()? {
                "text" => {
                    let text = output["value"].as_str()?;
                    let whole = format!(" read_tool_output with call_id={call} returns all of it.");
                    ends(text, &whole)?
                }
                "content" => PICTURE.to_owned(),
                "mixed" => {
                    let words = output["parts"]
                        .as_array()?
                        .iter()
                        .map(|part| part["text"].as_str().unwrap_or(PICTURE))
                        .collect::<Vec<_>>()
                        .join("\n");
                    ends(&words, "").unwrap_or(words)
                }
                _ => return None,
            };
            Some(json!({
                "type": "tool-result",
                "toolCallId": call,
                "toolName": part["toolName"],
                "output": {"type": "text", "value": text},
            }))
        }
        // The large arguments are gone and named, not cut: a model that copies
        // such a call has it refused, and never writes half a file.
        "tool-call" => {
            let (mut input, mut left_out) = (Map::new(), Vec::new());
            for (name, value) in part["input"].as_object()? {
                match json_len(value) {
                    0..=LIGHT_BYTES => drop(input.insert(name.clone(), value.clone())),
                    bytes => left_out.push(format!("{name} ({bytes} bytes)")),
                }
            }
            if left_out.is_empty() {
                return None;
            }
            input.insert("left_out_of_this_older_call".into(), json!(left_out));
            let mut lighter = Map::new();
            for (name, value) in part.as_object()? {
                if name != "input" {
                    lighter.insert(name.clone(), value.clone());
                }
            }
            lighter.insert("input".into(), Value::Object(input));
            Some(Value::Object(lighter))
        }
        // A person's picture stays where they attached it.
        "image" => {
            let path = part["path"].as_str()?;
            Some(
                json!({"type": "text", "text": format!("[Older picture: {path}. Open it again if you need it.]")}),
            )
        }
        _ => None,
    }
}

/// Both ends of a long text, and what is missing between them.
fn ends(text: &str, whole: &str) -> Option<String> {
    if text.len() <= LIGHT_BYTES {
        return None;
    }
    let mut head = END_BYTES;
    while !text.is_char_boundary(head) {
        head -= 1;
    }
    let mut tail = text.len() - END_BYTES;
    while !text.is_char_boundary(tail) {
        tail += 1;
    }
    Some(format!(
        "{}\n[{} bytes of this older output left out.{whole}]\n{}",
        &text[..head],
        tail - head,
        &text[tail..]
    ))
}

#[cfg(test)]
mod tests;
