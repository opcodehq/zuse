//! The review loop: after a turn that changed files, a second model reviews
//! the change in its own conversation of the same thread, and its findings go
//! back to the writer until nothing blocks or the round limit is reached. The
//! engine hosting the chat owns the loop; clients render it and send requests.
use crate::{HarnessId, ReasoningLevel};
use serde::{Deserialize, Serialize};

/// Reviews per change when nobody chose a number.
pub const DEFAULT_ROUNDS: u32 = 2;
/// The most reviews one change may get.
pub const MAX_ROUNDS: u32 = 5;

/// The agent and model that reviews. `model: None` is the agent's own default.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Reviewer {
    pub harness: HarnessId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<ReasoningLevel>,
}

/// A chat's choice, and the default new chats start from.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ReviewLoopSettings {
    pub enabled: bool,
    /// `None`: the engine picks a model other than the writer's.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reviewer: Option<Reviewer>,
    pub max_rounds: u32,
}

impl Default for ReviewLoopSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            reviewer: None,
            max_rounds: DEFAULT_ROUNDS,
        }
    }
}

impl ReviewLoopSettings {
    pub fn clamped(mut self) -> Self {
        self.max_rounds = self.max_rounds.clamp(1, MAX_ROUNDS);
        self
    }
}

/// `StopReviewLoop` and `ObserveReviewLoop` name the writer's chat.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewLoopRequest {
    pub chat_id: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetReviewLoopRequest {
    pub chat_id: String,
    #[serde(flatten)]
    pub settings: ReviewLoopSettings,
}

/// What the loop is doing now.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ReviewLoopPhase {
    /// Waiting for the writer's next change.
    #[default]
    Idle,
    /// A review is starting or running.
    Reviewing,
    /// The writer has the findings.
    Fixing,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewLoopStatus {
    pub chat_id: String,
    #[serde(flatten)]
    pub settings: ReviewLoopSettings,
    #[serde(default)]
    pub phase: ReviewLoopPhase,
    /// The current or latest round; 0 before the first review.
    #[serde(default)]
    pub round: u32,
    /// Who reviews when `settings.reviewer` is `None`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub automatic_reviewer: Option<Reviewer>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reviewer_chat_id: Option<String>,
    /// Why this chat can't use the loop, for the disabled control.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unavailable: Option<String>,
}

/// How one round stands, shown on its transcript row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ReviewState {
    Reviewing,
    /// Findings wait until the writer's chat is free.
    Found,
    /// Findings went back to the writer.
    Findings,
    /// Nothing blocking.
    Clean,
    /// The last round still had findings.
    CapReached,
    /// The person stopped the loop.
    Stopped,
    /// The person wrote to the chat before the findings were back in it.
    Interrupted,
    /// The review itself failed; `detail` says why.
    Failed,
}

/// One round on the writer's transcript.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewRound {
    pub round: u32,
    pub max_rounds: u32,
    pub reviewer: Reviewer,
    pub reviewer_chat_id: String,
    pub state: ReviewState,
    /// Findings the reviewer calls blocking.
    #[serde(default)]
    pub findings: u32,
    /// Smaller remarks, which never keep the loop going.
    #[serde(default)]
    pub notes: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

impl ReviewRound {
    /// The row's text after the reviewer's name: the same words in every client.
    pub fn summary(&self) -> String {
        let findings = |n: u32| format!("{n} finding{}", if n == 1 { "" } else { "s" });
        let notes = match self.notes {
            0 => String::new(),
            1 => ", 1 note".into(),
            n => format!(", {n} notes"),
        };
        let detail = match &self.detail {
            Some(detail) => format!(": {detail}"),
            None => String::new(),
        };
        // Findings nobody has handled when the loop ends.
        let left = match self.findings {
            0 => String::new(),
            n => format!(", {} left{notes}", findings(n)),
        };
        match self.state {
            ReviewState::Reviewing => "Reviewing the change…".into(),
            ReviewState::Found => {
                format!("{} waiting to be sent{notes}", findings(self.findings))
            }
            ReviewState::Findings => {
                format!("{} sent to the agent{notes}", findings(self.findings))
            }
            ReviewState::Clean => format!("Clean{notes}"),
            ReviewState::CapReached => format!(
                "Stopped after {} round{}{detail}{left}",
                self.round,
                if self.round == 1 { "" } else { "s" },
            ),
            ReviewState::Stopped => format!("Stopped{detail}{left}"),
            ReviewState::Interrupted => format!("Stopped by your message{left}"),
            ReviewState::Failed => format!("Review failed{detail}"),
        }
    }
}

/// Whether `harness` has a mode that can read but not change files.
pub fn can_review(harness: HarnessId) -> bool {
    !matches!(harness, HarnessId::Pi | HarnessId::Muse)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_are_flat_and_rounds_stay_in_range() {
        let request: SetReviewLoopRequest = serde_json::from_value(serde_json::json!({
            "chatId": "c", "enabled": true, "maxRounds": 9, "targetDeviceId": "d",
            "reviewer": { "harness": "codex" }
        }))
        .unwrap();
        assert!(request.settings.enabled);
        assert_eq!(request.settings.clone().clamped().max_rounds, MAX_ROUNDS);
        assert_eq!(request.settings.reviewer.unwrap().harness, HarnessId::Codex);
        let round: ReviewRound = serde_json::from_value(serde_json::json!({
            "round": 1, "maxRounds": 2, "reviewer": { "harness": "codex" },
            "reviewerChatId": "r", "state": "findings", "findings": 1, "notes": 2
        }))
        .unwrap();
        // Only findings are sent; the web client's test has the same words.
        assert_eq!(round.summary(), "1 finding sent to the agent, 2 notes");
        let ended = |state| ReviewRound {
            state,
            ..round.clone()
        };
        assert_eq!(
            ended(ReviewState::Found).summary(),
            "1 finding waiting to be sent, 2 notes"
        );
        assert_eq!(
            ended(ReviewState::Interrupted).summary(),
            "Stopped by your message, 1 finding left, 2 notes"
        );
        let bare: SetReviewLoopRequest =
            serde_json::from_value(serde_json::json!({ "chatId": "c" })).unwrap();
        assert_eq!(bare.settings, ReviewLoopSettings::default());
    }
}
