//! EngineRpc — the engine-side `RpcService`: sessions + docs + the workspace-doc
//! entity surface.
//!
//! Methods (feature-inventory §2):
//! - `ListHarnesses` → `[HarnessDescriptor]`
//! - `ListModels {harness}` → `[Model]`
//! - `QueueCommand {chatId, command}` → `{commandId}` (durable doc command)
//! - `WatchDocMessages {chatId}` → stream of joined `SessionMessageEntry[]`,
//!   re-emitted on every doc change
//! - `WatchChats` / `WatchDevices` → streams of the workspace doc's entity rows
//! - `WatchSessions` → stream of `Session[]`: this engine's live statuses merged with
//!   remote devices' workspace session rows
//! - `Mutate {op, …}` → `{ok}` — workspace entity mutations (createChat, renameChat,
//!   setChatArchived, deleteChat, renameDevice, markChatSeen)
//! - `EngineInfo` → `{deviceId, workspaceScope}` — this runtime's fixed identity
//!   and data boundary (never forwarded)
//! - `LocalDevice` → `{deviceId}` — legacy engine identity (never forwarded)
//! - AuthRpc: the account's cloud API, `AuthStatus` (stream), `SignOut`, and
//!   `SelectOrg {organizationId}` (`personal` or an organization id). Sign-in
//!   itself is `CloudAccountSignIn` (see `crate::account`).
//! - Repos (§3.5): `ListRepos`, `AddRepo {path}`, `CloneRepo {url}`,
//!   `CreateRepo {name}`, `ListBranches {repoPath}` (default branch first),
//!   `ListFolders {path?}`, `CreateWorktree {repoPath, branch}`, `DeleteWorktree
//!   {repoPath, worktreePath}`; `WatchCheckoutDiffs` → stream of `CheckoutDiff[]`
//! - Workspace files: lazy directory listing, recursive path search, bounded text
//!   reads, hash-guarded writes, and a checkout-scoped filesystem change stream.
//! - Terminals (§3.4): `OpenTerminal {chatId, cols, rows, cwd?}` → `TerminalSession`,
//!   `SubscribeTerminal {terminalId, afterSeq?}` → stream of `TerminalEvent`
//!   (replay then live tail), `WriteTerminal {terminalId, data}`, `ResizeTerminal`,
//!   `CloseTerminal`. M5 is single-user local: per-user owner checks land with
//!   real multi-account auth in M6.
//! - Agent accounts (§3.7): `ListAgentAccounts {forceUsage?, manual?}` →
//!   `AgentAccountsSnapshot`, `ActivateAgentAccount`/`ForgetAgentAccount`
//!   `{harness, accountId}` → snapshot, `StartAgentLogin {harness}` →
//!   `{loginId, url, mode}`, `CompleteAgentLogin {loginId, code}` → snapshot,
//!   `PollAgentLogin {loginId}`, `CancelAgentLogin {loginId}`.
//! - Uploads (§3.7): `UploadChunk {uploadId, data, seq?}`,
//!   `UploadCommit {uploadId, fileName}` → `{path}`,
//!   `ReadAttachmentChunk {path, offset}` → `{name, mimeType, data, nextOffset,
//!   done}` (path-jailed to the uploads dir + workspace-known chat cwds).
//!
//! ## Device-addressed routing (`targetDeviceId`, feature-inventory §2.1)
//!
//! ControlRpc methods are relay-forwardable: params may carry `targetDeviceId`. When it
//! names another device, the call is forwarded verbatim over that device's relay DO via
//! the [`LinkCache`] — the remote engine sees its own id and handles locally, so the
//! forward can never loop. Streaming methods are proxied by re-subscribing remotely and
//! piping items. To make another method device-addressable, nothing per-method is needed
//! beyond giving it a device route in [`methods::spec`]; handlers stay
//! transport-agnostic. This includes the workspace file surface,
//! whose checkout always lives on the routed target device.

mod archive_review;
#[cfg(test)]
mod attention_tests;
mod automations;
#[cfg(unix)]
mod cloud_move;
mod code_reviews;
mod creation_sources;
mod desktop_import;
mod dictation;
mod external_chats;
mod force_delete;
mod git_workspace;
pub mod handoff;
mod interns;
mod list_watch;
pub(crate) mod mcp_access;
mod mcp_apps;
mod message_search;
mod phone_widgets;
pub(crate) mod port_tunnels;
mod rewind;
mod running;
mod simulators;
mod storage;
mod t3_import;
mod telemetry;
#[cfg(unix)]
pub mod to_cloud;
mod transcript_window;
mod usage;
mod visuals;
mod voice_chat;
mod voice_remote;
mod workspace_authority;
mod wrapped;
use async_trait::async_trait;
use base64::Engine as _;
use futures::StreamExt;
use futures::stream::BoxStream;
use serde::Deserialize;
use std::collections::HashSet;
use std::time::Duration;
use tokio::sync::watch;

use zuse_doc::{MessagePart, SessionCommandPayload};
use zuse_protocol::chat_queue;
use zuse_protocol::{
    AgentEvent, ChatConfig, CreateWorktreeOutcome, EngineInfo, HarnessId, HarnessUpdatePolicy,
    ProjectActionDraft, Space, ToolCall, WorkspaceScope,
};
use zuse_rpc::{
    LinkCache, RpcError, RpcReply, RpcService, capability_errors, methods, parse_params,
};

use crate::agent_accounts::AgentAccounts;
use crate::auth::Auth;
use crate::change_requests::CheckoutChangeRequests;
use crate::diff_sync::CheckoutDiffSync;
use crate::doc_host::DocHost;
use crate::project_actions::ProjectActionsStore;
use crate::registry::HarnessRegistry;
use crate::repos::{Repos, session_home_dir};
use crate::sessions::SessionsEngine;
use crate::source_control::{ChangeRequestError, GitHubCli};
use crate::terminals::Terminals;
use crate::uploads::Uploads;
use crate::workspace_host::WorkspaceHost;

const FILE_SEARCH_RPC_TIMEOUT: Duration = Duration::from_secs(6);
const FILE_SEARCH_FEATURED_PATHS: usize = 32;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ChatParams {
    chat_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ListModelsParams {
    harness: HarnessId,
    #[serde(default)]
    force: bool,
    /// Also return the models turned off in Settings, marked `hidden`. A
    /// chat already on one still needs its reasoning levels and options.
    #[serde(default)]
    include_hidden: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SetHarnessEnabledParams {
    harness: HarnessId,
    enabled: bool,
}

async fn update_harness_enabled(
    registry: &HarnessRegistry,
    harness: HarnessId,
    enabled: bool,
) -> Result<(), RpcError> {
    registry
        .set_enabled(harness, enabled)
        .map_err(RpcError::Failed)
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct HarnessUpdateParams {
    #[serde(default)]
    harness: Option<HarnessId>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DismissHarnessUpdateParams {
    harness: HarnessId,
    #[serde(default)]
    version: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SetHarnessUpdatePolicyParams {
    harness: HarnessId,
    policy: HarnessUpdatePolicy,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RelayCommandParams {
    chat_id: String,
    /// The full command entry, client-minted id included — the exactly-once
    /// key the host claims in its processed ledger before executing.
    entry: zuse_doc::SessionCommandEntry,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TakeProjectActionSetupParams {
    chat_id: String,
    command_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RepoPathParams {
    /// `repoPath` per §3.5 (the §2.1 shorthand `repo` is accepted as an alias).
    #[serde(alias = "repo")]
    repo_path: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CheckoutChangeRequestParams {
    cwd: String,
    #[serde(default)]
    branch: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SwitchRefParams {
    /// The checkout to switch — a session's cwd (main folder or worktree).
    repo_path: String,
    ref_name: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CreateWorktreeParams {
    #[serde(alias = "repo")]
    repo_path: String,
    branch: String,
    #[serde(default)]
    space_id: Option<String>,
    #[serde(default)]
    source: Option<zuse_protocol::creation_source::CheckoutSource>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DeleteWorktreeParams {
    #[serde(alias = "repo")]
    repo_path: String,
    #[serde(alias = "path")]
    worktree_path: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DiscardWorkingTreeParams {
    chat_id: String,
    checkout_id: String,
    expected_checksum: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ListProjectActionsParams {
    space_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct UpsertProjectActionParams {
    space_id: String,
    #[serde(default)]
    action_id: Option<String>,
    action: ProjectActionDraft,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DeleteProjectActionParams {
    space_id: String,
    action_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RunProjectActionParams {
    space_id: String,
    chat_id: String,
    action_id: String,
    cols: u16,
    rows: u16,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ListFoldersParams {
    #[serde(default)]
    path: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct InspectFolderParams {
    path: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CreateFolderParams {
    parent: String,
    name: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct FileSearchParams {
    query: String,
    #[serde(default)]
    chat_id: Option<String>,
    #[serde(default)]
    space_id: Option<String>,
    /// Existing linked worktree selected for a new chat. The engine accepts it
    /// only after verifying it against the space repository's worktree list.
    #[serde(default)]
    path: Option<String>,
}

fn tool_file_path(call: &ToolCall) -> Option<&str> {
    match call {
        ToolCall::ReadFile { path }
        | ToolCall::WriteFile { path, .. }
        | ToolCall::EditFile { path, .. } => Some(path),
        ToolCall::ApplyPatch { path } | ToolCall::Search { path, .. } => path.as_deref(),
        ToolCall::Exec { .. }
        | ToolCall::Glob { .. }
        | ToolCall::WebFetch { .. }
        | ToolCall::WebSearch { .. }
        | ToolCall::Todo { .. }
        | ToolCall::Mcp { .. }
        | ToolCall::Unknown { .. } => None,
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct OpenTerminalParams {
    chat_id: String,
    cols: u16,
    rows: u16,
    /// Explicit working directory (new-chat canvas: the selected project
    /// folder, or `~`). When omitted, the chat row's cwd is used, then the
    /// space named by a `space-canvas:{spaceId}` chat id.
    #[serde(default)]
    cwd: Option<String>,
}

/// Matches the UI canvas panel key (`AppState::panel_session_key`).
const CANVAS_TERMINAL_PREFIX: &str = "space-canvas:";

/// A cwd the user (or a project-less chat) meant as "host home", not a folder.
fn meaningful_cwd(cwd: Option<String>) -> Option<String> {
    cwd.filter(|cwd| {
        let trimmed = cwd.trim();
        !trimmed.is_empty() && trimmed != "~"
    })
}

/// Space id encoded in a new-chat canvas terminal key, if any.
fn canvas_space_id(chat_id: &str) -> Option<&str> {
    chat_id
        .strip_prefix(CANVAS_TERMINAL_PREFIX)
        .filter(|id| !id.is_empty())
}

/// Resolve the PTY cwd: a real explicit path wins, then the chat row, then
/// the project folder named by `space-canvas:{spaceId}`, then `~`.
/// The portable `~` marker is a fallback, not an override — otherwise a
/// canvas OpenTerminal that still says `~` (spaces watch not landed in the
/// UI) would ignore the selected project encoded in `chatId`.
fn resolve_open_terminal_cwd(
    explicit: Option<String>,
    chat_cwd: Option<String>,
    space_cwd: Option<String>,
    scratch_root: &std::path::Path,
) -> Result<String, String> {
    let raw = meaningful_cwd(explicit)
        .or_else(|| meaningful_cwd(chat_cwd))
        .or_else(|| meaningful_cwd(space_cwd))
        .unwrap_or_else(|| "~".to_string());
    crate::repos::resolve_chat_cwd(&raw, scratch_root)
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TerminalIdParams {
    terminal_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SubscribeTerminalParams {
    terminal_id: String,
    #[serde(default)]
    after_seq: Option<u64>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct WriteTerminalParams {
    terminal_id: String,
    /// Base64 input bytes (plain UTF-8 accepted leniently).
    data: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ResizeTerminalParams {
    terminal_id: String,
    cols: u16,
    rows: u16,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ListAgentAccountsParams {
    #[serde(default)]
    force_usage: Option<bool>,
    #[serde(default)]
    manual: Option<bool>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AgentAccountParams {
    harness: HarnessId,
    account_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StartAgentLoginParams {
    harness: HarnessId,
    #[serde(default)]
    paste_code: bool,
    /// Stamped by the requesting engine when it forwards the start: the
    /// device whose browser finishes the sign-in. The login's callback port
    /// is served over P2P to that device alone.
    #[serde(default)]
    requester_device_id: Option<String>,
    /// For agents that keep a login per model provider (OpenCode, Pi,
    /// Hermes): which provider to sign in to; `None` = the agent's default.
    #[serde(default)]
    provider: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LoginIdParams {
    login_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CompleteAgentLoginParams {
    login_id: String,
    code: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct UploadChunkParams {
    upload_id: String,
    /// Base64 payload chunk.
    data: String,
    #[serde(default)]
    seq: Option<u64>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct UploadCommitParams {
    upload_id: String,
    file_name: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReadAttachmentChunkParams {
    path: String,
    #[serde(default)]
    offset: u64,
}

const _: () = assert!(zuse_protocol::VISUAL_MAX_BYTES == zuse_visual::MAX_SCRIPT_BYTES);
const _: () = assert!(zuse_protocol::VISUAL_MAX_ASSETS == zuse_visual::assets::MAX_ASSETS);
const _: () =
    assert!(zuse_protocol::VISUAL_MAX_ASSET_BYTES == zuse_visual::assets::MAX_ASSET_BYTES);
const _: () = assert!(
    zuse_protocol::VISUAL_MAX_TOTAL_ASSET_BYTES == zuse_visual::assets::MAX_TOTAL_ASSET_BYTES
);

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PublishVisualParams {
    chat_id: String,
    title: String,
    script: String,
    /// Files the script uses, base64 by name.
    #[serde(default)]
    assets: std::collections::BTreeMap<String, String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PublishUiBlockParams {
    chat_id: String,
    spec: String,
}

fn no_turn_for_ui_block() -> RpcError {
    RpcError::Failed(
        "This chat has no running turn on this device; show_ui only works from inside a turn."
            .into(),
    )
}

fn no_turn_for_visual() -> RpcError {
    RpcError::Failed(
        "This chat has no running turn on this device; show_visual only works from inside a turn."
            .into(),
    )
}

/// Decode and bound a visual's assets.
fn decode_visual_assets(
    assets: &std::collections::BTreeMap<String, String>,
) -> Result<Vec<(String, Vec<u8>)>, RpcError> {
    use base64::Engine as _;
    use zuse_visual::assets::{MAX_ASSET_BYTES, MAX_ASSETS, MAX_TOTAL_ASSET_BYTES, valid_name};
    if assets.len() > MAX_ASSETS {
        return Err(RpcError::BadParams(format!(
            "a visual takes at most {MAX_ASSETS} assets"
        )));
    }
    let mut total = 0;
    let mut out = Vec::with_capacity(assets.len());
    let mut seen = std::collections::HashSet::new();
    for (name, data) in assets {
        if !valid_name(name) {
            return Err(RpcError::BadParams(format!(
                "asset name '{name}' must be a plain file name"
            )));
        }
        // Stored as files, and file systems often ignore case.
        if !seen.insert(name.to_ascii_lowercase()) {
            return Err(RpcError::BadParams(format!(
                "asset names must differ by more than case ('{name}')"
            )));
        }
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(data)
            .map_err(|e| RpcError::BadParams(format!("asset '{name}' is not base64: {e}")))?;
        total += bytes.len();
        if bytes.len() > MAX_ASSET_BYTES || total > MAX_TOTAL_ASSET_BYTES {
            return Err(RpcError::BadParams(format!(
                "asset '{name}' is too large ({} MB each, {} MB together)",
                MAX_ASSET_BYTES / (1024 * 1024),
                MAX_TOTAL_ASSET_BYTES / (1024 * 1024)
            )));
        }
        out.push((name.clone(), bytes));
    }
    Ok(out)
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct FetchToolBlobParams {
    /// Doc-resident sidecar ref (`{chatId}/{partId}` or `…​.diff`).
    blob_ref: String,
    #[serde(default)]
    offset: Option<usize>,
    #[serde(default)]
    limit: Option<usize>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReadMessagePartParams {
    chat_id: String,
    entry_id: String,
    part_id: String,
}

/// The message a Stop names, and its conversation. `None` for one that names
/// none (its command's own id) and for every other command.
fn stopped_message(
    method: &str,
    params: &serde_json::Value,
) -> Option<(methods::outbox::Conversation, String)> {
    use zuse_protocol::cloud_task_commands::{Action, Request};
    if method != methods::CLOUD_TASK_COMMAND {
        return None;
    }
    let request: Request = serde_json::from_value(params["request"].clone()).ok()?;
    let Action::Submit {
        message_id,
        payload: SessionCommandPayload::Interrupt {},
        ..
    } = request.action
    else {
        return None;
    };
    let text = |key: &str| params[key].as_str().map(str::to_owned);
    let conversation = methods::outbox::Conversation {
        account_id: text("expectedAccountId")?,
        organization_id: text("expectedOrganizationId"),
        workspace_id: text("workspaceId")?,
        session_id: request.session_id,
    };
    (message_id != request.command_id).then_some((conversation, message_id))
}

/// Snapshot required for an owner-scoped conditional configuration update.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ExpectedChatConfig {
    device_id: String,
    config: Option<ChatConfig>,
}

/// The cloud workspace a task command speaks to on a person's behalf: a
/// submitted run/steer/command or a queued message. Edits, deletes and
/// session bookkeeping never reopen attention.
fn cloud_human_message_workspace(method: &str, params: &serde_json::Value) -> Option<String> {
    use zuse_protocol::cloud_task_commands::{Action, Request};
    if method != methods::CLOUD_TASK_COMMAND {
        return None;
    }
    let request: Request = serde_json::from_value(params["request"].clone()).ok()?;
    let human = match request.action {
        Action::Submit { payload, .. } => matches!(
            payload,
            SessionCommandPayload::Run { .. }
                | SessionCommandPayload::Steer { .. }
                | SessionCommandPayload::ChatCommand { .. }
        ),
        Action::Queue { .. } => true,
        _ => false,
    };
    let workspace = params["workspaceId"].as_str()?;
    (human
        && zuse_protocol::AttentionTarget::CloudWorkspace {
            workspace_id: workspace.into(),
        }
        .validate()
        .is_ok())
    .then(|| workspace.to_owned())
}

/// Whether a cloud catalog reply for `account`/`organization` lists the
/// workspace. A reply for any other scope is no evidence.
fn catalog_lists(
    value: &serde_json::Value,
    account: &str,
    organization: Option<&str>,
    workspace_id: &str,
) -> bool {
    value["accountId"].as_str() == Some(account)
        && value["organizationId"].as_str() == organization
        && value["workspaces"].as_array().is_some_and(|rows| {
            rows.iter()
                .any(|row| row["workspaceId"].as_str() == Some(workspace_id))
        })
}

/// Scoped ownership evidence for a cloud workspace attention target: the saved
/// catalog first (offline-capable, provisional rows count), then a fresh
/// catalog read. A cache miss is inconclusive, never a rejection; an
/// unreachable catalog is an actionable "unavailable", never a silent accept.
async fn confirm_cloud_catalog<F, Fut>(
    workspace_id: &str,
    account: Option<&str>,
    organization: Option<&str>,
    read: F,
) -> Result<(), RpcError>
where
    F: Fn(bool) -> Fut,
    Fut: std::future::Future<Output = Result<serde_json::Value, RpcError>>,
{
    let Some(account) = account else {
        return Err(RpcError::BadParams(
            "Sign in to snooze or settle cloud workspaces.".into(),
        ));
    };
    if read(true)
        .await
        .is_ok_and(|saved| catalog_lists(&saved, account, organization, workspace_id))
    {
        return Ok(());
    }
    match read(false).await {
        Ok(fresh) if catalog_lists(&fresh, account, organization, workspace_id) => Ok(()),
        Ok(_) => Err(RpcError::BadParams(
            "This cloud workspace is not in your current account.".into(),
        )),
        Err(error) => Err(RpcError::Failed(format!(
            "Couldn't confirm this cloud workspace right now, so nothing was changed. Reconnect and try again. ({error})"
        ))),
    }
}

/// Stable error code for a rejected attention precondition.
pub const ATTENTION_CONFLICT: &str = "attention.conflict";

/// The Mutate surface (feature-inventory §2 DataRpc), tagged by `op`.
#[derive(Debug, Deserialize)]
#[serde(tag = "op", rename_all = "camelCase")]
enum MutateParams {
    #[serde(rename_all = "camelCase")]
    CreateChat {
        chat_id: String,
        /// The project the chat is created in — fixes host device + base cwd.
        /// `None` mints a project-less chat: `deviceId` picks the host and the
        /// cwd defaults to `~` (expanded on the host at run time).
        #[serde(default)]
        space_id: Option<String>,
        /// Host device for a project-less chat; ignored when `spaceId` is set.
        #[serde(default)]
        device_id: Option<String>,
        #[serde(default)]
        config: Option<ChatConfig>,
        /// The picked ref, named on the row from the first frame (the footer
        /// read "Select ref" until the diff reconciler stamped it).
        #[serde(default)]
        branch: Option<String>,
        /// Cwd override (isolated-worktree path); default = the space's folder.
        #[serde(default)]
        cwd: Option<String>,
        /// The chat whose agent is creating this one (Zuse MCP); recorded
        /// on the row as `parentChatId` for orchestration trees.
        #[serde(default)]
        parent_chat_id: Option<String>,
    },
    /// Create a space (device + folder pair). Idempotent by id; a live
    /// duplicate `(deviceId, path)` no-ops. `gitDetected` is seeded from the
    /// picker's FolderEntry — the owning device's SpacesSync re-verifies.
    #[serde(rename_all = "camelCase")]
    CreateSpace {
        space_id: String,
        device_id: String,
        path: String,
        #[serde(default)]
        name: Option<String>,
        #[serde(default)]
        git_detected: bool,
    },
    /// LWW display-name set; `name: None` clears back to basename(path).
    #[serde(rename_all = "camelCase")]
    RenameSpace {
        space_id: String,
        #[serde(default)]
        name: Option<String>,
    },
    /// Hard delete: cascades to every chat (and session row) in the space.
    /// Live runs hosted here are interrupted best-effort.
    #[serde(rename_all = "camelCase")]
    DeleteSpace { space_id: String },
    #[serde(rename_all = "camelCase")]
    RenameChat { chat_id: String, title: String },
    /// Set the chat's checkout branch label — the sidebar's
    /// "project · branch" sub-line.
    #[serde(rename_all = "camelCase")]
    SetChatBranch { chat_id: String, branch: String },
    /// Retarget a chat onto another folder — mid-session switch to an
    /// EXISTING worktree (the picked ref's checkout). Next run starts a
    /// fresh harness conversation there (resume is cwd-scoped).
    #[serde(rename_all = "camelCase")]
    SetChatCwd { chat_id: String, cwd: String },
    /// Backdate a chat's activity timestamps (epoch ms) — the sidebar's
    /// relative-time column. Used by tooling/seeds; the doc fold sets these on
    /// real message traffic.
    #[serde(rename_all = "camelCase")]
    SetChatActivity {
        chat_id: String,
        #[serde(default)]
        last_message_at: Option<i64>,
        #[serde(default)]
        created_at: Option<i64>,
    },
    /// Re-home a chat to another device (tooling/seeds; device migration later).
    #[serde(rename_all = "camelCase")]
    SetChatHost { chat_id: String, device_id: String },
    #[serde(rename_all = "camelCase")]
    SetChatArchived { chat_id: String, archived: bool },
    /// Change one pin without replacing another device's edits.
    #[serde(rename_all = "camelCase")]
    ChangeSidebarPin {
        change: zuse_protocol::SidebarPinChange,
    },
    /// Conditional Snooze/Settle/Reopen of one stable target (personal).
    ChangeAttention {
        change: zuse_protocol::AttentionChange,
    },
    /// Full-config replace on the chat row (zuse `SetChatConfig`): the
    /// composer's mid-session model / reasoning / options changes, LWW-synced
    /// so they survive restarts and reach every device.
    #[serde(rename_all = "camelCase")]
    SetChatConfig {
        chat_id: String,
        config: ChatConfig,
        #[serde(default)]
        expected_config: Option<ExpectedChatConfig>,
    },
    /// Tombstone: removes the chats-map row; the session doc remains.
    #[serde(rename_all = "camelCase")]
    DeleteChat { chat_id: String },
    /// Remove an exclusive managed checkout without creating an archive.
    #[serde(rename_all = "camelCase")]
    ForceDeleteChat { chat_id: String },
    #[serde(rename_all = "camelCase")]
    RenameDevice { device_id: String, name: String },
    /// Synced seen marker (LWW + monotonic guard): clears the "completed"
    /// badge on every device. `at` is epoch ms; default = now.
    #[serde(rename_all = "camelCase")]
    MarkChatSeen {
        chat_id: String,
        #[serde(default)]
        at: Option<i64>,
    },
}

#[derive(Clone)]
pub struct EngineRpc {
    website_connector: std::sync::Arc<dyn crate::website::Connector>,
    analytics: Option<zuse_analytics::Analytics>,
    telemetry: Option<zuse_telemetry::Exporter>,
    archives: crate::archives::Archives,
    keep_awake: Option<crate::keep_awake::KeepAwake>,
    code_reviews: crate::code_reviews::CodeReviews,
    usage: Option<crate::usage::Usage>,
    paired_usage: usage::PairedUsageCache,
    pairings: Option<zuse_remote::authority::Authority>,
    browser_access: Option<crate::browser_access::BrowserAccess>,
    relay_access: Option<crate::relay_access::RelayAccess>,
    direct_access: Option<crate::direct_access::DirectAccess>,
    tailscale_access: Option<crate::tailscale_access::TailscaleAccess>,
    interns: Option<crate::interns::Interns>,
    texts: Option<crate::TextGenerator>,
    chat_search: Option<crate::chat_search::ChatSearch>,
    mcp_access: Option<mcp_access::Access>,
    slack_links: Option<crate::slack_links::SlackLinks>,
    pull_request_links: Option<crate::pull_request_links::PullRequestLinks>,
    phone_progress: Option<crate::phone_progress::PhoneProgress>,
    phone_widgets: Option<crate::phone_widgets::PhoneWidgets>,
    shared_chats: Option<crate::shared_chats::SharedChats>,
    model_connections: Option<crate::model_connections::ModelConnections>,
    model_api_keys: Option<crate::harness_vendors::ApiKeys>,
    custom_endpoints: Option<crate::harness_endpoints::CustomEndpoints>,
    account: Option<crate::account::Account>,
    managed_access: Option<crate::managed_access::AccountClient>,
    managed_host: Option<crate::managed_access::host::Host>,
    plugins: Option<crate::plugins::Plugins>,
    voice: crate::voice::VoiceManager,
    visuals: crate::visuals::Visuals,
    simulators: zuse_simulator::Simulators,
    sessions: SessionsEngine,
    doc_host: DocHost,
    workspace: WorkspaceHost,
    registry: std::sync::Arc<HarnessRegistry>,
    repos: Repos,
    workspace_files: crate::WorkspaceFiles,
    terminals: Terminals,
    project_actions: ProjectActionsStore,
    automations: Option<crate::automations::Automations>,
    project_creation: Option<crate::project_creation::ProjectCreationService>,
    previews: Option<zuse_preview::PreviewService>,
    port_tunnels: zuse_preview::tunnel::Tunnels,
    change_requests: CheckoutChangeRequests,
    github: GitHubCli,
    source_control_refresh: crate::source_control_refresh::RefreshHub,
    pr_watches: Option<crate::pr_watch::PrWatches>,
    pull_request_work: Option<crate::source_control::pull_request_flows::PullRequestWork>,
    pull_request_reviews: Option<crate::source_control::pull_request_review::PullRequestReviews>,
    diff_sync: CheckoutDiffSync,
    uploads: Uploads,
    pasted_keys: Option<std::sync::Arc<crate::pasted_keys::PastedKeys>>,
    agent_accounts: AgentAccounts,
    workspace_account_profile: Option<(String, String)>,
    workspace_membership: Option<String>,
    auth: Option<Auth>,
    submit: Option<crate::submit::Shared>,
    links: Option<std::sync::Arc<LinkCache>>,
    updater: Option<zuse_update::Updater>,
    harness_updates: Option<crate::harness_updates::HarnessUpdateCoordinator>,
    on_device_speech: crate::dictation::OnDevice,
    engine_info: EngineInfo,
    desktop_import_profile: Option<std::path::PathBuf>,
}

impl EngineRpc {
    #[allow(clippy::too_many_arguments)] // engine assembly seam, not a public API
    pub fn new(
        sessions: SessionsEngine,
        doc_host: DocHost,
        workspace: WorkspaceHost,
        registry: std::sync::Arc<HarnessRegistry>,
        repos: Repos,
        workspace_files: crate::WorkspaceFiles,
        terminals: Terminals,
        project_actions: ProjectActionsStore,
        change_requests: CheckoutChangeRequests,
        diff_sync: CheckoutDiffSync,
        uploads: Uploads,
        agent_accounts: AgentAccounts,
        workspace_scope: WorkspaceScope,
    ) -> Self {
        let device_name = gethostname::gethostname()
            .to_string_lossy()
            .split('.')
            .next()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let engine_info = EngineInfo {
            profile_id: None,
            device_id: doc_host.device_id().to_string(),
            device_name,
            workspace_scope,
            cursor_sdk_version: Some(zuse_providers::CursorHarness::sdk_version().into()),
            capabilities: zuse_protocol::capabilities::current(),
        };
        let github = GitHubCli::new().with_store(repos.data_dir());
        let archives = crate::archives::Archives::new(repos.data_dir());
        let code_reviews = crate::code_reviews::CodeReviews::shared(repos.data_dir());
        Self {
            website_connector: std::sync::Arc::new(crate::website::PublicHttps),
            analytics: None,
            telemetry: None,
            archives,
            keep_awake: None,
            code_reviews,
            usage: None,
            paired_usage: Default::default(),
            pairings: None,
            browser_access: None,
            relay_access: None,
            direct_access: None,
            tailscale_access: None,
            interns: None,
            texts: None,
            chat_search: None,
            mcp_access: None,
            slack_links: None,
            pull_request_links: None,
            phone_progress: None,
            phone_widgets: None,
            shared_chats: None,
            model_connections: None,
            model_api_keys: None,
            custom_endpoints: None,
            account: None,
            managed_access: None,
            managed_host: None,
            plugins: None,
            voice: sessions.voice_manager(),
            visuals: crate::visuals::Visuals::default(),
            simulators: zuse_simulator::Simulators::default(),
            sessions,
            doc_host,
            workspace,
            registry,
            repos,
            workspace_files,
            terminals,
            project_actions,
            automations: None,
            project_creation: None,
            previews: None,
            port_tunnels: Default::default(),
            change_requests,
            github,
            source_control_refresh: Default::default(),
            pr_watches: None,
            pull_request_work: None,
            pull_request_reviews: None,
            diff_sync,
            uploads,
            pasted_keys: None,
            agent_accounts,
            workspace_account_profile: None,
            workspace_membership: None,
            auth: None,
            submit: None,
            links: None,
            updater: None,
            harness_updates: None,
            on_device_speech: Default::default(),
            engine_info,
            desktop_import_profile: None,
        }
    }

    pub fn with_automations(mut self, service: crate::automations::Automations) -> Self {
        self.automations = Some(service);
        self
    }

    pub fn with_project_creation(
        mut self,
        service: crate::project_creation::ProjectCreationService,
    ) -> Self {
        self.project_creation = Some(service);
        self
    }

    pub fn with_analytics(mut self, analytics: zuse_analytics::Analytics) -> Self {
        self.analytics = Some(analytics);
        self
    }

    pub fn with_telemetry(mut self, telemetry: zuse_telemetry::Exporter) -> Self {
        self.telemetry = Some(telemetry);
        self
    }

    pub fn with_usage(mut self, usage: crate::usage::Usage) -> Self {
        self.usage = Some(usage);
        self
    }

    pub fn with_desktop_import(mut self, profile: std::path::PathBuf) -> Self {
        self.engine_info.profile_id = Some(crate::profile::desktop_profile_id(&profile));
        self.desktop_import_profile = Some(profile);
        self
    }

    pub(crate) fn with_simulators(mut self, simulators: zuse_simulator::Simulators) -> Self {
        self.simulators = simulators;
        self
    }

    pub(crate) fn with_visuals(mut self, visuals: crate::visuals::Visuals) -> Self {
        self.visuals = visuals;
        self
    }

    pub(crate) fn with_pasted_keys(
        mut self,
        keys: std::sync::Arc<crate::pasted_keys::PastedKeys>,
    ) -> Self {
        self.pasted_keys = Some(keys);
        self
    }

    pub(crate) fn with_archives(mut self, archives: crate::archives::Archives) -> Self {
        self.archives = archives;
        self
    }
    pub(crate) fn with_keep_awake(mut self, keep_awake: crate::keep_awake::KeepAwake) -> Self {
        self.keep_awake = Some(keep_awake);
        self
    }
    pub(crate) fn with_chat_search(mut self, search: crate::chat_search::ChatSearch) -> Self {
        self.chat_search = Some(search);
        self
    }

    pub fn with_interns(mut self, interns: crate::interns::Interns) -> Self {
        self.interns = Some(interns);
        self
    }

    pub(crate) fn with_mcp_access(mut self, access: mcp_access::Access) -> Self {
        self.mcp_access = Some(access);
        self
    }

    pub fn with_model_connections(
        mut self,
        connections: crate::model_connections::ModelConnections,
    ) -> Self {
        self.model_connections = Some(connections);
        self
    }

    pub(crate) fn with_model_api_keys(mut self, keys: crate::harness_vendors::ApiKeys) -> Self {
        self.model_api_keys = Some(keys);
        self
    }
    pub(crate) fn with_custom_endpoints(
        mut self,
        endpoints: crate::harness_endpoints::CustomEndpoints,
    ) -> Self {
        self.custom_endpoints = Some(endpoints);
        self
    }

    pub fn with_texts(mut self, texts: crate::TextGenerator) -> Self {
        self.texts = Some(texts);
        self
    }

    pub fn with_account(
        mut self,
        account: crate::account::Account,
        plugins: crate::plugins::Plugins,
    ) -> Self {
        self.account = Some(account);
        self.plugins = Some(plugins);
        self
    }

    pub fn with_managed_access(mut self, access: crate::managed_access::AccountClient) -> Self {
        self.managed_access = Some(access);
        self
    }

    pub fn with_managed_host(mut self, host: crate::managed_access::host::Host) -> Self {
        self.managed_host = Some(host);
        self
    }

    pub fn with_previews(mut self, previews: zuse_preview::PreviewService) -> Self {
        self.previews = Some(previews);
        self
    }

    /// Attach the auth service (AuthStatus + AuthRpc mutations).
    pub fn with_workspace_account_profile(mut self, profile: Option<(String, String)>) -> Self {
        self.workspace_membership = profile
            .as_ref()
            .and_then(|_| self.account.as_ref())
            .and_then(|account| account.selected_membership());
        self.workspace_account_profile = profile;
        self
    }
    async fn check_workspace_membership(&self) -> Result<(), RpcError> {
        if let Some((_, org)) = &self.workspace_account_profile {
            let account = self
                .account
                .as_ref()
                .ok_or_else(|| RpcError::Failed("Sign in to this workspace again.".into()))?;
            let expected=self.workspace_membership.as_deref().ok_or_else(||RpcError::Failed("Select this workspace again to validate your membership. Retained chats stay quarantined.".into()))?;
            let current=account.current_workspace_membership(org).await.map_err(|_|RpcError::Failed("Workspace membership could not be verified. Reconnect and select the workspace again.".into()))?;
            if current != expected {
                return Err(RpcError::Failed("Workspace membership changed. Select the workspace again; retained chats belong to the previous membership.".into()));
            }
        }
        Ok(())
    }
    fn check_workspace_account_profile(&self) -> Result<(), RpcError> {
        if let Some((user, organization)) = &self.workspace_account_profile {
            if self
                .account
                .as_ref()
                .and_then(|account| account.status().user)
                .as_ref()
                .map(|active| &active.id)
                != Some(user)
                || self
                    .account
                    .as_ref()
                    .and_then(|account| account.selected_workspace())
                    .as_ref()
                    != Some(organization)
            {
                return Err(RpcError::Failed(
                    "The workspace account changed. Reopen the workspace.".into(),
                ));
            }
        }
        Ok(())
    }
    pub fn with_auth(mut self, auth: Auth) -> Self {
        self.auth = Some(auth);
        self
    }
    pub(crate) fn with_submit(mut self, submit: crate::submit::Shared) -> Self {
        self.submit = Some(submit);
        // What an earlier run left is sent from the moment anything is
        // connected to this engine, whichever view is open (or none).
        if crate::cloud::beta_enabled() && tokio::runtime::Handle::try_current().is_ok() {
            let _ = self.outbox();
        }
        self
    }
    fn outbox(&self) -> Result<&crate::submit::Submit, RpcError> {
        let auth = crate::cloud::identity::CloudIdentity::workspace(self.auth()?.clone())
            .with_account(self.account.clone());
        self.submit
            .as_ref()
            .map(|submit| submit.get(auth))
            .ok_or_else(|| RpcError::Failed("Messages can't be sent from here.".into()))
    }
    /// The outbox's calls ([`crate::submit`]).
    async fn submit(&self, method: &str, params: serde_json::Value) -> Result<RpcReply, RpcError> {
        if !crate::cloud::beta_enabled() {
            return Err(RpcError::Failed(crate::cloud::BETA_MESSAGE.into()));
        }
        let target = zuse_protocol::AttentionTarget::CloudWorkspace {
            workspace_id: params["conversation"]["workspaceId"]
                .as_str()
                .ok_or_else(|| RpcError::BadParams("Choose a cloud conversation.".into()))?
                .to_owned(),
        };
        let reply = self.outbox()?.handle(method, params).await?;
        // The person has spoken.
        if method == methods::OUTBOX_SEND && target.validate().is_ok() {
            self.workspace.reopen_attention(&target);
        }
        Ok(reply)
    }

    /// One of the server's message routes, passed through
    /// ([`crate::cloud::messages`]).
    async fn message_route(
        &self,
        method: &str,
        params: serde_json::Value,
    ) -> Result<RpcReply, RpcError> {
        if !crate::cloud::beta_enabled() {
            return Err(RpcError::Failed(crate::cloud::BETA_MESSAGE.into()));
        }
        let auth = crate::cloud::identity::CloudIdentity::workspace(self.auth()?.clone())
            .with_account(self.account.clone());
        let api = crate::cloud::CloudApi::shared().map_err(|error| {
            tracing::warn!(%error, "messages can't reach the cloud");
            RpcError::Capability(methods::MESSAGE_NO_ANSWER.into())
        })?;
        let target = zuse_protocol::AttentionTarget::CloudWorkspace {
            workspace_id: params["workspaceId"]
                .as_str()
                .unwrap_or_default()
                .to_owned(),
        };
        // Cancelling a message this device still holds is the outbox's.
        // `discard`: the person removed it, so it returns to no draft.
        if method == methods::ACT_ON_MESSAGE
            && params["act"]["verb"] == "cancel"
            && let (Ok(to), Some(id)) = (
                crate::cloud::messages::conversation(&params),
                params["messageId"].as_str(),
            )
            && self.outbox()?.cancel(&to, id, params["discard"] == true)
        {
            return RpcReply::value(&serde_json::json!({ "outbox": true }));
        }
        let reply = crate::cloud::messages::handle(&api, &auth, method, params).await?;
        // The person has spoken, and the server has the message.
        let taken = matches!(&reply, RpcReply::Value(reply) if reply["receipt"].is_object());
        if method == methods::SUBMIT_MESSAGE && taken && target.validate().is_ok() {
            self.workspace.reopen_attention(&target);
        }
        Ok(reply)
    }

    pub fn with_direct_access(mut self, access: crate::direct_access::DirectAccess) -> Self {
        self.direct_access = Some(access);
        self
    }
    pub fn with_tailscale_access(
        mut self,
        access: crate::tailscale_access::TailscaleAccess,
    ) -> Self {
        self.tailscale_access = Some(access);
        self
    }

    pub fn with_relay_access(mut self, access: crate::relay_access::RelayAccess) -> Self {
        self.relay_access = Some(access);
        self
    }
    pub fn with_browser_access(mut self, access: crate::browser_access::BrowserAccess) -> Self {
        self.browser_access = Some(access);
        self
    }
    pub fn with_pairings(mut self, pairings: zuse_remote::authority::Authority) -> Self {
        self.pairings = Some(pairings);
        self
    }

    /// Attach the peer link cache — enables `targetDeviceId` relay forwarding.
    pub fn with_links(mut self, links: std::sync::Arc<LinkCache>) -> Self {
        self.links = Some(links);
        self
    }

    /// Attach the release checker (UpdateStatus stream + ApplyUpdate).
    pub fn with_updater(mut self, updater: zuse_update::Updater) -> Self {
        self.updater = Some(updater);
        self
    }

    pub fn with_phone_widgets(mut self, widgets: crate::phone_widgets::PhoneWidgets) -> Self {
        self.phone_widgets = Some(widgets);
        self
    }

    pub fn with_phone_progress(mut self, progress: crate::phone_progress::PhoneProgress) -> Self {
        self.phone_progress = Some(progress);
        self
    }

    /// Starts the Slack mirror for this engine's account as soon as the
    /// service exists, so linked chats keep syncing with no window open.
    pub fn with_pull_request_links(
        mut self,
        links: crate::pull_request_links::PullRequestLinks,
    ) -> Self {
        self.pull_request_links = Some(links);
        self
    }

    pub fn with_shared_chats(mut self, shared: crate::shared_chats::SharedChats) -> Self {
        self.shared_chats = Some(shared);
        self
    }

    pub fn with_slack_links(mut self, links: crate::slack_links::SlackLinks) -> Self {
        if let Some(auth) = &self.auth {
            links.attach(
                crate::cloud::identity::CloudIdentity::workspace(auth.clone())
                    .with_account(self.account.clone()),
            );
        }
        self.slack_links = Some(links);
        self
    }

    pub fn with_harness_updates(
        mut self,
        coordinator: crate::harness_updates::HarnessUpdateCoordinator,
    ) -> Self {
        self.harness_updates = Some(coordinator);
        self
    }

    pub(crate) fn with_speech(mut self, speech: crate::dictation::OnDevice) -> Self {
        self.on_device_speech = speech;
        self
    }

    pub fn with_pr_watches(mut self, watches: crate::pr_watch::PrWatches) -> Self {
        if let Some(github) = watches.github() {
            self.github = github.with_store(self.repos.data_dir());
        }
        self.pr_watches = Some(watches);
        self
    }

    pub fn with_pull_request_work(
        mut self,
        work: crate::source_control::pull_request_flows::PullRequestWork,
    ) -> Self {
        self.pull_request_work = Some(work);
        self
    }

    pub fn with_pull_request_reviews(
        mut self,
        reviews: crate::source_control::pull_request_review::PullRequestReviews,
    ) -> Self {
        self.pull_request_reviews = Some(reviews);
        self
    }

    fn pull_request_reviews(
        &self,
    ) -> Result<&crate::source_control::pull_request_review::PullRequestReviews, RpcError> {
        self.pull_request_reviews
            .as_ref()
            .ok_or_else(|| RpcError::Failed("Reviews are unavailable here.".into()))
    }

    fn pull_request_work(
        &self,
    ) -> Result<&crate::source_control::pull_request_flows::PullRequestWork, RpcError> {
        self.pull_request_work
            .as_ref()
            .ok_or_else(|| RpcError::Failed("Stacks and the merge queue are unavailable.".into()))
    }

    pub(crate) fn with_github_launcher(
        mut self,
        launcher: crate::source_control::GitHubCommandLauncher,
    ) -> Self {
        self.github = self.github.with_launcher(launcher);
        self
    }

    fn auth(&self) -> Result<&Auth, RpcError> {
        self.auth
            .as_ref()
            .ok_or_else(|| RpcError::Failed("auth unavailable".into()))
    }

    fn updater(&self) -> Result<&zuse_update::Updater, RpcError> {
        self.updater
            .as_ref()
            .ok_or_else(|| RpcError::Failed("updates unavailable".into()))
    }

    fn harness_updates(
        &self,
    ) -> Result<&crate::harness_updates::HarnessUpdateCoordinator, RpcError> {
        self.harness_updates
            .as_ref()
            .ok_or_else(|| RpcError::Failed("agent updates unavailable".into()))
    }

    fn local_project_action_space(&self, space_id: &str) -> Result<Space, RpcError> {
        let space = self
            .workspace
            .space(space_id)
            .map_err(|err| RpcError::Failed(err.to_string()))?
            .ok_or_else(|| RpcError::Failed("Project space not found".into()))?;
        if space.device_id != self.doc_host.device_id() {
            return Err(RpcError::Failed(
                "Project space belongs to another device".into(),
            ));
        }
        Ok(space)
    }

    /// Resolve a mention-search root from synced workspace rows. A client may
    /// name an existing linked worktree for a new chat, but it is verified
    /// against the space repository before any filesystem walk begins.
    async fn file_search_root(&self, p: &FileSearchParams) -> Result<std::path::PathBuf, RpcError> {
        let target = zuse_protocol::WorkspaceTarget {
            chat_id: p.chat_id.clone(),
            space_id: p.space_id.clone(),
            checkout_path: p.path.clone(),
        };
        self.workspace_files
            .resolve_target(&target)
            .await
            .map(|workspace| workspace.root)
            .map_err(Into::into)
    }

    /// Catalogs also serve projectless sessions, which have no workspace space.
    /// Keep workspace validation for project targets and use only a known local
    /// chat's persisted cwd (or home) for a projectless conversation.
    async fn catalog_root(&self, p: &FileSearchParams) -> Result<std::path::PathBuf, RpcError> {
        if p.space_id.is_none() && p.path.is_none() {
            let Some(chat_id) = &p.chat_id else {
                return session_home_dir().map_err(|error| RpcError::Failed(error.to_string()));
            };
            let chat = self
                .workspace
                .chat(chat_id)
                .map_err(|e| RpcError::Failed(e.to_string()))?
                .ok_or_else(|| RpcError::BadParams("chat not found".into()))?;
            if chat.device_id != self.doc_host.device_id() {
                return Err(RpcError::BadParams("chat belongs to another device".into()));
            }
            if chat.space_id.is_none() {
                let cwd = chat.cwd.as_deref().unwrap_or("~");
                return crate::repos::resolve_chat_cwd(cwd, &self.repos.scratch_root())
                    .map(std::path::PathBuf::from)
                    .map_err(RpcError::Failed);
            }
        }
        self.file_search_root(p).await
    }

    /// Accept only a checkout already named by a local chat or contained in a
    /// local space. Remote clients must not turn this RPC into an arbitrary path probe.
    async fn change_request_root(&self, cwd: &str) -> Result<std::path::PathBuf, RpcError> {
        let requested = std::path::PathBuf::from(cwd);
        let local_device = self.doc_host.device_id();
        let mut chats_rx = self.workspace.watch_chats();
        let mut spaces_rx = self.workspace.watch_spaces();
        let deadline = tokio::time::Instant::now() + Duration::from_millis(250);
        loop {
            let chats = chats_rx.borrow_and_update().clone();
            if chats.iter().any(|chat| {
                chat.device_id == local_device
                    && chat.cwd.as_deref().map(std::path::Path::new) == Some(requested.as_path())
            }) {
                return Ok(requested);
            }

            let spaces = spaces_rx.borrow_and_update().clone();
            for space in spaces
                .iter()
                .filter(|space| space.device_id == local_device)
            {
                if let Some(checkout) = self
                    .repos
                    .workspace_checkout(std::path::Path::new(&space.path), &requested)
                    .await
                {
                    return Ok(checkout);
                }
            }

            if tokio::time::Instant::now() >= deadline {
                break;
            }
            tokio::select! {
                _ = chats_rx.changed() => {}
                _ = spaces_rx.changed() => {}
                _ = tokio::time::sleep_until(deadline) => break,
            }
        }
        Err(RpcError::BadParams(
            "cwd is not a known checkout on this device".into(),
        ))
    }

    /// Most-recent-first paths the current chat actually touched, followed by
    /// files still changed in its checkout. The search worker validates and
    /// normalizes them against the resolved root before using them as ranking
    /// hints, so stale or out-of-workspace tool paths simply disappear.
    fn featured_file_paths(&self, chat_id: &str) -> Vec<String> {
        let mut paths = Vec::new();
        let mut seen = HashSet::new();
        if let Ok(handle) = self.doc_host.open(chat_id)
            && let Ok(entries) = handle.doc().read_entries()
        {
            for entry in entries.into_iter().rev() {
                for part in entry.parts.into_iter().rev() {
                    if let MessagePart::Tool { call, .. } = part
                        && let Some(path) = tool_file_path(&call)
                        && !path.trim().is_empty()
                        && seen.insert(path.to_string())
                    {
                        paths.push(path.to_string());
                        if paths.len() == FILE_SEARCH_FEATURED_PATHS {
                            break;
                        }
                    }
                }
                if paths.len() == FILE_SEARCH_FEATURED_PATHS {
                    break;
                }
            }
        }

        if let Ok(Some(chat)) = self.workspace.chat(chat_id) {
            let diffs = self.diff_sync.watch_diffs().borrow().clone();
            let diff = chat
                .checkout_id
                .as_deref()
                .and_then(|id| diffs.iter().find(|diff| diff.checkout_id == id))
                .or_else(|| {
                    chat.cwd
                        .as_deref()
                        .and_then(|cwd| diffs.iter().find(|diff| diff.cwd == cwd))
                });
            if let Some(diff) = diff {
                for file in &diff.files {
                    if paths.len() == FILE_SEARCH_FEATURED_PATHS {
                        break;
                    }
                    if seen.insert(file.path.clone()) {
                        paths.push(file.path.clone());
                    }
                }
            }
        }
        paths
    }

    /// An agent login runs on `target`, but the browser that finishes it runs
    /// HERE: while the login waits on a loopback callback, this device's same
    /// port forwards to it over P2P ([`zuse_preview::login`]). The forwarder
    /// opens when a reply first names the port and closes when the login
    /// finishes, fails, is cancelled or its time runs out; a port taken here
    /// fails the login with that reason instead of stranding the browser.
    async fn forward_agent_login(
        &self,
        target: &str,
        method: &str,
        mut params: serde_json::Value,
    ) -> Result<RpcReply, RpcError> {
        use zuse_protocol::{AgentLoginPoll, AgentLoginStart, AgentLoginStatus};
        let login_id = params
            .get("loginId")
            .and_then(|v| v.as_str())
            .map(str::to_string);
        if method == methods::START_AGENT_LOGIN
            && let Some(object) = params.as_object_mut()
        {
            object.insert(
                "requesterDeviceId".into(),
                serde_json::json!(self.doc_host.device_id()),
            );
        }
        let reply = self.forward(target, method, params).await;
        let Some(previews) = &self.previews else {
            return reply;
        };
        let value = match &reply {
            Ok(RpcReply::Value(value)) => Some(value.clone()),
            _ => None,
        };
        match method {
            methods::START_AGENT_LOGIN => {
                let Some(start) =
                    value.and_then(|v| serde_json::from_value::<AgentLoginStart>(v).ok())
                else {
                    return reply;
                };
                if let Some(port) = start.callback_port
                    && let Err(error) = if crate::agent_accounts::tunnel_port_allowed(
                        port,
                        Some(start.url.as_str()),
                    ) {
                        previews
                            .open_login_tunnel(&start.login_id, target, port, LOGIN_TUNNEL_TTL)
                            .await
                    } else {
                        Err(anyhow::anyhow!(
                            "The other device reported an unexpected sign-in port."
                        ))
                    }
                {
                    self.cancel_remote_login(target, &start.login_id).await;
                    return Err(RpcError::Failed(error.to_string()));
                }
                reply
            }
            methods::POLL_AGENT_LOGIN => {
                let Some(login_id) = login_id else {
                    return reply;
                };
                let poll = value.and_then(|v| serde_json::from_value::<AgentLoginPoll>(v).ok());
                match poll {
                    Some(poll) if poll.status == AgentLoginStatus::Pending => {
                        if let Some(port) = poll.callback_port
                            && let Err(error) = if crate::agent_accounts::tunnel_port_allowed(
                                port,
                                poll.url.as_deref(),
                            ) {
                                previews
                                    .open_login_tunnel(&login_id, target, port, LOGIN_TUNNEL_TTL)
                                    .await
                            } else {
                                Err(anyhow::anyhow!(
                                    "The other device reported an unexpected sign-in port."
                                ))
                            }
                        {
                            self.cancel_remote_login(target, &login_id).await;
                            return RpcReply::value(&AgentLoginPoll {
                                status: AgentLoginStatus::Error,
                                message: Some(error.to_string()),
                                url: None,
                                callback_port: None,
                            });
                        }
                        reply
                    }
                    // Done, failed, expired, or unreachable: the login is over.
                    _ => {
                        previews.close_login_tunnel(&login_id);
                        reply
                    }
                }
            }
            _ => {
                if let Some(login_id) = login_id {
                    previews.close_login_tunnel(&login_id);
                }
                reply
            }
        }
    }

    async fn cancel_remote_login(&self, target: &str, login_id: &str) {
        let params = serde_json::json!({ "loginId": login_id, "targetDeviceId": target });
        if let Err(error) = self
            .forward(target, methods::CANCEL_AGENT_LOGIN, params)
            .await
        {
            tracing::debug!(%error, "cancelling the remote login failed (best-effort)");
        }
    }

    /// Forward a device-addressed call over the target device's relay. On transport
    /// failure the cached link is invalidated so the next call re-dials.
    async fn forward(
        &self,
        target: &str,
        method: &str,
        params: serde_json::Value,
    ) -> Result<RpcReply, RpcError> {
        let Some(links) = &self.links else {
            return Err(RpcError::Failed(format!(
                "cannot reach device {target}: remote routing unavailable (offline)"
            )));
        };
        let client = links.client(target).await?;
        let spec = methods::request(method, &params);
        // Legacy, remove after one release: the peer may predate the rename,
        // and every engine still reads the old Intern names.
        let (wire, params) = match spec.legacy {
            Some(old) => (
                old,
                zuse_protocol::interns::legacy::to_legacy_params(params),
            ),
            None => (method, params),
        };
        let Some(deadline) = spec.forward_deadline() else {
            // Streams are unbounded by design (a quiet WATCH_* is healthy);
            // only unary calls get the reply deadline.
            let rx = match spec.reply {
                methods::Reply::VersionedStream => client.subscribe_checked(wire, params).await,
                _ => client.subscribe_scoped(wire, params).await,
            };
            let rx = match rx {
                Ok(rx) => rx,
                Err(err) => {
                    if should_invalidate_link(&err) {
                        links.invalidate(target);
                    }
                    return Err(err);
                }
            };
            // Pipe remote items; the held client keeps the link's RpcClient alive for
            // the stream's lifetime. A remote error just ends the stream (the relay
            // link-down path fails pending calls; stream receivers close).
            let stream = futures::stream::unfold((rx, client), |(mut rx, client)| async move {
                rx.recv().await.map(|item| (item, (rx, client)))
            });
            return Ok(RpcReply::Stream(stream.boxed()));
        };
        let call = async {
            // Only text comes back, so a caller who stops waiting stops the
            // model too. Other calls finish what they were admitted to do.
            if method == methods::WRITE_GIT_TEXT {
                client.call_scoped(wire, params).await
            } else {
                client.call(wire, params).await
            }
        };
        match tokio::time::timeout(deadline, call).await {
            // Legacy, remove after one release: answered in the old shape.
            Ok(Ok(events)) if method == zuse_protocol::control::INTERN_EVENTS => Ok(
                RpcReply::Value(zuse_protocol::interns::legacy::events_from_legacy(events)),
            ),
            Ok(Ok(value)) => Ok(RpcReply::Value(value)),
            Ok(Err(err)) => {
                if should_invalidate_link(&err) {
                    links.invalidate(target);
                }
                Err(err)
            }
            Err(_) => {
                // No reply inside the deadline. The link may be a zombie — the
                // relay's auto-pong keeps a dead host socket looking alive
                // (ws3 auto-pong incident) — so drop it; the next call re-dials.
                // NOTE: the remote may still complete the forwarded work; the
                // caller sees a retryable failure instead of hanging forever
                // (the "Sending…" wedge, 2026-08-18).
                links.invalidate(target);
                Err(RpcError::Transport(format!(
                    "no reply from device {target} for {method} within {}s",
                    deadline.as_secs()
                )))
            }
        }
    }

    async fn prepare_voice_bridge(
        &self,
        chat: &str,
    ) -> Result<
        (
            zuse_providers::codex::realtime::RealtimeHandle,
            tokio::sync::broadcast::Receiver<zuse_protocol::voice::VoiceEvent>,
            std::sync::Arc<crate::sessions::VoiceActivity>,
        ),
        zuse_protocol::voice::VoiceRejection,
    > {
        use zuse_protocol::voice::VoiceRejection;
        // Without Codex here a retry can never connect: ask for an install.
        if !self
            .registry
            .resolve(HarnessId::Codex)
            .is_ok_and(|codex| codex.installed())
        {
            return Err(VoiceRejection::NativeRuntimeUnavailable);
        }
        let mut request = self
            .doc_host
            .request_from_chat_row(chat, "")
            .ok_or(VoiceRejection::Unsupported)?;
        if request.cwd.is_empty() {
            request.cwd = "~".into();
        }
        self.sessions
            .start_idle(chat, request)
            .await
            .map_err(|_| VoiceRejection::Unsupported)?;
        self.sessions
            .take_voice_bridge(chat)
            .ok_or(VoiceRejection::Unsupported)
    }

    /// Reopen attention after the engine accepted a person's message. Only
    /// called once the send is durably queued; drafts and failed sends never
    /// reach here, and automatic traffic is excluded by its callers.
    pub(crate) fn reopen_for_human_message(&self, chat_id: &str) {
        self.workspace.reopen_for_human_message(chat_id);
    }

    /// A cloud workspace attention target must belong to the signed-in
    /// account/organization: listed in its saved (provisional) catalog, or
    /// else in a fresh catalog read. No compute is started either way. The
    /// scope is checked again after the await so a sign-in switch in between
    /// can never write a policy for the previous account.
    async fn confirm_cloud_workspace(&self, workspace_id: &str) -> Result<(), RpcError> {
        let rpc = AuthRpc::new(self.auth()?.clone()).with_account(self.account.clone());
        let scope = || {
            let state = rpc.cloud.state();
            (
                state.user().map(|user| user.id.clone()),
                state.org_id().map(str::to_owned),
            )
        };
        let before = scope();
        let read = |cache_only: bool| {
            let rpc = &rpc;
            async move {
                let reply = rpc
                    .handle(
                        methods::CLOUD_WORKSPACES,
                        serde_json::json!({ "cacheOnly": cache_only }),
                    )
                    .await?;
                match reply {
                    RpcReply::Value(value) => Ok(value),
                    _ => Err(RpcError::Failed("Unexpected cloud catalog reply".into())),
                }
            }
        };
        confirm_cloud_catalog(workspace_id, before.0.as_deref(), before.1.as_deref(), read).await?;
        if scope() != before {
            return Err(RpcError::Failed(
                "Your account changed. Nothing was changed; reopen this view.".into(),
            ));
        }
        Ok(())
    }

    /// Validate a target against the catalogs this engine can see, then apply
    /// the conditional change. Conflicts carry a stable code so clients can
    /// refresh instead of retrying.
    fn change_attention(&self, change: &zuse_protocol::AttentionChange) -> Result<(), RpcError> {
        use zuse_protocol::AttentionTarget;
        change
            .target
            .validate()
            .map_err(|e| RpcError::BadParams(e.into()))?;
        match &change.target {
            // Resolved against the catalog, bindings and stored captains by
            // the workspace host under its lock.
            AttentionTarget::Thread { .. } => {}
            AttentionTarget::Intern {
                home_device_id,
                intern_id,
            } => {
                // This engine is the authority for captains it hosts; captains
                // hosted elsewhere are identified by their home device.
                if home_device_id == self.doc_host.device_id() {
                    let known = self.interns.as_ref().is_some_and(|store| {
                        store
                            .list()
                            .is_ok_and(|zs| zs.iter().any(|z| &z.id == intern_id))
                    });
                    if !known {
                        return Err(RpcError::BadParams("Unknown captain".into()));
                    }
                }
            }
            // Ownership was confirmed against the scoped account catalog
            // (`confirm_cloud_workspace`) before this synchronous write.
            AttentionTarget::CloudWorkspace { .. } => {}
        }
        match self.workspace.change_attention(change) {
            Ok(_) => Ok(()),
            Err(zuse_doc::AttentionError::Conflict) => {
                Err(RpcError::Capability(ATTENTION_CONFLICT.into()))
            }
            Err(zuse_doc::AttentionError::Invalid(reason)) => {
                Err(RpcError::BadParams(reason.into()))
            }
        }
    }

    fn mutate(&self, params: MutateParams) -> Result<(), RpcError> {
        let failed = |e: crate::EngineError| RpcError::Failed(e.to_string());
        match params {
            MutateParams::CreateChat {
                chat_id,
                space_id,
                device_id,
                mut config,
                branch,
                cwd,
                parent_chat_id,
            } => {
                if let Some(config) = config.as_mut() {
                    let space = space_id.as_deref().map(|id| self.workspace.space(id));
                    let host = match space {
                        Some(space) => space.ok().flatten().map(|space| space.device_id),
                        None => device_id.clone(),
                    };
                    let owned = host.as_deref() == Some(self.workspace.device_id());
                    crate::agent_accounts::claude_chat_config(
                        &mut config.harness,
                        &mut config.model_options,
                        None,
                        owned.then(|| self.agent_accounts.claude_default()),
                    );
                }
                // A voice orchestrator is hidden, so the chats it creates are
                // the user's top-level sessions rather than its side chats.
                let parent_chat_id = parent_chat_id
                    .filter(|parent| !zuse_protocol::voice::is_orchestrator_chat(parent));
                self.workspace
                    .create_chat_with_parent(
                        &chat_id,
                        space_id.as_deref(),
                        device_id.as_deref(),
                        config,
                        cwd,
                        parent_chat_id,
                    )
                    .map_err(failed)?;
                if let Some(branch) = branch.as_deref().filter(|b| !b.is_empty()) {
                    self.workspace
                        .set_chat_branch(&chat_id, branch)
                        .map_err(failed)?;
                }
                Ok(())
            }
            MutateParams::CreateSpace {
                space_id,
                device_id,
                path,
                name,
                git_detected,
            } => self
                .workspace
                .create_space(&space_id, &device_id, &path, name, git_detected)
                .map_err(failed),
            MutateParams::RenameSpace { space_id, name } => self
                .workspace
                .rename_space(&space_id, name.as_deref())
                .map_err(failed)
                .map(drop),
            MutateParams::DeleteSpace { space_id } => {
                let deleted = self.workspace.delete_space(&space_id).map_err(failed)?;
                // Best-effort teardown of live runs we host for the deleted chats
                // (the doc rows are already tombstoned; a straggler run would only
                // write into an orphaned session doc).
                let sessions = self.sessions.clone();
                let doc_host = self.doc_host.clone();
                let diff_sync = self.diff_sync.clone();
                let chat_ids = deleted.chat_ids;
                tokio::spawn(async move {
                    for chat_id in chat_ids {
                        if let Err(err) = sessions.terminate(&chat_id).await {
                            tracing::debug!(chat = %chat_id, error = %err, "deleteSpace teardown skipped");
                        }
                        doc_host.purge_chat(&chat_id);
                        diff_sync.forget_chat(&chat_id);
                    }
                });
                Ok(())
            }
            MutateParams::RenameChat { chat_id, title } => self
                .workspace
                .rename_chat(&chat_id, &title)
                .map_err(failed)
                .map(drop),
            MutateParams::SetChatBranch { chat_id, branch } => self
                .workspace
                .set_chat_branch(&chat_id, &branch)
                .map_err(failed)
                .map(drop),
            MutateParams::SetChatCwd { chat_id, cwd } => {
                self.voice.retire_chat(&chat_id);
                let moved = self
                    .workspace
                    .set_chat_cwd(&chat_id, &cwd)
                    .map_err(failed)?;
                if moved {
                    let doc_host = self.doc_host.clone();
                    tokio::spawn(
                        async move { doc_host.stamp_source_context(&chat_id, &cwd).await },
                    );
                }
                Ok(())
            }
            MutateParams::SetChatActivity {
                chat_id,
                last_message_at,
                created_at,
            } => self
                .workspace
                .set_chat_activity(&chat_id, last_message_at, created_at)
                .map_err(failed)
                .map(drop),
            MutateParams::SetChatHost { chat_id, device_id } => {
                self.voice.retire_chat(&chat_id);
                self.workspace
                    .set_chat_host(&chat_id, &device_id)
                    .map_err(failed)
                    .map(drop)
            }
            MutateParams::SetChatArchived { .. } | MutateParams::ForceDeleteChat { .. } => {
                Err(RpcError::Failed(
                    "Archive and force-delete changes must use the host lifecycle handler.".into(),
                ))
            }
            MutateParams::ChangeAttention { change } => self.change_attention(&change),
            MutateParams::ChangeSidebarPin { change } => {
                self.workspace.change_sidebar_pin(&change).map_err(failed)
            }
            MutateParams::SetChatConfig {
                chat_id,
                mut config,
                expected_config,
            } => {
                crate::agent_accounts::claude_chat_config(
                    &mut config.harness,
                    &mut config.model_options,
                    self.workspace.chat_config(&chat_id).as_ref(),
                    None,
                );
                if self
                    .interns
                    .as_ref()
                    .is_some_and(|interns| interns.coordinator(&chat_id).ok().flatten().is_some())
                {
                    crate::interns::Interns::set_access(&mut config);
                }
                if let Some(expected) = expected_config {
                    if expected.device_id != self.doc_host.device_id()
                        || !self
                            .workspace
                            .compare_set_chat_config(
                                &chat_id,
                                &expected.device_id,
                                &expected.config,
                                &config,
                            )
                            .map_err(failed)?
                    {
                        return Err(RpcError::Failed(
                            "Chat configuration or host changed. Refresh before choosing again."
                                .into(),
                        ));
                    }
                } else {
                    self.voice.retire_chat(&chat_id);
                    self.workspace
                        .set_chat_config(&chat_id, &config)
                        .map_err(failed)
                        .map(drop)?;
                }
                if let Some(interns) = &self.interns {
                    if let Some(mut intern) = interns
                        .coordinator(&chat_id)
                        .map_err(|e| RpcError::Failed(e.to_string()))?
                    {
                        let harness = serde_json::to_value(config.harness)
                            .map_err(|e| RpcError::BadParams(e.to_string()))?
                            .as_str()
                            .unwrap_or_default()
                            .to_owned();
                        let model = zuse_protocol::interns::InternModel {
                            harness,
                            model: config.model.clone(),
                            model_options: Some(config.model_options.clone()),
                        };
                        if intern.config.coordinator_model != model {
                            intern.config.coordinator_model = model;
                            interns
                                .command(zuse_protocol::interns::InternCommand {
                                    command_id: uuid::Uuid::new_v4().to_string(),
                                    intern_id: intern.id,
                                    expected_revision: Some(intern.revision),
                                    action: zuse_protocol::interns::InternAction::Configure {
                                        config: intern.config,
                                    },
                                })
                                .map_err(|e| RpcError::Failed(e.to_string()))?;
                        }
                    }
                }
                self.voice.retire_chat(&chat_id);
                Ok(())
            }
            MutateParams::DeleteChat { chat_id } => {
                self.voice.retire_chat(&chat_id);
                self.workspace.delete_chat(&chat_id).map_err(failed)?;
                self.simulators.forget_chat(&chat_id);
                self.doc_host.purge_chat(&chat_id);
                self.diff_sync.forget_chat(&chat_id);
                Ok(())
            }
            MutateParams::RenameDevice { device_id, name } => self
                .workspace
                .rename_device(&device_id, &name)
                .map_err(failed)
                .map(drop),
            MutateParams::MarkChatSeen { chat_id, at } => {
                let at = at
                    .and_then(chrono::DateTime::<chrono::Utc>::from_timestamp_millis)
                    .unwrap_or_else(chrono::Utc::now);
                self.workspace
                    .mark_chat_seen(&chat_id, at)
                    .map_err(failed)
                    .map(drop)
            }
        }
    }
}

/// An RPC rejection is scoped to the requested capability. Only a broken
/// transport means the shared device link itself cannot carry other calls.
fn should_invalidate_link(error: &RpcError) -> bool {
    matches!(error, RpcError::Closed | RpcError::Transport(_))
}

fn change_request_rpc_error(error: ChangeRequestError) -> RpcError {
    let code = match error {
        ChangeRequestError::CliUnavailable => capability_errors::PULL_REQUESTS_CLI_UNAVAILABLE,
        ChangeRequestError::CliOutdated => capability_errors::PULL_REQUESTS_CLI_OUTDATED,
        ChangeRequestError::Authentication => capability_errors::PULL_REQUESTS_AUTHENTICATION,
        ChangeRequestError::RateLimited => capability_errors::PULL_REQUESTS_RATE_LIMITED,
        ChangeRequestError::Timeout => capability_errors::PULL_REQUESTS_TIMEOUT,
        ChangeRequestError::Decode => capability_errors::PULL_REQUESTS_DECODE,
        ChangeRequestError::RepositoryUnavailable
        | ChangeRequestError::UnsupportedRepository
        | ChangeRequestError::CommandFailed => capability_errors::PULL_REQUESTS_COMMAND_FAILED,
    };
    RpcError::Capability(code.into())
}

/// Reply deadline for a relay-forwarded unary call. The relay is WebSocket
/// frames through a DO: a dropped frame (host socket replaced mid-call, DO
/// restart) loses the reply SILENTLY — the DO's auto-pong keeps the client
/// socket looking healthy — and an unbounded await wedged callers forever
/// (the composer's permanent "Sending…", 2026-08-18). Network-bound git and
/// update methods get a long leash; worktree creation checks out a full tree;
/// everything else is interactive and must fail fast.
#[derive(Default)]
pub(crate) struct Installations(
    std::sync::Mutex<std::collections::HashMap<HarnessId, zuse_providers::CancellationToken>>,
);

struct Installing<'a> {
    installs: &'a Installations,
    harness: HarnessId,
    cancel: zuse_providers::CancellationToken,
}
impl Drop for Installing<'_> {
    fn drop(&mut self) {
        self.cancel.cancel();
        self.installs
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.harness);
    }
}
impl Installations {
    fn begin(&self, harness: HarnessId) -> Result<Installing<'_>, RpcError> {
        let mut installs = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if installs.contains_key(&harness) {
            return Err(RpcError::Failed("already installing".into()));
        }
        let cancel = zuse_providers::CancellationToken::new();
        installs.insert(harness, cancel.clone());
        Ok(Installing {
            installs: self,
            harness,
            cancel,
        })
    }
    fn cancel(&self, harness: HarnessId) {
        if let Some(cancel) = self
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&harness)
        {
            cancel.cancel();
        }
    }
}

async fn run_requested_install(
    harness: HarnessId,
    cancel: zuse_providers::CancellationToken,
) -> Result<(), zuse_providers::HarnessError> {
    #[cfg(test)]
    if let Ok(script) = std::env::var(format!("ZUSE_INSTALLER_COMMAND_{harness:?}").to_uppercase())
    {
        return zuse_providers::install::install_with_command(harness, &script, cancel).await;
    }
    zuse_providers::install::install_harness(harness, cancel).await
}

async fn install_harness_with<F, Fut>(harness: HarnessId, install: F) -> Result<(), RpcError>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = Result<(), zuse_providers::HarnessError>>,
{
    if !zuse_providers::install::can_install(harness) {
        return Err(RpcError::Failed(
            "No supported installer or required tools available on this device".into(),
        ));
    }
    install()
        .await
        .map_err(|error| RpcError::Failed(error.to_string()))
}

/// How long this device forwards a remote login's callback at most — the
/// running engine reaps an abandoned login after the same 15 minutes.
const LOGIN_TUNNEL_TTL: Duration = Duration::from_secs(15 * 60);

/// A watch receiver as a stream: current value first, then every change.
fn watch_stream<T>(rx: watch::Receiver<T>) -> BoxStream<'static, serde_json::Value>
where
    T: serde::Serialize + Clone + Send + Sync + 'static,
{
    futures::stream::unfold((rx, false), |(mut rx, emitted)| async move {
        if emitted {
            rx.changed().await.ok()?;
        }
        let value = {
            let borrowed = rx.borrow_and_update();
            serde_json::to_value(&*borrowed).ok()?
        };
        Some((value, (rx, true)))
    })
    .boxed()
}

/// A selected chat's host configuration, without cloning/serializing other rows.
fn chat_config_stream(
    workspace: crate::workspace_host::WorkspaceHost,
    chat_id: String,
) -> BoxStream<'static, serde_json::Value> {
    let rx = workspace.watch_chats();
    futures::stream::unfold(
        (workspace, rx, chat_id, None::<serde_json::Value>, false),
        |(workspace, mut rx, chat_id, mut previous, mut emitted)| async move {
            loop {
                if emitted {
                    rx.changed().await.ok()?;
                }
                emitted = true;
                // List publication is asynchronous. Use its watch as an
                // invalidation, then read the current registry under its lock.
                // Mark before reading so a concurrent publication is retained.
                rx.borrow_and_update();
                let value = match workspace.chat(&chat_id).ok()? {
                    Some(chat) => serde_json::json!({
                        "chatId": chat.id, "deviceId": chat.device_id, "config": chat.config
                    }),
                    None => serde_json::json!({"chatId": chat_id, "missing": true}),
                };
                if previous.as_ref() == Some(&value) {
                    continue;
                }
                previous = Some(value.clone());
                return Some((value, (workspace, rx, chat_id, previous, emitted)));
            }
        },
    )
    .boxed()
}

/// The transcript watch as delta frames (`zuse_doc::transcript_delta`): a
/// full `reset` first, then only changed entries per commit — the whole-Vec
/// serialization here was the per-tick cost that scaled with transcript size.
fn rejected_sends_for_doc(doc: &zuse_doc::SessionDoc) -> Vec<zuse_doc::RejectedSend> {
    let Ok(commands) = doc.read_commands() else {
        return Vec::new();
    };
    let mut latest: std::collections::HashMap<String, (usize, &zuse_doc::SessionCommandEntry)> =
        std::collections::HashMap::new();
    for (idx, cmd) in commands.iter().enumerate() {
        let Some(message_id) = (match &cmd.payload {
            zuse_doc::SessionCommandPayload::Run { message_id, .. } => Some(message_id.as_str()),
            zuse_doc::SessionCommandPayload::Steer { message_id, .. } => message_id.as_deref(),
            _ => None,
        }) else {
            continue;
        };
        match latest.entry(message_id.to_string()) {
            std::collections::hash_map::Entry::Vacant(slot) => {
                slot.insert((idx, cmd));
            }
            std::collections::hash_map::Entry::Occupied(mut slot) => {
                let (prev_idx, prev) = *slot.get();
                if cmd.issued_at > prev.issued_at
                    || (cmd.issued_at == prev.issued_at && idx > prev_idx)
                {
                    slot.insert((idx, cmd));
                }
            }
        }
    }
    let mut rejected: Vec<(usize, zuse_doc::RejectedSend)> = latest
        .into_iter()
        .filter_map(|(message_id, (idx, cmd))| {
            matches!(
                cmd.status,
                zuse_doc::SessionCommandStatus::Rejected | zuse_doc::SessionCommandStatus::Expired
            )
            .then(|| {
                (
                    idx,
                    zuse_doc::RejectedSend {
                        message_id,
                        command_id: cmd.id.clone(),
                        reason: cmd.resolution.clone().filter(|r| !r.trim().is_empty()),
                    },
                )
            })
        })
        .collect();
    rejected.sort_by_key(|(idx, _)| *idx);
    rejected.into_iter().map(|(_, item)| item).collect()
}

fn doc_message_envelopes(
    rx: watch::Receiver<crate::doc_host::TranscriptSnapshot>,
    doc: std::sync::Arc<zuse_doc::SessionDoc>,
    window: Option<transcript_window::Window>,
) -> BoxStream<'static, transcript_window::Envelope> {
    use zuse_doc::transcript_delta::{TranscriptFrame, diff_transcript};
    futures::stream::unfold(
        (
            rx,
            None::<crate::doc_host::TranscriptSnapshot>,
            doc,
            (None, None, Vec::<zuse_doc::RejectedSend>::new(), None),
            zuse_doc::TranscriptBaseline::default(),
            window,
            None,
        ),
        |(
            mut rx,
            mut prev,
            doc,
            (mut previous_usage, mut previous_goal, mut previous_rejected, mut previous_rewind),
            mut opening_baseline,
            mut window,
            mut previous_history,
        )| async move {
            loop {
                if prev.is_some() {
                    rx.changed().await.ok()?;
                }
                // Watchers retain the immutable published snapshot. Each
                // connection used to deep-copy the entire transcript here.
                let current = rx.borrow_and_update().clone();
                let (current, history) = match &mut window {
                    Some(window) => {
                        let (current, history) = window.project(current);
                        (current, Some(history))
                    }
                    None => (current, None),
                };
                let resumed = if prev.is_none() {
                    window
                        .as_mut()
                        .and_then(|window| window.resume_frame(&current.entries))
                } else {
                    None
                };
                let history_resumed = resumed.is_some();
                let summarizes = window.as_ref().is_some_and(|window| window.summarizes());
                let steps_summarized = summarizes && prev.is_none();
                let frame = match prev.as_ref() {
                    None => resumed.unwrap_or_else(|| TranscriptFrame::Reset {
                        reset: current.entries.clone(),
                    }),
                    Some(prev) => diff_transcript(&prev.entries, &current.entries),
                };
                let replay_baseline = match prev.as_ref() {
                    // It names every part again, for animations these viewers don't have.
                    _ if summarizes => None,
                    None => {
                        opening_baseline = zuse_doc::TranscriptBaseline::capture(&current.entries);
                        Some(opening_baseline.clone())
                    }
                    Some(prev)
                        if !std::sync::Arc::ptr_eq(
                            &prev.replay_baseline,
                            &current.replay_baseline,
                        ) =>
                    {
                        // The tracker only observes changes after attach; its
                        // baseline omits unchanged cached parts. Preserve this
                        // subscription's opening cutoff without capturing live
                        // appends or sharing another viewer's later cutoff.
                        // Ordinary live updates never rebuild this metadata.
                        let mut baseline = if window.is_some() {
                            zuse_doc::TranscriptBaseline {
                                entries: current
                                    .entries
                                    .iter()
                                    .filter_map(|entry| {
                                        current
                                            .replay_baseline
                                            .entries
                                            .get(&entry.id)
                                            .map(|parts| (entry.id.clone(), parts.clone()))
                                    })
                                    .collect(),
                            }
                        } else {
                            (*current.replay_baseline).clone()
                        };
                        for (entry, parts) in &opening_baseline.entries {
                            let merged = baseline.entries.entry(entry.clone()).or_default();
                            for (part, &len) in parts {
                                let cutoff = merged.entry(part.clone()).or_default();
                                *cutoff = (*cutoff).max(len);
                            }
                        }
                        if window.is_some() {
                            let visible = current
                                .entries
                                .iter()
                                .map(|entry| entry.id.as_str())
                                .collect::<std::collections::HashSet<_>>();
                            baseline
                                .entries
                                .retain(|id, _| visible.contains(id.as_str()));
                        }
                        Some(baseline)
                    }
                    _ => None,
                };
                prev = Some(current);
                // No-op commits (a second watcher attaching, command-only
                // changes that do not change rejected sends) produce empty
                // deltas — skip the frame entirely.
                let usage = doc.context_usage();
                let thread_goal = doc.thread_goal();
                let rewind = doc.rewind();
                let rejected_sends = rejected_sends_for_doc(&doc);
                if frame.is_empty_delta()
                    && usage == previous_usage
                    && thread_goal == previous_goal
                    && rewind == previous_rewind
                    && rejected_sends == previous_rejected
                    && replay_baseline.is_none()
                    && history == previous_history
                {
                    continue;
                }
                previous_usage = usage;
                previous_goal = thread_goal.clone();
                previous_rewind = rewind.clone();
                previous_rejected = rejected_sends.clone();
                let outgoing_history = if history == previous_history {
                    None
                } else {
                    history.clone()
                };
                previous_history = history;
                let value = zuse_doc::TranscriptUpdate {
                    frame,
                    context_usage: usage,
                    thread_goal,
                    rewind,
                    replay_baseline,
                    rejected_sends,
                };
                return Some((
                    transcript_window::Envelope {
                        update: value,
                        history: outgoing_history,
                        history_resumed,
                        steps_summarized,
                    },
                    (
                        rx,
                        prev,
                        doc,
                        (
                            previous_usage,
                            previous_goal,
                            previous_rejected,
                            previous_rewind,
                        ),
                        opening_baseline,
                        window,
                        previous_history,
                    ),
                ));
            }
        },
    )
    .boxed()
}

fn doc_message_updates(
    rx: watch::Receiver<crate::doc_host::TranscriptSnapshot>,
    doc: std::sync::Arc<zuse_doc::SessionDoc>,
) -> BoxStream<'static, zuse_doc::TranscriptUpdate> {
    doc_message_envelopes(rx, doc, None)
        .map(|envelope| envelope.update)
        .boxed()
}

fn doc_messages_typed_stream(
    rx: watch::Receiver<crate::doc_host::TranscriptSnapshot>,
    doc: std::sync::Arc<zuse_doc::SessionDoc>,
) -> BoxStream<'static, zuse_rpc::RpcStreamItem> {
    doc_message_updates(rx, doc)
        .map(zuse_rpc::RpcStreamItem::new)
        .boxed()
}

#[cfg(test)]
fn decoded_stream(
    stream: BoxStream<'static, zuse_rpc::RpcStreamItem>,
) -> BoxStream<'static, serde_json::Value> {
    stream
        .map(|item| {
            let mut frame: serde_json::Value =
                serde_json::from_str(&item.encode(0).unwrap()).unwrap();
            frame["item"].take()
        })
        .boxed()
}

/// First paint reads only the local tail; full history is deferred until the
/// next stream poll. No network dependency or persisted truncation.
async fn opening_doc_messages_typed_stream(
    host: crate::doc_host::DocHost,
    chat_id: String,
) -> Result<BoxStream<'static, zuse_rpc::RpcStreamItem>, RpcError> {
    let (handle, preview) = tokio::task::spawn_blocking(move || {
        let handle = host.open(&chat_id)?;
        let entries = handle.doc().read_opening_tail(128)?;
        #[derive(serde::Serialize)]
        #[serde(rename_all = "camelCase")]
        struct Preview {
            #[serde(flatten)]
            update: zuse_doc::TranscriptUpdate,
            history_pending: bool,
        }
        let preview = zuse_rpc::RpcStreamItem::new(Preview {
            update: zuse_doc::TranscriptUpdate {
                frame: zuse_doc::TranscriptFrame::reset(&entries),
                context_usage: handle.doc().context_usage(),
                thread_goal: handle.doc().thread_goal(),
                rewind: handle.doc().rewind(),
                replay_baseline: Some(zuse_doc::TranscriptBaseline::capture(&entries)),
                rejected_sends: rejected_sends_for_doc(handle.doc()),
            },
            history_pending: true,
        })
        .initializing();
        Ok::<_, crate::EngineError>((handle, preview))
    })
    .await
    .map_err(|e| RpcError::Failed(e.to_string()))?
    .map_err(|e| RpcError::Failed(e.to_string()))?;
    // Do not build the full mirror before yielding the preview.
    // The next poll attaches normally and begins with a complete
    // authoritative reset; subsequent frames use normal deltas.
    let full = futures::stream::once(async move {
        match tokio::task::spawn_blocking(move || (handle.watch_messages(), handle.doc_arc())).await
        {
            Ok((rx, doc)) => doc_messages_typed_stream(rx, doc),
            Err(error) => {
                tracing::warn!(%error, "transcript opening failed");
                futures::stream::empty().boxed()
            }
        }
    })
    .flatten();
    Ok(futures::stream::once(async move { preview })
        .chain(full)
        .boxed())
}

#[cfg(test)]
async fn opening_doc_messages_stream(
    host: crate::doc_host::DocHost,
    chat_id: String,
) -> Result<BoxStream<'static, serde_json::Value>, RpcError> {
    opening_doc_messages_typed_stream(host, chat_id)
        .await
        .map(decoded_stream)
}

/// Authentication-only RPC surface used while the headed app is waiting for a
/// production WorkOS session. Keeping this independent from [`EngineRpc`] lets
/// the UI show its sign-in and organization gates before identity-scoped Loro
/// stores are opened.
#[derive(Clone)]
pub struct AuthRpc {
    auth: Auth,
    cloud: crate::cloud::identity::CloudIdentity,
    uploads: Option<Uploads>,
}

impl AuthRpc {
    pub fn new(auth: Auth) -> Self {
        Self {
            cloud: crate::cloud::identity::CloudIdentity::workspace(auth.clone()),
            auth,
            uploads: None,
        }
    }

    pub fn with_account(mut self, account: Option<crate::account::Account>) -> Self {
        self.cloud = self.cloud.with_account(account);
        self
    }

    pub fn with_uploads(mut self, uploads: Uploads) -> Self {
        self.uploads = Some(uploads);
        self
    }

    /// The account's cloud API and workspace sign-in.
    pub fn handles(method: &str) -> bool {
        matches!(
            methods::spec(method).route,
            methods::Route::Cloud | methods::Route::Auth
        )
    }
}

#[async_trait]
impl RpcService for AuthRpc {
    async fn handle(&self, method: &str, params: serde_json::Value) -> Result<RpcReply, RpcError> {
        if methods::spec(method).beta && !crate::cloud::beta_enabled() {
            return Err(RpcError::Failed(crate::cloud::BETA_MESSAGE.into()));
        }
        if method == methods::CLOUD_EVENTS {
            return crate::cloud::events::handle(&self.cloud, params).await;
        }
        if matches!(
            method,
            methods::CLOUD_ENVIRONMENT
                | methods::CLOUD_ENVIRONMENT_RETRY
                | methods::CLOUD_RPC
                | methods::CLOUD_POOF_OPEN
        ) {
            return crate::cloud::environment::handle(&self.cloud, method, params).await;
        }
        if method == methods::CLOUD_CREATE
            && params["attachmentTransfers"]
                .as_array()
                .is_some_and(|v| !v.is_empty())
        {
            let uploads = self.uploads.clone().ok_or_else(|| {
                RpcError::Failed("Open your workspace before uploading cloud attachments.".into())
            })?;
            let result = crate::cloud::launch::create(&self.cloud, uploads, params)
                .await
                .map_err(|e| {
                    let rpc = RpcError::Failed(e.to_string());
                    crate::cloud::failure_log::rpc_failure(method, e);
                    rpc
                })?;
            return RpcReply::value(&result);
        }
        #[cfg(unix)]
        if matches!(
            method,
            methods::CLOUD_SYNC_STATUS | methods::CLOUD_SYNC_CONFIGURE | methods::CLOUD_SYNC_RETRY
        ) {
            let auth = self.cloud.clone();
            let logged = method;
            let method = method.to_owned();
            let result =
                tokio::spawn(
                    async move { crate::cloud::sync::handle(auth, &method, params).await },
                )
                .await
                .map_err(|_| {
                    RpcError::Failed(
                        "Cloud sync request was interrupted. Reopen its status.".into(),
                    )
                })?
                .map_err(|error| {
                    let rpc = RpcError::Failed(error.to_string());
                    crate::cloud::failure_log::rpc_failure(logged, error);
                    rpc
                })?;
            return RpcReply::value(&result);
        }
        #[cfg(unix)]
        if method == methods::CLOUD_LOCAL_TERMINAL {
            let auth = self.cloud.clone();
            return tokio::spawn(async move {
                crate::cloud::local_terminal::handle(auth, params).await
            })
            .await
            .map_err(|_| {
                RpcError::Failed(
                    "Local terminal request was interrupted. Reopen its catalog before retrying."
                        .into(),
                )
            })?;
        }
        if method == methods::CLOUD_PAUSE {
            let value = crate::cloud::environment::pause(&self.cloud, params)
                .await
                .map_err(|e| {
                    let rpc = RpcError::Failed(e.to_string());
                    crate::cloud::failure_log::rpc_failure(method, e);
                    rpc
                })?;
            return RpcReply::value(&value);
        }
        if methods::spec(method).route == methods::Route::Cloud {
            let result = crate::cloud::handle(&self.cloud, method, params)
                .await
                .map_err(|error| crate::cloud::failure_log::rpc_failure(method, error))?;
            return RpcReply::value(&result);
        }
        match method {
            methods::AUTH_STATUS => Ok(RpcReply::Stream(watch_stream(self.auth.watch_state()))),
            methods::SIGN_OUT => {
                self.auth.sign_out();
                RpcReply::value(&serde_json::json!({ "ok": true }))
            }
            methods::SELECT_ORG => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct P {
                    organization_id: String,
                }
                let p: P = parse_params(params)?;
                if !self
                    .cloud
                    .select_workspace(&p.organization_id)
                    .await
                    .map_err(|error| RpcError::Failed(error.to_string()))?
                {
                    return Err(RpcError::Failed("Sign in to choose a workspace.".into()));
                }
                RpcReply::value(&serde_json::json!({"ok":true,"restartRequired":true}))
            }
            _ => Err(RpcError::UnknownMethod(method.to_string())),
        }
    }
}

fn feature_rpc_refused(method: &str, reply: &RpcReply) -> bool {
    methods::spec(method).may_refuse
        && matches!(reply, RpcReply::Value(value) if value.get("refusal")
            .and_then(serde_json::Value::as_str).is_some_and(|value| !value.trim().is_empty()))
}

/// Cancelling or rejecting a selection restores the previous runtime's gate.
struct WorkspaceSelectionPause {
    admission: crate::execution::ExecutionAdmission,
    drain: Option<crate::execution::ExecutionDrain>,
}
impl Drop for WorkspaceSelectionPause {
    fn drop(&mut self) {
        if let Some(drain) = self.drain.take() {
            let admission = self.admission.clone();
            if let Ok(runtime) = tokio::runtime::Handle::try_current() {
                runtime.spawn(async move {
                    drain.drained().await;
                    let _ = drain.reopen(&admission);
                });
            }
        }
    }
}

#[async_trait]
impl RpcService for EngineRpc {
    async fn handle(&self, method: &str, params: serde_json::Value) -> Result<RpcReply, RpcError> {
        let external_mcp = matches!(
            method,
            methods::DELEGATED_MCP_REQUEST
                | mcp_access::REQUEST
                | mcp_access::MANAGE
                | "ExternalMcpOperation"
                | "ExternalMcpOAuth"
        );
        // Revoking stays available after losing workspace membership.
        if external_mcp
            && !(method == mcp_access::MANAGE
                && matches!(params["action"].as_str(), Some("list" | "revoke")))
        {
            self.check_workspace_account_profile()?;
            self.check_workspace_membership().await?;
        }
        if method == methods::DELEGATED_MCP_REQUEST {
            if params["targetDeviceId"]
                .as_str()
                .is_some_and(|target| target != self.doc_host.device_id())
            {
                return Err(RpcError::Capability("mcp.no_onward_delegation".into()));
            }
            return self.delegated_mcp(params).await;
        }
        if method == mcp_access::REQUEST {
            return self.external_mcp(params).await;
        }
        if method == "ExternalMcpOperation" {
            return self.external_mcp_operation(params).await;
        }
        if method == "ExternalMcpOAuth" {
            return self.mcp_oauth(params);
        }
        if method == mcp_access::MANAGE {
            if params.get("targetDeviceId").is_some() {
                return Err(RpcError::Capability("mcp.local_management_only".into()));
            }
            return self.mcp_manage(params).await;
        }
        // Legacy, remove after one release: clients and peer engines from
        // before the rename call Intern methods by their old names and fields.
        // Serve them as current calls, answering in the shape they read.
        if let Some(current) = methods::current_name(method) {
            let params = zuse_protocol::interns::legacy::from_legacy_params(params);
            return match self.handle(current, params).await? {
                RpcReply::Value(value) => Ok(RpcReply::Value(
                    zuse_protocol::interns::legacy::reply_to_legacy(current, value),
                )),
                reply => Ok(reply),
            };
        }
        let mut params = params;
        if !methods::spec(method).keeps_claude_proxy
            && let Some(harness) = params.get_mut("harness")
            && *harness == serde_json::json!(HarnessId::ClaudeProxy)
        {
            *harness = serde_json::json!(HarnessId::ClaudeCode);
        }
        if let Some(analytics) = &self.analytics {
            let id = self
                .account
                .as_ref()
                .and_then(|account| account.status().user.map(|user| user.id));
            analytics.set_account(id.as_deref());
        }
        if method == methods::RECORD_DESKTOP_EVENT {
            let observation: zuse_analytics::desktop::Observation = parse_params(params)?;
            if !observation.event.valid() {
                return Err(RpcError::BadParams("Invalid desktop interval".into()));
            }
            if let Some(analytics) = &self.analytics {
                analytics.capture_observation(observation);
                return RpcReply::value(&analytics.status());
            }
            return RpcReply::value(&serde_json::json!({"ok": true}));
        }
        if method == methods::RECORD_CHAT_OPENED {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct Opened {
                chat_id: String,
                surface: String,
            }
            let opened: Opened = parse_params(params)?;
            if !["desktop", "web", "ios", "android"].contains(&opened.surface.as_str()) {
                return Err(RpcError::BadParams("Unknown analytics surface".into()));
            }
            self.workspace
                .record_chat_opened(&opened.chat_id, &opened.surface)
                .map_err(|error| RpcError::Failed(error.to_string()))?;
            return RpcReply::value(&serde_json::json!({"ok": true}));
        }
        if method == methods::GET_ANALYTICS_SETTINGS || method == methods::SET_ANALYTICS_SETTINGS {
            if params
                .get("targetDeviceId")
                .filter(|value| !value.is_null())
                .is_some_and(|value| value.as_str() != Some(self.doc_host.device_id()))
            {
                return Err(RpcError::BadParams(
                    "Analytics settings belong to the connected engine".into(),
                ));
            }
            let analytics = self
                .analytics
                .as_ref()
                .ok_or_else(|| RpcError::Failed("Analytics unavailable".into()))?;
            if method == methods::SET_ANALYTICS_SETTINGS {
                let enabled = params
                    .get("enabled")
                    .and_then(|v| v.as_bool())
                    .ok_or_else(|| RpcError::BadParams("enabled must be a boolean".into()))?;
                analytics
                    .set_enabled(enabled)
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
            }
            return RpcReply::value(&analytics.status());
        }
        let feature = zuse_analytics::feature(method, &params);
        let variant = zuse_analytics::features::variant(method, &params);
        let started = std::time::Instant::now();
        let result = self.handle_with_admission(method, params).await;
        let refused = result
            .as_ref()
            .is_ok_and(|reply| feature_rpc_refused(method, reply));
        if method == methods::CLOUD_ACCOUNT_SIGN_OUT
            && result.is_ok()
            && let Some(analytics) = &self.analytics
        {
            analytics.set_account(None);
        }
        if let (Some(analytics), Some(feature)) = (&self.analytics, feature) {
            let mut properties = serde_json::json!({
                "feature": feature, "outcome": if result.is_ok() && !refused { "success" } else { "failure" },
                "duration_ms": started.elapsed().as_millis() as u64,
            });
            if let Some(variant) = variant {
                properties["variant"] = serde_json::json!(variant);
            }
            if refused {
                properties["failure_kind"] = serde_json::json!("refused");
            }
            if let Err(error) = &result {
                properties["failure_kind"] = serde_json::json!(match error {
                    RpcError::UnknownMethod(_) => "unsupported",
                    RpcError::BadParams(_) => "invalid_request",
                    RpcError::Capability(_) => "capability",
                    RpcError::Failed(_) => "operation",
                    RpcError::Transport(_) => "transport",
                    RpcError::Closed => "closed",
                });
            }
            analytics.capture("feature used", properties);
        }
        result
    }
}
impl EngineRpc {
    async fn handle_with_admission(
        &self,
        method: &str,
        params: serde_json::Value,
    ) -> Result<RpcReply, RpcError> {
        if method == methods::SELECT_ORG {
            let admission = self.sessions.execution_admission().clone();
            let drain = admission
                .close()
                .map_err(|error| RpcError::Failed(error.to_string()))?;
            let mut pause = WorkspaceSelectionPause {
                admission,
                drain: Some(drain),
            };
            pause
                .drain
                .as_ref()
                .expect("selection owns its drain")
                .drained()
                .await;
            if self.sessions.any_active() {
                return Err(RpcError::Failed("Stop running local sessions before switching workspaces. Cloud sessions continue.".into()));
            }
            let result = self.handle_admitted(method, params).await;
            if result.as_ref().is_ok_and(
                |reply| matches!(reply,RpcReply::Value(value) if value["restartRequired"]==true),
            ) {
                // Keep the old graph closed until the headed host replaces it.
                // Headless callers receive restartRequired and must reassemble.
                pause.drain.take();
            }
            return result;
        }
        // Personal connection management remains available after workspace
        // removal; these services bind every operation to the General account.
        let personal_connection_control = matches!(
            method,
            methods::CLOUD_ACCOUNT_STATUS
                | methods::CLOUD_WORKSPACE_INVITATIONS_RECEIVED
                | methods::CLOUD_WORKSPACE_INVITATION_ACCEPT
                | methods::CLOUD_WORKSPACE_INVITATION_DECLINE
                | methods::CLOUD_ACCOUNT_SIGN_IN
                | methods::CLOUD_ACCOUNT_SIGN_OUT
                | methods::LIST_AGENT_ACCOUNTS
                | methods::ACTIVATE_AGENT_ACCOUNT
                | methods::FORGET_AGENT_ACCOUNT
                | methods::START_AGENT_LOGIN
                | methods::COMPLETE_AGENT_LOGIN
                | methods::POLL_AGENT_LOGIN
                | methods::CANCEL_AGENT_LOGIN
                | methods::MODEL_CONNECTIONS
                | methods::MODEL_CONNECT
                | methods::MODEL_RENAME
                | methods::MODEL_PREFERRED
                | methods::MODEL_DISCONNECT
                | methods::MODEL_ACKNOWLEDGE_PLAN
                | methods::MODEL_CANCEL_LOGIN
                | methods::MODEL_COMPLETE_LOGIN
        );
        // A message for a cloud computer is the account's, like every cloud
        // call, and is saved without asking a server anything.
        let cloud_message = matches!(
            method,
            methods::SUBMIT_MESSAGE
                | methods::ACT_ON_MESSAGE
                | methods::READ_MESSAGES
                | methods::OUTBOX_SEND
                | methods::OUTBOX_WATCH
                | methods::OUTBOX_ACK
                | methods::OUTBOX_PREPARE
        );
        let private_profile = !AuthRpc::handles(method)
            && !cloud_message
            && method != methods::ENGINE_INFO
            && method != methods::WATCH_WORKSPACE_CONTENT_ACCESS
            && !personal_connection_control;
        if private_profile {
            self.check_workspace_account_profile()?;
            self.check_workspace_membership().await?;
        }
        let lifetime = if private_profile {
            self.workspace_account_profile
                .as_ref()
                .and_then(|_| self.account.as_ref())
                .map(|account| account.session_cancellation())
        } else {
            None
        };
        let result = if methods::request(method, &params).retryable_read() {
            self.handle_admitted(method, params).await?
        } else {
            let permit = self
                .sessions
                .execution_admission()
                .enter()
                .map_err(|error| RpcError::Failed(error.to_string()))?;
            permit.scope(self.handle_admitted(method, params)).await?
        };
        if private_profile {
            self.check_workspace_account_profile()?;
            self.check_workspace_membership().await?;
        }
        let membership_watch = if private_profile {
            self.account
                .clone()
                .zip(
                    self.workspace_account_profile
                        .as_ref()
                        .map(|(_, org)| org.clone()),
                )
                .zip(self.workspace_membership.clone())
        } else {
            None
        };
        let stop_private_stream = move |token: tokio_util::sync::CancellationToken| async move {
            if let Some(((account, org), membership)) = membership_watch {
                loop {
                    tokio::select! {biased;_=token.cancelled()=>return, _=tokio::time::sleep(std::time::Duration::from_secs(5))=>{}}
                    if !account
                        .current_workspace_membership(&org)
                        .await
                        .is_ok_and(|current| current == membership)
                    {
                        return;
                    }
                }
            } else {
                token.cancelled().await
            }
        };
        Ok(match (result, lifetime) {
            (RpcReply::Stream(stream), Some(token)) => {
                RpcReply::Stream(stream.take_until(stop_private_stream(token)).boxed())
            }
            (RpcReply::TypedStream(stream), Some(token)) => {
                RpcReply::TypedStream(stream.take_until(stop_private_stream(token)).boxed())
            }
            (reply, _) => reply,
        })
    }
}

impl EngineRpc {
    async fn handle_admitted(
        &self,
        method: &str,
        params: serde_json::Value,
    ) -> Result<RpcReply, RpcError> {
        let failed = |error: crate::EngineError| RpcError::Failed(error.to_string());
        if matches!(
            method,
            methods::LIST_PAIR_REQUESTS
                | methods::WATCH_PAIR_REQUESTS
                | methods::ANSWER_PAIR_REQUEST
                | methods::DISCOVER_TAILNET_HOSTS
                | methods::ASK_TAILNET_HOST
                | methods::TAILNET_ASK_STATUS
                | methods::CANCEL_TAILNET_ASK
        ) {
            let access = self
                .direct_access
                .clone()
                .ok_or_else(|| RpcError::Failed("Network access is unavailable".into()))?;
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct Answer {
                id: String,
                allow: bool,
            }
            #[derive(Deserialize)]
            struct Ask {
                address: String,
            }
            #[derive(Deserialize)]
            struct Asked {
                id: String,
            }
            return match method {
                // Clients that know apps may ask too say so; see `mcp_access::asking`.
                methods::LIST_PAIR_REQUESTS | methods::WATCH_PAIR_REQUESTS
                    if params["apps"] == true && self.mcp_access.is_some() =>
                {
                    let apps = self.mcp_access.as_ref().map(|mcp| mcp.asked.clone());
                    let apps = apps.unwrap_or_default();
                    let both = |devices: Vec<crate::direct_access::Waiting>,
                                apps: Vec<serde_json::Value>| {
                        let devices = devices.iter().map(|device| serde_json::json!(device));
                        serde_json::Value::Array(devices.chain(apps).collect())
                    };
                    if method == methods::LIST_PAIR_REQUESTS {
                        return RpcReply::value(&both(access.waiting_requests(), apps.waiting()));
                    }
                    let watched = (access.watch_waiting_requests(), apps.watch(), true);
                    let changes = futures::stream::unfold(
                        watched,
                        move |(mut devices, mut asked, first)| async move {
                            if !first {
                                tokio::select! {
                                    more = devices.changed() => more,
                                    more = asked.changed() => more,
                                }
                                .ok()?;
                            }
                            let devices_now = devices.borrow_and_update().clone();
                            let asked_now = asked.borrow_and_update().clone();
                            Some((both(devices_now, asked_now), (devices, asked, false)))
                        },
                    );
                    Ok(RpcReply::Stream(Box::pin(changes)))
                }
                methods::LIST_PAIR_REQUESTS => RpcReply::value(&access.waiting_requests()),
                methods::WATCH_PAIR_REQUESTS => Ok(RpcReply::Stream(watch_stream(
                    access.watch_waiting_requests(),
                ))),
                methods::ANSWER_PAIR_REQUEST => {
                    let answer: Answer = parse_params(params)?;
                    access
                        .answer(&answer.id, answer.allow)
                        .await
                        .map_err(RpcError::Failed)?;
                    RpcReply::value(&access.waiting_requests())
                }
                methods::DISCOVER_TAILNET_HOSTS => {
                    RpcReply::value(&access.discover_tailnet().await)
                }
                methods::ASK_TAILNET_HOST => {
                    let ask: Ask = parse_params(params)?;
                    RpcReply::value(
                        &access
                            .ask_to_connect(&ask.address)
                            .await
                            .map_err(RpcError::Failed)?,
                    )
                }
                methods::CANCEL_TAILNET_ASK => {
                    let asked: Asked = parse_params(params)?;
                    access.cancel_ask(&asked.id).await;
                    RpcReply::value(&serde_json::json!({"status": "withdrawn"}))
                }
                _ => {
                    let asked: Asked = parse_params(params)?;
                    RpcReply::value(
                        &access
                            .asked_status(&asked.id)
                            .await
                            .map_err(RpcError::Failed)?,
                    )
                }
            };
        }
        if matches!(
            method,
            methods::TAILSCALE_STATUS
                | methods::START_TAILSCALE
                | methods::STOP_TAILSCALE
                | methods::LOGOUT_TAILSCALE
        ) {
            if params
                .get("targetDeviceId")
                .filter(|v| !v.is_null())
                .is_some_and(|v| v.as_str() != Some(self.doc_host.device_id()))
            {
                return Err(RpcError::BadParams(
                    "Tailscale belongs to the connected profile".into(),
                ));
            }
            let access = self
                .tailscale_access
                .clone()
                .ok_or_else(|| RpcError::Failed("Built-in Tailscale is unavailable".into()))?;
            if method == methods::TAILSCALE_STATUS {
                return RpcReply::value(&access.status().await);
            }
            let mut params = params;
            if let Some(object) = params.as_object_mut() {
                object.remove("targetDeviceId");
            }
            let direct = self.direct_access.clone();
            let service: std::sync::Arc<dyn RpcService> = std::sync::Arc::new(self.clone());
            let start = (method == methods::START_TAILSCALE)
                .then(|| parse_params::<crate::tailscale_access::Start>(params))
                .transpose()?;
            let is_start = start.is_some();
            let is_logout = method == methods::LOGOUT_TAILSCALE;
            return tokio::spawn(async move {
                let status = if let Some(start) = start {
                    access
                        .start(start)
                        .await
                        .map_err(|err| RpcError::Failed(err.to_string()))?
                } else if is_logout {
                    access
                        .logout()
                        .await
                        .map_err(|err| RpcError::Failed(err.to_string()))?
                } else {
                    access.stop().await
                };
                if let Some(direct) = direct {
                    let current = direct.status().await;
                    if is_start {
                        // Ensure DirectAccess is serving over the tailnet so the
                        // embedded tsnet node immediately exposes TCP + HTTPS.
                        if !current.running || !current.tailnet {
                            let lan = if current.running { current.lan } else { false };
                            let _ = direct
                                .start(
                                    crate::direct_access::Start {
                                        port: current.port,
                                        tailscale_serve: Some(true),
                                        lan: Some(lan),
                                        tailnet: Some(true),
                                    },
                                    service,
                                )
                                .await;
                        } else {
                            direct.notify_tailscale_changed().await;
                        }
                    } else if current.running && current.tailnet {
                        if current.lan {
                            let _ = direct
                                .start(
                                    crate::direct_access::Start {
                                        port: current.port,
                                        tailscale_serve: Some(false),
                                        lan: Some(true),
                                        tailnet: Some(false),
                                    },
                                    service,
                                )
                                .await;
                        } else {
                            let _ = direct.stop().await;
                        }
                    } else {
                        direct.notify_tailscale_changed().await;
                    }
                }
                RpcReply::value(&status)
            })
            .await
            .map_err(|_| {
                RpcError::Failed(
                    "Tailscale control stopped unexpectedly. Refresh its status before trying again."
                        .into(),
                )
            })?;
        }
        if matches!(
            method,
            methods::DIRECT_ACCESS_STATUS
                | methods::START_DIRECT_ACCESS
                | methods::STOP_DIRECT_ACCESS
        ) {
            if params
                .get("targetDeviceId")
                .filter(|v| !v.is_null())
                .is_some_and(|v| v.as_str() != Some(self.doc_host.device_id()))
            {
                return Err(RpcError::BadParams(
                    "Network access belongs to the connected profile".into(),
                ));
            }
            let access = self
                .direct_access
                .clone()
                .ok_or_else(|| RpcError::Failed("Network access is unavailable".into()))?;
            if method == methods::DIRECT_ACCESS_STATUS {
                return RpcReply::value(&access.status().await);
            }
            let mut params = params;
            if let Some(object) = params.as_object_mut() {
                object.remove("targetDeviceId");
            }
            let service: std::sync::Arc<dyn RpcService> = std::sync::Arc::new(self.clone());
            let start = (method == methods::START_DIRECT_ACCESS)
                .then(|| parse_params::<crate::direct_access::Start>(params))
                .transpose()?;
            // Admitted control operations finish even if their caller disconnects.
            return tokio::spawn(async move {
                match start {
                    Some(start) => {
                        let status = access.start(start, service).await.map_err(|_| {
                            RpcError::Failed("Could not turn on network access.".into())
                        })?;
                        RpcReply::value(&status)
                    }
                    None => RpcReply::value(&access.stop().await),
                }
            })
            .await
            .map_err(|_| {
                RpcError::Failed(
                    "Network control stopped unexpectedly. Refresh its status before trying again."
                        .into(),
                )
            })?;
        }
        if matches!(
            method,
            methods::RELAY_ACCESS_STATUS
                | methods::START_RELAY_ACCESS
                | methods::STOP_RELAY_ACCESS
                | methods::RESUME_RELAY_ACCESS
                | methods::SET_RELAY_AUTO_START
                | methods::SET_RELAY_APPS
        ) {
            if params
                .get("targetDeviceId")
                .filter(|v| !v.is_null())
                .is_some_and(|v| v.as_str() != Some(self.doc_host.device_id()))
            {
                return Err(RpcError::BadParams(
                    "Relay access belongs to the connected profile".into(),
                ));
            }
            let access = self
                .relay_access
                .as_ref()
                .ok_or_else(|| RpcError::Failed("Relay access is unavailable".into()))?;
            if method == methods::RELAY_ACCESS_STATUS {
                return RpcReply::value(&access.status().await);
            }
            let access = access.clone();
            let service: std::sync::Arc<dyn RpcService> = std::sync::Arc::new(self.clone());
            let method = method.to_owned();
            // Admitted control operations finish even if their caller disconnects.
            return tokio::spawn(async move { match method.as_str() {
            methods::RELAY_ACCESS_STATUS => RpcReply::value(&access.status().await),
            methods::STOP_RELAY_ACCESS => {
                let status = access.stop().await
                    .map_err(|_| RpcError::Failed("Could not save that the relay is off.".into()))?;
                RpcReply::value(&status)
            }
            methods::RESUME_RELAY_ACCESS => {
                let status = access.resume(service.clone()).await
                    .map_err(|_| RpcError::Failed("Could not resume relay access. Check the saved configuration and private credential file.".into()))?;
                RpcReply::value(&status)
            }
            methods::SET_RELAY_APPS => {
                let status = access.set_apps(params["enabled"] == true, service.clone()).await
                    .map_err(|error| RpcError::Failed(error.to_string()))?;
                RpcReply::value(&status)
            }
            methods::SET_RELAY_AUTO_START => {
                #[derive(Deserialize)]
                #[serde(deny_unknown_fields)]
                struct P {
                    enabled: bool,
                }
                let mut params = params;
                if let Some(object) = params.as_object_mut() {
                    object.remove("targetDeviceId");
                }
                let p: P = parse_params(params)?;
                let status = access.set_auto_start(p.enabled).await
                    .map_err(|_|RpcError::Failed("Could not save relay startup. Configure relay access and check its private credential file.".into()))?;
                RpcReply::value(&status)
            }
            _ => {
                let mut params = params;
                if let Some(object) = params.as_object_mut() {
                    object.remove("targetDeviceId");
                }
                let status = access.start(parse_params(params)?, service.clone()).await
                    .map_err(|_| RpcError::Failed("Could not start relay access. Check the relay URL and private host credential file.".into()))?;
                RpcReply::value(&status)
            }
        }}).await.map_err(|_|RpcError::Failed("Relay control stopped unexpectedly. Refresh its status before trying again.".into()))?;
        }
        if matches!(
            method,
            methods::BROWSER_ACCESS_STATUS
                | methods::START_BROWSER_ACCESS
                | methods::STOP_BROWSER_ACCESS
        ) {
            if params
                .get("targetDeviceId")
                .filter(|target| !target.is_null())
                .is_some_and(|target| target.as_str() != Some(self.doc_host.device_id()))
            {
                return Err(RpcError::BadParams(
                    "Browser access belongs to the connected profile".into(),
                ));
            }
            let access = self
                .browser_access
                .as_ref()
                .ok_or_else(|| RpcError::Failed("Browser access is unavailable".into()))?;
            return match method {
                methods::BROWSER_ACCESS_STATUS => RpcReply::value(&access.status().await),
                methods::STOP_BROWSER_ACCESS => RpcReply::value(&access.stop().await),
                _ => {
                    let mut params = params;
                    if let Some(object) = params.as_object_mut() {
                        object.remove("targetDeviceId");
                    }
                    let open_mcp = params
                        .as_object_mut()
                        .and_then(|object| object.remove("openMcp"))
                        == Some(serde_json::Value::Bool(true));
                    let status = if open_mcp && access.status().await.running {
                        access.status().await
                    } else if open_mcp {
                        access
                            .start_mcp(std::sync::Arc::new(self.clone()))
                            .await
                            .map_err(|error| RpcError::Failed(error.to_string()))?
                    } else {
                        let options = parse_params(params)?;
                        access
                            .start(options, std::sync::Arc::new(self.clone()))
                            .await
                            .map_err(|error| RpcError::Failed(error.to_string()))?
                    };
                    let mut reply = serde_json::to_value(status)
                        .map_err(|error| RpcError::Failed(error.to_string()))?;
                    if open_mcp {
                        reply["mcpManagementUrl"] = serde_json::json!(
                            access
                                .mcp_management_url()
                                .await
                                .map_err(|error| RpcError::Failed(error.to_string()))?
                        );
                    }
                    RpcReply::value(&reply)
                }
            };
        }
        if matches!(
            method,
            methods::LIST_PAIRINGS | methods::CREATE_PAIRING | methods::REVOKE_PAIRING
        ) {
            if params
                .get("targetDeviceId")
                .filter(|value| !value.is_null())
                .is_some_and(|target| target.as_str() != Some(self.doc_host.device_id()))
            {
                return Err(RpcError::BadParams(
                    "Pairing controls belong to the connected profile".into(),
                ));
            }
            let authority = self
                .pairings
                .as_ref()
                .ok_or_else(|| RpcError::Failed("Pairing is unavailable".into()))?;
            let failed = |error: zuse_remote::authority::Error| RpcError::Failed(error.to_string());
            return match method {
                methods::LIST_PAIRINGS => RpcReply::value(&authority.list().map_err(failed)?),
                methods::CREATE_PAIRING => {
                    #[derive(Deserialize)]
                    struct Create {
                        label: String,
                    }
                    let create: Create = parse_params(params)?;
                    let (peer, invitation) = authority.create(&create.label).map_err(failed)?;
                    let fragment = invitation.fragment().map_err(|_| {
                        RpcError::Failed("Could not encode pairing invitation".into())
                    })?;
                    let relay_origin = match &self.relay_access {
                        Some(access) => {
                            let status = access.status().await;
                            status.origin.filter(|_| status.running)
                        }
                        None => None,
                    };
                    let managed_origin = self
                        .managed_host
                        .as_ref()
                        .map(|host| host.status())
                        .filter(|status| status.enabled && status.account_matches)
                        .and_then(|status| status.endpoint.map(|endpoint| endpoint.http_base_url));
                    let origin = relay_origin
                        .or(managed_origin)
                        .or(match &self.browser_access {
                            Some(access) => access.status().await.origin,
                            None => None,
                        });
                    let origin = match (origin, &self.direct_access) {
                        // A loopback address cannot be opened from another device.
                        (origin, Some(direct))
                            if origin.as_deref().is_none_or(|origin| {
                                zuse_remote::routes::classify_origin(origin)
                                    == zuse_remote::RouteKind::Loopback
                            }) =>
                        {
                            direct.invitation_origin().await.or(origin)
                        }
                        (origin, _) => origin,
                    };
                    // Plain LAN routes suit paired apps. A browser needs HTTPS.
                    let (browser_origin, browser_self_signed) = match (&origin, &self.direct_access)
                    {
                        (Some(origin), _) if origin.starts_with("https:") => {
                            (Some(origin.clone()), false)
                        }
                        (_, Some(direct)) => match direct.browser_origin().await {
                            Some((origin, self_signed)) => (Some(origin), self_signed),
                            None => (None, false),
                        },
                        _ => (None, false),
                    };
                    // Every direct address rides along, so one code works at home and away.
                    let alternates = match &self.direct_access {
                        Some(direct) => direct.pairing_routes().await,
                        None => vec![],
                    };
                    let link = origin.as_deref().and_then(|origin| {
                        zuse_remote::PairedTarget::for_route(origin, invitation.clone())
                            .ok()?
                            .with_alternates(&alternates)
                            .export_link()
                            .ok()
                    });
                    RpcReply::value(&serde_json::json!({
                        "peer":peer,
                        "fragment":fragment,
                        "link":link,
                        "alternates":alternates,
                        "origin":origin,
                        "browserOrigin":browser_origin,
                        "browserSelfSigned":browser_self_signed,
                    }))
                }
                _ => {
                    #[derive(Deserialize)]
                    #[serde(rename_all = "camelCase")]
                    struct Revoke {
                        pair_id: String,
                    }
                    let revoke: Revoke = parse_params(params)?;
                    let id = zuse_remote::PairId::parse(&revoke.pair_id)
                        .map_err(|_| RpcError::BadParams("Invalid pairing id".into()))?;
                    authority.revoke(&id).map_err(failed)?;
                    RpcReply::value(&serde_json::json!({}))
                }
            };
        }

        let mut params = params;
        let spec = methods::request(method, &params);
        if spec.route == methods::Route::ChatHost {
            if let Some(id) = params["chatId"].as_str() {
                if let Some(chat) = self.workspace.chat(id).map_err(failed)? {
                    if params["targetDeviceId"]
                        .as_str()
                        .is_some_and(|target| target != chat.device_id)
                    {
                        return Err(RpcError::Failed(
                            "This thread moved to another computer. Refresh before changing it."
                                .into(),
                        ));
                    }
                    params["targetDeviceId"] = serde_json::json!(chat.device_id);
                }
            }
        }

        // Device-addressed routing: forward calls that target another device over its
        // relay. The target compares the id to its own, so forwards cannot loop.
        if method == zuse_protocol::control::CALL {
            let interns = self
                .interns
                .as_ref()
                .ok_or_else(|| RpcError::Capability("control.v1".into()))?;
            let token = params
                .get("token")
                .and_then(|v| v.as_str())
                .unwrap_or_default();
            let operation = params
                .get("method")
                .and_then(|v| v.as_str())
                .unwrap_or_default();
            // Legacy, remove after one release: coordinators started before
            // the rename still send `zotId`.
            let renamed = methods::current_name(operation);
            let operation = renamed.unwrap_or(operation);
            let mut operation_params = zuse_protocol::interns::legacy::from_legacy_params(
                params
                    .get("params")
                    .cloned()
                    .unwrap_or(serde_json::json!({})),
            );
            if !interns.authorize(token) {
                let denied = || RpcError::Capability("control.unauthorized".into());
                let chat = interns.grant_owner(token).ok_or_else(denied)?;
                if !self.sessions.turn_in_flight(&chat) {
                    return Err(denied());
                }
                let coordinator = interns
                    .coordinator(&chat)
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                if let Some(intern) = coordinator {
                    // A coordinator reads only its own Intern's threads, and
                    // team_memory carries its verified coordinator identity.
                    if matches!(
                        operation,
                        zuse_protocol::control::INTERN_THREAD | zuse_protocol::control::TEAM_MEMORY
                    ) {
                        operation_params["internId"] = serde_json::json!(intern.id);
                    }
                    let args = operation_params.clone();
                    if operation != zuse_protocol::control::API_INFO
                        && args.get("internId").and_then(|v| v.as_str()) != Some(intern.id.as_str())
                    {
                        return Err(denied());
                    }
                    if operation == zuse_protocol::control::INTERN_WEBSITE {
                        return self.intern_website(intern, args).await;
                    }
                    if operation == zuse_protocol::control::INTERN_COMMAND {
                        let mut command = zuse_protocol::interns::parse_command(args)
                            .map_err(RpcError::BadParams)?;
                        if matches!(
                            command.action,
                            zuse_protocol::interns::InternAction::Create { .. }
                                | zuse_protocol::interns::InternAction::Configure { .. }
                                | zuse_protocol::interns::InternAction::Delete
                                | zuse_protocol::interns::InternAction::SetStatus { .. }
                                | zuse_protocol::interns::InternAction::AdoptWorker { .. }
                        ) {
                            return Err(denied());
                        }
                        if let zuse_protocol::interns::InternAction::MessageWorker {
                            automatic,
                            ..
                        } = &mut command.action
                        {
                            *automatic = true;
                        }
                        operation_params = serde_json::to_value(command)
                            .map_err(|e| RpcError::BadParams(e.to_string()))?;
                        operation_params["_internActor"] =
                            serde_json::json!(intern.coordinator_chat_id);
                    } else if !matches!(
                        operation,
                        zuse_protocol::control::API_INFO
                            | zuse_protocol::control::INTERN_FILES
                            | zuse_protocol::control::INTERN_EVENTS
                            | zuse_protocol::control::INTERN_ISSUE
                            | zuse_protocol::control::INTERN_DIGEST
                            | zuse_protocol::control::ACK_INTERN_EVENTS
                            | zuse_protocol::control::INTERN_THREAD
                            | zuse_protocol::control::INTERN_AUTOMATIONS
                            | zuse_protocol::control::INTERN_SLACK
                            | zuse_protocol::control::INTERN_DISCORD
                            | zuse_protocol::control::TEAM_MEMORY
                    ) {
                        return Err(denied());
                    } else if matches!(
                        operation,
                        zuse_protocol::control::INTERN_AUTOMATIONS
                            | zuse_protocol::control::INTERN_SLACK
                            | zuse_protocol::control::INTERN_DISCORD
                            | zuse_protocol::control::TEAM_MEMORY
                    ) {
                        operation_params["_internActor"] =
                            serde_json::json!(intern.coordinator_chat_id);
                    }
                } else {
                    let (intern, home) = interns
                        .worker_home(&chat)
                        .map_err(|e| RpcError::Failed(e.to_string()))?
                        .ok_or_else(denied)?;
                    if operation != zuse_protocol::control::INTERN_COMMAND {
                        return Err(denied());
                    }
                    let command = zuse_protocol::interns::parse_command(operation_params.clone())
                        .map_err(RpcError::BadParams)?;
                    if command.intern_id != intern
                        || !matches!(
                            command.action,
                            zuse_protocol::interns::InternAction::CommentIssue { .. }
                                | zuse_protocol::interns::InternAction::LinkIssuePullRequest { .. }
                        )
                    {
                        return Err(denied());
                    }
                    operation_params = serde_json::to_value(command)
                        .map_err(|e| RpcError::BadParams(e.to_string()))?;
                    operation_params["targetDeviceId"] = serde_json::json!(home);
                    operation_params["_internWorkerChatId"] = serde_json::json!(chat);
                    operation_params["_internActor"] = serde_json::json!(chat);
                }
            }
            if !zuse_protocol::control::METHODS.contains(&operation) {
                return Err(RpcError::Capability("control.unsupported_operation".into()));
            }
            let reply = Box::pin(self.handle(operation, operation_params)).await?;
            // Answered in the shape the caller's pre-rename name promises.
            return Ok(match (renamed, reply) {
                (Some(current), RpcReply::Value(value)) => RpcReply::Value(
                    zuse_protocol::interns::legacy::reply_to_legacy(current, value),
                ),
                (_, reply) => reply,
            });
        }
        if matches!(
            method,
            zuse_protocol::control::INTERN_COMMAND
                | zuse_protocol::control::INTERN_FILES
                | zuse_protocol::control::INTERN_EVENTS
                | zuse_protocol::control::INTERN_ISSUE
                | zuse_protocol::control::INTERN_DIGEST
                | zuse_protocol::control::INTERN_AUTOMATIONS
        ) && zuse_protocol::interns::CloudInternTarget::addressed(&params)
        {
            return self.cloud_intern(method, params).await;
        }
        if spec.route.forwardable()
            && let Some(target) = params.get("targetDeviceId").and_then(|v| v.as_str())
            && target != self.doc_host.device_id()
        {
            let target = target.to_string();
            if spec.route == methods::Route::AgentLogin {
                return self.forward_agent_login(&target, method, params).await;
            }
            return self.forward(&target, method, params).await;
        }
        if matches!(method, methods::SIGN_OUT | methods::SELECT_ORG) {
            self.paired_usage.clear();
        }
        if matches!(
            method,
            methods::SIGN_OUT
                | methods::SELECT_ORG
                | methods::COMPLETE_AGENT_LOGIN
                | methods::ACTIVATE_AGENT_ACCOUNT
                | methods::FORGET_AGENT_ACCOUNT
        ) {
            self.voice.retire();
            self.agent_accounts.forget_dictation_auth();
        }
        if matches!(
            method,
            zuse_protocol::handoff::EXPORT | zuse_protocol::handoff::STAGE
        ) {
            return self.task_checkpoint(method, params).await;
        }
        #[cfg(unix)]
        if method == zuse_protocol::handoff::CLOUD_HANDOFF_STATUS {
            return self.cloud_handoff_status(params).await;
        }
        if method == zuse_protocol::handoff::MOVE_CHAT_TO_CLOUD {
            #[cfg(unix)]
            return self.move_chat_to_cloud(params).await;
            #[cfg(not(unix))]
            return Err(RpcError::Failed(
                "Handing off to the cloud needs macOS or Linux.".into(),
            ));
        }
        #[cfg(unix)]
        if method == zuse_protocol::handoff::LOCAL_CHAT_MOVE {
            return self.local_chat_move(params).await;
        }
        #[cfg(unix)]
        if method == zuse_protocol::handoff::LOCAL_CHAT_MOVES {
            return RpcReply::value(&self.local_chat_moves());
        }
        if method == zuse_protocol::handoff::MOVE_CLOUD_CHAT {
            #[cfg(unix)]
            return self.move_cloud_chat(params).await;
            #[cfg(not(unix))]
            return Err(RpcError::Failed(
                "Handing off to this computer needs macOS or Linux.".into(),
            ));
        }
        if method == "TranscribeDictation" {
            return self.transcribe_dictation(params).await;
        }
        if method == "PrepareDictation" {
            return self.prepare_dictation().await;
        }
        if matches!(
            method,
            methods::WATCH_DICTATION
                | methods::CHANGE_DICTATION_MODEL
                | methods::CHANGE_DICTATION_WORDS
                | methods::WARM_DICTATION
                | methods::DICTATE
        ) {
            return self.dictation(method, params).await;
        }
        if voice_remote::handles(method) {
            return self.voice_remote(method, params).await;
        }
        if crate::source_control::pull_request_flows::handles(method) {
            let value = self
                .pull_request_work()?
                .handle(method, params)
                .await
                .map_err(|error| RpcError::Failed(error.to_string()))?;
            return RpcReply::value(&value);
        }
        if method == methods::FOLLOW_PHONE_PROGRESS {
            let progress = self.phone_progress.as_ref().ok_or_else(|| {
                RpcError::Failed("Progress on phones is unavailable here.".into())
            })?;
            let request = serde_json::from_value(params)
                .map_err(|_| RpcError::Failed("Invalid phone.".into()))?;
            progress
                .follow(request)
                .map_err(|error| RpcError::Failed(error.to_string()))?;
            return RpcReply::value(&serde_json::json!({}));
        }
        if matches!(
            method,
            methods::SAVE_PHONE_WIDGET | methods::DELETE_PHONE_WIDGET | methods::LIST_PHONE_WIDGETS
        ) {
            return self.phone_widget(method, params);
        }
        if crate::source_control::pull_request_review::handles(method) {
            let value = self
                .pull_request_reviews()?
                .handle(method, params)
                .await
                .map_err(|error| RpcError::Failed(error.to_string()))?;
            return RpcReply::value(&value);
        }
        if crate::shared_chats::handles(method) {
            let shared = self
                .shared_chats
                .as_ref()
                .ok_or_else(|| RpcError::Failed("Sharing a link isn't available here.".into()))?;
            let value = shared
                .handle(method, params)
                .await
                .map_err(|error| crate::cloud::failure_log::rpc_failure(method, error))?;
            return RpcReply::value(&value);
        }
        if crate::pull_request_links::handles(method) {
            let links = self.pull_request_links.as_ref().ok_or_else(|| {
                RpcError::Failed("Pull request links are unavailable here.".into())
            })?;
            let value = links
                .handle(method, params)
                .await
                .map_err(|error| crate::cloud::failure_log::rpc_failure(method, error))?;
            return RpcReply::value(&value);
        }
        if matches!(
            method,
            methods::DISCORD_INTERN | methods::DISCORD_INTERN_CHANGE
        ) {
            let identity = crate::cloud::identity::CloudIdentity::workspace(self.auth()?.clone())
                .with_account(self.account.clone());
            let value = crate::cloud::discord_intern(&identity, method, &params)
                .await
                .map_err(|error| crate::cloud::failure_log::rpc_failure(method, error))?;
            return RpcReply::value(&value);
        }
        if crate::slack_links::handles(method) {
            let links = self
                .slack_links
                .as_ref()
                .ok_or_else(|| RpcError::Failed("Slack links are unavailable here.".into()))?;
            let identity = crate::cloud::identity::CloudIdentity::workspace(self.auth()?.clone())
                .with_account(self.account.clone());
            let value = links
                .handle(&identity, method, params)
                .await
                .map_err(|error| crate::cloud::failure_log::rpc_failure(method, error))?;
            return RpcReply::value(&value);
        }
        #[cfg(unix)]
        if matches!(
            method,
            methods::CLOUD_CHECKOUT_SYNC_STATUS
                | methods::CLOUD_CHECKOUT_SYNC_CONFIGURE
                | methods::CLOUD_CHECKOUT_SYNC_RESUME
                | methods::CLOUD_CHECKOUT_SYNC_DELETE_FOLDER
        ) {
            if spec.beta && !crate::cloud::beta_enabled() {
                return Err(RpcError::Failed(crate::cloud::BETA_MESSAGE.into()));
            }
            let identity = crate::cloud::identity::CloudIdentity::workspace(self.auth()?.clone())
                .with_account(self.account.clone());
            let method = method.to_owned();
            let value = tokio::spawn(async move {
                crate::cloud::checkout_sync::handle(identity, &method, params).await
            })
            .await
            .map_err(|_| {
                RpcError::Failed("The sync request was interrupted. Check its status.".into())
            })?
            .map_err(|error| RpcError::Failed(error.to_string()))?;
            return RpcReply::value(&value);
        }
        if matches!(
            method,
            methods::SUBMIT_MESSAGE | methods::ACT_ON_MESSAGE | methods::READ_MESSAGES
        ) {
            return self.message_route(method, params).await;
        }
        if matches!(
            method,
            methods::OUTBOX_SEND
                | methods::OUTBOX_WATCH
                | methods::OUTBOX_ACK
                | methods::OUTBOX_PREPARE
        ) {
            return self.submit(method, params).await;
        }
        // A Stop for a message this device still holds is the outbox's: the
        // server doesn't know the message yet, and would stop another turn.
        if let Some((to, id)) = stopped_message(method, &params)
            && let Ok(outbox) = self.outbox()
            && outbox.cancel(&to, &id, false)
        {
            return RpcReply::value(&serde_json::json!({ "outbox": true }));
        }
        if AuthRpc::handles(method) {
            let human_workspace = cloud_human_message_workspace(method, &params);
            let reply = AuthRpc::new(self.auth()?.clone())
                .with_account(self.account.clone())
                .with_uploads(self.uploads.clone())
                .handle(method, params)
                .await?;
            // Only after the server durably admitted the person's message.
            if let Some(workspace_id) = human_workspace {
                self.workspace
                    .reopen_attention(&zuse_protocol::AttentionTarget::CloudWorkspace {
                        workspace_id,
                    });
            }
            return Ok(reply);
        }
        if matches!(
            method,
            methods::GET_GIT_WORKSPACE
                | methods::GIT_WORKSPACE_ACTION
                | methods::WATCH_GIT_WORKSPACE
        ) {
            return self.git_workspace(method, params).await;
        }
        if method == methods::WRITE_GIT_TEXT {
            return Box::pin(self.write_git_text(params)).await;
        }
        if matches!(
            method,
            methods::GET_CODE_REVIEW_SETUP
                | methods::START_CODE_REVIEW
                | methods::LIST_CODE_REVIEWS
                | methods::GET_CODE_REVIEW
                | methods::CANCEL_CODE_REVIEW
        ) {
            return self.code_review(method, params).await;
        }
        let _filesystem_admission = if spec.admission == methods::Admission::Filesystem {
            let lease = match params["chatId"].as_str() {
                Some(id) => self.sessions.chat_admission(id).await,
                None => self.sessions.filesystem_admission().await,
            };
            if let Some(id) = params["chatId"].as_str() {
                if self
                    .workspace
                    .chat(id)
                    .map_err(failed)?
                    .is_some_and(|chat| chat.archived)
                {
                    return Err(RpcError::Failed(
                        "Unarchive this thread before changing its checkout.".into(),
                    ));
                }
            }
            Some(lease)
        } else {
            None
        };
        if zuse_protocol::automation::handles(method) {
            return self.automation_rpc(method, params).await;
        }
        match method {
            methods::REQUEST_PRIVATE_OPERATION => {
                let chat = params["chatId"]
                    .as_str()
                    .ok_or_else(|| RpcError::BadParams("Missing originating chat".into()))?;
                let result = self
                    .sessions
                    .private_operation(chat, params["operation"].clone())
                    .await
                    .map_err(|_| {
                        RpcError::Failed(
                            "Private operation failed, expired or was cancelled".into(),
                        )
                    })?;
                RpcReply::value(&serde_json::json!({"result":result}))
            }
            methods::STORE_PASTED_KEY => {
                // Not parse_params: its errors can quote what they were given.
                let value = params.get_mut("value").map(serde_json::Value::take);
                let Some(serde_json::Value::String(value)) = value else {
                    return Err(RpcError::Failed("The key is missing.".into()));
                };
                let value = zeroize::Zeroizing::new(value);
                let keys = self.pasted_keys.clone().ok_or_else(|| {
                    RpcError::Failed("This computer can't store pasted keys.".into())
                })?;
                let path = tokio::task::spawn_blocking(move || keys.store(value))
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&zuse_protocol::pasted_keys::StoredPastedKey {
                    path: path.to_string_lossy().into_owned(),
                })
            }
            methods::SUBMIT_PRIVATE_SECRET => {
                // Intentionally bypass parse_params: parser errors must not include values.
                let unavailable =
                    || RpcError::Failed("Private secret request is unavailable or expired".into());
                let chat = params["chatId"]
                    .as_str()
                    .ok_or_else(unavailable)?
                    .to_owned();
                let request = params["requestId"]
                    .as_str()
                    .ok_or_else(unavailable)?
                    .to_owned();
                let id = params["secretId"]
                    .as_str()
                    .ok_or_else(unavailable)?
                    .to_owned();
                if !self.sessions.turn_in_flight(&chat) {
                    return Err(unavailable());
                }
                let saved = params["decline"] != true;
                if saved {
                    let value = params
                        .get_mut("value")
                        .map(serde_json::Value::take)
                        .ok_or_else(unavailable)?;
                    let serde_json::Value::String(value) = value else {
                        return Err(unavailable());
                    };
                    // A reference that can't be read leaves the card open.
                    let value = zeroize::Zeroizing::new(value);
                    let value = zuse_providers::onepassword::resolve(&value)
                        .await
                        .map_err(|problem| RpcError::Failed(problem.to_string()))?;
                    crate::secret_broker::shared()
                        .submit_routed(
                            self.sessions.secret_namespace(),
                            &id,
                            &chat,
                            &request,
                            value,
                        )
                        .map_err(|_| unavailable())?;
                } else {
                    crate::secret_broker::shared()
                        .decline_routed(self.sessions.secret_namespace(), &id, &chat, &request)
                        .map_err(|_| unavailable())?;
                }
                let resolved = self
                    .sessions
                    .respond_input(
                        &chat,
                        &request,
                        vec![zuse_protocol::UserInputAnswer {
                            question_id: format!("private-secret:{id}"),
                            labels: vec![if saved { "saved" } else { "declined" }.into()],
                            attachments: Vec::new(),
                        }],
                    )
                    .map_err(|_| unavailable())?;
                if !resolved {
                    crate::secret_broker::shared().remove(&id);
                    return Err(unavailable());
                }
                RpcReply::value(&serde_json::json!({"saved":saved}))
            }
            zuse_protocol::permission::LIST
            | zuse_protocol::permission::UPDATE
            | zuse_protocol::permission::REMOVE => {
                use zuse_protocol::permission::*;
                let chat = params
                    .get("chatId")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| RpcError::BadParams("chatId is required".into()))?;
                let (project, _, _) = self
                    .sessions
                    .permission_context(chat, None)
                    .ok_or_else(|| RpcError::BadParams("Chat workspace is unavailable".into()))?;
                let rules = self.sessions.permission_rules();
                if method != LIST {
                    let id = params
                        .get("id")
                        .and_then(|v| v.as_str())
                        .ok_or_else(|| RpcError::BadParams("Rule id is required".into()))?;
                    if method == REMOVE {
                        rules.remove(&project, chat, id).map_err(failed)?;
                    } else {
                        let effect: RuleEffect = serde_json::from_value(params["effect"].clone())
                            .map_err(|e| RpcError::BadParams(e.to_string()))?;
                        let chat_only = params
                            .get("chatOnly")
                            .and_then(|v| v.as_bool())
                            .ok_or_else(|| RpcError::BadParams("chatOnly is required".into()))?;
                        rules
                            .edit(&project, chat, id, effect, chat_only)
                            .map_err(failed)?;
                    }
                }
                let mut snapshot = rules.snapshot(&project, chat).map_err(failed)?;
                snapshot.running_access = self.sessions.running_access(chat);
                RpcReply::value(&snapshot)
            }

            zuse_protocol::external_chat::LIST | zuse_protocol::external_chat::IMPORT => {
                self.external_chats(method, params).await
            }
            zuse_protocol::t3_import::STATUS | zuse_protocol::t3_import::START => {
                self.t3_import(method).await
            }
            crate::desktop_import::onboarding::DISCOVER
            | crate::desktop_import::onboarding::IMPORT => {
                self.desktop_migration(method, params).await
            }
            zuse_protocol::creation_source::LIST | zuse_protocol::creation_source::RESOLVE => {
                self.creation_sources(method, params).await
            }
            zuse_protocol::usage::INTERN_SUMMARY => {
                let request = parse_params(params)?;
                RpcReply::value(&self.intern_usage(request).await?)
            }
            zuse_protocol::wrapped::YEAR => self.wrapped_year(parse_params(params)?).await,
            zuse_protocol::wrapped::STORY => self.wrapped_story(parse_params(params)?).await,
            zuse_protocol::usage::SUMMARY => {
                let scope: zuse_protocol::usage::SummaryRequest = parse_params(params)?;
                if scope
                    .since
                    .zip(scope.until)
                    .is_some_and(|(since, until)| since > until)
                {
                    return Err(RpcError::BadParams(
                        "Usage start must precede its end.".into(),
                    ));
                }
                let device = self.doc_host.device_id();
                if scope.chat_id.is_some() && scope.thread_id.is_some() {
                    return Err(RpcError::BadParams(
                        "Choose a conversation or thread usage scope.".into(),
                    ));
                }
                let chat = scope
                    .chat_id
                    .as_ref()
                    .or(scope.thread_id.as_ref())
                    .map(|id| self.workspace.chat(id))
                    .transpose()
                    .map_err(failed)?
                    .flatten();
                let chat_allowed = (scope.chat_id.is_none() && scope.thread_id.is_none())
                    || chat.as_ref().is_some_and(|chat| {
                        chat.device_id == device
                            && scope
                                .thread_id
                                .as_deref()
                                .is_none_or(|thread| chat.thread_id() == thread)
                    });
                if scope.machine_id.as_deref().is_some_and(|id| id != device) || !chat_allowed {
                    return Err(RpcError::BadParams(
                        "Usage scope is unavailable on this host.".into(),
                    ));
                }
                let usage = self.usage.as_ref().ok_or_else(|| {
                    RpcError::Failed("Recorded usage is unavailable on this host.".into())
                })?;
                let mut records = usage.attributed(&self.workspace, device, false).await?;
                let partial = if let Some(thread) = scope.thread_id.as_deref() {
                    let chats = self.workspace.read_chats().map_err(failed)?;
                    let members = zuse_protocol::view::thread_usage_members(&chats, thread, device);
                    records.retain(|row| members.contains(row.chat_id.as_str()));
                    chats.iter().any(|chat| {
                        members.contains(chat.id.as_str())
                            && chat.last_message_at.is_some()
                            && !records.iter().any(|row| row.chat_id == chat.id)
                    })
                } else {
                    chat.is_some_and(|chat| {
                        chat.last_message_at.is_some()
                            && !records.iter().any(|row| row.chat_id == chat.id)
                    })
                };
                RpcReply::value(&zuse_usage::aggregate::scoped_summary(
                    &records,
                    &scope,
                    partial,
                    chrono::Utc::now(),
                ))
            }
            zuse_protocol::usage_prices::SET_PRICE => {
                let usage = self.usage.as_ref().ok_or_else(|| {
                    RpcError::Failed("Recorded usage is unavailable on this host.".into())
                })?;
                usage.set_price(parse_params(params)?).await?;
                RpcReply::value(&())
            }
            zuse_protocol::usage::OVERVIEW | zuse_protocol::usage::SESSIONS => {
                let usage = self.usage.as_ref().ok_or_else(|| {
                    RpcError::Failed("Recorded usage is unavailable on this host.".into())
                })?;
                let request: zuse_protocol::usage::Request = parse_params(params)?;
                let spaces = self.workspace.read_spaces().map_err(failed)?;
                usage
                    .handle(
                        method,
                        request,
                        &self.workspace,
                        &spaces,
                        self.doc_host.device_id(),
                    )
                    .await
            }
            zuse_protocol::control::API_INFO => {
                RpcReply::value(&zuse_protocol::control::ControlInfo {
                    api_version: zuse_protocol::control::API_VERSION,
                    app_version: env!("CARGO_PKG_VERSION").into(),
                    schemas: serde_json::json!({
                        "InternCommand": zuse_protocol::interns::command_schema(),
                        // Legacy, remove after one release: the pre-rename key.
                        "ZapperCommand": zuse_protocol::interns::command_schema(),
                        // Mutate `changeAttention` payload (personal Snooze/Settle).
                        "AttentionChange": zuse_protocol::attention::change_schema(),
                    }),
                    capabilities: {
                        let mut capabilities = vec![zuse_protocol::attention::CAPABILITY.into()];
                        if self.interns.is_some() {
                            capabilities.extend([
                                zuse_protocol::interns::CAPABILITY.into(),
                                // Legacy, remove after one release.
                                zuse_protocol::interns::legacy::CAPABILITY.into(),
                            ]);
                        }
                        capabilities
                    },
                    methods: zuse_protocol::control::METHODS
                        .iter()
                        .map(|s| s.to_string())
                        .collect(),
                })
            }
            "ControlUpdateStatus" => RpcReply::value(
                &zuse_update::control::status().map_err(|e| RpcError::Failed(e.to_string()))?,
            ),
            "RetryControlUpdate" => RpcReply::value(
                &zuse_update::control::synchronize_bundled()
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?,
            ),
            zuse_protocol::control::BIND_INTERN_WORKER => {
                let binding: crate::interns::WorkerBinding = parse_params(params)?;
                let interns = self
                    .interns
                    .clone()
                    .ok_or_else(|| RpcError::Capability("interns.v1".into()))?;
                blocking_interns(move || {
                    interns
                        .bind_worker(&binding)
                        .map_err(|e| RpcError::Failed(e.to_string()))
                })
                .await?;
                RpcReply::value(&serde_json::json!({"ok":true}))
            }
            zuse_protocol::control::WATCH_INTERNS => {
                let interns = self
                    .interns
                    .clone()
                    .ok_or_else(|| RpcError::Capability("interns.v1".into()))?;
                let mut rx = interns.watch();
                rx.borrow_and_update();
                // Read the first snapshot before answering, so a list that can't be read is
                // an error the caller sees, not a stream that ends with nothing in it.
                let first = serde_json::to_value(
                    interns
                        .list()
                        .map_err(|e| RpcError::Failed(format!("Interns unavailable: {e}")))?,
                )
                .map_err(|e| RpcError::Failed(e.to_string()))?;
                let rest = futures::stream::unfold((interns, rx), |(interns, mut rx)| async move {
                    rx.changed().await.ok()?;
                    rx.borrow_and_update();
                    let value = serde_json::to_value(interns.list().ok()?).ok()?;
                    Some((value, (interns, rx)))
                });
                Ok(RpcReply::Stream(
                    futures::stream::once(async move { first })
                        .chain(rest)
                        .boxed(),
                ))
            }
            methods::SET_INTERN_REACTION => {
                let reaction = serde_json::from_value(params)
                    .map_err(|e| RpcError::BadParams(e.to_string()))?;
                let interns = self
                    .interns
                    .clone()
                    .ok_or_else(|| RpcError::Capability("interns.v1".into()))?;
                blocking_interns(move || {
                    interns
                        .set_reaction(reaction)
                        .map_err(|e| RpcError::Failed(e.to_string()))
                })
                .await?;
                RpcReply::value(&true)
            }
            zuse_protocol::control::INTERN_COMMAND => self.intern_command(params).await,
            zuse_protocol::control::INTERN_AUTOMATIONS => self.intern_automations(params).await,
            zuse_protocol::control::INTERN_SLACK => self.intern_slack(params).await,
            zuse_protocol::control::INTERN_DISCORD => self.intern_discord(params).await,
            zuse_protocol::control::TEAM_MEMORY => self.team_memory(params).await,
            zuse_protocol::control::INTERN_FILES
            | zuse_protocol::control::INTERN_EVENTS
            | zuse_protocol::control::INTERN_ISSUE
            | zuse_protocol::control::INTERN_DIGEST
            | zuse_protocol::control::INTERN_THREAD
            | zuse_protocol::control::ACK_INTERN_EVENTS => {
                let (rpc, method) = (self.clone(), method.to_owned());
                blocking_interns(move || rpc.intern_query(&method, params)).await
            }
            methods::INSPECT_RECOVERY | methods::RESOLVE_RECOVERY => {
                let profile = self.repos.data_dir().to_path_buf();
                let workspace = self.workspace.clone();
                let request = if method == methods::RESOLVE_RECOVERY {
                    Some(parse_params::<zuse_protocol::recovery::ResolveRecovery>(
                        params.clone(),
                    )?)
                } else {
                    None
                };
                let chat: ChatParams = parse_params(params)?;
                let result = tokio::task::spawn_blocking(move || match request {
                    Some(request) => crate::native_recovery::resolve(&profile, &workspace, request),
                    None => crate::native_recovery::inspect(&profile, &workspace, &chat.chat_id),
                })
                .await
                .map_err(|_| RpcError::Failed("Recovery review could not finish.".into()))?
                .map_err(|error| RpcError::Failed(error.to_string()))?;
                RpcReply::value(&result)
            }

            methods::MODEL_CONNECTIONS => {
                let service = self.model_connections.as_ref().ok_or_else(|| {
                    RpcError::Failed("Model account service is unavailable.".into())
                })?;
                RpcReply::value(&service.status().await)
            }
            methods::MODEL_CONNECT => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct P {
                    connection_id: Option<String>,
                    provider: Option<zuse_model_accounts::Provider>,
                    storage: Option<String>,
                }
                let p: P = parse_params(params)?;
                let service = self.model_connections.as_ref().ok_or_else(|| {
                    RpcError::Failed("Model account service is unavailable.".into())
                })?;
                let stream = service
                    .connect(
                        p.connection_id,
                        p.provider.unwrap_or(zuse_model_accounts::Provider::Chatgpt),
                        p.storage.as_deref().unwrap_or("local"),
                    )
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                Ok(RpcReply::Stream(stream))
            }
            methods::MODEL_COMPLETE_LOGIN => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct P {
                    connection_id: String,
                    callback_url: String,
                }
                let p: P = parse_params(params)?;
                let service = self.model_connections.as_ref().ok_or_else(|| {
                    RpcError::Failed("Model account service is unavailable.".into())
                })?;
                service
                    .complete_login(&p.connection_id, &p.callback_url)
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&serde_json::json!({"ok":true}))
            }
            methods::MODEL_RENAME
            | methods::MODEL_PREFERRED
            | methods::MODEL_DISCONNECT
            | methods::MODEL_ACKNOWLEDGE_PLAN
            | methods::MODEL_CANCEL_LOGIN => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct P {
                    connection_id: String,
                    name: Option<String>,
                }
                let p: P = parse_params(params)?;
                let service = self.model_connections.as_ref().ok_or_else(|| {
                    RpcError::Failed("Model account service is unavailable.".into())
                })?;
                let result = match method {
                    methods::MODEL_RENAME => {
                        service
                            .rename(&p.connection_id, p.name.as_deref().unwrap_or_default())
                            .await
                    }
                    methods::MODEL_PREFERRED => service.preferred(&p.connection_id).await,
                    methods::MODEL_ACKNOWLEDGE_PLAN => {
                        service.acknowledge_plan(&p.connection_id).await
                    }
                    methods::MODEL_CANCEL_LOGIN => service.cancel_login(&p.connection_id).await,
                    _ => {
                        return RpcReply::value(
                            &serde_json::json!({"revoked":service.disconnect(&p.connection_id).await.map_err(|e|RpcError::Failed(e.to_string()))?}),
                        );
                    }
                };
                result.map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&serde_json::json!({"ok":true}))
            }
            methods::LIST_ACCOUNT_ENVIRONMENTS
            | methods::LIST_ACCOUNT_DEVICES
            | methods::REVOKE_ACCOUNT_DEVICE => {
                if params
                    .get("targetDeviceId")
                    .filter(|v| !v.is_null())
                    .is_some_and(|v| v.as_str() != Some(self.doc_host.device_id()))
                {
                    return Err(RpcError::BadParams(
                        "Account access belongs to the connected profile".into(),
                    ));
                }
                let access = self.managed_access.as_ref().ok_or_else(|| {
                    RpcError::Failed("Account remote access is unavailable.".into())
                })?;
                match method {
                    methods::LIST_ACCOUNT_ENVIRONMENTS => RpcReply::value(
                        &access
                            .environments()
                            .await
                            .map_err(|e| RpcError::Failed(e.to_string()))?,
                    ),
                    methods::LIST_ACCOUNT_DEVICES => RpcReply::value(
                        &access
                            .clients()
                            .await
                            .map_err(|e| RpcError::Failed(e.to_string()))?,
                    ),
                    _ => {
                        let id = params["clientId"].as_str().ok_or_else(|| {
                            RpcError::BadParams("Choose an authorized device".into())
                        })?;
                        access
                            .revoke_client(id)
                            .await
                            .map_err(|e| RpcError::Failed(e.to_string()))?;
                        RpcReply::value(&serde_json::json!({"ok":true}))
                    }
                }
            }
            methods::LIST_CONNECTED_COMPUTERS => {
                let computers =
                    read_connected_computers(self.repos.data_dir(), self.doc_host.device_id());
                RpcReply::value(&serde_json::json!({ "computers": computers }))
            }
            methods::LIST_ACCOUNT_ROUTES
            | methods::REMEMBER_ACCOUNT_ROUTE
            | methods::FORGET_ACCOUNT_ROUTE
            | methods::REMOVE_ACCOUNT_COMPUTER => {
                if params
                    .get("targetDeviceId")
                    .filter(|v| !v.is_null())
                    .is_some_and(|v| v.as_str() != Some(self.doc_host.device_id()))
                {
                    return Err(RpcError::BadParams(
                        "Saved connections belong to the connected profile".into(),
                    ));
                }
                let access = self.managed_access.as_ref().ok_or_else(|| {
                    RpcError::Failed("Account connections are unavailable".into())
                })?;
                let text = |key: &str| {
                    params[key]
                        .as_str()
                        .ok_or_else(|| RpcError::BadParams("Choose a computer and account".into()))
                };
                let routes = match method {
                    methods::LIST_ACCOUNT_ROUTES => access.saved_routes(),
                    methods::REMEMBER_ACCOUNT_ROUTE => access.remember_route(
                        text("expectedSubject")?,
                        text("environmentId")?,
                        text("label")?,
                        text("origin")?,
                    ),
                    methods::REMOVE_ACCOUNT_COMPUTER => {
                        if text("environmentId")? == self.doc_host.device_id() {
                            return Err(RpcError::BadParams(
                                "Turn off remote access on this computer instead.".into(),
                            ));
                        }
                        access
                            .remove_computer(text("expectedSubject")?, text("environmentId")?)
                            .await
                    }
                    _ => access.forget_route(text("expectedSubject")?, text("environmentId")?),
                }
                .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(
                    &serde_json::json!({"computers":routes.iter().map(|computer|computer.record()).collect::<Vec<_>>()}),
                )
            }
            methods::BOOTSTRAP_ACCOUNT_CONNECTION => {
                if params
                    .get("targetDeviceId")
                    .filter(|v| !v.is_null())
                    .is_some_and(|v| v.as_str() != Some(self.doc_host.device_id()))
                {
                    return Err(RpcError::BadParams(
                        "Account connections belong to the connected profile".into(),
                    ));
                }
                let expected = params["expectedSubject"]
                    .as_str()
                    .filter(|v| !v.is_empty())
                    .ok_or_else(|| RpcError::BadParams("Choose a signed-in account".into()))?;
                let environment = params["environmentId"]
                    .as_str()
                    .ok_or_else(|| RpcError::BadParams("Choose a computer".into()))?;
                let account = self.account.as_ref().ok_or_else(|| {
                    RpcError::Failed("Account connections are unavailable".into())
                })?;
                let same_account = || {
                    account
                        .status()
                        .user
                        .is_some_and(|user| user.id == expected)
                };
                if !same_account() {
                    return Err(RpcError::Failed(
                        "The account changed. Select the computer again.".into(),
                    ));
                }
                let access = self.managed_access.as_ref().ok_or_else(|| {
                    RpcError::Failed("Account connections are unavailable".into())
                })?;
                let grant = access
                    .connect(
                        environment,
                        self.doc_host.device_id(),
                        zuse_serve::managed::WIRE_VERSION,
                    )
                    .await
                    .map_err(|e| match e {
                        crate::managed_access::Error::Unavailable => {
                            RpcError::Failed(e.to_string())
                        }
                        _ => RpcError::Failed(zuse_protocol::managed_connection::REJECTED.into()),
                    })?;
                if !same_account() {
                    return Err(RpcError::Failed(
                        "The account changed. Select the computer again.".into(),
                    ));
                }
                // Dedicated private bootstrap reply. This capability is never catalog/settings data.
                let origin = grant
                    .endpoint
                    .managed_origin()
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(
                    &serde_json::json!({"environmentId":environment,"origin":origin,"connectToken":grant.connect_token,"expiresAt":grant.expires_at}),
                )
            }
            methods::MANAGED_HOST_STATUS
            | methods::WATCH_MANAGED_HOST
            | methods::LINK_MANAGED_HOST
            | methods::UNLINK_MANAGED_HOST => {
                if params
                    .get("targetDeviceId")
                    .filter(|v| !v.is_null())
                    .is_some_and(|v| v.as_str() != Some(self.doc_host.device_id()))
                {
                    return Err(RpcError::BadParams(
                        "Managed access belongs to the connected profile".into(),
                    ));
                }
                let host = self
                    .managed_host
                    .as_ref()
                    .ok_or_else(|| RpcError::Failed("Managed access is unavailable".into()))?;
                if method == methods::WATCH_MANAGED_HOST {
                    return Ok(RpcReply::Stream(Box::pin(
                        host.watch().map(|status| serde_json::json!(status)),
                    )));
                }
                let status = match method {
                    methods::MANAGED_HOST_STATUS => host.status(),
                    methods::LINK_MANAGED_HOST => {
                        let label = params["label"]
                            .as_str()
                            .ok_or_else(|| RpcError::BadParams("Enter a computer name".into()))?;
                        let label = label.trim();
                        if label.is_empty()
                            || label.len() > 128
                            || label.chars().any(char::is_control)
                        {
                            return Err(RpcError::BadParams(
                                "Enter a computer name of 1–128 bytes without control characters"
                                    .into(),
                            ));
                        }
                        if host.status().configured {
                            return Err(RpcError::Failed(
                                "Unlink the saved computer before linking it again".into(),
                            ));
                        }
                        if self
                            .account
                            .as_ref()
                            .is_none_or(|account| account.status().user.is_none())
                        {
                            return Err(RpcError::Failed(
                                "Sign in to your Zuse account first.".into(),
                            ));
                        }
                        let access = self.browser_access.as_ref().ok_or_else(|| {
                            RpcError::Failed(
                                "Start browser access before linking this computer".into(),
                            )
                        })?;
                        let mut browser = access.status().await;
                        if !browser.running {
                            browser = access
                                .start(
                                    crate::browser_access::Start {
                                        listen: std::net::SocketAddr::from(([127, 0, 0, 1], 0)),
                                        public_origin: None,
                                        tls_cert: None,
                                        tls_key: None,
                                        assets: None,
                                    },
                                    std::sync::Arc::new(self.clone()),
                                )
                                .await
                                .map_err(|e| RpcError::Failed(e.to_string()))?;
                        }
                        let listen = browser.listen
                        .filter(|address| browser.running && browser.local_http
                            && address.ip() == std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST))
                        .ok_or_else(|| RpcError::Failed(
                            "Start an HTTP browser listener on 127.0.0.1 before linking this computer".into()
                        ))?;
                        host.link(label, listen.port())
                            .await
                            .map_err(|e| RpcError::Failed(e.to_string()))?
                    }
                    _ => host
                        .unlink()
                        .await
                        .map_err(|e| RpcError::Failed(e.to_string()))?,
                };
                RpcReply::value(&status)
            }
            methods::CLOUD_ACCOUNT_STATUS => {
                let account = self
                    .account
                    .as_ref()
                    .ok_or_else(|| RpcError::Failed("Account service is unavailable.".into()))?;
                let stream = match self.auth() {
                    Ok(auth) => crate::cloud::identity::CloudIdentity::workspace(auth.clone())
                        .with_account(Some(account.unbound()))
                        .status_stream(),
                    Err(_) => watch_stream(account.watch()),
                };
                let origin = crate::cloud::shared_api_origin();
                Ok(RpcReply::Stream(
                    stream
                        .map(move |mut value| {
                            value["apiOrigin"] = serde_json::json!(origin);
                            value
                        })
                        .boxed(),
                ))
            }
            methods::CLOUD_ACCOUNT_SIGN_IN => {
                let account = self
                    .account
                    .as_ref()
                    .ok_or_else(|| RpcError::Failed("Account service is unavailable.".into()))?;
                // Browser sign-in only: the loopback callback lives on this
                // machine, so a client elsewhere must sign in from here.
                let progress = if params["browser"] == true {
                    account.sign_in_in_browser().await
                } else {
                    Err(crate::account::AccountError::BrowserRequired)
                }
                .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&progress)
            }
            methods::CLOUD_ACCOUNT_SIGN_OUT => {
                let account = self
                    .account
                    .as_ref()
                    .ok_or_else(|| RpcError::Failed("Account service is unavailable.".into()))?;
                account
                    .sign_out()
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&serde_json::json!({"ok":true}))
            }
            methods::PLUGINS | methods::SELECT_PLUGIN_WORKSPACE => {
                if params
                    .get("targetDeviceId")
                    .filter(|v| !v.is_null())
                    .is_some_and(|v| v.as_str() != Some(self.doc_host.device_id()))
                {
                    return Err(RpcError::BadParams(
                        "Plugin settings belong to the connected profile".into(),
                    ));
                }
                let gateway = self
                    .plugins
                    .as_ref()
                    .ok_or_else(|| RpcError::Failed("Plugin service is unavailable.".into()))?;
                let request = parse_params(params)?;
                let response = if method == methods::SELECT_PLUGIN_WORKSPACE {
                    gateway.select_workspace(&request).await
                } else {
                    gateway.request(&request).await
                }
                .map_err(|error| {
                    tracing::warn!(method, ?error, "plugin request failed: {error}");
                    RpcError::Failed(error.to_string())
                })?;
                RpcReply::value(&response)
            }
            "ClaimComputerPrimary" => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase", deny_unknown_fields)]
                struct P {
                    expected_account_id: String,
                    workspace_id: String,
                    chat_id: String,
                    #[serde(default)]
                    command_id: Option<String>,
                }
                let p: P = parse_params(params)?;
                let gateway = self
                    .plugins
                    .as_ref()
                    .ok_or_else(|| RpcError::Failed("Computer connector unavailable".into()))?;
                let claimed = gateway
                    .claim_computer_primary(
                        &p.expected_account_id,
                        &p.workspace_id,
                        &p.chat_id,
                        p.command_id.as_deref(),
                    )
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&serde_json::json!({"deviceId": claimed}))
            }
            "StartComputerBridge" | "StopComputerBridge" | "ComputerBridgeStatus" => {
                let gateway = self
                    .plugins
                    .as_ref()
                    .ok_or_else(|| RpcError::Failed("Computer connector unavailable".into()))?;
                match method {
                    "StopComputerBridge" => {
                        gateway
                            .stop_computer_bridge()
                            .await
                            .map_err(|e| RpcError::Failed(e.to_string()))?;
                        // Chats synced into checkouts here go back now.
                        #[cfg(unix)]
                        crate::cloud::checkout_sync::nudge();
                        RpcReply::value(&gateway.computer_bridge_status())
                    }
                    "ComputerBridgeStatus" => RpcReply::value(&gateway.computer_bridge_status()),
                    _ => {
                        // Without a name the computer is enrolled under its
                        // OS host name; the owner can rename it later.
                        let label = match params["label"].as_str() {
                            Some(label) => label.to_owned(),
                            None => gethostname::gethostname()
                                .into_string()
                                .ok()
                                .filter(|name| !name.trim().is_empty())
                                .unwrap_or_else(|| "Computer".into()),
                        };
                        let id = gateway
                            .start_computer_bridge(&label)
                            .await
                            .map_err(|e| RpcError::Failed(e.to_string()))?;
                        RpcReply::value(&serde_json::json!({"deviceId": id}))
                    }
                }
            }
            zuse_protocol::cloud_orchestration::METHOD => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase", deny_unknown_fields)]
                struct P {
                    chat_id: String,
                    token: String,
                    request: zuse_protocol::cloud_orchestration::Request,
                }
                let p: P = parse_params(params)?;
                let denied = || RpcError::Capability("cloud_orchestration.unauthorized".into());
                let grants = self.interns.as_ref().ok_or_else(denied)?;
                if grants.grant_owner(&p.token).as_deref() != Some(p.chat_id.as_str()) {
                    return Err(denied());
                }
                let gateway = self
                    .plugins
                    .as_ref()
                    .ok_or_else(|| RpcError::Failed("Cloud orchestration unavailable".into()))?;
                let value = gateway
                    .orchestration(&p.chat_id, &p.request)
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&value)
            }
            zuse_protocol::computer_tasks::METHOD => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase", deny_unknown_fields)]
                struct P {
                    chat_id: String,
                    request: zuse_protocol::computer_tasks::Request,
                }
                let p: P = parse_params(params)?;
                let gateway = self
                    .plugins
                    .as_ref()
                    .ok_or_else(|| RpcError::Failed("Computer tasks unavailable".into()))?;
                let value = gateway
                    .computer_tasks(&p.chat_id, &p.request)
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&value)
            }
            zuse_protocol::machine_setup::METHOD => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase", deny_unknown_fields)]
                struct P {
                    chat_id: String,
                    request: zuse_protocol::machine_setup::Request,
                }
                let p: P = parse_params(params)?;
                let gateway = self
                    .plugins
                    .as_ref()
                    .ok_or_else(|| RpcError::Failed("Machine image setup unavailable".into()))?;
                let value = gateway
                    .machine_setup(&p.chat_id, &p.request)
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&value)
            }
            methods::PLUGIN_TOOLS => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase", deny_unknown_fields)]
                struct P {
                    chat_id: String,
                    request: zuse_protocol::plugins::PluginToolRequest,
                }
                let p: P = parse_params(params)?;
                let gateway = self
                    .plugins
                    .as_ref()
                    .ok_or_else(|| RpcError::Failed("Plugin service is unavailable.".into()))?;
                let response = gateway
                    .tools(&p.chat_id, &p.request)
                    .await
                    .map_err(|error| {
                        tracing::warn!(?error, "plugin tool request failed: {error:#}");
                        RpcError::Failed(error.to_string())
                    })?;
                RpcReply::value(&response)
            }
            methods::ENGINE_INFO => RpcReply::value(&self.engine_info),
            methods::SSH_PREPARE => {
                let key = params["publicKey"].as_str().unwrap_or_default();
                let prepared = crate::ssh_access::prepare(key, None)
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&prepared)
            }
            methods::SSH_TUNNEL => {
                let stream = crate::ssh_access::open_tunnel()
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                Ok(RpcReply::Stream(stream))
            }
            methods::SSH_TUNNEL_WRITE => {
                crate::ssh_access::write_tunnel(
                    params["tunnel"].as_str().unwrap_or_default(),
                    params["data"].as_str().unwrap_or_default(),
                    params["seq"].as_u64(),
                )
                .await
                .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&serde_json::json!({"ok": true}))
            }
            methods::SSH_TUNNEL_CLOSE => {
                crate::ssh_access::close_tunnel(params["tunnel"].as_str().unwrap_or_default())
                    .await;
                RpcReply::value(&serde_json::json!({"ok": true}))
            }
            methods::POOF_ATTACH => {
                let attached = crate::cloud::poof_proxy::guest_attach().await?;
                RpcReply::value(&attached)
            }
            methods::MACHINE_RESOURCES => {
                let root = std::env::current_dir().unwrap_or_else(|_| "/".into());
                RpcReply::value(&crate::machine_resources::snapshot(&root).await)
            }
            methods::ENGINE_READY => RpcReply::value(&serde_json::json!({ "ready": true })),
            methods::LIST_HARNESSES => RpcReply::value(&self.descriptors_with_logins().await),
            methods::INSTALL_HARNESS => {
                let p: ListModelsParams = parse_params(params)?;
                let installing = self.registry.installs.begin(p.harness)?;
                install_harness_with(p.harness, || {
                    run_requested_install(p.harness, installing.cancel.clone())
                })
                .await?;
                RpcReply::value(&self.descriptors_with_logins().await)
            }
            methods::CANCEL_INSTALL => {
                let p: ListModelsParams = parse_params(params)?;
                self.registry.installs.cancel(p.harness);
                RpcReply::value(&serde_json::json!({}))
            }
            methods::GET_CHAT_ARCHIVE_STATUS => {
                let request: ChatParams = parse_params(params)?;
                let chat = self
                    .workspace
                    .chat(&request.chat_id)
                    .map_err(failed)?
                    .ok_or_else(|| RpcError::Failed("Thread not found.".into()))?;
                if chat.device_id != self.doc_host.device_id() {
                    return Err(RpcError::Failed(
                        "Archive status belongs to another computer.".into(),
                    ));
                }
                let record = chat
                    .cwd
                    .as_deref()
                    .map(|cwd| self.archives.record_for(std::path::Path::new(cwd), &chat))
                    .transpose()
                    .map_err(failed)?
                    .flatten();
                RpcReply::value(
                    &serde_json::json!({"chatId":chat.id,"archived":chat.archived,
                "phase":record.as_ref().map(|record|&record.phase),
                "storageReclaimed":record.as_ref().is_some_and(|record|!record.checkout.exists() && record.phase!=crate::archives::Phase::Restored),
                "checkpoint":record.as_ref().map(|record|&record.checkpoint),
                "changedPaths":record.as_ref().map(|record|&record.changed_paths).cloned().unwrap_or_default()}),
                )
            }
            methods::GET_THREAD_CONVERSATION => {
                let request: ChatParams = parse_params(params)?;
                let chat = self.workspace.chat(&request.chat_id).map_err(failed)?;
                if chat
                    .as_ref()
                    .is_some_and(|chat| chat.device_id != self.doc_host.device_id())
                {
                    return Err(RpcError::Failed(
                        "Conversation belongs to another computer.".into(),
                    ));
                }
                RpcReply::value(&serde_json::json!({ "chat": chat }))
            }
            zuse_protocol::custom_acp::catalog::GET => {
                #[derive(Deserialize)]
                struct P {
                    #[serde(default)]
                    force: bool,
                }
                let p: P = parse_params(params)?;
                RpcReply::value(&crate::acp_catalog::get(p.force).await)
            }
            zuse_protocol::custom_acp::catalog::ICON => {
                #[derive(Deserialize)]
                struct P {
                    id: String,
                }
                let p: P = parse_params(params)?;
                RpcReply::value(&crate::acp_catalog::icon(&p.id).await)
            }
            methods::GET_CUSTOM_ACP_AGENTS => RpcReply::value(
                &self
                    .registry
                    .custom_acp_agents()
                    .map_err(RpcError::Failed)?,
            ),
            methods::SET_CUSTOM_ACP_AGENT => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct P {
                    agent: zuse_protocol::custom_acp::CustomAcpAgent,
                    expected_revision: u64,
                }
                let p: P = parse_params(params)?;
                let snapshot = self
                    .registry
                    .set_custom_acp_agent(p.agent, p.expected_revision)
                    .await
                    .map_err(RpcError::Failed)?;
                RpcReply::value(&snapshot)
            }
            methods::DELETE_CUSTOM_ACP_AGENT => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct P {
                    harness: HarnessId,
                    expected_revision: u64,
                }
                let p: P = parse_params(params)?;
                let snapshot = self
                    .registry
                    .delete_custom_acp_agent(p.harness, p.expected_revision)
                    .await
                    .map_err(RpcError::Failed)?;
                RpcReply::value(&snapshot)
            }
            methods::GET_USAGE_RESUME | methods::SET_USAGE_RESUME | methods::RESUME_USAGE_LIMIT => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct UsageResumeParams {
                    chat_id: Option<String>,
                    enabled: Option<bool>,
                }
                let p: UsageResumeParams = parse_params(params)?;
                if let Some(chat) = p.chat_id.as_deref() {
                    let row = self
                        .workspace
                        .chat(chat)
                        .map_err(failed)?
                        .ok_or_else(|| RpcError::Failed("Thread not found.".into()))?;
                    if row.device_id != self.doc_host.device_id() {
                        return Err(RpcError::Failed(
                            "Resume belongs to another computer.".into(),
                        ));
                    }
                }
                if method == methods::SET_USAGE_RESUME {
                    let enabled = p
                        .enabled
                        .ok_or_else(|| RpcError::BadParams("enabled is required".into()))?;
                    self.sessions
                        .set_usage_resume(p.chat_id.as_deref(), enabled)
                        .map_err(failed)?;
                } else if method == methods::RESUME_USAGE_LIMIT {
                    let chat = p
                        .chat_id
                        .as_deref()
                        .ok_or_else(|| RpcError::BadParams("chatId is required".into()))?;
                    self.sessions
                        .resume_usage_limit(chat)
                        .await
                        .map_err(failed)?;
                }
                RpcReply::value(&self.sessions.usage_resume_status(p.chat_id.as_deref()))
            }
            methods::WATCH_COMPACT_IDLE => Ok(RpcReply::Stream(watch_stream(
                self.sessions.watch_compact_idle(),
            ))),
            methods::SET_COMPACT_IDLE => {
                let settings: zuse_protocol::compact_idle::CompactIdleSettings =
                    parse_params(params)?;
                self.sessions.set_compact_idle(settings);
                RpcReply::value(&settings)
            }
            methods::WATCH_COMPACT_IDLE_OFFER => {
                let p: zuse_protocol::compact_idle::WatchCompactIdleOfferParams =
                    parse_params(params)?;
                let offer = self
                    .sessions
                    .watch_compact_idle_offer(p.chat_id)
                    .map_err(failed)?;
                Ok(RpcReply::Stream(watch_stream(offer)))
            }
            methods::GET_TITLE_SETTINGS => RpcReply::value(&self.registry.title_settings()),
            methods::SET_TITLE_SETTINGS => {
                let p: crate::registry::TitleSettings = parse_params(params)?;
                self.registry
                    .set_title_settings(p)
                    .map_err(RpcError::Failed)?;
                RpcReply::value(&self.registry.title_settings())
            }
            methods::SET_HARNESS_ENABLED => {
                let p: SetHarnessEnabledParams = parse_params(params)?;
                if p.harness == HarnessId::ClaudeProxy {
                    let enabled = crate::agent_accounts::SetClaudeConnection {
                        enabled: Some(p.enabled),
                        ..Default::default()
                    };
                    self.agent_accounts
                        .set_claude_connection(enabled)
                        .await
                        .map_err(|e| RpcError::Failed(e.to_string()))?;
                    return RpcReply::value(&self.descriptors_with_logins().await);
                }
                update_harness_enabled(&self.registry, p.harness, p.enabled).await?;
                if let Some(coordinator) = &self.harness_updates {
                    coordinator.refresh_enabled();
                }
                // Fresh catalog in the reply: the page repaints from it in one
                // round trip, and a refused/raced toggle self-corrects.
                RpcReply::value(&self.descriptors_with_logins().await)
            }
            methods::LIST_MODELS => {
                let p: ListModelsParams = parse_params(params)?;
                if p.harness == HarnessId::ClaudeProxy {
                    let models = self.agent_accounts.claude_proxy_models().await;
                    let models = models.map_err(|e| RpcError::Failed(e.to_string()))?;
                    return self.listed_models(p.harness, models, p.include_hidden);
                }
                let lease = std::sync::Arc::new(self.registry.execution_lease(p.harness).await);
                let harness = self
                    .registry
                    .resolve(p.harness)
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                let models = crate::model_catalogs::list_with_lease(
                    self.repos.data_dir(),
                    harness,
                    p.force,
                    Some(lease),
                    self.registry.pinned_models(p.harness),
                )
                .await
                .map_err(|e| RpcError::Failed(e.to_string()))?;
                if matches!(p.harness, HarnessId::Cursor | HarnessId::Zuse)
                    && let Some(analytics) = &self.analytics
                {
                    analytics.register_vendor_models(
                        &zuse_analytics::dimensions::provider(p.harness),
                        models.iter().map(|model| model.id.clone()),
                    );
                }
                self.listed_models(p.harness, models, p.include_hidden)
            }
            methods::LIST_PROVIDER_MODELS | methods::SET_PROVIDER_MODELS => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct Params {
                    harness: HarnessId,
                    #[serde(default)]
                    force: bool,
                    #[serde(default)]
                    prefs: Option<zuse_protocol::ProviderModelPrefs>,
                }
                let p: Params = parse_params(params)?;
                let prefs = self.registry.model_prefs().cloned().ok_or_else(|| {
                    RpcError::Failed("Model settings are unavailable here.".into())
                })?;
                let next = if method == methods::SET_PROVIDER_MODELS {
                    Some(
                        p.prefs
                            .ok_or_else(|| RpcError::Failed("prefs required".into()))?,
                    )
                } else {
                    None
                };
                // Saved against the catalog: a model that starts off and is
                // not in the list of hidden ones was turned on.
                let reply = |catalog: Vec<zuse_protocol::Model>| {
                    if let Some(next) = next {
                        prefs
                            .set(p.harness, next, &catalog)
                            .map_err(|e| RpcError::Failed(e.to_string()))?;
                    }
                    RpcReply::value(&prefs.entries(p.harness, &catalog))
                };
                if p.harness == HarnessId::ClaudeProxy {
                    let catalog = self.agent_accounts.claude_proxy_models().await;
                    return reply(catalog.unwrap_or_default());
                }
                let lease = std::sync::Arc::new(self.registry.execution_lease(p.harness).await);
                let harness = self
                    .registry
                    .resolve(p.harness)
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                // A catalog that can't load still lists the added IDs.
                let catalog = crate::model_catalogs::list_with_lease(
                    self.repos.data_dir(),
                    harness,
                    p.force,
                    Some(lease),
                    self.registry.pinned_models(p.harness),
                )
                .await
                .unwrap_or_default();
                reply(catalog)
            }
            methods::CHECK_SECRET_REFERENCE => {
                let p: zuse_protocol::secret_reference::CheckSecretReference =
                    parse_params(params)?;
                let read = zuse_providers::onepassword::check(&p.reference).await;
                RpcReply::value(&zuse_protocol::secret_reference::SecretReferenceCheck::from(read))
            }
            methods::GET_CLAUDE_CONNECTION => {
                RpcReply::value(&self.agent_accounts.get_claude_connection().await)
            }
            methods::GET_MODEL_API_KEYS | methods::SET_MODEL_API_KEY => {
                let keys = self.model_api_keys.as_ref().ok_or_else(|| {
                    RpcError::Failed("The Zuse agent is unavailable on this device.".into())
                })?;
                if method == methods::SET_MODEL_API_KEY {
                    #[derive(Deserialize)]
                    #[serde(rename_all = "camelCase")]
                    struct Params {
                        id: String,
                        #[serde(default)]
                        api_key: String,
                    }
                    let p: Params = parse_params(params)?;
                    let key = zeroize::Zeroizing::new(p.api_key);
                    keys.set(&p.id, &key)
                        .map_err(|e| RpcError::Failed(e.to_string()))?;
                }
                RpcReply::value(&keys.status())
            }
            methods::LIST_INFERENCE_ENDPOINTS => {
                let endpoints = self.custom_endpoints.as_ref().ok_or_else(|| {
                    RpcError::Failed("The Zuse agent is unavailable on this device.".into())
                })?;
                RpcReply::value(&endpoints.list())
            }
            methods::PROBE_INFERENCE_ENDPOINT => {
                let endpoints = self.custom_endpoints.as_ref().ok_or_else(|| {
                    RpcError::Failed("The Zuse agent is unavailable on this device.".into())
                })?;
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct Params {
                    #[serde(default)]
                    id: Option<String>,
                    endpoint: String,
                    #[serde(default)]
                    protocol: zuse_protocol::InferenceProtocol,
                    #[serde(default)]
                    api_key: Option<String>,
                }
                let p: Params = parse_params(params)?;
                let key = p.api_key.map(zeroize::Zeroizing::new);
                let result = endpoints
                    .probe(
                        &p.endpoint,
                        p.protocol,
                        key.as_deref().map(String::as_str),
                        p.id.as_deref(),
                    )
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&result)
            }
            methods::SAVE_INFERENCE_ENDPOINT => {
                let endpoints = self.custom_endpoints.as_ref().ok_or_else(|| {
                    RpcError::Failed("The Zuse agent is unavailable on this device.".into())
                })?;
                let mut req: zuse_protocol::SaveInferenceEndpointRequest = parse_params(params)?;
                // When no explicit model list is provided, discover models from GET <base>/models.
                if req.models.is_empty() {
                    if let Ok(probed) = endpoints
                        .probe(
                            &req.endpoint,
                            req.protocol,
                            req.api_key.as_deref(),
                            req.id.as_deref(),
                        )
                        .await
                    {
                        req.models = probed.models;
                    }
                }
                let list = endpoints
                    .save(req)
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&list)
            }
            methods::DELETE_INFERENCE_ENDPOINT => {
                let endpoints = self.custom_endpoints.as_ref().ok_or_else(|| {
                    RpcError::Failed("The Zuse agent is unavailable on this device.".into())
                })?;
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct Params {
                    id: String,
                }
                let p: Params = parse_params(params)?;
                let list = endpoints
                    .delete(&p.id)
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&list)
            }
            methods::SET_CLAUDE_CONNECTION => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct Params {
                    #[serde(default)]
                    forget: bool,
                    #[serde(flatten)]
                    set: crate::agent_accounts::SetClaudeConnection,
                }
                let p: Params = parse_params(params)?;
                let view = if p.forget {
                    self.agent_accounts.forget_claude_proxy().await
                } else {
                    self.agent_accounts.set_claude_connection(p.set).await
                }
                .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&view)
            }
            methods::PROJECT_SKILL_CATALOG => {
                use zuse_protocol::skill_catalog::{CatalogAction, CatalogRequest};
                let request: CatalogRequest = parse_params(params)?;
                let _admission = if matches!(&request.action, CatalogAction::List) {
                    None
                } else {
                    Some(self.sessions.filesystem_admission().await)
                };
                RpcReply::value(&self.workspace_files.project_skill_catalog(request).await?)
            }
            methods::LIST_SKILLS => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct Params {
                    harness: HarnessId,
                    #[serde(default)]
                    project_only: bool,
                    #[serde(default)]
                    chat_id: Option<String>,
                    #[serde(default)]
                    space_id: Option<String>,
                    #[serde(default)]
                    path: Option<String>,
                }
                let p: Params = parse_params(params)?;
                if p.project_only && p.chat_id.is_none() && p.space_id.is_none() {
                    return RpcReply::value(&Vec::<zuse_protocol::invocation::Skill>::new());
                }
                let root = self
                    .catalog_root(&FileSearchParams {
                        query: String::new(),
                        chat_id: p.chat_id,
                        space_id: p.space_id,
                        path: p.path,
                    })
                    .await?;
                let mut skills = self
                    .registry
                    .discover_skills(p.harness, &root)
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                if p.project_only
                    && let Some(skills) = &mut skills
                {
                    skills.retain(|skill| std::path::Path::new(&skill.path).starts_with(&root));
                }
                RpcReply::value(&skills)
            }
            methods::LIST_COMMANDS => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct Params {
                    harness: HarnessId,
                    #[serde(default)]
                    chat_id: Option<String>,
                    #[serde(default)]
                    space_id: Option<String>,
                    #[serde(default)]
                    path: Option<String>,
                }
                let p: Params = parse_params(params)?;
                let root = self
                    .catalog_root(&FileSearchParams {
                        query: String::new(),
                        chat_id: p.chat_id,
                        space_id: p.space_id,
                        path: p.path,
                    })
                    .await?;
                let commands = self
                    .registry
                    .discover_commands(p.harness, &root)
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&commands)
            }
            methods::QUEUE_COMMAND => {
                let mut p: zuse_protocol::session_commands::QueueCommandParams =
                    parse_params(params)?;
                if let SessionCommandPayload::Run { request, .. } = &mut p.command
                    && let Some(harness) = request.harness.as_mut()
                    && *harness == HarnessId::ClaudeProxy
                {
                    let options = &mut request.model_options;
                    crate::agent_accounts::claude_chat_config(harness, options, None, None);
                }
                if let SessionCommandPayload::RespondInput { answers, .. } = &p.command {
                    if answers
                        .iter()
                        .any(|a| a.question_id.starts_with("private-secret:"))
                    {
                        return Err(RpcError::BadParams(
                            "Use the private secret card for this request".into(),
                        ));
                    }
                }
                if let SessionCommandPayload::Run { request, .. } = &p.command
                    && self
                        .project_creation
                        .as_ref()
                        .is_some_and(|service| service.blocks_request(request))
                {
                    return Err(RpcError::Failed("Project files are not ready. Finish or retry project creation before sending.".into()));
                }
                let human_message = !p.automated
                    && matches!(
                        p.command,
                        SessionCommandPayload::Run { .. }
                            | SessionCommandPayload::Steer { .. }
                            | SessionCommandPayload::ChatCommand { .. }
                    );
                let command_id = self
                    .doc_host
                    .queue_command_with_transfers(&p.chat_id, p.command, p.transfers)
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                if human_message {
                    self.reopen_for_human_message(&p.chat_id);
                }
                RpcReply::value(&zuse_protocol::session_commands::QueuedCommand { command_id })
            }
            methods::TAKE_PROJECT_ACTION_SETUP => {
                let p: TakeProjectActionSetupParams = parse_params(params)?;
                let outcome = self
                    .project_actions
                    .take_setup_handoff(&p.command_id, &p.chat_id);
                match outcome {
                    Some(outcome) => RpcReply::value(&serde_json::json!({
                        "ready": true,
                        "setupAction": outcome.setup_action,
                        "setupError": outcome.setup_error,
                    })),
                    None => RpcReply::value(&serde_json::json!({
                        "ready": false,
                        "progress": self
                            .project_actions
                            .worktree_progress(&p.command_id, &p.chat_id),
                    })),
                }
            }
            methods::RETRY_DELIVERY => {
                let p: ChatParams = parse_params(params)?;
                self.doc_host
                    .retry_delivery(&p.chat_id)
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&serde_json::json!({}))
            }
            methods::RELAY_COMMAND => {
                let p: RelayCommandParams = parse_params(params)?;
                let outcome = self
                    .doc_host
                    .ingest_relayed_command(&p.chat_id, p.entry)
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&serde_json::json!({ "outcome": outcome }))
            }
            methods::CREATE_THREAD_SESSION => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct Params {
                    chat_id: String,
                    thread_id: String,
                }
                let p: Params = parse_params(params)?;
                let _exclusive = self.sessions.archive_exclusive().await;
                let source = self
                    .workspace
                    .chat(&p.thread_id)
                    .map_err(|e| RpcError::Failed(e.to_string()))?
                    .ok_or_else(|| RpcError::Failed("Thread no longer exists.".into()))?;
                if source.device_id != self.doc_host.device_id()
                    || source.archived
                    || source.parent_chat_id.is_some()
                    || source.thread_id.is_some()
                {
                    return Err(RpcError::Failed("Open an active thread on its owning computer before adding a conversation.".into()));
                }
                let chat = self
                    .workspace
                    .create_thread_session(&source, &p.chat_id)
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&chat)
            }
            methods::FORK_SIDE_CHAT => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct ForkParams {
                    chat_id: String,
                    source_chat_id: String,
                    /// Where the fork hangs in the tree. Defaults to the
                    /// source; a side chat's own fork button passes the
                    /// side chat's parent so the copy lists as a sibling.
                    #[serde(default)]
                    parent_chat_id: Option<String>,
                    /// Where the copy lands; a side chat when absent.
                    #[serde(default)]
                    placement: ForkPlacement,
                }
                /// A side chat under the parent, a new conversation tab in
                /// the source's thread, or a thread of its own, optionally in
                /// another checkout of the same repository (a worktree the
                /// caller created first).
                #[derive(Deserialize, Default)]
                #[serde(tag = "kind", rename_all = "camelCase")]
                enum ForkPlacement {
                    #[default]
                    SideChat,
                    Conversation,
                    #[serde(rename_all = "camelCase")]
                    Thread {
                        #[serde(default)]
                        cwd: Option<String>,
                        #[serde(default)]
                        branch: Option<String>,
                        #[serde(default)]
                        checkout_id: Option<String>,
                    },
                }
                let p: ForkParams = parse_params(params)?;
                let failed = |e: crate::EngineError| RpcError::Failed(e.to_string());
                let source = self
                    .workspace
                    .chat(&p.source_chat_id)
                    .map_err(failed)?
                    .ok_or_else(|| RpcError::Failed("Source chat no longer exists".into()))?;
                if source.device_id != self.doc_host.device_id() {
                    return Err(RpcError::Failed(
                        "Fork must be created on the source device".into(),
                    ));
                }
                // The copy's place in the tree: `(parent, thread)`.
                let (parent_chat_id, thread_id) =
                    match &p.placement {
                        ForkPlacement::SideChat => (
                            Some(
                                p.parent_chat_id
                                    .clone()
                                    .filter(|id| !id.trim().is_empty())
                                    .unwrap_or_else(|| p.source_chat_id.clone()),
                            ),
                            source.thread_id.clone(),
                        ),
                        ForkPlacement::Conversation => {
                            // A side chat's fork joins the thread its top-level
                            // ancestor belongs to.
                            let mut top = source.clone();
                            for _ in 0..16 {
                                let Some(parent) = top.parent_chat_id.clone() else {
                                    break;
                                };
                                top = self.workspace.chat(&parent).map_err(failed)?.ok_or_else(
                                    || RpcError::Failed("Thread no longer exists.".into()),
                                )?;
                            }
                            if top.parent_chat_id.is_some() || top.archived {
                                return Err(RpcError::Failed(
                                    "Open an active thread before forking into it.".into(),
                                ));
                            }
                            (None, Some(top.thread_id().to_owned()))
                        }
                        ForkPlacement::Thread { .. } => (None, None),
                    };
                if let Some(existing) = self
                    .workspace
                    .chat(&p.chat_id)
                    .map_err(|e| RpcError::Failed(e.to_string()))?
                {
                    if existing.parent_chat_id == parent_chat_id && existing.thread_id == thread_id
                    {
                        return RpcReply::value(&existing);
                    }
                    return Err(RpcError::Failed("Chat id already exists".into()));
                }
                let source_doc = self.doc_host.open(&p.source_chat_id).map_err(failed)?;
                let entries = source_doc
                    .doc()
                    .read_entries()
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                let boundary = entries
                    .iter()
                    .rposition(|entry| {
                        entry.role == zuse_doc::MessageRole::Assistant
                            && entry.status == Some(zuse_doc::MessageStatus::Complete)
                    })
                    .ok_or_else(|| {
                        RpcError::Failed("Wait for a completed response before forking".into())
                    })?;
                let mut chat = source.clone();
                chat.id = p.chat_id;
                chat.parent_chat_id = parent_chat_id;
                chat.thread_id = thread_id;
                if let ForkPlacement::Thread {
                    cwd: Some(cwd),
                    branch,
                    checkout_id,
                } = p.placement
                {
                    // Another checkout: the source's captured repository
                    // identity no longer describes where this one runs.
                    chat.cwd = Some(cwd);
                    chat.branch = branch;
                    chat.checkout_id = checkout_id;
                    chat.source_context = None;
                }
                chat.title = None; // First side-chat turn receives its own generated title.
                chat.archived = false;
                chat.created_at = chrono::Utc::now();
                chat.last_message_at = None;
                chat.last_message_preview = None;
                chat.last_seen_at = None;
                chat.harness_session_id = None;
                chat.harness_session_cwd = None;
                chat.room_gen = Some(2);
                // Missing rows open on chat2. Persist history before publishing
                // the registry row so a crash cannot leave a discoverable empty fork.
                let target = self.doc_host.open(&chat.id).map_err(failed)?;
                let existing = target
                    .doc()
                    .read_entries()
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                for entry in entries[..=boundary]
                    .iter()
                    .filter(|entry| !existing.iter().any(|e| e.id == entry.id))
                {
                    let mut entry = entry.clone();
                    // Historical approvals belong to the source runtime; they
                    // must never block or send answers from the new composer.
                    for part in &mut entry.parts {
                        match part {
                            zuse_doc::MessagePart::Input { resolved, .. } => *resolved = true,
                            zuse_doc::MessagePart::McpApp { id, .. } => {
                                let views =
                                    |chat| crate::mcp_apps::Store::new(self.uploads.dir(), chat);
                                if let Err(error) = views(&source.id).share(id, &views(&chat.id)) {
                                    tracing::warn!(%error, "a view was not copied");
                                }
                            }
                            _ => {}
                        }
                    }
                    target
                        .doc()
                        .push_message(&entry)
                        .map_err(|e| RpcError::Failed(e.to_string()))?;
                }
                // The seam: everything above came from the source. Its own
                // entry (system role, complete) so the copied history and the
                // fork's first turn never share a row.
                let marker_id = format!("fork:{}", chat.id);
                if !existing.iter().any(|e| e.id == marker_id) {
                    let source_title = source
                        .title
                        .clone()
                        .or_else(|| source.last_message_preview.clone())
                        .unwrap_or_else(|| "New session".into());
                    target
                        .doc()
                        .push_message(&zuse_doc::SessionMessageEntry {
                            duration_ms: None,
                            id: marker_id.clone(),
                            role: zuse_doc::MessageRole::System,
                            parts: vec![zuse_doc::MessagePart::Fork {
                                id: marker_id,
                                source_chat_id: source.id.clone(),
                                source_title,
                            }],
                            created_at: chrono::Utc::now().timestamp_millis(),
                            device_id: self.doc_host.device_id().to_owned(),
                            status: Some(zuse_doc::MessageStatus::Complete),
                            continuation_of: None,
                        })
                        .map_err(|e| RpcError::Failed(e.to_string()))?;
                }
                self.doc_host.persist_fork(&target).map_err(failed)?;
                self.workspace.import_chat_row(&chat).map_err(failed)?;
                RpcReply::value(&chat)
            }
            zuse_protocol::rewind::PREVIEW_REWIND => {
                RpcReply::value(&self.preview_rewind(parse_params(params)?).await?)
            }
            zuse_protocol::rewind::REWIND_CHAT => {
                RpcReply::value(&self.rewind_chat(parse_params(params)?).await?)
            }
            zuse_protocol::rewind::UNDO_REWIND => {
                RpcReply::value(&self.undo_rewind(parse_params(params)?).await?)
            }
            methods::FOCUS_CHAT => {
                let p: ChatParams = parse_params(params)?;
                self.doc_host
                    .focus_chat(&p.chat_id)
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&serde_json::json!({}))
            }
            methods::WATCH_DOC_MESSAGES => {
                // Opt-in: older viewports retain the full-reset contract.
                let opening_tail = params
                    .get("openingTail")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let window = params
                    .get("tailLimit")
                    .and_then(|v| v.as_u64())
                    .map(|rows| {
                        transcript_window::Window::new(
                            rows.min(usize::MAX as u64) as usize,
                            params
                                .get("tailBytes")
                                .and_then(|v| v.as_u64())
                                .unwrap_or(64 * 1024)
                                .min(usize::MAX as u64) as usize,
                        )
                        .with_anchor(
                            params
                                .get("tailAnchor")
                                .and_then(|value| value.as_str())
                                .map(str::to_owned),
                        )
                        .with_resume(
                            params
                                .get("resume")
                                .and_then(|value| serde_json::from_value(value.clone()).ok()),
                        )
                        .summarizing_steps(
                            params
                                .get("summarizeSteps")
                                .and_then(|value| value.as_bool())
                                .unwrap_or(false),
                        )
                    });
                let p: ChatParams = parse_params(params)?;
                // An open transcript keeps its chat's checkout diff live (and
                // discardable) even when the chat is archived; the guard lives
                // exactly as long as the stream.
                let interest = self.diff_sync.retain_chat(&p.chat_id);
                let stream = if let Some(window) = window {
                    let host = self.doc_host.clone();
                    let chat_id = p.chat_id;
                    let (rx, doc) = tokio::task::spawn_blocking(move || {
                        let handle = host.open(&chat_id)?;
                        Ok::<_, crate::EngineError>((handle.watch_messages(), handle.doc_arc()))
                    })
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                    doc_message_envelopes(rx, doc, Some(window))
                        .map(zuse_rpc::RpcStreamItem::new)
                        .boxed()
                } else if opening_tail {
                    opening_doc_messages_typed_stream(self.doc_host.clone(), p.chat_id).await?
                } else {
                    let handle = self
                        .doc_host
                        .open(&p.chat_id)
                        .map_err(|e| RpcError::Failed(e.to_string()))?;
                    doc_messages_typed_stream(handle.watch_messages(), handle.doc_arc())
                };
                Ok(RpcReply::TypedStream(
                    stream
                        .map(move |frame| {
                            let _held = &interest;
                            frame
                        })
                        .boxed(),
                ))
            }
            methods::WATCH_QUEUE => {
                let p: ChatParams = parse_params(params)?;
                let handle = self
                    .doc_host
                    .open(&p.chat_id)
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                let rx = handle.watch_queue();
                let pause = handle.watch_queue_pause();
                // Frames carry whether Stop holds the queue, so the queue can
                // say it is paused and offer to resume it.
                Ok(RpcReply::Stream(
                    futures::stream::unfold(
                        (rx, pause, handle, None::<bool>),
                        |(mut rx, mut pause, handle, last)| async move {
                            loop {
                                let items_changed = last.is_none()
                                    || tokio::select! {
                                        changed = rx.changed() => { changed.ok()?; true }
                                        changed = pause.changed() => { changed.ok()?; false }
                                    };
                                // Every chat change ticks `pause`; only a
                                // changed queue or pause makes a frame.
                                pause.borrow_and_update();
                                let paused = handle.queue_paused();
                                if !items_changed && last == Some(paused) {
                                    continue;
                                }
                                let items = rx.borrow_and_update().clone();
                                let value = serde_json::json!({
                                    "items": items,
                                    "paused": paused,
                                });
                                return Some((value, (rx, pause, handle, Some(paused))));
                            }
                        },
                    )
                    .boxed(),
                ))
            }
            methods::QUEUE_MESSAGE => {
                let p: chat_queue::QueueMessageParams = parse_params(params)?;
                let id = self
                    .doc_host
                    .queue_message_with_behavior(
                        &p.chat_id,
                        &p.text,
                        p.attachments,
                        p.hold_for_turn_end,
                    )
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                // Accepted into the durable queue: the person has spoken.
                if !p.automated {
                    self.reopen_for_human_message(&p.chat_id);
                }
                RpcReply::value(&chat_queue::Queued { id })
            }
            methods::UPDATE_QUEUED_MESSAGE => {
                let p: chat_queue::QueuedMessageParams = parse_params(params)?;
                let changed = self
                    .doc_host
                    .update_queued_message(&p.chat_id, &p.id, &p.text)
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&chat_queue::Changed { changed })
            }
            methods::BEGIN_QUEUED_MESSAGE_EDIT => {
                let p: chat_queue::BeginEditParams = parse_params(params)?;
                let outcome = self
                    .doc_host
                    .begin_queued_message_edit(
                        &p.chat_id,
                        &p.id,
                        &p.editor_device_id,
                        &p.editor_instance_id,
                    )
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&outcome)
            }
            methods::RENEW_QUEUED_MESSAGE_EDIT => {
                let p: chat_queue::RenewEditParams = parse_params(params)?;
                let outcome = self
                    .doc_host
                    .renew_queued_message_edit(&p.chat_id, &p.id, &p.lease_id)
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&outcome)
            }
            methods::FINISH_QUEUED_MESSAGE_EDIT => {
                let p: chat_queue::FinishEditParams = parse_params(params)?;
                let finish = p.finish().map_err(|e| RpcError::Failed(e.into()))?;
                let outcome = self
                    .doc_host
                    .finish_queued_message_edit(&p.chat_id, &p.id, &p.lease_id, finish)
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&outcome)
            }
            methods::MOVE_QUEUED_MESSAGE => {
                let p: chat_queue::QueuedMessageParams = parse_params(params)?;
                let changed = self
                    .doc_host
                    .move_queued_message(&p.chat_id, &p.id, p.to_index)
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&chat_queue::Changed { changed })
            }
            methods::REMOVE_QUEUED_MESSAGE => {
                let p: chat_queue::QueuedMessageParams = parse_params(params)?;
                let removed = self
                    .doc_host
                    .remove_queued_message(&p.chat_id, &p.id)
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&chat_queue::Removed { removed })
            }
            methods::SEND_QUEUED_MESSAGE_NOW | methods::STEER_QUEUED_MESSAGE_NOW => {
                let p: chat_queue::QueuedMessageParams = parse_params(params)?;
                let sent = self
                    .doc_host
                    .send_queued_now(&p.chat_id, &p.id)
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&chat_queue::Sent {
                    sent,
                    command_id: None,
                    durably_admitted: None,
                })
            }
            methods::PROBE_SYNC => {
                // Focus probes remain cheap. An explicit Retry may also allow
                // one fresh, shared auth attempt before its cooldown expires.
                if params.get("retry").and_then(serde_json::Value::as_bool) == Some(true)
                    && let Some(auth) = &self.auth
                {
                    auth.retry_refresh();
                }
                self.workspace.probe();
                self.doc_host.probe_open_chats();
                self.doc_host.probe_edge_reachability();
                RpcReply::value(&serde_json::json!({}))
            }
            methods::SYNC_STATUS => {
                fn room_json(s: &zuse_sync::RoomStatsSnapshot) -> serde_json::Value {
                    serde_json::json!({
                        "connected": s.connected,
                        "synced": s.synced,
                        "lastPushedMs": s.last_pushed_ms,
                        "lastAckMs": s.last_ack_ms,
                        "rejoins": s.rejoins,
                        "probes": s.probes,
                        "fullResyncs": s.full_resyncs,
                        "disconnects": s.disconnects,
                        "rejected": s.rejected,
                    })
                }
                fn chat2_json(s: &zuse_sync::ChatStatsSnapshot) -> serde_json::Value {
                    serde_json::json!({
                        "connected": s.connected,
                        "cursor": s.cursor,
                        "headSeq": s.head_seq,
                        "seqFloor": s.seq_floor,
                        "checkpointSeq": s.checkpoint_seq,
                        "checkpointSize": s.checkpoint_size,
                        "rowCount": s.row_count,
                        "rowBytes": s.row_bytes,
                        "pendingPushes": s.pending_pushes,
                        "rejoins": s.rejoins,
                        "disconnects": s.disconnects,
                        "rejected": s.rejected,
                        "serverResets": s.server_resets,
                    })
                }
                let workspace = self.workspace.sync_status();
                let chats: Vec<serde_json::Value> = self
                    .doc_host
                    .sync_statuses()
                    .iter()
                    .map(|(chat_id, room)| {
                        serde_json::json!({
                            "chatId": chat_id,
                            "room": room.as_ref().map(chat2_json),
                            "state": self.doc_host.chat_sync_state(chat_id),
                        })
                    })
                    .collect();
                RpcReply::value(&serde_json::json!({
                    "deviceId": self.doc_host.device_id(),
                    "nowMs": crate::now_ms(),
                    "workspace": workspace.as_ref().map(room_json),
                    "chats": chats,
                    "resources": self.doc_host.sync_resources(),
                }))
            }
            methods::WATCH_CONNECTIVITY => Ok(RpcReply::Stream(watch_stream(
                self.doc_host.watch_connectivity(),
            ))),
            methods::WATCH_TRANSFERS => Ok(RpcReply::Stream(watch_stream(
                self.doc_host.watch_transfers(),
            ))),
            methods::WATCH_PREVIEWS => {
                let p: zuse_protocol::WatchPreviewsParams = parse_params(params)?;
                if self
                    .workspace
                    .chat(&p.chat_id)
                    .map_err(|e| RpcError::Failed(e.to_string()))?
                    .is_none()
                {
                    return Err(RpcError::Failed("Project session not found".into()));
                }
                let previews = self
                    .previews
                    .as_ref()
                    .ok_or_else(|| RpcError::Failed("Preview discovery unavailable".into()))?;
                let catalog = previews.catalog().clone();
                let changes = catalog.subscribe();
                let chats = self.workspace.watch_chats();
                let workspace = self.workspace.clone();
                // This subscription stays on the viewing device. A remote chat
                // selects advertised services, but its URL uses our local proxy.
                let stream = futures::stream::unfold(
                    (changes, chats, true, workspace, catalog, p.chat_id),
                    |(mut changes, mut chats, first, workspace, catalog, chat_id)| async move {
                        if !first {
                            tokio::select! {
                                result = changes.changed() => { if result.is_err() { return None; } }
                                result = chats.changed() => { if result.is_err() { return None; } }
                            }
                        }
                        let mut snapshot = changes.borrow_and_update().clone();
                        chats.borrow_and_update();
                        let chat = workspace.chat(&chat_id).ok().flatten();
                        let device = chat
                            .as_ref()
                            .map(|c| c.device_id.clone())
                            .unwrap_or_default();
                        snapshot.remote = device != catalog.device_id();
                        let cwd = chat.and_then(|c| c.cwd);
                        let cwd = cwd.map(|cwd| {
                            if snapshot.remote {
                                std::path::PathBuf::from(cwd)
                            } else {
                                std::path::PathBuf::from(&cwd)
                                    .canonicalize()
                                    .unwrap_or_else(|_| cwd.into())
                            }
                        });
                        snapshot.project_name = cwd
                            .as_ref()
                            .and_then(|p| p.file_name())
                            .map(|s| s.to_string_lossy().into_owned());
                        snapshot.services.retain(|service| {
                            service.device_id == device
                                && cwd.as_ref().is_some_and(|cwd| {
                                    cwd == std::path::Path::new(&service.project_cwd)
                                })
                        });
                        let value = serde_json::to_value(snapshot).ok()?;
                        Some((value, (changes, chats, false, workspace, catalog, chat_id)))
                    },
                );
                Ok(RpcReply::Stream(Box::pin(stream)))
            }
            methods::OPEN_PORT_TUNNEL | methods::WRITE_PORT_TUNNEL => {
                self.port_tunnel_rpc(method, params).await
            }
            methods::WATCH_CHAT_CONFIG => {
                let p: ChatParams = parse_params(params)?;
                let chat = self
                    .workspace
                    .chat(&p.chat_id)
                    .map_err(|error| RpcError::Failed(error.to_string()))?
                    .ok_or_else(|| {
                        RpcError::Failed("Chat is unavailable on this computer".into())
                    })?;
                if chat.device_id != self.doc_host.device_id() {
                    return Err(RpcError::Failed(
                        "Chat has moved to another computer".into(),
                    ));
                }
                Ok(RpcReply::Stream(chat_config_stream(
                    self.workspace.clone(),
                    p.chat_id,
                )))
            }
            methods::WATCH_CHATS => {
                let rx = self.workspace.watch_chats();
                if params["delta"] == true {
                    Ok(RpcReply::TypedStream(list_watch::stream(rx, |row| &row.id)))
                } else {
                    Ok(RpcReply::Stream(watch_stream(rx)))
                }
            }
            methods::WATCH_SIDEBAR_PREFERENCES => Ok(RpcReply::Stream(watch_stream(
                self.workspace.watch_sidebar_preferences(),
            ))),
            methods::WATCH_DEVICES => {
                let rx = self.workspace.watch_devices();
                if params["delta"] == true {
                    Ok(RpcReply::TypedStream(list_watch::stream(rx, |row| &row.id)))
                } else {
                    Ok(RpcReply::Stream(watch_stream(rx)))
                }
            }
            methods::WATCH_SPACES => {
                let rx = self.workspace.watch_spaces();
                if params["delta"] == true {
                    Ok(RpcReply::TypedStream(list_watch::stream(rx, |row| &row.id)))
                } else {
                    Ok(RpcReply::Stream(watch_stream(rx)))
                }
            }
            methods::WATCH_SESSIONS => {
                // Local live statuses merged with remote devices' workspace rows.
                let merged = self
                    .workspace
                    .merged_sessions_watch(self.sessions.watch_sessions());
                if params["delta"] == true {
                    Ok(RpcReply::TypedStream(list_watch::stream(merged, |row| {
                        &row.chat_id
                    })))
                } else {
                    Ok(RpcReply::Stream(watch_stream(merged)))
                }
            }
            methods::LOCAL_DEVICE => {
                let profile_id = &self.engine_info.profile_id;
                RpcReply::value(
                    &serde_json::json!({ "deviceId": self.doc_host.device_id(),"profileId":profile_id,"workspaceScope":self.engine_info.workspace_scope }),
                )
            }
            methods::DISCOVER_LOCAL_MCP_SERVERS => {
                let home = std::env::var_os("HOME")
                    .map(std::path::PathBuf::from)
                    .ok_or_else(|| RpcError::Failed("home directory unavailable".into()))?;
                let servers =
                    tokio::task::spawn_blocking(move || crate::local_mcp::discover(&home))
                        .await
                        .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&serde_json::json!({ "servers": servers }))
            }
            methods::UPDATE_STATUS => Ok(RpcReply::Stream(watch_stream(self.updater()?.watch()))),
            methods::APPLY_UPDATE => {
                let version = self
                    .updater()?
                    .apply()
                    .await
                    .map_err(|e| RpcError::Failed(format!("{e:#}")))?;
                RpcReply::value(&serde_json::json!({ "ok": true, "version": version }))
            }
            methods::WATCH_HARNESS_UPDATES => Ok(RpcReply::Stream(watch_stream(
                self.harness_updates()?.watch(),
            ))),
            methods::CHECK_HARNESS_UPDATES => {
                let p: HarnessUpdateParams = parse_params(params)?;
                let coordinator = self.harness_updates()?.clone();
                // Provider checks are engine-owned once accepted. If a
                // Settings view closes or a relay drops, the request future
                // may disappear; detaching the work prevents a permanent
                // `Checking` status and still publishes the result by watch.
                let statuses = tokio::spawn(async move {
                    if let Some(harness) = p.harness {
                        coordinator.check_one(harness).await?;
                    } else {
                        coordinator.check_all().await;
                    }
                    Ok::<_, String>(coordinator.snapshot())
                })
                .await
                .map_err(|error| {
                    RpcError::Failed(format!("agent update check task failed: {error}"))
                })?
                .map_err(RpcError::Failed)?;
                RpcReply::value(&statuses)
            }
            methods::APPLY_HARNESS_UPDATE => {
                let p: HarnessUpdateParams = parse_params(params)?;
                let harness = p
                    .harness
                    .ok_or_else(|| RpcError::BadParams("harness is required".into()))?;
                let version = self
                    .harness_updates()?
                    .apply(harness)
                    .await
                    .map_err(RpcError::Failed)?;
                RpcReply::value(&serde_json::json!({ "ok": true, "version": version }))
            }
            methods::CANCEL_HARNESS_UPDATE => {
                let p: HarnessUpdateParams = parse_params(params)?;
                let harness = p
                    .harness
                    .ok_or_else(|| RpcError::BadParams("harness is required".into()))?;
                RpcReply::value(&serde_json::json!({
                    "cancelled": self.harness_updates()?.cancel(harness),
                }))
            }
            methods::DISMISS_HARNESS_UPDATE => {
                let p: DismissHarnessUpdateParams = parse_params(params)?;
                RpcReply::value(&self.harness_updates()?.dismiss(p.harness, p.version))
            }
            methods::SET_HARNESS_UPDATE_POLICY => {
                let p: SetHarnessUpdatePolicyParams = parse_params(params)?;
                RpcReply::value(&self.harness_updates()?.set_policy(p.harness, p.policy))
            }
            methods::MUTATE => {
                let p: MutateParams = parse_params(params)?;
                if let MutateParams::SetChatArchived { chat_id, archived } = &p {
                    let outcome = self.archive_chat(chat_id, *archived).await?;
                    return RpcReply::value(&serde_json::json!({"ok":true,"archive":outcome}));
                }
                if let MutateParams::ChangeAttention { change } = &p
                    && let zuse_protocol::AttentionTarget::CloudWorkspace { workspace_id } =
                        &change.target
                {
                    self.confirm_cloud_workspace(workspace_id).await?;
                }
                if let MutateParams::ForceDeleteChat { chat_id } = &p {
                    self.force_delete_chat(chat_id).await?;
                    return RpcReply::value(&serde_json::json!({"ok":true}));
                }
                let sidebar_pins = matches!(
                    &p,
                    MutateParams::ChangeSidebarPin { .. } | MutateParams::ChangeAttention { .. }
                );
                self.mutate(p)?;
                if sidebar_pins {
                    return RpcReply::value(&serde_json::json!({
                        "ok": true, "sidebarPreferences": self.workspace.sidebar_preferences_snapshot(),
                    }));
                }
                RpcReply::value(&serde_json::json!({ "ok": true }))
            }
            methods::WATCH_CHECKOUT_DIFFS => {
                if let Some(id) = params["chatId"].as_str() {
                    return Ok(self.watch_archive_review(id.to_owned()));
                }
                let diffs = if params["summaryOnly"].as_bool().unwrap_or(false) {
                    self.diff_sync.watch_diff_summaries()
                } else {
                    self.diff_sync.watch_diffs()
                };
                Ok(RpcReply::Stream(watch_stream(diffs)))
            }
            methods::WATCH_WORKSPACE_GIT_STATUS => {
                let request: zuse_protocol::WatchWorkspaceFilesRequest = parse_params(params)?;
                let workspace = self.workspace_files.resolve_target(&request.target).await?;
                let rx = self.diff_sync.watch_git_statuses();
                // Only this authorized checkout crosses the connection. None means
                // unavailable, including plain folders and initial/restarting engines.
                let stream = futures::stream::unfold(
                    (rx, workspace.checkout_id, None, false),
                    |(mut rx, checkout_id, mut previous, mut emitted)| async move {
                        loop {
                            if emitted {
                                rx.changed().await.ok()?;
                            }
                            let next = rx
                                .borrow_and_update()
                                .iter()
                                .find(|s| s.checkout_id == checkout_id)
                                .cloned();
                            if !emitted || previous != next {
                                emitted = true;
                                previous = next.clone();
                                let value =
                                    serde_json::to_value(zuse_protocol::WorkspaceGitStatusFrame {
                                        status: next,
                                    })
                                    .ok()?;
                                return Some((value, (rx, checkout_id, previous, emitted)));
                            }
                        }
                    },
                );
                Ok(RpcReply::Stream(stream.boxed()))
            }
            methods::WATCH_CHECKOUT_CHANGE_REQUEST => {
                let p: CheckoutChangeRequestParams = parse_params(params)?;
                let cwd = self.change_request_root(&p.cwd).await?;
                let stream = self
                    .change_requests
                    .watch_for_branch(&cwd, p.branch.as_deref())
                    .await
                    .map_err(|error| RpcError::Failed(error.to_string()))?
                    .filter_map(|status| async move { serde_json::to_value(status).ok() });
                Ok(RpcReply::Stream(stream.boxed()))
            }
            methods::GET_CHANGE_REQUEST_REPOSITORY => {
                #[derive(Deserialize)]
                struct P {
                    cwd: String,
                    #[serde(default)]
                    repository: Option<String>,
                }
                let p: P = parse_params(params)?;
                // Only a chat or project checkout on this device: a caller
                // never probes arbitrary directories for their remotes.
                let cwd = self.change_request_root(&p.cwd).await?;
                let cwd = cwd.as_path();
                let resolver = crate::source_control::ChangeRequestResolver::new()
                    .with_github(self.github.clone());
                let repository = match p.repository {
                    Some(repository) => {
                        resolver
                            .matching_repository_for_checkout(cwd, &repository, &self.github)
                            .await
                    }
                    None => resolver.repository_for_checkout(cwd).await,
                };
                RpcReply::value(&repository)
            }
            methods::LIST_CHANGE_REQUEST_PAGE => {
                #[derive(Deserialize)]
                struct P {
                    repository: String,
                    #[serde(default)]
                    filter: zuse_protocol::ChangeRequestFilter,
                    #[serde(default)]
                    after: Option<String>,
                    #[serde(default)]
                    refresh: bool,
                    /// Serve the first page's on-disk copy when there is one.
                    #[serde(default)]
                    cached: bool,
                }
                let p: P = parse_params(params)?;
                if !crate::source_control::valid_pr_repository(&p.repository) {
                    return Err(RpcError::BadParams("repository must be owner/repo".into()));
                }
                if p.after
                    .as_deref()
                    .is_some_and(|cursor| !crate::source_control::valid_page_cursor(cursor))
                {
                    return Err(RpcError::BadParams("invalid page cursor".into()));
                }
                let page = self
                    .github
                    .list_page(
                        &p.repository,
                        p.filter,
                        p.after.as_deref(),
                        p.refresh,
                        p.cached,
                    )
                    .await
                    .map_err(change_request_rpc_error)?;
                RpcReply::value(&page)
            }
            methods::GET_GITHUB_APP_STATUS => {
                let status = match self.github.direct_http() {
                    Some(client) => client.credentials().app_sign_in().status().await,
                    None => crate::github_http::GitHubAppStatus {
                        enabled: false,
                        signed_in: false,
                        pending: None,
                        error: None,
                    },
                };
                RpcReply::value(&status)
            }
            methods::START_GITHUB_APP_SIGN_IN => {
                let Some(client) = self.github.direct_http() else {
                    return Err(RpcError::Failed(
                        "Local GitHub App sign-in is unavailable on this host.".into(),
                    ));
                };
                let prompt = client
                    .credentials()
                    .app_sign_in()
                    .start_sign_in()
                    .await
                    .map_err(RpcError::Failed)?;
                RpcReply::value(&prompt)
            }
            methods::CANCEL_GITHUB_APP_SIGN_IN => {
                if let Some(client) = self.github.direct_http() {
                    client.credentials().app_sign_in().cancel_sign_in().await;
                }
                RpcReply::value(&serde_json::json!({ "ok": true }))
            }
            methods::SIGN_OUT_GITHUB_APP => {
                if let Some(client) = self.github.direct_http() {
                    client
                        .credentials()
                        .app_sign_in()
                        .sign_out()
                        .await
                        .map_err(RpcError::Failed)?;
                }
                self.github.invalidate_watches();
                RpcReply::value(&serde_json::json!({ "ok": true }))
            }
            methods::REPORT_BUG => {
                #[derive(Deserialize)]
                struct P {
                    title: String,
                    body: String,
                }
                let p: P = parse_params(params)?;
                let title = p.title.trim();
                if title.is_empty() || title.chars().count() > 200 || p.body.len() > 60_000 {
                    return Err(RpcError::BadParams(
                        "A report needs a title of 1–200 characters and at most 60000 bytes".into(),
                    ));
                }
                let url = self
                    .github
                    .report_bug(title, &p.body)
                    .await
                    .map_err(change_request_rpc_error)?;
                RpcReply::value(&serde_json::json!({ "url": url }))
            }
            methods::POST_CHANGE_REQUEST_COMMENT => {
                #[derive(Deserialize)]
                struct P {
                    url: String,
                    body: String,
                }
                let p: P = parse_params(params)?;
                if p.body.trim().is_empty() || p.body.len() > 60_000 {
                    return Err(RpcError::BadParams(
                        "Comment must contain 1–60000 bytes".into(),
                    ));
                }
                let comment = self
                    .github
                    .post_comment(&p.url, &p.body)
                    .await
                    .map_err(change_request_rpc_error)?;
                RpcReply::value(&comment)
            }
            methods::UPDATE_CHANGE_REQUEST | methods::UPDATE_CHANGE_REQUEST_AT_HEAD => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct P {
                    url: String,
                    update: zuse_protocol::ChangeRequestUpdate,
                    head_ref_oid: Option<String>,
                }
                let p: P = parse_params(params)?;
                if method == methods::UPDATE_CHANGE_REQUEST_AT_HEAD && p.head_ref_oid.is_none() {
                    return Err(RpcError::Failed(
                        "Refresh the pull request before merging.".into(),
                    ));
                }
                let refusal = self
                    .github
                    .update_pull_request_at_head(&p.url, p.update, p.head_ref_oid.as_deref())
                    .await
                    .map_err(change_request_rpc_error)?;
                RpcReply::value(&serde_json::json!({ "refusal": refusal }))
            }
            methods::OBSERVE_PR_WATCH => {
                let request: zuse_protocol::pr_watch::PrWatchRequest = parse_params(params)?;
                let watches = self
                    .pr_watches
                    .as_ref()
                    .ok_or_else(|| RpcError::Failed("CI watcher unavailable".into()))?;
                RpcReply::value(
                    &watches
                        .observe(request)
                        .map_err(|e| RpcError::Failed(e.to_string()))?,
                )
            }
            methods::SET_PR_WATCH => {
                let request: zuse_protocol::pr_watch::SetPrWatchRequest = parse_params(params)?;
                let watches = self
                    .pr_watches
                    .as_ref()
                    .ok_or_else(|| RpcError::Failed("CI watcher unavailable".into()))?;
                RpcReply::value(
                    &watches
                        .set(request)
                        .map_err(|e| RpcError::Failed(e.to_string()))?,
                )
            }
            methods::GET_PR_WATCH_DEFAULTS => {
                let watches = self
                    .pr_watches
                    .as_ref()
                    .ok_or_else(|| RpcError::Failed("CI watcher unavailable".into()))?;
                RpcReply::value(&watches.defaults())
            }
            methods::SET_PR_WATCH_DEFAULTS => {
                let defaults: zuse_protocol::pr_watch::PrWatchDefaults = parse_params(params)?;
                let watches = self
                    .pr_watches
                    .as_ref()
                    .ok_or_else(|| RpcError::Failed("CI watcher unavailable".into()))?;
                RpcReply::value(
                    &watches
                        .set_defaults(defaults)
                        .map_err(|e| RpcError::Failed(e.to_string()))?,
                )
            }
            methods::GET_GIT_DEFAULTS => RpcReply::value(&self.repos.git_defaults()),
            methods::SET_GIT_DEFAULTS => {
                let defaults: zuse_protocol::pull_request_settings::GitDefaults =
                    parse_params(params)?;
                let saved = self
                    .repos
                    .set_git_defaults(defaults)
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                // Open Git panels carry how a pull request opens.
                self.source_control_refresh.invalidate("worktree:");
                RpcReply::value(&saved)
            }
            methods::WATCH_PULL_REQUEST_LINKS => {
                let links = self.pull_request_links.as_ref().ok_or_else(|| {
                    RpcError::Failed("Pull request links are unavailable here.".into())
                })?;
                Ok(RpcReply::Stream(watch_stream(links.subscribe())))
            }
            methods::WATCH_PULL_REQUEST_FLOWS => Ok(RpcReply::Stream(watch_stream(
                self.pull_request_work()?.subscribe(),
            ))),
            methods::WATCH_PULL_REQUEST_REVIEW => {
                let request: zuse_protocol::pull_request_review::PullRequestReviewRequest =
                    parse_params(params)?;
                let updates = self
                    .pull_request_reviews()?
                    .subscribe(&request.url)
                    .map_err(|error| RpcError::Failed(error.to_string()))?;
                Ok(RpcReply::Stream(watch_stream(updates)))
            }
            methods::WATCH_PR_WATCHES => {
                let watches = self
                    .pr_watches
                    .as_ref()
                    .ok_or_else(|| RpcError::Failed("CI watcher unavailable".into()))?;
                Ok(RpcReply::Stream(watch_stream(watches.subscribe())))
            }
            methods::WATCH_CHANGE_REQUEST => {
                #[derive(Deserialize)]
                struct P {
                    url: String,
                }
                let p: P = parse_params(params)?;
                self.change_requests.invalidate();
                let rx = self
                    .github
                    .watch_detail(&p.url)
                    .await
                    .map_err(change_request_rpc_error)?;
                Ok(RpcReply::Stream(watch_stream(rx)))
            }
            methods::GET_CHANGE_REQUEST | methods::GET_CHANGE_REQUEST_DIFF => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct P {
                    url: String,
                    #[serde(default)]
                    summary: bool,
                    #[serde(default)]
                    refresh: bool,
                    #[serde(default)]
                    head_ref_oid: Option<String>,
                    #[serde(default)]
                    base_ref_oid: Option<String>,
                    #[serde(default)]
                    commit_oid: Option<String>,
                }
                let p: P = parse_params(params)?;
                // Summary refreshes use their own scoped cache. Background sidebar
                // reads must not wake every foreground source-control watcher.
                let summary = p.summary && method == methods::GET_CHANGE_REQUEST;
                if p.refresh && !summary {
                    self.github.invalidate_watches();
                }
                let value = if method == methods::GET_CHANGE_REQUEST_DIFF && p.commit_oid.is_some()
                {
                    self.github
                        .commit_diff_request(&p.url, p.commit_oid.as_deref().unwrap(), p.refresh)
                        .await
                        .map_err(change_request_rpc_error)?
                } else if summary {
                    self.github
                        .summary_request(&p.url, p.refresh)
                        .await
                        .map_err(change_request_rpc_error)?
                } else {
                    self.github
                        .detail_request(
                            &p.url,
                            method == methods::GET_CHANGE_REQUEST_DIFF,
                            p.refresh,
                            p.head_ref_oid.as_deref(),
                            p.base_ref_oid.as_deref(),
                        )
                        .await
                        .map_err(change_request_rpc_error)?
                };
                RpcReply::value(&value)
            }
            // One-shot scoped capture for the Changes pane: `branch` diffs the
            // working tree against merge-base(baseRef, HEAD); `turn` diffs the
            // turn-start tree snapshot against the current tree; anything else
            // is the plain working-tree capture.
            methods::GET_CHECKOUT_DIFF => {
                // Keep the scoped-diff future off the dispatcher's stack. The
                // per-commit path adds another nested git-capture future.
                Box::pin(async move {
                    #[derive(Deserialize)]
                    #[serde(rename_all = "camelCase")]
                    struct P {
                        cwd: String,
                        #[serde(default)]
                        mode: String,
                        base_ref: Option<String>,
                        chat_id: Option<String>,
                        commit_sha: Option<String>,
                    }
                    let mut p: P = parse_params(params)?;
                    p.cwd = crate::repos::resolve_chat_cwd(&p.cwd, &self.repos.scratch_root())
                        .map_err(RpcError::Failed)?;
                    if let Some((chat, record)) =
                        self.archived_review(p.chat_id.as_deref(), &p.cwd)?
                    {
                        let diff = self
                            .archives
                            .review_diff(
                                &chat,
                                &record,
                                &p.mode,
                                p.base_ref.as_deref(),
                                p.commit_sha.as_deref(),
                                (p.mode == "turn")
                                    .then(|| self.diff_sync.turn_snapshot(&chat.id))
                                    .flatten()
                                    .as_ref(),
                            )
                            .await
                            .map_err(|err| RpcError::Failed(err.to_string()))?;
                        return RpcReply::value(&diff);
                    }
                    let identity = self
                        .repos
                        .checkout_identity(std::path::Path::new(&p.cwd))
                        .await
                        .map_err(|e| RpcError::Failed(e.to_string()))?;
                    let root = identity.root.as_path();
                    let snapshot = match p.mode.as_str() {
                        "branch" => {
                            let base_ref = p
                                .base_ref
                                .as_deref()
                                .ok_or_else(|| RpcError::Failed("baseRef required".into()))?;
                            let base = self
                                .repos
                                .fork_point(root, base_ref)
                                .await
                                .map_err(|e| RpcError::Failed(e.to_string()))?;
                            crate::diff_sync::capture_diff_against(&self.repos, root, Some(&base))
                                .await
                        }
                        // One commit's own changes (History → per-commit tab):
                        // parent (or the empty tree) vs the commit itself.
                        "commit" => {
                            let sha = p
                                .commit_sha
                                .as_deref()
                                .ok_or_else(|| RpcError::Failed("commitSha required".into()))?;
                            crate::diff_sync::capture_commit_diff(&self.repos, root, sha).await
                        }
                        "turn" => {
                            let chat_id = p
                                .chat_id
                                .as_deref()
                                .ok_or_else(|| RpcError::Failed("chatId required".into()))?;
                            let snapshot = self
                                .diff_sync
                                .turn_snapshot(chat_id)
                                .filter(|s| s.root == identity.root)
                                .ok_or_else(|| RpcError::Failed("no turn recorded".into()))?;
                            crate::diff_sync::capture_turn_diff(&self.repos, root, &snapshot.tree)
                                .await
                        }
                        "staged" | "unstaged" => {
                            crate::diff_sync::capture_scoped_diff(&self.repos, root, None, &p.mode)
                                .await
                        }
                        _ => crate::diff_sync::capture_diff(&self.repos, root).await,
                    }
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                    RpcReply::value(&zuse_protocol::CheckoutDiff {
                        checkout_id: identity.id,
                        device_id: self.doc_host.device_id().to_string(),
                        cwd: identity.root.to_string_lossy().to_string(),
                        branch: Some(snapshot.branch),
                        patch: snapshot.patch,
                        files: snapshot.files,
                        additions: snapshot.additions,
                        deletions: snapshot.deletions,
                        truncated: snapshot.truncated,
                        checksum: snapshot.checksum,
                        updated_at: chrono::Utc::now(),
                    })
                })
                .await
            }
            methods::DISCARD_WORKING_TREE => {
                // This destructive branch performs several nested filesystem
                // futures. Box it so unrelated RPC calls do not inherit that
                // state in the already-large dispatcher stack frame.
                Box::pin(async move {
                    let p: DiscardWorkingTreeParams = parse_params(params)?;
                    let chat = self
                        .workspace
                        .chat(&p.chat_id)
                        .map_err(|e| RpcError::Failed(e.to_string()))?
                        .ok_or_else(|| RpcError::Failed("chat not found".into()))?;
                    if chat.device_id != self.doc_host.device_id() {
                        return Err(RpcError::Failed("chat is not hosted by this device".into()));
                    }
                    let cwd = chat
                        .cwd
                        .as_deref()
                        .ok_or_else(|| RpcError::Failed("chat has no checkout".into()))?;
                    let identity = self
                        .repos
                        .checkout_identity(std::path::Path::new(cwd))
                        .await
                        .map_err(|e| RpcError::Failed(e.to_string()))?;
                    if identity.id != p.checkout_id {
                        return Err(RpcError::Failed(
                            "chat checkout changed since the confirmation was opened".into(),
                        ));
                    }

                    // Refuse the mutation when any local chat on this exact
                    // checkout has a live run. We never interrupt an agent as a
                    // side effect of discarding files.
                    let chats = self.workspace.watch_chats().borrow().clone();
                    for candidate in chats {
                        if candidate.device_id != self.doc_host.device_id() {
                            continue;
                        }
                        let same_checkout =
                            if candidate.checkout_id.as_deref() == Some(identity.id.as_str()) {
                                true
                            } else if let Some(candidate_cwd) = candidate.cwd.as_deref() {
                                self.repos
                                    .checkout_identity(std::path::Path::new(candidate_cwd))
                                    .await
                                    .is_ok_and(|candidate_identity| {
                                        candidate_identity.id == identity.id
                                    })
                            } else {
                                false
                            };
                        if same_checkout
                            && self
                                .sessions
                                .session_status(&candidate.id)
                                .is_some_and(|session| {
                                    matches!(
                                        session.status,
                                        zuse_protocol::SessionStatus::Working
                                            | zuse_protocol::SessionStatus::AwaitingInput
                                    )
                                })
                        {
                            return Err(RpcError::Failed(
                                "an agent is active in this working tree".into(),
                            ));
                        }
                    }

                    let snapshot = self
                        .diff_sync
                        .discard_working_tree(&identity, &p.expected_checksum)
                        .await
                        .map_err(|e| RpcError::Failed(e.to_string()))?;
                    RpcReply::value(&serde_json::json!({
                        "ok": true,
                        "checksum": snapshot.checksum,
                    }))
                })
                .await
            }
            methods::GET_CHECKOUT_FILE_DIFF_TEXT => {
                // This branch contains several large nested async futures. Keep it
                // behind an allocation so every unrelated RPC does not carry that
                // state in `EngineRpc::handle`'s stack frame.
                Box::pin(async move {
                    let mut p: zuse_protocol::GetCheckoutFileDiffTextRequest =
                        parse_params(params)?;
                    p.cwd = crate::repos::resolve_chat_cwd(&p.cwd, &self.repos.scratch_root())
                        .map_err(RpcError::Failed)?;
                    if let Some((chat, record)) =
                        self.archived_review(p.chat_id.as_deref(), &p.cwd)?
                    {
                        let pair = self
                            .archives
                            .review_file(
                                &chat,
                                &record,
                                &p,
                                (p.mode == "turn")
                                    .then(|| self.diff_sync.turn_snapshot(&chat.id))
                                    .flatten()
                                    .as_ref(),
                            )
                            .await
                            .map_err(|err| RpcError::Failed(err.to_string()))?;
                        return RpcReply::value(&pair);
                    }
                    let identity =
                        Box::pin(self.repos.checkout_identity(std::path::Path::new(&p.cwd)))
                            .await
                            .map_err(|error| RpcError::Failed(error.to_string()))?;
                    if identity.id != p.checkout_id {
                        return Err(RpcError::Failed("checkoutId does not match cwd".into()));
                    }
                    let root = identity.root.as_path();
                    // A turn's base tree lives in the snapshot's own object
                    // store, so the snapshot rides along with its sha.
                    let mut turn_snapshot = None;
                    let (snapshot, base, target) = match p.mode.as_str() {
                        "branch" => {
                            let base_ref = p
                                .base_ref
                                .as_deref()
                                .ok_or_else(|| RpcError::Failed("baseRef required".into()))?;
                            let base = Box::pin(self.repos.fork_point(root, base_ref))
                                .await
                                .map_err(|error| RpcError::Failed(error.to_string()))?;
                            let snapshot = Box::pin(crate::diff_sync::capture_diff_against(
                                &self.repos,
                                root,
                                Some(&base),
                            ))
                            .await
                            .map_err(|error| RpcError::Failed(error.to_string()))?;
                            (snapshot, base, None)
                        }
                        "commit" => {
                            let sha = p
                                .commit_sha
                                .as_deref()
                                .ok_or_else(|| RpcError::Failed("commitSha required".into()))?;
                            let base =
                                Box::pin(crate::diff_sync::commit_diff_base(root, sha)).await;
                            let snapshot = Box::pin(crate::diff_sync::capture_commit_diff(
                                &self.repos,
                                root,
                                sha,
                            ))
                            .await
                            .map_err(|error| RpcError::Failed(error.to_string()))?;
                            (snapshot, base, Some(sha.to_string()))
                        }
                        "turn" => {
                            let chat_id = p
                                .chat_id
                                .as_deref()
                                .ok_or_else(|| RpcError::Failed("chatId required".into()))?;
                            let turn = self
                                .diff_sync
                                .turn_snapshot(chat_id)
                                .filter(|snapshot| snapshot.root == identity.root)
                                .ok_or_else(|| RpcError::Failed("no turn recorded".into()))?;
                            let snapshot = Box::pin(crate::diff_sync::capture_turn_diff(
                                &self.repos,
                                root,
                                &turn.tree,
                            ))
                            .await
                            .map_err(|error| RpcError::Failed(error.to_string()))?;
                            let base = turn.tree.tree().to_string();
                            turn_snapshot = Some(turn.tree);
                            (snapshot, base, None)
                        }
                        _ => {
                            let base = Box::pin(crate::diff_sync::working_diff_base(root))
                                .await
                                .map_err(|error| RpcError::Failed(error.to_string()))?;
                            let snapshot =
                                Box::pin(crate::diff_sync::capture_diff(&self.repos, root))
                                    .await
                                    .map_err(|error| RpcError::Failed(error.to_string()))?;
                            (snapshot, base, None)
                        }
                    };
                    let stale = || zuse_protocol::CheckoutFileDiffText {
                        diff_checksum: p.diff_checksum.clone(),
                        old_text: None,
                        new_text: None,
                        old_content_hash: None,
                        new_content_hash: None,
                        binary: false,
                        truncated: false,
                        stale: true,
                    };
                    if snapshot.checksum != p.diff_checksum {
                        return RpcReply::value(&stale());
                    }
                    let file = snapshot
                        .files
                        .iter()
                        .find(|file| file.path == p.path)
                        .ok_or_else(|| {
                            RpcError::Failed("path is not part of diff snapshot".into())
                        })?;
                    let pair = Box::pin(crate::diff_sync::read_diff_file_text_at(
                        root,
                        &base,
                        turn_snapshot.as_ref(),
                        target.as_deref(),
                        file,
                    ))
                    .await
                    .map_err(|error| RpcError::Failed(error.to_string()))?;
                    let current = match p.mode.as_str() {
                        "branch" => {
                            Box::pin(crate::diff_sync::capture_diff_against(
                                &self.repos,
                                root,
                                Some(&base),
                            ))
                            .await
                        }
                        "turn" => match turn_snapshot.as_ref() {
                            Some(turn) => {
                                Box::pin(crate::diff_sync::capture_turn_diff(
                                    &self.repos,
                                    root,
                                    turn,
                                ))
                                .await
                            }
                            None => Err(crate::EngineError::Other("no turn recorded".into())),
                        },
                        "commit" => {
                            let sha = p
                                .commit_sha
                                .as_deref()
                                .ok_or_else(|| RpcError::Failed("commitSha required".into()))?;
                            Box::pin(crate::diff_sync::capture_commit_diff(
                                &self.repos,
                                root,
                                sha,
                            ))
                            .await
                        }
                        _ => Box::pin(crate::diff_sync::capture_diff(&self.repos, root)).await,
                    }
                    .map_err(|error| RpcError::Failed(error.to_string()))?;
                    if current.checksum != p.diff_checksum {
                        return RpcReply::value(&stale());
                    }
                    RpcReply::value(&zuse_protocol::CheckoutFileDiffText {
                        diff_checksum: p.diff_checksum,
                        old_text: pair.old_text,
                        new_text: pair.new_text,
                        old_content_hash: pair.old_content_hash,
                        new_content_hash: pair.new_content_hash,
                        binary: pair.binary,
                        truncated: pair.truncated,
                        stale: false,
                    })
                })
                .await
            }
            methods::LIST_REPOS => RpcReply::value(&self.repos.list().await),
            methods::ADD_REPO => {
                #[derive(Deserialize)]
                struct P {
                    path: String,
                }
                let p: P = parse_params(params)?;
                let repo = self
                    .repos
                    .add(&p.path)
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&repo)
            }
            methods::CLONE_REPO => {
                #[derive(Deserialize)]
                struct P {
                    url: String,
                }
                let p: P = parse_params(params)?;
                let repo = self
                    .repos
                    .clone_repo(&p.url)
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&repo)
            }
            methods::CREATE_REPO => {
                #[derive(Deserialize)]
                struct P {
                    name: String,
                }
                let p: P = parse_params(params)?;
                let repo = self
                    .repos
                    .create(&p.name)
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&repo)
            }
            methods::LIST_BRANCHES => {
                let chat_id = params["chatId"].as_str().map(str::to_owned);
                let mut p: RepoPathParams = parse_params(params)?;
                if let Some((_, record)) = self.archived_review(chat_id.as_deref(), &p.repo_path)? {
                    p.repo_path = record.repo.to_string_lossy().into_owned();
                }
                let branches = self
                    .repos
                    .branches(std::path::Path::new(&p.repo_path))
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&branches)
            }
            methods::LIST_REFS => {
                let p: RepoPathParams = parse_params(params)?;
                let refs = self
                    .repos
                    .refs(std::path::Path::new(&p.repo_path))
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&refs)
            }
            methods::LIST_GIT_HISTORY => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct P {
                    cwd: String,
                    chat_id: Option<String>,
                    #[serde(default)]
                    cursor: usize,
                    #[serde(default = "default_git_history_limit")]
                    limit: usize,
                }
                fn default_git_history_limit() -> usize {
                    crate::repos::GIT_HISTORY_DEFAULT_LIMIT
                }
                let p: P = parse_params(params)?;
                let archive = self.archived_review(p.chat_id.as_deref(), &p.cwd)?;
                let root = archive
                    .as_ref()
                    .map(|(_, record)| record.repo.as_path())
                    .unwrap_or_else(|| std::path::Path::new(&p.cwd));
                let head = archive.as_ref().map(|(_, record)| record.head.as_str());
                let history = self
                    .repos
                    .history_at(root, p.cursor, p.limit, head)
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&history)
            }
            methods::GET_BRANCH_GRAPH => {
                let mut p: zuse_protocol::branch_graph::BranchGraphRequest = parse_params(params)?;
                if p.fetch {
                    // Compatibility for explicit older callers; cards use local
                    // graphs and repository subscription owns automatic fetches.
                    // Best effort: the local graph is correct without it.
                    let fetched = tokio::time::timeout(
                        std::time::Duration::from_secs(20),
                        self.repos.fetch_all(std::path::Path::new(&p.cwd)),
                    )
                    .await;
                    if !matches!(fetched, Ok(Ok(()))) {
                        tracing::debug!("branch graph continues without a fresh fetch");
                    }
                    self.source_control_refresh.invalidate("worktree:");
                    self.diff_sync.sync_all();
                    p.fetch = false;
                }
                let graph = crate::branch_graph::branch_graph(std::path::Path::new(&p.cwd), &p)
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&graph)
            }
            methods::SEARCH_GIT_HISTORY => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct P {
                    cwd: String,
                    chat_id: Option<String>,
                    query: String,
                    #[serde(default)]
                    cursor: usize,
                    #[serde(default = "default_git_history_search_limit")]
                    limit: usize,
                }
                fn default_git_history_search_limit() -> usize {
                    crate::repos::GIT_HISTORY_DEFAULT_LIMIT
                }
                let p: P = parse_params(params)?;
                let archive = self.archived_review(p.chat_id.as_deref(), &p.cwd)?;
                let root = archive
                    .as_ref()
                    .map(|(_, record)| record.repo.as_path())
                    .unwrap_or_else(|| std::path::Path::new(&p.cwd));
                let head = archive.as_ref().map(|(_, record)| record.head.as_str());
                let history = self
                    .repos
                    .search_history_at(root, &p.query, p.cursor, p.limit, head)
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&history)
            }
            methods::RESOLVE_AVATAR => {
                #[derive(Deserialize)]
                struct P {
                    host: String,
                    login: String,
                }
                let p: P = parse_params(params)?;
                let image = self.repos.avatar_image(&p.host, &p.login).await;
                RpcReply::value(&image.map(|(mime_type, bytes)| {
                    serde_json::json!({
                        "mimeType": mime_type,
                        "data": base64::engine::general_purpose::STANDARD.encode(bytes),
                    })
                }))
            }
            methods::RESOLVE_GIT_AVATARS => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct P {
                    cwd: String,
                    chat_id: Option<String>,
                    authors: Vec<GitAvatarAuthor>,
                    #[serde(default)]
                    cursor: usize,
                    #[serde(default = "default_git_avatar_limit")]
                    limit: usize,
                }
                #[derive(Deserialize)]
                struct GitAvatarAuthor {
                    sha: String,
                    email: String,
                }
                fn default_git_avatar_limit() -> usize {
                    crate::repos::GIT_HISTORY_DEFAULT_LIMIT
                }
                let p: P = parse_params(params)?;
                let archive = self.archived_review(p.chat_id.as_deref(), &p.cwd)?;
                let root = archive
                    .as_ref()
                    .map(|(_, record)| record.repo.as_path())
                    .unwrap_or_else(|| std::path::Path::new(&p.cwd));
                let authors: Vec<_> = p
                    .authors
                    .into_iter()
                    .take(crate::repos::GIT_HISTORY_MAX_LIMIT)
                    .filter(|author| author.sha.len() <= 64 && author.email.len() <= 512)
                    .map(|author| (author.sha, author.email))
                    .collect();
                let avatar_paths = self
                    .repos
                    .history_avatar_urls(root, &authors, p.cursor, p.limit)
                    .await;
                let mut avatars = std::collections::HashMap::new();
                for (email, path) in avatar_paths {
                    if let Ok(bytes) = tokio::fs::read(path).await {
                        avatars.insert(
                            email,
                            base64::engine::general_purpose::STANDARD.encode(bytes),
                        );
                    }
                }
                RpcReply::value(&avatars)
            }
            methods::FETCH_ALL => {
                let chat_id = params["chatId"].as_str().map(str::to_owned);
                let mut p: RepoPathParams = parse_params(params)?;
                if let Some((_, record)) = self.archived_review(chat_id.as_deref(), &p.repo_path)? {
                    p.repo_path = record.repo.to_string_lossy().into_owned();
                }
                self.repos
                    .fetch_all(std::path::Path::new(&p.repo_path))
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                // Remote refs are repository state too. Force the checkout
                // watchers to publish a fresh snapshot instead of waiting for
                // the repair tick (some platforms do not report packed-refs).
                self.source_control_refresh.invalidate("worktree:");
                self.change_requests.invalidate();
                self.diff_sync.sync_all();
                RpcReply::value(&serde_json::json!({ "ok": true }))
            }
            methods::SWITCH_REF => {
                let p: SwitchRefParams = parse_params(params)?;
                let branch = self
                    .repos
                    .switch_ref(std::path::Path::new(&p.repo_path), &p.ref_name)
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                self.source_control_refresh.invalidate("worktree:");
                self.change_requests.invalidate();
                self.diff_sync.sync_all();
                RpcReply::value(&serde_json::json!({ "branch": branch }))
            }
            methods::GET_WORKTREE_SETTINGS => RpcReply::value(&self.repos.worktree_settings()),
            methods::SET_WORKTREE_SETTINGS => {
                let settings: zuse_protocol::WorktreeSettings = parse_params(params)?;
                let status = self
                    .repos
                    .set_worktree_settings(settings)
                    .await
                    .map_err(|error| RpcError::Failed(error.to_string()))?;
                RpcReply::value(&status)
            }
            methods::WATCH_KEEP_AWAKE | methods::SET_KEEP_AWAKE => {
                // A cloud computer answers like an engine that predates this.
                let Some(keep_awake) = &self.keep_awake else {
                    return Err(RpcError::UnknownMethod(method.into()));
                };
                if method == methods::WATCH_KEEP_AWAKE {
                    return Ok(RpcReply::Stream(watch_stream(keep_awake.watch())));
                }
                let request: zuse_protocol::keep_awake::SetKeepAwakeRequest = parse_params(params)?;
                let status = keep_awake
                    .choose(request.when)
                    .map_err(|error| RpcError::Failed(error.to_string()))?;
                RpcReply::value(&status)
            }
            methods::GET_STORAGE_USAGE => RpcReply::value(&self.storage_usage().await?),
            methods::SET_STORAGE_SETTINGS => {
                RpcReply::value(&self.set_storage_settings(parse_params(params)?).await?)
            }
            methods::CLEAR_ARCHIVE_FILES => {
                RpcReply::value(&self.clear_archive_files(parse_params(params)?).await?)
            }
            methods::RUNNING_NOW => self.running_now().await,
            methods::STOP_RUNNING => self.stop_running(parse_params(params)?).await,
            methods::RECENT_ERRORS => self.recent_errors().await,
            methods::GET_TELEMETRY_SETTINGS => self.telemetry_settings(),
            methods::SET_TELEMETRY_SETTINGS => self.set_telemetry(parse_params(params)?),
            methods::TEST_TELEMETRY => self.test_telemetry(parse_params(params)?).await,
            methods::EXAMINE => self.examine(params).await,
            zuse_protocol::project_creation::GITHUB_STATUS => {
                RpcReply::value(&self.github.project_auth_status().await)
            }
            zuse_protocol::project_creation::GITHUB_REPOS => {
                let p: zuse_protocol::project_creation::GithubRepositoriesRequest =
                    parse_params(params)?;
                RpcReply::value(
                    &self
                        .github
                        .project_repositories(p.page)
                        .await
                        .map_err(RpcError::Failed)?,
                )
            }
            zuse_protocol::project_creation::DEFAULT_PARENT => {
                let service = self
                    .project_creation
                    .as_ref()
                    .ok_or_else(|| RpcError::Failed("Project creation unavailable".into()))?;
                RpcReply::value(&service.default_parent().await)
            }
            zuse_protocol::project_creation::START => {
                let p = parse_params(params)?;
                let service = self
                    .project_creation
                    .as_ref()
                    .ok_or_else(|| RpcError::Failed("Project creation unavailable".into()))?;
                let operation = service.start(p).await.map_err(RpcError::Failed)?;
                self.workspace
                    .create_space(
                        &operation.id,
                        &operation.device_id,
                        &operation.destination,
                        Some(operation.request.name.clone()),
                        true,
                    )
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&operation)
            }
            zuse_protocol::project_creation::LIST => {
                let service = self
                    .project_creation
                    .as_ref()
                    .ok_or_else(|| RpcError::Failed("Project creation unavailable".into()))?;
                RpcReply::value(&service.list())
            }
            zuse_protocol::project_creation::WATCH => {
                let service = self
                    .project_creation
                    .as_ref()
                    .ok_or_else(|| RpcError::Failed("Project creation unavailable".into()))?;
                Ok(RpcReply::Stream(watch_stream(service.subscribe())))
            }
            zuse_protocol::project_creation::CANCEL => {
                let p: zuse_protocol::project_creation::ProjectOperationId = parse_params(params)?;
                let service = self
                    .project_creation
                    .as_ref()
                    .ok_or_else(|| RpcError::Failed("Project creation unavailable".into()))?;
                service.cancel(&p.id).map_err(RpcError::Failed)?;
                RpcReply::value(&serde_json::json!({}))
            }
            zuse_protocol::project_creation::RETRY => {
                let p: zuse_protocol::project_creation::ProjectOperationId = parse_params(params)?;
                let service = self
                    .project_creation
                    .as_ref()
                    .ok_or_else(|| RpcError::Failed("Project creation unavailable".into()))?;
                RpcReply::value(&service.retry(&p.id).await.map_err(RpcError::Failed)?)
            }
            methods::LIST_FOLDERS => {
                let p: ListFoldersParams = parse_params(params)?;
                let listing = self
                    .repos
                    .list_folders(p.path)
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&listing)
            }
            methods::INSPECT_FOLDER => {
                let p: InspectFolderParams = parse_params(params)?;
                let inspection = self
                    .repos
                    .inspect_folder(&p.path)
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&inspection)
            }
            methods::SEARCH_HOME_FOLDERS => {
                let request: zuse_protocol::SearchHomeFoldersRequest = parse_params(params)?;
                if request.query.chars().count() > 256 {
                    return Err(RpcError::BadParams(
                        "SearchHomeFolders query must not exceed 256 characters".into(),
                    ));
                }
                let limit = request
                    .limit
                    .map_or(crate::repos::HOME_FOLDER_RESULTS, usize::from)
                    .min(crate::repos::HOME_FOLDER_MAX_RESULTS);
                let result = self
                    .repos
                    .search_home_folders(request.query, limit)
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&result)
            }
            methods::RELEASE_HOME_FOLDER_SEARCH => {
                self.repos.release_home_folder_search();
                RpcReply::value(&serde_json::json!({}))
            }
            methods::CREATE_FOLDER => {
                let p: CreateFolderParams = parse_params(params)?;
                let path = self
                    .repos
                    .create_folder(p.parent, p.name)
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&serde_json::json!({ "path": path }))
            }
            methods::LIST_DRIVES => {
                let drives = self
                    .repos
                    .list_drives()
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&zuse_protocol::DriveListing { drives })
            }
            methods::SEARCH_FILES => {
                let p: FileSearchParams = parse_params(params)?;
                if p.query.chars().count() > 256 {
                    return Err(RpcError::BadParams(
                        "SearchFiles query must not exceed 256 characters".into(),
                    ));
                }
                let matches = tokio::time::timeout(FILE_SEARCH_RPC_TIMEOUT, async {
                    let root = self.file_search_root(&p).await?;
                    let featured_paths = p
                        .chat_id
                        .as_deref()
                        .filter(|_| p.query.is_empty())
                        .map(|chat_id| self.featured_file_paths(chat_id))
                        .unwrap_or_default();
                    self.repos
                        .search_files(root, p.query, featured_paths)
                        .await
                        .map_err(|e| RpcError::Failed(e.to_string()))
                })
                .await
                .map_err(|_| RpcError::Failed("file search timed out".into()))??;
                RpcReply::value(&matches)
            }
            #[cfg(unix)]
            methods::WORKSPACE_SYNC_SNAPSHOT => {
                let request: crate::cloud::mirror::SnapshotRequest = parse_params(params)?;
                let resolved = self
                    .workspace_files
                    .resolve_target(&request.target)
                    .await
                    .map_err(RpcError::from)?;
                let stream = crate::cloud::mirror::snapshot_stream(
                    resolved.root,
                    resolved.checkout_id,
                    request.have,
                )
                .map_err(|error| RpcError::Failed(error.to_string()))?;
                Ok(RpcReply::Stream(stream))
            }
            methods::LIST_WORKSPACE_DIRECTORY => {
                let request: zuse_protocol::ListWorkspaceDirectoryRequest = parse_params(params)?;
                let page = tokio::time::timeout(
                    crate::workspace_files::WORKSPACE_FILE_RPC_TIMEOUT,
                    self.workspace_files.list_directory(request),
                )
                .await
                .map_err(|_| RpcError::Failed("workspace directory listing timed out".into()))?
                .map_err(RpcError::from)?;
                RpcReply::value(&page)
            }
            methods::SEARCH_WORKSPACE_FILES => {
                let request: zuse_protocol::SearchWorkspaceFilesRequest = parse_params(params)?;
                let matches = tokio::time::timeout(
                    crate::workspace_files::WORKSPACE_FILE_RPC_TIMEOUT,
                    self.workspace_files.search(request),
                )
                .await
                .map_err(|_| RpcError::Failed("workspace file search timed out".into()))?
                .map_err(RpcError::from)?;
                RpcReply::value(&matches)
            }
            methods::SEARCH_WORKSPACE_CONTENT => {
                let request: zuse_protocol::SearchWorkspaceContentRequest = parse_params(params)?;
                let result = tokio::time::timeout(
                    crate::workspace_files::WORKSPACE_FILE_RPC_TIMEOUT,
                    self.workspace_files.search_content(request),
                )
                .await
                .map_err(|_| RpcError::Failed("workspace content search timed out".into()))?
                .map_err(RpcError::from)?;
                RpcReply::value(&result)
            }
            methods::SEARCH_MESSAGES => self.search_messages(parse_params(params)?).await,
            methods::WARM_WORKSPACE_SEARCH => {
                let request: zuse_protocol::WarmWorkspaceSearchRequest = parse_params(params)?;
                let result = tokio::time::timeout(
                    crate::workspace_files::WORKSPACE_FILE_RPC_TIMEOUT,
                    self.workspace_files.warm_search(request),
                )
                .await
                .map_err(|_| RpcError::Failed("workspace search warm-up timed out".into()))?
                .map_err(RpcError::from)?;
                RpcReply::value(&result)
            }
            methods::READ_WORKSPACE_IMAGE => {
                let request: zuse_protocol::ReadWorkspaceImageRequest = parse_params(params)?;
                let chunk = tokio::time::timeout(
                    crate::workspace_files::WORKSPACE_FILE_RPC_TIMEOUT,
                    self.workspace_files.read_image(request),
                )
                .await
                .map_err(|_| RpcError::Failed("Workspace image read timed out".into()))?
                .map_err(RpcError::from)?;
                RpcReply::value(&chunk)
            }
            methods::READ_WORKSPACE_FILE_CHUNK => {
                let request: zuse_protocol::ReadWorkspaceFileChunkRequest = parse_params(params)?;
                let chunk = tokio::time::timeout(
                    crate::workspace_files::WORKSPACE_FILE_RPC_TIMEOUT,
                    self.workspace_files.read_file_chunk(request),
                )
                .await
                .map_err(|_| RpcError::Failed("File preview read timed out".into()))?
                .map_err(RpcError::from)?;
                RpcReply::value(&chunk)
            }
            methods::READ_WORKSPACE_FILE => {
                let request: zuse_protocol::ReadWorkspaceFileRequest = parse_params(params)?;
                let file = tokio::time::timeout(
                    crate::workspace_files::WORKSPACE_FILE_RPC_TIMEOUT,
                    self.workspace_files.read_file(request),
                )
                .await
                .map_err(|_| RpcError::Failed("workspace file read timed out".into()))?
                .map_err(RpcError::from)?;
                RpcReply::value(&file)
            }
            methods::DELETE_WORKSPACE_ENTRY => {
                let request: zuse_protocol::DeleteWorkspaceEntryRequest = parse_params(params)?;
                let outcome = self
                    .workspace_files
                    .delete_entry(request)
                    .await
                    .map_err(RpcError::from)?;
                RpcReply::value(&outcome)
            }
            methods::MOVE_WORKSPACE_ENTRY => {
                let request: zuse_protocol::MoveWorkspaceEntryRequest = parse_params(params)?;
                let outcome = self
                    .workspace_files
                    .move_entry(request)
                    .await
                    .map_err(RpcError::from)?;
                RpcReply::value(&outcome)
            }
            methods::WRITE_WORKSPACE_FILE => {
                let request: zuse_protocol::WriteWorkspaceFileRequest = parse_params(params)?;
                let outcome = tokio::time::timeout(
                    crate::workspace_files::WORKSPACE_FILE_RPC_TIMEOUT,
                    self.workspace_files.write_file(request),
                )
                .await
                .map_err(|_| RpcError::Failed("workspace file write timed out".into()))?
                .map_err(RpcError::from)?;
                RpcReply::value(&outcome)
            }
            methods::WATCH_WORKSPACE_FILES => {
                let request: zuse_protocol::WatchWorkspaceFilesRequest = parse_params(params)?;
                let mut phases = self.archives.watch_changes();
                if self
                    .workspace_files
                    .archived_target(&request.target)
                    .map_err(RpcError::from)?
                    .is_some()
                {
                    let initial = serde_json::to_value(zuse_protocol::WorkspaceFileChanges {
                        sequence: 0,
                        resync_required: true,
                        changes: vec![],
                    })
                    .unwrap();
                    let stream = futures::stream::once(async move { initial })
                        .chain(futures::stream::pending())
                        .take_until(async move {
                            let _ = phases.changed().await;
                        });
                    return Ok(RpcReply::Stream(stream.boxed()));
                }
                let subscription = self
                    .workspace_files
                    .watch_files(request)
                    .await
                    .map_err(RpcError::from)?;
                let stream = futures::stream::unfold(subscription, |mut subscription| async move {
                    let changes = subscription.recv().await?;
                    let value = serde_json::to_value(changes).ok()?;
                    Some((value, subscription))
                })
                .take_until(async move {
                    let _ = phases.changed().await;
                });
                Ok(RpcReply::Stream(stream.boxed()))
            }
            methods::CREATE_WORKTREE => {
                let p: CreateWorktreeParams = parse_params(params)?;
                let setup_space = match p.space_id.as_deref() {
                    Some(space_id) => {
                        let space = self.local_project_action_space(space_id)?;
                        let space_root = std::fs::canonicalize(&space.path)
                            .map_err(|_| RpcError::Failed("Project root is unavailable".into()))?;
                        let repo_root = std::fs::canonicalize(&p.repo_path).map_err(|_| {
                            RpcError::Failed("Worktree repository is unavailable".into())
                        })?;
                        if space_root != repo_root {
                            return Err(RpcError::Failed(
                                "Worktree repository does not match project space".into(),
                            ));
                        }
                        Some((space, space_root))
                    }
                    None => None,
                };
                let (worktree, created) = if let Some(source) = &p.source {
                    self.repos
                        .prepare_creation_source(
                            std::path::Path::new(&p.repo_path),
                            source,
                            &self.github,
                        )
                        .await
                        .map_err(|e| RpcError::Failed(e.to_string()))?
                } else {
                    (
                        self.repos
                            .create_worktree(std::path::Path::new(&p.repo_path), &p.branch)
                            .await
                            .map_err(|e| RpcError::Failed(e.to_string()))?,
                        true,
                    )
                };
                let mut outcome = CreateWorktreeOutcome {
                    worktree,
                    setup_action: None,
                    setup_error: None,
                };
                if let Some((space, project_root)) = setup_space.filter(|_| created) {
                    match self
                        .project_actions
                        .setup_action(&space.id, std::path::Path::new(&space.path))
                    {
                        Ok(Some(action)) => {
                            let worktree_root = std::fs::canonicalize(&outcome.worktree.path)
                                .unwrap_or_else(|_| outcome.worktree.path.clone().into());
                            match crate::project_actions::launch_project_setup_action(
                                &self.terminals,
                                &action,
                                &project_root,
                                &worktree_root,
                                80,
                                24,
                            ) {
                                Ok(run) => outcome.setup_action = Some(run),
                                Err(err) => {
                                    tracing::warn!(
                                        space_id = %space.id,
                                        worktree = %outcome.worktree.path,
                                        error = %err,
                                        "failed to start project setup Action"
                                    );
                                    outcome.setup_error = Some(err.to_string());
                                }
                            }
                        }
                        Ok(None) => {}
                        Err(err) => {
                            tracing::warn!(
                                space_id = %space.id,
                                error = %err,
                                "failed to resolve project setup Action"
                            );
                            outcome.setup_error = Some(err.to_string());
                        }
                    }
                }
                RpcReply::value(&outcome)
            }
            methods::DELETE_WORKTREE => {
                let p: DeleteWorktreeParams = parse_params(params)?;
                self.repos
                    .delete_worktree(
                        std::path::Path::new(&p.repo_path),
                        std::path::Path::new(&p.worktree_path),
                    )
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&serde_json::json!({ "ok": true }))
            }
            methods::CHECK_CHAT_DIRECTORY => {
                let p: ChatParams = parse_params(params)?;
                let Some(chat) = self
                    .workspace
                    .chat(&p.chat_id)
                    .map_err(|e| RpcError::Failed(e.to_string()))?
                else {
                    return RpcReply::value(&serde_json::json!({
                        "exists": true,
                        "cwd": serde_json::Value::Null,
                        "restorable": false,
                    }));
                };
                if chat.device_id != self.doc_host.device_id() {
                    return RpcReply::value(&serde_json::json!({
                        "exists": true,
                        "cwd": chat.cwd,
                        "restorable": false,
                    }));
                }
                let cwd = chat.cwd.filter(|c| !c.trim().is_empty());
                let exists = cwd
                    .as_deref()
                    .is_none_or(|dir| std::path::Path::new(dir).is_dir());
                RpcReply::value(&serde_json::json!({
                    "exists": exists,
                    "cwd": cwd,
                    "restorable": !exists,
                }))
            }
            methods::RESTORE_CHAT_DIRECTORY => {
                let p: ChatParams = parse_params(params)?;
                let chat = self
                    .workspace
                    .chat(&p.chat_id)
                    .map_err(|e| RpcError::Failed(e.to_string()))?
                    .ok_or_else(|| {
                        RpcError::Failed("Chat is unavailable on this computer".into())
                    })?;
                if chat.device_id != self.doc_host.device_id() {
                    return Err(RpcError::Failed(
                        "Chat is hosted on another computer".into(),
                    ));
                }
                let cwd_str = chat
                    .cwd
                    .as_deref()
                    .map(str::trim)
                    .filter(|c| !c.is_empty())
                    .ok_or_else(|| RpcError::Failed("Chat has no working directory".into()))?;
                let cwd = std::path::Path::new(cwd_str);
                if !cwd.is_dir() {
                    if let Some(mut record) = self
                        .archives
                        .record(cwd)
                        .map_err(|e| RpcError::Failed(e.to_string()))?
                    {
                        self.archives
                            .restore(&mut record)
                            .await
                            .map_err(|e| RpcError::Failed(e.to_string()))?;
                    } else {
                        let space = chat
                            .space_id
                            .as_deref()
                            .map(|id| self.workspace.space(id))
                            .transpose()
                            .map_err(|e| RpcError::Failed(e.to_string()))?
                            .flatten();
                        let restored_worktree = if let Some(space) = space {
                            let repo = std::path::Path::new(&space.path);
                            if repo.is_dir() && repo != cwd && self.repos.is_repo(repo).await {
                                self.repos
                                    .restore_worktree(repo, cwd, chat.branch.as_deref())
                                    .await
                                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                                true
                            } else {
                                false
                            }
                        } else {
                            false
                        };
                        if !restored_worktree {
                            std::fs::create_dir_all(cwd)
                                .map_err(|e| RpcError::Failed(e.to_string()))?;
                        }
                    }
                    self.source_control_refresh.invalidate("worktree:");
                }
                RpcReply::value(&serde_json::json!({ "ok": true, "cwd": cwd_str }))
            }
            methods::LIST_PROJECT_ACTIONS => {
                let p: ListProjectActionsParams = parse_params(params)?;
                let space = self.local_project_action_space(&p.space_id)?;
                let actions = self.project_actions.clone();
                // Snapshots discover repository files; keep all filesystem work
                // (including mutation persistence below) off the async worker.
                let snapshot = tokio::task::spawn_blocking(move || {
                    actions.snapshot(&space.id, std::path::Path::new(&space.path))
                })
                .await
                .map_err(|err| RpcError::Failed(err.to_string()))?
                .map_err(|err| RpcError::Failed(err.to_string()))?;
                RpcReply::value(&snapshot)
            }
            methods::UPSERT_PROJECT_ACTION => {
                let p: UpsertProjectActionParams = parse_params(params)?;
                let space = self.local_project_action_space(&p.space_id)?;
                let actions = self.project_actions.clone();
                let snapshot = tokio::task::spawn_blocking(move || {
                    actions.upsert(
                        &space.id,
                        std::path::Path::new(&space.path),
                        p.action_id.as_deref(),
                        p.action,
                    )
                })
                .await
                .map_err(|err| RpcError::Failed(err.to_string()))?
                .map_err(|err| RpcError::Failed(err.to_string()))?;
                RpcReply::value(&snapshot)
            }
            methods::DELETE_PROJECT_ACTION => {
                let p: DeleteProjectActionParams = parse_params(params)?;
                let space = self.local_project_action_space(&p.space_id)?;
                let actions = self.project_actions.clone();
                let snapshot = tokio::task::spawn_blocking(move || {
                    actions.delete(&space.id, std::path::Path::new(&space.path), &p.action_id)
                })
                .await
                .map_err(|err| RpcError::Failed(err.to_string()))?
                .map_err(|err| RpcError::Failed(err.to_string()))?;
                RpcReply::value(&snapshot)
            }
            methods::RUN_PROJECT_ACTION => {
                let p: RunProjectActionParams = parse_params(params)?;
                let space = self.local_project_action_space(&p.space_id)?;
                let chat = self
                    .workspace
                    .chat(&p.chat_id)
                    .map_err(|err| RpcError::Failed(err.to_string()))?
                    .ok_or_else(|| RpcError::Failed("Project chat not found".into()))?;
                if chat.device_id != self.doc_host.device_id() {
                    return Err(RpcError::Failed(
                        "Project chat belongs to another device".into(),
                    ));
                }
                if chat.space_id.as_deref() != Some(space.id.as_str()) {
                    return Err(RpcError::Failed(
                        "Project chat belongs to another space".into(),
                    ));
                }
                let cwd = chat
                    .cwd
                    .map(std::path::PathBuf::from)
                    .ok_or_else(|| RpcError::Failed("Project chat has no checkout".into()))?;
                let checkout = self
                    .repos
                    .workspace_checkout(std::path::Path::new(&space.path), &cwd)
                    .await
                    .ok_or_else(|| {
                        RpcError::Failed("Project chat checkout is unavailable".into())
                    })?;
                let project_root = std::fs::canonicalize(&space.path)
                    .map_err(|_| RpcError::Failed("Project root is unavailable".into()))?;
                let action = self
                    .project_actions
                    .action(&space.id, std::path::Path::new(&space.path), &p.action_id)
                    .map_err(|err| RpcError::Failed(err.to_string()))?
                    .ok_or_else(|| RpcError::Failed("Project action not found".into()))?;
                let run = crate::project_actions::launch_project_action(
                    &self.terminals,
                    &action,
                    &project_root,
                    &checkout,
                    p.cols,
                    p.rows,
                )
                .map_err(|err| RpcError::Failed(err.to_string()))?;
                RpcReply::value(&run)
            }
            methods::LIST_TERMINALS => {
                let p: ChatParams = parse_params(params)?;
                RpcReply::value(&self.terminals.list_owned(&p.chat_id))
            }
            methods::OPEN_TERMINAL => {
                let p: OpenTerminalParams = parse_params(params)?;
                // Prefer an explicit real path (new-chat canvas has no row
                // yet). `space-canvas:{spaceId}` names the selected project
                // so a missing/tilde cwd still lands in that folder.
                let chat_cwd = self
                    .workspace
                    .chat(&p.chat_id)
                    .ok()
                    .flatten()
                    .and_then(|chat| chat.cwd);
                let space_cwd = canvas_space_id(&p.chat_id).and_then(|space_id| {
                    self.workspace
                        .space(space_id)
                        .ok()
                        .flatten()
                        .map(|space| space.path)
                });
                let cwd = resolve_open_terminal_cwd(
                    p.cwd,
                    chat_cwd,
                    space_cwd,
                    &self.repos.scratch_root(),
                )
                .map_err(|error| RpcError::Failed(error.to_string()))?;
                let session = self
                    .terminals
                    .open_owned(&p.chat_id, &cwd, p.cols, p.rows)
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&session)
            }
            methods::SUBSCRIBE_TERMINAL => {
                let p: SubscribeTerminalParams = parse_params(params)?;
                let rx = self
                    .terminals
                    .subscribe(&p.terminal_id, p.after_seq)
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                let stream = futures::stream::unfold(rx, |mut rx| async move {
                    let event = rx.recv().await?;
                    let value = serde_json::to_value(&event).ok()?;
                    Some((value, rx))
                });
                Ok(RpcReply::Stream(stream.boxed()))
            }
            methods::WRITE_TERMINAL => {
                let p: WriteTerminalParams = parse_params(params)?;
                self.terminals
                    .write(&p.terminal_id, &p.data)
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&serde_json::json!({ "ok": true }))
            }
            methods::RESIZE_TERMINAL => {
                let p: ResizeTerminalParams = parse_params(params)?;
                self.terminals
                    .resize(&p.terminal_id, p.cols, p.rows)
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&serde_json::json!({ "ok": true }))
            }
            methods::CLOSE_TERMINAL => {
                let p: TerminalIdParams = parse_params(params)?;
                self.terminals
                    .close(&p.terminal_id)
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&serde_json::json!({ "ok": true }))
            }
            methods::LIST_PICKER_LABELS => {
                RpcReply::value(&crate::picker_labels::list(self.repos.data_dir()).map_err(failed)?)
            }
            methods::SET_PICKER_LABEL => {
                #[derive(Deserialize)]
                struct P {
                    key: String,
                    label: String,
                }
                let p: P = parse_params(params)?;
                RpcReply::value(
                    &crate::picker_labels::set(self.repos.data_dir(), &p.key, &p.label)
                        .map_err(failed)?,
                )
            }
            methods::LIST_AGENT_ACCOUNTS => {
                let p: ListAgentAccountsParams = parse_params(params)?;
                let snapshot = self
                    .agent_accounts
                    .list_with_options(p.force_usage.unwrap_or(false), p.manual.unwrap_or(false))
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&snapshot)
            }
            methods::ACTIVATE_AGENT_ACCOUNT => {
                self.voice.retire();
                let p: AgentAccountParams = parse_params(params)?;
                let snapshot = self
                    .agent_accounts
                    .activate(p.harness, &p.account_id)
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&snapshot)
            }
            methods::FORGET_AGENT_ACCOUNT => {
                self.voice.retire();
                let p: AgentAccountParams = parse_params(params)?;
                let snapshot = self
                    .agent_accounts
                    .forget(p.harness, &p.account_id)
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&snapshot)
            }
            methods::START_AGENT_LOGIN => {
                let p: StartAgentLoginParams = parse_params(params)?;
                // A requester naming this device is no remote login at all:
                // publishing a callback route for ourselves would be a no-op
                // at best, so never register one.
                let own_id = self.doc_host.device_id();
                let requester = p
                    .requester_device_id
                    .as_deref()
                    .filter(|requester| !requester.is_empty() && *requester != own_id);
                let start = self
                    .agent_accounts
                    .start_login_with_mode(
                        p.harness,
                        p.provider.as_deref(),
                        requester,
                        p.paste_code,
                    )
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&start)
            }
            methods::COMPLETE_AGENT_LOGIN => {
                let p: CompleteAgentLoginParams = parse_params(params)?;
                let snapshot = self
                    .agent_accounts
                    .complete_login(&p.login_id, &p.code)
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&snapshot)
            }
            methods::POLL_AGENT_LOGIN => {
                let p: LoginIdParams = parse_params(params)?;
                let poll = self
                    .agent_accounts
                    .poll_login(&p.login_id)
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&poll)
            }
            methods::CANCEL_AGENT_LOGIN => {
                let p: LoginIdParams = parse_params(params)?;
                self.agent_accounts.cancel_login(&p.login_id);
                RpcReply::value(&serde_json::json!({ "ok": true }))
            }
            methods::UPLOAD_CHUNK => {
                let p: UploadChunkParams = parse_params(params)?;
                self.uploads
                    .append(&p.upload_id, &p.data, p.seq)
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&serde_json::json!({ "ok": true }))
            }
            methods::UPLOAD_COMMIT => {
                let p: UploadCommitParams = parse_params(params)?;
                let uploads = self.uploads.clone();
                let (id, name) = (p.upload_id.clone(), p.file_name.clone());
                let path = tokio::task::spawn_blocking(move || uploads.commit(&id, &name))
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                // Bytes just landed on this device: any command deferred on
                // them (queued-attachment refs) is executable NOW.
                self.doc_host.kick_drains();
                RpcReply::value(
                    &serde_json::json!({ "path": path, "uploadId": p.upload_id, "fileName": p.file_name }),
                )
            }
            methods::READ_ATTACHMENT_CHUNK => {
                let p: ReadAttachmentChunkParams = parse_params(params)?;
                // Archive materialization is admitted only for an original chat
                // path. Its private cache then gets its own canonical path jail.
                let mut roots: Vec<std::path::PathBuf> = self
                    .workspace
                    .read_chats()
                    .map_err(failed)?
                    .into_iter()
                    .filter_map(|chat| chat.cwd)
                    .map(std::path::PathBuf::from)
                    .collect();
                let original = std::path::PathBuf::from(&p.path);
                let resolved = if !original.exists()
                    && roots.iter().any(|root| {
                        original.strip_prefix(root).is_ok_and(|relative| {
                            relative
                                .components()
                                .all(|part| matches!(part, std::path::Component::Normal(_)))
                        })
                    }) {
                    self.archives.attachment(&original).await.map_err(failed)?
                } else {
                    None
                };
                let path = if let Some((file, root)) = resolved {
                    roots.push(root);
                    file.to_string_lossy().into_owned()
                } else {
                    p.path
                };
                let uploads = self.uploads.clone();
                let chunk = tokio::task::spawn_blocking(move || {
                    uploads.read_chunk(&path, p.offset, &roots)
                })
                .await
                .map_err(|err| RpcError::Failed(err.to_string()))?
                .map_err(failed)?;
                RpcReply::value(&chunk)
            }
            methods::WATCH_WORKSPACE_CONTENT_ACCESS => self.workspace_content_access(),
            methods::SIMULATOR_STATE
            | methods::CONFIGURE_SIMULATORS
            | methods::OPEN_SIMULATOR
            | methods::CLOSE_SIMULATOR
            | methods::SIMULATOR_INPUT
            | methods::SIMULATOR_SCREENSHOT
            | methods::SIMULATOR_FRAMES
            | methods::SIMULATOR_TOOL => self.simulator_rpc(method, params).await,
            methods::OPEN_VISUAL | methods::CONTROL_VISUAL | methods::DRAW_VISUAL => {
                self.visual_rpc(method, params).await
            }
            methods::OPEN_MCP_APP | methods::CALL_MCP_APP => self.mcp_app_rpc(method, params).await,
            methods::PUBLISH_VISUAL => {
                let p: PublishVisualParams = parse_params(params)?;
                let title: String = p
                    .title
                    .trim()
                    .chars()
                    .take(zuse_protocol::VISUAL_MAX_TITLE_CHARS)
                    .collect();
                if title.is_empty() {
                    return Err(RpcError::BadParams("title is empty".into()));
                }
                if p.script.trim().is_empty() || p.script.len() > zuse_protocol::VISUAL_MAX_BYTES {
                    return Err(RpcError::BadParams(format!(
                        "script must be 1 to {} bytes",
                        zuse_protocol::VISUAL_MAX_BYTES
                    )));
                }
                // Before decoding and storing anything (checked again below).
                if !self.sessions.has_run(&p.chat_id) {
                    return Err(no_turn_for_visual());
                }
                let id = format!("v:{}", crate::new_id());
                let assets = decode_visual_assets(&p.assets)?;
                // Run the script the way the desktop will (setup, render,
                // every draw, every control) before anyone sees it, so the
                // agent gets its errors with line numbers and can fix them.
                let uploads = self.uploads.clone();
                let (stored_id, script) = (id.clone(), p.script);
                let (path, report) = tokio::task::spawn_blocking(move || {
                    let files = zuse_visual::Assets::new(
                        assets
                            .iter()
                            .map(|(name, bytes)| (name.clone(), bytes.as_slice().into()))
                            .collect(),
                    );
                    let checked = zuse_visual::check_with_assets(
                        &script,
                        zuse_visual::seed_for(&stored_id),
                        files,
                    );
                    let report = checked
                        .map_err(|e| RpcError::BadParams(format!("visual script failed: {e}")))?;
                    // Assets first: a script is only ever found with its files.
                    uploads
                        .store_visual_assets(&stored_id, &assets)
                        .map_err(|e| RpcError::Failed(e.to_string()))?;
                    let path = uploads.store_visual(&stored_id, &script).map_err(|e| {
                        uploads.remove_visual(&stored_id);
                        RpcError::Failed(e.to_string())
                    })?;
                    Ok::<_, RpcError>((path, report))
                })
                .await
                .map_err(|e| RpcError::Failed(e.to_string()))??;
                let event = AgentEvent::Visual {
                    id: id.clone(),
                    path: path.clone(),
                    title: title.clone(),
                };
                if !self.sessions.inject_event(&p.chat_id, event) {
                    self.uploads.remove_visual(&id);
                    return Err(no_turn_for_visual());
                }
                RpcReply::value(&serde_json::json!({
                    "id": id,
                    "title": title,
                    "checkedInteractions": report.interactions,
                    "printed": report.logs,
                }))
            }
            methods::PUBLISH_UI_BLOCK => {
                let p: PublishUiBlockParams = parse_params(params)?;
                if p.spec.len() > zuse_protocol::UI_BLOCK_MAX_BYTES {
                    return Err(RpcError::BadParams("spec is too long".into()));
                }
                // Validated before anyone sees it; readers validate again.
                let spec = zuse_ui_block::parse(&p.spec)
                    .map_err(|e| RpcError::BadParams(format!("invalid UI block: {e}")))?;
                let id = format!("ui:{}", crate::new_id());
                let event = AgentEvent::UiBlock {
                    id: id.clone(),
                    spec: spec.source,
                };
                if !self.sessions.inject_event(&p.chat_id, event) {
                    return Err(no_turn_for_ui_block());
                }
                RpcReply::value(&serde_json::json!({ "id": id }))
            }
            methods::READ_MESSAGE_PART => {
                let p: ReadMessagePartParams = parse_params(params)?;
                let host = self.doc_host.clone();
                // Opening a chat that isn't in memory reads it from disk.
                let part = tokio::task::spawn_blocking(move || {
                    let handle = host.open(&p.chat_id)?;
                    let snapshot = handle.watch_messages().borrow().clone();
                    Ok::<_, crate::EngineError>(
                        snapshot
                            .entries
                            .iter()
                            .rev()
                            .find(|entry| entry.id == p.entry_id)
                            .and_then(|entry| entry.parts.iter().find(|x| x.id() == p.part_id))
                            .cloned(),
                    )
                })
                .await
                .map_err(|e| RpcError::Failed(e.to_string()))?
                .map_err(|e| RpcError::Failed(e.to_string()))?
                .ok_or_else(|| RpcError::Failed("This step is no longer in the chat.".into()))?;
                RpcReply::value(&part)
            }
            methods::FETCH_TOOL_BLOB => {
                let p: FetchToolBlobParams = parse_params(params)?;
                if let Some(offset) = p.offset {
                    let page = self
                        .doc_host
                        .fetch_tool_blob_page(&p.blob_ref, offset, p.limit.unwrap_or(64 * 1024))
                        .await
                        .map_err(|e| RpcError::Failed(e.to_string()))?;
                    return RpcReply::value(
                        &serde_json::json!({"text":page.text,"nextOffset":page.next_offset,"totalBytes":page.total_bytes,"done":page.done}),
                    );
                }
                let text = self
                    .doc_host
                    .fetch_tool_blob(&p.blob_ref)
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&serde_json::json!({ "text": text }))
            }
            other => Err(RpcError::UnknownMethod(other.to_string())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn thread_goal_changes_reach_watchers_without_new_messages() {
        let doc = std::sync::Arc::new(zuse_doc::SessionDoc::init("goal-test").unwrap());
        let (tx, rx) = watch::channel(crate::doc_host::TranscriptSnapshot::default());
        let mut updates = doc_message_updates(rx, doc.clone());
        assert_eq!(updates.next().await.unwrap().thread_goal, None);
        let goal = zuse_protocol::ThreadGoal {
            objective: "Ship the release".into(),
            status: "active".into(),
        };
        for expected in [Some(goal), None] {
            doc.set_thread_goal(expected.as_ref()).unwrap();
            // Wake the watcher without changing entries or replay baseline.
            tx.send_modify(|_| {});
            let update = tokio::time::timeout(std::time::Duration::from_secs(1), updates.next())
                .await
                .unwrap()
                .unwrap();
            assert!(update.frame.is_empty_delta());
            assert_eq!(update.thread_goal, expected);
        }
    }

    #[tokio::test]
    async fn rejected_command_reaches_watchers_without_new_messages_and_clears_on_retry() {
        let doc = std::sync::Arc::new(zuse_doc::SessionDoc::init("rejected-test").unwrap());
        let (tx, rx) = watch::channel(crate::doc_host::TranscriptSnapshot::default());
        let mut updates = doc_message_updates(rx, doc.clone());
        assert!(updates.next().await.unwrap().rejected_sends.is_empty());

        let run_entry = |id: &str, issued_at: i64| zuse_doc::SessionCommandEntry {
            id: id.into(),
            payload: zuse_doc::SessionCommandPayload::Run {
                request: zuse_protocol::RunRequest {
                    plan: false,
                    mcp: None,
                    prompt: "yo".into(),
                    harness: None,
                    model: None,
                    reasoning: None,
                    model_options: Default::default(),
                    cwd: "/tmp".into(),
                    sandbox: zuse_protocol::SandboxLevel::WorkspaceWrite,
                    auto_approve: false,
                    resume: None,
                    attachments: Vec::new(),
                    worktree: None,
                },
                message_id: "m1".into(),
            },
            issued_by: "dev-1".into(),
            issued_at,
            based_on: None,
            expires_at: None,
            status: zuse_doc::SessionCommandStatus::Pending,
            resolution: None,
        };

        doc.queue_command(&run_entry("cmd-1", 100)).unwrap();
        doc.set_command_status(
            "cmd-1",
            zuse_doc::SessionCommandStatus::Rejected,
            Some("Could not refresh origin/main: fetch timed out after 15 seconds."),
        )
        .unwrap();
        tx.send_modify(|_| {});
        let update = tokio::time::timeout(std::time::Duration::from_secs(1), updates.next())
            .await
            .unwrap()
            .unwrap();
        assert!(update.frame.is_empty_delta());
        assert_eq!(
            update.rejected_sends,
            vec![zuse_doc::RejectedSend {
                message_id: "m1".into(),
                command_id: "cmd-1".into(),
                reason: Some(
                    "Could not refresh origin/main: fetch timed out after 15 seconds.".into()
                ),
            }]
        );

        // Retry mints a newer pending command for the same message id, clearing
        // the rejection until that attempt settles.
        doc.queue_command(&run_entry("cmd-2", 200)).unwrap();
        tx.send_modify(|_| {});
        let update = tokio::time::timeout(std::time::Duration::from_secs(1), updates.next())
            .await
            .unwrap()
            .unwrap();
        assert!(update.frame.is_empty_delta());
        assert!(update.rejected_sends.is_empty());
    }

    // Each subprocess has private HOME/PATH/overrides, avoiding process-global test races.

    #[tokio::test]
    async fn explicit_install_rpc_verifies_archive_and_refreshes_descriptors() {
        use sha2::{Digest, Sha512};
        use std::io::Write;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use zuse_providers::archive_install::{ArchivePin, ensure_installed, installed_entry};
        if std::env::var_os("ZUSE_INSTALL_RPC_TEST").is_none() {
            let root = tempfile::tempdir().unwrap();
            let output = tokio::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "rpc::tests::explicit_install_rpc_verifies_archive_and_refreshes_descriptors",
                    "--nocapture",
                ])
                .env("ZUSE_INSTALL_RPC_TEST", "1")
                .env("ZUSE_ADAPTERS_DIR", root.path())
                .output()
                .await
                .unwrap();
            assert!(
                output.status.success(),
                "{} {}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            return;
        }
        if !zuse_providers::acp::can_install(HarnessId::Antigravity) {
            return;
        }
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        zip.start_file("server", zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(b"#!/bin/sh\nexit 0\n").unwrap();
        let bytes = zip.finish().unwrap().into_inner();
        let digest = Box::leak(format!("{:x}", Sha512::digest(&bytes)).into_boxed_str());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = Box::leak(
            format!("http://{}/archive.zip", listener.local_addr().unwrap()).into_boxed_str(),
        );
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut headers = Vec::new();
            let mut buf = [0; 4096];
            while !headers.windows(4).any(|bytes| bytes == b"\r\n\r\n") {
                let count = socket.read(&mut buf).await.unwrap();
                assert!(count > 0, "archive request closed before its headers");
                headers.extend_from_slice(&buf[..count]);
            }
            socket
                .write_all(
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        bytes.len()
                    )
                    .as_bytes(),
                )
                .await
                .unwrap();
            socket.write_all(&bytes).await.unwrap();
        });
        let pin = ArchivePin {
            name: "explicit-install-test",
            version: "1",
            url,
            entry: "server",
            sha512: digest,
        };
        let registry = HarnessRegistry::new();
        let descriptor = serde_json::from_value(serde_json::json!({
            "id": "antigravity", "name": "Antigravity", "supportsSteering": true,
            "steeringMode": "turn-boundary", "reasoningLevels": [], "installed": false
        }))
        .unwrap();
        registry.register_lazy(
            descriptor,
            Box::new(move || installed_entry(&pin).is_some()),
            Box::new(|| panic!("installation must not spawn the harness")),
        );
        assert!(!registry.descriptors()[0].installed);
        install_harness_with(HarnessId::Antigravity, || async {
            ensure_installed(pin, "Test adapter").await.map(|_| ())
        })
        .await
        .unwrap();
        let result = registry.descriptors();
        assert!(result[0].installed);
        assert_eq!(result[0].enabled, Some(true));
        assert!(result[0].can_install);
        assert!(installed_entry(&pin).unwrap().is_file());
        server.await.unwrap();
        // The verified marker makes another explicit install idempotent, even
        // after the archive server has stopped.
        install_harness_with(HarnessId::Antigravity, || async {
            ensure_installed(pin, "Test adapter").await.map(|_| ())
        })
        .await
        .unwrap();
        assert!(
            install_harness_with(HarnessId::Mock, || async {
                panic!("unsupported harness must not invoke an installer")
            })
            .await
            .is_err()
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn local_opening_tail_arrives_before_full_mirror_and_keeps_all_history() {
        use crate::doc_host::{DocHost, DocHostConfig};
        use std::sync::Arc;
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(zuse_sync::DocsStore::open(dir.path()).unwrap());
        let host = DocHost::new(
            store,
            DocHostConfig {
                device_id: "viewer".into(),
                default_harness: zuse_protocol::HarnessId::Mock,
                edge: None,
            },
        );
        let handle = host.open("whale").unwrap();
        handle
            .doc()
            .push_message(&zuse_doc::SessionMessageEntry {
                id: "turn".into(),
                role: zuse_doc::MessageRole::Assistant,
                parts: (0..500)
                    .map(|i| zuse_doc::MessagePart::Text {
                        id: format!("part-{i}"),
                        text: "local text".into(),
                    })
                    .collect(),
                created_at: 0,
                device_id: "host".into(),
                status: None,
                continuation_of: None,
                duration_ms: None,
            })
            .unwrap();
        // Hold publication blocked: the opening must not await the full mirror.
        let held = handle.clone();
        let (locked_tx, locked_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let blocker = std::thread::spawn(move || {
            held.import_transcript(|| {
                locked_tx.send(()).unwrap();
                release_rx.recv().unwrap();
            })
        });
        locked_rx.recv().unwrap();
        let opening = tokio::time::timeout(
            Duration::from_secs(2),
            opening_doc_messages_stream(host.clone(), "whale".into()),
        )
        .await;
        release_tx.send(()).unwrap();
        blocker.join().unwrap();
        let mut stream = opening
            .expect("first paint must not wait for publication")
            .unwrap();
        let preview = stream.next().await.unwrap();
        assert_eq!(preview["historyPending"], true);
        assert_eq!(preview["reset"][0]["parts"].as_array().unwrap().len(), 128);
        assert_eq!(preview["reset"][0]["parts"][0]["id"], "part-372");
        // Changes between preview and subscribe must appear in the full reset.
        handle
            .write_user_message("arrived", "new local message", 1)
            .unwrap();
        let full = stream.next().await.unwrap();
        assert!(full.get("historyPending").is_none());
        assert_eq!(full["reset"][0]["parts"].as_array().unwrap().len(), 500);
        assert_eq!(full["reset"][1]["id"], "arrived");
        handle
            .write_user_message("live", "after attach", 2)
            .unwrap();
        let live = tokio::time::timeout(Duration::from_secs(2), stream.next())
            .await
            .unwrap()
            .unwrap();
        let mut entries = Vec::new();
        for value in [full, live] {
            let update: zuse_doc::TranscriptUpdate = serde_json::from_value(value).unwrap();
            zuse_doc::apply_transcript_frame(&mut entries, update.frame).unwrap();
        }
        assert_eq!(entries.len(), 3);
        assert_eq!(entries.last().unwrap().id, "live");
        host.shutdown_workers().await;
    }

    #[tokio::test]
    async fn old_models_are_listed_only_once_turned_on_in_settings() {
        let temp = tempfile::tempdir().unwrap();
        let registry = std::sync::Arc::new(HarnessRegistry::new());
        registry.register(std::sync::Arc::new(
            zuse_providers::claude::ClaudeHarness::new(),
        ));
        registry.pin_models(
            HarnessId::ClaudeCode,
            zuse_providers::claude::catalog::static_models(),
        );
        let core = crate::EngineCore::assemble_with_profile(
            crate::EngineProfile::local(temp.path()).unwrap(),
            registry,
            HarnessId::ClaudeCode,
            None,
        )
        .unwrap();
        let rpc = core.rpc_service();
        let call = async |method: &str, params: serde_json::Value| -> Vec<serde_json::Value> {
            let RpcReply::Value(rows) = rpc.handle(method, params).await.unwrap() else {
                panic!("a model list is one reply")
            };
            serde_json::from_value(rows).unwrap()
        };
        let ids = |rows: &[serde_json::Value], hidden: bool| -> Vec<String> {
            rows.iter()
                .filter(|row| (row["hidden"] == true) == hidden)
                .map(|row| row["id"].as_str().unwrap().to_owned())
                .collect()
        };
        let list = serde_json::json!({"harness": "claude-code"});
        let current = [
            "claude-fable-5-2",
            "claude-opus-5-6",
            "claude-opus-5-5",
            "claude-sonnet-5-6",
            "claude-sonnet-5-5",
        ];
        assert_eq!(
            ids(&call(methods::LIST_MODELS, list.clone()).await, false),
            current
        );
        let all = call(
            methods::LIST_MODELS,
            serde_json::json!({"harness": "claude-code", "includeHidden": true}),
        )
        .await;
        assert_eq!(ids(&all, false), current);
        assert!(ids(&all, true).contains(&"claude-opus-4-8".to_owned()));

        // Settings sends back every row it shows as off, minus the one switched on.
        let settings = call(methods::LIST_PROVIDER_MODELS, list.clone()).await;
        let mut hidden = ids(&settings, true);
        hidden.retain(|id| id != "claude-opus-4-8");
        call(
            methods::SET_PROVIDER_MODELS,
            serde_json::json!({
                "harness": "claude-code", "prefs": {"hidden": hidden, "custom": []},
            }),
        )
        .await;
        let shown = ids(&call(methods::LIST_MODELS, list).await, false);
        assert!(shown.contains(&"claude-opus-4-8".to_owned()));
        assert_eq!(shown.len(), current.len() + 1);
    }

    #[tokio::test]
    async fn config_contract_rejects_stale_permissions_and_tracks_only_selected_configuration() {
        let temp = tempfile::tempdir().unwrap();
        let core = crate::EngineCore::assemble_with_profile(
            crate::EngineProfile::local(temp.path()).unwrap(),
            std::sync::Arc::new(HarnessRegistry::new()),
            HarnessId::Codex,
            None,
        )
        .unwrap();
        let rpc = core.rpc_service();
        let original =
            serde_json::json!({"harness":"codex","model":"first","sandbox":"workspace-write"});
        rpc.handle(methods::MUTATE, serde_json::json!({"op":"createChat","chatId":"selected","deviceId":core.device_id,"config":original})).await.unwrap();
        let RpcReply::Stream(mut stream) = rpc
            .handle(
                methods::WATCH_CHAT_CONFIG,
                serde_json::json!({"chatId":"selected"}),
            )
            .await
            .unwrap()
        else {
            panic!("configuration watch must stream")
        };
        assert_eq!(stream.next().await.unwrap()["config"]["model"], "first");
        // Changes outside the selected configuration must not produce a frame.
        rpc.handle(
            methods::MUTATE,
            serde_json::json!({"op":"renameChat","chatId":"selected","title":"renamed"}),
        )
        .await
        .unwrap();
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(20), stream.next())
                .await
                .is_err()
        );
        let expected =
            serde_json::to_value(core.workspace.chat("selected").unwrap().unwrap().config).unwrap();
        let planned =
            serde_json::json!({"harness":"codex","model":"first","sandbox":"auto","plan":true});
        rpc.handle(
            methods::MUTATE,
            serde_json::json!({"op":"setChatConfig","chatId":"selected","config":planned}),
        )
        .await
        .unwrap();
        let published = stream.next().await.unwrap();
        assert_eq!(published["config"]["sandbox"], "auto");
        assert_eq!(published["config"]["plan"], true);
        let desired =
            serde_json::json!({"harness":"codex","model":"second","sandbox":"workspace-write"});
        let stale = rpc.handle(methods::MUTATE, serde_json::json!({"op":"setChatConfig","chatId":"selected","expectedConfig":{"deviceId":core.device_id,"config":expected},"config":desired})).await;
        assert!(stale.is_err());
        assert_eq!(
            core.workspace
                .chat("selected")
                .unwrap()
                .unwrap()
                .config
                .unwrap()
                .sandbox,
            zuse_protocol::SandboxLevel::Auto
        );
        let current =
            serde_json::to_value(core.workspace.chat("selected").unwrap().unwrap().config).unwrap();
        let saved =
            serde_json::json!({"harness":"codex","model":"second","sandbox":"auto","plan":true});
        rpc.handle(methods::MUTATE, serde_json::json!({"op":"setChatConfig","chatId":"selected","expectedConfig":{"deviceId":core.device_id,"config":current},"config":saved})).await.unwrap();
        assert_eq!(stream.next().await.unwrap()["config"]["model"], "second");
        let wrong_host = rpc.handle(methods::MUTATE, serde_json::json!({"op":"setChatConfig","chatId":"selected","expectedConfig":{"deviceId":"another-computer","config":saved},"config":desired})).await;
        assert!(wrong_host.is_err());
        rpc.handle(
            methods::MUTATE,
            serde_json::json!({"op":"deleteChat","chatId":"selected"}),
        )
        .await
        .unwrap();
        assert_eq!(
            stream.next().await.unwrap(),
            serde_json::json!({"chatId":"selected","missing":true})
        );
        core.sessions.shutdown().await;
    }
}

/// Reads the desktop's saved remote computers (`computer-connections.json`) so paired clients
/// (such as mobile) can discover and reach every environment the primary device is connected to.
fn read_connected_computers(
    data_dir: &std::path::Path,
    self_device_id: &str,
) -> Vec<serde_json::Value> {
    const MAX_BYTES: u64 = 16 * 1024 * 1024;
    let path = data_dir.join("computer-connections.json");
    let Ok(meta) = std::fs::metadata(&path) else {
        return Vec::new();
    };
    if meta.len() > MAX_BYTES {
        return Vec::new();
    }
    let Ok(bytes) = std::fs::read(&path) else {
        return Vec::new();
    };
    let Ok(root) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
        return Vec::new();
    };
    let Some(entries) = root.get("computers").and_then(|v| v.as_array()) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in entries {
        let Some(key) = entry
            .get("key")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let label = entry
            .get("label")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("Computer");
        let raw_routes: Vec<&serde_json::Value> = entry
            .get("routes")
            .and_then(|v| v.as_array())
            .filter(|a| !a.is_empty())
            .map(|a| a.iter().collect())
            .or_else(|| entry.get("recipe").map(|r| vec![r]))
            .unwrap_or_default();
        let mut routes = Vec::new();
        let mut account_env: Option<&str> = None;
        for recipe in raw_routes {
            match recipe.get("kind").and_then(|v| v.as_str()) {
                Some("paired") => {
                    if let Some(link) = recipe
                        .get("link")
                        .and_then(|v| v.as_str())
                        .filter(|s| !s.is_empty())
                    {
                        routes.push(serde_json::json!({
                            "kind": "paired",
                            "link": link,
                        }));
                    }
                }
                Some("account") => {
                    if let Some(environment) = recipe
                        .get("environment")
                        .and_then(|v| v.as_str())
                        .filter(|s| !s.is_empty())
                    {
                        account_env = account_env.or(Some(environment));
                        let route_label = recipe
                            .get("label")
                            .and_then(|v| v.as_str())
                            .filter(|s| !s.is_empty());
                        routes.push(serde_json::json!({
                            "kind": "account",
                            "environmentId": environment,
                            "label": route_label,
                        }));
                    }
                }
                _ => {}
            }
        }
        if routes.is_empty() {
            continue;
        }
        let device_id = entry
            .get("snapshot")
            .and_then(|s| s.get("device"))
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .or(account_env);
        if device_id == Some(self_device_id) {
            continue;
        }
        out.push(serde_json::json!({
            "id": key,
            "label": label,
            "deviceId": device_id,
            "routes": routes,
        }));
    }
    out
}

impl EngineRpc {
    /// A `ListModels` reply: the models Settings offers, plus (when asked)
    /// the ones turned off there, each marked `hidden`.
    fn listed_models(
        &self,
        harness: HarnessId,
        models: Vec<zuse_protocol::Model>,
        include_hidden: bool,
    ) -> Result<RpcReply, RpcError> {
        let (shown, hidden) = self.registry.split_model_prefs(harness, models);
        if !include_hidden {
            return RpcReply::value(&shown);
        }
        let mut rows = Vec::with_capacity(shown.len() + hidden.len());
        for (model, is_hidden) in shown
            .iter()
            .map(|model| (model, false))
            .chain(hidden.iter().map(|model| (model, true)))
        {
            let mut row =
                serde_json::to_value(model).map_err(|e| RpcError::Failed(e.to_string()))?;
            if is_hidden {
                row["hidden"] = true.into();
            }
            rows.push(row);
        }
        RpcReply::value(&rows)
    }

    /// The harness catalog with each login-bound agent's sign-in state, so
    /// the composer can leave out agents that would only fail.
    async fn descriptors_with_logins(&self) -> Vec<crate::registry::HarnessDescriptor> {
        let mut descriptors = self.registry.descriptors();
        let status = self.agent_accounts.login_status().await;
        for descriptor in &mut descriptors {
            if descriptor.installed {
                descriptor.signed_in = status.get(&descriptor.id).copied();
            }
        }
        if let Some(claude) = descriptors
            .iter()
            .position(|d| d.id == HarnessId::ClaudeCode)
            && let Some(proxy) = self
                .agent_accounts
                .claude_proxy_descriptor(&descriptors[claude])
                .await
        {
            descriptors.insert(claude + 1, proxy);
        }
        descriptors
    }
}

impl EngineRpc {
    async fn archive_chat(
        &self,
        chat_id: &str,
        archived: bool,
    ) -> Result<crate::archives::ArchiveOutcome, RpcError> {
        // Once admitted, finishing the journal transaction outlives a closed
        // renderer or a lost RPC response. A caller never replays the mutation.
        let this = self.clone();
        let chat = self
            .workspace
            .chat(chat_id)
            .map_err(|e| RpcError::Failed(e.to_string()))?
            .map(|chat| chat.thread_id().to_owned())
            .unwrap_or_else(|| chat_id.to_owned());
        tokio::spawn(async move {
            let result = this.archive_chat_inner(&chat, archived).await;
            // Retained main/shared folders have no checkpoint phase write, but
            // their viewers must still refresh read-only state after the flag changes.
            match &result {
                Ok(_) => this.archives.notify_change(),
                Err(error) => tracing::warn!(%chat, archived, %error, "chat archive change failed"),
            }
            result
        })
        .await
        .map_err(|error| RpcError::Failed(format!("Archive operation interrupted: {error}")))?
    }
    async fn archive_chat_inner(
        &self,
        chat_id: &str,
        archived: bool,
    ) -> Result<crate::archives::ArchiveOutcome, RpcError> {
        use crate::archives::{ArchiveOutcome, Phase};
        use std::path::{Path, PathBuf};
        let failed = |error: crate::EngineError| RpcError::Failed(error.to_string());
        let _exclusive = self.sessions.archive_exclusive().await;
        let chat = self
            .workspace
            .chat(chat_id)
            .map_err(failed)?
            .ok_or_else(|| RpcError::Failed("Thread not found.".into()))?;
        if chat.device_id != self.doc_host.device_id() {
            return Err(RpcError::Failed(
                "Archive must run on the thread’s owning computer.".into(),
            ));
        }
        let cwd = chat.cwd.as_deref().map(PathBuf::from);
        if !archived {
            let outcome = if let Some(cwd) = &cwd {
                if let Some(mut record) = self.archives.record_for(cwd, &chat).map_err(failed)? {
                    if self.terminals.has_live_checkout(cwd) {
                        return Err(RpcError::Failed(
                            "Close this checkout’s terminals before restoring it.".into(),
                        ));
                    }
                    self.archives.restore(&mut record).await.map_err(failed)?
                } else {
                    if cwd.is_absolute() && !cwd.exists() {
                        return Err(RpcError::Failed("This checkout is missing and has no saved archive. The conversation remains archived.".into()));
                    }
                    // The folder's archives are other chats'. So is the folder,
                    // unless it still has this chat's branch.
                    if self.archives.holds(cwd)
                        && self.repos.current_branch(cwd).await.ok() != chat.branch
                    {
                        return Err(RpcError::Failed("Another chat now uses this folder, and this chat's own files could not be identified. The conversation remains archived.".into()));
                    }
                    ArchiveOutcome::retained(
                        "The existing checkout was retained while this thread was archived.",
                    )
                }
            } else {
                ArchiveOutcome::retained("Conversation restored.")
            };
            let (checkout_id, branch) = if let Some(cwd) = &cwd {
                (
                    self.repos
                        .checkout_identity(cwd)
                        .await
                        .ok()
                        .map(|checkout| checkout.id),
                    self.repos.current_branch(cwd).await.ok(),
                )
            } else {
                (None, None)
            };
            if !self
                .workspace
                .transition_archive(&chat, false, checkout_id.as_deref(), branch.as_deref())
                .map_err(failed)?
            {
                return Err(RpcError::Failed("The thread moved during restore. Its saved files are retained; refresh before continuing.".into()));
            }
            for conversation in self
                .workspace
                .read_chats()
                .map_err(failed)?
                .iter()
                .filter(|row| {
                    row.thread_id.as_deref() == Some(chat.id.as_str())
                        && row.device_id == chat.device_id
                })
            {
                self.workspace
                    .transition_archive(
                        conversation,
                        false,
                        checkout_id.as_deref(),
                        branch.as_deref(),
                    )
                    .map_err(failed)?;
            }
            return Ok(outcome);
        }
        let chats = self.workspace.read_chats().map_err(failed)?;
        let mut family = std::collections::HashSet::from([chat_id.to_owned()]);
        loop {
            let before = family.len();
            for child in &chats {
                if child.device_id == chat.device_id
                    && (child
                        .parent_chat_id
                        .as_ref()
                        .is_some_and(|parent| family.contains(parent))
                        || child
                            .thread_id
                            .as_ref()
                            .is_some_and(|thread| family.contains(thread)))
                {
                    family.insert(child.id.clone());
                }
            }
            if family.len() == before {
                break;
            }
        }
        for id in &family {
            self.sessions.end_for_archive(id).await.map_err(failed)?;
        }
        let mark_archived = || -> Result<(), RpcError> {
            for id in &family {
                let expected = chats.iter().find(|row| row.id == *id).ok_or_else(|| {
                    RpcError::Failed("A thread was removed while archiving.".into())
                })?;
                if !self
                    .workspace
                    .transition_archive(expected, true, None, None)
                    .map_err(failed)?
                {
                    return Err(RpcError::Failed("A thread moved while archiving. Its saved files are retained; refresh before continuing.".into()));
                }
                self.doc_host.pause_chat_queue(id).map_err(failed)?;
            }
            Ok(())
        };
        let Some(cwd) = cwd.filter(|cwd| cwd.is_absolute()) else {
            mark_archived()?;
            return Ok(ArchiveOutcome::retained(
                "Conversation retained; this thread has no managed worktree to remove.",
            ));
        };
        let own = self.archives.record_for(&cwd, &chat).map_err(failed)?;
        if let Some(record) = own.or(self.archives.record(&cwd).map_err(failed)?) {
            if record.phase == Phase::Removed && !cwd.exists() {
                mark_archived()?;
                return Ok(ArchiveOutcome {
                    storage_reclaimed: true,
                    checkpoint: Some(record.checkpoint),
                    changed_paths: record.changed_paths,
                    notice: None,
                });
            }
        }
        let Some(space) = chat
            .space_id
            .as_deref()
            .map(|id| self.workspace.space(id))
            .transpose()
            .map_err(failed)?
            .flatten()
        else {
            mark_archived()?;
            return Ok(ArchiveOutcome::retained(
                "Conversation retained; the checkout is not a managed project worktree.",
            ));
        };
        let repo = Path::new(&space.path);
        let root = PathBuf::from(self.repos.worktree_settings().effective_directory);
        if !cwd.exists() {
            return Err(RpcError::Failed("The checkout is missing and has no recoverable archive. Its conversation was kept.".into()));
        }
        if !self
            .archives
            .managed_checkout(repo, &cwd, &root)
            .await
            .map_err(failed)?
        {
            mark_archived()?;
            return Ok(ArchiveOutcome::retained(
                "The main project or user-managed checkout was kept. Only managed linked worktrees are removed.",
            ));
        }
        let checkout =
            std::fs::canonicalize(&cwd).map_err(|err| RpcError::Failed(err.to_string()))?;
        let same_checkout = |row: &&zuse_protocol::Chat| {
            row.device_id == chat.device_id
                && row.cwd.as_deref().is_some_and(|path| {
                    Path::new(path) == checkout
                        || std::fs::canonicalize(path).is_ok_and(|path| path == checkout)
                })
        };
        let sharing = chats.iter().filter(same_checkout).collect::<Vec<_>>();
        if sharing
            .iter()
            .any(|row| !row.archived && !family.contains(&row.id))
        {
            mark_archived()?;
            return Ok(ArchiveOutcome::retained(
                "Another active thread uses this checkout, so its files were kept.",
            ));
        }
        for row in &sharing {
            self.sessions
                .end_for_archive(&row.id)
                .await
                .map_err(failed)?;
        }
        self.terminals
            .close_checkout(&checkout)
            .await
            .map_err(failed)?;
        for row in &sharing {
            if let Some(path) = row.cwd.as_deref() {
                self.archives
                    .remember_path(Path::new(path), &checkout)
                    .await
                    .map_err(failed)?;
            }
        }
        let mut owners: Vec<String> = sharing.iter().map(|row| row.id.clone()).collect();
        let elsewhere = self
            .archives
            .elsewhere(&checkout, &owners)
            .map_err(failed)?;
        owners.retain(|id| !elsewhere.contains(id));
        owners.extend(family.iter().cloned());
        owners.sort();
        owners.dedup();
        let mut record = self
            .archives
            .prepare(repo, &checkout, owners)
            .await
            .map_err(failed)?;
        let latest = self
            .workspace
            .chat(chat_id)
            .map_err(failed)?
            .ok_or_else(|| RpcError::Failed("Thread was removed during checkpointing.".into()))?;
        if latest.device_id != chat.device_id || latest.cwd != chat.cwd {
            return Err(RpcError::Failed("The thread moved during checkpointing. Its checkout and saved checkpoint were kept.".into()));
        }
        let current = self.workspace.read_chats().map_err(failed)?;
        if current
            .iter()
            .filter(same_checkout)
            .any(|row| !row.archived && !family.contains(&row.id))
        {
            mark_archived()?;
            return Ok(ArchiveOutcome::retained(
                "A new active thread uses this checkout, so its files were kept.",
            ));
        }
        mark_archived()?;
        self.archives.remove(&mut record).await.map_err(failed)
    }
}

#[cfg(test)]
mod connected_computers_tests {
    use super::read_connected_computers;

    #[test]
    fn reads_saved_paired_and_account_routes_excluding_self() {
        let dir = tempfile::tempdir().expect("tempdir");
        assert!(read_connected_computers(dir.path(), "dev-self").is_empty());

        let payload = serde_json::json!({
            "version": 1,
            "computers": [
                {
                    "key": "self-key",
                    "label": "This Mac",
                    "recipe": { "kind": "paired", "link": "zuse://pair?host=10.0.0.1&port=7777" },
                    "snapshot": { "device": "dev-self" }
                },
                {
                    "key": "build-box",
                    "label": "Build Box",
                    "recipe": { "kind": "paired", "link": "zuse://pair?host=100.64.0.5&port=7777" },
                    "routes": [
                        { "kind": "paired", "link": "zuse://pair?host=100.64.0.5&port=7777" },
                        { "kind": "account", "subject": "u1", "environment": "env-build", "label": "Build Box", "controller": "c1" }
                    ],
                    "snapshot": { "device": "dev-build" }
                }
            ]
        });
        std::fs::write(
            dir.path().join("computer-connections.json"),
            serde_json::to_vec(&payload).unwrap(),
        )
        .unwrap();

        let computers = read_connected_computers(dir.path(), "dev-self");
        assert_eq!(computers.len(), 1);
        assert_eq!(computers[0]["id"], "build-box");
        assert_eq!(computers[0]["label"], "Build Box");
        assert_eq!(computers[0]["deviceId"], "dev-build");
        let routes = computers[0]["routes"].as_array().unwrap();
        assert_eq!(routes.len(), 2);
        assert_eq!(routes[0]["kind"], "paired");
        assert_eq!(routes[1]["kind"], "account");
        assert_eq!(routes[1]["environmentId"], "env-build");
    }
}

impl EngineRpc {
    /// Intern reads and acknowledgements. They take the Interns locks and
    /// may read the Drive, so they run on a blocking thread.
    fn intern_query(&self, method: &str, params: serde_json::Value) -> Result<RpcReply, RpcError> {
        let interns = self
            .interns
            .as_ref()
            .ok_or_else(|| RpcError::Capability("interns.v1".into()))?;
        let id = params
            .get("internId")
            .and_then(|v| v.as_str())
            .ok_or_else(|| RpcError::BadParams("internId is required".into()))?;
        let failure = |e: anyhow::Error| RpcError::Failed(e.to_string());
        let flag = |name: &str| params.get(name).and_then(|v| v.as_bool()).unwrap_or(false);
        match method {
            zuse_protocol::control::INTERN_FILES
                if let Some(peer) = params.get("peer").and_then(|v| v.as_str()) =>
            {
                RpcReply::value(
                    &interns
                        .shared_files(id, peer, params.get("path").and_then(|p| p.as_str()))
                        .map_err(failure)?,
                )
            }
            zuse_protocol::control::INTERN_FILES
                if let Some(query) = params.get("query").and_then(|v| v.as_str()) =>
            {
                RpcReply::value(&interns.search_memory(id, query).map_err(failure)?)
            }
            zuse_protocol::control::INTERN_FILES
                if let Some(path) = params.get("path").and_then(|v| v.as_str()) =>
            {
                RpcReply::value(&interns.file(id, path).map_err(failure)?)
            }
            zuse_protocol::control::INTERN_FILES => RpcReply::value(
                &interns
                    .files(
                        id,
                        params
                            .get("history")
                            .and_then(|v| v.as_bool())
                            .unwrap_or(false),
                    )
                    .map_err(failure)?,
            ),
            // Every event unless `pending` asks for only the ones
            // still to acknowledge; callers from before it get all.
            zuse_protocol::control::INTERN_EVENTS => {
                let events = serde_json::to_value(interns.events(id).map_err(failure)?)
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                let pending = flag("pending");
                RpcReply::value(&zuse_protocol::interns::pending_events(events, !pending))
            }
            zuse_protocol::control::INTERN_THREAD => {
                let chat = params
                    .get("chatId")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| RpcError::BadParams("chatId is required".into()))?;
                RpcReply::value(&interns.read_cloud_thread(id, chat).map_err(failure)?)
            }
            zuse_protocol::control::INTERN_ISSUE => {
                // Without an issue: the compact list when `list` asks
                // for it (open issues, closed ones too with `closed`),
                // else the whole board as callers from before it read.
                let Some(issue) = params.get("issueId").and_then(|v| v.as_str()) else {
                    if flag("list") {
                        let intern = serde_json::to_value(interns.get(id).map_err(failure)?)
                            .map_err(|e| RpcError::Failed(e.to_string()))?;
                        return RpcReply::value(&zuse_protocol::interns::board_list(
                            &intern,
                            flag("closed"),
                        ));
                    }
                    return RpcReply::value(&interns.coordinator_state(id).map_err(failure)?);
                };
                let intern = interns.get(id).map_err(failure)?;
                RpcReply::value(
                    intern
                        .issues
                        .iter()
                        .find(|i| i.id == issue || i.code() == issue)
                        .ok_or_else(|| RpcError::Failed("issue not found".into()))?,
                )
            }
            zuse_protocol::control::INTERN_DIGEST => {
                let limit = params
                    .get("limit")
                    .and_then(|v| v.as_u64())
                    .map(|v| {
                        usize::try_from(v).map_err(|_| RpcError::BadParams("invalid limit".into()))
                    })
                    .transpose()?;
                RpcReply::value(&interns.digest(id, limit).map_err(failure)?)
            }
            _ => {
                let ids: Vec<String> = serde_json::from_value(
                    params
                        .get("eventIds")
                        .cloned()
                        .unwrap_or(serde_json::json!([])),
                )
                .map_err(|e| RpcError::BadParams(e.to_string()))?;
                interns.acknowledge(id, &ids).map_err(failure)?;
                RpcReply::value(&serde_json::json!({"ok":true}))
            }
        }
    }
}

/// Runs synchronous Interns engine work off the runtime's workers: it takes
/// std locks and may wait on the network, and a parked worker can stall the
/// very runtime that answers it.
pub(crate) async fn blocking_interns<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, RpcError> + Send + 'static,
) -> Result<T, RpcError> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|_| RpcError::Failed("Intern request could not finish".into()))?
}
