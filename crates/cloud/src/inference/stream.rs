//! Bounded SSE accounting parser. Wire bytes are forwarded without schema rewriting.
use super::*;

#[derive(Default)]
pub(super) struct Accounting {
    pending: Vec<u8>,
    pub usage: Option<(u64, u64)>,
    pub terminal: bool,
}
impl Accounting {
    pub fn push(&mut self, bytes: &[u8]) -> Result<(), ApiError> {
        for byte in bytes {
            self.pending.push(*byte);
            if self.pending.len() > 2 * 1024 * 1024 {
                return Err(ApiError::unavailable("inference_event_too_large"));
            }
            if self.pending.ends_with(b"\n\n") || self.pending.ends_with(b"\r\n\r\n") {
                let event = std::mem::take(&mut self.pending);
                let text = std::str::from_utf8(&event)
                    .map_err(|_| ApiError::unavailable("invalid_inference_stream"))?;
                let data = text
                    .lines()
                    .filter_map(|l| l.strip_prefix("data:").map(str::trim_start))
                    .collect::<Vec<_>>()
                    .join("\n");
                if data.is_empty() || data == "[DONE]" {
                    continue;
                }
                let value: Value = serde_json::from_str(&data)
                    .map_err(|_| ApiError::unavailable("invalid_inference_stream"))?;
                if matches!(
                    value["type"].as_str(),
                    Some(
                        "response.completed"
                            | "response.incomplete"
                            | "response.failed"
                            | "response.cancelled"
                    )
                ) {
                    if self.terminal {
                        return Err(ApiError::unavailable("duplicate_inference_terminal"));
                    }
                    self.terminal = true;
                    let usage = &value["response"]["usage"];
                    let input = usage["input_tokens"].as_u64().filter(|n| *n <= 10_000_000);
                    let output = usage["output_tokens"].as_u64().filter(|n| *n <= 10_000_000);
                    self.usage = input.zip(output);
                }
            }
        }
        Ok(())
    }
}
