//! Host-authorized control plane access. No access token crosses the viewport RPC boundary.
mod allocation_retry;
mod cache_scope;
#[cfg(unix)]
pub mod checkout_sync;
pub mod environment;
pub mod events;
pub(crate) mod failure_log;
#[cfg(unix)]
pub mod handoff;
pub mod hosted;
pub mod identity;
mod intern_relay;
pub mod launch;
#[cfg(unix)]
pub mod local_terminal;
pub(crate) mod messages;
#[cfg(unix)]
pub mod mirror;
pub mod poof_proxy;
mod publications;
mod recreation;
mod repair;
mod runtime_update;
#[cfg(not(target_arch = "wasm32"))]
mod sidebar_cache;
#[cfg(unix)]
pub mod sync;
pub(crate) use intern_relay::call as intern_call;
pub mod task_commands;
mod unknown_outcome;
#[cfg(test)]
mod workspace_missing_tests;
// The cloud modules share this account authority, independently of workspace login.
use anyhow::{Result, ensure};
use cache_scope::CacheScope;
use identity::CloudIdentity as Auth;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{Arc, OnceLock},
    time::Duration,
};
use zuse_model::cloud::{Head, Workspace};

/// Keep HTTP status private until an authoritative route can give it domain meaning.
/// A refusal from the cloud service: its HTTP status and the `error` code from its JSON
/// body, when it gave one. A conflict keeps the server's error code: "busy" is only right
/// when the server gave no reason. Callers that explain refusals themselves read it with
/// `downcast_ref` (see [`CloudApi::request_unmapped`]).
#[derive(Debug)]
pub(crate) struct CloudHttpFailure(reqwest::StatusCode, Option<String>);
/// The cloud service could not be reached at all (no connection, a dropped
/// or timed-out request): the request may never have arrived. Its text is the
/// one every caller already shows.
#[derive(Debug)]
pub(crate) struct CloudUnreachable(&'static str);
impl std::fmt::Display for CloudUnreachable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}
impl std::error::Error for CloudUnreachable {}
/// A message the cloud service could not be reached for travels to the app
/// with its own code, so it waits for the connection and is sent again under
/// its same command id instead of reading as refused.
fn task_command_unreachable(error: anyhow::Error) -> anyhow::Error {
    if task_command_not_admitted(&error) {
        zuse_rpc::RpcError::Capability(zuse_protocol::cloud_task_commands::TASK_UNREACHABLE.into())
            .into()
    } else {
        error
    }
}
/// Whether a failed task-command request left nothing newly admitted, so the
/// same request (same command id) may be sent again. Admission is one
/// transaction and idempotent by command id: a replay of an admitted command
/// returns its stored acceptance, never a second message.
///
/// - not reached at all (no connection, dropped or timed-out request);
/// - a server error, or a proxy's 502/503/504 during a deploy;
/// - a request timeout or rate limit.
///
/// A refusal with its own 4xx code is final and is never retried.
pub(crate) fn task_command_not_admitted(error: &anyhow::Error) -> bool {
    error.downcast_ref::<CloudUnreachable>().is_some()
        || error
            .downcast_ref::<CloudHttpFailure>()
            .is_some_and(|CloudHttpFailure(status, _)| {
                status.is_server_error() || matches!(status.as_u16(), 408 | 429)
            })
}
/// Only a structured refusal from the account API confirms loss of access.
fn scope_refused(status: u16, code: Option<&str>) -> bool {
    matches!(
        (status, code),
        (
            403,
            Some(
                "workspace_access_denied"
                    | "cloud_workspace_access_denied"
                    | "organization_access_denied"
                    | "organization_workspaces_disabled"
                    // Older cloud APIs return the enrollment-specific codes.
                    | "github_installation_unavailable"
                    | "github_enrollment_identity_mismatch"
                    | "github_organization_membership_required"
                    | "account_event_scope_changed"
                    | "workspace_closing"
            )
        )
    )
}
fn withdraws_access(failure: &CloudHttpFailure) -> bool {
    scope_refused(failure.status(), failure.code())
}
fn is_catalog_list(path: &[&str]) -> bool {
    matches!(path, ["v1", "cloud", "projects" | "workspaces"])
}
/// What the answer to a chat list is remembered under.
const OPEN_CHATS: &str = "workspaces";
const ALL_CHATS: &str = "workspaces-archived";
/// A chat list asks for chats only: Intern computers belong to their Interns
/// (`CloudInternComputers`), never to a chat list. It leaves the archived ones
/// out unless it is for a page that shows them.
fn catalog_query(route_key: &str) -> Vec<(String, String)> {
    let archived = match route_key {
        OPEN_CHATS => "false",
        ALL_CHATS => "true",
        _ => return vec![],
    };
    vec![
        (
            zuse_protocol::interns::CHATS_ONLY_QUERY.into(),
            "true".into(),
        ),
        (
            zuse_protocol::interns::ARCHIVED_QUERY.into(),
            archived.into(),
        ),
    ]
}
/// Prefix of a conflict the app can't explain; the server's code follows.
pub(crate) const CLOUD_CONFLICT_PREFIX: &str = "Cloud couldn't do this right now";
impl CloudHttpFailure {
    pub(crate) fn status(&self) -> u16 {
        self.0.as_u16()
    }
    pub(crate) fn code(&self) -> Option<&str> {
        self.1.as_deref()
    }
    /// The stable reason shown with a failure: `http <status> <code>`.
    pub(crate) fn reason(&self) -> String {
        match self.1.as_deref() {
            Some(code) => format!("http {} {code}", self.0.as_u16()),
            None => format!("http {}", self.0.as_u16()),
        }
    }
    fn from_body(status: reqwest::StatusCode, body: &[u8]) -> Self {
        let code = serde_json::from_slice::<Value>(body)
            .ok()
            .and_then(|value| {
                value["error"]
                    .as_str()
                    .filter(|code| {
                        !code.is_empty()
                            && code.len() <= 128
                            && code
                                .bytes()
                                .all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-')
                    })
                    .map(str::to_owned)
            });
        Self(status, code)
    }
}
/// What a known conflict means for the user.
fn conflict_message(code: &str) -> Option<&'static str> {
    if let Some(message) = task_rejection(code) {
        return Some(message);
    }
    Some(match code {
        "cloud_lifecycle_in_progress"
        | "cloud_lifecycle_quiescence_required"
        | "cloud_lifecycle_transition_unavailable" => {
            "This computer is pausing, archiving or waking. Try again when it finishes."
        }
        "cloud_lifecycle_runtime_update_required" | "cloud_delete_runtime_update_required" => {
            "This computer needs an update before it can do that."
        }
        "cloud_computer_setup_incomplete" => {
            "This computer never finished setting up. Archive or delete this chat, or start a new one."
        }
        "cloud_archive_without_computer" => {
            "This chat was archived before its computer finished setting up, so there's no computer to bring back. Start a new chat to continue."
        }
        "cloud_lifecycle_provider_unsupported" => {
            "This computer's provider can't pause, archive or wake it."
        }
        "cloud_workspace_deleted" => "This computer was deleted.",
        "cloud_archive_state_changed" => {
            "This computer changed while it was being archived. Try again."
        }
        "computer_recreation_in_progress" => {
            "This computer is being recreated. Try again when it finishes."
        }
        "cloud_allocation_retry_unavailable"
        | "cloud_allocation_retry_not_required"
        | "cloud_allocation_retry_outcome_unknown" => {
            "This computer's start can't be retried right now. Reopen it to see its current state."
        }
        _ => return None,
    })
}
/// Generic text for a refusal that is about access to this workspace.
const NO_WORKSPACE_ACCESS: &str = "You do not have access to this workspace.";
/// What a known refusal (403) means for the user. `None` for codes the app
/// can't explain; their code is shown so the reason is never lost.
fn forbidden_message(code: &str) -> Option<&'static str> {
    Some(match code {
        "workspace_access_denied"
        | "cloud_workspace_access_denied"
        | "organization_access_denied" => NO_WORKSPACE_ACCESS,
        "organization_workspaces_disabled" => {
            "Cloud computers aren't enabled for this organization."
        }
        "cloud_usage_hold" => {
            "You've used all your Cloud machine minutes for this period. Upgrade or add overage in Settings → Billing."
        }
        "workspace_plan_required" => {
            "This workspace needs a paid plan. Open Settings → Billing to upgrade."
        }
        "cloud_entitlement_required" => {
            "Your Cloud plan has ended. Renew it in Settings → Billing to use cloud computers."
        }
        "cloud_billing_hold" | "cloud_billing_period_missing" => {
            "Your Cloud plan needs attention. Check Settings → Billing."
        }
        "shared_credit_exhausted" => {
            "Your Cloud credit is used up. Add credit in Settings → Billing."
        }
        "cloud_size_not_available" | "cloud_size_requires_cloud_max" => {
            "This computer size is unavailable. Choose another size."
        }
        "agent_connection_owner_mismatch" => {
            "This chat's agent account isn't available to you. Pick another account in the model picker."
        }
        "github_account_changed" | "github_identity_changed" => {
            "Your GitHub account changed. Reconnect GitHub in Settings → Cloud computer → Repositories, then try again."
        }
        "github_repository_access_denied" => {
            "This repository isn't reachable through your GitHub connection. Grant access in Settings → Cloud computer → Repositories."
        }
        _ => return None,
    })
}
impl std::fmt::Display for CloudHttpFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.0.as_u16() == 409
            && let Some(code) = self.1.as_deref()
        {
            return match conflict_message(code) {
                Some(message) => f.write_str(message),
                None => write!(f, "{CLOUD_CONFLICT_PREFIX} ({code}). Try again."),
            };
        }
        if self.0.as_u16() == 403
            && let Some(code) = self.1.as_deref()
        {
            return match forbidden_message(code) {
                Some(message) => f.write_str(message),
                None => write!(f, "Cloud didn't allow this ({code})."),
            };
        }
        f.write_str(match self.0.as_u16() {
            401 => "Cloud could not verify your session. Reconnect in Settings → General.",
            403 => NO_WORKSPACE_ACCESS,
            409 => "The workspace is busy. Wait for its current operation to finish.",
            // Anything else names its status and code, never only "unavailable".
            _ => {
                return write!(
                    f,
                    "Cloud service is unavailable. Try again. ({})",
                    self.reason()
                );
            }
        })
    }
}
impl std::error::Error for CloudHttpFailure {}

/// The server definitively refused a cloud message or attachment; the text
/// says why. Carried as a type so RPC layers keep it instead of a generic
/// "not confirmed" message.
#[derive(Debug)]
pub(crate) struct TaskRejection(pub &'static str);
impl std::fmt::Display for TaskRejection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}
impl std::error::Error for TaskRejection {}
impl TaskRejection {
    pub(crate) fn rpc(&self) -> zuse_rpc::RpcError {
        zuse_rpc::RpcError::Capability(format!(
            "{}{}",
            zuse_protocol::cloud_task_commands::TASK_REJECTED_PREFIX,
            self.0
        ))
    }
}

/// What a rejected cloud message or attachment means for the user.
fn task_rejection(code: &str) -> Option<&'static str> {
    Some(match code {
        "workspace_plan_required" => {
            "This workspace needs a paid plan. Open Settings → Billing to upgrade."
        }
        "cloud_task_permission_policy_changed" | "cloud_task_permission_policy_invalid" => {
            "This access mode can't be used for this task. Pick another access mode and send again."
        }
        "cloud_task_model_not_installed" | "cloud_task_model_catalog_missing" => {
            "This computer doesn't have that model. Pick another model and send again."
        }
        "managed_inference_subscription_required" => {
            "Zuse credit models require a paid Cloud or Cloud Max subscription for this workspace."
        }
        "cloud_task_model_required" | "cloud_task_agent_required" => {
            "Choose an agent and model for this task, then send again."
        }
        "workspace_model_connection_required_for_shared_edit" => {
            "Connect an account for this agent in Workspace settings, or ask an owner or admin to connect one."
        }
        "workspace_model_personal_history_requires_new_chat" => {
            "Start a new cloud chat with a workspace connection before sharing Edit access."
        }
        "cloud_task_model_reasoning_invalid" => {
            "That reasoning level isn't available for this model. Pick another and send again."
        }
        "cloud_task_upload_limit" => {
            "Too many attachments are still uploading. Wait for them to finish, then send again."
        }
        "invalid_launch_asset" => "This attachment couldn't be uploaded. Try attaching it again.",
        "cloud_task_assets_too_large" => zuse_protocol::cloud_assets::TOO_LARGE_MESSAGE,
        // The computer couldn't find a delivered message's file. The app
        // sends it again on its own while it still has the file; this is
        // what's left when it can't.
        "cloud_command_upload_missing" | "cloud_command_upload_outside_uploads" => {
            "Couldn't find an attached file on the computer. Attach it again to send."
        }
        "cloud_command_assets_too_many" => {
            "Too many attachments for one message, so it didn't run. Remove some and send again."
        }
        "cloud_command_assets_too_large" => {
            "These attachments are too large together, so this message didn't run. Remove some and send again."
        }
        "cloud_command_agent_changed"
        | "cloud_command_model_changed"
        | "cloud_command_agent_not_installed"
        | "cloud_command_agent_catalog_invalid"
        | "cloud_model_catalog_update_invalid" => {
            "This computer can't run that agent or model, so this message didn't run. Pick another and send again."
        }
        "cloud_command_permission_policy_changed" | "cloud_command_permission_policy_missing" => {
            "This access mode can't be used for this task, so this message didn't run. Pick another access mode and send again."
        }
        // A workspace created before server message admission accepts only
        // its first message; later ones can never be admitted there.
        "server_command_admission_update_required" => {
            "This chat was started before Cloud messaging was enabled for its computer. Start a new chat to continue."
        }
        "cloud_command_policy_or_runtime_fenced"
        | "cloud_command_checkout_fenced"
        | "cloud_command_admission_update_required"
        | "cloud_command_thread_missing"
        | "cloud_canonical_command_binding_required"
        | "cloud_conversation_scope_rejected"
        | "cloud_interrupt_target_invalid"
        | "cloud_control_runtime_binding_invalid"
        | "command-admission-rejected" => {
            "The computer couldn't accept this message, so it didn't run. Send it again."
        }
        zuse_protocol::cloud_task_commands::RUNTIME_OUTDATED => {
            "This computer is on an older version that can't take files or a different access mode yet. Send without them for now; it will update itself soon."
        }
        zuse_protocol::cloud_runtime_updates::RUNTIME_UPDATING => {
            "Updating this computer to take this message. It will be ready in a few seconds; send it again then."
        }
        zuse_protocol::cloud_runtime_updates::RUNTIME_UPDATE_UNAVAILABLE => {
            "This computer needs an update to take files or a different access mode. Use Update computer."
        }
        _ => return None,
    })
}

/// Why a cloud call could not get a current access token, in words that say
/// what helps. A network miss (or the account's short cooldown after one)
/// keeps the saved sign-in and clears up on its own, so it must not read as a
/// broken session; only a missing or revoked sign-in asks for a new one.
fn session_error(error: anyhow::Error) -> anyhow::Error {
    use crate::account::AccountError;
    use zuse_protocol::cloud::{SESSION_RENEWAL_UNAVAILABLE, SESSION_SIGNED_OUT};
    match (
        error.downcast_ref::<AccountError>(),
        error.downcast_ref::<zuse_rpc::TokenError>(),
    ) {
        (Some(AccountError::SignedOut), _) | (_, Some(zuse_rpc::TokenError::SignedOut)) => {
            anyhow::anyhow!(SESSION_SIGNED_OUT)
        }
        (Some(AccountError::Changed), _) => {
            anyhow::anyhow!("Your account changed. Reopen this view.")
        }
        (Some(_), _) | (_, Some(_)) => anyhow::anyhow!(SESSION_RENEWAL_UNAVAILABLE),
        // Already a sentence for the owner (an account switch mid-call).
        (None, None) => error,
    }
}

pub(crate) fn rpc_error(error: anyhow::Error) -> zuse_rpc::RpcError {
    if let Some(rejection) = error.downcast_ref::<TaskRejection>() {
        return rejection.rpc();
    }
    if let Some(unknown) = error.downcast_ref::<unknown_outcome::UnknownOutcome>() {
        return unknown.rpc();
    }
    match error.downcast::<zuse_rpc::RpcError>() {
        Ok(error) => error,
        Err(error) => zuse_rpc::RpcError::Failed(error.to_string()),
    }
}

pub const DEFAULT_API_URL: &str = crate::api_origins::DEFAULT_CLOUD_API_URL;

/// The cloud origin this process's engine talks to, in the exact form its
/// replies carry as `apiOrigin`. Resolved like the engine itself
/// (`ZUSE_CLOUD_API_URL`, else `ZUSE_API_URL`, else the default), so a
/// staging profile that only sets `ZUSE_API_URL` is not mistaken for
/// production.
pub fn configured_api_origin() -> String {
    canonical_origin(&crate::api_origins::from_env().cloud)
}

pub(crate) fn shared_api_origin() -> Option<String> {
    CloudApi::shared()
        .ok()
        .map(|api| api.origin.as_str().to_owned())
}

fn canonical_origin(origin: &str) -> String {
    reqwest::Url::parse(origin)
        .map(|url| url.as_str().to_owned())
        .unwrap_or_else(|_| origin.to_owned())
}

/// What a request for a cloud computer gets while the kill switch is on.
pub const BETA_MESSAGE: &str = "Cloud computers are turned off in this app.";

/// Cloud computers are on against every cloud, production included. Who may
/// use them is the cloud's call: it requires an active Cloud subscription.
/// `ZUSE_CLOUD_BETA=0` turns them off in this process as a kill switch.
pub fn beta_enabled() -> bool {
    beta_enabled_for(std::env::var("ZUSE_CLOUD_BETA").ok().as_deref())
}

fn beta_enabled_for(flag: Option<&str>) -> bool {
    !matches!(
        flag.map(|v| v.trim().to_ascii_lowercase()).as_deref(),
        Some("0" | "false" | "off" | "no")
    )
}

const CREATE_LIMIT_REJECTED: &str =
    "This staging account has reached its computer limit. Your new message has not been queued.";
const CREATE_REPOSITORY_REJECTED: &str = "This repository is not available through your connected GitHub App. Choose a connected repository. Your new message has not been queued.";
const CREATE_GITHUB_REJECTED: &str =
    "Connect GitHub before starting this cloud chat. Your new message has not been queued.";

/// Only these explicit admission rejections can release a retained create key.
/// Network failures and generic conflicts remain uncertain and preserve the key.
pub fn definitive_create_rejection(message: &str) -> Option<&'static str> {
    match message {
        CREATE_LIMIT_REJECTED => Some("staging_candidate_computer_limit"),
        CREATE_REPOSITORY_REJECTED => Some("github_repository_access_denied"),
        CREATE_GITHUB_REJECTED => Some("github_runtime_credentials_required"),
        _ => None,
    }
}

pub const LIST: &str = zuse_protocol::methods::CLOUD_WORKSPACES;
pub const READ: &str = zuse_protocol::methods::CLOUD_HISTORY;
/// Where saved cloud chat history lives. A named profile (`ZUSE_DATA_DIR`,
/// e.g. the shared staging profile) keeps its own copy, so one profile's
/// sign-out never wipes another's. Within a root, entries are scoped by API
/// origin, workspace scope and account.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn native_history_cache_root() -> Option<std::path::PathBuf> {
    let var = |name| std::env::var_os(name).filter(|value| !value.is_empty());
    var("ZUSE_CLOUD_HISTORY_CACHE_ROOT")
        .map(std::path::PathBuf::from)
        .or_else(|| {
            var("ZUSE_DATA_DIR")
                .map(|dir| std::path::PathBuf::from(dir).join("cache/cloud-history"))
        })
        .or_else(|| {
            var("HOME").map(|home| std::path::PathBuf::from(home).join(".zuse/cache/cloud-history"))
        })
}
const MAX_ETAG_CACHE_ENTRIES: usize = 64;

/// Explicit native sign-out clears the profile cache.
#[cfg(not(target_arch = "wasm32"))]
pub fn clear_native_history_cache() -> Result<()> {
    sidebar_cache::clear_all();
    if let Some(root) = native_history_cache_root() {
        zuse_cloud_projection::reader::Reader::clear_native_cache(&root)?;
    }
    Ok(())
}
fn invalidate_catalog(scope: CacheScope<'_>, clear_history: impl FnOnce()) {
    scope.invalidate(|| {
        #[cfg(not(target_arch = "wasm32"))]
        if !scope.hosted {
            sidebar_cache::clear_scope(scope);
        }
        clear_history();
    });
}
/// Invalidate saved history only for this API, actor and organization.
#[cfg(not(target_arch = "wasm32"))]
fn invalidate_native_history(scope: CacheScope<'_>, workspaces: Option<&[&str]>) {
    if !scope.hosted
        && let Some(root) = native_history_cache_root()
    {
        let organization = scope.organization.map(|org| format!("organization:{org}"));
        let _ = zuse_cloud_projection::reader::Reader::invalidate_native_scope(
            &root,
            scope.origin,
            organization.as_deref(),
            scope.account,
            workspaces,
        );
    }
}
pub const CLEANUP_MIRROR: &str = zuse_protocol::methods::CLOUD_CLEANUP_MIRROR;
pub const DELETE: &str = zuse_protocol::methods::CLOUD_DELETE;
pub const UNARCHIVE: &str = zuse_protocol::methods::CLOUD_UNARCHIVE;
pub const ARCHIVE: &str = zuse_protocol::methods::CLOUD_ARCHIVE;
pub struct CloudApi {
    account_events: events::Manager,
    task_commands: task_commands::Manager,
    origin: reqwest::Url,
    http: reqwest::Client,
    history: zuse_cloud_projection::reader::Reader,
    etag_cache:
        std::sync::Mutex<HashMap<(String, Option<String>, &'static str), (u64, String, Value)>>,
    loopback: bool,
    hosted: bool,
    /// Where this deployment serves Slack sign-in when that is not `origin`.
    slack_origin: Option<url::Origin>,
    environments: environment::Manager,
    #[cfg(unix)]
    mirrors: mirror::Manager,
    #[cfg(unix)]
    syncs: sync::Manager,
    #[cfg(unix)]
    checkouts: checkout_sync::Manager,
    #[cfg(unix)]
    local_terminals: Arc<local_terminal::Manager>,
}
impl CloudApi {
    pub fn new(origin: &str) -> Result<Self> {
        let history = zuse_cloud_projection::reader::Reader::new(origin)?;
        let origin = reqwest::Url::parse(origin)?;
        let loopback = origin.host_str().is_some_and(|h| {
            h == "localhost"
                || h.parse::<std::net::IpAddr>()
                    .is_ok_and(|ip| ip.is_loopback())
        });
        Ok(Self {
            account_events: events::Manager::default(),
            task_commands: task_commands::Manager::default(),
            origin,
            http: reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(Duration::from_secs(20))
                .build()?,
            history,
            etag_cache: std::sync::Mutex::new(HashMap::new()),
            loopback,
            hosted: false,
            slack_origin: None,
            environments: environment::Manager::default(),
            #[cfg(unix)]
            syncs: sync::Manager::default(),
            #[cfg(unix)]
            checkouts: checkout_sync::Manager::default(),
            #[cfg(unix)]
            local_terminals: Arc::default(),
            #[cfg(unix)]
            mirrors: mirror::Manager::new(
                std::env::var_os("ZUSE_CLOUD_MIRROR_ROOT")
                    .map(std::path::PathBuf::from)
                    .unwrap_or_else(|| {
                        std::env::var_os("HOME")
                            .map(std::path::PathBuf::from)
                            .unwrap_or_else(std::env::temp_dir)
                            .join(".zuse/cloud")
                    }),
            ),
        })
    }
    pub(crate) fn hosted(origin: &str) -> Result<Self> {
        let mut api = Self::new(origin)?;
        api.hosted = true;
        api.task_commands = task_commands::Manager::hosted();
        Ok(api)
    }
    pub(crate) fn hosted_with_client(origin: &str, http: reqwest::Client) -> Result<Self> {
        let mut api = Self::hosted(origin)?;
        api.http = http;
        Ok(api)
    }
    pub(crate) fn shared() -> Result<Arc<Self>> {
        static API: OnceLock<Result<Arc<CloudApi>, String>> = OnceLock::new();
        API.get_or_init(|| {
            Self::new(&crate::api_origins::from_env().cloud)
                .map(Arc::new)
                .map_err(|_| "Cloud service configuration is invalid.".into())
        })
        .clone()
        .map_err(anyhow::Error::msg)
    }
    fn local_cleanup(&self, account: &str, row: &mut Workspace, retry: bool) {
        if self.hosted {
            return;
        }
        let admitted = matches!(row.state.as_str(), "archived" | "deleting" | "deleted");
        #[cfg(unix)]
        {
            self.local_terminals.observe(account, row);
            row.local_mirror_cleanup =
                self.mirrors
                    .observe(account, &row.workspace_id, admitted, retry);
            self.syncs.observe(account, row);
        }
        #[cfg(not(unix))]
        {
            let _ = (account, row, retry, admitted);
        }
    }
    /// The list of open chats says nothing of one archived or deleted
    /// elsewhere. A chat that left it while it still has a folder, a sync or a
    /// terminal on this computer is looked up, once, and cleaned up here.
    #[cfg(unix)]
    async fn clean_up_left_chats(&self, token: &str, account: &str, open: &[String]) {
        let mut here = self.syncs.workspaces(account);
        here.extend(self.local_terminals.workspaces(account));
        let left = self.mirrors.left(account, here, open).await;
        if left.is_empty() {
            return;
        }
        let listed = self
            .request_conditional_json(
                token,
                account,
                None,
                ALL_CHATS,
                &["v1", "cloud", "workspaces"],
            )
            .await;
        let listed = match listed {
            Ok(value) => value,
            Err(error) => {
                tracing::debug!(%error, "chats that left the list were not looked up");
                return;
            }
        };
        self.mirrors.looked_up(account, &left);
        for row in listed["workspaces"].as_array().into_iter().flatten() {
            if row["workspaceId"]
                .as_str()
                .is_some_and(|id| left.contains(id))
                && let Ok(mut row) = serde_json::from_value::<Workspace>(row.clone())
            {
                self.local_cleanup(account, &mut row, false);
            }
        }
    }
    async fn request(&self, token: &str, path: &[&str], body: Option<Value>) -> Result<Value> {
        self.request_scoped(token, path, body, None, &[]).await
    }
    async fn request_scoped(
        &self,
        token: &str,
        path: &[&str],
        body: Option<Value>,
        organization: Option<&str>,
        query: &[(String, String)],
    ) -> Result<Value> {
        let verb = if body.is_some() {
            reqwest::Method::POST
        } else {
            reqwest::Method::GET
        };
        self.request_scoped_verb(token, path, body, organization, query, verb)
            .await
    }
    /// Whether `auth` can call this cloud service: a signed-in account, or any local profile
    /// on a loopback development service.
    pub(crate) fn signed_in(&self, auth: &Auth) -> bool {
        (auth.workos_enabled() || self.loopback) && auth.user_id().is_some()
    }
    /// Sends one request and reads its whole body, whatever the status. Not reaching the
    /// service at all is a `CloudUnreachable`.
    async fn exchange(
        &self,
        token: &str,
        path: &[&str],
        body: Option<Value>,
        organization: Option<&str>,
        query: &[(String, String)],
        verb: reqwest::Method,
    ) -> Result<(reqwest::StatusCode, Vec<u8>)> {
        let (status, _, bytes) = self
            .exchange_conditional(token, path, body, organization, query, verb, None)
            .await?;
        Ok((status, bytes))
    }
    async fn exchange_conditional(
        &self,
        token: &str,
        path: &[&str],
        body: Option<Value>,
        organization: Option<&str>,
        query: &[(String, String)],
        verb: reqwest::Method,
        if_none_match: Option<&str>,
    ) -> Result<(reqwest::StatusCode, Option<String>, Vec<u8>)> {
        let mut url = self.origin.clone();
        url.path_segments_mut()
            .map_err(|_| anyhow::anyhow!("Cloud service configuration is invalid."))?
            .clear()
            .extend(path.iter().copied());
        let logged_verb = verb.clone();
        let request = self.http.request(verb, url);
        let request = if let Some(body) = body {
            request.json(&body)
        } else {
            request
        };
        let request = request.query(query);
        // Every request names its workspace (docs/adr/0001); no organization
        // means the account's legacy personal space.
        let request = request.header("x-zuse-workspace", workspace_header(organization));
        let request = if let Some(etag) = if_none_match {
            request.header(reqwest::header::IF_NONE_MATCH, etag)
        } else {
            request
        };
        let mut response = request.bearer_auth(token).send().await.map_err(|error| {
            failure_log::transport_failure(&logged_verb, path, "send", &error.without_url());
            CloudUnreachable("Cloud service is unavailable. Try again.")
        })?;
        let status = response.status();
        let etag = response
            .headers()
            .get(reqwest::header::ETAG)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
        if status == reqwest::StatusCode::NOT_MODIFIED {
            return Ok((status, etag, Vec::new()));
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|error| {
            failure_log::transport_failure(&logged_verb, path, "body", &error.without_url());
            CloudUnreachable("Cloud service is unavailable.")
        })? {
            ensure!(
                bytes.len() + chunk.len() <= 8 * 1024 * 1024,
                "Cloud response is too large."
            );
            bytes.extend_from_slice(&chunk);
        }
        if !status.is_success() {
            let failure = CloudHttpFailure::from_body(status, &bytes);
            failure_log::http_failure(&logged_verb, path, failure.status(), failure.code());
        }
        Ok((status, etag, bytes))
    }
    fn cache_scope<'a>(
        &'a self,
        account: &'a str,
        organization: Option<&'a str>,
    ) -> CacheScope<'a> {
        CacheScope {
            origin: self.origin.as_str(),
            account,
            organization,
            hosted: self.hosted,
        }
    }
    fn etag_cached(
        &self,
        scope: CacheScope<'_>,
        revision: u64,
        route_key: &'static str,
    ) -> Option<(String, Value)> {
        self.etag_cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&(
                scope.account.to_owned(),
                scope.organization.map(str::to_owned),
                route_key,
            ))
            .filter(|(entry_revision, _, _)| *entry_revision == revision)
            .map(|(_, etag, value)| (etag.clone(), value.clone()))
    }
    fn etag_store(
        &self,
        scope: CacheScope<'_>,
        revision: u64,
        route_key: &'static str,
        etag: String,
        value: Value,
    ) {
        scope.if_current(revision, || {
            let mut cache = self
                .etag_cache
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let key = (
                scope.account.to_owned(),
                scope.organization.map(str::to_owned),
                route_key,
            );
            if !cache.contains_key(&key) && cache.len() >= MAX_ETAG_CACHE_ENTRIES {
                if let Some(evict) = cache.keys().next().cloned() {
                    cache.remove(&evict);
                }
            }
            cache.insert(key, (revision, etag, value));
        });
    }
    async fn request_conditional_json(
        &self,
        token: &str,
        account: &str,
        organization: Option<&str>,
        route_key: &'static str,
        path: &[&str],
    ) -> Result<Value> {
        let scope = self.cache_scope(account, organization);
        let revision = scope.revision();
        let cached = self.etag_cached(scope, revision, route_key);
        let query = catalog_query(route_key);
        let (mut status, mut etag, mut bytes) = self
            .exchange_conditional(
                token,
                path,
                None,
                organization,
                &query,
                reqwest::Method::GET,
                cached.as_ref().map(|(tag, _)| tag.as_str()),
            )
            .await?;
        if status == reqwest::StatusCode::NOT_MODIFIED {
            if let Some((_, cached_value)) = cached {
                return scope
                    .if_current(revision, || cached_value)
                    .ok_or_else(|| anyhow::anyhow!("Cloud access changed. Refresh the catalog."));
            }
            (status, etag, bytes) = self
                .exchange_conditional(
                    token,
                    path,
                    None,
                    organization,
                    &query,
                    reqwest::Method::GET,
                    None,
                )
                .await?;
        }
        if !status.is_success() {
            let failure = CloudHttpFailure::from_body(status, &bytes);
            let refusal = if withdraws_access(&failure) {
                Some(zuse_protocol::cloud::CATALOG_SCOPE_REFUSED)
            } else if matches!(
                (failure.status(), failure.code()),
                (
                    401,
                    Some("missing_bearer" | "invalid_workos_token" | "account_deleted")
                )
            ) {
                Some(zuse_protocol::cloud::CATALOG_SESSION_REFUSED)
            } else {
                None
            };
            if let Some(code) = refusal {
                invalidate_catalog(scope, || {
                    #[cfg(not(target_arch = "wasm32"))]
                    invalidate_native_history(scope, None);
                });
                if is_catalog_list(path) {
                    return Err(zuse_rpc::RpcError::Capability(code.into()).into());
                }
            }
            return Err(failure.into());
        }
        let value: Value = serde_json::from_slice(&bytes)?;
        ensure!(
            scope.revision() == revision,
            "Cloud access changed. Refresh the catalog."
        );
        if let Some(etag) = etag {
            self.etag_store(scope, revision, route_key, etag, value.clone());
        }
        Ok(value)
    }
    /// A request whose refusal the caller explains itself: any non-success answer is a
    /// [`CloudHttpFailure`] carrying the status and the body's error code, never one of the
    /// path-specific sentences [`Self::request_scoped_verb`] picks.
    pub(crate) async fn request_unmapped(
        &self,
        token: &str,
        path: &[&str],
        body: Option<Value>,
        organization: Option<&str>,
        verb: reqwest::Method,
    ) -> Result<Value> {
        let (status, bytes) = self
            .exchange(token, path, body, organization, &[], verb)
            .await?;
        if !status.is_success() {
            return Err(CloudHttpFailure::from_body(status, &bytes).into());
        }
        if bytes.is_empty() {
            return Ok(Value::Null);
        }
        Ok(serde_json::from_slice(&bytes)?)
    }
    async fn request_scoped_verb(
        &self,
        token: &str,
        path: &[&str],
        body: Option<Value>,
        organization: Option<&str>,
        query: &[(String, String)],
        verb: reqwest::Method,
    ) -> Result<Value> {
        let creating_workspace =
            verb == reqwest::Method::POST && path.len() == 3 && path[2] == "workspaces";
        let (status, bytes) = self
            .exchange(token, path, body, organization, query, verb)
            .await?;
        if !status.is_success() {
            // A catch-all sentence below still names the status and code.
            let reason = CloudHttpFailure::from_body(status, &bytes).reason();
            // Sharing outcomes are stable codes the client acts on (refresh on a
            // stale revision, hide controls when not the creator).
            if path.len() == 5 && path[2] == "workspaces" && path[4] == "sharing" {
                let error: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
                if let Some(code) = error["error"]
                    .as_str()
                    .filter(|code| code.starts_with("chat_sharing_"))
                {
                    return Err(zuse_rpc::RpcError::Capability(code.to_owned()).into());
                }
            }
            // Cloud phone settings name their outcome (key rejected, plan
            // required) so the settings card can say what to do next.
            if path.starts_with(&["v1", "cloud", "phones"]) {
                let error: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
                if let Some(code) = error["error"]
                    .as_str()
                    .filter(|code| code.starts_with("cloud_phone"))
                {
                    return Err(zuse_rpc::RpcError::Capability(code.to_owned()).into());
                }
                // No phone routes at all: this cloud service doesn't offer them.
                if status.as_u16() == 404 {
                    return Err(
                        zuse_rpc::RpcError::Capability("cloud_phones_missing".into()).into(),
                    );
                }
            }
            // Connected clouds name their outcome (key refused, still in use)
            // so the dialog can say what to do next.
            if path.starts_with(&["v1", "cloud", "provider-connections"]) {
                let error: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
                if let Some(code) = error["error"]
                    .as_str()
                    .filter(|code| code.contains("provider_connection"))
                {
                    return Err(zuse_rpc::RpcError::Capability(code.to_owned()).into());
                }
                // No such routes: this cloud service doesn't offer them.
                if status.as_u16() == 404 {
                    return Err(zuse_rpc::RpcError::Capability(
                        "provider_connections_missing".into(),
                    )
                    .into());
                }
            }
            if path.last() == Some(&"tool-output") {
                let body: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
                if body["error"] == "tool_output_not_published" {
                    anyhow::bail!("This output has not finished syncing. Retry shortly.");
                }
            }
            if path.get(2) == Some(&"agents") {
                let error: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
                anyhow::bail!(
                    "{}",
                    match error["error"].as_str() {
                        Some("cloud_agent_connection_writes_disabled") =>
                            "Agent connections are not enabled on this service yet.",
                        Some("invalid_agent_connection" | "invalid_device_login") =>
                            "Check the credential and sign-in method for this agent.",
                        Some("agent_connection_idempotency_conflict") =>
                            "This connection request already has a different result. Refresh connections before retrying.",
                        Some("agent_login_not_found" | "agent_connection_not_found") =>
                            "This connection is no longer available. Refresh and try again.",
                        Some("workspace_access_denied") =>
                            "An administrator role is required to manage shared agent connections.",
                        _ =>
                            return Err(anyhow::anyhow!(
                                "Agent connections are unavailable. Refresh to check the latest status. ({reason})"
                            )),
                    }
                );
            }
            if path
                .get(1)
                .is_some_and(|segment| matches!(*segment, "workspace" | "workspaces"))
            {
                let error: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
                let message = match error["error"].as_str() {
                    Some("workspace_last_owner") => "Keep at least one owner in this workspace.",
                    Some("workspace_owner_required") => {
                        "Only a workspace owner can change ownership."
                    }
                    Some("organization_workspaces_disabled" | "organizations_not_configured") => {
                        zuse_protocol::workspace_account::WORKSPACES_UNAVAILABLE
                    }
                    Some("workspace_agreement_expired") => {
                        "This workspace agreement has expired. Contact the workspace owner."
                    }
                    Some("workspace_capability_unavailable") => {
                        "Your workspace agreement does not include this capability."
                    }
                    Some("billing_seat_adapter_qualification_required") => {
                        "Seat billing is not available for this agreement yet. Contact support before changing membership."
                    }
                    Some("workspace_membership_preview_changed") => {
                        "The billing preview changed. Review a new preview before confirming."
                    }
                    Some("workspace_seat_payment_pending")
                        if path.get(2) == Some(&"invitations") =>
                    {
                        "Your workspace seat is awaiting payment. Try again once payment completes."
                    }
                    Some("workspace_seat_payment_pending") => {
                        "Seat payment is pending. Membership remains unchanged until payment completes."
                    }
                    Some("workspace_invitation_not_found" | "organization_resource_not_found")
                        if path.get(2) == Some(&"invitations") =>
                    {
                        "This invitation is no longer available. Refresh invitations."
                    }
                    Some("workspace_member_not_found") => {
                        "This member is no longer active. Refresh workspace settings."
                    }
                    Some("workspace_access_denied" | "organization_access_denied") => {
                        "Your workspace permissions changed. Refresh before continuing."
                    }
                    _ => {
                        return Err(anyhow::anyhow!(
                            "Workspace request could not be completed. Refresh to check its current status before retrying. ({reason})"
                        ));
                    }
                };
                anyhow::bail!(message);
            }
            if path.get(2) == Some(&"image") {
                let error: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
                if error["error"] == "cloud_image_writes_disabled" {
                    anyhow::bail!(
                        "Automatic environment preparation is not enabled on this service yet."
                    );
                }
            }
            if path.get(2) == Some(&"slack") {
                let error: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
                anyhow::bail!(
                    "{}",
                    match error["error"].as_str() {
                        Some("slack_project_not_ready") =>
                            "Prepare or rebuild this repository's cloud image before connecting Slack.",
                        Some("slack_team_bound_to_another_workspace") =>
                            "This Slack workspace is connected to another Zuse workspace.",
                        Some("workspace_admin_required") =>
                            "Ask a workspace owner or admin to install Slack first.",
                        Some("slack_model_unavailable") =>
                            "Choose an available cloud model for Slack.",
                        Some("slack_workspace_mismatch") =>
                            "Your workspace changed. Refresh Slack settings.",
                        Some("slack_chat_already_linked") =>
                            "This chat is already linked to another Slack channel. Unlink it first.",
                        Some("slack_chat_link_not_found") =>
                            "This chat is no longer linked to Slack.",
                        Some("slack_channel_access_unavailable") =>
                            "Zuse can't post in that channel. Invite the Zuse app to it in Slack, then try again.",
                        Some("slack_member_required") =>
                            "Connect your Slack account in Settings → Cloud → Slack first.",
                        Some("slack_rate_limited") =>
                            "Slack is limiting requests. Try again in a minute.",
                        _ if status.as_u16() == 404 =>
                            "Slack is not enabled on this cloud service.",
                        _ =>
                            return Err(anyhow::anyhow!(
                                "Slack settings are unavailable. Refresh and try again. ({reason})"
                            )),
                    }
                );
            }
            if path.get(2) == Some(&"discord") {
                let error: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
                anyhow::bail!(
                    "{}",
                    match error["error"].as_str() {
                        Some("discord_token_invalid") =>
                            "Discord didn't accept that token. On your bot's page in Discord, reset the token and paste the new one.",
                        Some("discord_bot_already_connected") =>
                            "That bot already belongs to another Intern. Disconnect it there, or create a new bot for this one.",
                        Some("discord_bot_not_connected") => "Connect a Discord bot first.",
                        Some("workspace_admin_required") =>
                            "Only a workspace admin can add Zuse to a Discord server.",
                        Some("zapper_owner_required" | "intern_owner_required") =>
                            "Only this Intern's owner or a workspace admin can change its Discord bot.",
                        Some("discord_server_connected_elsewhere") =>
                            "That Discord server is already connected to another Zuse workspace.",
                        Some("discord_server_not_connected") =>
                            "Zuse is no longer in that Discord server. Add it again.",
                        Some("discord_permission_missing") =>
                            "Discord didn't let Zuse create this Intern's name. Give the Zuse bot the Manage Roles permission in that server.",
                        Some("discord_role_refused") =>
                            "Discord refused this Intern's name. Rename the Intern, or remove unused roles in that server.",
                        Some("discord_confirmation_expired") =>
                            "That request expired. Connect Discord again.",
                        Some("discord_rate_limited") =>
                            "Discord is limiting requests. Try again in a minute.",
                        Some(
                            "cloud_zapper_not_found"
                            | "cloud_intern_not_found"
                            | "cloud_workspace_not_found",
                        ) => "This Intern is no longer available.",
                        _ if status.as_u16() == 404 =>
                            "Discord is not enabled on this cloud service.",
                        _ =>
                            return Err(anyhow::anyhow!(
                                "Discord settings are unavailable. Try again. ({reason})"
                            )),
                    }
                );
            }
            if path.get(2) == Some(&"github") && path.get(3) == Some(&"pull-requests") {
                let error: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
                anyhow::bail!(
                    "{}",
                    pull_request_link_error(error["error"].as_str(), status.as_u16())
                );
            }
            #[cfg(unix)]
            if path.iter().any(|p| matches!(*p, "handoffs" | "handoff")) {
                let error: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
                if let Some(message) = error["error"].as_str().and_then(handoff::message) {
                    anyhow::bail!("{message}");
                }
            }
            if path
                .get(2)
                .is_some_and(|p| matches!(*p, "launch-assets" | "workspaces"))
            {
                let error: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
                let creating = creating_workspace
                    && status.is_client_error()
                    && !matches!(status.as_u16(), 408 | 429);
                let actionable = match error["error"].as_str() {
                    Some("staging_candidate_computer_limit") if creating => {
                        Some(CREATE_LIMIT_REJECTED)
                    }
                    // Only this member's computers pause; teammates keep running.
                    Some("cloud_member_limit_reached") => Some(
                        "You've used your monthly machine minutes in this workspace. Your cloud computers stay paused until an owner, admin or billing member raises your limit, or the plan renews.",
                    ),
                    Some(
                        "github_repository_access_denied"
                        | "github_installation_required"
                        | "github_repository_not_selected",
                    ) if creating => Some(CREATE_REPOSITORY_REJECTED),
                    Some(
                        "github_runtime_credentials_required"
                        | "github_user_connection_required"
                        | "github_user_reconnect_required"
                        | "github_reconnect_required",
                    ) if creating => Some(CREATE_GITHUB_REJECTED),
                    Some("cloud_project_not_ready" | "managed_base_unavailable") => Some(
                        "This service has no compatible computer environment for the repository yet. Your draft is preserved.",
                    ),
                    Some("managed_inference_subscription_required") => Some(
                        "Zuse credit models require a paid Cloud or Cloud Max subscription for this workspace.",
                    ),
                    Some(
                        "managed_inference_launch_unavailable" | "managed_inference_not_enabled",
                    ) => Some(
                        "This Zuse credit model is unavailable for this computer. Refresh the model picker and choose an available model.",
                    ),
                    Some("agent_connection_required") => {
                        Some("Choose a connected coding-agent account before starting this task.")
                    }
                    Some("environment_revision_not_found") => Some(
                        "The selected environment version is unavailable. Refresh Environment settings before starting.",
                    ),
                    Some("environment_runtime_update_required") => Some(
                        "This service needs a compatible runtime for environment setup. Your draft is preserved.",
                    ),
                    Some("cloud_launch_attachments_runtime_update_required") => Some(
                        "Cloud attachments need a runtime update on this service. Your draft is preserved.",
                    ),
                    // The runtime new computers start on still takes eight
                    // files (20 MB held) per message; older servers refuse
                    // a ninth launch file the same way.
                    Some(
                        zuse_protocol::cloud_assets::LAUNCH_LIMITED | "too_many_launch_assets",
                    ) => Some(
                        "New cloud computers take up to 8 files on the first message for now. Send the rest in your next message. Your draft is preserved.",
                    ),
                    Some("cloud_task_assets_too_large") => {
                        Some(zuse_protocol::cloud_assets::TOO_LARGE_MESSAGE)
                    }
                    Some("cloud_launch_upload_expired") => Some(
                        "These cloud uploads expired. Start a new cloud draft and attach the files again.",
                    ),
                    Some("launch_asset_incomplete") => {
                        Some("The cloud attachment upload is incomplete. Retry the same message.")
                    }
                    Some("launch_asset_released") => Some(
                        "This cloud attachment was already delivered or has expired. Attach the file again.",
                    ),
                    Some(
                        "launch_asset_integrity_failed"
                        | "launch_asset_manifest_conflict"
                        | "launch_asset_chunk_conflict",
                    ) => Some(
                        "The cloud attachment could not be verified. Keep the original file and start a new draft.",
                    ),
                    Some("cloud_launch_asset_schema_not_ready") => {
                        Some("Cloud launch attachments are not enabled on this service yet.")
                    }
                    _ => None,
                };
                if let Some(message) = actionable {
                    anyhow::bail!("{message}");
                }
            }
            if path.starts_with(&["v1", "cloud", "billing"]) || path.starts_with(&["v1", "billing"])
            {
                let value: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
                let message = match value["error"].as_str() {
                    Some("cloud_billing_subscription_required") => {
                        "An active cloud billing period is required."
                    }
                    Some("billing_cap_unavailable") => {
                        "This plan has no pay as you go, so there is no cap to change."
                    }
                    Some("billing_cap_below_incurred") => {
                        "The cap cannot be lower than overage already incurred."
                    }
                    Some("billing_cap_idempotency_conflict") => {
                        "This cap request was already used with a different amount. Refresh and retry."
                    }
                    Some("cloud_billing_owner_not_rust" | "cloud_billing_writes_disabled") => {
                        "Cloud billing changes are still managed by the original service."
                    }
                    Some("machine_subscription_exists") => {
                        "This account already has a subscription. Refresh Cloud or open Manage billing."
                    }
                    Some("billing_approval_pending") => {
                        "Checkout is not enabled for this service yet."
                    }
                    Some("billing_customer_reconciliation_required") => {
                        "Stripe customer recovery is still in progress. Retry checkout to continue the saved recovery."
                    }
                    Some("billing_subscription_mismatch") => {
                        "The existing subscription could not be verified. Open Manage billing or contact support."
                    }
                    Some("invalid_prepaid_amount") => {
                        "Choose $10, $25, $50 or $100 of prepaid credit."
                    }
                    Some("billing_credit_reconciliation_required") => {
                        "This credit purchase needs payment reconciliation. Refresh the balance and contact support before purchasing again."
                    }
                    Some("workspace_access_denied") => {
                        "You need an administrator or billing role to manage this account's billing."
                    }
                    Some("billing_provider_ambiguous") => {
                        "This account has subscriptions with multiple billing providers. Contact support to select the correct portal."
                    }
                    Some("billing_provider_unavailable") => {
                        "The billing provider is unavailable. Try opening billing again."
                    }
                    Some("billing_operation_incomplete") => {
                        "Payment processing is still pending or needs recovery. Retry to reopen the saved checkout; do not create a second purchase."
                    }
                    Some(
                        "billing_enrollment_incomplete"
                        | "billing_enrollment_required"
                        | "billing_adoption_required",
                    ) => {
                        "Billing setup needs to finish for this account. Contact support before purchasing again."
                    }
                    Some("billing_compute_catalog_mismatch") => {
                        "Cloud checkout pricing is not configured correctly. Contact support."
                    }
                    Some("model_cost_reconciliation_required") => {
                        "This model request needs billing reconciliation. Its recorded payment will not be charged again."
                    }
                    Some("cloud_member_limit_reached") => {
                        "You reached your monthly machine-minute limit in this workspace. Ask an owner, admin or billing member to raise it."
                    }
                    Some("invalid_member_limits") => {
                        "Enter member limits as whole machine minutes."
                    }
                    Some("member_limits_changed") => {
                        "Member limits changed elsewhere. Refresh and try again."
                    }
                    Some("prepaid_credit_exhausted") => {
                        "Prepaid credits for Zuse-billed models are used up. Add credits in billing to continue."
                    }
                    Some("billing_cutover_reconciliation_required") => {
                        "Billing needs balance reconciliation before this change. Contact support."
                    }
                    Some("invalid_billing_cap") => "Enter a valid nonnegative monthly cap.",
                    _ => {
                        return Err(anyhow::anyhow!(
                            "Cloud billing is unavailable. Refresh and try again. ({reason})"
                        ));
                    }
                };
                anyhow::bail!("{message}");
            }
            if path
                .get(2)
                .is_some_and(|s| *s == "projects" || *s == "github")
            {
                let error = serde_json::from_slice::<Value>(&bytes)
                    .ok()
                    .and_then(|v| v["error"].as_str().map(str::to_owned));
                anyhow::bail!(
                    "{}",
                    match error.as_deref() {
                        Some("invalid_repository") =>
                            "Check the repository URL, branch and environment settings.",
                        Some(
                            "invalid_environment_recipe"
                            | "invalid_environment_command"
                            | "invalid_startup_service",
                        ) =>
                            "Check the setup commands, unique service names and readiness settings.",
                        Some("environment_secret_binding_required") =>
                            "Store credentials in a secret binding, not in ordinary environment values.",
                        Some("environment_revision_changed") =>
                            "Environment settings changed elsewhere. Reload the saved version before saving.",
                        Some("environment_managed_in_repository") =>
                            "This environment is managed by .zuse/setup.json. Edit that file in the repository.",
                        Some("cloud_environment_writes_disabled") =>
                            "Environment settings are not enabled for this account yet.",
                        Some("cloud_entitlement_required") =>
                            "A Cloud subscription is required to allocate compute.",
                        Some("cloud_project_secret_vault_required") =>
                            "Use the cloud secret vault for repository secrets.",
                        Some("cloud_project_writes_disabled" | "cloud_project_owner_not_rust") =>
                            "Repository management is not enabled for this account yet.",
                        Some("cloud_github_unavailable") =>
                            "GitHub is unavailable. Refresh and try again.",
                        Some("github_confirmation_invalid") =>
                            "That code does not match. Check the code shown in your browser and try again.",
                        Some("github_confirmation_locked") =>
                            "Too many incorrect codes. Start the GitHub connection again.",
                        Some("github_app_confirmation_required") =>
                            "Enter the code shown in your browser to finish connecting GitHub.",
                        Some("workspace_access_denied") =>
                            "An administrator role is required to manage repositories.",
                        Some("cloud_project_not_found") =>
                            "This repository is no longer included. Refresh the list.",
                        _ =>
                            return Err(anyhow::anyhow!(
                                "Repository management is unavailable. Refresh and try again. ({reason})"
                            )),
                    }
                );
            }
            if path == ["v1", "cloud", "context"] && status == reqwest::StatusCode::CONFLICT {
                let value: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
                let message = match value["error"].as_str() {
                    Some("staging_managed_base_candidate_expired") => {
                        "Cloud computer setup expired on the server. Your projects and chats are still available."
                    }
                    _ => {
                        return Err(anyhow::anyhow!(
                            "Cloud setup is temporarily unavailable. Refresh Cloud settings to try again. ({reason})"
                        ));
                    }
                };
                anyhow::bail!("{message}");
            }
            // Message and attachment rejections name their reason; "busy"
            // would send the user waiting for something that never ends.
            if status.is_client_error()
                && path.first() == Some(&"v1")
                && path
                    .iter()
                    .any(|part| *part == "task-commands" || *part == "assets")
            {
                let value: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
                if let Some(unknown) = value["error"]
                    .as_str()
                    .and_then(unknown_outcome::UnknownOutcome::from_code)
                {
                    return Err(unknown.into());
                }
                // The app acts on these itself (waits for the update, or offers
                // Update computer), so it gets the code rather than a sentence.
                if let Some(code) = value["error"].as_str().and_then(runtime_update::rejection) {
                    return Err(TaskRejection(code).into());
                }
                if let Some(message) = value["error"].as_str().and_then(task_rejection) {
                    return Err(TaskRejection(message).into());
                }
            }
            return Err(CloudHttpFailure::from_body(status, &bytes).into());
        }
        // 204 No Content (GitHub select/confirm/cancel/disconnect) has no body.
        if bytes.is_empty() {
            return Ok(Value::Null);
        }
        Ok(serde_json::from_slice(&bytes)?)
    }
    pub async fn handle(&self, auth: &Auth, method: &str, params: Value) -> Result<Value> {
        // A dev/local profile has no production cloud identity. Loopback is solely useful for local acceptance.
        if !auth.workos_enabled() && !self.loopback {
            return if method == LIST {
                Ok(json!({"accountId":null,"workspaces":[]}))
            } else {
                anyhow::bail!("Sign in to access cloud workspaces.")
            };
        }
        let Some(account) = auth.user_id() else {
            return if method == LIST {
                Ok(json!({"accountId":null,"workspaces":[]}))
            } else {
                anyhow::bail!("Sign in to access cloud workspaces.")
            };
        };
        let organization = auth.state().org_id().map(str::to_owned);
        if let Some(expected) = params.get("expectedAccountId") {
            ensure!(
                expected.as_str() == Some(account.as_str())
                    && params["expectedOrganizationId"].as_str() == auth.state().org_id(),
                "Your account changed. Reopen this view."
            );
        }
        // Catalog reads are provisional paint only; never request a token or a guest.
        if params["cacheOnly"] == true
            && matches!(method, zuse_protocol::methods::CLOUD_PROJECTS | LIST)
        {
            #[cfg(not(target_arch = "wasm32"))]
            if !self.hosted {
                return Ok(sidebar_cache::read(
                    self.origin.as_str(),
                    &account,
                    organization.as_deref(),
                    method,
                ));
            }
            return Ok(
                json!({"accountId":account,"organizationId":organization,"apiOrigin":self.origin.as_str(),"provisional":true,"cacheMiss":true}),
            );
        }
        let cache_scope = self.cache_scope(&account, organization.as_deref());
        let catalog_revision = matches!(method, zuse_protocol::methods::CLOUD_PROJECTS | LIST)
            .then(|| cache_scope.revision());
        // This branch only decrypts a platform-protected local snapshot. It does
        // not refresh authorization or create an execution connection. The UI
        // always sends a distinct fresh read to validate access and current data.
        if method == READ && params["cacheOnly"] == true {
            if self.hosted {
                return Ok(
                    json!({"accountId":account,"organizationId":organization,"head":null,"provisional":true}),
                );
            }
            #[cfg(not(target_arch = "wasm32"))]
            {
                let root = native_history_cache_root();
                let scope = organization
                    .as_ref()
                    .map(|org| format!("organization:{org}"))
                    .unwrap_or_else(|| "personal".into());
                let history = self.history.clone().with_scope(&scope)?;
                let head = root
                    .and_then(|root| history.with_page_cache(&root, &account).ok())
                    .and_then(|reader| {
                        reader
                            .provisional_head(
                                params["workspaceId"].as_str().unwrap_or_default(),
                                params["sessionId"].as_str(),
                            )
                            .ok()
                            .flatten()
                    });
                return Ok(
                    json!({"accountId":account,"organizationId":organization,"head":head,"provisional":true}),
                );
            }
            #[cfg(target_arch = "wasm32")]
            return Ok(json!({"head":null,"provisional":true}));
        }
        let token = auth.access_token().await.map_err(session_error)?;
        ensure!(
            auth.user_id().as_deref() == Some(account.as_str())
                && auth.state().org_id() == organization.as_deref(),
            "Your account changed. Reopen this view."
        );
        #[cfg(unix)]
        if !self.hosted
            && organization.is_none()
            && matches!(
                method,
                LIST | READ
                    | DELETE
                    | UNARCHIVE
                    | ARCHIVE
                    | CLEANUP_MIRROR
                    | zuse_protocol::methods::CLOUD_WORKSPACE
            )
        {
            self.syncs.hydrate(self, auth, &account)?;
        }
        let mut result = match method {
            _ if publications::route(method).is_some() => {
                let data =
                    publications::request(self, &token, organization.as_deref(), method, &params)
                        .await?;
                json!({"accountId":account,"data":data})
            }
            zuse_protocol::methods::CLOUD_COMPUTER_CONTROL => {
                // Computers are the signed-in person's in every scope; a
                // workspace's chats are reached with its scope.
                ensure!(
                    params["expectedAccountId"].as_str() == Some(account.as_str()),
                    "Reopen Computers after signing in"
                );
                let action = params["action"].as_str().unwrap_or("list");
                let text = |key: &str| -> Result<&str> {
                    params[key]
                        .as_str()
                        .filter(|s| !s.is_empty() && s.len() <= 512)
                        .ok_or_else(|| anyhow::anyhow!("Missing {key}"))
                };
                let (path, body, verb) = match action {
                    "list" => (
                        vec!["v1", "cloud", "bridge", "computers"],
                        None,
                        reqwest::Method::GET,
                    ),
                    "rename" => (
                        vec!["v1", "cloud", "bridge", "computers", text("deviceId")?],
                        Some(json!({"name":text("name")?})),
                        reqwest::Method::PATCH,
                    ),
                    "forget" => (
                        vec!["v1", "cloud", "bridge", "computers", text("deviceId")?],
                        None,
                        reqwest::Method::DELETE,
                    ),
                    "revoke" => (
                        vec![
                            "v1",
                            "cloud",
                            "bridge",
                            "computers",
                            text("deviceId")?,
                            "always-allow",
                        ],
                        None,
                        reqwest::Method::DELETE,
                    ),
                    "attached" => (
                        vec![
                            "v1",
                            "cloud",
                            "workspaces",
                            text("workspaceId")?,
                            "chats",
                            text("chatId")?,
                            "attached-computers",
                        ],
                        None,
                        reqwest::Method::GET,
                    ),
                    "tasks" => (
                        vec![
                            "v1",
                            "cloud",
                            "workspaces",
                            text("workspaceId")?,
                            "chats",
                            text("chatId")?,
                            "computer-tasks",
                        ],
                        None,
                        reqwest::Method::GET,
                    ),
                    "results" => (
                        vec![
                            "v1",
                            "cloud",
                            "workspaces",
                            text("workspaceId")?,
                            "chats",
                            text("chatId")?,
                            "computer-results",
                        ],
                        None,
                        reqwest::Method::GET,
                    ),
                    // Whose computer teammates' commands in a shared chat ran on.
                    "owners" => (
                        vec![
                            "v1",
                            "cloud",
                            "workspaces",
                            text("workspaceId")?,
                            "chats",
                            text("chatId")?,
                            "computer-owners",
                        ],
                        None,
                        reqwest::Method::GET,
                    ),
                    "cancel" => (
                        vec![
                            "v1",
                            "cloud",
                            "workspaces",
                            text("workspaceId")?,
                            "chats",
                            text("chatId")?,
                            "computer-results",
                            text("requestId")?,
                        ],
                        None,
                        reqwest::Method::DELETE,
                    ),
                    "pending" => (
                        vec![
                            "v1",
                            "cloud",
                            "workspaces",
                            text("workspaceId")?,
                            "chats",
                            text("chatId")?,
                            "device-approvals",
                        ],
                        None,
                        reqwest::Method::GET,
                    ),
                    "decide" => (
                        vec![
                            "v1",
                            "cloud",
                            "workspaces",
                            text("workspaceId")?,
                            "chats",
                            text("chatId")?,
                            "device-approvals",
                            text("requestId")?,
                        ],
                        Some(json!({"decision":text("decision")?})),
                        reqwest::Method::POST,
                    ),
                    "primary" | "clearPrimary" => (
                        vec![
                            "v1",
                            "cloud",
                            "workspaces",
                            text("workspaceId")?,
                            "chats",
                            text("chatId")?,
                            "primary-computer",
                        ],
                        None,
                        if action == "primary" {
                            reqwest::Method::GET
                        } else {
                            reqwest::Method::DELETE
                        },
                    ),
                    "attach" | "detach" => (
                        vec![
                            "v1",
                            "cloud",
                            "workspaces",
                            text("workspaceId")?,
                            "chats",
                            text("chatId")?,
                            "attached-computers",
                            text("deviceId")?,
                        ],
                        None,
                        if action == "attach" {
                            reqwest::Method::PUT
                        } else {
                            reqwest::Method::DELETE
                        },
                    ),
                    _ => anyhow::bail!("Unknown computer action"),
                };
                self.request_scoped_verb(&token, &path, body, organization.as_deref(), &[], verb)
                    .await?
            }

            zuse_protocol::methods::CLOUD_TASK_COMMAND => {
                ensure!(
                    params["expectedAccountId"].as_str() == Some(account.as_str())
                        && params["expectedOrganizationId"].as_str() == organization.as_deref(),
                    "The cloud account changed. Reopen this computer."
                );
                let workspace = params["workspaceId"]
                    .as_str()
                    .filter(|v| !v.is_empty() && v.len() <= 512)
                    .ok_or_else(|| anyhow::anyhow!("Select a cloud computer."))?;
                let request: zuse_protocol::cloud_task_commands::Request =
                    serde_json::from_value(params["request"].clone())?;
                let body = Some(serde_json::to_value(&request)?);
                let response = self
                    .request_scoped(
                        &token,
                        &["v1", "cloud", "workspaces", workspace, "task-commands"],
                        body.clone(),
                        organization.as_deref(),
                        &[],
                    )
                    .await;
                let response = match response {
                    Ok(value) => value,
                    Err(_) => self
                        .request_scoped(
                            &token,
                            &["v1", "cloud", "workspaces", workspace, "task-commands"],
                            body,
                            organization.as_deref(),
                            &[],
                        )
                        .await
                        .map_err(task_command_unreachable)?,
                };
                ensure!(
                    response["durablyAdmitted"] == true
                        && response["commandId"] == request.command_id,
                    "The cloud action did not return its durable admission identity. Check the original action before retrying."
                );
                json!({"accountId":account,"data":response})
            }
            zuse_protocol::methods::CLOUD_TASK_ASSET => {
                ensure!(
                    params["expectedAccountId"].as_str() == Some(account.as_str())
                        && params["expectedOrganizationId"].as_str() == organization.as_deref(),
                    "The cloud account changed. Reopen this computer."
                );
                let workspace = params["workspaceId"]
                    .as_str()
                    .filter(|v| !v.is_empty() && v.len() <= 512)
                    .ok_or_else(|| anyhow::anyhow!("Select a cloud computer."))?;
                let name = params["method"]
                    .as_str()
                    .ok_or_else(|| anyhow::anyhow!("Missing cloud asset action."))?;
                let value = task_commands::assets::forward(
                    self,
                    auth,
                    &account,
                    organization.as_deref(),
                    workspace,
                    name,
                    params["params"].clone(),
                )
                .await;
                let value = if matches!(
                    name,
                    zuse_protocol::methods::UPLOAD_CHUNK | zuse_protocol::methods::UPLOAD_COMMIT
                ) {
                    value.map_err(task_command_unreachable)?
                } else {
                    value?
                };
                json!({"accountId":account,"data":value})
            }
            zuse_protocol::methods::GET_GIT_PR_SETTINGS
            | zuse_protocol::methods::SET_PERSONAL_GIT_PR_SETTINGS
            | zuse_protocol::methods::SET_ORG_GIT_PR_SETTINGS => {
                let mut body = params.clone();
                if let Some(map) = body.as_object_mut() {
                    map.remove("expectedAccountId");
                    map.remove("expectedOrganizationId");
                }
                let (path, body) = match method {
                    zuse_protocol::methods::SET_PERSONAL_GIT_PR_SETTINGS => (
                        vec!["v1", "cloud", "github", "settings", "personal"],
                        Some(body),
                    ),
                    zuse_protocol::methods::SET_ORG_GIT_PR_SETTINGS => {
                        (vec!["v1", "cloud", "github", "settings", "org"], Some(body))
                    }
                    _ => (vec!["v1", "cloud", "github", "settings"], None),
                };
                let value = self
                    .request_scoped(&token, &path, body, organization.as_deref(), &[])
                    .await?;
                json!({"accountId":account,"organizationId":organization,"data":value})
            }
            zuse_protocol::methods::SLACK_CONNECTIONS
            | zuse_protocol::methods::SLACK_CONNECT
            | zuse_protocol::methods::SLACK_DISCONNECT
            | zuse_protocol::methods::SLACK_CONFIRM
            | zuse_protocol::methods::SLACK_UPDATE => {
                let mut body = params.clone();
                if let Some(map) = body.as_object_mut() {
                    map.remove("expectedAccountId");
                    map.remove("expectedOrganizationId");
                }
                let (path, body) = match method {
                    zuse_protocol::methods::SLACK_CONNECT => (
                        vec!["v1", "cloud", "slack", "connect"],
                        Some(serde_json::to_value(serde_json::from_value::<
                            zuse_protocol::slack::ConnectRequest,
                        >(body)?)?),
                    ),
                    zuse_protocol::methods::SLACK_UPDATE => (
                        vec!["v1", "cloud", "slack", "update"],
                        Some(serde_json::to_value(serde_json::from_value::<
                            zuse_protocol::slack::UpdateRequest,
                        >(body)?)?),
                    ),
                    zuse_protocol::methods::SLACK_DISCONNECT => {
                        if let Some(map) = body.as_object_mut() {
                            map.remove("workspaceId");
                        }
                        (vec!["v1", "cloud", "slack", "disconnect"], Some(body))
                    }
                    zuse_protocol::methods::SLACK_CONFIRM => {
                        if let Some(map) = body.as_object_mut() {
                            map.remove("workspaceId");
                        }
                        (vec!["v1", "cloud", "slack", "confirm"], Some(body))
                    }
                    _ => (vec!["v1", "cloud", "slack"], None),
                };
                let selected = match params["workspaceId"].as_str() {
                    None => organization.clone(),
                    Some("personal") => None,
                    Some(value) => Some(
                        value
                            .strip_prefix("organization:")
                            .filter(|id| {
                                !id.is_empty()
                                    && id.len() <= 128
                                    && id.bytes().all(|b| {
                                        b.is_ascii_alphanumeric() || b == b'_' || b == b'-'
                                    })
                            })
                            .ok_or_else(|| anyhow::anyhow!("Invalid Slack workspace selection."))?
                            .to_owned(),
                    ),
                };
                let value = self
                    .request_scoped(&token, &path, body, selected.as_deref(), &[])
                    .await?;
                if method == zuse_protocol::methods::SLACK_CONNECT {
                    let url = reqwest::Url::parse(value["url"].as_str().ok_or_else(|| {
                        anyhow::anyhow!("Slack returned an invalid connection link.")
                    })?)?;
                    ensure!(
                        (url.origin() == self.origin.origin()
                            || self.slack_origin.as_ref() == Some(&url.origin()))
                            && url.path() == "/slack/oauth/start"
                            && url.username().is_empty()
                            && url.password().is_none()
                            && url.fragment().is_none(),
                        "Slack returned an invalid connection link."
                    );
                }
                json!({"accountId":account,"organizationId":selected,"data":value})
            }
            zuse_protocol::methods::DISCORD_CONNECTIONS
            | zuse_protocol::methods::DISCORD_CONNECT
            | zuse_protocol::methods::DISCORD_CONFIRM
            | zuse_protocol::methods::DISCORD_DISCONNECT => {
                let mut body = params.clone();
                if let Some(map) = body.as_object_mut() {
                    map.remove("expectedAccountId");
                    map.remove("expectedOrganizationId");
                }
                let (path, body) = match method {
                    zuse_protocol::methods::DISCORD_CONNECT => {
                        (vec!["v1", "cloud", "discord", "connect"], Some(body))
                    }
                    zuse_protocol::methods::DISCORD_CONFIRM => {
                        (vec!["v1", "cloud", "discord", "confirm"], Some(body))
                    }
                    zuse_protocol::methods::DISCORD_DISCONNECT => {
                        (vec!["v1", "cloud", "discord", "disconnect"], Some(body))
                    }
                    _ => (vec!["v1", "cloud", "discord"], None),
                };
                let value = self
                    .request_scoped(&token, &path, body, organization.as_deref(), &[])
                    .await?;
                if method == zuse_protocol::methods::DISCORD_CONNECT {
                    let url = reqwest::Url::parse(value["url"].as_str().ok_or_else(|| {
                        anyhow::anyhow!("Discord returned an invalid connection link.")
                    })?)?;
                    ensure!(
                        url.origin() == self.origin.origin()
                            && url.path() == "/discord/oauth/start"
                            && url.username().is_empty()
                            && url.password().is_none()
                            && url.fragment().is_none(),
                        "Discord returned an invalid connection link."
                    );
                }
                json!({"accountId":account,"organizationId":organization,"data":value})
            }

            zuse_protocol::methods::CLOUD_PREPAID_BALANCE
            | zuse_protocol::methods::CLOUD_PREPAID_CHECKOUT => {
                let org = organization.clone();
                let (path, body) = if method == zuse_protocol::methods::CLOUD_PREPAID_CHECKOUT {
                    let request: zuse_protocol::cloud_billing::PrepaidCheckoutRequest =
                        serde_json::from_value(params)?;
                    (
                        vec!["v1", "billing", "prepaid", "checkout"],
                        Some(serde_json::to_value(request)?),
                    )
                } else {
                    (vec!["v1", "billing", "prepaid"], None)
                };
                let value = self
                    .request_scoped(&token, &path, body, org.as_deref(), &[])
                    .await?;
                json!({"accountId":account,"organizationId":org,"data":value})
            }
            zuse_protocol::methods::CLOUD_WORKSPACE_TEAM
            | zuse_protocol::methods::CLOUD_MODEL_POLICY
            | zuse_protocol::methods::CLOUD_MODEL_POLICY_UPDATE
            | zuse_protocol::methods::CLOUD_MODEL_PREFERENCES
            | zuse_protocol::methods::CLOUD_MODEL_PREFERENCES_UPDATE
            | zuse_protocol::methods::CLOUD_WORKSPACE_NAME_UPDATE
            | zuse_protocol::methods::CLOUD_WORKSPACE_DEFAULTS_UPDATE
            | zuse_protocol::methods::CLOUD_WORKSPACE_DELETION
            | zuse_protocol::methods::CLOUD_WORKSPACE_DELETION_REQUEST
            | zuse_protocol::methods::CLOUD_WORKSPACE_AUTOMATIONS
            | zuse_protocol::methods::CLOUD_WORKSPACE_AUTOMATION_SAVE
            | zuse_protocol::methods::CLOUD_WORKSPACE_AUTOMATION_TRIGGER
            | zuse_protocol::methods::CLOUD_WORKSPACE_AUTOMATION_RUNS
            | zuse_protocol::methods::CLOUD_WORKSPACE_MEMBER_UPDATE
            | zuse_protocol::methods::CLOUD_WORKSPACE_INVITE
            | zuse_protocol::methods::CLOUD_WORKSPACE_INVITE_RESEND
            | zuse_protocol::methods::CLOUD_WORKSPACE_INVITE_REVOKE
            | zuse_protocol::methods::CLOUD_WORKSPACE_CLEANUP
            | zuse_protocol::methods::CLOUD_WORKSPACE_LIST
            | zuse_protocol::methods::CLOUD_WORKSPACE_INVITATIONS_RECEIVED
            | zuse_protocol::methods::CLOUD_WORKSPACE_INVITATION_ACCEPT
            | zuse_protocol::methods::CLOUD_WORKSPACE_INVITATION_DECLINE
            | zuse_protocol::methods::CLOUD_WORKSPACE_CREATE
            | zuse_protocol::methods::CLOUD_WORKSPACE_DEFAULT
            | zuse_protocol::methods::CLOUD_WORKSPACE_AGREEMENT
            | zuse_protocol::methods::CLOUD_CHAT_SHARING
            | zuse_protocol::methods::CLOUD_CHAT_SHARING_UPDATE => {
                let mut params = params;
                if let Some(object) = params.as_object_mut() {
                    object.remove("expectedAccountId");
                    object.remove("expectedOrganizationId");
                }
                let mut body = None;
                let mut query = vec![];
                let mut verb = reqwest::Method::GET;
                let mut path = vec!["v1".to_owned(), "workspace".to_owned()];
                match method {
                    zuse_protocol::methods::CLOUD_WORKSPACE_TEAM => path.push("team".into()),
                    zuse_protocol::methods::CLOUD_MODEL_POLICY => {
                        path.push("model-policy".into());
                        for key in ["scope", "projectId", "path", "versionId", "before", "limit"] {
                            if let Some(value) = params.get(key).filter(|value| {
                                value.is_string() || value.is_i64() || value.is_u64()
                            }) {
                                query.push((
                                    key.to_owned(),
                                    value
                                        .as_str()
                                        .map(str::to_owned)
                                        .unwrap_or_else(|| value.to_string()),
                                ));
                            }
                        }
                    }
                    zuse_protocol::methods::CLOUD_MODEL_POLICY_UPDATE => {
                        path.push("model-policy".into());
                        body = Some(params);
                        verb = reqwest::Method::PUT;
                    }
                    zuse_protocol::methods::CLOUD_MODEL_PREFERENCES => {
                        path.push("model-preferences".into());
                        for key in ["scope", "projectId", "path", "versionId", "before", "limit"] {
                            if let Some(value) = params.get(key).filter(|value| {
                                value.is_string() || value.is_i64() || value.is_u64()
                            }) {
                                query.push((
                                    key.to_owned(),
                                    value
                                        .as_str()
                                        .map(str::to_owned)
                                        .unwrap_or_else(|| value.to_string()),
                                ));
                            }
                        }
                    }
                    zuse_protocol::methods::CLOUD_MODEL_PREFERENCES_UPDATE => {
                        path.push("model-preferences".into());
                        let id = params["connectionId"]
                            .as_str()
                            .filter(|id| !id.is_empty())
                            .ok_or_else(|| anyhow::anyhow!("Choose a model connection."))?
                            .to_owned();
                        params.as_object_mut().unwrap().remove("connectionId");
                        path.push(id);
                        body = Some(params);
                        verb = reqwest::Method::PUT;
                    }
                    zuse_protocol::methods::CLOUD_WORKSPACE_NAME_UPDATE => {
                        path.extend(["rename".into()]);
                        body = Some(params);
                    }
                    zuse_protocol::methods::CLOUD_WORKSPACE_DEFAULTS_UPDATE => {
                        path.extend(["defaults".into()]);
                        body = Some(params);
                        verb = reqwest::Method::PUT;
                    }
                    zuse_protocol::methods::CLOUD_WORKSPACE_DELETION => {
                        path.extend(["deletion".into()]);
                        for key in ["before", "limit"] {
                            if let Some(value) = params
                                .get(key)
                                .filter(|value| value.is_i64() || value.is_u64())
                            {
                                query.push((key.to_owned(), value.to_string()));
                            }
                        }
                    }
                    zuse_protocol::methods::CLOUD_WORKSPACE_DELETION_REQUEST => {
                        path.extend(["deletion".into()]);
                        body = Some(params);
                    }
                    zuse_protocol::methods::CLOUD_WORKSPACE_AUTOMATIONS => {
                        path.extend(["automations".into()]);
                        for key in ["before", "limit"] {
                            if let Some(value) = params
                                .get(key)
                                .filter(|value| value.is_i64() || value.is_u64())
                            {
                                query.push((key.to_owned(), value.to_string()));
                            }
                        }
                    }
                    zuse_protocol::methods::CLOUD_WORKSPACE_AUTOMATION_SAVE => {
                        path.extend(["automations".into()]);
                        let id = params["automationId"]
                            .as_str()
                            .filter(|id| !id.is_empty())
                            .ok_or_else(|| anyhow::anyhow!("Choose an automation."))?
                            .to_owned();
                        if let Some(object) = params.as_object_mut() {
                            object.remove("automationId");
                        }
                        path.push(id);
                        body = Some(params);
                    }
                    zuse_protocol::methods::CLOUD_WORKSPACE_AUTOMATION_TRIGGER => {
                        path.extend(["automations".into()]);
                        let id = params["automationId"]
                            .as_str()
                            .filter(|id| !id.is_empty())
                            .ok_or_else(|| anyhow::anyhow!("Choose an automation."))?
                            .to_owned();
                        if let Some(object) = params.as_object_mut() {
                            object.remove("automationId");
                        }
                        path.push(id);
                        path.push("events".into());
                        body = Some(params);
                    }
                    zuse_protocol::methods::CLOUD_WORKSPACE_AUTOMATION_RUNS => {
                        path.extend(["automations".into()]);
                        let id = params["automationId"]
                            .as_str()
                            .filter(|id| !id.is_empty())
                            .ok_or_else(|| anyhow::anyhow!("Choose an automation."))?
                            .to_owned();
                        if let Some(object) = params.as_object_mut() {
                            object.remove("automationId");
                        }
                        path.push(id);
                        path.push("runs".into());
                        for key in ["before", "limit"] {
                            if let Some(value) = params
                                .get(key)
                                .filter(|value| value.is_i64() || value.is_u64())
                            {
                                query.push((key.to_owned(), value.to_string()));
                            }
                        }
                    }

                    zuse_protocol::methods::CLOUD_WORKSPACE_AGREEMENT => {
                        path.push("agreement".into())
                    }
                    zuse_protocol::methods::CLOUD_WORKSPACE_MEMBER_UPDATE => {
                        path.extend(["members".into(), "update".into()]);
                        body = Some(params);
                    }
                    zuse_protocol::methods::CLOUD_WORKSPACE_INVITE => {
                        path.push("invitations".into());
                        body = Some(params);
                    }
                    zuse_protocol::methods::CLOUD_WORKSPACE_INVITE_RESEND => {
                        path.extend(["invitations".into(), "resend".into()]);
                        body = Some(params);
                    }
                    zuse_protocol::methods::CLOUD_WORKSPACE_INVITE_REVOKE => {
                        path.extend(["invitations".into(), "revoke".into()]);
                        body = Some(params);
                    }
                    zuse_protocol::methods::CLOUD_WORKSPACE_CLEANUP => {
                        let id = params["resourceId"]
                            .as_str()
                            .filter(|id| !id.is_empty())
                            .ok_or_else(|| anyhow::anyhow!("Choose a resource to manage."))?
                            .to_owned();
                        path.extend(["resources".into(), id, "cleanup".into()]);
                        body = Some(
                            json!({"action":params["action"],"idempotencyKey":params["idempotencyKey"]}),
                        );
                    }
                    zuse_protocol::methods::CLOUD_WORKSPACE_LIST => {
                        path[1] = "workspaces".into();
                        if params["includePersonal"] == true {
                            query.push(("includePersonal".to_owned(), "true".to_owned()));
                        }
                    }
                    zuse_protocol::methods::CLOUD_WORKSPACE_INVITATIONS_RECEIVED
                    | zuse_protocol::methods::CLOUD_WORKSPACE_INVITATION_ACCEPT
                    | zuse_protocol::methods::CLOUD_WORKSPACE_INVITATION_DECLINE => {
                        use zuse_protocol::methods::*;
                        path[1] = "workspaces".into();
                        path.push("invitations".into());
                        if method != CLOUD_WORKSPACE_INVITATIONS_RECEIVED {
                            path.push(if method == CLOUD_WORKSPACE_INVITATION_ACCEPT {
                                "accept".into()
                            } else {
                                "decline".into()
                            });
                            body = Some(params);
                        }
                    }
                    zuse_protocol::methods::CLOUD_WORKSPACE_CREATE => {
                        path[1] = "workspaces".into();
                        body = Some(params);
                    }
                    zuse_protocol::methods::CLOUD_WORKSPACE_DEFAULT => {
                        path[1] = "workspaces".into();
                        path.push("default".into());
                        body = Some(params);
                    }
                    zuse_protocol::methods::CLOUD_CHAT_SHARING
                    | zuse_protocol::methods::CLOUD_CHAT_SHARING_UPDATE => {
                        // A chat is shared inside the scope it was created in.
                        ensure!(
                            organization.is_some(),
                            "Only workspace cloud chats can be shared."
                        );
                        let id = params["workspaceId"]
                            .as_str()
                            .filter(|id| !id.is_empty() && id.len() <= 512)
                            .ok_or_else(|| anyhow::anyhow!("Select a cloud chat."))?
                            .to_owned();
                        path = vec![
                            "v1".into(),
                            "cloud".into(),
                            "workspaces".into(),
                            id,
                            "sharing".into(),
                        ];
                        if method == zuse_protocol::methods::CLOUD_CHAT_SHARING_UPDATE {
                            if let Some(object) = params.as_object_mut() {
                                object.remove("workspaceId");
                            }
                            body = Some(params);
                        }
                    }
                    _ => unreachable!(),
                }
                if body.is_some() && verb == reqwest::Method::GET {
                    verb = reqwest::Method::POST;
                }
                let parts: Vec<&str> = path.iter().map(String::as_str).collect();
                let value = self
                    .request_scoped_verb(
                        &token,
                        &parts,
                        body,
                        organization.as_deref(),
                        &query,
                        verb,
                    )
                    .await?;
                json!({"accountId":account,"organizationId":organization,"data":value})
            }
            zuse_protocol::methods::CLOUD_BILLING_ENTITLEMENTS
            | zuse_protocol::methods::CLOUD_BILLING_CHECKOUT => {
                let org = organization.clone();
                let query = if method == zuse_protocol::methods::CLOUD_BILLING_ENTITLEMENTS
                    && params["subscriptionStatusOnly"] == true
                {
                    vec![("subscription_status_only".into(), "true".into())]
                } else {
                    Vec::new()
                };
                let (operation, body) = if method == zuse_protocol::methods::CLOUD_BILLING_CHECKOUT
                {
                    let request: zuse_protocol::cloud_billing::BillingCheckoutRequest =
                        serde_json::from_value(params)?;
                    ("checkout", Some(serde_json::to_value(request)?))
                } else {
                    ("entitlements", None)
                };
                let value = self
                    .request_scoped(
                        &token,
                        &["v1", "billing", operation],
                        body,
                        org.as_deref(),
                        &query,
                    )
                    .await?;
                json!({"accountId":account,"organizationId":org,"data":value})
            }
            zuse_protocol::methods::CLOUD_PHONE_SETTINGS
            | zuse_protocol::methods::CLOUD_PHONE_SETTINGS_UPDATE
            | zuse_protocol::methods::CLOUD_PHONE_KEY_CONNECT
            | zuse_protocol::methods::CLOUD_PHONE_KEY_DISCONNECT => {
                use zuse_protocol::cloud_phones::{ConnectRevylKey, UpdatePhoneSettings};
                let settings = ["v1", "cloud", "phones", "settings"];
                let key = ["v1", "cloud", "phones", "settings", "revyl-key"];
                let (path, body, verb): (&[&str], _, _) = match method {
                    zuse_protocol::methods::CLOUD_PHONE_SETTINGS => {
                        (&settings, None, reqwest::Method::GET)
                    }
                    zuse_protocol::methods::CLOUD_PHONE_SETTINGS_UPDATE => {
                        let request: UpdatePhoneSettings = serde_json::from_value(params)?;
                        (
                            &settings,
                            Some(serde_json::to_value(request)?),
                            reqwest::Method::POST,
                        )
                    }
                    zuse_protocol::methods::CLOUD_PHONE_KEY_CONNECT => {
                        let request: ConnectRevylKey = serde_json::from_value(params)?;
                        (
                            &key,
                            Some(serde_json::to_value(request)?),
                            reqwest::Method::POST,
                        )
                    }
                    _ => (&key, None, reqwest::Method::DELETE),
                };
                let org = organization.clone();
                let value = self
                    .request_scoped_verb(&token, path, body, org.as_deref(), &[], verb)
                    .await?;
                json!({"accountId":account,"organizationId":org,"data":value})
            }
            zuse_protocol::methods::CLOUD_BILLING_PORTAL => {
                let org = organization.clone();
                let value = self
                    .request_scoped(
                        &token,
                        &["v1", "billing", "portal"],
                        Some(json!({})),
                        org.as_deref(),
                        &[],
                    )
                    .await?;
                json!({"accountId":account,"organizationId":org,"data":value})
            }
            zuse_protocol::methods::CLOUD_AGENT_USAGE => {
                let request: zuse_protocol::usage::SummaryRequest = serde_json::from_value(params)?;
                let query: Vec<_> = [
                    ("machineId", request.machine_id),
                    ("chatId", request.chat_id),
                    ("threadId", request.thread_id),
                    ("since", request.since.map(|time| time.to_rfc3339())),
                    ("until", request.until.map(|time| time.to_rfc3339())),
                ]
                .into_iter()
                .filter_map(|(key, value)| Some((key.into(), value?)))
                .collect();
                let value = self
                    .request_scoped(
                        &token,
                        &["v1", "cloud", "agent-usage"],
                        None,
                        organization.as_deref(),
                        &query,
                    )
                    .await?;
                json!({"accountId":account,"organizationId":organization,"data":value})
            }
            zuse_protocol::methods::CLOUD_BILLING_SUMMARY
            | zuse_protocol::methods::CLOUD_BILLING_USAGE
            | zuse_protocol::methods::CLOUD_BILLING_CAP
            | zuse_protocol::methods::CLOUD_BILLING_MEMBER_LIMITS
            | zuse_protocol::methods::CLOUD_BILLING_MEMBER_LIMITS_UPDATE => {
                let mut params = params;
                if let Some(fields) = params.as_object_mut() {
                    fields.remove("expectedAccountId");
                    fields.remove("expectedOrganizationId");
                }
                let mut query = Vec::new();
                let mut body = None;
                let operation = match method {
                    zuse_protocol::methods::CLOUD_BILLING_USAGE => {
                        let request: zuse_protocol::cloud_billing::BillingUsageRequest =
                            serde_json::from_value(params)?;
                        if let Some(cursor) = request.cursor {
                            query.push(("cursor".into(), cursor));
                        }
                        query.push((
                            "limit".into(),
                            request.limit.unwrap_or(50).clamp(1, 100).to_string(),
                        ));
                        "usage"
                    }
                    zuse_protocol::methods::CLOUD_BILLING_CAP => {
                        let request: zuse_protocol::cloud_billing::BillingCapRequest =
                            serde_json::from_value(params)?;
                        body = Some(serde_json::to_value(request)?);
                        "cap"
                    }
                    zuse_protocol::methods::CLOUD_BILLING_MEMBER_LIMITS => "member-limits",
                    zuse_protocol::methods::CLOUD_BILLING_MEMBER_LIMITS_UPDATE => {
                        let request: zuse_protocol::cloud_billing::MemberLimitsUpdate =
                            serde_json::from_value(params)?;
                        body = Some(serde_json::to_value(request)?);
                        "member-limits"
                    }
                    _ => "summary",
                };
                let org = organization.clone();
                let value = self
                    .request_scoped(
                        &token,
                        &["v1", "cloud", "billing", operation],
                        body,
                        org.as_deref(),
                        &query,
                    )
                    .await?;
                json!({"accountId":account,"organizationId":org,"data":value})
            }
            zuse_protocol::methods::CLOUD_IMAGE
            | zuse_protocol::methods::CLOUD_IMAGE_DELETE
            | zuse_protocol::methods::CLOUD_IMAGE_BUILD
            | zuse_protocol::methods::CLOUD_PROJECTS
            | zuse_protocol::methods::CLOUD_PROJECT_CONNECT
            | zuse_protocol::methods::CLOUD_PROJECT_REMOVE
            | zuse_protocol::methods::CLOUD_GITHUB
            | zuse_protocol::methods::CLOUD_GITHUB_INSTALL
            | zuse_protocol::methods::CLOUD_CAPABILITIES
            | zuse_protocol::methods::CLOUD_AGENT_CONNECTIONS
            | zuse_protocol::methods::CLOUD_AGENT_CONFIGURE
            | zuse_protocol::methods::CLOUD_AGENT_LOGIN
            | zuse_protocol::methods::CLOUD_AGENT_LOGIN_STATUS
            | zuse_protocol::methods::CLOUD_AGENT_LOGIN_CANCEL
            | zuse_protocol::methods::CLOUD_AGENT_LOGIN_CODE
            | zuse_protocol::methods::CLOUD_AGENT_DISCONNECT
            | zuse_protocol::methods::CLOUD_PROJECT_ENVIRONMENT
            | zuse_protocol::methods::CLOUD_PROJECT_ENVIRONMENT_SAVE
            | zuse_protocol::methods::CLOUD_MACHINE
            | zuse_protocol::methods::CLOUD_MACHINE_SAVE
            | zuse_protocol::methods::CLOUD_MACHINE_REBUILD
            | zuse_protocol::methods::CLOUD_MACHINE_SETUP_PROPOSAL
            | zuse_protocol::methods::CLOUD_MACHINE_SETUP_APPLY
            | zuse_protocol::methods::CLOUD_MACHINE_SETUP_DISCARD
            | zuse_protocol::methods::CLOUD_PROJECT_SECRETS
            | zuse_protocol::methods::CLOUD_PROJECT_SECRET_SAVE
            | zuse_protocol::methods::CLOUD_PROJECT_SECRET_REVOKE
            | zuse_protocol::methods::CLOUD_PROVIDER_CONNECTIONS
            | zuse_protocol::methods::CLOUD_PROVIDER_CONNECTION_CREATE
            | zuse_protocol::methods::CLOUD_PROVIDER_CONNECTION_ROTATE
            | zuse_protocol::methods::CLOUD_PROVIDER_CONNECTION_DELETE => {
                let org = organization.clone();
                ensure!(
                    params["expectedAccountId"].as_str() == Some(account.as_str())
                        && params["expectedOrganizationId"].as_str() == org.as_deref()
                        && auth.user_id().as_deref() == Some(account.as_str()),
                    "Your account changed. Refresh repositories."
                );
                let mut input = params.clone();
                if let Some(object) = input.as_object_mut() {
                    object.remove("expectedAccountId");
                    object.remove("expectedOrganizationId");
                }
                let value = match method {
                    zuse_protocol::methods::CLOUD_CAPABILITIES => {
                        self.request_conditional_json(
                            &token,
                            &account,
                            org.as_deref(),
                            "capabilities",
                            &["v1", "cloud", "capabilities"],
                        )
                        .await?
                    }
                    zuse_protocol::methods::CLOUD_AGENT_CONNECTIONS => {
                        self.request_conditional_json(
                            &token,
                            &account,
                            org.as_deref(),
                            "agents",
                            &["v1", "cloud", "agents"],
                        )
                        .await?
                    }
                    zuse_protocol::methods::CLOUD_AGENT_CONFIGURE => {
                        let request: zuse_protocol::cloud_connections::ConfigureConnection =
                            serde_json::from_value(input)?;
                        self.request_scoped(
                            &token,
                            &["v1", "cloud", "agents", "configure"],
                            Some(serde_json::to_value(request)?),
                            org.as_deref(),
                            &[],
                        )
                        .await?
                    }
                    zuse_protocol::methods::CLOUD_AGENT_LOGIN => {
                        let request: zuse_protocol::cloud_connections::StartConnectionLogin =
                            serde_json::from_value(input)?;
                        self.request_scoped(
                            &token,
                            &["v1", "cloud", "agents", "login"],
                            Some(serde_json::to_value(request)?),
                            org.as_deref(),
                            &[],
                        )
                        .await?
                    }
                    zuse_protocol::methods::CLOUD_AGENT_LOGIN_STATUS
                    | zuse_protocol::methods::CLOUD_AGENT_LOGIN_CANCEL => {
                        let id = input["operationId"]
                            .as_str()
                            .filter(|s| !s.is_empty() && s.len() <= 200)
                            .ok_or_else(|| anyhow::anyhow!("Choose a pending agent login."))?;
                        self.request_scoped_verb(
                            &token,
                            &["v1", "cloud", "agents", "operations", id],
                            None,
                            org.as_deref(),
                            &[],
                            if method == zuse_protocol::methods::CLOUD_AGENT_LOGIN_CANCEL {
                                reqwest::Method::DELETE
                            } else {
                                reqwest::Method::GET
                            },
                        )
                        .await?
                    }
                    zuse_protocol::methods::CLOUD_AGENT_LOGIN_CODE => {
                        let id = input["operationId"]
                            .as_str()
                            .filter(|s| !s.is_empty() && s.len() <= 200)
                            .ok_or_else(|| anyhow::anyhow!("Choose a pending agent login."))?
                            .to_owned();
                        // Only the pasted code travels on; never logged.
                        let request: zuse_protocol::cloud_connections::SubmitLoginCode =
                            serde_json::from_value(json!({"code":input["code"]}))
                                .map_err(|_| anyhow::anyhow!("Paste the code Google showed."))?;
                        ensure!(
                            request.normalized().is_some(),
                            "Paste the code Google showed."
                        );
                        self.request_scoped(
                            &token,
                            &["v1", "cloud", "agents", "operations", &id, "code"],
                            Some(serde_json::to_value(request)?),
                            org.as_deref(),
                            &[],
                        )
                        .await?
                    }
                    zuse_protocol::methods::CLOUD_AGENT_DISCONNECT => {
                        let id = input["connectionId"]
                            .as_str()
                            .filter(|s| !s.is_empty() && s.len() <= 200)
                            .ok_or_else(|| anyhow::anyhow!("Choose an agent connection."))?;
                        self.request_scoped_verb(
                            &token,
                            &["v1", "cloud", "agents", id],
                            None,
                            org.as_deref(),
                            &[],
                            reqwest::Method::DELETE,
                        )
                        .await?
                    }
                    zuse_protocol::methods::CLOUD_PROJECT_SECRETS
                    | zuse_protocol::methods::CLOUD_PROJECT_SECRET_SAVE
                    | zuse_protocol::methods::CLOUD_PROJECT_SECRET_REVOKE => {
                        let project = input["projectId"]
                            .as_str()
                            .filter(|id| !id.is_empty() && id.len() <= 200)
                            .ok_or_else(|| anyhow::anyhow!("Choose a project."))?
                            .to_owned();
                        let mut path = vec!["v1", "cloud", "projects", project.as_str(), "secrets"];
                        let save = method == zuse_protocol::methods::CLOUD_PROJECT_SECRET_SAVE;
                        let revoke = method == zuse_protocol::methods::CLOUD_PROJECT_SECRET_REVOKE;
                        let secret = input["secretId"].as_str().unwrap_or_default().to_owned();
                        let query = if revoke {
                            ensure!(
                                !secret.is_empty() && secret.len() <= 200,
                                "Choose a secret."
                            );
                            path.push(&secret);
                            vec![(
                                "expectedRevision".into(),
                                input["expectedRevision"]
                                    .as_i64()
                                    .ok_or_else(|| {
                                        anyhow::anyhow!(
                                            "Reload secret metadata before changing it."
                                        )
                                    })?
                                    .to_string(),
                            )]
                        } else {
                            vec![]
                        };
                        let body = if save {
                            let object = input
                                .as_object_mut()
                                .ok_or_else(|| anyhow::anyhow!("Invalid secret request."))?;
                            object.remove("projectId");
                            Some(input)
                        } else {
                            None
                        };
                        self.request_scoped_verb(
                            &token,
                            &path,
                            body,
                            org.as_deref(),
                            &query,
                            if revoke {
                                reqwest::Method::DELETE
                            } else if save {
                                reqwest::Method::POST
                            } else {
                                reqwest::Method::GET
                            },
                        )
                        .await?
                    }
                    zuse_protocol::methods::CLOUD_PROVIDER_CONNECTIONS => {
                        self.request_scoped_verb(
                            &token,
                            &["v1", "cloud", "provider-connections"],
                            None,
                            org.as_deref(),
                            &[],
                            reqwest::Method::GET,
                        )
                        .await?
                    }
                    zuse_protocol::methods::CLOUD_PROVIDER_CONNECTION_CREATE => {
                        self.request_scoped_verb(
                            &token,
                            &["v1", "cloud", "provider-connections"],
                            Some(input),
                            org.as_deref(),
                            &[],
                            reqwest::Method::POST,
                        )
                        .await?
                    }
                    zuse_protocol::methods::CLOUD_PROVIDER_CONNECTION_ROTATE
                    | zuse_protocol::methods::CLOUD_PROVIDER_CONNECTION_DELETE => {
                        let delete =
                            method == zuse_protocol::methods::CLOUD_PROVIDER_CONNECTION_DELETE;
                        let connection_id = input["connectionId"]
                            .as_str()
                            .filter(|id| {
                                !id.is_empty()
                                    && id.len() <= 128
                                    && id
                                        .bytes()
                                        .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
                            })
                            .ok_or_else(|| anyhow::anyhow!("Unknown provider connection."))?
                            .to_owned();
                        if let Some(object) = input.as_object_mut() {
                            object.remove("connectionId");
                        }
                        if delete {
                            self.request_scoped_verb(
                                &token,
                                &["v1", "cloud", "provider-connections", &connection_id],
                                None,
                                org.as_deref(),
                                &[],
                                reqwest::Method::DELETE,
                            )
                            .await?
                        } else {
                            self.request_scoped_verb(
                                &token,
                                &[
                                    "v1",
                                    "cloud",
                                    "provider-connections",
                                    &connection_id,
                                    "rotate",
                                ],
                                Some(input),
                                org.as_deref(),
                                &[],
                                reqwest::Method::POST,
                            )
                            .await?
                        }
                    }
                    zuse_protocol::methods::CLOUD_MACHINE_REBUILD => {
                        self.request_scoped_verb(
                            &token,
                            &["v1", "cloud", "machine", "rebuild"],
                            Some(serde_json::json!({})),
                            org.as_deref(),
                            &[],
                            reqwest::Method::POST,
                        )
                        .await?
                    }
                    zuse_protocol::methods::CLOUD_MACHINE_SETUP_PROPOSAL
                    | zuse_protocol::methods::CLOUD_MACHINE_SETUP_APPLY
                    | zuse_protocol::methods::CLOUD_MACHINE_SETUP_DISCARD => {
                        let proposal = input["proposalId"]
                            .as_str()
                            .filter(|id| zuse_protocol::machine_setup::proposal_id_valid(id))
                            .ok_or_else(|| anyhow::anyhow!("Unknown image proposal."))?
                            .to_owned();
                        let action = match method {
                            zuse_protocol::methods::CLOUD_MACHINE_SETUP_APPLY => Some("apply"),
                            zuse_protocol::methods::CLOUD_MACHINE_SETUP_DISCARD => Some("discard"),
                            _ => None,
                        };
                        let mut path = vec!["v1", "cloud", "machine", "setup-proposals", &proposal];
                        path.extend(action);
                        self.request_scoped_verb(
                            &token,
                            &path,
                            action.map(|_| serde_json::json!({})),
                            org.as_deref(),
                            &[],
                            if action.is_some() {
                                reqwest::Method::POST
                            } else {
                                reqwest::Method::GET
                            },
                        )
                        .await?
                    }
                    zuse_protocol::methods::CLOUD_MACHINE
                    | zuse_protocol::methods::CLOUD_MACHINE_SAVE => {
                        let save = method == zuse_protocol::methods::CLOUD_MACHINE_SAVE;
                        let body = if save {
                            let request: zuse_protocol::cloud_computers::SaveMachine =
                                serde_json::from_value(input)?;
                            Some(serde_json::to_value(request)?)
                        } else {
                            None
                        };
                        self.request_scoped_verb(
                            &token,
                            &["v1", "cloud", "machine"],
                            body,
                            org.as_deref(),
                            &[],
                            if save {
                                reqwest::Method::PUT
                            } else {
                                reqwest::Method::GET
                            },
                        )
                        .await?
                    }
                    zuse_protocol::methods::CLOUD_PROJECT_ENVIRONMENT
                    | zuse_protocol::methods::CLOUD_PROJECT_ENVIRONMENT_SAVE => {
                        let project = input["projectId"]
                            .as_str()
                            .filter(|s| !s.is_empty() && s.len() <= 200)
                            .ok_or_else(|| anyhow::anyhow!("Choose a repository environment."))?
                            .to_owned();
                        let save = method == zuse_protocol::methods::CLOUD_PROJECT_ENVIRONMENT_SAVE;
                        let body = if save {
                            input.as_object_mut().unwrap().remove("projectId");
                            let request: zuse_protocol::cloud_computers::SaveEnvironment =
                                serde_json::from_value(input)?;
                            Some(serde_json::to_value(request)?)
                        } else {
                            None
                        };
                        self.request_scoped_verb(
                            &token,
                            &["v1", "cloud", "projects", &project, "environment"],
                            body,
                            org.as_deref(),
                            &[],
                            if save {
                                reqwest::Method::PUT
                            } else {
                                reqwest::Method::GET
                            },
                        )
                        .await?
                    }
                    zuse_protocol::methods::CLOUD_GITHUB_INSTALL => {
                        let action = input["action"].as_str().unwrap_or("start");
                        let (operation, body, query) = match action {
                            "start" => ("install", Some(json!({})), vec![]),
                            "status" | "cancel" | "select" | "confirm" => {
                                let id = input["operationId"]
                                    .as_str()
                                    .filter(|id| uuid::Uuid::parse_str(id).is_ok())
                                    .ok_or_else(|| {
                                        anyhow::anyhow!(
                                            "Refresh the GitHub connection and try again."
                                        )
                                    })?;
                                if action == "status" {
                                    ("status", None, vec![("operationId".into(), id.to_owned())])
                                } else if action == "confirm" {
                                    // The code shown in the OAuth browser; the
                                    // server normalizes case and separators.
                                    let code = input["confirmationCode"]
                                        .as_str()
                                        .map(str::trim)
                                        .filter(|code| !code.is_empty() && code.len() <= 64)
                                        .ok_or_else(|| {
                                            anyhow::anyhow!("Enter the code shown in your browser.")
                                        })?;
                                    (
                                        "confirm",
                                        Some(json!({"operationId":id,"confirmationCode":code})),
                                        vec![],
                                    )
                                } else if action == "select" {
                                    let installation = input["installationId"]
                                        .as_i64()
                                        .filter(|id| *id > 0)
                                        .ok_or_else(|| {
                                            anyhow::anyhow!("Choose a GitHub installation.")
                                        })?;
                                    (
                                        "select",
                                        Some(
                                            json!({"operationId":id,"installationId":installation}),
                                        ),
                                        vec![],
                                    )
                                } else {
                                    ("cancel", Some(json!({"operationId":id})), vec![])
                                }
                            }
                            "remove" => {
                                let installation = input["installationId"]
                                    .as_i64()
                                    .filter(|id| *id > 0)
                                    .ok_or_else(|| {
                                        anyhow::anyhow!("Choose a GitHub installation.")
                                    })?;
                                (
                                    "remove",
                                    Some(json!({"installationId":installation})),
                                    vec![],
                                )
                            }
                            "disconnect" => ("disconnect", Some(json!({})), vec![]),
                            _ => anyhow::bail!("Unknown GitHub connection action."),
                        };
                        self.request_scoped(
                            &token,
                            &["v1", "cloud", "github", operation],
                            body,
                            org.as_deref(),
                            &query,
                        )
                        .await?
                    }
                    zuse_protocol::methods::CLOUD_IMAGE => {
                        self.request_scoped(
                            &token,
                            &["v1", "cloud", "image"],
                            None,
                            org.as_deref(),
                            &[],
                        )
                        .await?
                    }
                    zuse_protocol::methods::CLOUD_IMAGE_DELETE => {
                        let request: zuse_protocol::cloud_projects::ImageDeleteRequest =
                            serde_json::from_value(params)?;
                        self.request_scoped(
                            &token,
                            &["v1", "cloud", "image", "delete"],
                            Some(serde_json::to_value(request)?),
                            org.as_deref(),
                            &[],
                        )
                        .await?
                    }
                    zuse_protocol::methods::CLOUD_IMAGE_BUILD => {
                        let request: zuse_protocol::cloud_projects::ImageBuildRequest =
                            serde_json::from_value(params)?;
                        self.request_scoped(
                            &token,
                            &["v1", "cloud", "image", "build"],
                            Some(serde_json::to_value(request)?),
                            org.as_deref(),
                            &[],
                        )
                        .await?
                    }
                    zuse_protocol::methods::CLOUD_PROJECT_CONNECT => {
                        let request: zuse_protocol::cloud_projects::ProjectConnectRequest =
                            serde_json::from_value(params)?;
                        self.request_scoped(
                            &token,
                            &["v1", "cloud", "projects"],
                            Some(serde_json::to_value(request)?),
                            org.as_deref(),
                            &[],
                        )
                        .await?
                    }
                    zuse_protocol::methods::CLOUD_PROJECT_REMOVE => {
                        let request: zuse_protocol::cloud_projects::ProjectRemoveRequest =
                            serde_json::from_value(params)?;
                        ensure!(
                            !request.project_id.is_empty() && request.project_id.len() <= 1024,
                            "Choose a repository to remove."
                        );
                        self.request_scoped_verb(
                            &token,
                            &["v1", "cloud", "projects", &request.project_id],
                            None,
                            org.as_deref(),
                            &[],
                            reqwest::Method::DELETE,
                        )
                        .await?
                    }
                    zuse_protocol::methods::CLOUD_GITHUB => {
                        self.request_conditional_json(
                            &token,
                            &account,
                            org.as_deref(),
                            "github",
                            &["v1", "cloud", "github"],
                        )
                        .await?
                    }
                    _ => {
                        self.request_conditional_json(
                            &token,
                            &account,
                            org.as_deref(),
                            "projects",
                            &["v1", "cloud", "projects"],
                        )
                        .await?
                    }
                };
                json!({"accountId":account,"organizationId":org,"data":value})
            }
            zuse_protocol::methods::CLOUD_CONTEXT => {
                // Fetch account context and per-workspace model catalog in
                // parallel so opening a cloud chat or Intern pays one RTT
                // instead of two sequential round trips.
                let workspace = params["workspaceId"].as_str();
                let context_fut = self.request_conditional_json(
                    &token,
                    &account,
                    organization.as_deref(),
                    "context",
                    &["v1", "cloud", "context"],
                );
                let catalog_fut = async {
                    if let Some(workspace) = workspace {
                        Some(
                            self.request_unmapped(
                                &token,
                                &["v1", "cloud", "workspaces", workspace, "model-catalog"],
                                None,
                                organization.as_deref(),
                                reqwest::Method::GET,
                            )
                            .await,
                        )
                    } else {
                        None
                    }
                };
                let (value_res, catalog_res) = tokio::join!(context_fut, catalog_fut);
                let value = value_res?;
                let mut context = json!({"accountId":account,"organizationId":organization,"ownerId":value["ownerId"],"apiOrigin":self.origin.as_str(),"projects":value["projects"],"agentCatalog":value["agentCatalog"],"providerAgentCatalogs":value["providerAgentCatalogs"],"providerOffers":value["providerOffers"],"computerCapabilities":value["computerCapabilities"],"commandAdmissionVersion":value["commandAdmissionVersion"],"launchAttachmentHoldVersion":value["launchAttachmentHoldVersion"],"launchAttachmentLimit":value["launchAttachmentLimit"],"agentConnections":value["agentConnections"]});
                if let (Some(workspace), Some(task_res)) = (workspace, catalog_res) {
                    let task = match task_res {
                        Ok(task) => task,
                        Err(error) => {
                            tracing::warn!(workspace, %error, "cloud task model catalog unavailable; using legacy account catalog");
                            json!({"catalog":value["agentCatalog"],"legacy":true})
                        }
                    };
                    context["taskLegacyCatalog"] = task["legacy"].clone();
                    context["taskWorkspaceId"] = json!(workspace);
                    context["taskAgentCatalog"] = task["catalog"].clone();
                    context["taskModelCatalogRevision"] = task["policyRevision"].clone();
                    context["taskOffers"] = task["offers"].clone();
                }
                context
            }
            zuse_protocol::methods::CLOUD_CREATE => {
                let mut params = params;
                if let Some(expected) = params.get("expectedAccountId") {
                    ensure!(
                        expected.as_str() == Some(account.as_str())
                            && params["expectedOrganizationId"].as_str() == organization.as_deref(),
                        "The account changed. Select the cloud destination again."
                    );
                }
                if let Some(body) = params.as_object_mut() {
                    body.remove("attachmentTransfers");
                    body.remove("expectedAccountId");
                    body.remove("expectedOrganizationId");
                }
                let request: zuse_protocol::cloud::CloudWorkspaceCreateRequest =
                    serde_json::from_value(params)?;
                let value = self
                    .request_scoped(
                        &token,
                        &["v1", "cloud", "workspaces"],
                        Some(request.to_wire()?),
                        organization.as_deref(),
                        &[],
                    )
                    .await?;
                json!({"accountId":account,"organizationId":organization,"workspace":value})
            }
            LIST => {
                let archived = params["archived"] == true;
                let value = self
                    .request_conditional_json(
                        &token,
                        &account,
                        organization.as_deref(),
                        if archived { ALL_CHATS } else { OPEN_CHATS },
                        &["v1", "cloud", "workspaces"],
                    )
                    .await?;
                // Each row goes on as the server sent it, so the app has every
                // field of it; the engine reads only what it acts on.
                let rows = value["workspaces"]
                    .as_array()
                    .ok_or_else(|| anyhow::anyhow!("Invalid cloud workspace list."))?;
                let mut listed = Vec::with_capacity(rows.len());
                for row in rows {
                    // One row this build can't read never hides the others.
                    let mut workspace: Workspace = match serde_json::from_value(row.clone()) {
                        Ok(workspace) => workspace,
                        Err(error) => {
                            tracing::warn!(%error, "skipping an unreadable cloud workspace row");
                            continue;
                        }
                    };
                    let mut row = row.clone();
                    if organization.is_none() {
                        self.local_cleanup(&account, &mut workspace, false);
                        if let Some(cleanup) = &workspace.local_mirror_cleanup {
                            row["localMirrorCleanup"] = serde_json::to_value(cleanup)?;
                        }
                    }
                    // An Intern's computer is its Intern's, never a chat, even
                    // from a server that ignores the chats-only ask.
                    if workspace.rpc_protocol.as_deref() == Some("zuse-rpc-v1")
                        && !zuse_protocol::interns::is_computer_row(&row)
                    {
                        listed.push(row);
                    }
                }
                #[cfg(unix)]
                if !archived && !self.hosted && organization.is_none() {
                    let open: Vec<String> = rows
                        .iter()
                        .filter_map(|row| row["workspaceId"].as_str().map(str::to_owned))
                        .collect();
                    self.clean_up_left_chats(&token, &account, &open).await;
                }
                json!({"accountId":account,"organizationId":organization,"apiOrigin":self.origin.as_str(),"workspaces":listed})
            }
            zuse_protocol::methods::CLOUD_COMPUTER_RECREATION => {
                self.computer_recreation(&token, &account, organization.as_deref(), &params)
                    .await?
            }
            zuse_protocol::methods::CLOUD_RUNTIME_UPDATE_STATUS => {
                self.runtime_update_status(&token, &account, organization.as_deref(), &params)
                    .await?
            }
            zuse_protocol::methods::CLOUD_ALLOCATION_RETRY => {
                self.allocation_retry(&token, &account, organization.as_deref(), &params)
                    .await?
            }
            zuse_protocol::methods::CLOUD_RUNTIME_REPAIR => {
                self.runtime_repair(&token, &account, organization.as_deref(), &params)
                    .await?
            }
            zuse_protocol::methods::CLOUD_WORKSPACE => {
                let id = params["workspaceId"]
                    .as_str()
                    .filter(|id| !id.is_empty())
                    .ok_or_else(|| anyhow::anyhow!("Select a workspace."))?;
                ensure!(
                    params["expectedAccountId"].as_str() == Some(account.as_str())
                        && params["expectedOrganizationId"].as_str() == organization.as_deref(),
                    "The account changed. Select the workspace again."
                );
                #[cfg(not(target_arch = "wasm32"))]
                let catalog_revision = (!self.hosted).then(|| cache_scope.revision());
                let value = match self
                    .request_scoped(
                        &token,
                        &["v1", "cloud", "workspaces", id],
                        None,
                        organization.as_deref(),
                        &[],
                    )
                    .await
                {
                    Ok(value) => value,
                    Err(error) => {
                        #[cfg(not(target_arch = "wasm32"))]
                        if let Some(revision) = catalog_revision
                            && let Some(failure) = error.downcast_ref::<CloudHttpFailure>()
                            && (failure.0 == reqwest::StatusCode::NOT_FOUND
                                || withdraws_access(failure))
                        {
                            sidebar_cache::remove_workspace(cache_scope, revision, id);
                            cache_scope.if_current(revision, || {
                                invalidate_native_history(cache_scope, Some(&[id]))
                            });
                        }
                        return Err(error);
                    }
                };
                let logs = if params["includePreparationLogs"] == true {
                    self.request_scoped(
                        &token,
                        &["v1", "cloud", "workspaces", id, "preparation-logs"],
                        None,
                        organization.as_deref(),
                        &[],
                    )
                    .await?
                } else {
                    Value::Null
                };
                let workspace_row = value.get("workspace").unwrap_or(&value);
                #[cfg(not(target_arch = "wasm32"))]
                if let Some(revision) = catalog_revision {
                    sidebar_cache::upsert_workspace(cache_scope, revision, workspace_row);
                }
                json!({"accountId":account,"organizationId":organization,"workspace":workspace_row,"preparationLogs":logs})
            }
            READ => 'history: {
                let id = params["workspaceId"]
                    .as_str()
                    .ok_or_else(|| anyhow::anyhow!("Select a workspace."))?;
                let before = params["beforeSequence"].as_i64();
                ensure!(
                    before.is_none_or(|n| n > 0 && n < 9_007_199_254_740_991),
                    "Invalid history cursor."
                );
                let requested_session = params["sessionId"].as_str().filter(|s| !s.is_empty());

                let history = self.scoped_history_reader(&account, organization.as_deref())?;
                let (workspace_value, saved_override, viewport_has_head) = if params["toolBlobRef"]
                    .as_str()
                    .is_some()
                    || requested_session.is_none()
                {
                    let value = self
                        .fetch_workspace_for_read(&token, id, cache_scope)
                        .await?;
                    (value, None, false)
                } else {
                    let session_param = requested_session.expect("checked Some");
                    let viewport_known = if before.is_none() {
                        let cursor = &params["knownCursor"];
                        match (
                            cursor["runtimeGeneration"].as_i64(),
                            cursor["epoch"].as_str().filter(|s| !s.is_empty()),
                            cursor["version"].as_i64(),
                        ) {
                            (Some(generation), Some(epoch), Some(version)) => {
                                Some((generation, epoch.to_owned(), version))
                            }
                            _ => None,
                        }
                    } else {
                        None
                    };
                    let (known_cursor, viewport_has_head) = if let Some(known) = viewport_known {
                        (Some(known), true)
                    } else {
                        #[cfg(not(target_arch = "wasm32"))]
                        // Only incremental callers accept a head-only reply, so a
                        // full-history read must not send the engine's own validator.
                        let cached = if before.is_none()
                            && !self.hosted
                            && params["incremental"] == true
                        {
                            history
                                .cached_head(&token, id, session_param)
                                .ok()
                                .flatten()
                                .or_else(|| {
                                    history
                                        .provisional_head(id, Some(session_param))
                                        .ok()
                                        .flatten()
                                })
                                .map(|h| (h.runtime_generation, h.cursor.epoch, h.cursor.version))
                        } else {
                            None
                        };
                        #[cfg(target_arch = "wasm32")]
                        let cached = None;
                        (cached, false)
                    };
                    let mut query = task_history_query(before, !cfg!(target_arch = "wasm32"));
                    query.push(("includeWorkspace".into(), "true".into()));
                    if before.is_none() {
                        if let Some((generation, epoch, version)) = &known_cursor {
                            query.push(("knownGeneration".into(), generation.to_string()));
                            query.push(("knownEpoch".into(), epoch.clone()));
                            query.push(("knownVersion".into(), version.to_string()));
                        }
                    }
                    match self
                        .request_scoped(
                            &token,
                            &[
                                "v1",
                                "cloud",
                                "workspaces",
                                id,
                                "sessions",
                                session_param,
                                "task-history",
                            ],
                            None,
                            organization.as_deref(),
                            &query,
                        )
                        .await
                    {
                        Ok(saved) => {
                            if saved["workspace"].is_object() {
                                (
                                    saved["workspace"].clone(),
                                    Some(Ok(saved)),
                                    viewport_has_head,
                                )
                            } else {
                                let value = self
                                    .fetch_workspace_for_read(&token, id, cache_scope)
                                    .await?;
                                (value, Some(Ok(saved)), viewport_has_head)
                            }
                        }
                        Err(error) => {
                            if error.downcast_ref::<CloudHttpFailure>().is_some_and(|f| {
                                f.0 == reqwest::StatusCode::NOT_FOUND
                                    && f.1.as_deref() == Some("cloud_workspace_not_found")
                            }) {
                                #[cfg(not(target_arch = "wasm32"))]
                                invalidate_native_history(cache_scope, Some(&[id]));
                                return Err(anyhow::Error::new(zuse_rpc::RpcError::Capability(
                                    "workspace_not_found".into(),
                                )));
                            }
                            let value = self
                                .fetch_workspace_for_read(&token, id, cache_scope)
                                .await?;
                            (value, Some(Err(error)), viewport_has_head)
                        }
                    }
                };
                let mut command_metadata = workspace_value
                    .get("workspace")
                    .unwrap_or(&workspace_value)
                    .clone();
                let mut workspace: Workspace =
                    serde_json::from_value(workspace_value["workspace"].clone())
                        .or_else(|_| serde_json::from_value(workspace_value.clone()))?;
                if let Some(reference) = params["toolBlobRef"].as_str() {
                    let offset = params["offset"]
                        .as_u64()
                        .filter(|n| *n <= 32 * 1024 * 1024)
                        .ok_or_else(|| anyhow::anyhow!("Invalid tool output cursor."))?;
                    let query = vec![
                        ("blobRef".into(), reference.to_owned()),
                        ("offset".into(), offset.to_string()),
                        ("limit".into(), "65536".into()),
                    ];
                    let output = self
                        .request_scoped(
                            &token,
                            &["v1", "cloud", "workspaces", id, "tool-output"],
                            None,
                            organization.as_deref(),
                            &query,
                        )
                        .await?;
                    let mut reply = history_base_reply(&account, &command_metadata);
                    reply["toolOutput"] = output;
                    break 'history reply;
                }
                ensure!(
                    workspace.rpc_protocol.as_deref()
                        == Some(zuse_protocol::cloud_gateway::RUST_RPC),
                    "This workspace requires a runtime update."
                );
                let session = requested_session
                    .unwrap_or(&workspace.initial_session_id)
                    .to_owned();
                let session = session.as_str();
                // This read has no provider dependency. An admitted command is
                // explicitly different from a guest transcript/cursor.
                let query = task_history_query(before, !cfg!(target_arch = "wasm32"));
                let saved_result = match saved_override {
                    Some(res) => res,
                    None => {
                        self.request_scoped(
                            &token,
                            &[
                                "v1",
                                "cloud",
                                "workspaces",
                                id,
                                "sessions",
                                session,
                                "task-history",
                            ],
                            None,
                            organization.as_deref(),
                            &query,
                        )
                        .await
                    }
                };
                let mut saved_result = saved_result;
                if let Ok(saved) = &saved_result {
                    if saved["source"] == "not-modified" {
                        let parsed = (
                            saved["runtimeGeneration"].as_i64(),
                            serde_json::from_value::<zuse_cloud_projection::Cursor>(
                                saved["cursor"].clone(),
                            )
                            .ok(),
                        );
                        let mut reauthorized = None;
                        if let (Some(generation), Some(cursor)) = &parsed {
                            #[cfg(not(target_arch = "wasm32"))]
                            if !self.hosted {
                                reauthorized = history
                                    .reauthorize_saved_head(
                                        &token,
                                        id,
                                        session,
                                        *generation,
                                        cursor,
                                    )
                                    .ok()
                                    .flatten();
                            }
                        }
                        if viewport_has_head {
                            let mut reply = history_base_reply(&account, &command_metadata);
                            reply["source"] = json!("postgres");
                            reply["notModified"] = json!(true);
                            reply["savedConfig"] = saved["savedConfig"].clone();
                            reply["runtimeGeneration"] = saved["runtimeGeneration"].clone();
                            reply["cursor"] = saved["cursor"].clone();
                            reply["sessionId"] = json!(session);
                            carry_registered(&mut reply, &saved);
                            break 'history reply;
                        } else if let Some(mut head) = reauthorized.filter(|head| {
                            params["incremental"] == true || head.older_message_sequence.is_none()
                        }) {
                            if !saved["savedConfig"].is_null() {
                                zuse_model::cloud::overlay_saved_config(
                                    &mut head,
                                    session,
                                    &saved["savedConfig"],
                                );
                            }
                            let mut reply = history_base_reply(&account, &command_metadata);
                            reply["head"] = serde_json::to_value(head)?;
                            reply["source"] = json!("postgres");
                            carry_registered(&mut reply, &saved);
                            reply["historyPage"] = json!(false);
                            reply["requestedBefore"] = Value::Null;
                            break 'history reply;
                        } else {
                            // Local cache entry was absent/evicted and the viewport lacks a head:
                            // fetch once without known-cursor validators. Ask for the
                            // workspace again so the reply reflects current permissions.
                            let mut retry_query = query.clone();
                            retry_query.push(("includeWorkspace".into(), "true".into()));
                            saved_result = self
                                .request_scoped(
                                    &token,
                                    &[
                                        "v1",
                                        "cloud",
                                        "workspaces",
                                        id,
                                        "sessions",
                                        session,
                                        "task-history",
                                    ],
                                    None,
                                    organization.as_deref(),
                                    &retry_query,
                                )
                                .await;
                            if let Ok(retry) = &saved_result {
                                if let Ok(fresh) =
                                    serde_json::from_value::<Workspace>(retry["workspace"].clone())
                                {
                                    workspace = fresh;
                                    command_metadata = retry["workspace"].clone();
                                }
                            }
                        }
                    }
                }
                // The registered conversations go with the reply, whichever shape its history takes below.
                let mut kept = Value::Null;
                if let Ok(saved) = saved_result {
                    #[cfg(not(target_arch = "wasm32"))]
                    if saved["cacheProjection"].is_object() && saved["source"] != "runtime" {
                        let _ = history.cache_projection(&token, &saved["cacheProjection"]);
                    }
                    if saved["source"] == "admission" {
                        let empty_admission = saved["admission"]["firstMessage"]
                            .as_str()
                            .is_none_or(|s| s.trim().is_empty())
                            && saved["admission"]["attachments"]
                                .as_array()
                                .is_none_or(|a| a.is_empty());
                        let head = if saved["session"].is_object() && empty_admission {
                            task_commands::registered_head(&workspace, session, &saved["session"])?
                        } else {
                            task_commands::admission_head(
                                &workspace,
                                &saved["admission"],
                                saved["acceptedAt"].as_i64().unwrap_or_default(),
                                saved["queuePaused"].as_bool().unwrap_or(false),
                            )?
                        };
                        let mut reply = history_base_reply(&account, &command_metadata);
                        reply["head"] = serde_json::to_value(head)?;
                        reply["source"] = json!("admission");
                        reply["admission"] = saved["admission"].clone();
                        reply["session"] = saved["session"].clone();
                        carry_registered(&mut reply, &saved);
                        reply["acceptedAt"] = saved["acceptedAt"].clone();
                        break 'history reply;
                    }
                    if saved["source"] == "runtime" {
                        let head = decode_runtime_head(&history, &token, before, &saved)?;
                        if params["incremental"] == true
                            || before.is_some()
                            || head.older_message_sequence.is_none()
                        {
                            ensure!(
                                before.is_none() || params["cursor"] == json!(head.cursor),
                                "Saved history changed. Reopen the conversation to refresh it."
                            );
                            let mut reply = history_base_reply(&account, &command_metadata);
                            reply["head"] = serde_json::to_value(head)?;
                            reply["source"] = json!("postgres");
                            carry_registered(&mut reply, &saved);
                            reply["historyPage"] = json!(before.is_some());
                            reply["requestedBefore"] = json!(before);
                            break 'history reply;
                        }
                    }
                    kept = saved;
                }
                let mut head: Head = history
                    .head(&token, id, session)
                    .await
                    .map_err(|_| anyhow::anyhow!("Saved cloud history is unavailable. Try again."))?
                    .ok_or_else(|| {
                        // A conversation nothing has been written to yet is
                        // starting, not failing: say so in a way callers can tell.
                        zuse_rpc::RpcError::Capability(
                            zuse_protocol::cloud::HISTORY_NOT_SAVED.into(),
                        )
                    })?;
                if let Some(before) = before {
                    ensure!(
                        params["cursor"] == json!(head.cursor),
                        "Saved history changed. Reopen the conversation to refresh it."
                    );
                    let page = history.page(&token, &head, before).await?.ok_or_else(|| {
                        anyhow::anyhow!("Saved history is still being uploaded. Try again.")
                    })?;
                    head.transcript.replay_baseline =
                        Some(zuse_model::TranscriptBaseline::capture(&page.entries));
                    head.transcript.frame = zuse_model::TranscriptFrame::Reset {
                        reset: page.entries.into(),
                    };
                    head.older_message_sequence = page.older_message_sequence;
                    let mut reply = history_base_reply(&account, &command_metadata);
                    reply["head"] = serde_json::to_value(head)?;
                    carry_registered(&mut reply, &kept);
                    reply["historyPage"] = json!(true);
                    reply["requestedBefore"] = json!(before);
                    break 'history reply;
                }
                if params["incremental"] == true {
                    let mut reply = history_base_reply(&account, &command_metadata);
                    reply["head"] = serde_json::to_value(head)?;
                    carry_registered(&mut reply, &kept);
                    break 'history reply;
                }
                // Fully materialize saved pages for the existing transcript renderer, without opening an execution channel.
                let mut entries = match &head.transcript.frame {
                    zuse_model::TranscriptFrame::Reset { reset } => reset.as_ref().clone(),
                    _ => anyhow::bail!("Saved history is invalid."),
                };
                let mut before = head.older_message_sequence;
                let mut bytes = serde_json::to_vec(&entries)?.len();
                while let Some(n) = before {
                    let page = history.page(&token, &head, n).await?.ok_or_else(|| {
                        anyhow::anyhow!("Saved history is still being uploaded. Try again.")
                    })?;
                    before = page.older_message_sequence;
                    bytes += serde_json::to_vec(&page.entries)?.len();
                    ensure!(
                        bytes <= 64 * 1024 * 1024,
                        "This conversation is too large to open in this view."
                    );
                    let mut older = page.entries;
                    older.append(&mut entries);
                    entries = older;
                }
                head.transcript.replay_baseline =
                    Some(zuse_model::TranscriptBaseline::capture(&entries));
                head.transcript.frame = zuse_model::TranscriptFrame::Reset {
                    reset: entries.into(),
                };
                head.older_message_sequence = None;
                let mut reply = history_base_reply(&account, &command_metadata);
                reply["head"] = serde_json::to_value(head)?;
                carry_registered(&mut reply, &kept);
                reply
            }
            CLEANUP_MIRROR => {
                ensure!(
                    organization.is_none(),
                    "Local folder sync is available for personal computers."
                );
                let id = params["workspaceId"]
                    .as_str()
                    .ok_or_else(|| anyhow::anyhow!("Select a workspace."))?;
                let value = self
                    .request(&token, &["v1", "cloud", "workspaces", id], None)
                    .await?;
                let mut value = value.get("workspace").cloned().unwrap_or(value);
                let mut row: Workspace = serde_json::from_value(value.clone())?;
                ensure!(
                    matches!(row.state.as_str(), "archived" | "deleting" | "deleted"),
                    "The workspace must finish archiving before local cleanup."
                );
                self.local_cleanup(&account, &mut row, true);
                value["localMirrorCleanup"] = serde_json::to_value(row.local_mirror_cleanup)?;
                json!({"accountId": account, "workspace": value})
            }
            zuse_protocol::methods::CLOUD_INTERNS => {
                let id = params["workspaceId"]
                    .as_str()
                    .filter(|id| !id.is_empty())
                    .ok_or_else(|| anyhow::anyhow!("Select a workspace."))?;
                let interns = self
                    .request_scoped(
                        &token,
                        // Pre-rename route: the deployed server only mounts this one.
                        &["v1", "cloud", "workspaces", id, "zappers"],
                        None,
                        organization.as_deref(),
                        &[],
                    )
                    .await?;
                json!({"accountId":account,"interns":current_snapshots(interns)})
            }
            zuse_protocol::methods::CLOUD_INTERN_COMPUTERS => {
                let computers = match self
                    .request_unmapped(
                        &token,
                        // Pre-rename route: the deployed server only mounts this one.
                        &["v1", "cloud", "zapper-computers"],
                        None,
                        organization.as_deref(),
                        reqwest::Method::GET,
                    )
                    .await
                {
                    Ok(value) => ["zapperComputers", "internComputers"]
                        .into_iter()
                        .map(|key| value[key].clone())
                        .find(|list| !list.is_null())
                        .map(current_computers)
                        .unwrap_or_else(|| json!([])),
                    // A server from before Intern computers were their own
                    // lists none; it is deployed before apps that ask.
                    Err(error)
                        if error
                            .downcast_ref::<CloudHttpFailure>()
                            .is_some_and(|failure| failure.status() == 404) =>
                    {
                        json!([])
                    }
                    Err(error) => return Err(error),
                };
                json!({"accountId":account,"organizationId":organization,"internComputers":computers})
            }
            zuse_protocol::methods::CLOUD_INTERN_COMPUTER_DELETE => {
                let intern = params["internId"]
                    .as_str()
                    .or_else(|| params[zuse_protocol::interns::legacy::ID_FIELD].as_str())
                    .filter(|id| !id.is_empty())
                    .ok_or_else(|| anyhow::anyhow!("Select an Intern."))?;
                ensure!(
                    params["expectedAccountId"].as_str() == Some(account.as_str())
                        && params["expectedOrganizationId"].as_str() == organization.as_deref(),
                    "The account changed. Select the Intern again."
                );
                let deleted = self
                    .request_scoped_verb(
                        &token,
                        &["v1", "cloud", "zapper-computers", intern],
                        None,
                        organization.as_deref(),
                        &[],
                        reqwest::Method::DELETE,
                    )
                    .await?;
                json!({"accountId":account,"organizationId":organization,"deleted":deleted})
            }
            zuse_protocol::methods::CLOUD_WORKSPACE_RENAME => {
                let id = params["workspaceId"]
                    .as_str()
                    .ok_or_else(|| anyhow::anyhow!("Select a workspace."))?;
                let title = params["title"]
                    .as_str()
                    .ok_or_else(|| anyhow::anyhow!("Enter a chat name."))?;
                let workspace = self
                    .request_scoped(
                        &token,
                        &["v1", "cloud", "workspaces", id, "rename"],
                        Some(json!({"title":title})),
                        organization.as_deref(),
                        &[],
                    )
                    .await?;
                json!({"accountId":account,"workspace":workspace})
            }
            UNARCHIVE | ARCHIVE | DELETE => {
                let id = params["workspaceId"]
                    .as_str()
                    .ok_or_else(|| anyhow::anyhow!("Select a workspace."))?;
                let command = params["commandId"]
                    .as_str()
                    .ok_or_else(|| anyhow::anyhow!("Restore request is missing."))?;
                let action = match method {
                    DELETE => "delete",
                    ARCHIVE => "archive",
                    _ => "unarchive",
                };
                #[cfg(not(target_arch = "wasm32"))]
                let revision = cache_scope.revision();
                let value = self
                    .request_scoped(
                        &token,
                        &["v1", "cloud", "workspaces", id, action],
                        Some(json!({"workspaceId":id,"commandId":command})),
                        organization.as_deref(),
                        &[],
                    )
                    .await?;
                // The saved sidebar list must agree with the server now, so a
                // restart cannot paint an archived task back into Threads.
                #[cfg(not(target_arch = "wasm32"))]
                if !self.hosted {
                    if method == UNARCHIVE {
                        sidebar_cache::unarchived(cache_scope, revision, id);
                    } else {
                        sidebar_cache::archived(cache_scope, revision, id);
                    }
                }
                let mut value = value;
                let mut workspace: Workspace = serde_json::from_value(value.clone())?;
                if organization.is_none() {
                    self.local_cleanup(&account, &mut workspace, false);
                }
                value["localMirrorCleanup"] = serde_json::to_value(workspace.local_mirror_cleanup)?;
                json!({"accountId":account,"workspace":value})
            }
            _ => anyhow::bail!("Unknown cloud operation."),
        };
        ensure!(
            auth.user_id().as_deref() == Some(&account)
                && auth.state().org_id() == organization.as_deref(),
            "Your account changed. Reopen this view."
        );
        if let Some(result) = result.as_object_mut() {
            result.insert("organizationId".into(), json!(organization));
            result.insert("apiOrigin".into(), json!(self.origin.as_str()));
        }
        if let Some(revision) = catalog_revision {
            ensure!(
                cache_scope.revision() == revision,
                "Cloud access changed. Refresh the catalog."
            );
            #[cfg(not(target_arch = "wasm32"))]
            if !self.hosted {
                sidebar_cache::store(cache_scope, revision, method, &result);
            }
        }
        Ok(result)
    }
}
/// Intern copies as servers send them (`zapper`, written by runtimes of
/// every version), under the current name this engine's clients read.
fn current_snapshots(mut snapshots: Value) -> Value {
    for snapshot in snapshots.as_array_mut().into_iter().flatten() {
        if let Some(fields) = snapshot.as_object_mut()
            && !fields.contains_key("intern")
            && let Some(intern) = fields.remove(zuse_protocol::interns::legacy::LAUNCH_FIELD)
        {
            fields.insert("intern".into(), intern);
        }
    }
    snapshots
}
/// Intern computers as servers list them (`zapperId`, a launch with
/// `zapperId`), under the current names this engine's clients read.
fn current_computers(mut computers: Value) -> Value {
    use zuse_protocol::interns::legacy;
    for computer in computers.as_array_mut().into_iter().flatten() {
        if let Some(launch) = computer.get_mut("launch") {
            *launch = legacy::from_legacy_params(launch.take());
        }
        *computer = legacy::from_legacy_params(computer.take());
    }
    computers
}
/// Discord settings of one cloud Intern: which bot it answers as, and which
/// Discord user the caller is.
pub(crate) async fn discord_intern(auth: &Auth, method: &str, params: &Value) -> Result<Value> {
    use anyhow::Context as _;
    let workspace = params["cloudWorkspaceId"]
        .as_str()
        .context("Discord bots need a cloud Intern.")?;
    let intern = params["internId"]
        .as_str()
        .or_else(|| params[zuse_protocol::interns::legacy::ID_FIELD].as_str())
        .context("Choose an Intern.")?;
    // Pre-rename route and field: the deployed server only knows these.
    let path = ["v1", "cloud", "discord", "zappers"];
    let data = if method == zuse_protocol::methods::DISCORD_INTERN {
        let query = [
            ("workspaceId".to_owned(), workspace.to_owned()),
            (
                zuse_protocol::interns::legacy::ID_FIELD.to_owned(),
                intern.to_owned(),
            ),
        ];
        link_request(auth, reqwest::Method::GET, &path, None, &query).await?
    } else {
        let mut body = json!({
            "workspaceId": workspace,
            "zapperId": intern,
            "action": params["action"],
        });
        for key in ["token", "install", "pendingId", "accept", "guildId", "on"] {
            if !params[key].is_null() {
                body[key] = params[key].clone();
            }
        }
        link_request(auth, reqwest::Method::POST, &path, Some(body), &[]).await?
    };
    Ok(json!({ "data": data }))
}
/// Slack link calls follow the profile's active workspace and member link.
pub(crate) async fn link_request(
    auth: &Auth,
    verb: reqwest::Method,
    path: &[&str],
    body: Option<Value>,
    query: &[(String, String)],
) -> Result<Value> {
    let api = CloudApi::shared()?;
    ensure!(api.signed_in(auth), "Sign in to Zuse Cloud first.");
    let account = auth.user_id();
    let organization = auth.state().org_id().map(str::to_owned);
    let token = auth.access_token().await.map_err(session_error)?;
    ensure!(
        auth.user_id() == account && auth.state().org_id() == organization.as_deref(),
        "Your workspace changed. Try again."
    );
    api.request_scoped_verb(&token, path, body, organization.as_deref(), query, verb)
        .await
}
/// Shown when there is no open pull request to claim for a pushed branch.
pub(crate) const NO_PULL_REQUEST: &str = "This branch has no open pull request.";

fn pull_request_link_error(code: Option<&str>, status: u16) -> &'static str {
    match code {
        Some("pull_request_not_found") => NO_PULL_REQUEST,
        Some("pull_request_not_owned") => "This chat isn't linked to that pull request.",
        Some("invalid_pull_request_link") => "That isn't a pull request this chat can link.",
        Some(
            "github_repository_access_denied"
            | "github_repository_not_selected"
            | "github_installation_changed",
        ) => {
            "Zuse's GitHub app can't see that repository. Add it to the app's installation, then try again."
        }
        Some(
            "github_reconnect_required"
            | "github_user_reconnect_required"
            | "github_user_connection_required",
        ) => "Reconnect GitHub in Settings → Cloud to link pull requests.",
        Some("github_native_disabled" | "pull_request_links_unavailable") => {
            "Linking pull requests isn't available on this cloud service yet."
        }
        _ if status == 404 => "Linking pull requests isn't available on this cloud service yet.",
        _ => "Pull request links are unavailable right now. Try again.",
    }
}

impl CloudApi {
    fn scoped_history_reader(
        &self,
        account: &str,
        organization: Option<&str>,
    ) -> Result<zuse_cloud_projection::reader::Reader> {
        let history = self.history.clone().with_scope(
            &organization
                .map(|org| format!("organization:{org}"))
                .unwrap_or_else(|| "personal".into()),
        )?;
        #[cfg(not(target_arch = "wasm32"))]
        let history = if self.hosted {
            history
        } else {
            native_history_cache_root()
                .and_then(|root| history.with_page_cache(&root, account).ok())
                .unwrap_or(history)
        };
        Ok(history)
    }

    async fn fetch_workspace_for_read(
        &self,
        token: &str,
        id: &str,
        scope: CacheScope<'_>,
    ) -> Result<Value> {
        self.request_scoped(
            token,
            &["v1", "cloud", "workspaces", id],
            None,
            scope.organization,
            &[],
        )
        .await
        .map_err(|error| {
            if let Some(failure) = error.downcast_ref::<CloudHttpFailure>() {
                let missing = failure.0 == reqwest::StatusCode::NOT_FOUND;
                #[cfg(not(target_arch = "wasm32"))]
                if missing || withdraws_access(failure) {
                    invalidate_native_history(scope, Some(&[id]));
                }
                if missing {
                    return zuse_rpc::RpcError::Capability("workspace_not_found".into()).into();
                }
            }
            error
        })
    }
}

fn task_history_query(before: Option<i64>, include_projection: bool) -> Vec<(String, String)> {
    let mut query = before
        .map(|n| vec![("beforeSequence".into(), (n + 1).to_string())])
        .unwrap_or_default();
    if include_projection {
        query.push(("cacheProjection".into(), "true".into()));
        if before.is_none() {
            query.push(("projectionOnly".into(), "true".into()));
        }
    }
    query
}

/// The conversations registered on the server, which its computer may not
/// list yet, go with every shape of a saved conversation's reply.
fn carry_registered(reply: &mut Value, saved: &Value) {
    if let Some(value) = saved.get("registeredConversations") {
        reply["registeredConversations"] = value.clone();
    }
}
/// `command_metadata` is the computer's row as the server sent it. It goes on
/// whole: the app replaces the row it has with this one.
fn history_base_reply(account: &str, command_metadata: &Value) -> Value {
    let mut reply = json!({
        "accountId": account,
        "workspace": command_metadata,
        "commandDeliveryMode": command_metadata["commandDeliveryMode"],
        "commandAdmissionVersion": command_metadata["commandAdmissionVersion"],
        "messageAttachmentLimit": command_metadata["messageAttachmentLimit"],
        "taskCommandCanEdit": command_metadata["taskCommandCanEdit"],
    });
    if let Some(models) = command_metadata.get("managedInferenceModelIds") {
        reply["managedInferenceModelIds"] = models.clone();
    }
    reply
}

fn decode_runtime_head(
    history: &zuse_cloud_projection::reader::Reader,
    token: &str,
    before: Option<i64>,
    saved: &Value,
) -> Result<Head> {
    #[cfg(not(target_arch = "wasm32"))]
    if before.is_none() && saved["head"].is_null() && saved["cacheProjection"].is_object() {
        return history.cache_and_open_head(token, &saved["cacheProjection"]);
    }
    #[cfg(not(target_arch = "wasm32"))]
    if saved["cacheProjection"].is_object() {
        let _ = history.cache_projection(token, &saved["cacheProjection"]);
    }
    Ok(serde_json::from_value(saved["head"].clone())?)
}

/// Pull request ownership requests, scoped like the account feed so its
/// `pull-request` hints and these reads concern the same account.
pub(crate) async fn pull_request_link_request(
    auth: &Auth,
    verb: reqwest::Method,
    path: &[&str],
    body: Option<Value>,
) -> Result<Value> {
    let api = CloudApi::shared()?;
    ensure!(
        api.signed_in(auth),
        "Sign in to Zuse Cloud to link pull requests."
    );
    let token = auth.access_token().await.map_err(|_| {
        anyhow::anyhow!("Could not refresh your Cloud session. Check your connection or reconnect in Settings → General.")
    })?;
    let organization = auth.state().org_id().map(str::to_owned);
    api.request_scoped_verb(&token, path, body, organization.as_deref(), &[], verb)
        .await
}

/// The shared account event socket: invalidation frames, and whether it is
/// connected (readers poll only while it is not).
pub(crate) struct AccountFeed {
    _feed: Arc<events::Feed>,
    pub(crate) frames: tokio::sync::broadcast::Receiver<Value>,
    pub(crate) live: tokio::sync::watch::Receiver<bool>,
}
pub(crate) fn account_feed(auth: &Auth) -> Result<AccountFeed> {
    let api = CloudApi::shared()?;
    let (feed, frames) = api.account_events.subscribe(api.clone(), auth.clone())?;
    Ok(AccountFeed {
        live: feed.live(),
        frames,
        _feed: feed,
    })
}

pub async fn handle(auth: &Auth, method: &str, params: Value) -> Result<Value> {
    let api = CloudApi::shared()?;
    if matches!(
        method,
        zuse_protocol::methods::CLOUD_TASK_COMMAND | zuse_protocol::methods::CLOUD_TASK_ASSET
    ) {
        let auth = auth.clone();
        let method = method.to_owned();
        return tokio::spawn(async move{api.handle(&auth,&method,params).await}).await.map_err(|_|anyhow::anyhow!("The cloud operation was interrupted. Check its original identity before retrying."))?;
    }
    #[cfg(unix)]
    if auth.workos_enabled() || api.loopback {
        api.syncs.ensure_reconciliation(auth.clone());
    }
    api.handle(auth, method, params).await
}

/// The `x-zuse-workspace` value for a request in `organization`, or in the
/// account's legacy personal space when there is none.
pub(crate) fn workspace_header(organization: Option<&str>) -> String {
    organization
        .map(|org| zuse_protocol::workspace_account::WorkspaceId::Organization(org.to_owned()))
        .unwrap_or(zuse_protocol::workspace_account::WorkspaceId::LegacyPersonal)
        .header_value()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Servers list Interns under pre-rename names; this engine's clients
    /// read the current ones.
    #[test]
    fn intern_listings_reach_clients_under_current_names() {
        let snapshots = current_snapshots(json!([
            {"zapper": {"id": "seo"}, "files": []},
            {"intern": {"id": "new"}, "files": []},
        ]));
        assert_eq!(snapshots[0]["intern"]["id"], "seo");
        assert!(snapshots[0].get("zapper").is_none());
        assert_eq!(snapshots[1]["intern"]["id"], "new");
        let computers = current_computers(json!([
            {"zapperId": "seo", "workspace": {}, "launch": {"zapperId": "seo"}, "owned": true},
            {"internId": "new", "workspace": {}, "launch": null},
        ]));
        assert_eq!(computers[0]["internId"], "seo");
        assert_eq!(computers[0]["launch"]["internId"], "seo");
        assert!(computers[0].get("zapperId").is_none());
        assert_eq!(computers[1]["internId"], "new");
    }

    #[test]
    fn every_request_names_its_workspace() {
        assert_eq!(workspace_header(None), "personal");
        assert_eq!(
            workspace_header(Some("org_01ABC")),
            "organization:org_01ABC"
        );
    }

    #[test]
    fn credentials_require_a_valid_secure_cloud_origin() {
        for origin in [
            "http://api-rust.zuse.sh",
            "https://user:secret@api-rust.zuse.sh",
            "https://api-rust.zuse.sh/v1",
            "https://api-rust.zuse.sh/?token=secret",
        ] {
            assert!(CloudApi::new(origin).is_err());
        }
        assert!(CloudApi::new("https://api-rust.zuse.sh").is_ok());
        assert!(CloudApi::new("http://127.0.0.1:27655").is_ok());
    }
    #[tokio::test]
    async fn task_catalog_failures_preserve_cloud_context() {
        let dir = tempfile::tempdir().unwrap();
        let account = crate::account::Account::fixture_signed_in(
            dir.path(),
            crate::account::API_URL.into(),
            "general-account",
        );
        let identity = Auth::new(crate::auth::AuthConfig::new(
            "http://127.0.0.1:1",
            dir.path(),
        ))
        .with_account(Some(account));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut api = CloudApi::new(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
        api.http = reqwest::Client::builder()
            .timeout(Duration::from_millis(200))
            .build()
            .unwrap();
        let context = json!({
            "ownerId":"general-account","projects":[{"projectId":"project"}],
            "agentCatalog":{"providers":[{"id":"codex","models":[{"id":"account-model"}]}]},
            "providerAgentCatalogs":{"boxd":{"providers":[]}},
            "agentConnections":[{"connectionId":"connection"}],
            "computerCapabilities":{"fixture":true}
        });
        let response = context.clone();
        let app = axum::Router::new().fallback(move |request: axum::extract::Request| {
            let response = response.clone();
            async move {
                use axum::response::IntoResponse;
                match request.uri().path() {
                    "/v1/cloud/context" => axum::Json(response).into_response(),
                    "/v1/cloud/workspaces/missing/model-catalog" => {
                        (axum::http::StatusCode::NOT_FOUND, "Not Found").into_response()
                    }
                    "/v1/cloud/workspaces/unavailable/model-catalog" => {
                        axum::http::StatusCode::SERVICE_UNAVAILABLE.into_response()
                    }
                    "/v1/cloud/workspaces/timeout/model-catalog" => {
                        tokio::time::sleep(Duration::from_secs(2)).await;
                        axum::Json(json!({})).into_response()
                    }
                    _ => panic!("unexpected request"),
                }
            }
        });
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        for workspace in ["missing", "unavailable", "timeout"] {
            let value = api
                .handle(
                    &identity,
                    zuse_protocol::methods::CLOUD_CONTEXT,
                    json!({"expectedAccountId":"general-account","workspaceId":workspace}),
                )
                .await
                .unwrap();
            assert_eq!(value["taskWorkspaceId"], workspace);
            assert_eq!(value["taskLegacyCatalog"], true);
            assert_eq!(value["taskAgentCatalog"], context["agentCatalog"]);
            assert_eq!(value["accountId"], "general-account");
            for field in [
                "projects",
                "agentConnections",
                "providerAgentCatalogs",
                "computerCapabilities",
            ] {
                assert_eq!(value[field], context[field], "{workspace}: {field}");
            }
        }
        server.abort();
    }

    #[tokio::test]
    async fn legacy_context_keeps_picker_and_retires_after_sign_out() {
        let dir = tempfile::tempdir().unwrap();
        let account = crate::account::Account::fixture_signed_in(
            dir.path(),
            crate::account::API_URL.into(),
            "general-account",
        );
        let identity = Auth::new(crate::auth::AuthConfig::new(
            "http://127.0.0.1:1",
            dir.path(),
        ))
        .with_account(Some(account.clone()));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let api = CloudApi::new(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
        let app = axum::Router::new().fallback(|request: axum::extract::Request| async move {
            use axum::response::IntoResponse;
            assert!(
                request.headers()["authorization"]
                    .to_str()
                    .unwrap()
                    .starts_with("Bearer fixture.")
            );
            match request.uri().path() {
                "/v1/cloud/context" => {
                    axum::Json(json!({"projects":[],"agentCatalog":{"providers":[{"id":"codex","models":[{"id":"legacy-model"}]}]}}))
                        .into_response()
                }
                "/v1/cloud/workspaces/legacy/model-catalog" => (
                    axum::http::StatusCode::NOT_FOUND,
                    axum::Json(json!({"error":"cloud_task_command_not_found"})),
                )
                    .into_response(),
                _ => panic!("unexpected request"),
            }
        });
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let value = api
            .handle(
                &identity,
                zuse_protocol::methods::CLOUD_CONTEXT,
                json!({"expectedAccountId":"general-account","workspaceId":"legacy"}),
            )
            .await
            .unwrap();
        assert_eq!(value["taskAgentCatalog"], value["agentCatalog"]);
        assert_eq!(
            value["taskAgentCatalog"]["providers"][0]["models"][0]["id"],
            "legacy-model"
        );
        assert_eq!(value["taskWorkspaceId"], "legacy");
        assert_eq!(value["accountId"], "general-account");
        assert!(value["organizationId"].is_null());
        server.abort();
        let mut status = identity.status_stream();
        use futures::StreamExt;
        assert_eq!(
            status.next().await.unwrap()["user"]["id"],
            "general-account"
        );
        let mut changes = identity.watch_state();
        account.sign_out().unwrap();
        let signed_out = status.next().await.unwrap();
        assert!(signed_out["user"].is_null());
        assert!(signed_out["orgId"].is_null());
        changes.changed().await.unwrap();
        assert!(identity.user_id().is_none());
        assert!(identity.access_token().await.is_err());
        let catalog = api.handle(&identity, LIST, json!({})).await.unwrap();
        assert!(catalog["accountId"].is_null());
        assert!(
            api.handle(
                &identity,
                zuse_protocol::methods::CLOUD_BILLING_SUMMARY,
                json!({})
            )
            .await
            .unwrap_err()
            .to_string()
            .contains("Sign in")
        );
    }
    #[tokio::test]
    async fn account_switch_fences_old_repository_actions() {
        let dir = tempfile::tempdir().unwrap();
        let account = crate::account::Account::fixture_signed_in(
            dir.path(),
            crate::account::API_URL.into(),
            "first",
        );
        let identity = Auth::new(crate::auth::AuthConfig::new(
            "http://127.0.0.1:1",
            dir.path(),
        ))
        .with_account(Some(account.clone()));
        let mut changes = identity.watch_state();
        account.fixture_install("second");
        changes.changed().await.unwrap();
        assert_eq!(identity.user_id().as_deref(), Some("second"));
        let api = CloudApi::new("http://127.0.0.1:1").unwrap();
        let error = api
            .handle(
                &identity,
                zuse_protocol::methods::CLOUD_PROJECT_REMOVE,
                json!({"expectedAccountId":"first","projectId":"project"}),
            )
            .await
            .unwrap_err();
        assert!(error.to_string().contains("account changed"));
        let error = api
            .handle(
                &identity,
                zuse_protocol::methods::CLOUD_BILLING_CAP,
                json!({"expectedAccountId":"first","overageCapMicros":0,"idempotencyKey":"old"}),
            )
            .await
            .unwrap_err();
        assert!(error.to_string().contains("account changed"));
    }
    #[tokio::test]
    async fn local_profiles_never_send_synthetic_identity_to_production() {
        let dir = tempfile::tempdir().unwrap();
        let auth = Auth::new(crate::auth::AuthConfig::new(
            "http://127.0.0.1:1",
            dir.path(),
        ));
        let api = CloudApi::new("https://api-rust.zuse.sh").unwrap();
        assert_eq!(
            api.handle(&auth, LIST, json!({})).await.unwrap()["workspaces"],
            json!([])
        );
        assert!(
            api.handle(&auth, READ, json!({"workspaceId":"other-account"}))
                .await
                .is_err()
        );
        assert!(
            api.handle(
                &auth,
                UNARCHIVE,
                json!({"workspaceId":"other-account","commandId":"command"})
            )
            .await
            .is_err()
        );
    }
}

/// Reconcile reference mirrors at boot/login even when the archived screen is closed.
/// Only the metadata catalog is read: this loop cannot allocate or resume compute.
pub struct MirrorReconciler(tokio::task::JoinHandle<()>);
impl MirrorReconciler {
    pub fn abort(&self) {
        self.0.abort();
    }
    pub async fn stop(&mut self) {
        self.0.abort();
        let _ = (&mut self.0).await;
    }
}
impl Drop for MirrorReconciler {
    fn drop(&mut self) {
        self.0.abort();
    }
}
pub fn start_mirror_reconciliation(auth: Auth) -> MirrorReconciler {
    // Synced checkouts are restored or resumed whether or not anyone is
    // signed in (a restart may need to finish putting one back).
    #[cfg(unix)]
    checkout_sync::supervise(auth.clone());
    MirrorReconciler(tokio::spawn(async move {
        use futures::StreamExt;
        let mut changes = auth.watch_state();
        loop {
            // A workspace switched away from reads nothing until it is back.
            if !auth.state().is_signed_in() || !auth.in_foreground() {
                if changes.changed().await.is_err() {
                    break;
                }
                continue;
            }
            let Ok(api) = CloudApi::shared() else { break };
            let account = auth.user_id();
            let organization = auth.state().org_id().map(str::to_owned);
            #[cfg(unix)]
            let _ = sync::reconcile(api.clone(), auth.clone()).await;
            let _ = api.handle(&auth, LIST, json!({})).await;
            let stream = events::handle(
                &auth,
                json!({"expectedAccountId":account,"expectedOrganizationId":organization}),
            )
            .await;
            let Ok(zuse_rpc::RpcReply::Stream(mut stream)) = stream else {
                if changes.changed().await.is_err() {
                    break;
                }
                continue;
            };
            let mut legacy = false;
            let mut recovery = tokio::time::interval(Duration::from_secs(30));
            recovery.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                let refresh = tokio::select! {
                    // A token refresh also reports a change; only a different
                    // account, workspace or foreground restarts the read.
                    result=changes.changed()=>{
                        if result.is_err(){return;}
                        if auth.user_id()==account && auth.state().org_id()==organization.as_deref() && auth.in_foreground(){continue;}
                        break;
                    },
                    _=recovery.tick(),if legacy=>true,
                    value=stream.next()=>{
                        let Some(value)=value else{break};
                        if value["accountId"].as_str()!=account.as_deref() || value["organizationId"].as_str()!=organization.as_deref(){continue;}
                        match value["data"]["type"].as_str(){
                            Some("disabled")=>{legacy=true;true},
                            Some("connected")=>{legacy=false;true},
                            Some("reset"|"revalidate")=>true,
                            Some("events")=>value["data"]["events"].as_array().is_some_and(|events|events.iter().any(|e|e["kind"]=="workspace")) || value["data"]["revokedWorkspaceIds"].as_array().is_some_and(|ids|!ids.is_empty()),
                            _=>false,
                        }
                    }
                };
                if refresh
                    && auth.user_id() == account
                    && auth.state().org_id() == organization.as_deref()
                {
                    #[cfg(unix)]
                    let _ = sync::reconcile(api.clone(), auth.clone()).await;
                    let _ = api.handle(&auth, LIST, json!({})).await;
                }
            }
        }
    }))
}

#[cfg(test)]
mod definitive_create_rejection_tests {
    use super::*;
    #[test]
    fn explicit_rejection_is_distinct_from_uncertain_transport_or_generic_conflict() {
        assert_eq!(
            definitive_create_rejection(CREATE_LIMIT_REJECTED),
            Some("staging_candidate_computer_limit")
        );
        assert_eq!(
            definitive_create_rejection(CREATE_REPOSITORY_REJECTED),
            Some("github_repository_access_denied")
        );
        assert_eq!(
            definitive_create_rejection(CREATE_GITHUB_REJECTED),
            Some("github_runtime_credentials_required")
        );
        for uncertain in [
            "The workspace is busy. Wait for its current operation to finish.",
            "Cloud service is unavailable. Try again.",
            "connection closed",
            "transport: timed out",
        ] {
            assert!(definitive_create_rejection(uncertain).is_none());
        }
    }
}

#[cfg(test)]
mod context_failure_tests {
    use super::*;
    #[test]
    fn only_lost_access_forgets_a_chats_saved_history() {
        let refusal = |code: Option<&str>| {
            CloudHttpFailure(reqwest::StatusCode::FORBIDDEN, code.map(str::to_owned))
        };
        assert!(!withdraws_access(&refusal(None)));
        assert!(withdraws_access(&refusal(Some("workspace_access_denied"))));
        for code in [
            "workspace_plan_required",
            "cloud_usage_hold",
            "cloud_entitlement_required",
            "agent_connection_owner_mismatch",
            "github_account_changed",
            "cloud_some_new_refusal",
        ] {
            assert!(!withdraws_access(&refusal(Some(code))), "{code}");
        }
        let conflict = CloudHttpFailure(reqwest::StatusCode::CONFLICT, None);
        assert!(!withdraws_access(&conflict));
    }
    #[test]
    fn workspace_plan_refusal_has_an_upgrade_message() {
        assert_eq!(
            forbidden_message("workspace_plan_required"),
            Some("This workspace needs a paid plan. Open Settings → Billing to upgrade.")
        );
    }
    #[test]
    fn lifecycle_refusals_name_their_real_reason() {
        for code in [
            "cloud_computer_setup_incomplete",
            "cloud_archive_without_computer",
            "cloud_archive_state_changed",
            "cloud_lifecycle_provider_unsupported",
            "cloud_workspace_deleted",
        ] {
            let shown =
                CloudHttpFailure(reqwest::StatusCode::CONFLICT, Some(code.into())).to_string();
            assert!(!shown.contains(code), "{code}: {shown}");
            assert!(!shown.contains("update"), "{code}: {shown}");
        }
        let update = CloudHttpFailure(
            reqwest::StatusCode::CONFLICT,
            Some("cloud_lifecycle_runtime_update_required".into()),
        );
        assert!(update.to_string().contains("needs an update"));
    }
}

#[cfg(test)]
mod history_1rtt_tests {
    use super::*;
    use zuse_protocol::methods;

    #[test]
    fn opens_in_1rtt_deduplicates_projection_and_revalidates_known_cursor() {
        const CHILD: &str = "ZUSE_TEST_HISTORY_1RTT_CHILD";
        if std::env::var_os(CHILD).is_none() {
            let root = tempfile::tempdir().unwrap();
            let keys = tempfile::tempdir().unwrap();
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .env("ZUSE_SECURE_CACHE_DIR", keys.path())
                .env("ZUSE_CLOUD_HISTORY_CACHE_ROOT", root.path())
                .env(CHILD, "1")
                .args([
                    "--exact",
                    "cloud::history_1rtt_tests::opens_in_1rtt_deduplicates_projection_and_revalidates_known_cursor",
                    "--nocapture",
                ])
                .output()
                .unwrap();
            let stdout = String::from_utf8_lossy(&output.stdout);
            let stderr = String::from_utf8_lossy(&output.stderr);
            println!("{stdout}");
            assert!(
                output.status.success(),
                "stdout:\n{stdout}\nstderr:\n{stderr}"
            );
            return;
        }
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(run_matrix());
    }

    async fn run_matrix() {
        use axum::{
            Router,
            extract::{OriginalUri, State},
            response::IntoResponse,
        };
        use base64::Engine as _;
        use std::sync::{
            Mutex,
            atomic::{AtomicBool, Ordering},
        };
        use zuse_cloud_projection::{TranscriptKey, reader::Reader};

        #[derive(Clone)]
        struct Server {
            requests: Arc<Mutex<Vec<(String, String)>>>,
            wire_bytes: Arc<Mutex<usize>>,
            omit_workspace: Arc<AtomicBool>,
            omit_head_when_projection_only: Arc<AtomicBool>,
            saved_config: Arc<Mutex<Option<Value>>>,
            workspace: Value,
            head_value: Value,
            projection: Value,
        }

        async fn handler(
            State(server): State<Server>,
            OriginalUri(uri): OriginalUri,
        ) -> impl IntoResponse {
            let path = uri.path().to_owned();
            let query = uri.query().unwrap_or("").to_owned();
            server
                .requests
                .lock()
                .unwrap()
                .push((path.clone(), query.clone()));
            let body = if path == "/v1/cloud/workspaces/ws-1" {
                json!({"workspace": server.workspace})
            } else if path == "/v1/cloud/workspaces/ws-1/sessions/sess-1/task-history" {
                let params: std::collections::HashMap<String, String> =
                    reqwest::Url::parse(&format!("http://localhost/?{query}"))
                        .unwrap()
                        .query_pairs()
                        .into_owned()
                        .collect();
                let include_ws = params.get("includeWorkspace").is_some_and(|v| v == "true")
                    && !server.omit_workspace.load(Ordering::SeqCst);
                let known_match = params
                    .get("knownGeneration")
                    .and_then(|v| v.parse::<i64>().ok())
                    == server.head_value["runtimeGeneration"].as_i64()
                    && params.get("knownEpoch").map(String::as_str)
                        == server.head_value["cursor"]["epoch"].as_str()
                    && params
                        .get("knownVersion")
                        .and_then(|v| v.parse::<i64>().ok())
                        == server.head_value["cursor"]["version"].as_i64();
                let mut payload = if known_match {
                    json!({
                        "source": "not-modified",
                        "sessionId": "sess-1",
                        "runtimeGeneration": server.head_value["runtimeGeneration"],
                        "cursor": server.head_value["cursor"],
                        "beforeSequence": 2,
                        "savedConfig": *server.saved_config.lock().unwrap(),
                        "commandDeliveryMode": "server-admitted-v2",
                        "commandAdmissionVersion": 2,
                        "messageAttachmentLimit": 10,
                        "taskCommandCanEdit": true,
                        "registeredConversations": [],
                        "queuePaused": false,
                    })
                } else {
                    let projection_only = params.get("projectionOnly").is_some_and(|v| v == "true")
                        && server.omit_head_when_projection_only.load(Ordering::SeqCst);
                    if projection_only {
                        json!({
                            "source": "runtime",
                            "beforeSequence": 2,
                            "olderMessageSequence": null,
                            "cacheProjection": server.projection,
                            "commandDeliveryMode": "server-admitted-v2",
                            "commandAdmissionVersion": 2,
                            "messageAttachmentLimit": 10,
                            "taskCommandCanEdit": true,
                            "registeredConversations": [],
                            "queuePaused": false,
                        })
                    } else {
                        json!({
                            "source": "runtime",
                            "head": server.head_value,
                            "beforeSequence": 2,
                            "olderMessageSequence": null,
                            "cacheProjection": server.projection,
                            "commandDeliveryMode": "server-admitted-v2",
                            "commandAdmissionVersion": 2,
                            "messageAttachmentLimit": 10,
                            "taskCommandCanEdit": true,
                            "registeredConversations": [],
                            "queuePaused": false,
                        })
                    }
                };
                if include_ws {
                    payload["workspace"] = server.workspace.clone();
                }
                payload
            } else {
                return (
                    axum::http::StatusCode::NOT_FOUND,
                    axum::Json(json!({"error":"not_found"})),
                );
            };
            let serialized = serde_json::to_vec(&body).unwrap();
            *server.wire_bytes.lock().unwrap() = serialized.len();
            (axum::http::StatusCode::OK, axum::Json(body))
        }

        let encoded = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode([7u8; 32]);
        let key = TranscriptKey::parse(&encoded).unwrap();
        let workspace = json!({
            "workspaceId": "ws-1",
            "chatId": "sess-1",
            "initialSessionId": "sess-1",
            "branch": "feature/nbr",
            "state": "paused",
            "desiredState": "paused",
            "statusCode": "paused",
            "revision": 1,
            "rpcProtocol": zuse_protocol::cloud_gateway::RUST_RPC,
            "commandDeliveryMode": "server-admitted-v2",
            "commandAdmissionVersion": 2,
            "messageAttachmentLimit": 10,
            "taskCommandCanEdit": true,
            "runtimeRepairCanEdit": true,
            "runtimeRepairAvailable": true
        });
        let long_text = "Detailed transcript summary ".repeat(40);
        let transcript = zuse_model::TranscriptUpdate {
            frame: zuse_model::TranscriptFrame::Reset {
                reset: vec![zuse_model::SessionMessageEntry {
                    id: "msg-1".into(),
                    role: zuse_model::MessageRole::Assistant,
                    parts: vec![zuse_model::MessagePart::Text {
                        id: "p-1".into(),
                        text: long_text,
                    }],
                    created_at: 1,
                    device_id: "runtime".into(),
                    status: None,
                    continuation_of: None,
                    duration_ms: None,
                }]
                .into(),
            },
            context_usage: None,
            thread_goal: None,
            replay_baseline: None,
            rejected_sends: Vec::new(),
        };
        let head_value = json!({
            "schemaVersion": 1,
            "payloadFormat": zuse_cloud_projection::FORMAT,
            "workspaceId": "ws-1",
            "sessionId": "sess-1",
            "runtimeGeneration": 3,
            "cursor": {"epoch": "ep-1", "version": 5},
            "chat": {
                "id": "sess-1",
                "deviceId": "runtime",
                "title": "NBR chat",
                "archived": false,
                "cwd": "/repo",
                "branch": "feature/nbr",
                "checkoutId": null,
                "config": zuse_protocol::ChatConfig {
                    harness: zuse_protocol::HarnessId::Codex,
                    model: Some("gpt-initial".into()),
                    reasoning: Some(zuse_protocol::ReasoningLevel::Medium),
                    model_options: Default::default(),
                    sandbox: zuse_protocol::SandboxLevel::WorkspaceWrite,
                    plan: false,
                },
                "lastMessagePreview": null,
                "lastMessageAt": null,
                "createdAt": "2026-10-23T00:00:00Z"
            },
            "conversations": [],
            "transcript": transcript,
            "queue": [],
            "queuePaused": false,
            "olderMessageSequence": null
        });
        let head: Head = serde_json::from_value(head_value.clone()).unwrap();
        let upload = key
            .seal("ws-1", "sess-1", &head.cursor, None, &head)
            .unwrap();
        let projection = json!({
            "workspaceId": "ws-1",
            "sessionId": "sess-1",
            "cursor": head.cursor,
            "beforeSequence": null,
            "ciphertext": upload.ciphertext,
            "transcriptKey": encoded
        });

        let server = Server {
            requests: Arc::default(),
            wire_bytes: Arc::default(),
            omit_workspace: Arc::new(AtomicBool::new(false)),
            omit_head_when_projection_only: Arc::new(AtomicBool::new(false)),
            saved_config: Arc::new(Mutex::new(None)),
            workspace,
            head_value,
            projection,
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let app = Router::new().fallback(handler).with_state(server.clone());
        let task = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });

        let api = CloudApi::new(&origin).unwrap();
        let directory = tempfile::tempdir().unwrap();
        let account = crate::account::Account::fixture_signed_in(
            directory.path(),
            crate::account::API_URL.into(),
            "acct-1",
        );
        let auth = Auth::new(crate::auth::AuthConfig::new(&origin, directory.path()))
            .with_account(Some(account));

        // Baseline: duplicate head + projection (omit_head_when_projection_only = false).
        let baseline = api
            .handle(
                &auth,
                methods::CLOUD_HISTORY,
                json!({"workspaceId":"ws-1","sessionId":"sess-1","incremental":true}),
            )
            .await
            .unwrap();
        assert_eq!(baseline["source"], "postgres");
        let baseline_reqs = server.requests.lock().unwrap().len();
        assert_eq!(baseline_reqs, 1, "expected 1 HTTP RTT on initial open");
        let duplicate_bytes = *server.wire_bytes.lock().unwrap();

        // Clear PageCache so the next read tests `projectionOnly=true` fresh decoding.
        let root =
            std::path::PathBuf::from(std::env::var_os("ZUSE_CLOUD_HISTORY_CACHE_ROOT").unwrap());
        Reader::clear_native_cache(&root).unwrap();
        server.requests.lock().unwrap().clear();
        server
            .omit_head_when_projection_only
            .store(true, Ordering::SeqCst);

        let dedup = api
            .handle(
                &auth,
                methods::CLOUD_HISTORY,
                json!({"workspaceId":"ws-1","sessionId":"sess-1","incremental":true}),
            )
            .await
            .unwrap();
        assert_eq!(dedup["source"], "postgres");
        assert_eq!(dedup["head"]["cursor"], head_value_cursor(&head));
        assert_eq!(server.requests.lock().unwrap().len(), 1);
        let dedup_bytes = *server.wire_bytes.lock().unwrap();
        assert!(
            dedup_bytes < duplicate_bytes,
            "dedup_bytes={dedup_bytes} duplicate_bytes={duplicate_bytes}"
        );

        // Next read (engine-cached knownCursor without viewport knownCursor) gets 304/not-modified
        // and applies `savedConfig` onto the reauthorized local head.
        *server.saved_config.lock().unwrap() = Some(json!({
            "harness": "codex",
            "model": "gpt-updated",
            "reasoning": "high",
            "sandbox": "workspace-write"
        }));
        server.requests.lock().unwrap().clear();
        let reauthorized = api
            .handle(
                &auth,
                methods::CLOUD_HISTORY,
                json!({"workspaceId":"ws-1","sessionId":"sess-1","incremental":true}),
            )
            .await
            .unwrap();
        assert!(reauthorized["notModified"].is_null());
        assert_eq!(
            reauthorized["head"]["chat"]["config"]["model"],
            "gpt-updated"
        );
        assert_eq!(server.requests.lock().unwrap().len(), 1);
        let engine_not_modified_bytes = *server.wire_bytes.lock().unwrap();
        assert!(engine_not_modified_bytes < dedup_bytes);

        // A full-history read needs every page, so the engine's cached cursor
        // must not turn it into a head-only `not-modified` reply.
        server.requests.lock().unwrap().clear();
        let full = api
            .handle(
                &auth,
                methods::CLOUD_HISTORY,
                json!({"workspaceId":"ws-1","sessionId":"sess-1"}),
            )
            .await
            .unwrap();
        assert!(full["notModified"].is_null());
        assert!(
            server
                .requests
                .lock()
                .unwrap()
                .iter()
                .all(|(_, query)| !query.contains("knownGeneration")),
            "full-history reads must not send the engine's cached validator"
        );

        // Next read with explicit viewport `knownCursor` returns `notModified: true`.
        server.requests.lock().unwrap().clear();
        let viewport_not_modified = api
            .handle(
                &auth,
                methods::CLOUD_HISTORY,
                json!({
                    "workspaceId": "ws-1",
                    "sessionId": "sess-1",
                    "incremental": true,
                    "knownCursor": {"runtimeGeneration": 3, "epoch": "ep-1", "version": 5}
                }),
            )
            .await
            .unwrap();
        assert_eq!(viewport_not_modified["notModified"], true);
        assert_eq!(viewport_not_modified["savedConfig"]["model"], "gpt-updated");
        assert_eq!(server.requests.lock().unwrap().len(), 1);
        let not_modified_wire_bytes = *server.wire_bytes.lock().unwrap();

        // If native cache was cleared and viewport did NOT pass knownCursor, no stale loop occurs:
        // even if server didn't match (not-modified won't trigger because engine has no cached cursor).
        // Simulate race where cache disappears after query: clear before reply isn't needed if we
        // test fallback on older server omitting `workspace` in task-history.
        server.omit_workspace.store(true, Ordering::SeqCst);
        server.requests.lock().unwrap().clear();
        let fallback = api
            .handle(
                &auth,
                methods::CLOUD_HISTORY,
                json!({"workspaceId":"ws-1","sessionId":"sess-1","incremental":true}),
            )
            .await
            .unwrap();
        assert_eq!(fallback["head"]["cursor"], head_value_cursor(&head));
        assert_eq!(
            server.requests.lock().unwrap().len(),
            2,
            "legacy server without workspace should fall back to workspace GET"
        );

        // Each reply's row says all the server said, also what may be done
        // with the computer: the app keeps the last row it was given.
        for reply in [
            &baseline,
            &dedup,
            &reauthorized,
            &full,
            &viewport_not_modified,
            &fallback,
        ] {
            assert_eq!(reply["workspace"], server.workspace);
        }

        println!(
            "MEASURED_PR4 duplicate_bytes={duplicate_bytes} dedup_bytes={dedup_bytes} not_modified_bytes={not_modified_wire_bytes} rtt_open=1"
        );
        task.abort();
    }

    fn head_value_cursor(head: &Head) -> Value {
        json!(head.cursor)
    }
}

#[cfg(test)]
mod etag_cache_tests {
    use super::*;
    use axum::{
        Router,
        http::{HeaderMap, HeaderValue, StatusCode, header},
        response::IntoResponse,
        routing::get,
    };
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct Controller(Arc<CloudApi>, Auth);

    #[async_trait::async_trait]
    impl zuse_rpc::RpcService for Controller {
        async fn handle(
            &self,
            method: &str,
            params: Value,
        ) -> std::result::Result<zuse_rpc::RpcReply, zuse_rpc::RpcError> {
            if method == zuse_protocol::methods::CLOUD_EVENTS {
                return events::handle_with_api(&self.1, params, self.0.clone()).await;
            }
            let result = self
                .0
                .handle(&self.1, method, params)
                .await
                .map_err(rpc_error)?;
            zuse_rpc::RpcReply::value(&result)
        }
    }

    fn with_isolated_catalog(name: &str, test: impl std::future::Future<Output = ()>) {
        const CHILD: &str = "ZUSE_TEST_CATALOG_CHILD";
        if std::env::var(CHILD).as_deref() != Ok(name) {
            let keys = tempfile::tempdir().unwrap();
            let history = tempfile::tempdir().unwrap();
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .env(CHILD, name)
                .env("ZUSE_SECURE_CACHE_DIR", keys.path())
                .env("ZUSE_CLOUD_HISTORY_CACHE_ROOT", history.path())
                .args(["--exact", name, "--nocapture"])
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}\n{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            return;
        }
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(test);
    }

    #[test]
    fn catalog_lists_distinguish_scope_refusals_from_proxy_errors() {
        with_isolated_catalog(
            "cloud::etag_cache_tests::catalog_lists_distinguish_scope_refusals_from_proxy_errors",
            catalog_response_matrix(),
        );
    }

    async fn catalog_response_matrix() {
        use axum::extract::State;
        use zuse_protocol::{
            cloud::{CATALOG_SCOPE_REFUSED, CATALOG_SESSION_REFUSED},
            methods::CLOUD_PROJECTS,
        };

        const REFUSALS: &[(StatusCode, Option<&str>, Option<&str>)] = &[
            (StatusCode::FORBIDDEN, None, None),
            (
                StatusCode::FORBIDDEN,
                Some("organization_workspaces_disabled"),
                Some(CATALOG_SCOPE_REFUSED),
            ),
            (
                StatusCode::FORBIDDEN,
                Some("organization_access_denied"),
                Some(CATALOG_SCOPE_REFUSED),
            ),
            (
                StatusCode::FORBIDDEN,
                Some("github_installation_unavailable"),
                Some(CATALOG_SCOPE_REFUSED),
            ),
            (
                StatusCode::FORBIDDEN,
                Some("github_enrollment_identity_mismatch"),
                Some(CATALOG_SCOPE_REFUSED),
            ),
            (
                StatusCode::FORBIDDEN,
                Some("github_organization_membership_required"),
                Some(CATALOG_SCOPE_REFUSED),
            ),
            (
                StatusCode::UNAUTHORIZED,
                Some("invalid_workos_token"),
                Some(CATALOG_SESSION_REFUSED),
            ),
        ];

        async fn list(
            State(response): State<Arc<AtomicUsize>>,
            headers: HeaderMap,
        ) -> axum::response::Response {
            assert_eq!(headers["x-zuse-workspace"], "organization:team");
            let case = response.load(Ordering::SeqCst);
            match case.checked_sub(1).and_then(|i| REFUSALS.get(i)) {
                Some((status, Some(code), _)) => {
                    (*status, axum::Json(json!({"error":code}))).into_response()
                }
                Some((status, None, _)) => {
                    (*status, axum::response::Html("<h1>Forbidden</h1>")).into_response()
                }
                None => axum::Json(json!({"workspaces":[],"projects":[]})).into_response(),
            }
        }

        let response = Arc::new(AtomicUsize::new(0));
        let app = Router::new()
            .route("/v1/cloud/workspaces", get(list))
            .route("/v1/cloud/projects", get(list))
            .route("/v1/cloud/events/ticket", axum::routing::post(list))
            .with_state(response.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let api = CloudApi::new(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
        let origin = api.origin.as_str().to_owned();
        let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let directory = tempfile::tempdir().unwrap();
        let account = crate::account::Account::fixture_signed_in(
            directory.path(),
            crate::account::API_URL.into(),
            "owner",
        )
        .for_workspace("team".into(), "member".into());
        let auth = Auth::new(crate::auth::AuthConfig::new(&origin, directory.path()))
            .with_account(Some(account));
        let client = zuse_rpc::memory_client(Arc::new(Controller(Arc::new(api), auth)));
        let params = json!({"expectedAccountId":"owner","expectedOrganizationId":"team"});
        let saved =
            json!({"expectedAccountId":"owner","expectedOrganizationId":"team","cacheOnly":true});

        let cache_scope = CacheScope {
            origin: &origin,
            account: "owner",
            organization: Some("team"),
            hosted: false,
        };
        let neighbors = [
            CacheScope {
                organization: None,
                ..cache_scope
            },
            CacheScope {
                organization: Some("other-team"),
                ..cache_scope
            },
            CacheScope {
                account: "someone-else",
                ..cache_scope
            },
            CacheScope {
                origin: "https://other.test/",
                ..cache_scope
            },
        ];
        let revisions = neighbors.map(CacheScope::revision);
        for scope in neighbors {
            for method in [CLOUD_PROJECTS, LIST] {
                let rows = json!({"data":{"projects":[{"projectId":"saved"}]},"workspaces":[{"workspaceId":"saved"}]});
                sidebar_cache::store(scope, scope.revision(), method, &rows);
            }
        }

        let check_neighbors = || {
            for (scope, revision) in neighbors.into_iter().zip(revisions) {
                assert_eq!(scope.revision(), revision);
                let projects = sidebar_cache::read(
                    scope.origin,
                    scope.account,
                    scope.organization,
                    CLOUD_PROJECTS,
                );
                let workspaces =
                    sidebar_cache::read(scope.origin, scope.account, scope.organization, LIST);
                assert_eq!(projects["data"]["projects"][0]["projectId"], "saved");
                assert_eq!(workspaces["workspaces"][0]["workspaceId"], "saved");
            }
        };

        for method in [CLOUD_PROJECTS, LIST] {
            for (case, &(_, _, refusal)) in REFUSALS.iter().enumerate() {
                response.store(0, Ordering::SeqCst);
                for part in [CLOUD_PROJECTS, LIST] {
                    client.call(part, params.clone()).await.unwrap();
                    let cached = client.call(part, saved.clone()).await.unwrap();
                    assert_ne!(cached["cacheMiss"], true, "{part} should be saved");
                }
                let revision = cache_scope.revision();
                response.store(case + 1, Ordering::SeqCst);
                let error = client.call(method, params.clone()).await.unwrap_err();
                match refusal {
                    Some(expected) => assert!(matches!(
                        error,
                        zuse_rpc::RpcError::Capability(code) if code == expected
                    )),
                    None => assert!(matches!(error, zuse_rpc::RpcError::Failed(_))),
                }

                // An older success reaching the store after invalidation cannot
                // repopulate the saved catalog.
                if refusal.is_some() {
                    sidebar_cache::store(cache_scope, revision, LIST, &json!({"workspaces":[]}));
                }
                for part in [CLOUD_PROJECTS, LIST] {
                    let cached = client.call(part, saved.clone()).await.unwrap();
                    assert_eq!(cached["cacheMiss"] == true, refusal.is_some(), "{part}");
                }
            }
        }
        check_neighbors();
        // A denial on the event ticket must have the same scope as a list denial.
        response.store(0, Ordering::SeqCst);
        for part in [CLOUD_PROJECTS, LIST] {
            client.call(part, params.clone()).await.unwrap();
        }
        let stale = cache_scope.revision();
        response.store(2, Ordering::SeqCst);
        let mut feed = client
            .subscribe_scoped(zuse_protocol::methods::CLOUD_EVENTS, params)
            .await
            .unwrap();
        let denial = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let frame = feed.recv().await.unwrap();
                if frame["data"]["type"] == "error" {
                    break frame;
                }
            }
        })
        .await
        .unwrap();
        assert_eq!(denial["data"]["code"], "cloud_event_access_denied");
        sidebar_cache::store(
            cache_scope,
            stale,
            LIST,
            &json!({"workspaces":[{"workspaceId":"stale"}]}),
        );
        for part in [CLOUD_PROJECTS, LIST] {
            assert_eq!(
                client.call(part, saved.clone()).await.unwrap()["cacheMiss"],
                true
            );
        }
        check_neighbors();
        for (scope, revision) in neighbors.into_iter().zip(revisions) {
            sidebar_cache::store(
                scope,
                revision,
                LIST,
                &json!({"workspaces":[{"workspaceId":"updated"}]}),
            );
            let updated =
                sidebar_cache::read(scope.origin, scope.account, scope.organization, LIST);
            assert_eq!(updated["workspaces"][0]["workspaceId"], "updated");
        }
        task.abort();
    }

    #[test]
    fn stale_workspace_detail_cannot_restore_a_revoked_catalog_row() {
        with_isolated_catalog(
            "cloud::etag_cache_tests::stale_workspace_detail_cannot_restore_a_revoked_catalog_row",
            delayed_workspace_detail(),
        );
    }

    async fn delayed_workspace_detail() {
        use axum::{Json, extract::State};
        use std::sync::atomic::AtomicBool;
        use tokio::sync::Notify;

        #[derive(Default)]
        struct Server {
            revoked: AtomicBool,
            detail_started: Notify,
            finish_detail: Notify,
        }

        fn workspace(id: &str) -> Value {
            json!({
                "workspaceId": id, "chatId": "session", "initialSessionId": "session",
                "branch": "feature", "state": "paused", "desiredState": "paused",
                "statusCode": "paused", "revision": 1, "rpcProtocol": "zuse-rpc-v1"
            })
        }

        let server = Arc::new(Server::default());
        let app = Router::new()
            .route(
                "/v1/cloud/workspaces",
                get(|State(server): State<Arc<Server>>| async move {
                    let mut rows = vec![workspace("kept")];
                    if !server.revoked.load(Ordering::SeqCst) {
                        rows.push(workspace("revoked"));
                    }
                    Json(json!({"workspaces": rows}))
                }),
            )
            .route(
                "/v1/cloud/workspaces/revoked",
                get(|State(server): State<Arc<Server>>| async move {
                    // The old request has passed authorization before the event.
                    assert!(!server.revoked.load(Ordering::SeqCst));
                    server.detail_started.notify_one();
                    server.finish_detail.notified().await;
                    Json(json!({"workspace": workspace("revoked")}))
                }),
            )
            .route(
                "/v1/cloud/workspaces/kept",
                get(|| async {
                    let mut row = workspace("kept");
                    row["title"] = json!("Refreshed detail");
                    Json(json!({"workspace": row}))
                }),
            )
            .with_state(server.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let directory = tempfile::tempdir().unwrap();
        let account = crate::account::Account::fixture_signed_in(
            directory.path(),
            crate::account::API_URL.into(),
            "owner",
        )
        .for_workspace("team".into(), "member".into());
        let auth = Auth::new(crate::auth::AuthConfig::new(&origin, directory.path()))
            .with_account(Some(account));
        let api = CloudApi::new(&origin).unwrap();
        let origin = api.origin.as_str().to_owned();
        let client = zuse_rpc::memory_client(Arc::new(Controller(Arc::new(api), auth)));
        let scope = json!({"expectedAccountId":"owner","expectedOrganizationId":"team"});
        let mut saved = scope.clone();
        saved["cacheOnly"] = json!(true);
        let detail = |id: &str| {
            let mut params = scope.clone();
            params["workspaceId"] = json!(id);
            params
        };
        client.call(LIST, scope.clone()).await.unwrap();
        let before = client.call(LIST, saved.clone()).await.unwrap();
        assert_eq!(before["workspaces"][1]["workspaceId"], "revoked");

        let (stale, ()) = tokio::join!(
            client.call(zuse_protocol::methods::CLOUD_WORKSPACE, detail("revoked")),
            async {
                tokio::time::timeout(Duration::from_secs(5), server.detail_started.notified())
                    .await
                    .unwrap();
                server.revoked.store(true, Ordering::SeqCst);
                // Same disk invalidation as an account-event workspace revocation.
                let cache_scope = CacheScope {
                    origin: &origin,
                    account: "owner",
                    organization: Some("team"),
                    hosted: false,
                };
                invalidate_catalog(cache_scope, || {});
                client.call(LIST, scope.clone()).await.unwrap();
                let clean = client.call(LIST, saved.clone()).await.unwrap();
                assert_eq!(clean["workspaces"].as_array().unwrap().len(), 1);
                assert_eq!(clean["workspaces"][0]["workspaceId"], "kept");
                server.finish_detail.notify_one();
            },
        );
        assert_eq!(stale.unwrap()["workspace"]["workspaceId"], "revoked");
        let after = client.call(LIST, saved.clone()).await.unwrap();
        assert_eq!(after["workspaces"].as_array().unwrap().len(), 1);
        assert_eq!(after["workspaces"][0]["workspaceId"], "kept");

        client
            .call(zuse_protocol::methods::CLOUD_WORKSPACE, detail("kept"))
            .await
            .unwrap();
        let after = client.call(LIST, saved).await.unwrap();
        assert_eq!(after["workspaces"][0]["title"], "Refreshed detail");
        task.abort();
    }

    /// The app gets each listed row as the server sent it: a thread's bar
    /// reads `turn`, and a field this build has no name for is there too.
    #[tokio::test]
    async fn a_listed_row_reaches_the_app_as_the_server_sent_it() {
        let thread = json!({
            "workspaceId": "thread", "chatId": "session", "initialSessionId": "session",
            "branch": "feature", "state": "ready", "desiredState": "ready",
            "statusCode": "ready", "revision": 7, "rpcProtocol": "zuse-rpc-v1",
            "computerPurpose": "zapper-thread",
            "zapperThread": {"zapperId": "seo", "coordinatorChatId": "seo-0",
                "workerChatId": "worker-1", "name": "Audit"},
            "turn": "running", "lastMessageAt": 1798105901004i64,
            "agent": "claude", "model": "sonnet", "runtimeState": "online",
            "addedByALaterServer": {"kept": [1, 2]}
        });
        let mut intern = thread.clone();
        intern["workspaceId"] = json!("intern");
        intern["computerPurpose"] = json!("zapper");
        let mut old = thread.clone();
        old["rpcProtocol"] = json!("another-protocol");
        let rows = json!([thread, intern, old, {"workspaceId": "unreadable"}]);
        let app = Router::new().route(
            "/v1/cloud/workspaces",
            get(move || {
                let rows = rows.clone();
                async move { axum::Json(json!({"workspaces": rows})) }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        // Each start of the app reads the list anew.
        for _ in 0..2 {
            let directory = tempfile::tempdir().unwrap();
            let account = crate::account::Account::fixture_signed_in(
                directory.path(),
                crate::account::API_URL.into(),
                "owner",
            )
            .for_workspace("team".into(), "member".into());
            let auth = Auth::new(crate::auth::AuthConfig::new(&origin, directory.path()))
                .with_account(Some(account));
            let api = CloudApi::hosted(&origin).unwrap();
            let client = zuse_rpc::memory_client(Arc::new(Controller(Arc::new(api), auth)));
            let listed = client
                .call(
                    LIST,
                    json!({"expectedAccountId":"owner","expectedOrganizationId":"team"}),
                )
                .await
                .unwrap();
            assert_eq!(listed["workspaces"], json!([thread]));
        }
        task.abort();
    }

    #[tokio::test]
    async fn a_late_not_modified_reply_cannot_reuse_an_invalidated_catalog() {
        use axum::extract::State;
        use tokio::sync::Notify;

        let requested = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let api = CloudApi::hosted(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
        let app = Router::new()
            .route(
                "/v1/cloud/workspaces",
                get(
                    |State((requested, release)): State<(Arc<Notify>, Arc<Notify>)>,
                     headers: HeaderMap| async move {
                        if headers.contains_key(header::IF_NONE_MATCH) {
                            requested.notify_one();
                            release.notified().await;
                            return StatusCode::NOT_MODIFIED.into_response();
                        }
                        (
                            [(header::ETAG, "\"saved\"")],
                            axum::Json(json!({"workspaces":[]})),
                        )
                            .into_response()
                    },
                ),
            )
            .with_state((requested.clone(), release.clone()));
        let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let query = || {
            api.request_conditional_json(
                "token",
                "owner",
                Some("team"),
                "workspaces",
                &["v1", "cloud", "workspaces"],
            )
        };
        query().await.unwrap();
        let (late, ()) = tokio::join!(query(), async {
            tokio::time::timeout(Duration::from_secs(5), requested.notified())
                .await
                .unwrap();
            let scope = api.cache_scope("owner", Some("team"));
            invalidate_catalog(scope, || {});
            release.notify_one();
        });
        assert!(late.is_err());
        query().await.unwrap();
        task.abort();
    }

    /// EGRESS-23: the chat list leaves archived chats out, and a chat archived
    /// elsewhere still has its folder here cleaned up, for one more request.
    #[cfg(unix)]
    #[tokio::test]
    async fn archived_chats_are_asked_for_only_when_one_left_something_here() {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().canonicalize().unwrap().join("mirrors");
        let folder = base.join("repo/gone");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(
            folder.join(".zuse-sync.json"),
            json!({"version":1,"workspaceId":"gone","files":[],"pending":[]}).to_string(),
        )
        .unwrap();
        let asked = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let seen = asked.clone();
        let app = Router::new().route(
            "/v1/cloud/workspaces",
            get(move |uri: axum::http::Uri| async move {
                let query = uri.query().unwrap_or_default().to_owned();
                let row = |id: &str, state: &str| {
                    json!({"workspaceId":id,"chatId":id,"initialSessionId":id,"branch":"b",
                        "state":state,"desiredState":state,"statusCode":state,"revision":1})
                };
                let mut rows = vec![row("open", "ready")];
                if query.contains("archived=true") {
                    rows.push(row("gone", "archived"));
                }
                seen.lock().unwrap().push(query);
                axum::Json(json!({"workspaces": rows}))
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let mut api = CloudApi::new(&origin).unwrap();
        api.mirrors = mirror::Manager::new(base);
        let list = |key| {
            api.request_conditional_json(
                "token",
                "owner",
                None,
                key,
                &["v1", "cloud", "workspaces"],
            )
        };
        list(OPEN_CHATS).await.unwrap();
        list(ALL_CHATS).await.unwrap();
        assert_eq!(
            std::mem::take(&mut *asked.lock().unwrap()),
            ["chats=true&archived=false", "chats=true&archived=true"]
        );
        let count = || asked.lock().unwrap().len();
        // While the chat is open nothing more is asked.
        let open = ["open".to_owned(), "gone".to_owned()];
        api.clean_up_left_chats("token", "owner", &open).await;
        assert_eq!(count(), 0);
        for _ in 0..3 {
            api.clean_up_left_chats("token", "owner", &open[..1]).await;
            assert_eq!(count(), 1);
        }
        tokio::time::timeout(Duration::from_secs(10), async {
            while folder.exists() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("the archived chat's folder is cleaned up");
        server.abort();
    }

    #[tokio::test]
    async fn cloud_api_reuses_304_etag_cache_isolates_scopes_and_clears_on_403() {
        let version = Arc::new(AtomicUsize::new(1));
        let force_denied = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let server_hits_200 = Arc::new(AtomicUsize::new(0));
        let server_hits_304 = Arc::new(AtomicUsize::new(0));

        let v = version.clone();
        let denied = force_denied.clone();
        let hits_200 = server_hits_200.clone();
        let hits_304 = server_hits_304.clone();

        let app = Router::new().route(
            "/v1/cloud/workspaces",
            get(move |headers: HeaderMap| {
                let v = v.clone();
                let denied = denied.clone();
                let hits_200 = hits_200.clone();
                let hits_304 = hits_304.clone();
                async move {
                    if denied.load(Ordering::SeqCst) {
                        return (
                            StatusCode::FORBIDDEN,
                            axum::Json(json!({"error": "workspace_access_denied"})),
                        )
                            .into_response();
                    }
                    let org = headers
                        .get("x-zuse-workspace")
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or("personal");
                    let auth = headers
                        .get(header::AUTHORIZATION)
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or("");
                    let ver = v.load(Ordering::SeqCst);
                    let etag = format!("W/\"{auth}-{org}-{ver}\"");
                    if headers
                        .get(header::IF_NONE_MATCH)
                        .and_then(|v| v.to_str().ok())
                        == Some(etag.as_str())
                    {
                        hits_304.fetch_add(1, Ordering::SeqCst);
                        return (
                            StatusCode::NOT_MODIFIED,
                            [(header::ETAG, HeaderValue::from_str(&etag).unwrap())],
                        )
                            .into_response();
                    }
                    hits_200.fetch_add(1, Ordering::SeqCst);
                    let body = serde_json::to_vec(&json!({
                        "workspaces": [{
                            "workspaceId": format!("ws-{org}-{ver}"),
                            "rpcProtocol": "zuse-rpc-v1",
                            "state": "paused",
                        }]
                    }))
                    .unwrap();
                    (
                        StatusCode::OK,
                        [
                            (
                                header::CONTENT_TYPE,
                                HeaderValue::from_static("application/json"),
                            ),
                            (header::ETAG, HeaderValue::from_str(&etag).unwrap()),
                        ],
                        body,
                    )
                        .into_response()
                }
            }),
        );

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let task = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let api = CloudApi::hosted(&format!("http://{addr}")).unwrap();
        let p1 = api
            .request_conditional_json(
                "tok-a",
                "acc-a",
                None,
                "workspaces",
                &["v1", "cloud", "workspaces"],
            )
            .await
            .unwrap();
        assert_eq!(p1["workspaces"][0]["workspaceId"], "ws-personal-1");
        assert_eq!(server_hits_200.load(Ordering::SeqCst), 1);

        // Repeat in same account+scope gets 304 Not Modified and cached payload.
        let p2 = api
            .request_conditional_json(
                "tok-a",
                "acc-a",
                None,
                "workspaces",
                &["v1", "cloud", "workspaces"],
            )
            .await
            .unwrap();
        assert_eq!(p2, p1);
        assert_eq!(server_hits_304.load(Ordering::SeqCst), 1);

        // Org scope must NOT reuse personal scope cache.
        let org1 = api
            .request_conditional_json(
                "tok-a",
                "acc-a",
                Some("org-1"),
                "workspaces",
                &["v1", "cloud", "workspaces"],
            )
            .await
            .unwrap();
        assert_eq!(
            org1["workspaces"][0]["workspaceId"],
            "ws-organization:org-1-1"
        );
        assert_eq!(server_hits_200.load(Ordering::SeqCst), 2);

        // Another account must NOT reuse acc-a cache.
        let b1 = api
            .request_conditional_json(
                "tok-b",
                "acc-b",
                None,
                "workspaces",
                &["v1", "cloud", "workspaces"],
            )
            .await
            .unwrap();
        assert_eq!(b1["workspaces"][0]["workspaceId"], "ws-personal-1");
        assert_eq!(server_hits_200.load(Ordering::SeqCst), 3);

        // Server state update invalidates ETag and fetches 200 OK cleanly.
        version.store(2, Ordering::SeqCst);
        let p3 = api
            .request_conditional_json(
                "tok-a",
                "acc-a",
                None,
                "workspaces",
                &["v1", "cloud", "workspaces"],
            )
            .await
            .unwrap();
        assert_eq!(p3["workspaces"][0]["workspaceId"], "ws-personal-2");
        assert_eq!(server_hits_200.load(Ordering::SeqCst), 4);

        // Access withdrawal clears the ETag cache so a later call sends no If-None-Match.
        force_denied.store(true, Ordering::SeqCst);
        assert!(
            api.request_conditional_json(
                "tok-a",
                "acc-a",
                None,
                "workspaces",
                &["v1", "cloud", "workspaces"]
            )
            .await
            .is_err()
        );
        let refused = api.cache_scope("acc-a", None);
        assert!(
            api.etag_cached(refused, refused.revision(), "workspaces")
                .is_none()
        );
        for (account, organization) in [("acc-a", Some("org-1")), ("acc-b", None)] {
            let other = api.cache_scope(account, organization);
            assert!(
                api.etag_cached(other, other.revision(), "workspaces")
                    .is_some()
            );
        }

        task.abort();
    }
}

/// Automation launches share the normal account-scoped cloud creation endpoint.
pub(crate) async fn automation_launch(
    identity: &Auth,
    machine: &zuse_protocol::automation::AutomationCloudMachine,
    agent: &zuse_protocol::ChatConfig,
    run: &str,
    prompt: &str,
    expected_owner: &str,
) -> Result<zuse_protocol::automation::AutomationCloudRun> {
    let api = CloudApi::shared()?;
    let owner = identity
        .user_id()
        .ok_or_else(|| anyhow::anyhow!("Sign in to launch cloud agents"))?;
    ensure!(
        owner == expected_owner,
        "The cloud account changed before launch"
    );
    ensure!(
        identity.state().org_id().is_none(),
        "Select your personal cloud account"
    );
    let token = identity.access_token().await?;
    ensure!(
        identity.user_id().as_deref() == Some(owner.as_str()),
        "The cloud account changed"
    );
    ensure!(
        !agent.plan,
        "Cloud-machine handoff does not support plan mode"
    );
    let mode = match agent.sandbox {
        zuse_protocol::SandboxLevel::DangerFullAccess => "full-access",
        zuse_protocol::SandboxLevel::WorkspaceWrite => "approval-required",
        _ => anyhow::bail!("This cloud runtime cannot enforce the selected automation access mode"),
    };
    let value=api.request(&token,&["v1","cloud","workspaces"],Some(json!({"projectId":machine.project_id,"providerId":machine.provider_id,"baseRef":machine.base_ref,"agent":agent.harness,"model":agent.model.as_deref().unwrap_or("default"),"reasoning":agent.reasoning,"modelOptions":agent.model_options,"idempotencyKey":format!("automation:{run}"),"firstMessage":prompt,"runtimeMode":mode}))).await?;
    let workspace = value.get("workspace").unwrap_or(&value);
    Ok(zuse_protocol::automation::AutomationCloudRun {
        workspace_id: workspace["workspaceId"]
            .as_str()
            .or_else(|| workspace["id"].as_str())
            .ok_or_else(|| anyhow::anyhow!("Cloud launch did not return a workspace"))?
            .into(),
        chat_id: workspace["chatId"]
            .as_str()
            .ok_or_else(|| anyhow::anyhow!("Cloud launch did not return a chat"))?
            .into(),
        provider_id: machine.provider_id.clone(),
    })
}

pub(crate) async fn automation_cancel_launch(
    identity: &Auth,
    run: &str,
    expected_owner: &str,
) -> Result<bool> {
    let owner = identity
        .user_id()
        .ok_or_else(|| anyhow::anyhow!("Reconnect the cloud account"))?;
    ensure!(
        owner == expected_owner,
        "The cloud account changed before cancellation"
    );
    let token = identity.access_token().await?;
    ensure!(
        identity.user_id().as_deref() == Some(owner.as_str()),
        "The cloud account changed"
    );
    let result = CloudApi::shared()?
        .request(
            &token,
            &["v1", "cloud", "automations", "cancel-launch"],
            Some(json!({"runId":run})),
        )
        .await?;
    Ok(result["done"] == true)
}
