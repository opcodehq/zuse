//! Open models are asked over the provider's `/chat/completions`.
//!
//! The provider's `/responses` drops the first words of a reply: when one
//! piece carries both the end of the thinking and the start of the answer,
//! the answer's part never reaches the stream (INF-23). Its
//! `/chat/completions` keeps it. The computer still speaks `/responses`: the
//! request is rewritten here on its way out ([`request`]) and the reply on its
//! way back ([`Reply`]), so [`stream::Accounting`] and every released computer
//! see the shape they know. Delete this file once the provider is fixed.
use super::*;
use zuse_protocol::model_offer;

const PIECE_LIMIT: usize = 2 * 1024 * 1024;
const REPLY_LIMIT: usize = 16 * 1024 * 1024;

/// The provider whose `/responses` drops words.
pub(super) const PROVIDER: &str = "boundless.network";

/// Where to ask `model` over chat, or `None` to ask `endpoint` as it is.
/// Closed models keep `/responses`: they lose nothing there, and their hidden
/// thinking can only be handed back in that shape.
pub(super) fn endpoint(provider: &str, endpoint: &str, model: &str) -> Option<String> {
    let url = reqwest::Url::parse(endpoint).ok()?;
    let host = url.host_str()?;
    let ours = host == provider || host.strip_suffix(provider)?.ends_with('.');
    (ours && model_offer::plan_eligible(model)).then_some(())?;
    Some(format!(
        "{}/chat/completions",
        endpoint.strip_suffix("/responses")?
    ))
}

/// A `/responses` body, already checked by [`catalog::prepare`], as a
/// `/chat/completions` body.
pub(super) fn request(body: &Value) -> Value {
    let mut chat = json!({
        "model": body["model"],
        "messages": messages(body),
        "stream": true,
        "stream_options": {"include_usage": true},
        "max_tokens": body["max_output_tokens"],
    });
    for name in ["user", "prompt_cache_key"] {
        if let Some(value) = body.get(name) {
            chat[name] = value.clone();
        }
    }
    if let Some(effort) = body.pointer("/reasoning/effort") {
        chat["reasoning_effort"] = effort.clone();
    }
    if let Some(tools) = body["tools"].as_array().filter(|tools| !tools.is_empty()) {
        chat["tools"] = tools
            .iter()
            .map(|tool| {
                let mut function = tool.clone();
                if let Some(fields) = function.as_object_mut() {
                    fields.remove("type");
                }
                json!({"type": "function", "function": function})
            })
            .collect();
        if let Some(choice) = body.get("tool_choice") {
            chat["tool_choice"] = match choice["name"].as_str() {
                Some(name) => json!({"type": "function", "function": {"name": name}}),
                None => choice.clone(),
            };
        }
        if let Some(parallel) = body.get("parallel_tool_calls") {
            chat["parallel_tool_calls"] = parallel.clone();
        }
    }
    if let Some(format) = body.pointer("/text/format") {
        chat["response_format"] = if format["type"] == "json_schema" {
            let mut schema = format.clone();
            if let Some(fields) = schema.as_object_mut() {
                fields.remove("type");
            }
            json!({"type": "json_schema", "json_schema": schema})
        } else {
            format.clone()
        };
    }
    chat
}

fn messages(body: &Value) -> Vec<Value> {
    let mut messages = Vec::new();
    if let Some(system) = body["instructions"].as_str().filter(|s| !s.is_empty()) {
        messages.push(json!({"role": "system", "content": system}));
    }
    if let Some(text) = body["input"].as_str() {
        messages.push(json!({"role": "user", "content": text}));
    }
    // A tool's pictures follow its whole round of results: a tool message
    // carries text only, and nothing may stand between two results.
    let mut pictures = Vec::new();
    for item in body["input"].as_array().into_iter().flatten() {
        let kind = item["type"].as_str().unwrap_or("message");
        if kind != "function_call_output" {
            show(&mut messages, &mut pictures);
        }
        match kind {
            "function_call_output" => {
                pictures.extend(images(&item["output"]));
                messages.push(json!({
                    "role": "tool",
                    "tool_call_id": item["call_id"],
                    "content": text(&item["output"]),
                }));
            }
            "function_call" => {
                let call = json!({
                    "id": item["call_id"],
                    "type": "function",
                    "function": {"name": item["name"], "arguments": item["arguments"]},
                });
                let message = assistant(&mut messages);
                match message["tool_calls"].as_array_mut() {
                    Some(calls) => calls.push(call),
                    None => message["tool_calls"] = json!([call]),
                }
            }
            "reasoning" => {
                let thinking = text(&item["summary"]);
                if !thinking.is_empty() {
                    let message = assistant(&mut messages);
                    append(message, "reasoning_content", &thinking);
                }
            }
            _ if item["role"] == "assistant" => {
                let words = text(&item["content"]);
                append(assistant(&mut messages), "content", &words);
            }
            _ => {
                let role = match item["role"].as_str() {
                    Some("system" | "developer") => "system",
                    _ => "user",
                };
                let mut shown = images(&item["content"]);
                let words = text(&item["content"]);
                let content = if shown.is_empty() {
                    json!(words)
                } else {
                    if !words.is_empty() {
                        shown.insert(0, json!({"type": "text", "text": words}));
                    }
                    json!(shown)
                };
                messages.push(json!({"role": role, "content": content}));
            }
        }
    }
    show(&mut messages, &mut pictures);
    // Thinking alone is no message: the provider refuses one that has neither
    // words nor a tool call.
    messages.retain(|message| {
        message["role"] != "assistant"
            || message["content"].is_string()
            || message["tool_calls"].is_array()
    });
    messages
}

/// The assistant message being put together: one turn's thinking, words and
/// calls are separate items on one side and a single message on the other.
fn assistant(messages: &mut Vec<Value>) -> &mut Value {
    if messages
        .last()
        .is_none_or(|message| message["role"] != "assistant")
    {
        messages.push(json!({"role": "assistant", "content": null}));
    }
    messages.last_mut().expect("a message was just added")
}

fn append(message: &mut Value, field: &str, next: &str) {
    let whole = match message[field].as_str() {
        Some(before) => format!("{before}\n\n{next}"),
        None => next.to_owned(),
    };
    message[field] = json!(whole);
}

fn show(messages: &mut Vec<Value>, pictures: &mut Vec<Value>) {
    if !pictures.is_empty() {
        messages.push(json!({"role": "user", "content": std::mem::take(pictures)}));
    }
}

/// The words of a string or of a list of parts.
fn text(content: &Value) -> String {
    match content {
        Value::String(text) => text.clone(),
        Value::Array(parts) => parts
            .iter()
            .filter_map(|part| part["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

fn images(content: &Value) -> Vec<Value> {
    content
        .as_array()
        .into_iter()
        .flatten()
        .filter(|part| part["type"] == "input_image")
        .map(|part| json!({"type": "image_url", "image_url": {"url": part["image_url"]}}))
        .collect()
}

/// One streamed chat reply, turned into `/responses` events as it arrives.
#[derive(Default)]
pub(super) struct Reply {
    line: Vec<u8>,
    id: Option<String>,
    thinking: String,
    words: String,
    calls: Vec<Call>,
    finish: Option<String>,
    usage: Value,
    done: bool,
}

struct Call {
    index: u64,
    id: String,
    name: String,
    arguments: String,
}

impl Reply {
    /// The events these bytes complete.
    pub(super) fn push(&mut self, bytes: &[u8]) -> Result<Vec<u8>, ApiError> {
        let mut out = Vec::new();
        for &byte in bytes {
            if byte != b'\n' {
                self.line.push(byte);
                if self.line.len() > PIECE_LIMIT {
                    return Err(ApiError::unavailable("inference_event_too_large"));
                }
                continue;
            }
            let line = std::mem::take(&mut self.line);
            let Some(data) = line.strip_prefix(b"data:") else {
                continue;
            };
            let data = data.trim_ascii();
            if data == b"[DONE]" {
                self.end(&mut out);
            } else if !data.is_empty() && !self.done {
                let piece = serde_json::from_slice(data)
                    .map_err(|_| ApiError::unavailable("invalid_inference_stream"))?;
                self.piece(&piece, &mut out)?;
            }
        }
        Ok(out)
    }

    fn piece(&mut self, piece: &Value, out: &mut Vec<u8>) -> Result<(), ApiError> {
        if let Some(error) = piece.get("error").filter(|error| !error.is_null()) {
            // The code alone: the provider's words may repeat private input.
            let code = error["code"].as_str().or(error["type"].as_str());
            send(out, &json!({"type": "error", "error": {"code": code}}));
            return Ok(());
        }
        if self.id.is_none() {
            let id = piece["id"].as_str().unwrap_or_default().to_owned();
            send(
                out,
                &json!({"type": "response.created", "response": {"id": id}}),
            );
            self.id = Some(id);
        }
        let choice = &piece["choices"][0];
        let delta = &choice["delta"];
        // One piece may end the thinking and start the answer. Both count.
        let thinking = delta["reasoning_content"]
            .as_str()
            .or(delta["reasoning"].as_str());
        if let Some(thinking) = thinking.filter(|text| !text.is_empty()) {
            self.thinking.push_str(thinking);
            send(
                out,
                &json!({"type": "response.reasoning_summary_text.delta", "delta": thinking}),
            );
        }
        if let Some(words) = delta["content"].as_str().filter(|text| !text.is_empty()) {
            self.words.push_str(words);
            send(
                out,
                &json!({"type": "response.output_text.delta", "delta": words}),
            );
        }
        for call in delta["tool_calls"].as_array().into_iter().flatten() {
            self.call(call, out);
        }
        let held = self.thinking.len()
            + self.words.len()
            + self.calls.iter().map(|c| c.arguments.len()).sum::<usize>();
        if held > REPLY_LIMIT {
            return Err(ApiError::unavailable("inference_event_too_large"));
        }
        if let Some(reason) = choice["finish_reason"].as_str() {
            self.finish = Some(reason.to_owned());
        }
        if piece["usage"].is_object() {
            self.usage = piece["usage"].clone();
            self.end(out);
        }
        Ok(())
    }

    fn call(&mut self, piece: &Value, out: &mut Vec<u8>) {
        let index = piece["index"].as_u64().unwrap_or(0);
        let place = match self.calls.iter().position(|call| call.index == index) {
            Some(place) => place,
            None => {
                self.calls.push(Call {
                    index,
                    id: piece["id"]
                        .as_str()
                        .filter(|id| !id.is_empty())
                        .map_or_else(|| format!("call_{}", uuid::Uuid::new_v4()), str::to_owned),
                    name: String::new(),
                    arguments: String::new(),
                });
                self.calls.len() - 1
            }
        };
        let call = &mut self.calls[place];
        let named = !call.name.is_empty();
        call.name
            .push_str(piece["function"]["name"].as_str().unwrap_or_default());
        if !named && !call.name.is_empty() {
            send(
                out,
                &json!({"type": "response.output_item.added", "item": {"type": "function_call", "call_id": call.id, "name": call.name, "arguments": ""}}),
            );
        }
        let arguments = piece["function"]["arguments"].as_str().unwrap_or_default();
        if !arguments.is_empty() {
            call.arguments.push_str(arguments);
            send(
                out,
                &json!({"type": "response.function_call_arguments.delta", "delta": arguments}),
            );
        }
    }

    /// The closing event, once the provider has said why it stopped. Without a
    /// reason the reply was cut off, and the caller treats it as such.
    fn end(&mut self, out: &mut Vec<u8>) {
        let Some(reason) = self.finish.as_deref().filter(|_| !self.done) else {
            return;
        };
        let incomplete = match reason {
            "length" => Some("max_output_tokens"),
            "content_filter" => Some("content_filter"),
            _ => None,
        };
        let status = if incomplete.is_some() {
            "incomplete"
        } else {
            "completed"
        };
        let mut output = Vec::new();
        if !self.thinking.is_empty() {
            output.push(json!({
                "type": "reasoning",
                "id": format!("rs_{}", uuid::Uuid::new_v4()),
                "summary": [{"type": "summary_text", "text": self.thinking}],
            }));
        }
        if !self.words.is_empty() {
            output.push(json!({
                "type": "message",
                "id": format!("msg_{}", uuid::Uuid::new_v4()),
                "role": "assistant",
                "status": status,
                "content": [{"type": "output_text", "text": self.words, "annotations": []}],
            }));
        }
        for call in &self.calls {
            output.push(json!({
                "type": "function_call",
                "id": format!("fc_{}", uuid::Uuid::new_v4()),
                "status": status,
                "call_id": call.id,
                "name": call.name,
                "arguments": if call.arguments.is_empty() { "{}" } else { call.arguments.as_str() },
            }));
        }
        let mut response = json!({
            "id": self.id,
            "status": status,
            "output": output,
        });
        if let Some(reason) = incomplete {
            response["incomplete_details"] = json!({"reason": reason});
        }
        if self.usage.is_object() {
            let sent = &self.usage["prompt_tokens_details"];
            response["usage"] = json!({
                "input_tokens": self.usage["prompt_tokens"],
                "output_tokens": self.usage["completion_tokens"],
                "input_tokens_details": {
                    "cached_tokens": sent["cached_tokens"],
                    "cache_write_tokens": sent["cache_write_tokens"],
                },
                "output_tokens_details": {
                    "reasoning_tokens": self.usage["completion_tokens_details"]["reasoning_tokens"],
                },
            });
        }
        send(
            out,
            &json!({"type": format!("response.{status}"), "response": response}),
        );
        self.done = true;
    }
}

fn send(out: &mut Vec<u8>, event: &Value) {
    let kind = event["type"].as_str().unwrap_or_default();
    out.extend_from_slice(format!("event: {kind}\ndata: {event}\n\n").as_bytes());
}
