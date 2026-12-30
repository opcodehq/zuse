//! Every RPC method described once: how its reply arrives, where it runs, how
//! it is admitted, how long a forwarded call may take, and what the cloud,
//! the guest computer, the hosted controller and analytics do with it.
//!
//! Routers, guards and counters read [`spec`] or [`request`] instead of keeping
//! their own lists. A method without a row is unary, served by the connected
//! engine, and waits for execution admission: the safe default.
use super::*;
use crate::{
    automation, cloud_orchestration, computer_tasks, control, creation_source, custom_acp,
    external_chat, handoff, interns, machine_setup, permission, project_creation, rewind,
    t3_import, usage, usage_prices,
};
use serde_json::Value;
use std::collections::HashMap;
use std::sync::LazyLock;
use std::time::Duration;

/// How the reply arrives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reply {
    Unary,
    Stream,
    /// A stream newer engines serve. A forwarder opens it with an
    /// acknowledgement, so an older peer's unknown-method error surfaces
    /// instead of looking like an empty stream.
    VersionedStream,
}

impl Reply {
    pub fn is_stream(self) -> bool {
        self != Self::Unary
    }
}

/// Who serves the method.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Route {
    /// The engine the caller is connected to.
    Engine,
    /// The device `targetDeviceId` names; another device's call is forwarded.
    Device,
    /// The device hosting `chatId`. The engine sets `targetDeviceId` to it and
    /// refuses a call that names another device.
    ChatHost,
    /// Like [`Route::Device`], with a tunnel for the login's local callback.
    AgentLogin,
    /// The account's cloud API, called through the connected engine.
    Cloud,
    /// Workspace sign-in and organizations on the connected engine.
    Auth,
    /// The Zuse account the controller signs in to.
    Account,
}

impl Route {
    /// Honours `targetDeviceId`.
    pub fn forwardable(self) -> bool {
        matches!(self, Self::Device | Self::ChatHost | Self::AgentLogin)
    }
}

/// What the engine requires before running the method.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Admission {
    /// Waits for execution admission. A caller that loses the reply cannot
    /// know whether it ran.
    Execution,
    /// A read: served while execution is closed, and safe to retry.
    Read,
    /// Execution admission plus the filesystem lease. Refused for archived chats.
    Filesystem,
}

/// What the cloud server does with the method for a computer whose commands
/// it admits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloudServer {
    /// The computer serves it.
    Computer,
    /// The server admits it in order before the computer runs it.
    Command,
    /// The server answers it from what it holds (the queue, held files).
    Read,
    /// The server takes the bytes while the computer sleeps.
    Upload,
    /// The server's own command verb.
    Native,
}

/// One method's description. Build rows with [`m`] and the chained setters.
#[derive(Debug, Clone, Copy)]
pub struct Method {
    pub name: &'static str,
    pub reply: Reply,
    pub route: Route,
    pub admission: Admission,
    pub cloud: CloudServer,
    /// Refused on a cloud computer's engine: work there is admitted through
    /// the server's command lane.
    pub guest_blocked: bool,
    /// Served by the hosted (browser) cloud controller.
    pub hosted: bool,
    /// Behind the cloud computers kill switch (`ZUSE_CLOUD_BETA=0`).
    pub beta: bool,
    /// Counts as a person's work on a cloud computer and postpones idling.
    pub activity: bool,
    /// Keeps a `claude-proxy` harness param as sent. Every other method
    /// reads it as `claude-code`.
    pub keeps_claude_proxy: bool,
    /// The reply may carry a non-empty `refusal`, which analytics counts as
    /// a failure.
    pub may_refuse: bool,
    /// The analytics feature a call counts toward.
    pub feature: Option<&'static str>,
    /// The name engines and clients from before a rename still use.
    pub legacy: Option<&'static str>,
    deadline: Duration,
    by_params: Option<fn(Method, &Value) -> Method>,
}

const STANDARD_DEADLINE: Duration = Duration::from_secs(30);

/// A unary method the connected engine serves after execution admission.
const fn m(name: &'static str) -> Method {
    Method {
        name,
        reply: Reply::Unary,
        route: Route::Engine,
        admission: Admission::Execution,
        cloud: CloudServer::Computer,
        guest_blocked: false,
        hosted: false,
        beta: false,
        activity: false,
        keeps_claude_proxy: false,
        may_refuse: false,
        feature: None,
        legacy: None,
        deadline: STANDARD_DEADLINE,
        by_params: None,
    }
}

impl Method {
    const fn stream(mut self) -> Self {
        self.reply = Reply::Stream;
        self
    }
    const fn versioned_stream(mut self) -> Self {
        self.reply = Reply::VersionedStream;
        self
    }
    const fn route(mut self, route: Route) -> Self {
        self.route = route;
        self
    }
    const fn device(self) -> Self {
        self.route(Route::Device)
    }
    const fn read(mut self) -> Self {
        self.admission = Admission::Read;
        self
    }
    const fn filesystem(mut self) -> Self {
        self.admission = Admission::Filesystem;
        self
    }
    const fn deadline(mut self, secs: u64) -> Self {
        self.deadline = Duration::from_secs(secs);
        self
    }
    const fn cloud(mut self, cloud: CloudServer) -> Self {
        self.cloud = cloud;
        self
    }
    /// A server-admitted command, which the guest therefore refuses.
    const fn command(self) -> Self {
        self.cloud(CloudServer::Command).guest_blocked()
    }
    const fn guest_blocked(mut self) -> Self {
        self.guest_blocked = true;
        self
    }
    const fn hosted(mut self) -> Self {
        self.hosted = true;
        self
    }
    const fn beta(mut self) -> Self {
        self.beta = true;
        self
    }
    const fn activity(mut self) -> Self {
        self.activity = true;
        self
    }
    const fn keeps_claude_proxy(mut self) -> Self {
        self.keeps_claude_proxy = true;
        self
    }
    const fn may_refuse(mut self) -> Self {
        self.may_refuse = true;
        self
    }
    const fn feature(mut self, feature: &'static str) -> Self {
        self.feature = Some(feature);
        self
    }
    const fn legacy(mut self, name: &'static str) -> Self {
        self.legacy = Some(name);
        self
    }
    const fn by_params(mut self, refine: fn(Method, &Value) -> Method) -> Self {
        self.by_params = Some(refine);
        self
    }

    /// How long a forwarded unary call waits for the remote reply. Streams
    /// are unbounded: a quiet watch is healthy.
    pub fn forward_deadline(&self) -> Option<Duration> {
        (!self.reply.is_stream()).then_some(self.deadline)
    }

    /// Safe to retry after a lost reply, and served while execution is closed.
    pub fn retryable_read(&self) -> bool {
        self.admission == Admission::Read
    }
}

/// The row for `name`. Unknown methods get the default row.
pub fn spec(name: &str) -> &'static Method {
    static UNKNOWN: Method = m("");
    INDEX.get(name).copied().unwrap_or(&UNKNOWN)
}

/// The row for this call: a few methods change with their params (the
/// `Mutate` op, a listing action, a passive attachment).
pub fn request(name: &str, params: &Value) -> Method {
    let spec = *spec(name);
    match spec.by_params {
        Some(refine) => refine(spec, params),
        None => spec,
    }
}

/// The current name of a method called by its pre-rename name.
pub fn current_name(legacy: &str) -> Option<&'static str> {
    LEGACY.get(legacy).copied().or_else(|| {
        interns::legacy::ZOT_METHODS
            .iter()
            .find(|(old, _)| *old == legacy)
            .map(|(_, current)| *current)
    })
}

static INDEX: LazyLock<HashMap<&'static str, &'static Method>> =
    LazyLock::new(|| METHODS.iter().map(|method| (method.name, method)).collect());

static LEGACY: LazyLock<HashMap<&'static str, &'static str>> = LazyLock::new(|| {
    METHODS
        .iter()
        .filter_map(|method| Some((method.legacy?, method.name)))
        .collect()
});

fn when_action(spec: Method, params: &Value, action: &str) -> Method {
    if params["action"] == action {
        spec.read()
    } else {
        spec
    }
}
fn listing(spec: Method, params: &Value) -> Method {
    when_action(spec, params, "list")
}
fn status(spec: Method, params: &Value) -> Method {
    when_action(spec, params, "status")
}
/// Only an explicit passive attachment is a read; anything else may resume
/// the computer.
fn passive_attachment(spec: Method, params: &Value) -> Method {
    if params.get("interactiveResume") == Some(&Value::Bool(false)) {
        spec.read()
    } else {
        spec
    }
}
/// A delegated call is served like the call it carries, on its target.
fn delegated(spec: Method, params: &Value) -> Method {
    let inner = request(params["method"].as_str().unwrap_or(""), &params["params"]);
    Method {
        reply: if inner.reply.is_stream() {
            Reply::Stream
        } else {
            Reply::Unary
        },
        admission: inner.admission,
        deadline: inner.deadline,
        activity: inner.activity,
        ..spec
    }
}
fn mutation(spec: Method, params: &Value) -> Method {
    match params["op"].as_str() {
        // Archiving waits for the host's checkpoint and checkout cleanup.
        Some("setChatArchived" | "forceDeleteChat") => {
            spec.route(Route::ChatHost).deadline(10 * 60)
        }
        // A conditional config change runs where the config lives. A cloud
        // computer accepts it from its own viewers: it only picks the choices
        // shown for the next message, and every run is still admitted by the
        // server and checked against the computer's catalog before it starts.
        // Refusing it locked a cloud Intern's composer (2026-12-18).
        Some("setChatConfig") if params.get("expectedConfig").is_some() => Method {
            guest_blocked: false,
            ..spec.device()
        },
        Some("renameChat" | "markChatSeen" | "changeSidebarPin") => Method {
            guest_blocked: false,
            ..spec
        },
        _ => spec,
    }
}

use CloudServer::{Native, Read as ServerRead, Upload};
use Route::{Account, AgentLogin, Auth, ChatHost, Cloud};

pub const METHODS: &[Method] = &[
    // Simulators. A hub cold boot and the first agent test preparation need
    // room for discovery, readiness checks and an already admitted operation.
    m(SIMULATOR_STATE).device().deadline(8 * 60),
    m(CONFIGURE_SIMULATORS).device().deadline(8 * 60),
    m(OPEN_SIMULATOR)
        .device()
        .deadline(8 * 60)
        .feature("simulator opened"),
    m(CLOSE_SIMULATOR)
        .device()
        .deadline(8 * 60)
        .feature("simulator closed"),
    m(SIMULATOR_INPUT).device().deadline(8 * 60),
    m(SIMULATOR_SCREENSHOT).device().deadline(8 * 60),
    m(SIMULATOR_FRAMES).device().versioned_stream(),
    m(SIMULATOR_TOOL).device().deadline(8 * 60),
    // Voice.
    m(VOICE_CAPABILITIES_V2).device(),
    m(PREPARE_VOICE_V2)
        .device()
        .deadline(65)
        .feature("voice preparation requested"),
    m(OWN_VOICE_V2).device().versioned_stream(),
    m(NEGOTIATE_VOICE_V2).device().deadline(95),
    m(CONFIRM_VOICE_MEDIA_V2).device(),
    m(REPORT_VOICE_MEDIA_V2).device(),
    m(STOP_VOICE_V2).device().feature("voice stopped"),
    m(CANCEL_VOICE_ATTEMPT_V2).device(),
    // Dictation needs no sign-in, so it is served while execution is closed.
    m(WATCH_DICTATION).versioned_stream().read(),
    m(CHANGE_DICTATION_MODEL).read(),
    m(CHANGE_DICTATION_WORDS).read(),
    m(WARM_DICTATION).read(),
    m(DICTATE).read(),
    m(WATCH_PREVIEWS).stream(),
    // Page traffic runs on the caller's own connection to the computer, so it
    // is never forwarded through a relay. Cloud computers share their pages
    // through private preview links instead.
    m(OPEN_PORT_TUNNEL).versioned_stream().guest_blocked(),
    m(WRITE_PORT_TUNNEL).guest_blocked(),
    m(LIST_PREVIEWS).device().read(),
    m(CONFIGURE_PREVIEW).device().activity(),
    m(PUBLISH_OUTPUT)
        .device()
        .filesystem()
        .deadline(15 * 60)
        .activity(),
    m(LIST_PUBLICATIONS).device().read(),
    m(UNPUBLISH_OUTPUT).device().activity(),
    m(SET_OUTPUT_VISIBILITY).device().activity(),
    // Harnesses, providers and models.
    m(LIST_HARNESSES).device().read(),
    m(CANCEL_INSTALL).device(),
    m(INSTALL_HARNESS)
        .device()
        .deadline(15 * 60)
        .feature("provider installed"),
    m(GET_CHAT_ARCHIVE_STATUS).route(ChatHost).read(),
    m(GET_THREAD_CONVERSATION).device().read(),
    m(GET_CUSTOM_ACP_AGENTS).device().read(),
    m(custom_acp::catalog::GET).device().read(),
    m(custom_acp::catalog::ICON).device().read(),
    m(SET_CUSTOM_ACP_AGENT).device(),
    m(DELETE_CUSTOM_ACP_AGENT).device(),
    m(GET_USAGE_RESUME).route(ChatHost).read(),
    m(SET_USAGE_RESUME).route(ChatHost),
    m(RESUME_USAGE_LIMIT).route(ChatHost),
    m(WATCH_COMPACT_IDLE)
        .device()
        .stream()
        .read()
        .guest_blocked(),
    m(SET_COMPACT_IDLE).device().guest_blocked(),
    m(WATCH_COMPACT_IDLE_OFFER)
        .route(ChatHost)
        .versioned_stream()
        .read()
        .guest_blocked(),
    m(GET_TITLE_SETTINGS).device(),
    m(RECORD_DESKTOP_EVENT),
    m(RECORD_CHAT_OPENED),
    m(GET_ANALYTICS_SETTINGS).read(),
    m(SET_ANALYTICS_SETTINGS),
    m(SET_TITLE_SETTINGS).device().keeps_claude_proxy(),
    m(SET_HARNESS_ENABLED)
        .device()
        .keeps_claude_proxy()
        .feature("provider enablement changed"),
    // Model discovery may use the adapter's whole budget, plus relay and
    // shutdown overhead.
    m(LIST_MODELS)
        .device()
        .read()
        .deadline(100)
        .keeps_claude_proxy(),
    m(LIST_PROVIDER_MODELS)
        .device()
        .read()
        .deadline(100)
        .keeps_claude_proxy(),
    m(SET_PROVIDER_MODELS)
        .device()
        .deadline(100)
        .keeps_claude_proxy()
        .feature("provider models changed"),
    m(GET_CLAUDE_CONNECTION).device().read().deadline(60),
    m(SET_CLAUDE_CONNECTION).device().deadline(60),
    m(GET_MODEL_API_KEYS).device().read(),
    m(SET_MODEL_API_KEY).device(),
    m(LIST_INFERENCE_ENDPOINTS).device().read(),
    m(SAVE_INFERENCE_ENDPOINT).device().deadline(60),
    m(DELETE_INFERENCE_ENDPOINT).device(),
    m(PROBE_INFERENCE_ENDPOINT).device().read().deadline(60),
    m(LIST_SKILLS).device(),
    // The GitHub download may take its full 40 seconds, then the checkout's
    // filesystem work and the relayed response follow.
    m(PROJECT_SKILL_CATALOG)
        .device()
        .deadline(75)
        .by_params(listing),
    m(LIST_COMMANDS).device().deadline(100),
    m(REQUEST_PRIVATE_OPERATION).device().deadline(11 * 60),
    // Someone may have to approve the read in the 1Password app first.
    m(SUBMIT_PRIVATE_SECRET).device().deadline(60),
    m(CHECK_SECRET_REFERENCE).device().read().deadline(60),
    m(STORE_PASTED_KEY).device(),
    // Chat commands and the queue live on the chat doc, and only its host
    // may send from them.
    m(QUEUE_COMMAND).device().command().activity(),
    m(TAKE_PROJECT_ACTION_SETUP).device(),
    m(RELAY_COMMAND).guest_blocked().activity(),
    m(RETRY_DELIVERY)
        .guest_blocked()
        .feature("delivery retried"),
    m(CREATE_THREAD_SESSION)
        .device()
        .command()
        .activity()
        .feature("conversation tab created"),
    m(FORK_SIDE_CHAT)
        .device()
        .guest_blocked()
        .activity()
        .feature("session forked"),
    m(rewind::PREVIEW_REWIND)
        .device()
        .guest_blocked()
        .deadline(60)
        .read(),
    m(rewind::REWIND_CHAT)
        .device()
        .guest_blocked()
        .deadline(120)
        .activity()
        .feature("message edited"),
    m(rewind::UNDO_REWIND)
        .device()
        .guest_blocked()
        .deadline(120)
        .activity()
        .feature("message edit undone"),
    m(WATCH_DOC_MESSAGES).device().stream().read(),
    m(FOCUS_CHAT).activity(),
    m(WATCH_QUEUE)
        .device()
        .stream()
        .read()
        .cloud(ServerRead)
        .guest_blocked(),
    m(QUEUE_MESSAGE)
        .device()
        .command()
        .activity()
        .feature("message queued"),
    m(UPDATE_QUEUED_MESSAGE)
        .device()
        .command()
        .activity()
        .feature("queued message edited"),
    m(BEGIN_QUEUED_MESSAGE_EDIT).device().command().activity(),
    // A lease heartbeat, not a person's work.
    m(RENEW_QUEUED_MESSAGE_EDIT).device().command(),
    m(FINISH_QUEUED_MESSAGE_EDIT).device().command().activity(),
    m(MOVE_QUEUED_MESSAGE)
        .device()
        .command()
        .activity()
        .feature("queued message reordered"),
    m(REMOVE_QUEUED_MESSAGE)
        .device()
        .command()
        .activity()
        .feature("queued message removed"),
    m(SEND_QUEUED_MESSAGE_NOW)
        .device()
        .command()
        .activity()
        .feature("queued message sent"),
    m(STEER_QUEUED_MESSAGE_NOW)
        .device()
        .command()
        .activity()
        .feature("queued message steered"),
    // Sync and the workspace doc.
    m(PROBE_SYNC),
    m(SYNC_STATUS),
    m(WATCH_CONNECTIVITY).stream(),
    m(WATCH_TRANSFERS).stream(),
    m(WATCH_CHATS).stream().read(),
    m(WATCH_CHAT_CONFIG).device().versioned_stream().read(),
    m(WATCH_SIDEBAR_PREFERENCES).stream(),
    m(WATCH_DEVICES).stream(),
    m(WATCH_SESSIONS).stream().read(),
    m(WATCH_SPACES).stream().read(),
    m(MUTATE).guest_blocked().by_params(mutation),
    m(DELEGATED_MCP_REQUEST)
        .device()
        .guest_blocked()
        .by_params(delegated),
    m(LOCAL_DEVICE).read(),
    m(ENGINE_INFO),
    m(ENGINE_READY),
    m(STOP_ENGINE).guest_blocked(),
    // Workspace sign-in.
    m(AUTH_STATUS).route(Auth).stream().read(),
    m(SIGN_IN).route(Auth),
    m(SIGN_IN_HEADLESS).route(Auth),
    m(COMPLETE_SIGN_IN).route(Auth),
    m(SIGN_OUT).route(Auth),
    m(LIST_ORGS).route(Auth),
    m(CREATE_ORG).route(Auth),
    m(SELECT_ORG).route(Auth),
    m(LOCAL_IMPORT_STATUS),
    m(DISCOVER_LOCAL_MCP_SERVERS),
    m(IMPORT_LOCAL_WORKSPACE).stream().guest_blocked(),
    // Repositories, worktrees and folders are device-local filesystem state.
    m(LIST_REPOS).device().read(),
    m(ADD_REPO).device().feature("repository added"),
    m(CLONE_REPO)
        .device()
        .deadline(15 * 60)
        .feature("repository cloned"),
    m(CREATE_REPO).device().feature("repository created"),
    m(LIST_BRANCHES).device(),
    m(LIST_REFS).device().read(),
    m(LIST_GIT_HISTORY).device(),
    // A best-effort fetch of the base, then several local reads.
    m(GET_BRANCH_GRAPH).device().read().deadline(60),
    m(SEARCH_GIT_HISTORY).device(),
    m(RESOLVE_GIT_AVATARS).device(),
    // Served by the connected engine: the browser asks it for the image, whatever computer a chat runs on.
    m(RESOLVE_AVATAR).read(),
    m(FETCH_ALL)
        .device()
        .deadline(15 * 60)
        .activity()
        .feature("references fetched"),
    m(SWITCH_REF)
        .device()
        .filesystem()
        .activity()
        .feature("reference switched"),
    m(LIST_FOLDERS).device().read(),
    m(INSPECT_FOLDER).device().read(),
    m(GET_WORKTREE_SETTINGS).device(),
    m(SET_WORKTREE_SETTINGS).device(),
    m(WATCH_KEEP_AWAKE).device().stream().read(),
    m(SET_KEEP_AWAKE).device(),
    m(GET_STORAGE_USAGE).device().read().deadline(5 * 60),
    m(SET_STORAGE_SETTINGS).device().deadline(5 * 60),
    m(CLEAR_ARCHIVE_FILES).device().deadline(5 * 60),
    m(RUNNING_NOW).device().read(),
    m(STOP_RUNNING).device().activity(),
    m(RECENT_ERRORS).device().read(),
    m(GET_TELEMETRY_SETTINGS).device().read(),
    m(SET_TELEMETRY_SETTINGS).device(),
    m(TEST_TELEMETRY).device().read().deadline(60),
    m(EXAMINE).device().read().deadline(60),
    m(LIST_DRIVES).device(),
    m(CREATE_FOLDER).device(),
    m(SEARCH_HOME_FOLDERS).device(),
    m(RELEASE_HOME_FOLDER_SEARCH).device(),
    m(SEARCH_FILES).device().read(),
    m(project_creation::GITHUB_STATUS).device().read(),
    m(project_creation::GITHUB_REPOS).device().read(),
    m(project_creation::DEFAULT_PARENT).device().read(),
    m(project_creation::START)
        .device()
        .feature("project creation started"),
    m(project_creation::LIST).device().read(),
    m(project_creation::WATCH).device().stream().read(),
    m(project_creation::CANCEL)
        .device()
        .feature("project creation cancelled"),
    m(project_creation::RETRY)
        .device()
        .feature("project creation retried"),
    m(handoff::EXPORT).device(),
    // Handoff on a cloud computer is export only (`EXPORT_CLOUD`). It never
    // receives, stages or adopts a chat from elsewhere.
    m(handoff::STAGE).device().guest_blocked(),
    m(handoff::MOVE_CLOUD_CHAT)
        .device()
        .stream()
        .guest_blocked(),
    m(handoff::EXPORT_CLOUD),
    // A cloud computer receives a device's chat only through a handoff the
    // owner created on the server (`IMPORT_CLOUD`); it never starts one.
    m(handoff::IMPORT_CLOUD),
    m(handoff::MOVE_CHAT_TO_CLOUD)
        .device()
        .stream()
        .guest_blocked(),
    m(handoff::LOCAL_CHAT_MOVE).device().read(),
    m(handoff::LOCAL_CHAT_MOVES).device().read(),
    m(handoff::CLOUD_HANDOFF_STATUS).beta(),
    // The workspace file surface. The checkout lives on the target device.
    m(WORKSPACE_SYNC_SNAPSHOT).device().stream().read(),
    m(LIST_WORKSPACE_DIRECTORY).device().read(),
    m(SEARCH_WORKSPACE_FILES).device(),
    m(WARM_WORKSPACE_SEARCH).device(),
    m(SEARCH_WORKSPACE_CONTENT).device(),
    m(SEARCH_MESSAGES).device().read(),
    m(READ_WORKSPACE_IMAGE).device(),
    m(READ_WORKSPACE_FILE).device().read(),
    m(READ_WORKSPACE_FILE_CHUNK).device().read(),
    m(MOVE_WORKSPACE_ENTRY)
        .device()
        .filesystem()
        .activity()
        .feature("workspace entry moved"),
    m(DELETE_WORKSPACE_ENTRY)
        .device()
        .filesystem()
        .activity()
        .feature("workspace entry deleted"),
    m(WRITE_WORKSPACE_FILE).device().filesystem().activity(),
    m(WATCH_WORKSPACE_FILES).device().stream(),
    m(CREATE_WORKTREE)
        .device()
        .filesystem()
        .deadline(120)
        .activity()
        .feature("worktree created"),
    m(DELETE_WORKTREE)
        .device()
        .filesystem()
        .activity()
        .feature("worktree deleted"),
    m(CHECK_CHAT_DIRECTORY).device().read(),
    m(RESTORE_CHAT_DIRECTORY)
        .device()
        .filesystem()
        .deadline(120)
        .activity()
        .feature("chat directory restored"),
    // Project actions live in the owning engine's private profile store.
    m(LIST_PROJECT_ACTIONS).device(),
    m(UPSERT_PROJECT_ACTION)
        .device()
        .feature("project action saved"),
    m(DELETE_PROJECT_ACTION)
        .device()
        .feature("project action deleted"),
    m(RUN_PROJECT_ACTION)
        .device()
        .filesystem()
        .activity()
        .feature("project action run"),
    // Terminals live on the chat's host device.
    m(LIST_TERMINALS).device().read(),
    m(OPEN_TERMINAL)
        .device()
        .filesystem()
        .activity()
        .feature("terminal opened"),
    m(SUBSCRIBE_TERMINAL).device().stream().read(),
    m(WRITE_TERMINAL).device().activity(),
    m(RESIZE_TERMINAL).device(),
    m(CLOSE_TERMINAL)
        .device()
        .activity()
        .feature("terminal closed"),
    // Checkout diffs and change requests are produced where the checkout lives.
    m(WATCH_CHECKOUT_DIFFS).device().stream(),
    m(WATCH_WORKSPACE_GIT_STATUS).device().versioned_stream(),
    m(WATCH_CHECKOUT_CHANGE_REQUEST).device().versioned_stream(),
    m(LIST_CHANGE_REQUEST_PAGE).device(),
    m(GET_CHANGE_REQUEST_REPOSITORY).device(),
    m(GET_CHANGE_REQUEST).device(),
    m(GET_GITHUB_APP_STATUS).device().read(),
    m(START_GITHUB_APP_SIGN_IN).device(),
    m(CANCEL_GITHUB_APP_SIGN_IN).device(),
    m(SIGN_OUT_GITHUB_APP).device(),
    // Zuse Review runs on the device with the checkout and its agent accounts.
    m(GET_CODE_REVIEW_SETUP).device(),
    m(START_CODE_REVIEW).device(),
    m(LIST_CODE_REVIEWS).device(),
    m(GET_CODE_REVIEW).device(),
    m(CANCEL_CODE_REVIEW).device(),
    m(REPORT_BUG).guest_blocked().feature("bug reported"),
    m(POST_CHANGE_REQUEST_COMMENT)
        .device()
        .activity()
        .feature("pull request commented"),
    m(UPDATE_CHANGE_REQUEST)
        .device()
        .activity()
        .may_refuse()
        .feature("pull request updated"),
    m(UPDATE_CHANGE_REQUEST_AT_HEAD)
        .device()
        .may_refuse()
        .feature("pull request updated"),
    m(GET_CHANGE_REQUEST_DIFF).device(),
    m(GET_CHECKOUT_DIFF).device().read(),
    m(DISCARD_WORKING_TREE)
        .device()
        .filesystem()
        .feature("checkout discarded"),
    m(GET_CHECKOUT_FILE_DIFF_TEXT).device().read(),
    // Agent accounts are per-device CLI logins.
    m(LIST_PICKER_LABELS).device().read(),
    m(SET_PICKER_LABEL).device(),
    m(LIST_AGENT_ACCOUNTS).device().read(),
    m(ACTIVATE_AGENT_ACCOUNT)
        .device()
        .feature("provider account selected"),
    m(FORGET_AGENT_ACCOUNT)
        .device()
        .feature("provider account removed"),
    m(START_AGENT_LOGIN)
        .route(AgentLogin)
        .feature("provider login"),
    m(COMPLETE_AGENT_LOGIN).route(AgentLogin),
    m(POLL_AGENT_LOGIN).route(AgentLogin),
    m(CANCEL_AGENT_LOGIN).route(AgentLogin),
    // Uploads target the chat's host device, which reads the committed file
    // from its own disk.
    m(UPLOAD_CHUNK).device().cloud(Upload),
    m(UPLOAD_COMMIT).device().cloud(Upload),
    m(READ_ATTACHMENT_CHUNK).device().read().cloud(ServerRead),
    m(OPEN_VISUAL).device().stream(),
    m(CONTROL_VISUAL).device(),
    m(DRAW_VISUAL).device(),
    m(OPEN_MCP_APP).device().read().versioned_stream(),
    // The tool itself may take a while; the server decides, not the page.
    m(CALL_MCP_APP).device().deadline(5 * 60),
    m(PUBLISH_VISUAL),
    m(PUBLISH_UI_BLOCK),
    m(FETCH_TOOL_BLOB).device().read(),
    m(READ_MESSAGE_PART).device().read(),
    // Updates report and apply on the device whose binary they concern.
    m(UPDATE_STATUS).device().stream(),
    m(APPLY_UPDATE)
        .device()
        .deadline(15 * 60)
        .feature("update applied"),
    m(WATCH_HARNESS_UPDATES).device().versioned_stream(),
    // Every enabled provider is checked two at a time; each may need a CLI
    // probe and a network request.
    m(CHECK_HARNESS_UPDATES).device().deadline(4 * 60),
    // Headroom beyond the provider's 15-minute mutation timeout for queueing,
    // verification and the relayed response.
    m(APPLY_HARNESS_UPDATE).device().deadline(20 * 60),
    m(CANCEL_HARNESS_UPDATE).device(),
    m(DISMISS_HARNESS_UPDATE).device(),
    m(SET_HARNESS_UPDATE_POLICY).device(),
    // The account's computers and managed access.
    m(LIST_ACCOUNT_ROUTES).read(),
    m(REMEMBER_ACCOUNT_ROUTE),
    m(FORGET_ACCOUNT_ROUTE),
    m(REMOVE_ACCOUNT_COMPUTER),
    m(BOOTSTRAP_ACCOUNT_CONNECTION),
    m(LIST_ACCOUNT_ENVIRONMENTS).read(),
    m(LIST_CONNECTED_COMPUTERS).read(),
    m(MANAGED_HOST_STATUS).read(),
    m(WATCH_MANAGED_HOST).stream().read(),
    m(LINK_MANAGED_HOST),
    m(UNLINK_MANAGED_HOST),
    m(LIST_ACCOUNT_DEVICES).read(),
    m(REVOKE_ACCOUNT_DEVICE),
    // Cloud computers.
    m(CLOUD_CONTEXT).route(Cloud).read().hosted().beta(),
    m(CLOUD_EVENTS).route(Cloud).stream().read().hosted().beta(),
    m(CLOUD_CREATE)
        .route(Cloud)
        .hosted()
        .beta()
        .feature("cloud workspace created"),
    // Streams for some inner methods.
    m(CLOUD_ENVIRONMENT)
        .route(Cloud)
        .hosted()
        .beta()
        .by_params(passive_attachment),
    m(CLOUD_ENVIRONMENT_RETRY).route(Cloud).hosted().beta(),
    m(CLOUD_RPC).route(Cloud).hosted().beta(),
    m(CLOUD_WORKSPACE_TEAM).route(Cloud).read().hosted(),
    m(CLOUD_WORKSPACE_INVITATIONS_RECEIVED)
        .route(Cloud)
        .read()
        .hosted(),
    m(CLOUD_WORKSPACE_INVITATION_ACCEPT).route(Cloud).hosted(),
    m(CLOUD_WORKSPACE_INVITATION_DECLINE).route(Cloud).hosted(),
    m(CLOUD_MODEL_POLICY).route(Cloud).read().hosted(),
    m(CLOUD_MODEL_POLICY_UPDATE).route(Cloud).hosted(),
    m(CLOUD_MODEL_PREFERENCES).route(Cloud).read().hosted(),
    m(CLOUD_MODEL_PREFERENCES_UPDATE).route(Cloud).hosted(),
    m(CLOUD_WORKSPACE_NAME_UPDATE).route(Cloud).hosted(),
    m(CLOUD_WORKSPACE_DEFAULTS_UPDATE).route(Cloud).hosted(),
    m(CLOUD_WORKSPACE_DELETION).route(Cloud).read().hosted(),
    m(CLOUD_WORKSPACE_DELETION_REQUEST).route(Cloud).hosted(),
    m(CLOUD_WORKSPACE_AUTOMATIONS).route(Cloud).read().hosted(),
    m(CLOUD_WORKSPACE_AUTOMATION_SAVE).route(Cloud).hosted(),
    m(CLOUD_WORKSPACE_AUTOMATION_TRIGGER).route(Cloud).hosted(),
    m(CLOUD_WORKSPACE_AUTOMATION_RUNS)
        .route(Cloud)
        .read()
        .hosted(),
    m(CLOUD_WORKSPACE_MEMBER_UPDATE).route(Cloud).hosted(),
    m(CLOUD_WORKSPACE_INVITE).route(Cloud).hosted(),
    m(CLOUD_WORKSPACE_INVITE_RESEND).route(Cloud).hosted(),
    m(CLOUD_WORKSPACE_INVITE_REVOKE).route(Cloud).hosted(),
    m(CLOUD_WORKSPACE_CLEANUP).route(Cloud).hosted(),
    m(CLOUD_WORKSPACE_LIST).route(Cloud).read().hosted(),
    m(CLOUD_WORKSPACE_CREATE).route(Cloud).hosted(),
    m(CLOUD_WORKSPACE_DEFAULT).route(Cloud).hosted(),
    m(CLOUD_WORKSPACE_AGREEMENT).route(Cloud).read().hosted(),
    m(CLOUD_CHAT_SHARING).route(Cloud).read().hosted(),
    m(CLOUD_CHAT_SHARING_UPDATE).route(Cloud).hosted(),
    m(CLOUD_BILLING_MEMBER_LIMITS).route(Cloud).read().hosted(),
    m(CLOUD_BILLING_MEMBER_LIMITS_UPDATE).route(Cloud).hosted(),
    m(WATCH_WORKSPACE_CONTENT_ACCESS).stream().read(),
    m(CLOUD_WORKSPACES).route(Cloud).read().hosted().beta(),
    m(CLOUD_LIST_PUBLICATIONS)
        .route(Cloud)
        .read()
        .hosted()
        .beta(),
    m(CLOUD_LIST_PUBLICATION_VERSIONS)
        .route(Cloud)
        .read()
        .hosted()
        .beta(),
    m(CLOUD_LIST_PREVIEWS).route(Cloud).read().hosted().beta(),
    m(CLOUD_SET_PUBLICATION_VISIBILITY)
        .route(Cloud)
        .hosted()
        .beta(),
    m(CLOUD_UNPUBLISH_OUTPUT).route(Cloud).hosted().beta(),
    m(CLOUD_ACTIVATE_PUBLICATION_VERSION)
        .route(Cloud)
        .hosted()
        .beta(),
    m(CLOUD_WAKE_PREVIEW).route(Cloud).hosted().beta(),
    m(CLOUD_STOP_PREVIEW).route(Cloud).hosted().beta(),
    m(CLOUD_CONFIGURE_PREVIEW).route(Cloud).hosted().beta(),
    m(CLOUD_SET_PREVIEW_ACCESS).route(Cloud).hosted().beta(),
    m(CLOUD_HISTORY).route(Cloud).read().hosted().beta(),
    m(MACHINE_RESOURCES).read(),
    m(SSH_PREPARE),
    m(SSH_TUNNEL).stream(),
    m(SSH_TUNNEL_WRITE),
    m(SSH_TUNNEL_CLOSE),
    m(POOF_ATTACH),
    m(CLOUD_POOF_OPEN).route(Cloud).stream().beta(),
    m(CLOUD_CLEANUP_MIRROR).route(Cloud).beta(),
    m(CLOUD_DELETE)
        .route(Cloud)
        .hosted()
        .beta()
        .feature("cloud workspace deleted"),
    m(CLOUD_UNARCHIVE)
        .route(Cloud)
        .hosted()
        .beta()
        .feature("cloud workspace resumed"),
    m(CLOUD_ARCHIVE)
        .route(Cloud)
        .hosted()
        .beta()
        .feature("cloud workspace archived"),
    m(CLOUD_LOCAL_TERMINAL).route(Cloud).stream().beta(),
    m(CLOUD_SYNC_STATUS).route(Cloud).read().beta(),
    m(CLOUD_SYNC_CONFIGURE).route(Cloud).beta(),
    m(CLOUD_SYNC_RETRY).route(Cloud).beta(),
    m(CLOUD_CHECKOUT_SYNC_STATUS).read().beta(),
    m(CLOUD_CHECKOUT_SYNC_CONFIGURE).beta(),
    m(CLOUD_CHECKOUT_SYNC_RESUME).beta(),
    m(CLOUD_CHECKOUT_SYNC_DELETE_FOLDER).beta(),
    m(CLOUD_PAUSE)
        .route(Cloud)
        .hosted()
        .beta()
        .feature("cloud workspace paused"),
    m(CLOUD_RUNTIME_REPAIR)
        .route(Cloud)
        .hosted()
        .beta()
        .by_params(status),
    m(CLOUD_ALLOCATION_RETRY).route(Cloud).hosted().beta(),
    m(CLOUD_COMPUTER_RECREATION)
        .route(Cloud)
        .hosted()
        .beta()
        .by_params(status),
    m(CLOUD_RUNTIME_UPDATE_STATUS)
        .route(Cloud)
        .read()
        .hosted()
        .beta(),
    m(CLOUD_WORKSPACE).route(Cloud).read().hosted().beta(),
    m(CLOUD_WORKSPACE_RENAME).route(Cloud).hosted().beta(),
    m(CLOUD_INTERNS)
        .route(Cloud)
        .read()
        .hosted()
        .beta()
        .legacy("CloudZappers"),
    m(CLOUD_INTERN_COMPUTERS)
        .route(Cloud)
        .read()
        .hosted()
        .beta()
        .legacy("CloudZapperComputers"),
    m(CLOUD_INTERN_COMPUTER_DELETE)
        .route(Cloud)
        .hosted()
        .beta()
        .legacy("CloudZapperComputerDelete"),
    m(CLOUD_COMPUTER_CONTROL).route(Cloud).hosted().beta(),
    m(CLOUD_ACCOUNT_STATUS).route(Account).stream().read(),
    m(CLOUD_ACCOUNT_SIGN_IN)
        .route(Account)
        .feature("account sign in started"),
    m(CLOUD_ACCOUNT_SIGN_OUT)
        .route(Account)
        .feature("account signed out"),
    m(PLUGINS).by_params(listing),
    m(PLUGIN_TOOLS),
    m(MODEL_CONNECTIONS).read(),
    m(MODEL_CONNECT)
        .stream()
        .feature("model connection started"),
    m(MODEL_RENAME),
    m(MODEL_PREFERRED).feature("preferred model connection changed"),
    m(MODEL_DISCONNECT).feature("model connection removed"),
    m(MODEL_ACKNOWLEDGE_PLAN),
    m(MODEL_CANCEL_LOGIN),
    m(MODEL_COMPLETE_LOGIN),
    m(INSPECT_RECOVERY).device().read(),
    m(RESOLVE_RECOVERY).device().feature("recovery resolved"),
    // Pairing and network access belong to the connected profile.
    m(LIST_PAIRINGS).read(),
    m(CREATE_PAIRING).feature("device pairing created"),
    m(REVOKE_PAIRING).feature("device pairing revoked"),
    m(BROWSER_ACCESS_STATUS).read(),
    m(START_BROWSER_ACCESS).feature("browser access started"),
    m(STOP_BROWSER_ACCESS).feature("browser access stopped"),
    m(DIRECT_ACCESS_STATUS).read(),
    m(START_DIRECT_ACCESS).feature("direct access started"),
    m(STOP_DIRECT_ACCESS).feature("direct access stopped"),
    m(TAILSCALE_STATUS).read(),
    m(START_TAILSCALE).feature("tailscale started"),
    m(STOP_TAILSCALE).feature("tailscale stopped"),
    m(LOGOUT_TAILSCALE).feature("tailscale logged out"),
    m(LIST_PAIR_REQUESTS).read(),
    m(WATCH_PAIR_REQUESTS).stream().read(),
    m(ANSWER_PAIR_REQUEST),
    m(DISCOVER_TAILNET_HOSTS).read(),
    m(ASK_TAILNET_HOST),
    m(TAILNET_ASK_STATUS),
    m(CANCEL_TAILNET_ASK),
    m(RELAY_ACCESS_STATUS).read(),
    m(RESUME_RELAY_ACCESS),
    m(SET_RELAY_AUTO_START),
    m(SET_RELAY_APPS),
    m(START_RELAY_ACCESS).feature("relay access started"),
    m(STOP_RELAY_ACCESS).feature("relay access stopped"),
    m(CHAT_LINK_STATUS).route(ChatHost).read().guest_blocked(),
    m(SHARE_CHAT_LINK)
        .route(ChatHost)
        .guest_blocked()
        .feature("chat link shared"),
    m(STOP_CHAT_LINK)
        .route(ChatHost)
        .guest_blocked()
        .feature("chat link stopped"),
    m(SELECT_PLUGIN_WORKSPACE),
    m(GET_GIT_WORKSPACE).device().read().deadline(180),
    m(WATCH_GIT_WORKSPACE).device().versioned_stream().read(),
    m(WATCH_CHANGE_REQUEST).device().versioned_stream().read(),
    m(GIT_WORKSPACE_ACTION)
        .device()
        .deadline(180)
        .feature("git action"),
    // Runs a model, which a cloud computer only does after server admission.
    m(WRITE_GIT_TEXT)
        .device()
        .guest_blocked()
        .deadline(90)
        .feature("git text written"),
    // Billing and usage stay outside the cloud computers kill switch.
    m(CLOUD_BILLING_SUMMARY).route(Cloud).read().hosted(),
    m(USAGE_SUMMARY).device().read(),
    m(WRAPPED_YEAR).device().read().deadline(120),
    m(WRAPPED_STORY).read(),
    m(INTERN_USAGE_SUMMARY)
        .device()
        .read()
        .legacy("ZapperUsageSummary"),
    m(CLOUD_AGENT_USAGE).route(Cloud).read().hosted().beta(),
    m(CLOUD_BILLING_USAGE).route(Cloud).read().hosted(),
    m(CLOUD_PREPAID_BALANCE).route(Cloud).read().hosted(),
    m(CLOUD_PREPAID_CHECKOUT)
        .route(Cloud)
        .hosted()
        .feature("prepaid checkout started"),
    m(CLOUD_BILLING_ENTITLEMENTS).route(Cloud).read().hosted(),
    m(CLOUD_BILLING_CHECKOUT)
        .route(Cloud)
        .hosted()
        .feature("billing checkout started"),
    m(CLOUD_BILLING_PORTAL)
        .route(Cloud)
        .hosted()
        .feature("billing portal opened"),
    m(CLOUD_BILLING_CAP).route(Cloud).hosted(),
    m(CLOUD_PHONE_SETTINGS).route(Cloud).read().hosted(),
    m(CLOUD_PHONE_SETTINGS_UPDATE)
        .route(Cloud)
        .hosted()
        .feature("cloud phones toggled"),
    m(CLOUD_PHONE_KEY_CONNECT)
        .route(Cloud)
        .hosted()
        .feature("cloud phones revyl key connected"),
    m(CLOUD_PHONE_KEY_DISCONNECT).route(Cloud).hosted(),
    // Cloud projects, agents and machines.
    m(CLOUD_PROJECTS).route(Cloud).read().hosted().beta(),
    m(CLOUD_PROJECT_CONNECT)
        .route(Cloud)
        .hosted()
        .beta()
        .feature("cloud project connected"),
    m(CLOUD_PROJECT_REMOVE)
        .route(Cloud)
        .hosted()
        .beta()
        .feature("cloud project removed"),
    m(CLOUD_GITHUB).route(Cloud).read().hosted().beta(),
    m(CLOUD_GITHUB_INSTALL).route(Cloud).hosted().beta(),
    m(CLOUD_CAPABILITIES).route(Cloud).read().hosted().beta(),
    m(CLOUD_AGENT_CONNECTIONS)
        .route(Cloud)
        .read()
        .hosted()
        .beta(),
    m(CLOUD_AGENT_CONFIGURE).route(Cloud).hosted().beta(),
    m(CLOUD_AGENT_LOGIN).route(Cloud).hosted().beta(),
    m(CLOUD_AGENT_LOGIN_STATUS)
        .route(Cloud)
        .read()
        .hosted()
        .beta(),
    m(CLOUD_AGENT_LOGIN_CANCEL).route(Cloud).hosted().beta(),
    m(CLOUD_AGENT_LOGIN_CODE).route(Cloud).hosted().beta(),
    m(CLOUD_AGENT_DISCONNECT).route(Cloud).hosted().beta(),
    m(CLOUD_PROJECT_ENVIRONMENT)
        .route(Cloud)
        .read()
        .hosted()
        .beta(),
    m(CLOUD_PROJECT_ENVIRONMENT_SAVE)
        .route(Cloud)
        .hosted()
        .beta(),
    m(CLOUD_MACHINE).route(Cloud).read().hosted().beta(),
    m(CLOUD_MACHINE_SAVE).route(Cloud).hosted().beta(),
    m(CLOUD_MACHINE_REBUILD).route(Cloud).hosted().beta(),
    m(CLOUD_MACHINE_SETUP_PROPOSAL)
        .route(Cloud)
        .read()
        .hosted()
        .beta(),
    m(CLOUD_MACHINE_SETUP_APPLY).route(Cloud).hosted().beta(),
    m(CLOUD_MACHINE_SETUP_DISCARD).route(Cloud).hosted().beta(),
    m(CLOUD_PROJECT_SECRETS).route(Cloud).hosted().beta(),
    m(CLOUD_PROJECT_SECRET_SAVE).route(Cloud).hosted().beta(),
    m(CLOUD_PROJECT_SECRET_REVOKE).route(Cloud).hosted().beta(),
    m(CLOUD_IMAGE).route(Cloud).hosted().beta(),
    m(CLOUD_IMAGE_BUILD).route(Cloud).hosted().beta(),
    m(CLOUD_IMAGE_DELETE).route(Cloud).hosted().beta(),
    // Pull requests. Ownership is kept by the engine hosting the chat.
    m(OBSERVE_PR_WATCH).device(),
    m(SET_PR_WATCH)
        .device()
        .feature("pull request watch changed"),
    m(WATCH_PR_WATCHES).device().stream(),
    m(GET_PR_WATCH_DEFAULTS).device().read(),
    m(SET_PR_WATCH_DEFAULTS).device(),
    m(GET_GIT_DEFAULTS).device().read(),
    m(SET_GIT_DEFAULTS).device(),
    m(WATCH_PULL_REQUEST_LINKS).device().stream().read(),
    m(CLAIM_PULL_REQUEST).device(),
    m(RELEASE_PULL_REQUEST).device(),
    m(SET_PULL_REQUEST_POLICY).device(),
    m(FOLLOW_PHONE_PROGRESS),
    m(SAVE_PHONE_WIDGET).feature("phone widget saved"),
    m(DELETE_PHONE_WIDGET),
    m(LIST_PHONE_WIDGETS).read(),
    m(GET_PULL_REQUEST_STACK).device().read(),
    m(START_STACKED_PULL_REQUEST)
        .device()
        .deadline(3 * 60)
        .feature("stacked pull request started"),
    m(RESTACK_PULL_REQUESTS)
        .device()
        .feature("pull request stack restacked"),
    m(MERGE_PULL_REQUEST_STACK)
        .device()
        .feature("pull request stack merged"),
    m(ADD_TO_MERGE_QUEUE).device().feature("merge queue joined"),
    m(REMOVE_FROM_MERGE_QUEUE).device(),
    m(WATCH_PULL_REQUEST_FLOWS).device().versioned_stream(),
    m(WATCH_PULL_REQUEST_REVIEW).device().versioned_stream(),
    m(EDIT_PULL_REQUEST_REVIEW).device(),
    m(SEND_PULL_REQUEST_REVIEW)
        .device()
        .deadline(3 * 60)
        .feature("pull request review sent"),
    m(IMPORT_PULL_REQUEST_REVIEW).device().deadline(60),
    m(SET_REVIEW_THREAD_RESOLVED)
        .device()
        .feature("review thread resolved"),
    m(SET_PULL_REQUEST_FILES_VIEWED).device(),
    m(GET_GIT_PR_SETTINGS).route(Cloud).read().hosted(),
    m(SET_PERSONAL_GIT_PR_SETTINGS).route(Cloud).hosted(),
    m(SET_ORG_GIT_PR_SETTINGS).route(Cloud).hosted(),
    m(SUBMIT_MESSAGE).hosted().guest_blocked(),
    m(ACT_ON_MESSAGE).hosted().guest_blocked(),
    m(READ_MESSAGES).read().hosted(),
    m(OUTBOX_SEND).guest_blocked(),
    m(OUTBOX_WATCH).stream().read(),
    m(OUTBOX_ACK).guest_blocked(),
    m(OUTBOX_PREPARE).stream().guest_blocked(),
    m(CLOUD_TASK_COMMAND)
        .route(Cloud)
        .cloud(Native)
        .hosted()
        .beta(),
    m(CLOUD_TASK_ASSET).route(Cloud).hosted().beta(),
    // Slack. The connection is the account's; chat links are the host's.
    m(SLACK_CONNECTIONS).route(Cloud).read().hosted(),
    m(SLACK_CONNECT)
        .route(Cloud)
        .feature("notification integration connected")
        .hosted(),
    m(SLACK_DISCONNECT)
        .route(Cloud)
        .feature("notification integration disconnected")
        .hosted(),
    m(SLACK_CONFIRM).route(Cloud).hosted(),
    m(SLACK_UPDATE).route(Cloud).hosted(),
    m(SLACK_CHANNELS).read(),
    m(SLACK_CHAT_LINK).read(),
    m(SLACK_CHAT_LINK_CREATE),
    m(SLACK_CHAT_LINK_UPDATE),
    m(SLACK_CHAT_LINK_REMOVE),
    m(DISCORD_CONNECTIONS).route(Cloud).read().hosted(),
    m(DISCORD_CONNECT)
        .route(Cloud)
        .feature("notification integration connected")
        .hosted(),
    m(DISCORD_CONFIRM).route(Cloud).hosted(),
    m(DISCORD_DISCONNECT)
        .route(Cloud)
        .feature("notification integration disconnected")
        .hosted(),
    m(DISCORD_INTERN).read().legacy("DiscordZapper"),
    m(DISCORD_INTERN_CHANGE).legacy("DiscordZapperChange"),
    // The public control surface and Interns.
    m(control::API_INFO).device(),
    m(control::CALL),
    m(SET_INTERN_REACTION).device().legacy("SetZapperReaction"),
    m(control::INTERN_COMMAND).device().legacy("ZapperCommand"),
    m(control::INTERN_WEBSITE).device().legacy("ZapperWebsite"),
    m(control::WATCH_INTERNS)
        .device()
        .stream()
        .legacy("WatchZappers"),
    m(control::INTERN_FILES).device().legacy("ZapperFiles"),
    m(control::INTERN_EVENTS).device().legacy("ZapperEvents"),
    m(control::INTERN_ISSUE).device().legacy("ZapperIssue"),
    m(control::INTERN_DIGEST).device(),
    m(control::INTERN_THREAD).device().legacy("ZapperThread"),
    m(control::ACK_INTERN_EVENTS)
        .device()
        .legacy("AckZapperEvents"),
    m(control::INTERN_AUTOMATIONS)
        .device()
        .legacy("ZapperAutomations"),
    m(control::INTERN_SLACK).device().legacy("ZapperSlack"),
    m(control::INTERN_DISCORD).device().legacy("ZapperDiscord"),
    m(control::TEAM_MEMORY).device(),
    m(control::BIND_INTERN_WORKER)
        .device()
        .legacy(interns::legacy::BIND_WORKER),
    // A chat's own tools.
    m(cloud_orchestration::METHOD),
    m(computer_tasks::METHOD),
    m(machine_setup::METHOD),
    // Automations are owned and run by the project's host engine.
    m(automation::LIST).device(),
    m(automation::GET).device(),
    m(automation::SAVE).device(),
    m(automation::DELETE).device(),
    m(automation::RUN).device(),
    m(automation::RUNS).device(),
    m(automation::CANCEL).device(),
    m(automation::DISPATCH).device(),
    m(automation::CAPABILITIES).device(),
    m(automation::TEMPLATES).device(),
    m(permission::LIST).device(),
    m(permission::UPDATE)
        .device()
        .feature("permission rule changed"),
    m(permission::REMOVE)
        .device()
        .feature("permission rule removed"),
    m(usage::OVERVIEW).device(),
    m(usage::SESSIONS).device(),
    m(usage_prices::SET_PRICE)
        .device()
        .feature("model price changed"),
    m(creation_source::LIST).device(),
    m(creation_source::RESOLVE)
        .device()
        .deadline(180)
        .feature("creation source selected"),
    m(external_chat::LIST).device(),
    m(external_chat::IMPORT)
        .device()
        .feature("conversation imported"),
    m(t3_import::STATUS).device(),
    m(t3_import::START)
        .device()
        .feature("conversation imported"),
];

#[cfg(test)]
mod tests {
    #[test]
    fn preview_and_publication_routes_preserve_delivery_and_activity_policy() {
        for method in [LIST_PREVIEWS, LIST_PUBLICATIONS] {
            let row = spec(method);
            assert_eq!(row.route, Route::Device);
            assert!(row.retryable_read());
            assert!(!row.activity);
        }
        let publish = spec(PUBLISH_OUTPUT);
        assert_eq!(publish.route, Route::Device);
        assert_eq!(publish.admission, Admission::Filesystem);
        assert_eq!(publish.forward_deadline(), Some(Duration::from_secs(900)));
        for method in [
            PUBLISH_OUTPUT,
            CONFIGURE_PREVIEW,
            UNPUBLISH_OUTPUT,
            SET_OUTPUT_VISIBILITY,
        ] {
            assert_eq!(spec(method).route, Route::Device);
            assert!(spec(method).activity);
            assert!(!spec(method).retryable_read());
            assert!(!spec(method).guest_blocked);
        }
        for method in [
            CLOUD_LIST_PREVIEWS,
            CLOUD_LIST_PUBLICATIONS,
            CLOUD_LIST_PUBLICATION_VERSIONS,
        ] {
            let row = spec(method);
            assert_eq!(row.route, Route::Cloud);
            assert!(row.hosted && row.retryable_read());
            assert!(!row.activity);
        }
        for method in [
            CLOUD_SET_PREVIEW_ACCESS,
            CLOUD_CONFIGURE_PREVIEW,
            CLOUD_STOP_PREVIEW,
            CLOUD_WAKE_PREVIEW,
            CLOUD_SET_PUBLICATION_VISIBILITY,
            CLOUD_UNPUBLISH_OUTPUT,
            CLOUD_ACTIVATE_PUBLICATION_VERSION,
        ] {
            let row = spec(method);
            assert_eq!(row.route, Route::Cloud);
            assert!(row.hosted);
            assert!(!row.retryable_read());
        }
    }
    use super::*;
    use serde_json::json;

    #[test]
    fn every_name_is_described_once() {
        let mut seen = std::collections::HashSet::new();
        for method in METHODS {
            assert!(
                seen.insert(method.name),
                "{} is described twice",
                method.name
            );
            assert!(!method.name.is_empty());
            if let Some(legacy) = method.legacy {
                assert!(seen.insert(legacy), "{legacy} names two methods");
            }
        }
    }

    /// A method without a row silently gets the default one (unary, on the
    /// connected engine, no read). Every method-like constant in the protocol
    /// is described, so a new one states what it is.
    #[test]
    fn every_method_constant_has_a_row() {
        // Values spelled like methods that are not.
        const OTHER: [&str; 4] = [
            crate::cloud_assets::DISCARD,
            crate::workflow::WORKFLOW_TOOL,
            crate::cloud_handoff::CLOUD_NAME,
            // Answered by the computer's relay itself, never an engine method.
            crate::intern_relay::PAGE_METHOD,
        ];
        fn sources(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    sources(&path, out);
                } else if path.extension().is_some_and(|ext| ext == "rs") {
                    out.push(path);
                }
            }
        }
        let mut files = Vec::new();
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        sources(&root, &mut files);
        let mut found = 0;
        for file in files {
            let source = std::fs::read_to_string(&file).unwrap();
            for (_, rest) in source
                .split("pub const ")
                .skip(1)
                .filter_map(|item| item.split_once(": &str ="))
                .filter(|(name, _)| !name.contains(char::is_whitespace))
            {
                let Some((value, _)) = rest
                    .trim_start()
                    .strip_prefix('"')
                    .and_then(|rest| rest.split_once('"'))
                else {
                    continue;
                };
                let method = value.starts_with(|c: char| c.is_ascii_uppercase())
                    && value.contains(|c: char| c.is_ascii_lowercase())
                    && value.chars().all(|c| c.is_ascii_alphanumeric());
                if !method || OTHER.contains(&value) {
                    continue;
                }
                found += 1;
                assert!(
                    INDEX.contains_key(value) || LEGACY.contains_key(value),
                    "{value} ({}) has no row in methods/spec.rs",
                    file.display()
                );
            }
        }
        assert!(found > 300, "only {found} method constants were found");
    }

    #[test]
    fn every_legacy_name_resolves_to_its_current_method() {
        let renamed: Vec<_> = METHODS.iter().filter(|m| m.legacy.is_some()).collect();
        assert!(!renamed.is_empty());
        for method in renamed {
            let legacy = method.legacy.unwrap();
            assert_eq!(current_name(legacy), Some(method.name));
        }
        assert_eq!(current_name(control::INTERN_COMMAND), None);
        // Hosted web tabs and engines from before the rename still send these.
        for (zot, current) in [
            ("ZotCommand", control::INTERN_COMMAND),
            ("WatchZots", control::WATCH_INTERNS),
            ("ZotEvents", control::INTERN_EVENTS),
            ("BindZotWorker", control::BIND_INTERN_WORKER),
        ] {
            assert_eq!(current_name(zot), Some(current));
        }
        for (old, current) in [
            ("CloudZappers", CLOUD_INTERNS),
            ("CloudZapperComputers", CLOUD_INTERN_COMPUTERS),
            ("CloudZapperComputerDelete", CLOUD_INTERN_COMPUTER_DELETE),
            ("DiscordZapper", DISCORD_INTERN),
            ("DiscordZapperChange", DISCORD_INTERN_CHANGE),
            ("SetZapperReaction", SET_INTERN_REACTION),
            ("ZapperUsageSummary", INTERN_USAGE_SUMMARY),
        ] {
            assert_eq!(current_name(old), Some(current));
        }
    }

    #[test]
    fn every_forwarded_unary_call_has_a_bounded_deadline_and_streams_have_none() {
        for method in METHODS {
            match method.forward_deadline() {
                Some(deadline) => assert!(
                    deadline >= STANDARD_DEADLINE && deadline <= Duration::from_secs(20 * 60),
                    "{}",
                    method.name
                ),
                None => assert!(method.reply.is_stream(), "{}", method.name),
            }
            // A longer deadline on a method nobody forwards means its route
            // was forgotten.
            if method.deadline != STANDARD_DEADLINE {
                assert!(
                    method.route.forwardable() && !method.reply.is_stream(),
                    "{}",
                    method.name
                );
            }
        }
    }

    #[test]
    fn every_cloud_command_is_blocked_in_the_guest() {
        let commands: Vec<_> = METHODS
            .iter()
            .filter(|m| m.cloud == CloudServer::Command)
            .collect();
        assert!(commands.iter().any(|m| m.name == QUEUE_COMMAND));
        for method in commands {
            assert!(method.guest_blocked, "{}", method.name);
            // The local host serves the same verb for a local chat.
            assert!(method.route.forwardable(), "{}", method.name);
        }
    }

    #[test]
    fn unknown_methods_stay_local_and_wait_for_admission() {
        let unknown = request("FutureMethod", &json!({"targetDeviceId":"other"}));
        assert_eq!(unknown.route, Route::Engine);
        assert!(!unknown.retryable_read());
        assert!(!unknown.guest_blocked);
    }

    #[test]
    fn only_explicit_passive_cloud_attachment_is_a_retryable_read() {
        assert!(request(CLOUD_ENVIRONMENT, &json!({"interactiveResume":false})).retryable_read());
        for params in [
            Value::Null,
            json!({}),
            json!({"interactiveResume":true}),
            json!({"interactiveResume":null}),
            json!({"interactiveResume":"false"}),
            json!({"interactiveResume":0}),
        ] {
            assert!(!request(CLOUD_ENVIRONMENT, &params).retryable_read());
        }
    }

    #[test]
    fn privileged_actions_keep_uncertain_delivery() {
        for method in [
            CREATE_PAIRING,
            REVOKE_PAIRING,
            START_DIRECT_ACCESS,
            START_RELAY_ACCESS,
            RESUME_RELAY_ACCESS,
            SET_RELAY_AUTO_START,
            SET_RELAY_APPS,
            START_BROWSER_ACCESS,
            SELECT_PLUGIN_WORKSPACE,
            GIT_WORKSPACE_ACTION,
            WRITE_GIT_TEXT,
            QUEUE_COMMAND,
            WRITE_WORKSPACE_FILE,
            SWITCH_REF,
            MODEL_CONNECT,
            CLOUD_ARCHIVE,
            CLOUD_PAUSE,
            CLOUD_ALLOCATION_RETRY,
            CLOUD_LOCAL_TERMINAL,
            CLOUD_SYNC_CONFIGURE,
            CLOUD_CHECKOUT_SYNC_DELETE_FOLDER,
            CLOUD_DELETE,
            CLOUD_CREATE,
            CLOUD_PREPAID_CHECKOUT,
            CLOUD_BILLING_CAP,
            CLOUD_RPC,
        ] {
            assert!(!request(method, &json!({})).retryable_read(), "{method}");
        }
        for (method, read, write) in [
            (PLUGINS, "list", "call"),
            (PROJECT_SKILL_CATALOG, "list", "install"),
            (CLOUD_RUNTIME_REPAIR, "status", "repair"),
            (CLOUD_COMPUTER_RECREATION, "status", "recreate"),
        ] {
            assert!(request(method, &json!({"action":read})).retryable_read());
            assert!(!request(method, &json!({"action":write})).retryable_read());
            assert!(!request(method, &Value::Null).retryable_read());
        }
    }

    #[test]
    fn the_guest_allows_only_presentation_mutations() {
        for op in ["renameChat", "markChatSeen", "changeSidebarPin"] {
            assert!(!request(MUTATE, &json!({"op":op})).guest_blocked, "{op}");
        }
        // The next message's choices, set conditionally by a viewer.
        assert!(
            !request(MUTATE, &json!({"op":"setChatConfig","expectedConfig":null})).guest_blocked
        );
        for op in [
            "createChat",
            "setChatConfig",
            "setChatArchived",
            "deleteChat",
            "unknownFutureAction",
        ] {
            assert!(request(MUTATE, &json!({"op":op})).guest_blocked, "{op}");
        }
        assert!(request(MUTATE, &Value::Null).guest_blocked);
    }

    /// A person who only has a browser names a workspace, invites people and
    /// connects Slack through the hosted controller.
    #[test]
    fn the_browser_can_set_up_and_manage_a_workspace() {
        for method in [
            CLOUD_WORKSPACE_LIST,
            CLOUD_WORKSPACE_CREATE,
            CLOUD_WORKSPACE_INVITE,
            CLOUD_WORKSPACE_NAME_UPDATE,
            CLOUD_WORKSPACE_DEFAULTS_UPDATE,
            CLOUD_WORKSPACE_DELETION_REQUEST,
            CLOUD_WORKSPACE_RENAME,
            CLOUD_MODEL_POLICY_UPDATE,
            CLOUD_MODEL_PREFERENCES_UPDATE,
            CLOUD_WORKSPACE_AUTOMATION_SAVE,
            SLACK_CONNECTIONS,
            SLACK_CONNECT,
            SLACK_CONFIRM,
            SLACK_DISCONNECT,
            SLACK_UPDATE,
            CLOUD_COMPUTER_CONTROL,
            CLOUD_IMAGE,
            CLOUD_IMAGE_BUILD,
            CLOUD_IMAGE_DELETE,
        ] {
            assert!(spec(method).hosted, "{method}");
        }
        // These act on a folder or terminal of the computer running the engine.
        for method in [
            CLOUD_CLEANUP_MIRROR,
            CLOUD_LOCAL_TERMINAL,
            CLOUD_SYNC_CONFIGURE,
            CLOUD_CHECKOUT_SYNC_CONFIGURE,
        ] {
            assert!(!spec(method).hosted, "{method}");
        }
    }

    #[test]
    fn the_account_and_billing_stay_outside_the_beta() {
        for method in [
            CLOUD_CREATE,
            CLOUD_WORKSPACES,
            CLOUD_CONTEXT,
            CLOUD_RPC,
            CLOUD_SYNC_STATUS,
            CLOUD_CHECKOUT_SYNC_STATUS,
            CLOUD_HISTORY,
            CLOUD_COMPUTER_CONTROL,
        ] {
            assert!(spec(method).beta, "{method}");
        }
        for method in [
            CLOUD_ACCOUNT_STATUS,
            CLOUD_ACCOUNT_SIGN_IN,
            CLOUD_BILLING_SUMMARY,
            CLOUD_BILLING_CAP,
            CLOUD_PREPAID_BALANCE,
            ENGINE_INFO,
            SLACK_CONNECTIONS,
        ] {
            assert!(!spec(method).beta, "{method}");
        }
    }
}
