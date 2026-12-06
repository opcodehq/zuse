//! Server-owned task command admission. Version 2 is separately negotiated;
//! an API accepting this shape does not certify an installed guest.
use crate::{
    cloud_assets::Asset,
    session_commands::{CommandBasedOn, SessionCommandPayload},
};
use serde::{Deserialize, Serialize};
pub const VERSION: u32 = 2;
pub const CAPABILITY: &str = "rust-task-command-admission-v2";
pub const MODE: &str = "server-admitted-v2";
/// The computer reports a heartbeat for each live turn (a progress report in
/// the same state with the next revision) at most every
/// [`TURN_HEARTBEAT_MS`] while the turn shows progress, and reports a fixed,
/// non-secret failure class as the error code of a failed or unknown turn.
/// The server ends a turn that stops heartbeating only on such a computer.
pub const LIVENESS_CAPABILITY: &str = "rust-turn-liveness-v1";
pub const TURN_HEARTBEAT_MS: i64 = 60_000;
/// Failure classes a turn's error code can carry (besides older codes such as
/// `agent-turn-failed`, which read as `unknown`). None carries provider text.
pub const FAILURE_CLASSES: &[&str] = &[
    "model_capacity",
    "auth_failed",
    "harness_crash",
    "runtime_lost",
    "network",
    "timeout",
    "stalled",
    "unknown",
];
/// Why a conversation's queued messages wait (its `queueError`): Stop paused
/// the queue (Resume sends them), an earlier message's outcome is unknown
/// (Retry or Discard it), or the computer is asleep (they send on its wake).
pub const QUEUE_PAUSED: &str = "cloud_task_queue_paused";
pub const QUEUE_REVIEW_REQUIRED: &str = "cloud_task_unknown_outcome_review_required";
pub const QUEUE_COMPUTER_ASLEEP: &str = "cloud_task_queue_computer_asleep";
/// The class an execution row's error code reads as.
pub fn failure_class(error_code: Option<&str>) -> Option<&'static str> {
    let code = error_code?;
    if let Some(class) = FAILURE_CLASSES.iter().find(|class| **class == code) {
        return Some(class);
    }
    Some(match code {
        "runtime-process-lost" | "runtime-execution-replaced" | "delivery-outcome-unknown" => {
            "runtime_lost"
        }
        "turn-interrupted" => return None,
        _ => "unknown",
    })
}
/// The computer accepts a run whose files were uploaded straight to it and
/// are referenced as paths in the run's attachments.
pub const DIRECT_UPLOADS_CAPABILITY: &str = "rust-direct-uploads-v1";
/// The computer accepts a run whose access mode differs from the one its task
/// policy was bound with (each message may choose its own access mode).
pub const MESSAGE_ACCESS_MODE_CAPABILITY: &str = "rust-message-access-mode-v1";
/// The computer takes a run with up to [`crate::cloud_assets::MAX_ASSETS`]
/// files and [`crate::cloud_assets::MAX_MESSAGE_BYTES`] of server-held files
/// together (older runtimes: [`crate::cloud_assets::LEGACY_MAX_ASSETS`] and
/// [`crate::cloud_assets::LEGACY_MAX_MESSAGE_BYTES`]).
pub const MESSAGE_ATTACHMENTS_CAPABILITY: &str = "rust-message-attachments-20-v1";
/// The computer reads directly uploaded files (sealed parts in object
/// storage, see [`crate::cloud_assets::Links`]) itself; older runtimes fetch
/// files only inline from the server, which never relays a directly uploaded
/// one (`cloud_runtime_update_required`). Runtimes gained this in the same
/// release as [`MESSAGE_ATTACHMENTS_CAPABILITY`] (0.27.16) and advertise no
/// separate name, so that capability stands for it.
pub const ASSET_LINKS_CAPABILITY: &str = MESSAGE_ATTACHMENTS_CAPABILITY;
/// Whether a run with `files` files, `held_bytes` of them held by the server,
/// needs [`MESSAGE_ATTACHMENTS_CAPABILITY`].
pub fn needs_message_attachments_capability(files: usize, held_bytes: usize) -> bool {
    files > crate::cloud_assets::LEGACY_MAX_ASSETS
        || held_bytes > crate::cloud_assets::LEGACY_MAX_MESSAGE_BYTES
}
/// The computer's guest runtime predates something this message needs; only
/// recreating the computer (onto a current image) updates it.
pub const RUNTIME_OUTDATED: &str = "cloud_computer_runtime_outdated";
pub const MAX_TEXT_BYTES: usize = 128 * 1024;
pub const MAX_QUEUE_ROWS: i64 = 128;
pub const EDIT_LEASE_MS: i64 = 30_000;
/// Prefix of a capability error that means the server definitively refused a
/// command (bad model, access mode, attachment …). The rest is the message
/// to show; the client may build a fresh command instead of retrying it.
pub const TASK_REJECTED_PREFIX: &str = "cloud_task_rejected:";
/// Prefix of a capability error about a message whose delivery outcome is
/// unknown. `review-required`: the server refuses new runs on the
/// conversation until that message is reviewed (retried or discarded).
/// `not-found`: a review found nothing unknown left to review.
pub const TASK_UNKNOWN_OUTCOME_PREFIX: &str = "cloud_task_unknown_outcome:";
/// Capability error for a command the cloud service could not be reached for
/// at all (no connection, a dropped or timed-out request). The client may send
/// the same request again under its same command id once it can connect.
pub const TASK_UNREACHABLE: &str = "cloud_task_unreachable";

/// No implicit resume occurs merely because work was persisted.
#[derive(Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum WakePolicy {
    #[default]
    PreserveSleep,
    ExplicitResume,
}
/// Immutable agent choices saved with a queued item, not mutable conversation defaults.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RunSelection {
    pub harness: crate::HarnessId,
    pub model: String,
    pub reasoning: Option<crate::ReasoningLevel>,
    #[serde(default)]
    pub model_options: serde_json::Map<String, serde_json::Value>,
    pub sandbox: crate::SandboxLevel,
}
impl RunSelection {
    /// Whether a queued message chose the same agent, model, reasoning and
    /// model options as `active` (the running turn), so it can be steered
    /// into that turn. Spellings of one choice are equal: a model alias and
    /// its catalog id, an omitted reasoning or option and its catalog
    /// default, `true` and `"true"`. `catalog` is the active agent's.
    ///
    /// Access mode is not compared: a steer joins the running turn as it
    /// is (its payload carries only the text), so a per-message access
    /// change applies to the next run, never to the turn being steered.
    pub fn steers_into(
        &self,
        active: &RunSelection,
        catalog: Option<&crate::cloud_catalog::CloudAgentModels>,
    ) -> bool {
        if self.harness != active.harness {
            return false;
        }
        let catalog = catalog.filter(|catalog| catalog.id == active.harness);
        self.normalized(catalog) == active.normalized(catalog)
    }
    fn normalized(
        &self,
        catalog: Option<&crate::cloud_catalog::CloudAgentModels>,
    ) -> (
        String,
        Option<crate::ReasoningLevel>,
        std::collections::BTreeMap<String, String>,
    ) {
        let model = catalog.and_then(|catalog| catalog.resolve_model(&self.model));
        let text = |value: &serde_json::Value| match value {
            serde_json::Value::String(text) => text.clone(),
            other => other.to_string(),
        };
        let mut options: std::collections::BTreeMap<String, String> = model
            .map(|model| {
                model
                    .options
                    .iter()
                    .map(|option| (option.id.clone(), option.default_choice.clone()))
                    .collect()
            })
            .unwrap_or_default();
        for (id, value) in &self.model_options {
            options.insert(id.clone(), text(value));
        }
        (
            model.map_or_else(|| self.model.clone(), |model| model.id.clone()),
            self.reasoning
                .or_else(|| model.and_then(crate::Model::default_reasoning)),
            options,
        )
    }
}
pub const QUEUE_RUN_SELECTION_VERSION: u32 = 1;
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Input {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_selection: Option<RunSelection>,
    pub text: String,
    #[serde(default)]
    pub attachments: Vec<Asset>,
    /// Files already uploaded straight to the computer: their absolute paths
    /// there. The server never sees their bytes; the computer checks each is
    /// one of its own uploads when the queued message runs.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub computer_files: Vec<String>,
    /// References remain task-relative until the enrolled guest resolves them.
    #[serde(default)]
    pub file_refs: Vec<String>,
    #[serde(default)]
    pub skill_refs: Vec<String>,
    #[serde(default)]
    pub annotations: Vec<String>,
    #[serde(default)]
    pub as_goal: bool,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Request {
    /// Client-minted once per logical action; retained across lost responses.
    pub command_id: String,
    pub session_id: String,
    pub action: Action,
    #[serde(default)]
    pub wake: WakePolicy,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case", deny_unknown_fields)]
pub enum Action {
    /// Persist an empty conversation before its first command or computer wake.
    #[serde(rename_all = "camelCase")]
    CreateSession { title: Option<String> },
    #[serde(rename_all = "camelCase")]
    Submit {
        message_id: String,
        payload: SessionCommandPayload,
        #[serde(default)]
        attachments: Vec<Asset>,
        #[serde(default)]
        based_on: Option<CommandBasedOn>,
    },
    #[serde(rename_all = "camelCase")]
    Queue {
        queue_id: String,
        message_id: String,
        input: Input,
        #[serde(default)]
        hold_for_turn_end: bool,
    },
    #[serde(rename_all = "camelCase")]
    Edit {
        queue_id: String,
        revision: i64,
        input: Input,
        #[serde(default)]
        lease_id: Option<String>,
    },
    #[serde(rename_all = "camelCase")]
    Delete {
        queue_id: String,
        revision: i64,
        #[serde(default)]
        lease_id: Option<String>,
    },
    #[serde(rename_all = "camelCase")]
    Move {
        queue_id: String,
        revision: i64,
        to_index: usize,
    },
    #[serde(rename_all = "camelCase")]
    SendNow { queue_id: String, revision: i64 },
    #[serde(rename_all = "camelCase")]
    SteerNow {
        queue_id: String,
        revision: i64,
        #[serde(default)]
        based_on: Option<CommandBasedOn>,
    },
    #[serde(rename_all = "camelCase")]
    PauseQueue { paused: bool },
    #[serde(rename_all = "camelCase")]
    ReviewUnknown { interrupted_command_id: String },
    #[serde(rename_all = "camelCase")]
    BeginEdit {
        queue_id: String,
        revision: i64,
        editor_device_id: String,
        editor_instance_id: String,
    },
    #[serde(rename_all = "camelCase")]
    RenewEdit { queue_id: String, lease_id: String },
    #[serde(rename_all = "camelCase")]
    CancelEdit { queue_id: String, lease_id: String },
}
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ExecutionState {
    Queued,
    Starting,
    Running,
    WaitingInput,
    Completed,
    Cancelled,
    Failed,
    OutcomeUnknown,
}
impl ExecutionState {
    pub fn terminal(self) -> bool {
        matches!(
            self,
            Self::Completed | Self::Cancelled | Self::Failed | Self::OutcomeUnknown
        )
    }
}
/// A generation-bound proof from the guest, distinct from a mailbox delivery ACK.
/// Sequence is a durable local counter. Equal revision with different content
/// is a conflict; a lost response retries the exact report without redispatch.
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Progress {
    pub command_id: String,
    pub fingerprint: String,
    pub storage_incarnation_id: String,
    pub revision: i64,
    pub state: ExecutionState,
    #[serde(default)]
    pub turn_id: Option<String>,
    #[serde(default)]
    pub error_code: Option<String>,
}
/// Unresolved paths are private operational binding, not part of the rendered
/// transcript. The original envelope/fingerprint is checked before resolution.
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RuntimeBinding {
    pub version: u32,
    pub policy_revision: i64,
    /// Server-selected current admitted Run, never a caller-selected future turn.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interrupt_command_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interrupt_message_id: Option<String>,
    /// Empty or '.' selects the recorded conversation checkout. Other values
    /// must be relative and remain below that checkout after canonicalization.
    pub cwd_relative: String,
    #[serde(default)]
    pub attachments: Vec<Asset>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<RuntimeSession>,
}

/// API-registered conversation identity. This never carries a harness-native
/// session id or a fabricated guest projection cursor.
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RuntimeSession {
    pub session_id: String,
    pub thread_id: String,
    pub title: Option<String>,
    pub created_at: i64,
}

#[cfg(test)]
mod steer_selection_tests {
    use super::RunSelection;
    use crate::{HarnessId, ReasoningLevel, SandboxLevel, cloud_catalog::CloudAgentModels};
    use serde_json::json;

    fn claude() -> CloudAgentModels {
        serde_json::from_value(json!({"id":"claude-code","name":"Claude Code","defaultModel":"claude-sonnet-5","models":[
            {"id":"claude-opus-5-5","label":"Opus 5.5","reasoningLevels":["low","medium","high","max"],"options":[
                {"id":"contextWindow","label":"Context","defaultChoice":"200k","choices":[{"id":"200k","label":"200K"},{"id":"1m","label":"1M"}]},
                {"id":"fastMode","label":"Fast","defaultChoice":"off","choices":[{"id":"off","label":"Off"},{"id":"on","label":"On"}]}]},
            {"id":"claude-sonnet-5","label":"Sonnet 5","reasoningLevels":["low","medium","high"]}]}))
        .unwrap()
    }
    fn selection(edit: impl FnOnce(&mut RunSelection)) -> RunSelection {
        let mut selection = RunSelection {
            harness: HarnessId::ClaudeCode,
            model: "claude-opus-5-5".into(),
            reasoning: Some(ReasoningLevel::Medium),
            model_options: Default::default(),
            sandbox: SandboxLevel::WorkspaceWrite,
        };
        edit(&mut selection);
        selection
    }

    #[test]
    fn every_spelling_of_the_running_choice_steers() {
        let catalog = claude();
        let active = selection(|_| {});
        for queued in [
            selection(|_| {}),
            selection(|s| s.model = "opus".into()),
            selection(|s| {
                s.model_options
                    .insert("contextWindow".into(), json!("200k"));
                s.model_options.insert("fastMode".into(), json!("off"));
            }),
            selection(|s| s.sandbox = SandboxLevel::DangerFullAccess),
            selection(|s| s.sandbox = SandboxLevel::Auto),
        ] {
            assert!(queued.steers_into(&active, Some(&catalog)), "{queued:?}");
            assert!(active.steers_into(&queued, Some(&catalog)), "{queued:?}");
        }
        // An omitted reasoning is the model's default level.
        let unset = selection(|s| s.reasoning = None);
        let high = selection(|s| s.reasoning = Some(ReasoningLevel::High));
        assert!(unset.steers_into(&high, Some(&catalog)));
        assert!(!unset.steers_into(&active, Some(&catalog)));
        // Option values compare by their text.
        let flagged = selection(|s| {
            s.model_options.insert("fastMode".into(), json!(true));
        });
        let spelled = selection(|s| {
            s.model_options.insert("fastMode".into(), json!("true"));
        });
        assert!(flagged.steers_into(&spelled, Some(&catalog)));
    }

    #[test]
    fn a_different_agent_model_reasoning_or_option_does_not_steer() {
        let catalog = claude();
        let active = selection(|_| {});
        for queued in [
            selection(|s| s.model = "claude-sonnet-5".into()),
            selection(|s| s.model = "sonnet".into()),
            selection(|s| s.reasoning = Some(ReasoningLevel::High)),
            selection(|s| {
                s.model_options.insert("contextWindow".into(), json!("1m"));
            }),
            selection(|s| s.harness = HarnessId::Codex),
        ] {
            assert!(!queued.steers_into(&active, Some(&catalog)), "{queued:?}");
        }
    }

    #[test]
    fn without_a_catalog_only_exact_choices_steer() {
        let active = selection(|_| {});
        assert!(selection(|s| s.sandbox = SandboxLevel::Auto).steers_into(&active, None));
        assert!(!selection(|s| s.model = "opus".into()).steers_into(&active, None));
        // Another agent's catalog never resolves this one's models.
        let mut other = claude();
        other.id = HarnessId::Grok;
        assert!(!selection(|s| s.model = "opus".into()).steers_into(&active, Some(&other)));
    }
}
