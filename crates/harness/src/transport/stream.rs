use super::*;
use crate::{Call, Message, Role, Usage};
use serde_json::{Value, json};
use std::collections::BTreeMap;

pub(super) const FRAME_LIMIT: usize = 16 * 1024 * 1024;
const RESPONSE_LIMIT: usize = 64 * 1024 * 1024;
/// Incremental SSE decoder. Frames are UTF-8 decoded only once complete.
#[derive(Default)]
pub(super) struct Sse {
    line: Vec<u8>,
    event: Vec<u8>,
    total: usize,
    skip_lf: bool,
}
impl Sse {
    pub fn push(&mut self, bytes: &[u8]) -> Result<Vec<Vec<u8>>, Error> {
        self.total = self
            .total
            .checked_add(bytes.len())
            .ok_or_else(|| failed("response_too_large"))?;
        if self.total > RESPONSE_LIMIT {
            return Err(failed("response_too_large"));
        }
        let mut result = Vec::new();
        for &byte in bytes {
            if self.skip_lf && byte == b'\n' {
                self.skip_lf = false;
                continue;
            }
            self.skip_lf = byte == b'\r';
            if byte == b'\n' || byte == b'\r' {
                if self.line.is_empty() {
                    if !self.event.is_empty() {
                        if self.event.last() == Some(&b'\n') {
                            self.event.pop();
                        }
                        result.push(std::mem::take(&mut self.event));
                    }
                } else if self.line.starts_with(b"data:") {
                    let data = &self.line[5..];
                    let data = data.strip_prefix(b" ").unwrap_or(data);
                    if self.event.len() + data.len() + 1 > FRAME_LIMIT {
                        return Err(failed("stream_frame_too_large"));
                    }
                    self.event.extend_from_slice(data);
                    self.event.push(b'\n');
                }
                self.line.clear();
            } else {
                if self.line.len() >= FRAME_LIMIT {
                    return Err(failed("stream_frame_too_large"));
                }
                self.line.push(byte);
            }
        }
        Ok(result)
    }
    pub fn complete(&self) -> bool {
        self.line.is_empty() && self.event.is_empty()
    }
}
/// Whether `event` shows the model working: output text, reasoning, tool
/// calls, output items or completion. Keepalive and lifecycle events
/// (`ping`, `response.created`, `response.in_progress`, `message_start`,
/// role-only chunks) do not, so an upstream that only keeps the connection
/// open cannot hold a turn forever (SILENT-5).
pub(super) fn progress(protocol: Protocol, event: &Value) -> bool {
    let text = |value: &Value| value.as_str().is_some_and(|s| !s.is_empty());
    match protocol {
        Protocol::Responses => match event["type"].as_str().unwrap_or("") {
            "response.output_item.added"
            | "response.output_item.done"
            | "response.content_part.added"
            | "response.content_part.done"
            | "response.reasoning_summary_part.added"
            | "response.completed" => true,
            kind => kind.ends_with(".delta") && text(&event["delta"]),
        },
        Protocol::Messages => matches!(
            event["type"].as_str(),
            Some(
                "content_block_start"
                    | "content_block_delta"
                    | "content_block_stop"
                    | "message_delta"
                    | "message_stop"
            )
        ),
        Protocol::GenerateContent => event["candidates"].as_array().is_some_and(|v| {
            v.iter().any(|c| {
                c["content"]["parts"]
                    .as_array()
                    .is_some_and(|parts| !parts.is_empty())
                    || c["finishReason"].is_string()
            })
        }),
        Protocol::ChatCompletions => event["choices"].as_array().is_some_and(|v| {
            v.iter().any(|c| {
                let delta = &c["delta"];
                text(&delta["content"])
                    || text(&delta["reasoning_content"])
                    || text(&delta["reasoning"])
                    || delta["tool_calls"]
                        .as_array()
                        .is_some_and(|calls| !calls.is_empty())
                    || c["finish_reason"].is_string()
            })
        }),
    }
}
#[derive(Default)]
pub(super) struct Assembly {
    pub text: String,
    reasoning: String,
    thinking_bytes: usize,
    items: BTreeMap<usize, Value>,
    pub usage: Value,
    pub done: bool,
    stop: Option<String>,
    pub response_id: Option<String>,
    pub first_token_ms: Option<f64>,
    pub first_content_ms: Option<f64>,
    /// Model events seen so far (text, reasoning, tool calls, output items,
    /// completion). Keepalives, comments, pings and lifecycle events such as
    /// `response.created` never count: a stream carrying only those is not
    /// making progress ([`progress`]).
    pub progress: u64,
    started: Option<std::time::Instant>,
}
impl Assembly {
    pub fn new(started: std::time::Instant) -> Self {
        Self {
            started: Some(started),
            ..Default::default()
        }
    }
    fn emit(&mut self, input: &ModelInput, text: &str) -> Result<(), Error> {
        if self.text.len() + text.len() > 16 * 1024 * 1024 {
            return Err(failed("model_text_too_large"));
        }
        if !text.is_empty() {
            self.first_token_ms
                .get_or_insert_with(|| self.started.unwrap().elapsed().as_secs_f64() * 1000.);
            (input.text)(text.to_owned());
            self.text.push_str(text);
        }
        Ok(())
    }
    fn merge_usage(&mut self, usage: &Value) {
        if let Some(fields) = usage.as_object() {
            if !self.usage.is_object() {
                self.usage = json!({});
            }
            for (k, v) in fields {
                self.usage[k] = v.clone();
            }
        }
    }
    fn emit_thinking(&mut self, input: &ModelInput, text: &str) -> Result<(), Error> {
        let mut end = text
            .len()
            .min(FRAME_LIMIT.saturating_sub(self.thinking_bytes));
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        let text = &text[..end];
        self.thinking_bytes += end;
        if !text.is_empty() {
            (input.thinking)(text.to_owned());
        }
        Ok(())
    }
    pub fn event(
        &mut self,
        input: &ModelInput,
        protocol: Protocol,
        event: Value,
    ) -> Result<(), Error> {
        if self.done {
            if matches!(event["type"].as_str(), Some("ping" | "rate_limits.updated")) {
                return Ok(());
            }
            if protocol == Protocol::GenerateContent
                && event.get("candidates").is_none()
                && event["usageMetadata"].is_object()
            {
                self.merge_usage(&event["usageMetadata"]);
                return Ok(());
            }
            return Err(failed("stream_after_completion"));
        }
        if event.get("error").is_some_and(|error| !error.is_null()) || event["type"] == "error" {
            return Err(provider_error(&event));
        }
        if progress(protocol, &event) {
            self.progress += 1;
        }
        let meaningful = match protocol {
            Protocol::Messages => {
                event["content_block"]["type"] == "tool_use"
                    || ["text", "thinking", "partial_json"]
                        .iter()
                        .any(|k| event["delta"][*k].as_str().is_some_and(|s| !s.is_empty()))
            }
            Protocol::Responses => {
                event["item"]["type"] == "function_call"
                    || event["delta"].as_str().is_some_and(|s| !s.is_empty())
            }
            Protocol::GenerateContent => event["candidates"].as_array().is_some_and(|v| {
                v.iter().any(|c| {
                    c["content"]["parts"]
                        .as_array()
                        .is_some_and(|parts| !parts.is_empty())
                })
            }),
            Protocol::ChatCompletions => event["choices"].as_array().is_some_and(|v| {
                v.iter().any(|c| {
                    c["delta"]["content"]
                        .as_str()
                        .is_some_and(|s| !s.is_empty())
                        || c["delta"]["tool_calls"]
                            .as_array()
                            .is_some_and(|parts| !parts.is_empty())
                })
            }),
        };
        if meaningful {
            self.first_content_ms
                .get_or_insert_with(|| self.started.unwrap().elapsed().as_secs_f64() * 1000.);
        }
        match protocol {
            Protocol::Responses => match event["type"].as_str().unwrap_or("") {
                "response.created" => {
                    self.response_id = event["response"]["id"].as_str().map(str::to_owned);
                }
                "response.output_text.delta" => self.emit(
                    input,
                    event["delta"]
                        .as_str()
                        .ok_or_else(|| failed("invalid_stream_delta"))?,
                )?,
                "response.reasoning_summary_text.delta" | "response.reasoning_text.delta" => {
                    self.emit_thinking(
                        input,
                        event["delta"]
                            .as_str()
                            .ok_or_else(|| failed("invalid_stream_delta"))?,
                    )?;
                }
                "response.output_item.done" => {
                    let index = event["output_index"]
                        .as_u64()
                        .ok_or_else(|| failed("invalid_output_index"))?
                        as usize;
                    if index >= 256
                        || !event["item"].is_object()
                        || self.items.insert(index, event["item"].clone()).is_some()
                    {
                        return Err(failed("invalid_output_item"));
                    }
                }
                "response.completed" => {
                    let response = &event["response"];
                    if response["incomplete_details"].is_object()
                        || response["status"]
                            .as_str()
                            .is_some_and(|s| s != "completed")
                    {
                        return Err(failed("response_incomplete"));
                    }
                    if let Some(output) = response["output"].as_array() {
                        if output.len() > 256 {
                            return Err(failed("too_many_output_items"));
                        }
                        self.items = output.iter().cloned().enumerate().collect();
                    }
                    self.merge_usage(&response["usage"]);
                    self.done = true;
                }
                "response.failed" => return Err(provider_error(&event["response"])),
                "response.incomplete" => return Err(failed("response_incomplete")),
                _ => {}
            },
            Protocol::Messages => match event["type"].as_str().unwrap_or("") {
                "message_start" => {
                    self.response_id = event["message"]["id"].as_str().map(str::to_owned);
                    self.merge_usage(&event["message"]["usage"]);
                }
                "content_block_start" => {
                    let index = event["index"]
                        .as_u64()
                        .ok_or_else(|| failed("invalid_output_index"))?
                        as usize;
                    if index >= 256
                        || !event["content_block"].is_object()
                        || self
                            .items
                            .insert(index, event["content_block"].clone())
                            .is_some()
                    {
                        return Err(failed("invalid_output_item"));
                    }
                    if let Some(text) = event["content_block"]["text"].as_str() {
                        self.emit(input, text)?;
                    }
                    if event["content_block"]["type"] == "thinking"
                        && let Some(text) = event["content_block"]["thinking"].as_str()
                    {
                        self.emit_thinking(input, text)?;
                    }
                }
                "content_block_delta" => {
                    let index = event["index"]
                        .as_u64()
                        .ok_or_else(|| failed("invalid_output_index"))?
                        as usize;
                    let delta = &event["delta"];
                    let (field, value) = match delta["type"].as_str() {
                        Some("text_delta") => {
                            let text = delta["text"]
                                .as_str()
                                .ok_or_else(|| failed("invalid_stream_delta"))?;
                            self.emit(input, text)?;
                            ("text", text)
                        }
                        Some("thinking_delta") => (
                            "thinking",
                            delta["thinking"]
                                .as_str()
                                .ok_or_else(|| failed("invalid_stream_delta"))?,
                        ),
                        Some("signature_delta") => (
                            "signature",
                            delta["signature"]
                                .as_str()
                                .ok_or_else(|| failed("invalid_stream_delta"))?,
                        ),
                        Some("input_json_delta") => (
                            "zuseArguments",
                            delta["partial_json"]
                                .as_str()
                                .ok_or_else(|| failed("invalid_stream_delta"))?,
                        ),
                        _ => return Err(failed("unsupported_stream_delta")),
                    };
                    let block = self
                        .items
                        .get_mut(&index)
                        .ok_or_else(|| failed("unknown_content_block"))?;
                    // Parameterless calls may send only an empty JSON delta.
                    // Preserve initial input, but still validate the block index.
                    if field != "zuseArguments" || !value.is_empty() {
                        append(block, field, value, "content_block_too_large")?;
                    }
                    if field == "thinking" {
                        self.emit_thinking(input, value)?;
                    }
                }
                "message_delta" => {
                    self.merge_usage(&event["usage"]);
                    self.stop = event["delta"]["stop_reason"].as_str().map(str::to_owned);
                }
                "message_stop" => {
                    if !matches!(
                        self.stop.as_deref(),
                        Some("end_turn" | "tool_use" | "stop_sequence")
                    ) {
                        return Err(failed("response_incomplete"));
                    }
                    self.done = true;
                }
                _ => {}
            },
            Protocol::GenerateContent => {
                self.merge_usage(&event["usageMetadata"]);
                if let Some(candidates) = event["candidates"].as_array() {
                    if candidates.len() > 1 {
                        return Err(failed("unsupported_multiple_candidates"));
                    }
                    for candidate in candidates {
                        if let Some(parts) = candidate["content"]["parts"].as_array() {
                            for part in parts {
                                if let Some(text) = part["text"].as_str() {
                                    if part["thought"] == true {
                                        self.emit_thinking(input, text)?;
                                    } else {
                                        self.emit(input, text)?;
                                    }
                                }
                                if self.items.len() >= 256 {
                                    return Err(failed("too_many_output_items"));
                                }
                                self.items.insert(self.items.len(), part.clone());
                            }
                        }
                        if let Some(reason) = candidate["finishReason"].as_str() {
                            if reason != "STOP" {
                                return Err(failed("response_incomplete"));
                            }
                            self.done = true;
                        }
                    }
                }
            }
            Protocol::ChatCompletions => {
                self.merge_usage(&event["usage"]);
                if let Some(choices) = event["choices"].as_array() {
                    if choices.len() > 1 {
                        return Err(failed("unsupported_multiple_candidates"));
                    }
                    for choice in choices {
                        let delta = &choice["delta"];
                        if let Some(text) = delta["content"].as_str() {
                            self.emit(input, text)?;
                        }
                        if let Some(reasoning) = delta["reasoning_content"].as_str() {
                            if self.reasoning.len() + reasoning.len() > 16 * 1024 * 1024 {
                                return Err(failed("reasoning_too_large"));
                            }
                            self.reasoning.push_str(reasoning);
                            self.emit_thinking(input, reasoning)?;
                        }
                        if let Some(calls) = delta["tool_calls"].as_array() {
                            for call in calls {
                                let index = call["index"]
                                    .as_u64()
                                    .ok_or_else(|| failed("invalid_output_index"))?
                                    as usize;
                                if index >= 128 {
                                    return Err(failed("too_many_tool_calls"));
                                }
                                let item=self.items.entry(index).or_insert_with(||json!({"id":"","type":"function_call","name":"","arguments":""}));
                                for (key, value) in [
                                    ("id", &call["id"]),
                                    ("name", &call["function"]["name"]),
                                    ("arguments", &call["function"]["arguments"]),
                                ] {
                                    if let Some(next) = value.as_str() {
                                        append(item, key, next, "tool_arguments_too_large")?;
                                    }
                                }
                            }
                        }
                        if let Some(reason) = choice["finish_reason"].as_str() {
                            if !matches!(reason, "stop" | "tool_calls") {
                                return Err(failed("response_incomplete"));
                            }
                            self.stop = Some(reason.into());
                        }
                    }
                }
            }
        }
        Ok(())
    }
    pub fn partial_usage(&self, protocol: Protocol) -> Option<Usage> {
        self.usage.as_object().filter(|v| !v.is_empty()).map(|_| {
            let mut usage = usage(protocol, &self.usage);
            usage.first_token_ms = self.first_token_ms;
            usage
        })
    }
    pub fn output_item_count(&self) -> usize {
        self.items.len()
    }
    pub fn end_chat(&mut self) -> Result<(), Error> {
        if !matches!(self.stop.as_deref(), Some("stop" | "tool_calls")) {
            return Err(failed("stream_incomplete"));
        }
        self.done = true;
        Ok(())
    }
    pub fn finish(
        mut self,
        input: &ModelInput,
        credential: &Credential,
        request_id: String,
    ) -> Result<ModelOutput, Error> {
        if !self.done {
            return Err(failed("stream_incomplete"));
        }
        let protocol = credential.route.protocol;
        let mut content = Vec::new();
        let mut calls = Vec::new();
        if protocol == Protocol::ChatCompletions && !self.reasoning.is_empty() {
            content.push(json!({"type":"reasoning","text":self.reasoning}));
        }
        if protocol == Protocol::ChatCompletions && !self.text.is_empty() {
            content.push(json!({"type":"text","text":self.text}));
        }
        let mut final_text = String::new();
        for item in self.items.values_mut() {
            if protocol == Protocol::Responses
                && !matches!(
                    item["type"].as_str(),
                    Some("message" | "reasoning" | "function_call")
                )
            {
                return Err(failed("unsupported_output_item"));
            }
            if protocol == Protocol::Responses
                && item["type"] == "function_call"
                && item["namespace"]
                    .as_str()
                    .is_some_and(|n| Some(n) != credential.route.tool_namespace.as_deref())
            {
                return Err(failed("unexpected_tool_namespace"));
            }
            match protocol {
                Protocol::Responses if item["type"] == "message" => {
                    for block in item["content"]
                        .as_array()
                        .ok_or_else(|| failed("invalid_message_output"))?
                    {
                        if block["type"] != "output_text" {
                            return Err(failed("unsupported_message_output"));
                        }
                        let text = block["text"]
                            .as_str()
                            .ok_or_else(|| failed("invalid_message_output"))?;
                        final_text.push_str(text);
                        let mut extra = block.as_object().unwrap().clone();
                        extra.remove("text");
                        content.push(
                            json!({"type":"text","text":text,"providerOptions":{"native":extra}}),
                        );
                    }
                }
                Protocol::Responses if item["type"] == "reasoning" => content
                    .push(json!({"type":"reasoning","text":"","providerOptions":{"native":item}})),
                Protocol::Messages if item["type"] == "text" => {
                    let text = item["text"]
                        .as_str()
                        .ok_or_else(|| failed("invalid_message_output"))?;
                    final_text.push_str(text);
                    let mut extra = item.as_object().unwrap().clone();
                    extra.remove("text");
                    content.push(
                        json!({"type":"text","text":text,"providerOptions":{"native":extra}}),
                    );
                }
                Protocol::Messages
                    if item["type"] == "thinking" || item["type"] == "redacted_thinking" =>
                {
                    let mut extra = item.as_object().unwrap().clone();
                    let text = extra.remove("thinking").unwrap_or(json!(""));
                    content.push(
                        json!({"type":"reasoning","text":text,"providerOptions":{"native":extra}}),
                    );
                }
                Protocol::GenerateContent if item.get("text").is_some() => {
                    let mut extra = item.as_object().unwrap().clone();
                    let text = extra.remove("text").unwrap();
                    if item["thought"] != true {
                        final_text.push_str(
                            text.as_str()
                                .ok_or_else(|| failed("invalid_message_output"))?,
                        );
                    }
                    content.push(json!({"type":if item["thought"]==true{"reasoning"}else{"text"},"text":text,"providerOptions":{"native":extra}}));
                }
                _ => {}
            }
            let call = match protocol {
                Protocol::Responses if item["type"] == "function_call" => Some((
                    item["call_id"].as_str().unwrap_or(""),
                    item["name"].as_str().unwrap_or(""),
                    serde_json::from_str(item["arguments"].as_str().unwrap_or("{}"))
                        .map_err(|_| failed("invalid_tool_arguments"))?,
                )),
                Protocol::Messages if item["type"] == "tool_use" => {
                    if let Some(arguments) = item.as_object_mut().unwrap().remove("zuseArguments") {
                        item["input"] = serde_json::from_str(arguments.as_str().unwrap_or(""))
                            .map_err(|_| failed("invalid_tool_arguments"))?;
                    }
                    Some((
                        item["id"].as_str().unwrap_or(""),
                        item["name"].as_str().unwrap_or(""),
                        item["input"].clone(),
                    ))
                }
                Protocol::GenerateContent if item.get("functionCall").is_some() => {
                    if item["functionCall"]["id"].as_str().is_none() {
                        item["functionCall"]["id"] = json!(uuid::Uuid::new_v4().to_string());
                    }
                    let call = &item["functionCall"];
                    Some((
                        call["id"].as_str().unwrap_or(""),
                        call["name"].as_str().unwrap_or(""),
                        call["args"].clone(),
                    ))
                }
                Protocol::ChatCompletions => Some((
                    item["id"].as_str().unwrap_or(""),
                    item["name"].as_str().unwrap_or(""),
                    serde_json::from_str(item["arguments"].as_str().unwrap_or("{}"))
                        .map_err(|_| failed("invalid_tool_arguments"))?,
                )),
                _ => None,
            };
            if let Some((id, name, arguments)) = call {
                if id.is_empty()
                    || !input.tools.contains_key(name)
                    || !arguments.is_object()
                    || calls.iter().any(|c: &Call| c.id == id)
                {
                    return Err(failed("invalid_tool_call"));
                }
                let mut extra = item.as_object().cloned().unwrap_or_default();
                for key in ["arguments", "input", "functionCall"] {
                    extra.remove(key);
                }
                content.push(json!({"type":"tool-call","toolCallId":id,"toolName":name,"input":arguments,"providerOptions":{"native":extra}}));
                calls.push(Call {
                    id: id.into(),
                    name: name.into(),
                    input: arguments,
                });
            }
        }
        if protocol != Protocol::ChatCompletions {
            if final_text.is_empty() && !self.text.is_empty() {
                content.insert(0, json!({"type":"text","text":self.text}));
            } else if !self.text.is_empty() && self.text != final_text {
                return Err(failed("stream_text_mismatch"));
            } else if self.text.is_empty() && !final_text.is_empty() {
                self.emit(input, &final_text)?;
            }
        }
        // Finished with nothing to say. The engine decides what that means.
        // Reasoning on its own is no message a provider takes back later.
        let silent = self.text.trim().is_empty() && calls.is_empty();
        if silent && matches!(self.stop.as_deref(), Some("tool_use" | "tool_calls")) {
            return Err(failed("empty_model_response"));
        }
        let mut message = Message {
            role: Role::Assistant,
            content: json!(content).into(),
            metadata: Default::default(),
        };
        {
            message
                .metadata
                .insert("providerOptions".into(), json!({"protocol":protocol}));
            message.metadata.insert(
                "zuseOrigin".into(),
                json!({"connection":credential.connection_id,"model":input.model,"route":super::request::route_key(&credential.route),"authorizationGeneration":credential.authorization_generation}),
            );
        }
        let mut usage = usage(protocol, &self.usage);
        usage.connection_id = credential.connection_id.clone();
        usage.request_id = Some(request_id);
        usage.purpose = input.purpose;
        usage.billing_route = Some(
            if credential.route.subscription {
                "subscription"
            } else {
                "api"
            }
            .into(),
        );
        usage.prefix_fingerprint = Some(super::request::fingerprint(input, credential));
        usage.first_token_ms = self.first_token_ms;
        Ok(ModelOutput {
            messages: if silent { vec![] } else { vec![message] },
            calls,
            text: if silent { String::new() } else { self.text },
            usage,
        })
    }
}
/// Preserve only recognized codes: provider messages may echo private inputs.
fn provider_error(event: &Value) -> Error {
    let error = event.get("error").filter(|v| !v.is_null()).unwrap_or(event);
    let code = error["code"]
        .as_str()
        .or_else(|| error["type"].as_str())
        .unwrap_or("");
    let (code, status) = match code {
        "server_error" | "internal_server_error" | "overloaded_error" | "server_is_overloaded"
        | "slow_down" => (code, Some(503)),
        "rate_limit_exceeded" | "rate_limit_error" | "throttling_error" => (code, Some(429)),
        // Zuse's credits gateway: the provider was busy, or answered with an
        // error or not at all. Nothing is charged for it (SILENT-7).
        "inference_upstream_busy" => (code, Some(503)),
        "inference_upstream_failed" | "inference_upstream_unreachable" | "upstream_unavailable" => {
            (code, Some(502))
        }
        "invalid_api_key" | "authentication_error" => (code, Some(401)),
        "insufficient_quota"
        | "context_length_exceeded"
        | "invalid_request_error"
        | "invalid_request"
        | "permission_error"
        // Zuse's credits gateway: the provider refused payment, nothing ran.
        | "inference_upstream_payment_required"
        | "inference_upstream_quota" => (code, None),
        _ => ("provider_stream_error", None),
    };
    Error::Model {
        code: code.into(),
        status,
    }
}
fn number(value: &Value, key: &str) -> Option<u64> {
    value.get(key).and_then(Value::as_u64)
}
pub(super) fn usage(protocol: Protocol, value: &Value) -> Usage {
    let (total, cached, written, output, reasoning) = match protocol {
        Protocol::Messages => {
            let uncached = number(value, "input_tokens");
            let read = number(value, "cache_read_input_tokens");
            let write = number(value, "cache_creation_input_tokens");
            (
                uncached
                    .and_then(|n| n.checked_add(read.unwrap_or(0)))
                    .and_then(|n| n.checked_add(write.unwrap_or(0))),
                read,
                write,
                number(value, "output_tokens"),
                number(&value["output_tokens_details"], "thinking_tokens"),
            )
        }
        Protocol::GenerateContent => (
            number(value, "promptTokenCount"),
            number(value, "cachedContentTokenCount"),
            None,
            number(value, "candidatesTokenCount")
                .map(|n| n + number(value, "thoughtsTokenCount").unwrap_or(0)),
            number(value, "thoughtsTokenCount"),
        ),
        Protocol::Responses => (
            number(value, "input_tokens"),
            number(&value["input_tokens_details"], "cached_tokens"),
            number(&value["input_tokens_details"], "cache_write_tokens"),
            number(value, "output_tokens"),
            number(&value["output_tokens_details"], "reasoning_tokens"),
        ),
        Protocol::ChatCompletions => (
            number(value, "prompt_tokens"),
            number(&value["prompt_tokens_details"], "cached_tokens"),
            None,
            number(value, "completion_tokens"),
            number(&value["completion_tokens_details"], "reasoning_tokens"),
        ),
    };
    Usage {
        input_tokens: total.unwrap_or(0),
        output_tokens: output.unwrap_or(0),
        cached_tokens: cached,
        cache_write_tokens: written,
        uncached_input_tokens: if protocol == Protocol::Messages {
            number(value, "input_tokens")
        } else {
            total
                .zip(cached)
                .map(|(t, c)| t.saturating_sub(c).saturating_sub(written.unwrap_or(0)))
        },
        reasoning_tokens: reasoning,
        ..Default::default()
    }
}

fn append(value: &mut Value, key: &str, next: &str, code: &str) -> Result<(), Error> {
    let map = value
        .as_object_mut()
        .ok_or_else(|| failed("invalid_content_block"))?;
    let value = map.entry(key).or_insert_with(|| json!(""));
    let Value::String(text) = value else {
        return Err(failed("invalid_stream_delta"));
    };
    if text.len() + next.len() > FRAME_LIMIT {
        return Err(failed(code));
    }
    text.push_str(next);
    Ok(())
}

#[cfg(test)]
mod provider_error_tests {
    use super::*;

    #[test]
    fn the_credits_gateway_failures_are_asked_again() {
        for (code, busy) in [
            ("inference_upstream_busy", true),
            ("overloaded_error", true),
            ("inference_upstream_failed", false),
            ("inference_upstream_unreachable", false),
        ] {
            let event = serde_json::json!({"type":"error","error":{"code":code}});
            let Error::Model { code, status } = provider_error(&event) else {
                panic!("{code} is a model error");
            };
            let wait = crate::broker::Retries::default().next(&code, status);
            assert_eq!(wait.map(|wait| wait.busy), Some(busy), "{code}");
        }
        for code in ["inference_upstream_quota", "inference_upstream_rejected"] {
            let event = serde_json::json!({"type":"error","error":{"code":code}});
            let Error::Model { code, status } = provider_error(&event) else {
                panic!("{code} is a model error");
            };
            let wait = crate::broker::Retries::default().next(&code, status);
            assert_eq!(wait, None, "{code}");
        }
    }
    #[test]
    fn a_credits_payment_refusal_keeps_its_code() {
        let event = serde_json::json!({"type":"error","error":{"code":"inference_upstream_payment_required"}});
        assert!(matches!(
            provider_error(&event),
            Error::Model { code, status: None } if code == "inference_upstream_payment_required"
        ));
    }
}
