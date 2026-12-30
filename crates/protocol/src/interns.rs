//! Durable coordinator contracts shared by all application clients.
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

pub const CAPABILITY: &str = "interns.v1";

/// Reserved scope key for workspace-wide shared team memory (backed by
/// `/team-memory/` on Drive for cloud workspaces, and local `intern_files`
/// under this key on desktop).
pub const TEAM_MEMORY_SCOPE: &str = "__team__";
/// Short index file at the root of shared team memory, auto-injected into turns.
pub const TEAM_MEMORY_INDEX: &str = "TEAM.md";

pub const REACTIONS: &[(&str, &str)] = &[
    ("👍", "Like"),
    ("👎", "Dislike"),
    ("❤️", "Love"),
    ("😂", "Laugh"),
    ("🎉", "Celebrate"),
];

/// Feedback on a single message in the active coordinator conversation.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InternReaction {
    pub chat_id: String,
    pub entry_id: String,
    pub emoji: Option<String>,
    pub excerpt: String,
    pub on_reply: bool,
}

/// Prefix of a coordinator conversation's id: `zapper-<intern>-<n>`. Chat
/// ids are stored and older desktops, servers, computers and phones only
/// recognise this pre-rename prefix, so new ids keep it.
pub const COORDINATOR_CHAT_PREFIX: &str = legacy::COORDINATOR_CHAT_PREFIX;
/// Every coordinator id prefix a reader accepts: the minted one, the one a
/// pre-release build of the rename minted, and the one from before Zots
/// were renamed Zappers.
pub const COORDINATOR_CHAT_PREFIXES: [&str; 3] = [
    COORDINATOR_CHAT_PREFIX,
    legacy::RENAMED_COORDINATOR_CHAT_PREFIX,
    legacy::ZOT_COORDINATOR_CHAT_PREFIX,
];
/// The coordinator conversation a new Intern starts with. The engine that
/// creates the Intern names it this way, so a cloud Intern's first
/// conversation is known from its launch before its computer publishes it.
pub fn first_coordinator_chat(intern_id: &str) -> String {
    format!("{COORDINATOR_CHAT_PREFIX}{intern_id}-0")
}

/// Prefix of a thread an Intern delegated: `zapper-worker-<commandId>`, kept
/// from before the rename for the same reason as [`COORDINATOR_CHAT_PREFIX`].
pub const WORKER_CHAT_PREFIX: &str = legacy::WORKER_CHAT_PREFIX;
/// Every thread id prefix a reader accepts (see [`COORDINATOR_CHAT_PREFIXES`]).
pub const WORKER_CHAT_PREFIXES: [&str; 3] = [
    WORKER_CHAT_PREFIX,
    legacy::RENAMED_WORKER_CHAT_PREFIX,
    legacy::ZOT_WORKER_CHAT_PREFIX,
];

/// Whether `chat_id` is the id a delegate command must give its thread.
pub fn worker_chat_id_for(chat_id: &str, command_id: &str) -> bool {
    WORKER_CHAT_PREFIXES
        .iter()
        .any(|prefix| chat_id.strip_prefix(prefix) == Some(command_id))
}

/// Names from before Zappers were renamed Interns (plus older Zot names).
/// Saved data, running coordinators, older clients and older peer engines still
/// use them, so every reader accepts them. Legacy, remove after one release.
pub mod legacy {
    /// Advertised beside [`super::CAPABILITY`] so older clients still find Interns.
    pub const CAPABILITY: &str = "zappers.v1";
    /// Capability from before Zots were renamed Zappers.
    pub const ZOT_CAPABILITY: &str = "zots.v1";
    /// The Intern id field in commands, file/event/issue requests and events.
    pub const ID_FIELD: &str = "zapperId";
    /// Older Zot id field.
    pub const ZOT_ID_FIELD: &str = "zotId";
    /// Coordinator chat ids minted before the rename: `zapper-<intern>-<n>`.
    pub const COORDINATOR_CHAT_PREFIX: &str = "zapper-";
    /// Coordinator chat ids minted before Zots were renamed: `zot-<intern>-<n>`.
    pub const ZOT_COORDINATOR_CHAT_PREFIX: &str = "zot-";
    /// Thread chat ids minted before the rename: `zapper-worker-<commandId>`.
    pub const WORKER_CHAT_PREFIX: &str = "zapper-worker-";
    /// Thread chat ids minted before Zots were renamed: `zot-worker-<commandId>`.
    pub const ZOT_WORKER_CHAT_PREFIX: &str = "zot-worker-";
    /// Chat id prefixes a pre-release build of the rename minted; read only.
    pub const RENAMED_COORDINATOR_CHAT_PREFIX: &str = "intern-";
    pub const RENAMED_WORKER_CHAT_PREFIX: &str = "intern-worker-";
    /// Profile folder holding Intern state before the rename.
    pub const DATA_DIR: &str = "zappers";
    /// Profile folder holding state before Zots were renamed Zappers.
    pub const ZOT_DATA_DIR: &str = "zots";
    /// Environment the engine gave Intern MCP servers before the rename.
    pub const COORDINATOR_ENV: &str = "ZUSE_ZAPPER_ID";
    pub const WORKER_ENV: &str = "ZUSE_ZAPPER_WORKER_ID";
    pub const ZOT_COORDINATOR_ENV: &str = "ZUSE_ZOT_ID";
    pub const ZOT_WORKER_ENV: &str = "ZUSE_ZOT_WORKER_ID";
    /// Engine-to-engine worker placement.
    pub const BIND_WORKER: &str = "BindZapperWorker";
    /// Cloud computer purpose & launch keys before the rename.
    pub const COMPUTER_PURPOSE: &str = "zapper";
    pub const THREAD_COMPUTER_PURPOSE: &str = "zapper-thread";
    pub const LAUNCH_CAPABILITY: &str = "rust-zapper-launch-v1";
    pub const LAUNCH_KEY: &str = "zapperLaunch";
    pub const LAUNCH_FIELD: &str = "zapper";
    pub const COMPUTER_INTERN_FIELD: &str = "zapperId";
    pub const THREAD_FIELD: &str = "zapperThread";
    /// MCP tool names before the rename, with their current names.
    pub const TOOLS: &[(&str, &str)] = &[
        ("zapper_command", "intern_command"),
        ("zapper_files", "intern_files"),
        ("zapper_events", "intern_events"),
        ("zapper_issue", "intern_issue"),
        ("zapper_acknowledge", "intern_acknowledge"),
        ("zapper_automation", "intern_automation"),
        ("zapper_slack", "intern_slack"),
        ("zapper_discord", "intern_discord"),
        ("zapper_website", "intern_website"),
        ("zot_command", "intern_command"),
        ("zot_files", "intern_files"),
        ("zot_events", "intern_events"),
        ("zot_issue", "intern_issue"),
        ("zot_acknowledge", "intern_acknowledge"),
    ];
    /// Engine-internal request fields before the rename, with their current names.
    const FIELDS: &[(&str, &str)] = &[
        (ID_FIELD, "internId"),
        ("_zapperActor", "_internActor"),
        ("_zapperWorkerChatId", "_internWorkerChatId"),
    ];
    /// Older Zot request fields accepted on read.
    const ZOT_FIELDS: &[(&str, &str)] = &[
        (ZOT_ID_FIELD, "internId"),
        ("_zotActor", "_internActor"),
        ("_zotWorkerChatId", "_internWorkerChatId"),
    ];

    /// The current name of a pre-rename MCP tool.
    pub fn current_tool(name: &str) -> Option<&'static str> {
        TOOLS
            .iter()
            .find(|(old, _)| *old == name)
            .map(|(_, new)| *new)
    }
    /// Rename pre-rename request fields to their current names. A legacy
    /// field never overrides a current one that is already present.
    pub fn from_legacy_params(mut params: serde_json::Value) -> serde_json::Value {
        if let Some(object) = params.as_object_mut() {
            for (old, new) in FIELDS.iter().chain(ZOT_FIELDS.iter()) {
                if let Some(value) = object.remove(*old) {
                    object.entry(*new).or_insert(value);
                }
            }
        }
        params
    }

    /// The same request as an engine from before the rename reads it, for
    /// forwarding to a peer that may not be upgraded yet. Upgraded engines
    /// accept these names too. Current fields win over stale legacy ones.
    pub fn to_legacy_params(mut params: serde_json::Value) -> serde_json::Value {
        if let Some(object) = params.as_object_mut() {
            for (old, new) in FIELDS {
                if let Some(value) = object.remove(*new) {
                    object.insert((*old).to_owned(), value);
                }
            }
            // Older engines only accept the old thread id prefix on delegate.
            if let Some(worker) = object
                .get_mut("action")
                .filter(|action| action["type"] == "delegate")
                .and_then(|action| action.get_mut("worker"))
                && let Some(id) = worker["chatId"].as_str()
                && let Some(rest) = id.strip_prefix(RENAMED_WORKER_CHAT_PREFIX)
            {
                worker["chatId"] = format!("{WORKER_CHAT_PREFIX}{rest}").into();
            }
        }
        params
    }

    /// Method names from before Zots were renamed Zappers, with their
    /// current names. Hosted web tabs and engines from before this rename
    /// (forwarding to a peer) still send them.
    pub const ZOT_METHODS: &[(&str, &str)] = &[
        ("ZotCommand", crate::control::INTERN_COMMAND),
        ("WatchZots", crate::control::WATCH_INTERNS),
        ("ZotFiles", crate::control::INTERN_FILES),
        ("ZotEvents", crate::control::INTERN_EVENTS),
        ("ZotIssue", crate::control::INTERN_ISSUE),
        ("AckZotEvents", crate::control::ACK_INTERN_EVENTS),
        ("BindZotWorker", crate::control::BIND_INTERN_WORKER),
    ];

    /// A reply to a call made under a pre-rename method name, in the shape a
    /// caller from before the rename reads: `zapperId` on events, and
    /// `zappers`/`zapperComputers` with `zapper`/`zapperId` on cloud lists.
    pub fn reply_to_legacy(current: &str, reply: serde_json::Value) -> serde_json::Value {
        use crate::{control, methods};
        match current {
            control::INTERN_EVENTS => events_to_legacy(reply),
            methods::CLOUD_INTERNS => rename_list(reply, "interns", "zappers", |snapshot| {
                if let Some(object) = snapshot.as_object_mut()
                    && let Some(intern) = object.remove("intern")
                {
                    object.entry(LAUNCH_FIELD).or_insert(intern);
                }
            }),
            methods::CLOUD_INTERN_COMPUTERS => {
                rename_list(reply, "internComputers", "zapperComputers", |computer| {
                    if let Some(launch) = computer.get_mut("launch") {
                        *launch = to_legacy_params(launch.take());
                    }
                    *computer = to_legacy_params(computer.take());
                })
            }
            _ => reply,
        }
    }
    fn rename_list(
        mut reply: serde_json::Value,
        from: &str,
        to: &str,
        item: impl Fn(&mut serde_json::Value),
    ) -> serde_json::Value {
        if let Some(object) = reply.as_object_mut()
            && let Some(mut list) = object.remove(from)
        {
            list.as_array_mut().into_iter().flatten().for_each(item);
            object.insert(to.to_owned(), list);
        }
        reply
    }

    /// Events as a client from before the rename reads them (`zapperId`).
    pub fn events_to_legacy(events: serde_json::Value) -> serde_json::Value {
        rename_event_id(events, "internId", ID_FIELD)
    }
    /// Events as a pre-Zapper client reads them (`zotId`).
    pub fn events_to_zot_legacy(events: serde_json::Value) -> serde_json::Value {
        rename_event_id(events, "internId", ZOT_ID_FIELD)
    }
    /// Events from an engine from before the rename, with current names.
    pub fn events_from_legacy(events: serde_json::Value) -> serde_json::Value {
        rename_event_id(
            rename_event_id(events, ID_FIELD, "internId"),
            ZOT_ID_FIELD,
            "internId",
        )
    }
    fn rename_event_id(mut events: serde_json::Value, from: &str, to: &str) -> serde_json::Value {
        for event in events.as_array_mut().into_iter().flatten() {
            if let Some(object) = event.as_object_mut()
                && let Some(id) = object.remove(from)
            {
                object.insert(to.to_owned(), id);
            }
        }
        events
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct InternRepository {
    pub device_id: String,
    pub space_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct InternModel {
    pub harness: String,
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub model_options: Option<serde_json::Map<String, serde_json::Value>>,
}

/// A read-only copy of an Intern living on a cloud computer, published by the
/// computer after each change so it can be read while the computer sleeps.
/// `files` holds the Intern's text files up to [`SNAPSHOT_FILE_BYTES`] each.
#[derive(Debug, Clone, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct InternSnapshot {
    /// Published under its pre-rename name: servers from before Zappers were
    /// renamed Interns refuse a copy without it.
    #[serde(rename = "zapper", alias = "intern")]
    pub intern: Intern,
    pub files: Vec<InternFile>,
    /// Events not yet acknowledged.
    pub events: Vec<InternEvent>,
    /// Logical worker chat id to the computer and session that execute it.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub threads: std::collections::BTreeMap<String, InternCloudThread>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct InternCloudThread {
    pub workspace_id: String,
    pub session_id: String,
}
/// Largest file a snapshot carries; open bigger ones on the computer.
pub const SNAPSHOT_FILE_BYTES: usize = 64 * 1024;

/// `purpose` of a cloud computer created to host an Intern's coordinator. It
/// takes the size and plan rules of any computer and sleeps between turns.
pub const COMPUTER_PURPOSE: &str = "intern";

/// Advertised by runtimes that create their Intern from the computer's own
/// launch (see [`LAUNCH_KEY`]) instead of waiting for a second request.
pub const LAUNCH_CAPABILITY: &str = "rust-intern-launch-v1";
/// `request_config` and bootstrap key carrying the sealed Intern creation
/// command of an Intern computer.
pub const LAUNCH_KEY: &str = "internLaunch";
/// The launch-request field carrying the Intern creation command.
pub const LAUNCH_FIELD: &str = "intern";

/// Workspace-row field naming what a cloud computer is for. An Intern's
/// computer carries [`COMPUTER_PURPOSE`]: it belongs to its Intern and is
/// never listed as a chat.
pub const COMPUTER_PURPOSE_FIELD: &str = "computerPurpose";
/// Workspace-row field naming the Intern that owns an Intern computer.
pub const COMPUTER_INTERN_FIELD: &str = "internId";
/// `computerPurpose` of a computer a cloud Intern started for one of its
/// threads. It belongs to that Intern: it is listed (the Intern shows it
/// above its composer) but never as a project chat.
pub const THREAD_COMPUTER_PURPOSE: &str = "intern-thread";
/// Workspace-row field (and `request_config` key) carrying a thread
/// computer's link to its Intern, a
/// [`crate::cloud_orchestration::InternThread`]. The server stamps it when
/// it creates the computer, so the row is never listed without it.
pub const THREAD_FIELD: &str = "internThread";

/// The Intern link a listed cloud workspace row carries, when the computer
/// runs one of an Intern's threads. Rows from older servers carry none.
pub fn thread_link(row: &serde_json::Value) -> Option<crate::cloud_orchestration::InternThread> {
    let value = row
        .get(THREAD_FIELD)
        .or_else(|| row.get(legacy::THREAD_FIELD))?;
    serde_json::from_value(value.clone())
        .ok()
        .filter(|link: &crate::cloud_orchestration::InternThread| !link.intern_id.is_empty())
}

/// Whether a listed cloud workspace row is an Intern's: its own computer or
/// one running a thread of it. Neither is ever a project chat.
pub fn intern_owned_row(row: &serde_json::Value) -> bool {
    matches!(
        row.get(COMPUTER_PURPOSE_FIELD).and_then(|p| p.as_str()),
        Some(
            COMPUTER_PURPOSE
                | THREAD_COMPUTER_PURPOSE
                | legacy::COMPUTER_PURPOSE
                | legacy::THREAD_COMPUTER_PURPOSE
        )
    ) || thread_link(row).is_some()
}
/// Sent on `GET /v1/cloud/workspaces` by every app that tells an Intern's
/// rows from chats. The server never lists an Intern computer, and lists a
/// Intern thread computer only when this is set: an older app would show
/// either as a plain chat.
pub const CHATS_ONLY_QUERY: &str = "chats";

/// `archived=false` on `GET /v1/cloud/workspaces` leaves archived chats out.
/// Apps ask for them only where they show them; one that doesn't say is from
/// before this and gets them all.
pub const ARCHIVED_QUERY: &str = "archived";

/// The launch key of an Intern's computer: one computer per Intern. The
/// server stores it as the creation's idempotency key, so it keeps its name
/// from before Zappers were renamed Interns: a retry from any app version
/// finds the same computer.
pub fn computer_key(intern_id: &str) -> String {
    format!("zapper:{intern_id}")
}

/// Where a desktop's call to a cloud Intern goes: a new computer created
/// for it, or the computer it already lives on. It is the only way a call
/// names a cloud Intern, so no call reaches the relay without one.
#[derive(Debug, Clone, PartialEq)]
pub enum CloudInternTarget {
    /// Create the Intern's computer with this launch request (an object).
    Create(serde_json::Value),
    /// The non-empty workspace id of the computer the Intern lives on.
    Computer(String),
}

/// Call fields carrying a [`CloudInternTarget`] and the account it was
/// chosen under. Private to this type: senders and the engine go through it.
const TARGET_CREATE: &str = "cloudCreate";
const TARGET_COMPUTER: &str = "cloudWorkspaceId";
const TARGET_ACCOUNT: &str = "expectedAccountId";
const TARGET_ORGANIZATION: &str = "expectedOrganizationId";

/// Why a call that names a cloud Intern cannot be made, in the owner's words.
pub const TARGET_UNKNOWN: &str =
    "This Intern's cloud computer isn't ready yet. Wait a moment and try again.";

impl CloudInternTarget {
    /// The computer `workspace` names, unless it names none.
    pub fn computer(workspace: &str) -> Option<Self> {
        let workspace = workspace.trim();
        (!workspace.is_empty()).then(|| Self::Computer(workspace.to_owned()))
    }

    /// A launch request for a new Intern computer, unless it is not one.
    pub fn create(request: serde_json::Value) -> Option<Self> {
        request.is_object().then_some(Self::Create(request))
    }

    /// Address `params` to this target, for the account the target was
    /// chosen under.
    pub fn attach(
        self,
        params: &mut serde_json::Value,
        account: Option<&str>,
        organization: Option<&str>,
    ) {
        let Some(fields) = params.as_object_mut() else {
            return;
        };
        fields.remove(TARGET_CREATE);
        fields.remove(TARGET_COMPUTER);
        match self {
            Self::Create(request) => fields.insert(TARGET_CREATE.into(), request),
            Self::Computer(workspace) => fields.insert(TARGET_COMPUTER.into(), workspace.into()),
        };
        fields.insert(TARGET_ACCOUNT.into(), serde_json::json!(account));
        fields.insert(TARGET_ORGANIZATION.into(), serde_json::json!(organization));
    }

    /// Whether `params` is addressed to a cloud Intern at all.
    pub fn addressed(params: &serde_json::Value) -> bool {
        params.get(TARGET_CREATE).is_some() || params.get(TARGET_COMPUTER).is_some()
    }

    /// Take the target and its account out of `params` an engine received:
    /// `(target, expected account, expected organization)`. A call that
    /// names no usable target is refused with [`TARGET_UNKNOWN`].
    pub fn take(
        params: &mut serde_json::Value,
    ) -> Result<(Self, Option<String>, Option<String>), String> {
        let fields = params.as_object_mut().ok_or(TARGET_UNKNOWN)?;
        let create = fields.remove(TARGET_CREATE);
        let computer = fields.remove(TARGET_COMPUTER);
        let text = |value: Option<serde_json::Value>| {
            value.and_then(|value| value.as_str().map(str::to_owned))
        };
        let account = text(fields.remove(TARGET_ACCOUNT));
        let organization = text(fields.remove(TARGET_ORGANIZATION));
        let target = match (create, computer) {
            (Some(create), None) => Self::create(create),
            (None, Some(computer)) => computer.as_str().and_then(Self::computer),
            _ => None,
        }
        .ok_or_else(|| TARGET_UNKNOWN.to_owned())?;
        Ok((target, account, organization))
    }
}

/// The computer a `cloud.create` reply carries: the engine wraps the
/// server's `{"workspace": row}` answer as `{"workspace": answer}`. `None`
/// when the reply names no computer.
pub fn created_computer(reply: &serde_json::Value) -> Option<&serde_json::Value> {
    let answer = &reply["workspace"];
    let row = answer.get("workspace").unwrap_or(answer);
    row["workspaceId"]
        .as_str()
        .is_some_and(|id| !id.trim().is_empty())
        .then_some(row)
}

/// A cloud workspace row that is an Intern's computer, not a chat.
pub fn is_computer_row(row: &serde_json::Value) -> bool {
    matches!(
        row[COMPUTER_PURPOSE_FIELD].as_str(),
        Some(COMPUTER_PURPOSE | legacy::COMPUTER_PURPOSE)
    )
}

/// What an Intern's computer is doing, read from its workspace row: the
/// Intern shows it beside its own status.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ComputerStatus {
    Starting,
    Running,
    Asleep,
    Failed,
}

impl ComputerStatus {
    /// `None` for a computer on its way out (deleting, deleted, archived).
    pub fn of(row: &serde_json::Value) -> Option<Self> {
        let state = row["state"].as_str().unwrap_or_default();
        let desired = row["desiredState"].as_str().unwrap_or_default();
        if matches!(desired, "deleted" | "archived")
            || matches!(state, "deleting" | "deleted" | "archiving" | "archived")
        {
            return None;
        }
        // Retry of a failed set-up stops the runtime and starts it again.
        let repair = &row["runtimeRepair"];
        if repair["operationId"].is_string()
            && !matches!(
                repair["state"].as_str(),
                Some("ready" | "failed" | "attention-required") | None
            )
        {
            return Some(Self::Starting);
        }
        // A step that failed leaves the state on set-up until someone retries.
        let step_failed = row["preparation"]
            .as_object()
            .is_some_and(|steps| steps.values().any(|step| step["state"] == "failed"));
        Some(match state {
            "failed" | "error" => Self::Failed,
            "paused" | "pausing" => Self::Asleep,
            "ready" | "running" | "active" => Self::Running,
            _ if step_failed || crate::cloud_computers::RefusedStart::of(row).is_some() => {
                Self::Failed
            }
            _ => Self::Starting,
        })
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Starting => "Computer starting",
            Self::Running => "Computer running",
            Self::Asleep => "Computer asleep",
            Self::Failed => "Computer failed to start",
        }
    }
}

/// The Intern a computer's launch creates, shown until the computer
/// publishes the real one (a computer still starting, or one that failed
/// before it could).
pub fn launch_placeholder(launch: &serde_json::Value) -> Option<Intern> {
    let command = parse_command(launch.clone()).ok()?;
    let InternAction::Create { config } = command.action else {
        return None;
    };
    (!command.intern_id.is_empty()).then(|| Intern {
        coordinator_chat_id: first_coordinator_chat(&command.intern_id),
        id: command.intern_id,
        revision: 0,
        activity_revision: 0,
        config,
        status: InternStatus::Active,
        previous_coordinator_chats: vec![],
        workers: vec![],
        decisions: vec![],
        issues: vec![],
        lead: None,
        folders: vec![],
        folder_ids: None,
    })
}

impl InternModel {
    /// The coordinator model a cloud Intern runs on, decided by its computer's
    /// launch: the harness that executes `model` for `agent` (Zuse's own for
    /// credit and native subscription models), that model and its options.
    pub fn for_launch(
        agent: crate::HarnessId,
        model: &str,
        options: &serde_json::Map<String, serde_json::Value>,
    ) -> Self {
        let harness = crate::cloud_launch::Billing::of(agent, model)
            .map_or(agent, crate::cloud_launch::Billing::harness);
        Self {
            harness: String::from(harness),
            model: Some(model.to_owned()),
            model_options: (!options.is_empty()).then(|| options.clone()),
        }
    }
}

/// Why an Intern computer's launch can't carry `command`, or `None` when it
/// can: a new Intern (Create, with ids) whose coordinator runs on exactly the
/// computer's launch model.
pub fn launch_refusal(command: &InternCommand, coordinator: &InternModel) -> Option<&'static str> {
    let InternAction::Create { config } = &command.action else {
        return Some("intern_launch_requires_create");
    };
    if command.command_id.trim().is_empty() || command.intern_id.trim().is_empty() {
        return Some("intern_launch_ids_required");
    }
    if config.coordinator_model != *coordinator {
        return Some("intern_launch_model_mismatch");
    }
    None
}

/// Threads a new Intern may run at once: the most the engine allows, so the
/// limit never decides for it. How many it starts is the Intern's judgement
/// (see the guides); a user can still set a lower limit.
pub const DEFAULT_MAX_CONCURRENT_WORKERS: u32 = 32;

fn enabled() -> bool {
    true
}
fn is_enabled(value: &bool) -> bool {
    *value
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct InternConfig {
    /// Owner opt-in. A weekly background turn may use model credits.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub weekly_review: bool,
    /// Save lasting facts from the owner's messages once a conversation goes
    /// quiet. Uses a small request on the Intern's own provider.
    #[serde(default = "enabled", skip_serializing_if = "is_enabled")]
    #[ts(as = "Option<bool>", optional)]
    pub auto_memory: bool,
    /// Reciprocal grants on the same home. Only shared/ is readable by peers.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(as = "Option<Vec<String>>", optional)]
    pub collaborators: Vec<String>,
    pub name: String,
    pub purpose: String,
    pub home_device_id: String,
    pub repositories: Vec<InternRepository>,
    pub coordinator_model: InternModel,
    pub worker_device_id: String,
    pub max_concurrent_workers: u32,
    pub max_followups: u32,
    /// Saved pixel character; absent uses one derived from the Intern's id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub avatar: Option<InternAvatar>,
    /// The user's own picture, shown instead of the mascot: a small square
    /// PNG or JPEG as a `data:` URL (see [`AVATAR_IMAGE_MAX_LEN`]). It lives
    /// beside `avatar` so the mascot stays the fallback for clients, Slack
    /// personas and prompt envelopes that never carry image bytes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub avatar_image: Option<String>,
}

/// Longest accepted `avatar_image`, in bytes of the `data:` URL. Clients crop
/// to a 128px square first, which lands well under this.
pub const AVATAR_IMAGE_MAX_LEN: usize = 96 * 1024;

/// Whether `value` is an avatar image this version knows how to store.
pub fn avatar_image_ok(value: &str) -> bool {
    value.len() <= AVATAR_IMAGE_MAX_LEN
        && ["data:image/png;base64,", "data:image/jpeg;base64,"]
            .iter()
            .any(|prefix| {
                value.strip_prefix(prefix).is_some_and(|data| {
                    !data.is_empty()
                        && data
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'='))
                })
            })
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct InternAvatar {
    pub mascot: String,
    pub color: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum InternStatus {
    Active,
    Paused,
    Stopped,
    Archived,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct InternWorker {
    pub chat_id: String,
    pub device_id: String,
    pub space_id: String,
    pub objective: String,
    pub followups: u32,
    /// Set while the thread waits for a free slot (the Intern already runs
    /// `maxConcurrentWorkers` threads): its place in the start order, 1 being
    /// the next to start. The engine derives it when it reports the Intern and
    /// ignores it on commands; absent means the thread was started.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub queue_position: Option<u32>,
}
impl InternWorker {
    pub fn queued(&self) -> bool {
        self.queue_position.is_some()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct InternDecision {
    pub id: String,
    pub worker_chat_id: Option<String>,
    pub question: String,
    pub answer: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Intern {
    pub id: String,
    pub revision: u32,
    #[serde(default)]
    pub activity_revision: u32,
    pub config: InternConfig,
    pub status: InternStatus,
    pub coordinator_chat_id: String,
    pub previous_coordinator_chats: Vec<String>,
    pub workers: Vec<InternWorker>,
    pub decisions: Vec<InternDecision>,
    #[serde(default)]
    pub issues: Vec<InternIssue>,
    /// Set on the lead only: its mode and the chats waiting for the owner.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub lead: Option<crate::lead::Lead>,
    /// Folders created in the Intern's files, empty ones included, sorted.
    /// A folder also exists while any file sits under it. The engine derives
    /// this when it reports the Intern and ignores it on commands.
    #[serde(default)]
    pub folders: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub folder_ids: Option<std::collections::BTreeMap<String, String>>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct InternFile {
    /// Stable Drive identity. Local files omit it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub item_id: Option<String>,
    pub path: String,
    pub version: u32,
    pub content: String,
    /// When this version was written, in milliseconds. Versions saved before
    /// the engine kept dates have none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(type = "number", optional)]
    pub updated_at: Option<i64>,
    /// This version deleted the file. Only file histories list deletions;
    /// restoring an earlier version brings the file back.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub deleted: bool,
}

/// Root files with a fixed meaning: the coordinator's purpose doc, the user's
/// rules for it, its notes and digest, and the rules every thread gets. They
/// can be edited and restored, never moved, deleted or replaced by a folder.
pub const RESERVED_FILES: [&str; 8] = [
    "AGENTS.md",
    "DIGEST.md",
    "INSTRUCTIONS.md",
    "NOTES.md",
    "WORKERS.md",
    "SOUL.md",
    "USER.md",
    "MEMORY.md",
];

/// A file at the version the caller saw, for folder moves and deletes: the
/// engine refuses them unless these are exactly the folder's current files.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct InternFileVersion {
    /// Stable Drive identity. Local files omit it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub item_id: Option<String>,
    pub path: String,
    pub version: u32,
}

/// IDs are caller-minted and reused verbatim after a transport failure.
#[derive(Debug, Clone, Serialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct InternCommand {
    pub command_id: String,
    pub intern_id: String,
    /// Optional. When given, the command fails only if what it depends on
    /// changed after that revision (see [`InternAction::conflict_scope`]).
    pub expected_revision: Option<u32>,
    /// The action object, or the same object as a JSON-encoded string for
    /// clients that struggle to escape large nested JSON.
    #[schemars(schema_with = "action_or_json_string_schema")]
    pub action: InternAction,
}

impl<'de> Deserialize<'de> for InternCommand {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        use serde::de::Error;
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Raw {
            command_id: String,
            // Legacy, remove after one release: `zotId` from before the rename.
            #[serde(alias = "zapperId", alias = "zotId")]
            intern_id: String,
            #[serde(default)]
            expected_revision: Option<u32>,
            action: serde_json::Value,
        }
        let raw = Raw::deserialize(deserializer)?;
        let action = match raw.action {
            serde_json::Value::String(text) => serde_json::from_str(&text),
            value => serde_json::from_value(value),
        }
        .map_err(D::Error::custom)?;
        Ok(Self {
            command_id: raw.command_id,
            intern_id: raw.intern_id,
            expected_revision: raw.expected_revision,
            action,
        })
    }
}

fn action_or_json_string_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
    let action = generator.subschema_for::<InternAction>();
    schemars::json_schema!({
        "anyOf": [
            action,
            {
                "type": "string",
                "description": "The same action object, JSON-encoded as a string."
            }
        ]
    })
}

#[derive(Debug, Clone, Serialize, Deserialize, TS, JsonSchema)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum InternAction {
    Create {
        config: InternConfig,
    },
    Configure {
        config: InternConfig,
    },
    /// Change who the Intern is to people, and nothing else of its settings,
    /// so the Intern may do it to itself. What is left out stays as it is.
    SetIdentity {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        name: Option<String>,
        /// A character id from the mascot catalog.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        mascot: Option<String>,
        /// A colour id from the mascot catalog.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        color: Option<String>,
    },
    SetStatus {
        status: InternStatus,
    },
    AdoptWorker {
        worker: InternWorker,
    },
    Delegate {
        /// Atomically link the new thread and mark this issue in progress.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        issue_id: Option<String>,
        worker: InternWorker,
        /// What the thread runs on: exactly this agent and model, or the
        /// command is refused.
        model: InternModel,
        /// Left out, the Intern's own chat's level where the model has it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        reasoning: Option<crate::ReasoningLevel>,
        base: String,
    },
    MessageWorker {
        chat_id: String,
        text: String,
        automatic: bool,
    },
    StopWorker {
        chat_id: String,
    },
    ArchiveWorker {
        chat_id: String,
    },
    ReleaseWorker {
        chat_id: String,
    },
    Decide {
        decision: InternDecision,
    },
    WriteFile {
        path: String,
        content: String,
        expected_version: u32,
    },
    RestoreFile {
        path: String,
        version: u32,
        expected_version: u32,
    },
    /// Delete a file as a new version; restoring an earlier one undoes it.
    DeleteFile {
        path: String,
        expected_version: u32,
    },
    /// Rename or move a file. Its history stays under the old path.
    MoveFile {
        path: String,
        to: String,
        expected_version: u32,
    },
    CreateFolder {
        path: String,
    },
    /// Move a folder with everything in it. `files` lists every file under
    /// it at the version the caller saw.
    MoveFolder {
        path: String,
        to: String,
        files: Vec<InternFileVersion>,
    },
    /// Delete a folder with everything in it. `files` lists every file
    /// under it at the version the caller saw.
    DeleteFolder {
        path: String,
        files: Vec<InternFileVersion>,
    },
    /// Ask an enabled peer about an open owner request or answer its consultation.
    Consult {
        peer: String,
        source_id: String,
        text: String,
    },
    /// Save the complete set of accepted outcomes from one open owner request.
    TrackWork {
        request_id: String,
        outcomes: Vec<String>,
    },
    /// Save a scoped Markdown decision. The engine resolves the source message.
    RecordDecision {
        key: String,
        scope: String,
        decision: String,
        rationale: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        request_id: Option<String>,
        expected_version: u32,
    },
    CreateIssue {
        issue_id: String,
        details: InternIssueDetails,
    },
    EditIssue {
        issue_id: String,
        details: InternIssueDetails,
    },
    LinkIssueThread {
        issue_id: String,
        chat_id: String,
    },
    LinkIssuePullRequest {
        issue_id: String,
        url: String,
        title: String,
    },
    UnlinkIssueThread {
        issue_id: String,
        chat_id: String,
    },
    UnlinkIssuePullRequest {
        issue_id: String,
        url: String,
    },
    CommentIssue {
        issue_id: String,
        text: String,
        /// Activity entry this comment answers; shown nested under it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        reply_to: Option<String>,
    },
    /// Hand an issue to the user with one question: they own it until they
    /// answer, and their answer hands it back.
    AskUser {
        issue_id: String,
        question: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        recommendation: Option<String>,
    },
    /// Close work: merged needs a linked pull request, completed accepts non-code outcomes, and
    /// the note says what happened.
    CloseIssue {
        issue_id: String,
        outcome: InternIssueOutcome,
        note: String,
    },
    /// What the lead and its owner do about the owner's stopped chats.
    Lead {
        lead: crate::lead::LeadCommand,
    },
    FreshConversation,
    Delete,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct InternEvent {
    pub id: String,
    // Engines from before the rename send `zapperId` (or `zotId`); forwarding renames it
    // (see `legacy::events_from_legacy`).
    #[serde(alias = "zapperId", alias = "zotId")]
    pub intern_id: String,
    pub worker_chat_id: String,
    pub kind: String,
    pub summary: String,
    pub acknowledged: bool,
}

/// Whether a failed command may still have been applied, because the request
/// or its answer was lost in transit. Only then should a retry reuse the
/// command ID, so the engine's receipt makes it idempotent. Any other failure
/// is a definite rejection (e.g. a revision conflict): nothing was written,
/// and the next attempt is a new command at the current revision.
pub fn command_outcome_unknown(error: &str) -> bool {
    let error = error.to_ascii_lowercase();
    [
        "transport",
        "connection closed",
        "host unavailable",
        "timed out",
        "timeout",
        "disconnected",
    ]
    .iter()
    .any(|signal| error.contains(signal))
}

/// Canonical command schema exposed by both application discovery and MCP.
pub fn command_schema() -> serde_json::Value {
    serde_json::to_value(schemars::schema_for!(InternCommand)).expect("command schema serializes")
}

/// What a command's `expectedRevision` protects. Most commands touch one
/// issue, decision or file, so state that changed elsewhere since the caller
/// read it (a thread's report, another issue's comment) must not reject them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConflictScope {
    /// Order against every other change matters: any newer revision conflicts.
    Whole,
    /// Conflicts only when one of these targets changed after the expected
    /// revision. Empty means the action commutes with everything (append-only
    /// changes, or ones guarded by their own check such as a file version).
    Targets(Vec<String>),
}

/// Revision-check target for an issue's details.
pub fn issue_target(id: &str) -> String {
    format!("issue:{id}")
}
/// Revision-check target for a decision.
pub fn decision_target(id: &str) -> String {
    format!("decision:{id}")
}

impl InternAction {
    /// The wire name of this action's `type`.
    pub fn kind(&self) -> String {
        serde_json::to_value(self)
            .ok()
            .and_then(|v| v["type"].as_str().map(str::to_owned))
            .unwrap_or_default()
    }

    /// Deliberately exhaustive: a new action must say what it conflicts with.
    pub fn conflict_scope(&self) -> ConflictScope {
        use ConflictScope::*;
        match self {
            Self::Create { .. }
            | Self::Configure { .. }
            | Self::SetStatus { .. }
            | Self::FreshConversation
            | Self::Delete => Whole,
            // Replacing or moving an issue depends on what the caller read of it.
            Self::EditIssue { issue_id, .. }
            | Self::AskUser { issue_id, .. }
            | Self::CloseIssue { issue_id, .. }
            | Self::Delegate {
                issue_id: Some(issue_id),
                ..
            } => Targets(vec![issue_target(issue_id)]),
            Self::Decide { decision } => Targets(vec![decision_target(&decision.id)]),
            // Append-only, set-like or idempotent: the engine validates them
            // against the current state, and files carry their own version.
            Self::SetIdentity { .. }
            | Self::Consult { .. }
            | Self::TrackWork { .. }
            | Self::RecordDecision { .. }
            | Self::CreateIssue { .. }
            | Self::CommentIssue { .. }
            | Self::LinkIssueThread { .. }
            | Self::LinkIssuePullRequest { .. }
            | Self::UnlinkIssueThread { .. }
            | Self::UnlinkIssuePullRequest { .. }
            | Self::Delegate { issue_id: None, .. }
            | Self::AdoptWorker { .. }
            | Self::MessageWorker { .. }
            | Self::StopWorker { .. }
            | Self::ArchiveWorker { .. }
            | Self::ReleaseWorker { .. }
            | Self::WriteFile { .. }
            | Self::RestoreFile { .. }
            | Self::DeleteFile { .. }
            | Self::MoveFile { .. }
            | Self::CreateFolder { .. }
            | Self::MoveFolder { .. }
            | Self::DeleteFolder { .. }
            | Self::Lead { .. } => Targets(vec![]),
        }
    }
}

/// One action as the command schema defines it: its `type` and top-level
/// fields, each marked required or optional.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActionShape {
    pub kind: String,
    pub fields: Vec<(String, bool)>,
}

impl ActionShape {
    /// `createIssue {issueId, details}`; optional fields end in `?`.
    pub fn signature(&self) -> String {
        if self.fields.is_empty() {
            return self.kind.clone();
        }
        let fields: Vec<String> = self
            .fields
            .iter()
            .map(|(name, required)| {
                if *required {
                    name.clone()
                } else {
                    format!("{name}?")
                }
            })
            .collect();
        format!("{} {{{}}}", self.kind, fields.join(", "))
    }
}

/// Every action, read from the generated schema so tool descriptions and
/// error hints can't drift from what the engine accepts.
pub fn action_shapes() -> Vec<ActionShape> {
    let schema = serde_json::to_value(schemars::schema_for!(InternAction))
        .expect("action schema serializes");
    let variants = schema["oneOf"]
        .as_array()
        .or_else(|| schema["anyOf"].as_array())
        .cloned()
        .unwrap_or_default();
    variants
        .iter()
        .filter_map(|variant| {
            let kind = variant["properties"]["type"]["const"]
                .as_str()
                .or_else(|| variant["properties"]["type"]["enum"][0].as_str())?
                .to_owned();
            let required: Vec<&str> = variant["required"]
                .as_array()
                .map(|r| r.iter().filter_map(|v| v.as_str()).collect())
                .unwrap_or_default();
            // Required fields keep their declaration order; optional ones follow.
            let mut fields: Vec<(String, bool)> = required
                .iter()
                .filter(|k| **k != "type")
                .map(|k| (k.to_string(), true))
                .collect();
            if let Some(props) = variant["properties"].as_object() {
                fields.extend(
                    props
                        .keys()
                        .filter(|k| *k != "type" && !required.contains(&k.as_str()))
                        .map(|k| (k.clone(), false)),
                );
            }
            Some(ActionShape { kind, fields })
        })
        .collect()
}

/// `createIssue {issueId, details}, commentIssue {issueId, text, replyTo?}, …`
pub fn action_catalog() -> String {
    action_shapes()
        .iter()
        .map(ActionShape::signature)
        .collect::<Vec<_>>()
        .join("; ")
}

/// Parse a command, turning serde's bare "missing field" into a message that
/// names the action's full shape.
pub fn parse_command(value: serde_json::Value) -> Result<InternCommand, String> {
    serde_json::from_value::<InternCommand>(value.clone()).map_err(|error| {
        let action = match &value["action"] {
            serde_json::Value::String(text) => serde_json::from_str(text).unwrap_or_default(),
            other => other.clone(),
        };
        let shapes = action_shapes();
        match action["type"].as_str() {
            Some(kind) => match shapes.iter().find(|s| s.kind == kind) {
                Some(shape) => format!(
                    "{error}. {} takes {{type: \"{kind}\"{}}}; put its fields directly in action",
                    shape.kind,
                    shape
                        .signature()
                        .strip_prefix(kind)
                        .map(|f| f.trim().trim_start_matches('{').trim_end_matches('}'))
                        .filter(|f| !f.is_empty())
                        .map(|f| format!(", {f}"))
                        .unwrap_or_default()
                ),
                None => format!(
                    "{error}. Unknown action type \"{kind}\"; actions: {}",
                    action_catalog()
                ),
            },
            None => format!(
                "{error}. A command is {{commandId, internId, expectedRevision?, action: {{type, ...fields}}}}"
            ),
        }
    })
}

/// The board as a coordinator lists it: one short line per issue (code, id,
/// title, status, owner, its newest thread, pull request count, last update),
/// open issues only unless `closed`, plus the threads and open decisions.
/// Full issues are a `intern_issue {internId, issueId}` read away.
///
/// Takes the Intern as JSON so it also reads the board view older engines
/// answer with, whose closed issues carry only id, code, title and status.
pub fn board_list(state: &serde_json::Value, closed: bool) -> serde_json::Value {
    use serde_json::{Value, json};
    let terminal = |status: &Value| matches!(status.as_str(), Some("done" | "canceled"));
    let field = |issue: &Value, name: &str| {
        let nested = &issue["details"][name];
        if nested.is_null() {
            issue[name].clone()
        } else {
            nested.clone()
        }
    };
    let workers = state["workers"].as_array().cloned().unwrap_or_default();
    let all = state["issues"].as_array().cloned().unwrap_or_default();
    let mut hidden = 0;
    let issues: Vec<Value> = all
        .iter()
        .filter(|issue| {
            let keep = closed || !terminal(&field(issue, "status"));
            hidden += usize::from(!keep);
            keep
        })
        .map(|issue| {
            let owner = match field(issue, "owner") {
                Value::Null => Value::Null,
                owner => match owner["type"].as_str() {
                    Some("thread") => owner["chatId"].clone(),
                    other => json!(other),
                },
            };
            let thread = issue["threads"].as_array().and_then(|t| t.last()).cloned();
            let code = issue["code"]
                .as_str()
                .map(str::to_owned)
                .or_else(|| issue["number"].as_u64().map(|n| format!("ZAP-{n}")));
            let mut line = json!({
                "code": code,
                "id": issue["id"],
                "title": field(issue, "title"),
                "status": field(issue, "status"),
                "owner": owner,
            });
            if let Some(thread) = thread {
                line["thread"] = thread;
            }
            if let Some(prs) = issue["pullRequests"].as_array() {
                line["pullRequests"] = json!(prs.len());
            }
            if !issue["updatedAt"].is_null() {
                line["updatedAt"] = issue["updatedAt"].clone();
            }
            // Its thread waits for a slot: the stored inProgress isn't running yet.
            let queued = issue["queued"].as_bool().unwrap_or(false)
                || workers.iter().any(|w| {
                    !w["queuePosition"].is_null()
                        && line["owner"] == w["chatId"]
                        && !terminal(&line["status"])
                });
            if queued {
                line["queued"] = json!(true);
            }
            line
        })
        .collect();
    let threads: Vec<Value> = workers
        .iter()
        .map(|w| {
            let mut t = json!({"chatId": w["chatId"], "followups": w["followups"]});
            if !w["queuePosition"].is_null() {
                t["queuePosition"] = w["queuePosition"].clone();
            }
            t
        })
        .collect();
    let decisions: Vec<Value> = state["decisions"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|d| d["answer"].is_null())
        .map(|d| json!({"id": d["id"], "question": d["question"]}))
        .collect();
    let mut out = json!({
        "revision": state["revision"],
        "issues": issues,
        "threads": threads,
        "decisions": decisions,
    });
    if hidden > 0 {
        out["closedIssues"] = json!(hidden);
    }
    out["more"] = json!(
        "One issue in full: intern_issue {internId, issueId}. Closed issues too: closed: true. Every issue with recent activity: full: true."
    );
    out
}

/// Events still waiting for `intern_acknowledge`, unless `history` asks for
/// every event, handled ones included. Reads any event list as JSON, so it
/// filters what older engines answer with too.
pub fn pending_events(events: serde_json::Value, history: bool) -> serde_json::Value {
    match events {
        serde_json::Value::Array(events) if !history => events
            .into_iter()
            .filter(|e| e["acknowledged"] != serde_json::Value::Bool(true))
            .collect(),
        other => other,
    }
}

fn issue_summary(issue: &InternIssue) -> serde_json::Value {
    serde_json::json!({
        "id": issue.id,
        "code": issue.code(),
        "title": issue.details.title,
        "status": issue.details.status,
        "owner": issue.details.current_owner(),
        "parent": issue.details.parent,
        "updatedAt": issue.updated_at,
        "threads": issue.threads,
        "pullRequests": issue.pull_requests,
        "activityCount": issue.activity.len(),
        "lastActivity": issue.activity.last().map(|a| serde_json::json!({
            "id": a.id,
            "kind": a.kind,
        })),
    })
}

/// Said with every piece of work an Intern hands to a thread. The thread's
/// report starts a turn of its own, after the one that runs: waiting for it
/// inside that turn never ends, and each look at the thread costs a request
/// with the whole conversation.
const REPORT_COMES: &str = "Its report comes to you as a new message after this turn, so don't wait or check for it: do what else is left, then end your turn";

/// What came of a lead command, as its agent reads it.
fn lead_summary(command: &crate::lead::LeadCommand, intern: &Intern) -> String {
    use crate::lead::LeadCommand;
    match command {
        LeadCommand::SetMode { mode, .. } => format!("Lead mode: {mode:?}"),
        LeadCommand::Answer { case_id, .. } => {
            let mut cards = intern.lead.iter().flat_map(|lead| &lead.cases);
            if cards.any(|case| case.id == *case_id) {
                format!(
                    "The owner has your answer for {case_id} as a card. Nothing is sent until they decide"
                )
            } else {
                format!(
                    "Sending your answer for {case_id}. It isn't sent if the chat moves on first"
                )
            }
        }
        LeadCommand::Send { case_id, .. } => {
            format!("Sending the answer for {case_id}. It isn't sent if the chat moves on first")
        }
        LeadCommand::Skip { case_id } => format!("Leaving {case_id} until it stops again"),
    }
}

/// A short result for agents: the new revision, what changed and one line
/// saying so. The full state stays available to callers that ask for it.
pub fn command_summary(command: &InternCommand, result: Option<&Intern>) -> serde_json::Value {
    let kind = command.action.kind();
    let Some(intern) = result else {
        return serde_json::json!({
            "ok": true,
            "action": kind,
            "summary": "Intern deleted",
        });
    };
    let issue = |id: &str| intern.issues.iter().find(|i| i.id == id);
    let worker = |id: &str| intern.workers.iter().find(|w| w.chat_id == id);
    let mut out = serde_json::json!({
        "ok": true,
        "action": kind,
        "revision": intern.revision,
    });
    let summary = match &command.action {
        InternAction::Consult { peer, .. } => format!("Sent consultation to {peer}"),
        InternAction::TrackWork {
            request_id,
            outcomes,
        } => {
            out["items"] = serde_json::json!(
                intern
                    .issues
                    .iter()
                    .filter(|i| i.id.starts_with(&format!("{request_id}-")))
                    .map(issue_summary)
                    .collect::<Vec<_>>()
            );
            format!("Tracking {} outcomes", outcomes.len())
        }
        InternAction::RecordDecision { key, .. } => format!("Saved decisions/{key}.md"),
        InternAction::CreateIssue { issue_id, .. }
        | InternAction::EditIssue { issue_id, .. }
        | InternAction::LinkIssueThread { issue_id, .. }
        | InternAction::LinkIssuePullRequest { issue_id, .. }
        | InternAction::UnlinkIssueThread { issue_id, .. }
        | InternAction::UnlinkIssuePullRequest { issue_id, .. }
        | InternAction::CommentIssue { issue_id, .. }
        | InternAction::AskUser { issue_id, .. }
        | InternAction::CloseIssue { issue_id, .. } => match issue(issue_id) {
            Some(i) => {
                out["issue"] = issue_summary(i);
                format!(
                    "{kind} on {} \"{}\": now {}",
                    i.code(),
                    i.details.title,
                    i.details.status.label()
                )
            }
            None => format!("{kind} applied"),
        },
        InternAction::Delegate {
            issue_id,
            worker: w,
            ..
        } => {
            if let Some(i) = issue_id.as_deref().and_then(issue) {
                out["issue"] = issue_summary(i);
            }
            out["worker"] = serde_json::json!(worker(&w.chat_id));
            // Whether it runs now or queues behind maxConcurrentWorkers is
            // decided when the engine delivers it; the worker reports it.
            match issue_id.as_deref().and_then(issue) {
                Some(i) => format!(
                    "Delegated thread {} on {}; it starts when a slot is free. {REPORT_COMES}",
                    w.chat_id,
                    i.code()
                ),
                None => format!(
                    "Delegated thread {}; it starts when a slot is free. {REPORT_COMES}",
                    w.chat_id
                ),
            }
        }
        InternAction::AdoptWorker { worker: w } => {
            out["worker"] = serde_json::json!(worker(&w.chat_id));
            format!("Adopted thread {}", w.chat_id)
        }
        InternAction::MessageWorker { chat_id, .. } => {
            out["worker"] = serde_json::json!(worker(chat_id));
            format!(
                "Message accepted for {chat_id}; it goes out by itself, now or once the thread's running turn is over and a slot is free. Don't send it again. {REPORT_COMES}"
            )
        }
        InternAction::StopWorker { chat_id } => {
            out["worker"] = serde_json::json!(worker(chat_id));
            format!("Stopping {chat_id}")
        }
        InternAction::ArchiveWorker { chat_id } => {
            out["worker"] = serde_json::json!(worker(chat_id));
            format!("Archiving {chat_id}")
        }
        InternAction::ReleaseWorker { chat_id } => format!("Released {chat_id}"),
        InternAction::Decide { decision } => {
            out["decision"] =
                serde_json::json!(intern.decisions.iter().find(|d| d.id == decision.id));
            format!("Recorded decision {}", decision.id)
        }
        InternAction::WriteFile {
            path,
            expected_version,
            ..
        }
        | InternAction::RestoreFile {
            path,
            expected_version,
            ..
        } => {
            let version = expected_version + 1;
            out["file"] = serde_json::json!({"path": path, "version": version});
            format!("Wrote {path} at version {version}")
        }
        InternAction::DeleteFile { path, .. } => format!("Deleted {path}"),
        InternAction::MoveFile { path, to, .. } => {
            out["file"] = serde_json::json!({"path": to});
            format!("Moved {path} to {to}")
        }
        InternAction::CreateFolder { path } => format!("Created folder {path}"),
        InternAction::MoveFolder { path, to, files } => {
            let count = files.iter().filter(|file| file.version != 0).count();
            format!("Moved folder {path} to {to} ({count} files)")
        }
        InternAction::DeleteFolder { path, files } => {
            let count = files.iter().filter(|file| file.version != 0).count();
            format!("Deleted folder {path} ({count} files)")
        }
        InternAction::Lead { lead } => lead_summary(lead, intern),
        InternAction::SetIdentity { .. } => {
            let config = &intern.config;
            let avatar = crate::presentation::intern_mascots::avatar_of(intern);
            out["identity"] = serde_json::json!({
                "name": config.name,
                "mascot": avatar.mascot,
                "color": avatar.color,
            });
            if config.avatar_image.is_some() {
                format!(
                    "You are {} now. The owner's own picture still shows instead of your character",
                    config.name
                )
            } else {
                format!("You are {} now", config.name)
            }
        }
        InternAction::Create { .. }
        | InternAction::Configure { .. }
        | InternAction::SetStatus { .. }
        | InternAction::FreshConversation => {
            out["intern"] = serde_json::json!({
                "name": intern.config.name,
                "status": intern.status,
                "coordinatorChatId": intern.coordinator_chat_id,
            });
            format!("{kind} applied")
        }
        InternAction::Delete => "Intern deleted".into(),
    };
    out["summary"] = serde_json::json!(summary);
    out
}

/// Work is complete only when explicitly marked done; a finished model turn is
/// evidence for review, never an automatic completion signal.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum InternIssueStatus {
    #[default]
    Backlog,
    Todo,
    InProgress,
    /// Waiting on the user: they own the issue until they answer.
    NeedsYou,
    Blocked,
    InReview,
    Done,
    Canceled,
}
impl InternIssueStatus {
    pub const ALL: [Self; 8] = [
        Self::Backlog,
        Self::Todo,
        Self::InProgress,
        Self::NeedsYou,
        Self::Blocked,
        Self::InReview,
        Self::Done,
        Self::Canceled,
    ];
    /// Board order: what needs the user first, then live work, then queued,
    /// then finished.
    pub const BOARD: [Self; 8] = [
        Self::NeedsYou,
        Self::InProgress,
        Self::InReview,
        Self::Blocked,
        Self::Todo,
        Self::Backlog,
        Self::Done,
        Self::Canceled,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Self::Backlog => "Backlog",
            Self::Todo => "Todo",
            Self::InProgress => "In progress",
            Self::NeedsYou => "Needs you",
            Self::Blocked => "Blocked",
            Self::InReview => "In review",
            Self::Done => "Done",
            Self::Canceled => "Canceled",
        }
    }
    pub fn terminal(self) -> bool {
        matches!(self, Self::Done | Self::Canceled)
    }
}
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum InternIssuePriority {
    Urgent,
    High,
    #[default]
    Normal,
    Low,
}
impl InternIssuePriority {
    pub const ALL: [Self; 4] = [Self::Urgent, Self::High, Self::Normal, Self::Low];
    pub fn label(self) -> &'static str {
        match self {
            Self::Urgent => "Urgent",
            Self::High => "High",
            Self::Normal => "Normal",
            Self::Low => "Low",
        }
    }
}
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct InternIssueDetails {
    pub title: String,
    pub description: String,
    #[serde(default)]
    pub status: InternIssueStatus,
    #[serde(default)]
    pub priority: InternIssuePriority,
    /// The Intern (or one of its threads) is responsible. Kept in step with
    /// [`InternIssueDetails::owner`] for clients that predate owners.
    #[serde(default)]
    pub assigned: bool,
    /// ISO calendar date, or absent.
    pub due_date: Option<String>,
    #[serde(default)]
    pub labels: Vec<String>,
    /// Other issue ids in the same Intern.
    #[serde(default)]
    pub relations: Vec<String>,
    /// Who holds the issue now: exactly one owner at a time. Absent on issues
    /// saved before owners, where `assigned` means the Intern.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub owner: Option<InternIssueOwner>,
    /// What must be true for the issue to be done.
    #[serde(default)]
    pub done_criteria: String,
    /// What this issue deliberately leaves alone.
    #[serde(default)]
    pub out_of_scope: String,
    /// The request-level issue this one is a shippable part of.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub parent: Option<String>,
}
impl InternIssueDetails {
    /// The current owner, reading issues saved before owners existed.
    pub fn current_owner(&self) -> Option<InternIssueOwner> {
        self.owner
            .clone()
            .or_else(|| self.assigned.then_some(InternIssueOwner::Intern))
    }
    /// Keep `assigned` and the status in step with the owner: the user owning
    /// an open issue means it needs them, and an issue that no longer needs
    /// them goes back to work.
    pub fn normalize(&mut self, has_thread: bool) {
        let owner = self.current_owner();
        self.assigned = matches!(
            owner,
            Some(InternIssueOwner::Intern | InternIssueOwner::Thread { .. })
        );
        if self.status.terminal() {
            return;
        }
        match owner {
            Some(InternIssueOwner::User) => self.status = InternIssueStatus::NeedsYou,
            _ if self.status == InternIssueStatus::NeedsYou => {
                self.status = if has_thread {
                    InternIssueStatus::InProgress
                } else {
                    InternIssueStatus::Todo
                }
            }
            _ => {}
        }
    }
}
/// The single owner of an issue.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum InternIssueOwner {
    /// The Intern itself, while it plans or decides. Stored in issues and
    /// read by older engines and clients under its pre-rename tag `zapper`.
    #[serde(rename = "zapper", alias = "intern")]
    Intern,
    /// The person the Intern works for.
    User,
    /// One of the Intern's threads, while it builds.
    Thread { chat_id: String },
}
/// How an issue closed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum InternIssueOutcome {
    /// Delivered the agreed outcome, with evidence in the closing note.
    Completed,
    /// Its pull request merged.
    Merged,
    /// Deliberately not done.
    Dropped,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct InternIssuePullRequest {
    pub url: String,
    pub title: String,
}
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct InternIssueActivity {
    #[serde(default)]
    pub actor: Option<String>,
    pub id: String,
    #[ts(type = "number")]
    pub created_at: i64,
    pub kind: String,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub reply_to: Option<String>,
    /// A person's comment routed straight to one thread, and how far it got.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub delivery: Option<InternIssueDelivery>,
    /// The live thread a question was asked for; its answer goes there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub thread: Option<String>,
    /// What an update changed, before and after. Older entries only have text.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(as = "Option<Vec<InternIssueChange>>", optional)]
    pub changes: Vec<InternIssueChange>,
}
/// Where a person's comment was sent. `Sent` means the thread's queue
/// accepted it, not that it was handled; only a reply correlated to that
/// message makes it `Answered`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct InternIssueDelivery {
    pub chat_id: String,
    pub state: InternIssueDeliveryState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub detail: Option<String>,
    /// The thread's report whose turn this message started.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub reply: Option<String>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum InternIssueDeliveryState {
    /// Waiting for the thread to finish its turn, a free slot, or the Intern to resume.
    Queued,
    /// Handing it over failed and will be tried again.
    Retrying,
    Sent,
    Answered,
    /// Stopped before it was sent.
    Cancelled,
    /// Kept on the issue without sending; `detail` says why.
    Held,
}
/// One field an update changed. Values use wire names (`inProgress`,
/// `user`, a thread's chat id) so clients can render them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct InternIssueChange {
    pub field: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub before: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub after: Option<String>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct InternIssue {
    pub id: String,
    pub number: u32,
    pub details: InternIssueDetails,
    #[ts(type = "number")]
    pub created_at: i64,
    #[ts(type = "number")]
    pub updated_at: i64,
    pub threads: Vec<String>,
    pub pull_requests: Vec<InternIssuePullRequest>,
    pub activity: Vec<InternIssueActivity>,
}
impl InternIssue {
    pub fn code(&self) -> String {
        format!("ZAP-{}", self.number)
    }
}
impl Intern {
    pub fn hosts_project(&self, device: &str, project: &str) -> bool {
        self.config.home_device_id == device
            && self
                .config
                .repositories
                .iter()
                .any(|repo| repo.device_id == device && repo.space_id == project)
    }

    /// The queued thread that owns `issue`, if any. Such an issue keeps the
    /// `inProgress` status it was delegated with (the work is committed to a
    /// thread and starts on its own), but every surface shows it as Queued
    /// until the thread starts, so nothing claims a thread is running.
    pub fn issue_queued_worker(&self, issue: &InternIssue) -> Option<&InternWorker> {
        let InternIssueOwner::Thread { chat_id } = issue.details.owner.as_ref()? else {
            return None;
        };
        self.workers
            .iter()
            .find(|w| &w.chat_id == chat_id && w.queued())
    }
    /// The status label an issue shows: Queued while its thread waits.
    pub fn issue_status_label(&self, issue: &InternIssue) -> &'static str {
        if self.issue_queued_worker(issue).is_some() {
            "Queued"
        } else {
            issue.details.status.label()
        }
    }
}

/// Concise handoff / digest summary of what an Intern recently shipped and what
/// is in shared team memory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct InternDigest {
    pub intern_id: String,
    pub intern_name: String,
    pub status: InternStatus,
    pub revision: u32,
    /// Recently completed issues (status `done`), newest first.
    pub shipped: Vec<InternDigestIssue>,
    pub shipped_total: usize,
    /// Open issues in review or with linked pull requests, newest first.
    pub in_review: Vec<InternDigestIssue>,
    pub in_review_total: usize,
    /// Recent completed runs (automations, check-ins, and settled thread reports), newest first.
    pub recent_runs: Vec<InternDigestRun>,
    pub recent_runs_total: usize,
    /// Shared team memory entries (`TEAM.md` first, then most-updated), with a short excerpt.
    pub team_memory: Vec<InternDigestMemory>,
    pub team_memory_total: usize,
    /// Current blockers, pending decisions, and worker activity counts.
    pub attention: InternDigestAttention,
    /// Concise Markdown handoff summary combining the non-empty sections above.
    pub markdown: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct InternDigestIssue {
    pub id: String,
    pub code: String,
    pub title: String,
    pub status: InternIssueStatus,
    #[ts(type = "number")]
    pub updated_at: i64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pull_requests: Vec<InternIssuePullRequest>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub summary: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct InternDigestRun {
    pub id: String,
    /// `"automation"`, `"checkIn"`, or `"threadReport"`.
    pub kind: String,
    pub summary: String,
    pub acknowledged: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct InternDigestMemory {
    pub path: String,
    pub version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub summary: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct InternDigestAttention {
    pub needs_you_issues: usize,
    pub blocked_issues: usize,
    pub open_decisions: usize,
    pub active_workers: usize,
    pub queued_workers: usize,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn intern_rows_are_its_computer_or_its_threads_and_never_chats() {
        let thread = serde_json::json!({"workspaceId":"w2","computerPurpose":THREAD_COMPUTER_PURPOSE,
            "internThread":{"internId":"seo","coordinatorChatId":"intern-seo-0","workerChatId":"intern-worker-1","name":"Audit"}});
        let link = thread_link(&thread).unwrap();
        assert_eq!(
            (link.intern_id.as_str(), link.worker_chat_id.as_str()),
            ("seo", "intern-worker-1")
        );
        assert!(intern_owned_row(&thread));
        assert!(intern_owned_row(
            &serde_json::json!({"workspaceId":"w1","computerPurpose":COMPUTER_PURPOSE})
        ));
        // A row that only names its purpose (a server that stamped it before
        // the link) still stays out of chats.
        assert!(intern_owned_row(
            &serde_json::json!({"computerPurpose":THREAD_COMPUTER_PURPOSE})
        ));
        let chat =
            serde_json::json!({"workspaceId":"w3","title":"[Delegated by cloud workspace w1]"});
        assert!(!intern_owned_row(&chat) && thread_link(&chat).is_none());
        assert!(thread_link(&serde_json::json!({"internThread":{"internId":""}})).is_none());
    }

    #[test]
    fn a_cloud_intern_call_names_a_new_or_known_computer_or_is_refused() {
        let mut params = serde_json::json!({"internId":"z","cloudWorkspaceId":""});
        assert_eq!(
            CloudInternTarget::take(&mut params),
            Err(TARGET_UNKNOWN.to_owned())
        );
        let mut params = serde_json::json!({"cloudWorkspaceId":7});
        assert!(CloudInternTarget::take(&mut params).is_err());
        let mut params = serde_json::json!({"cloudCreate":null});
        assert!(CloudInternTarget::take(&mut params).is_err());
        let mut params = serde_json::json!({"cloudCreate":{},"cloudWorkspaceId":"w"});
        assert!(CloudInternTarget::take(&mut params).is_err());
        assert_eq!(CloudInternTarget::computer("  "), None);
        assert_eq!(CloudInternTarget::create(serde_json::Value::Null), None);

        let mut params = serde_json::json!({"internId":"z","targetDeviceId":"d"});
        CloudInternTarget::computer("w1")
            .unwrap()
            .attach(&mut params, Some("user"), None);
        assert!(CloudInternTarget::addressed(&params));
        assert_eq!(
            CloudInternTarget::take(&mut params),
            Ok((
                CloudInternTarget::Computer("w1".into()),
                Some("user".into()),
                None
            ))
        );
        assert_eq!(
            params,
            serde_json::json!({"internId":"z","targetDeviceId":"d"})
        );
        assert!(!CloudInternTarget::addressed(&params));
    }

    #[test]
    fn a_created_intern_computer_is_read_from_the_engine_wrapped_server_reply() {
        // `cloud.create` = {"workspace": <server answer>}, and the server
        // answers {"workspace": row}: reading one level up found no id and
        // refused every new cloud Intern with "Select a cloud computer".
        let reply = serde_json::json!({"accountId":"u","workspace":{
            "workspace":{"workspaceId":"w1","status":"provisioning"},"chatId":null}});
        assert_eq!(created_computer(&reply).unwrap()["workspaceId"], "w1");
        let flat = serde_json::json!({"workspace":{"workspaceId":"w2"}});
        assert_eq!(created_computer(&flat).unwrap()["workspaceId"], "w2");
        assert!(created_computer(&serde_json::json!({"workspace":{"workspace":{}}})).is_none());
    }

    /// An Intern computer is told apart from chats by its row, its status
    /// follows its state, and its launch stands in for the Intern until the
    /// computer publishes it.
    #[test]
    fn a_intern_computer_row_is_its_interns_not_a_chat() {
        use serde_json::json;
        assert!(is_computer_row(
            &json!({"workspaceId": "w", "computerPurpose": "intern", "internId": "captain"})
        ));
        assert!(!is_computer_row(&json!({"workspaceId": "w"})));
        assert_eq!(computer_key("captain"), "zapper:captain");
        let status = |state: &str, desired: &str| {
            ComputerStatus::of(&json!({"state": state, "desiredState": desired}))
        };
        assert_eq!(
            status("provisioning", "ready"),
            Some(ComputerStatus::Starting)
        );
        assert_eq!(status("ready", "ready"), Some(ComputerStatus::Running));
        assert_eq!(status("paused", "paused"), Some(ComputerStatus::Asleep));
        assert_eq!(status("failed", "ready"), Some(ComputerStatus::Failed));
        // A step that failed leaves the computer in setup until Retry.
        let mut row = json!({"state": "setup", "desiredState": "ready",
            "preparation": {"credentials": {"state": "completed"},
                "repository": {"state": "failed", "errorCode": "repository_preparation_failed"}}});
        assert_eq!(ComputerStatus::of(&row), Some(ComputerStatus::Failed));
        // Retry stops its runtime and sets it up again: that is starting,
        // whatever the old step and the pause on the way say.
        row["runtimeRepair"] = json!({"operationId": "repair", "state": "quiescing"});
        assert_eq!(ComputerStatus::of(&row), Some(ComputerStatus::Starting));
        row["state"] = json!("pausing");
        assert_eq!(ComputerStatus::of(&row), Some(ComputerStatus::Starting));
        // A Retry that gave up left it asleep.
        row["state"] = json!("paused");
        row["runtimeRepair"]["state"] = json!("failed");
        assert_eq!(ComputerStatus::of(&row), Some(ComputerStatus::Asleep));
        assert_eq!(status("ready", "deleted"), None);
        let launch = json!({"commandId": "intern-launch-captain", "internId": "captain",
            "action": {"type": "create", "config": {"name": "Captain", "purpose": "Ship it",
                "homeDeviceId": "", "workerDeviceId": "", "repositories": [],
                "coordinatorModel": {"harness": "codex", "model": "gpt-6.1-sol"},
                "maxConcurrentWorkers": 4, "maxFollowups": 3}}});
        let placeholder = launch_placeholder(&launch).unwrap();
        assert_eq!(
            (placeholder.id.as_str(), placeholder.revision),
            ("captain", 0)
        );
        assert_eq!(placeholder.config.name, "Captain");
        // Opening it before its computer publishes reaches the conversation
        // the computer creates, never an unnamed one.
        assert_eq!(placeholder.coordinator_chat_id, "zapper-captain-0");
        assert!(
            launch_placeholder(&json!({"internId": "captain", "action": {"type": "delete"}}))
                .is_none()
        );
    }

    /// An Intern computer's launch carries its Intern on the wire, and its
    /// coordinator follows the launch: Zuse's harness for native and credit
    /// models, the agent's own CLI otherwise.
    #[test]
    fn a_launch_carries_its_intern_on_the_launch_model() {
        use crate::HarnessId;
        let empty = serde_json::Map::new();
        let native = InternModel::for_launch(HarnessId::Codex, "chatgpt/gpt-6.1-sol", &empty);
        assert_eq!(
            (native.harness.as_str(), native.model.as_deref()),
            ("zuse", Some("chatgpt/gpt-6.1-sol"))
        );
        assert_eq!(
            InternModel::for_launch(HarnessId::Zuse, "managed/kimi-k2.6", &empty).harness,
            "zuse"
        );
        assert_eq!(
            InternModel::for_launch(HarnessId::Codex, "gpt-6.1-sol", &empty).harness,
            "codex"
        );
        let request: crate::cloud::CloudWorkspaceCreateRequest = serde_json::from_value(serde_json::json!({
            "projectId": "p", "providerId": "boxd", "baseRef": "main", "agent": "codex",
            "model": "chatgpt/gpt-6.1-sol", "idempotencyKey": "intern:captain", "purpose": COMPUTER_PURPOSE,
            "intern": {"commandId": "intern-launch-captain", "internId": "captain", "action": {"type": "delete"}}
        }))
        .unwrap();
        let command = request.intern.as_ref().unwrap();
        assert_eq!(
            launch_refusal(command, &native),
            Some("intern_launch_requires_create")
        );
        let wire = serde_json::to_value(&request).unwrap();
        assert_eq!(wire[legacy::LAUNCH_FIELD]["internId"], "captain");
    }

    #[test]
    fn legacy_names_still_parse() {
        // Legacy, remove after one release.
        let command = parse_command(serde_json::json!({
            "commandId": "c", "zotId": "z", "action": {"type": "freshConversation"}
        }))
        .unwrap();
        assert_eq!(command.intern_id, "z");
        assert_eq!(serde_json::to_value(&command).unwrap()["internId"], "z");
        let event: InternEvent = serde_json::from_value(
            legacy::events_from_legacy(serde_json::json!([{
                "id": "e", "zotId": "z", "workerChatId": "w", "kind": "k",
                "summary": "s", "acknowledged": false
            }]))[0]
                .clone(),
        )
        .unwrap();
        assert_eq!(event.intern_id, "z");
        assert!(worker_chat_id_for("zot-worker-c", "c"));
        assert!(worker_chat_id_for("zapper-worker-c", "c"));
        assert!(worker_chat_id_for("intern-worker-c", "c"));
        assert!(!worker_chat_id_for("intern-worker-d", "c"));
        assert_eq!(
            legacy::current_tool("zapper_command"),
            Some("intern_command")
        );
        assert_eq!(legacy::current_tool("zot_command"), Some("intern_command"));
    }

    #[test]
    fn forwarded_requests_use_names_older_engines_read() {
        let current = serde_json::json!({
            "commandId": "c", "internId": "z", "_internActor": "a",
            "_internWorkerChatId": "w", "_zapperActor": "stale",
            "action": {"type": "delegate", "worker": {"chatId": "intern-worker-c"}}
        });
        let old = legacy::to_legacy_params(current.clone());
        assert_eq!(old["zapperId"], "z");
        assert_eq!(old["_zapperActor"], "a");
        assert_eq!(old["_zapperWorkerChatId"], "w");
        assert_eq!(old["action"]["worker"]["chatId"], "zapper-worker-c");
        assert!(old.get("internId").is_none());
        let back = legacy::from_legacy_params(old);
        assert_eq!(back["internId"], "z");
        assert_eq!(back["_internActor"], "a");
        assert!(back.get("zapperId").is_none());
        // A legacy field never overrides a current one.
        let both =
            legacy::from_legacy_params(serde_json::json!({"internId": "new", "zapperId": "old"}));
        assert_eq!(both, serde_json::json!({"internId": "new"}));
        assert_eq!(
            legacy::events_to_legacy(serde_json::json!([{"id": "e", "internId": "z"}])),
            serde_json::json!([{"id": "e", "zapperId": "z"}])
        );
    }
}
