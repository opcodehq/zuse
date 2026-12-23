//! The review step after a plan-mode turn.
//!
//! Plan mode keeps the agent read-only, so a plan-mode turn ends with a plan
//! the user has to approve before any work happens. Agents finish that turn
//! differently: Codex writes the plan as its final message, Claude proposes it
//! through its exit-plan tool (which Zuse declines while plan mode is on).
//! [`plan_awaiting_review`] reads both shapes off the transcript, so every
//! client (local or cloud chat) offers the same Approve / Keep planning step.
use crate::parts::{MessagePart, MessageStatus};
use crate::schema::{MessageRole, SessionMessageEntry};
use zuse_protocol::ToolCall;
use zuse_protocol::slack::MessageSource;

/// The finished assistant turn whose plan waits for the user's verdict, if
/// the transcript ends in one. The caller decides whether the chat is in plan
/// mode and idle; this only answers whether the last turn reads as a plan:
/// a completed assistant entry with a reply or a proposed plan, no error, no
/// open question, and nothing from the user after it. A review loop's reviewer
/// is in plan mode only to keep it read-only, so its conversation has no plans.
pub fn plan_awaiting_review(transcript: &[SessionMessageEntry]) -> Option<&SessionMessageEntry> {
    let entry = transcript
        .iter()
        .rev()
        .find(|entry| entry.role != MessageRole::System)?;
    if entry.role != MessageRole::Assistant || entry.status != Some(MessageStatus::Complete) {
        return None;
    }
    let mut proposed = false;
    for part in &entry.parts {
        match part {
            MessagePart::Error { .. }
            | MessagePart::Input {
                resolved: false, ..
            } => return None,
            MessagePart::Text { text, .. } if !text.trim().is_empty() => proposed = true,
            MessagePart::Tool { call, .. } if is_plan_exit(call) => proposed = true,
            _ => {}
        }
    }
    (proposed && !transcript.iter().any(asks_for_review)).then_some(entry)
}

fn asks_for_review(entry: &SessionMessageEntry) -> bool {
    entry.parts.iter().any(|part| {
        matches!(
            part,
            MessagePart::MessageSource {
                source: MessageSource::Review {
                    to_reviewer: true,
                    ..
                },
                ..
            }
        )
    })
}

/// An agent's own "leave plan mode" tool (Claude's `ExitPlanMode`).
pub fn is_plan_exit(call: &ToolCall) -> bool {
    let name = match call {
        ToolCall::Unknown { name, .. } => name,
        ToolCall::Mcp { tool, .. } => tool,
        _ => return false,
    };
    let name = name.to_ascii_lowercase();
    name.contains("exitplanmode") || name.contains("exit_plan")
}

/// The message Approve sends: the agent implements its plan in the same
/// conversation once plan mode is off.
pub const IMPLEMENT_PLAN_PROMPT: &str = "Implement the plan.";

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(role: MessageRole, parts: Vec<MessagePart>) -> SessionMessageEntry {
        SessionMessageEntry {
            id: "e".into(),
            role,
            parts,
            created_at: 0,
            device_id: "d".into(),
            status: Some(MessageStatus::Complete),
            continuation_of: None,
            duration_ms: None,
        }
    }

    #[test]
    fn a_finished_review_is_not_a_plan_to_approve() {
        let sent = |to_reviewer| {
            entry(
                MessageRole::User,
                vec![MessagePart::MessageSource {
                    id: "source".into(),
                    source: MessageSource::Review {
                        text: "Review 1 of 2".into(),
                        to_reviewer,
                    },
                }],
            )
        };
        let reply = entry(
            MessageRole::Assistant,
            vec![MessagePart::Text {
                id: "t0".into(),
                text: "Verdict: clean".into(),
            }],
        );
        assert!(plan_awaiting_review(&[sent(true), reply.clone()]).is_none());
        // Nor is the answer to a question the person asks the reviewer.
        let asked = entry(MessageRole::User, vec![]);
        assert!(plan_awaiting_review(&[sent(true), reply.clone(), asked, reply.clone()]).is_none());
        // The chat the findings go back to can still plan.
        assert!(plan_awaiting_review(&[sent(false), reply]).is_some());
    }
}
