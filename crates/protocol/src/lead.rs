//! The lead: one Intern per computer that answers the owner's own chats when
//! they stop. It has its own place above the other Interns, and shows each
//! stopped chat as a card with the answer it would send.
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// Advertised by computers that can run a lead.
pub const CAPABILITY: &str = "lead-v1";
/// The Intern every client means by the lead. The engine makes it the first
/// time its mode is set, so two clients never start two.
pub const INTERN_ID: &str = "lead";
/// Longest answer, in characters.
pub const REPLY_MAX_CHARS: usize = 2000;
/// Longest line on a card saying what the chat needs, in characters.
pub const ASK_MAX_CHARS: usize = 400;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum LeadMode {
    /// It looks at nothing by itself; its chat still answers.
    Off,
    /// The owner sends every answer.
    Ask,
    /// It answers by itself, and asks about what is the owner's to decide.
    Auto,
}

/// Carried by the lead's [`crate::interns::Intern`], and only by it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Lead {
    pub mode: LeadMode,
    /// The chats that wait for the owner. The engine derives them when it
    /// reports the Intern.
    #[serde(default)]
    pub cases: Vec<LeadCase>,
}

/// One stopped chat with the lead's answer. It goes once it is answered,
/// skipped, or the chat moves on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LeadCase {
    pub id: String,
    pub chat_id: String,
    pub title: String,
    /// What the chat needs from the owner, in one plain line.
    pub ask: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(as = "Option<Vec<LeadImage>>", optional)]
    pub images: Vec<LeadImage>,
    /// What the lead would answer.
    pub reply: String,
    /// Epoch milliseconds.
    #[ts(type = "number")]
    pub stopped_at: i64,
}

/// A picture the chat's agent made, kept with the case so a later one saved
/// over it changes nothing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LeadImage {
    pub name: String,
    pub path: String,
    /// The answer that picks this one, when the pictures are versions to
    /// choose from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub reply: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum LeadCommand {
    /// Owner only. Starts the lead when this computer has none.
    SetMode {
        mode: LeadMode,
        /// What a new lead runs on. Without it the engine picks the agent the
        /// owner used last.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        model: Option<crate::interns::InternModel>,
    },
    /// The lead's answer for a chat it was told about. In Auto the engine
    /// sends it, unless it asks the owner, has pictures, or the chat was
    /// answered too often in a row; otherwise the owner gets a card.
    Answer {
        case_id: String,
        ask: String,
        reply: String,
        /// Taken from the pictures listed with the chat.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        #[ts(as = "Option<Vec<LeadImage>>", optional)]
        images: Vec<LeadImage>,
        /// The owner has to decide this one, also in Auto.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[ts(as = "Option<bool>", optional)]
        asks_owner: bool,
    },
    /// Send an answer into the chat of a card.
    Send { case_id: String, text: String },
    /// Leave the chat until it stops again.
    Skip { case_id: String },
}

/// Names the point a chat stopped at and when: its last finished turn, or its
/// failure. `None` while it runs or waits for an answer to a question.
pub fn chat_stop(session: &crate::Session) -> Option<(String, chrono::DateTime<chrono::Utc>)> {
    match session.status {
        crate::SessionStatus::Idle => Some((
            session.last_completed_turn.clone()?,
            session.last_completed_turn_at?,
        )),
        crate::SessionStatus::Errored => {
            let at = session.last_urgent_at?;
            Some((format!("failed-{}", at.timestamp_millis()), at))
        }
        _ => None,
    }
}
