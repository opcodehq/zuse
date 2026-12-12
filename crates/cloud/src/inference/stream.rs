//! Bounded SSE accounting parser. Stop at the first terminal frame.
use super::*;

#[derive(Default)]
pub(super) struct Accounting {
    pending: Vec<u8>,
    line: Vec<u8>,
    skip_lf: bool,
    pub usage: Option<(u64, u64)>,
    pub terminal: bool,
}
impl Accounting {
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
        Ok(())
    }
}
