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

/// The finished assistant turn whose plan waits for the user's verdict, if
/// the transcript ends in one. The caller decides whether the chat is in plan
/// mode and idle; this only answers whether the last turn reads as a plan:
/// a completed assistant entry with a reply or a proposed plan, no error, no
/// open question, and nothing from the user after it.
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
    proposed.then_some(entry)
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
