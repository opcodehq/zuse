//! Bounded SSE accounting parser. Stop at the first terminal frame.
use super::*;

const STREAMED_TEXT_LIMIT: usize = 16 * 1024 * 1024;

#[derive(Default)]
pub(super) struct Accounting {
    pending: Vec<u8>,
    line: Vec<u8>,
    skip_lf: bool,
    reconcile_text: bool,
    streamed_text: String,
    item_text_start: usize,
    streamed_text_overflow: bool,
    pub usage: Option<(u64, u64)>,
    pub terminal: bool,
}
impl Accounting {
    pub(super) fn new(reconcile_text: bool) -> Self {
        Self {
            reconcile_text,
            ..Default::default()
        }
    }

    pub(super) fn push_chunk(
        &mut self,
        chunk: axum::body::Bytes,
    ) -> Result<axum::body::Bytes, ApiError> {
        if !self.reconcile_text {
            let end = self.push(&chunk)?;
            return Ok(chunk.slice(..end));
        }
        let out = self.push_reconciled(&chunk)?;
        Ok(axum::body::Bytes::from(out))
    }

    /// Number of wire bytes through the first terminal frame (or the whole chunk).
    pub fn push(&mut self, bytes: &[u8]) -> Result<usize, ApiError> {
        if self.terminal {
            return Ok(0);
        }
        for (index, &byte) in bytes.iter().enumerate() {
            if self.skip_lf && byte == b'\n' {
                self.skip_lf = false;
                continue;
            }
            self.skip_lf = byte == b'\r';
            if byte == b'\r' || byte == b'\n' {
                if self.line.is_empty() {
                    self.event()?;
                    if self.terminal {
                        let crlf = byte == b'\r' && bytes.get(index + 1) == Some(&b'\n');
                        return Ok(index + 1 + usize::from(crlf));
                    }
                } else {
                    self.pending.extend_from_slice(&self.line);
                    self.pending.push(b'\n');
                    self.line.clear();
                }
            } else {
                self.line.push(byte);
            }
            if self.pending.len() + self.line.len() > 2 * 1024 * 1024 {
                return Err(ApiError::unavailable("inference_event_too_large"));
            }
        }
        Ok(bytes.len())
    }

    fn push_reconciled(&mut self, bytes: &[u8]) -> Result<Vec<u8>, ApiError> {
        if self.terminal {
            return Ok(Vec::new());
        }
        let mut out = Vec::with_capacity(bytes.len());
        for &byte in bytes {
            if self.skip_lf && byte == b'\n' {
                self.skip_lf = false;
                continue;
            }
            self.skip_lf = byte == b'\r';
            if byte == b'\r' || byte == b'\n' {
                if self.line.is_empty() {
                    self.event_reconciled(&mut out)?;
                    if self.terminal {
                        break;
                    }
                } else {
                    self.pending.extend_from_slice(&self.line);
                    self.pending.push(b'\n');
                    self.line.clear();
                }
            } else {
                self.line.push(byte);
            }
            if self.pending.len() + self.line.len() > 2 * 1024 * 1024 {
                return Err(ApiError::unavailable("inference_event_too_large"));
            }
        }
        Ok(out)
    }

    fn record_terminal(&mut self, value: &Value) {
        if matches!(
            value["type"].as_str(),
            Some(
                "response.completed"
                    | "response.incomplete"
                    | "response.failed"
                    | "response.cancelled"
            )
        ) {
            self.terminal = true;
            let usage = &value["response"]["usage"];
            self.usage = usage["input_tokens"]
                .as_u64()
                .filter(|n| *n <= 10_000_000)
                .zip(usage["output_tokens"].as_u64().filter(|n| *n <= 10_000_000));
        }
    }

    fn event(&mut self) -> Result<(), ApiError> {
        let event = std::mem::take(&mut self.pending);
        let text = std::str::from_utf8(&event)
            .map_err(|_| ApiError::unavailable("invalid_inference_stream"))?;
        let data = text
            .lines()
            .filter_map(|line| line.strip_prefix("data:").map(str::trim_start))
            .collect::<Vec<_>>()
            .join("\n");
        if data.is_empty() || data == "[DONE]" {
            return Ok(());
        }
        let value: Value = serde_json::from_str(&data)
            .map_err(|_| ApiError::unavailable("invalid_inference_stream"))?;
        self.record_terminal(&value);
        Ok(())
    }

    /// Reconcile upstream Responses SSE streams whose final `output_text`
    /// diverges from the `response.output_text.delta` stream (for example,
    /// dropped leading tokens or unstreamed trailing text on plan upstreams),
    /// so strict downstream harnesses do not fail the completed turn.
    fn event_reconciled(&mut self, out: &mut Vec<u8>) -> Result<(), ApiError> {
        let event = std::mem::take(&mut self.pending);
        if event.is_empty() {
            return Ok(());
        }
        let text = std::str::from_utf8(&event)
            .map_err(|_| ApiError::unavailable("invalid_inference_stream"))?;
        let data = text
            .lines()
            .filter_map(|line| line.strip_prefix("data:").map(str::trim_start))
            .collect::<Vec<_>>()
            .join("\n");
        if data.is_empty() || data == "[DONE]" {
            out.extend_from_slice(&event);
            out.push(b'\n');
            return Ok(());
        }
        let mut value: Value = serde_json::from_str(&data)
            .map_err(|_| ApiError::unavailable("invalid_inference_stream"))?;
        self.record_terminal(&value);
        if self.streamed_text_overflow {
            out.extend_from_slice(&event);
            out.push(b'\n');
            return Ok(());
        }
        match value["type"].as_str() {
            Some("response.output_text.delta") => {
                if let Some(delta) = value["delta"].as_str() {
                    if self.streamed_text.len() + delta.len() <= STREAMED_TEXT_LIMIT {
                        self.streamed_text.push_str(delta);
                    } else {
                        self.streamed_text_overflow = true;
                    }
                }
                out.extend_from_slice(&event);
                out.push(b'\n');
            }
            Some("response.output_item.done") if value["item"]["type"] == "message" => {
                let item_text = extract_message_text(&value["item"]);
                let item_streamed = &self.streamed_text[self.item_text_start..];
                if !item_streamed.is_empty() && !item_text.is_empty() && item_text != item_streamed
                {
                    if let Some(suffix) = item_text.strip_prefix(item_streamed) {
                        push_sse_event(
                            out,
                            "response.output_text.delta",
                            &json!({"type": "response.output_text.delta", "delta": suffix}),
                        );
                        if self.streamed_text.len() + suffix.len() <= STREAMED_TEXT_LIMIT {
                            self.streamed_text.push_str(suffix);
                        } else {
                            self.streamed_text_overflow = true;
                        }
                        out.extend_from_slice(&event);
                        out.push(b'\n');
                    } else {
                        tracing::warn!(
                            event = "response.output_item.done",
                            streamed_len = item_streamed.len(),
                            final_len = item_text.len(),
                            "Reconciled mismatched plan stream text"
                        );
                        let replacement = item_streamed.to_owned();
                        replace_message_text(&mut value["item"], &replacement);
                        push_sse_event(out, "response.output_item.done", &value);
                    }
                } else {
                    out.extend_from_slice(&event);
                    out.push(b'\n');
                }
                self.item_text_start = self.streamed_text.len();
            }
            Some("response.completed") => {
                let final_text = value["response"]["output"]
                    .as_array()
                    .map(|items| extract_response_text(items))
                    .unwrap_or_default();
                if !self.streamed_text.is_empty()
                    && !final_text.is_empty()
                    && final_text != self.streamed_text
                {
                    if let Some(suffix) = final_text.strip_prefix(&self.streamed_text) {
                        push_sse_event(
                            out,
                            "response.output_text.delta",
                            &json!({"type": "response.output_text.delta", "delta": suffix}),
                        );
                        if self.streamed_text.len() + suffix.len() <= STREAMED_TEXT_LIMIT {
                            self.streamed_text.push_str(suffix);
                        } else {
                            self.streamed_text_overflow = true;
                        }
                        out.extend_from_slice(&event);
                        out.push(b'\n');
                    } else {
                        tracing::warn!(
                            event = "response.completed",
                            streamed_len = self.streamed_text.len(),
                            final_len = final_text.len(),
                            "Reconciled mismatched plan stream text"
                        );
                        let replacement = self.streamed_text.clone();
                        if let Some(output) = value["response"]["output"].as_array_mut() {
                            replace_response_text(output, &replacement);
                        }
                        push_sse_event(out, "response.completed", &value);
                    }
                } else {
                    out.extend_from_slice(&event);
                    out.push(b'\n');
                }
            }
            _ => {
                out.extend_from_slice(&event);
                out.push(b'\n');
            }
        }
        Ok(())
    }
}

fn extract_message_text(item: &Value) -> String {
    let mut text = String::new();
    if item["type"] != "message" {
        return text;
    }
    if let Some(blocks) = item["content"].as_array() {
        for block in blocks {
            if block["type"] == "output_text"
                && let Some(part) = block["text"].as_str()
            {
                text.push_str(part);
            }
        }
    }
    text
}

fn replace_message_text(item: &mut Value, replacement: &str) {
    if item["type"] != "message" {
        return;
    }
    let mut replaced = false;
    if let Some(blocks) = item["content"].as_array_mut() {
        for block in blocks {
            if block["type"] == "output_text" {
                block["text"] = json!(if replaced { "" } else { replacement });
                replaced = true;
            }
        }
    }
}

fn extract_response_text(items: &[Value]) -> String {
    let mut text = String::new();
    for item in items {
        text.push_str(&extract_message_text(item));
    }
    text
}

fn replace_response_text(items: &mut [Value], replacement: &str) {
    let mut replaced = false;
    for item in items {
        if item["type"] != "message" {
            continue;
        }
        if let Some(blocks) = item["content"].as_array_mut() {
            for block in blocks {
                if block["type"] == "output_text" {
                    block["text"] = json!(if replaced { "" } else { replacement });
                    replaced = true;
                }
            }
        }
    }
}

fn push_sse_event(out: &mut Vec<u8>, event_type: &str, value: &Value) {
    if let Ok(serialized) = serde_json::to_string(value) {
        out.extend_from_slice(b"event: ");
        out.extend_from_slice(event_type.as_bytes());
        out.extend_from_slice(b"\ndata: ");
        out.extend_from_slice(serialized.as_bytes());
        out.extend_from_slice(b"\n\n");
    }
}
