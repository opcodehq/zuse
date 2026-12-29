//! A context compaction, as agents report one: a tool call of its own.
use zuse_protocol::ToolCall;

pub fn is_compaction(call: &ToolCall) -> bool {
    matches!(call, ToolCall::Unknown { name, input: None } if name == "Compact context")
}

/// "Context reduced from 182000 to 24000 tokens." → `(182000, 24000)`.
pub fn compaction_tokens(output: &str) -> Option<(u64, u64)> {
    let mut numbers = output
        .split(|c: char| !c.is_ascii_digit())
        .filter_map(|run| run.parse().ok());
    Some((numbers.next()?, numbers.next()?))
}

#[cfg(test)]
mod tests {
    use crate::parts::{MessagePart, fold_event_into_parts};
    use crate::step_summary::summarize_steps;
    use zuse_protocol::{AgentEvent, ToolCall};

    use super::*;

    fn settled(name: &str) -> Vec<MessagePart> {
        let mut parts = Vec::new();
        for event in [
            AgentEvent::ToolCall {
                id: "call".into(),
                call: ToolCall::Unknown {
                    name: name.into(),
                    input: None,
                },
            },
            AgentEvent::ToolResult {
                id: "call".into(),
                is_error: false,
                output: Some("Context reduced from 182000 to 24000 tokens.".into()),
                diff: None,
            },
        ] {
            fold_event_into_parts(&mut parts, &event);
        }
        parts
    }

    fn output(part: &MessagePart) -> Option<&str> {
        match part {
            MessagePart::Tool { output, .. } => output.as_deref(),
            _ => None,
        }
    }

    #[test]
    fn a_transcript_keeps_the_sizes_of_a_compaction_and_no_other_output() {
        let kept = settled("Compact context");
        assert_eq!(
            output(&kept[0]).and_then(compaction_tokens),
            Some((182_000, 24_000))
        );
        assert_eq!(output(&settled("Other")[0]), None);
        assert_eq!(compaction_tokens("Context compacted."), None);

        let entry = serde_json::from_value(serde_json::json!({
            "id": "entry", "role": "assistant", "parts": kept, "createdAt": 0,
            "deviceId": "device", "status": "complete",
        }))
        .unwrap();
        let phone = summarize_steps(&entry);
        assert_eq!(output(&phone.parts[0]), output(&entry.parts[0]));
    }
}
