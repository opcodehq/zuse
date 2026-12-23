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
/// non-secret [`FailureClass`] as the error code of a failed or unknown turn.
/// The server ends a turn that stops heartbeating only on such a computer.
///
/// [`FailureClass`]: crate::failure_class::FailureClass
pub const LIVENESS_CAPABILITY: &str = "rust-turn-liveness-v1";
pub const TURN_HEARTBEAT_MS: i64 = 60_000;
/// While its agent holds live background work (background subagents and
/// tasks, background shells the agent tracks) and no turn runs, the computer
/// reports a [`BackgroundWork`] about every [`TURN_HEARTBEAT_MS`], and once
/// more with `tasks: 0` when that work ends. The server keeps the computer
/// awake while the work is live and shows progress, within a bound (see the
/// server's `background_work` module).
pub const BACKGROUND_WORK_PATH: [&str; 2] = ["runtime", "background-work"];
/// One background work report. `quiet_ms` is how long ago the agent last
/// showed progress (any agent event or a change in its background tasks),
/// measured on the computer, so the server never compares two clocks.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BackgroundWork {
    pub storage_incarnation_id: String,
    pub tasks: u32,
    pub quiet_ms: i64,
}
/// Why a conversation's queued messages wait (its `queueError`): Stop paused
/// the queue (Resume sends them), an earlier message's outcome is unknown
/// (Retry or Discard it), or the computer is asleep (they send on its wake).
pub const QUEUE_PAUSED: &str = "cloud_task_queue_paused";
pub const QUEUE_REVIEW_REQUIRED: &str = "cloud_task_unknown_outcome_review_required";
pub const QUEUE_COMPUTER_ASLEEP: &str = "cloud_task_queue_computer_asleep";
/// The computer takes a Slack request as a session command: the server
/// attaches the Slack actor (`{"kind":"slack","member":…}`) to a run or steer,
/// and the run carries its Slack label in [`crate::cloud_commands::CloudSessionCommand::source`].
/// Without it the server sends the request as the member, with the Slack
/// thread named in the text only.
pub const SLACK_SESSION_SOURCE_CAPABILITY: &str = "rust-slack-session-source-v1";
/// The server-sealed launch intent field holding the Slack request a
/// Slack-created chat launches with. Only the server writes it.
pub const LAUNCH_SLACK_SOURCE: &str = "slackSource";
/// The computer settles every message by its claim after any restart on the
/// same disk: one no agent got runs, one an agent got is reported interrupted.
/// It takes a message id again as the next attempt, and reads
/// [`RuntimeBinding::cut_off`]. The server keeps what such a computer already
/// had across its restarts, and retries what was interrupted by itself.
pub const MESSAGE_LIFECYCLE_CAPABILITY: &str = "rust-message-lifecycle-v1";
/// The computer keeps its chats' settings in step with the server's: it takes
/// changes with its lease poll and sends the server a pick made on it. Without
/// it, an Intern's own turns see a pick only once a message carries it.
pub const CONVERSATION_SETTINGS_CAPABILITY: &str = "rust-conversation-settings-v1";
/// In a computer's bootstrap: the server keeps messages it already delivered
/// here, so one no agent got may run after a crash too. Without it the server
/// may have given such a message up, and running it could run it twice.
pub const REDELIVER_FIELD: &str = "redeliverUnstarted";
/// Leads the prompt of an attempt after one that was cut off, from the
/// computer's queue to its agent. The engine takes it off again, so neither
/// the transcript nor an Intern's request shows it.
const CUT_OFF_MARK: &str = "[An earlier attempt at this message was cut off.]\n\n";
pub fn mark_cut_off(prompt: &str) -> String {
    format!("{CUT_OFF_MARK}{prompt}")
}
/// The prompt as it was written, and whether it was marked.
pub fn unmark_cut_off(prompt: &str) -> (&str, bool) {
    prompt
        .strip_prefix(CUT_OFF_MARK)
        .map_or((prompt, false), |written| (written, true))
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
/// Whether a sent message (a history read's `commandAdmissions` row) may be
/// missing from the computer's transcript, so the chat shows it from the
/// server's record: it hasn't finished yet, or its outcome is unknown and
/// not yet reviewed. A finished message is in the transcript, maybe on a
/// page that isn't loaded, and never shows from this record.
pub fn admission_awaits_transcript(row: &serde_json::Value) -> bool {
    match row["executionState"].as_str() {
        Some("accepted" | "queued" | "starting" | "running" | "waiting-input") => true,
        Some("outcome-unknown") => row["unknownReviewed"] != true,
        _ => false,
    }
}
/// Whether the chat shows a sent message from the server's record (see
/// [`admission_awaits_transcript`]). When the transcript's earlier entries
/// aren't loaded (`older_unloaded`), a message sent before the first loaded
/// entry (`first_loaded_at`, epoch millis) belongs to them and doesn't show.
pub fn admission_shown(
    row: &serde_json::Value,
    older_unloaded: bool,
    first_loaded_at: Option<i64>,
) -> bool {
    let sent_at = row["createdAt"].as_i64().unwrap_or_default();
    admission_awaits_transcript(row)
        && !(older_unloaded && first_loaded_at.is_some_and(|first| sent_at < first))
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
#[serde(rename_all = "camelCase")]
pub struct RunSelection {
    pub harness: crate::HarnessId,
    pub model: String,
    pub reasoning: Option<crate::ReasoningLevel>,
    #[serde(default)]
    pub model_options: serde_json::Map<String, serde_json::Value>,
    pub sandbox: crate::SandboxLevel,
    /// Optional explicit payer for this turn (`credits` or a workspace/member
    /// connection). Omitted by older clients; accepted additively by newer
    /// servers without breaking version skew.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub payer: Option<crate::cloud_launch::Payer>,
    /// Plan mode, as the composer showed it. Omitted by older clients: the
    /// message then runs without it, as it always did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<bool>,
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
        if let (Some(a), Some(b)) = (&self.payer, &active.payer)
            && a != b
        {
            return false;
        }
        let catalog = catalog.filter(|catalog| catalog.id == active.harness);
        self.normalized(catalog) == active.normalized(catalog)
    }
    /// Compare against the immutable catalog sealed when the turn started.
    /// A refreshed catalog may have removed this model or changed its defaults.
    pub fn steers_into_with_catalog(
        &self,
        active: &RunSelection,
        current: Option<&crate::cloud_catalog::CloudAgentModels>,
        sealed: Option<&crate::cloud_catalog::CloudAgentModels>,
    ) -> bool {
        let catalog = sealed
            .filter(|c| c.id == active.harness && c.resolve_model(&active.model).is_some())
            .or(current);
        self.steers_into(active, catalog)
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
#[serde(rename_all = "camelCase")]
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
    /// Where the message came from, set only by the server for a request it
    /// took in through Slack (the server refuses it from clients). The
    /// computer shows it as the message's Slack label.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<crate::slack::MessageSource>,
}
impl Input {
    /// Text alone, on the conversation's own settings: what chat apps,
    /// pull request activity and thread reports send.
    pub fn text(text: String) -> Self {
        Self {
            run_selection: None,
            text,
            attachments: vec![],
            computer_files: vec![],
            file_refs: vec![],
            skill_refs: vec![],
            annotations: vec![],
            as_goal: false,
            source: None,
        }
    }
}
pub use crate::messages::{MESSAGE_RECORD_VERSION, MessageRecord, MessageState};
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Request {
    /// Client-minted once per logical action; retained across lost responses.
    pub command_id: String,
    pub session_id: String,
    pub action: Action,
    #[serde(default)]
    pub wake: WakePolicy,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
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
        /// Into the running turn when there is one it fits. A server that
        /// does not know this field leaves the message queued.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        join_turn: bool,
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
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        explicit: bool,
        queue_id: String,
        revision: i64,
        #[serde(default)]
        based_on: Option<CommandBasedOn>,
    },
    #[serde(rename_all = "camelCase")]
    PauseQueue { paused: bool },
    #[serde(rename_all = "camelCase")]
    ReviewUnknown { interrupted_command_id: String },
    /// Try a failed or interrupted message again, as its next attempt.
    #[serde(rename_all = "camelCase")]
    Retry { message_id: String },
    /// Stop showing a failed or interrupted message as open.
    #[serde(rename_all = "camelCase")]
    Dismiss { message_id: String },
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
#[serde(rename_all = "camelCase")]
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
    /// Whether this attempt has done anything yet: true from its first tool
    /// call or first output on, false until then. A runtime from before this
    /// field sends none, which reads as acted: the server retries a lost
    /// attempt by itself only when it provably did nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub acted: Option<bool>,
}
/// Unresolved paths are private operational binding, not part of the rendered
/// transcript. The original envelope/fingerprint is checked before resolution.
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RuntimeBinding {
    pub version: u32,
    pub policy_revision: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_catalog: Option<crate::cloud_catalog::CatalogUpdate>,
    /// Server-selected current admitted Run, never a caller-selected future turn.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interrupt_command_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interrupt_message_id: Option<String>,
    /// Empty or '.' selects the recorded conversation checkout. Other values
    /// must be relative and remain below that checkout after canonicalization.
    pub cwd_relative: String,
    /// An earlier attempt at this message was cut off and may have done part
    /// of the work: the agent is told, the transcript is not.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cut_off: bool,
    #[serde(default)]
    pub attachments: Vec<Asset>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<RuntimeSession>,
}

/// API-registered conversation identity. This never carries a harness-native
/// session id or a fabricated guest projection cursor.
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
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
            payer: None,
            plan: None,
        };
        edit(&mut selection);
        selection
    }

    #[test]
    fn running_model_uses_its_sealed_defaults_after_catalog_refresh() {
        let sealed: CloudAgentModels = serde_json::from_value(json!({"id":"codex","name":"Codex","defaultModel":"gpt-6.1-sol","models":[
            {"id":"gpt-6.1-sol","label":"GPT-6.1-Sol","reasoningLevels":["low","medium","high"],"options":[
                {"id":"serviceTier","label":"Tier","defaultChoice":"default","choices":[{"id":"default","label":"Standard"},{"id":"fast","label":"Fast"}]}]}]})).unwrap();
        let mut current = sealed.clone();
        current.models.clear();
        let active = RunSelection {
            harness: HarnessId::Codex,
            model: "gpt-6.1-sol".into(),
            reasoning: None,
            model_options: Default::default(),
            sandbox: SandboxLevel::WorkspaceWrite,
            payer: None,
            plan: None,
        };
        let mut followup = active.clone();
        followup.reasoning = Some(ReasoningLevel::High);
        followup
            .model_options
            .insert("serviceTier".into(), json!("default"));
        assert!(!followup.steers_into(&active, Some(&current)));
        assert!(followup.steers_into_with_catalog(&active, Some(&current), Some(&sealed)));
        followup
            .model_options
            .insert("serviceTier".into(), json!("fast"));
        assert!(!followup.steers_into_with_catalog(&active, Some(&current), Some(&sealed)));
    }

    #[test]
    fn additive_fields_and_payer_mismatch_are_handled_safely() {
        // Older/newer peers adding unknown fields must deserialize cleanly (version-skew.md).
        let parsed: RunSelection = serde_json::from_value(json!({
            "harness": "claude-code",
            "model": "claude-opus-5-5",
            "reasoning": "high",
            "modelOptions": {},
            "sandbox": "workspace-write",
            "payer": {"kind": "credits"},
            "futureFieldFromNewerClient": true
        }))
        .unwrap();
        assert_eq!(parsed.payer, Some(crate::cloud_launch::Payer::Credits));

        let mut other_payer = parsed.clone();
        other_payer.payer = Some(crate::cloud_launch::Payer::Connection {
            connection_id: "conn-1".into(),
        });
        assert!(!other_payer.steers_into(&parsed, Some(&claude())));
    }

    #[test]
    fn boolean_option_and_its_string_default_are_equivalent() {
        let mut catalog = claude();
        catalog.models[0].options.push(
            serde_json::from_value(json!({
                "id":"enabled","label":"Enabled","defaultChoice":"false",
                "choices":[{"id":"false","label":"Off"},{"id":"true","label":"On"}]
            }))
            .unwrap(),
        );
        let active = selection(|_| {});
        let followup = selection(|s| {
            s.model_options.insert("enabled".into(), json!(false));
        });
        assert!(followup.steers_into(&active, Some(&catalog)));
        let changed = selection(|s| {
            s.model_options.insert("enabled".into(), json!(true));
        });
        assert!(!changed.steers_into(&active, Some(&catalog)));
    }

    #[test]
    fn alias_defaults_and_option_spellings_use_sealed_catalog() {
        let sealed = claude();
        let mut current = sealed.clone();
        current.models.clear();
        let active = selection(|s| s.reasoning = None);
        let followup = selection(|s| {
            s.model = "opus".into();
            s.reasoning = Some(ReasoningLevel::High);
            s.model_options
                .insert("contextWindow".into(), json!("200k"));
            s.model_options.insert("fastMode".into(), json!("off"));
        });
        assert!(followup.steers_into_with_catalog(&active, Some(&current), Some(&sealed)));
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
}
