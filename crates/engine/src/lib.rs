//! zuse-engine — the headless backend: sessions engine, doc host + command executor,
//! run journal + crash recovery, and the IPC RPC server.
//!
//! Spec: ARCHITECTURE.md §5 and docs/research/feature-inventory.md §3. M2 surface:
//! sessions + docs + commands + minimal IPC. Terminals, repos/diffs, uploads, auth,
//! agent accounts, and the device-room host land in later milestones.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
/// Worker stack for engine runtimes. RPC dispatch is one deep async call
/// chain, and unoptimized builds overflow Tokio's 2 MiB default.
pub const RUNTIME_STACK_SIZE: usize = 16 * 1024 * 1024;

pub use zuse_protocol::{EngineInfo, HarnessId, WorkspaceScope};

/// Stack for every engine worker thread. Tokio's 2 MiB default is too small
/// for unoptimized builds: one RPC into cloud settings nests several large
/// async frames (the engine and cloud dispatchers alone take ~0.6 MiB on x86,
/// more on arm64), which overflowed and aborted the engine. Stacks are
/// reserved address space, so this costs no memory until it is used.
pub const WORKER_STACK_BYTES: usize = RUNTIME_STACK_SIZE;

/// The multi-threaded runtime the engine runs on, headless or embedded.
pub fn runtime() -> std::io::Result<tokio::runtime::Runtime> {
    let workers = std::thread::available_parallelism()
        .map(|n| n.get().clamp(2, 6))
        .unwrap_or(4);
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(workers)
        .thread_stack_size(WORKER_STACK_BYTES)
        .enable_all()
        .build()
}
use zuse_rpc::{RpcError, RpcReply, RpcService, methods};

use zuse_sync::DocsStore;

pub mod account;
pub mod agent_accounts;
mod api_origins;
pub mod archives;
pub mod auth;
pub mod automations;
pub mod boot_timing;
mod branch_graph;
pub mod browser_access;
mod change_request_store;
pub mod change_requests;
pub mod chat2_host;
pub mod chat_runtime;
pub use chat_runtime::{ChatRuntime, ParkedExecution};
pub mod chat_commands;
mod chat_persistence;
mod code_reviews;
pub mod desktop_import;
pub mod desktop_shutdown;
pub mod diff_sync;
pub mod direct_access;
pub mod doc_host;
pub mod execution;
pub mod execution_progress;
pub mod local_mcp;
pub mod machine_resources;
mod memory_watchdog;
pub mod model_prefs;
mod picker_labels;
pub mod runtime_host;
pub mod ssh_access;
pub(crate) mod workspace_authority;
mod workspace_models;
pub use cloud::hosted as hosted_cloud;
mod external_chats;
mod fs_watch;
mod git_fetch;
mod git_workspace;
pub mod handoff_sessions;
pub mod harness_updates;
pub(crate) mod home_index;
mod http_error;
pub mod instance_lock;
pub mod local_import;
pub mod managed_access;
pub mod relay_access;
pub use zuse_harness::processes::supervisor as command_host;
mod acp_catalog;
pub mod github_skills;
mod harness_api;
mod harness_local;
mod harness_managed;
pub mod harness_models;
pub(crate) mod harness_vendors;
mod model_catalogs;
pub mod model_connections;
#[cfg(unix)]
mod native_harness;
mod native_recovery;
pub mod permission_rules;
mod plugin_callback;
pub mod plugins;
pub mod pr_watch;
pub mod profile;
pub mod project_actions;
pub mod project_creation;
pub mod pull_request_links;
pub mod registry;
pub mod repos;
pub mod rpc;
pub mod run_journal;
mod secret_broker;
pub mod sessions;
#[cfg(test)]
mod signed_in_execution_tests;
pub mod slack_links;
pub mod source_control;
mod source_control_refresh;
pub mod spaces;
pub mod terminals;
pub mod titles;
mod transcript_history;
pub mod uploads;
pub mod usage;
mod visuals;
pub mod voice;
pub mod workspace_files;
pub mod workspace_host;
pub mod workspace_search;
mod worktree_settings;
pub mod zappers;

pub use agent_accounts::{AgentAccounts, AgentAccountsConfig};
pub use auth::{Auth, AuthConfig, AuthState, AuthUser, OrgMembership, TerminalSignIn};
pub use change_requests::{ChangeRequestCacheKey, CheckoutChangeRequests};
pub use diff_sync::{
    CheckoutDiffSync, DiffFileTextPair, DiffSidecar, DiffSnapshot, TreeSnapshot, TurnSnapshot,
    capture_commit_diff, capture_diff, capture_diff_against, capture_turn_diff,
    discard_working_tree, merge_base, read_diff_file_text, snapshot_tree, working_diff_base,
};
pub use doc_host::{ChatDocHandle, DocHost, DocHostConfig, EdgeConfig};
pub use instance_lock::InstanceLock;
pub use profile::EngineProfile;
pub use project_actions::ProjectActionsStore;
pub use registry::{HarnessDescriptor, HarnessRegistry, default_registry};
pub use repos::{CheckoutIdentity, Repos, worktree_branch_from_title};
pub use rpc::EngineRpc;
pub use run_journal::{JournalError, RunJournal};
pub use sessions::{BackgroundWork, JournaledEvent, SessionsEngine, SteerOutcome};
pub use source_control::{
    BranchHeadContext, ChangeRequestError, ChangeRequestProvider, ChangeRequestResolution,
    ChangeRequestResolver, CheckoutChangeRequestLookup, CheckoutSourceContext, GitHubCli,
    GitRemote, parse_git_remote,
};
pub use spaces::SpacesSync;
pub use terminals::Terminals;
pub use titles::TitleGenerator;
pub use uploads::{AttachmentChunk, Uploads};
pub use workspace_files::WorkspaceFiles;
pub use workspace_host::{
    DEFAULT_ORG_ID, DEFAULT_USER_ID, WORKSPACE_DOC_ID, WorkspaceHost, WorkspaceHostConfig,
};
pub use workspace_search::WorkspaceSearch;

pub(crate) const LEGACY_UNKNOWN_DEVICE_NAME: &str = "unknown-device";

#[derive(Debug, thiserror::Error)]
pub enum EngineError {
    #[error(transparent)]
    Token(#[from] zuse_rpc::TokenError),
    #[error("doc: {0}")]
    Doc(#[from] zuse_doc::DocError),
    #[error("journal: {0}")]
    Journal(#[from] run_journal::JournalError),
    #[error("store: {0}")]
    Store(#[from] zuse_sync::StoreError),
    #[error("harness: {0}")]
    Harness(#[from] zuse_providers::HarnessError),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("{0}")]
    Other(String),
    /// Execution admission refused a turn before anything reached the agent.
    /// The turn is recorded as failed with this reason, never as unknown.
    #[error("{0}")]
    ExecutionRefused(String),
}

/// Epoch millis now — the doc/journal timestamp base.
pub(crate) fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

pub(crate) fn new_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

#[derive(Debug, Clone)]
pub struct EngineConfig {
    /// Data directory (default `~/.zuse`, dev `~/.zuse-dev`).
    pub data_dir: PathBuf,
    /// Edge base URL.
    pub edge_url: String,
    /// Explicit development bearer for edge room joins. Synced WorkOS runtimes
    /// obtain their bearer from [`Auth`]; development stays offline when this is absent.
    pub edge_token: Option<String>,
    /// Localhost IPC port for the UI.
    pub ipc_port: u16,
    /// Harness for doc-command runs on chats without a workspace `config` row.
    pub default_harness: HarnessId,
    /// Workspace-doc org (`ws/{orgId}` room). `None` = `$ZUSE_ORG_ID` or the dev default.
    /// In WorkOS mode the signed-in session's org wins.
    pub org_id: Option<String>,
    /// WorkOS client id — enables real auth; `None` = dev mode (bearer = `edge_token`).
    pub workos_client_id: Option<String>,
}

/// The assembled engine core — also constructible without the IPC server for tests
/// and the in-process (headed) mode.
pub struct EngineCore {
    pub analytics: zuse_analytics::Analytics,
    pub pairings: zuse_remote::authority::Authority,
    pub browser_access: browser_access::Owner,
    pub relay_access: relay_access::Owner,
    pub direct_access: direct_access::Owner,
    pub zappers: zappers::Zappers,
    mcp_access: rpc::mcp_access::Access,
    _zapper_supervisor: Option<zappers::ZapperSupervisor>,
    _memory_watchdog: Option<memory_watchdog::MemoryWatchdog>,
    slack_links: slack_links::SlackLinks,
    pull_request_links: pull_request_links::PullRequestLinks,
    pub account: account::Account,
    pub managed_access: managed_access::AccountClient,
    pub managed_host: managed_access::host::Owner,
    pub model_connections: model_connections::ModelConnections,
    pub harness_models: harness_models::HarnessModels,
    pub plugins: plugins::Plugins,
    pub sessions: SessionsEngine,
    /// The chat lifecycle (admission, drain, runs, queue holds, preparation,
    /// turn facts, park and retire) over `doc_host` and `sessions`.
    pub chat_runtime: ChatRuntime,
    pub pr_watches: pr_watch::PrWatches,
    pub usage: usage::Usage,
    pub doc_host: DocHost,
    pub workspace: WorkspaceHost,
    pub registry: Arc<HarnessRegistry>,
    pub repos: Repos,
    pub workspace_files: WorkspaceFiles,
    pub terminals: Terminals,
    pub project_actions: ProjectActionsStore,
    pub automations: automations::Automations,
    pub project_creation: project_creation::ProjectCreationService,
    pub previews: zuse_preview::PreviewService,
    pub change_requests: CheckoutChangeRequests,
    github_launcher: source_control::GitHubCommandLauncher,
    pub diff_sync: CheckoutDiffSync,
    pub spaces_sync: SpacesSync,
    pub uploads: Uploads,
    visuals: visuals::Visuals,
    simulators: zuse_simulator::Simulators,
    /// Set on cloud computers: phones use the runtime credential, never a sign-in.
    runtime_phones: std::sync::atomic::AtomicBool,
    pub agent_accounts: AgentAccounts,
    pub harness_updates: harness_updates::HarnessUpdateCoordinator,
    pub device_id: String,
    /// Local→synced profile import (account-scoped runtimes only).
    pub local_import: Option<local_import::LocalImporter>,
    workspace_scope: WorkspaceScope,
    workspace_account_profile: Option<(String, String)>,
    desktop_import_profile: PathBuf,
    /// Auth service (attached by [`Engine::run`]; a lazy dev-mode instance otherwise).
    auth: std::sync::Mutex<Option<Auth>>,
    /// Peer link cache for `targetDeviceId` routing (attached when edge+auth are ready).
    links: std::sync::Mutex<Option<Arc<zuse_rpc::LinkCache>>>,
    /// Release checker (attached by [`Engine::assemble_runtime`]) — the
    /// UpdateStatus stream + ApplyUpdate.
    updater: std::sync::Mutex<Option<zuse_update::Updater>>,
    /// The updater's token-change wake forwarder — owned so shutdown can end it.
    updater_wake: std::sync::Mutex<Option<tokio::task::JoinHandle<()>>>,
    cloud_mirror_reconcile: std::sync::Mutex<Option<cloud::MirrorReconciler>>,
    /// Exclusive data-dir lock — held for the engine's lifetime (single-instance).
    _instance_lock: Arc<InstanceLock>,
    runtime_host_quiescent: Arc<std::sync::RwLock<Option<Arc<dyn Fn() -> bool + Send + Sync>>>>,
}

impl EngineCore {
    /// Open stores under `data_dir`, wire sessions ⇄ doc host ⇄ workspace host, and
    /// recover stale journals from a previous crash. Identity comes from
    /// `$ZUSE_ORG_ID` / `$ZUSE_USER_ID` (dev defaults `dev-org` / `dev-user`);
    /// use [`Self::assemble_with_identity`] to pass one explicitly.
    pub fn assemble(
        data_dir: &Path,
        registry: Arc<HarnessRegistry>,
        default_harness: HarnessId,
        edge: Option<EdgeConfig>,
    ) -> Result<Self, EngineError> {
        let org_id = env_or("ZUSE_ORG_ID", DEFAULT_ORG_ID);
        let user_id = env_or("ZUSE_USER_ID", DEFAULT_USER_ID);
        let profile = EngineProfile::development(data_dir, &org_id, &user_id);
        Self::assemble_with_profile(profile, registry, default_harness, edge)
    }

    pub fn assemble_with_identity(
        data_dir: &Path,
        registry: Arc<HarnessRegistry>,
        default_harness: HarnessId,
        edge: Option<EdgeConfig>,
        org_id: &str,
        user_id: &str,
    ) -> Result<Self, EngineError> {
        let profile = EngineProfile::synced(data_dir, org_id, user_id);
        Self::assemble_with_profile(profile, registry, default_harness, edge)
    }

    /// Assemble the engine against one resolved, immutable workspace profile.
    pub fn assemble_with_profile(
        profile: EngineProfile,
        registry: Arc<HarnessRegistry>,
        default_harness: HarnessId,
        edge: Option<EdgeConfig>,
    ) -> Result<Self, EngineError> {
        let data_dir = profile.device_root();
        std::fs::create_dir_all(data_dir)?;
        // Single-instance guard: two engines on one data dir would race the
        // SQLite snapshots + journals. Taken before any store opens or the IPC
        // port binds; held (and kernel-released on crash) for the engine's life.
        let lock = InstanceLock::acquire(data_dir)?;
        Self::assemble_with_profile_locked(profile, registry, default_harness, edge, lock)
    }

    /// Assemble against a pre-acquired [`InstanceLock`]. The headed app takes
    /// the lock before binding the IPC port so the listener owner and the
    /// data-dir owner cannot diverge when several viewports bootstrap at once.
    pub fn assemble_with_profile_locked(
        profile: EngineProfile,
        registry: Arc<HarnessRegistry>,
        default_harness: HarnessId,
        edge: Option<EdgeConfig>,
        lock: InstanceLock,
    ) -> Result<Self, EngineError> {
        Self::assemble_profile_locked(
            profile,
            registry,
            default_harness,
            edge,
            Arc::new(lock),
            None,
        )
    }

    /// Hosted automation schedules are disabled locally before any worker starts.
    pub fn assemble_hosted(
        profile: EngineProfile,
        registry: Arc<HarnessRegistry>,
        default_harness: HarnessId,
        lock: InstanceLock,
        automation_thread: Option<&str>,
    ) -> Result<Self, EngineError> {
        Self::assemble_profile_locked(
            profile,
            registry,
            default_harness,
            None,
            Arc::new(lock),
            automation_thread,
        )
    }

    fn assemble_with_profile_shared(
        profile: EngineProfile,
        registry: Arc<HarnessRegistry>,
        default_harness: HarnessId,
        edge: Option<EdgeConfig>,
        lock: Arc<InstanceLock>,
    ) -> Result<Self, EngineError> {
        Self::assemble_profile_locked(profile, registry, default_harness, edge, lock, None)
    }

    fn assemble_profile_locked(
        profile: EngineProfile,
        registry: Arc<HarnessRegistry>,
        default_harness: HarnessId,
        edge: Option<EdgeConfig>,
        lock: Arc<InstanceLock>,
        automation_thread: Option<&str>,
    ) -> Result<Self, EngineError> {
        let mut boot = boot_timing::BootPhases::start("engine core");
        let data_dir = profile.device_root();
        std::fs::create_dir_all(data_dir)?;
        let legacy_uploads_root = profile.claim_legacy_uploads_root()?;
        let device_id = load_or_create_device_id(data_dir)?;
        boot.mark("device");
        // This device's harness enablement (Settings → Providers) rides the
        // engine data dir — per-device, like the CLI installs it gates.
        registry.load_prefs(data_dir);
        boot.mark("harness_prefs");
        let pairings = zuse_remote::authority::Authority::open(profile.store_root())
            .map_err(|error| EngineError::Other(error.to_string()))?;
        boot.mark("pairings");
        let store = Arc::new(if profile.durable_command_commits() {
            DocsStore::open_durable(profile.store_root())?
        } else {
            DocsStore::open(profile.store_root())?
        });
        boot.mark("docs_store");
        let zappers = zappers::Zappers::open(profile.store_root(), &device_id)
            .map_err(|e| EngineError::Other(e.to_string()))?;
        let mcp_access = rpc::mcp_access::Access::open(profile.store_root())
            .map_err(|e| EngineError::Other(e.to_string()))?;
        let store_for_import = store.clone();
        let journal = Arc::new(RunJournal::open(profile.store_root().join("journals"))?);
        boot.mark("zappers_journals");
        let sessions = SessionsEngine::new(device_id.clone(), journal, registry.clone());
        if profile.preparation_pending() {
            sessions.require_preparation();
        }
        sessions.set_zappers(zappers.clone());
        sessions.set_mcp_access(mcp_access.clone());
        let doc_host = DocHost::new(
            store.clone(),
            DocHostConfig {
                device_id: device_id.clone(),
                default_harness,
                edge: edge.clone(),
            },
        );
        if profile.managed_recovery() {
            sessions.set_managed_recovery();
            doc_host.set_managed_recovery();
            doc_host.disable_native_provider_import();
        }
        let sidebar_ready_without_edge =
            matches!(profile.scope(), WorkspaceScope::Development) && edge.is_none();
        let workspace = WorkspaceHost::open_owned_with_sidebar_readiness(
            store,
            WorkspaceHostConfig {
                device_id: device_id.clone(),
                device_name: local_device_name(&device_id),
                platform: std::env::consts::OS.to_string(),
                org_id: profile.org_id().to_string(),
                user_id: profile.user_id().to_string(),
                edge: edge.clone(),
                local_only: matches!(profile.scope(), WorkspaceScope::Local),
            },
            sidebar_ready_without_edge,
            profile.chat_ownership(),
        )?;
        boot.mark("workspace");
        workspace.set_zappers(zappers.clone());
        doc_host.set_workspace(workspace.clone());
        let chat_runtime = ChatRuntime::new(
            doc_host.clone(),
            sessions.clone(),
            Some(profile.store_root()),
        );
        match sessions.recover_stale() {
            Ok(0) => {}
            Ok(recovered) => tracing::info!(recovered, "stale sessions recovered on boot"),
            Err(err) => tracing::error!(error = %err, "stale-session recovery failed"),
        }
        doc_host.spawn_transcript_salvage(profile.store_root().join("journals"));
        boot.mark("recover_stale");
        let repos = Repos::new(data_dir, &device_id);
        sessions.set_scratch_root(repos.scratch_root());
        doc_host.set_repos(repos.clone());
        let github_launcher = source_control::GitHubCommandLauncher::default();
        let change_requests = CheckoutChangeRequests::new(
            repos.clone(),
            &device_id,
            Arc::new(
                source_control::ChangeRequestResolver::new().with_github(
                    source_control::GitHubCli::new()
                        .with_store(&data_dir)
                        .with_launcher(github_launcher.clone()),
                ),
            ),
        );
        let workspace_files =
            WorkspaceFiles::new(repos.clone(), workspace.clone(), device_id.clone());
        let terminals = Terminals::new();
        let project_actions = ProjectActionsStore::open(profile.store_root())?;
        boot.mark("repos_change_requests");
        let automations = automations::Automations::open(
            profile.store_root(),
            workspace.clone(),
            doc_host.clone(),
            sessions.clone(),
        )
        .map_err(EngineError::Other)?;
        let project_creation =
            project_creation::ProjectCreationService::open(profile.store_root(), device_id.clone())
                .map_err(EngineError::Other)?;
        doc_host.set_project_action_runtime(project_actions.clone(), terminals.clone());
        doc_host.set_project_creation(project_creation.clone());
        boot.mark("automations_project_stores");
        let previews = zuse_preview::PreviewService::new(
            profile.store_root().join("previews.json"),
            device_id.clone(),
            local_device_name(&device_id),
        )
        .map_err(|e| EngineError::Other(e.to_string()))?;
        let uploads = Uploads::from_root_with_fallback(
            profile.uploads_root(),
            legacy_uploads_root.as_deref(),
        );
        // A recorded local→synced import grants this account the local
        // profile's uploads root read-only — transcripts imported earlier
        // embed absolute paths under it (same shape as the legacy adoption).
        if profile.scope() != WorkspaceScope::Local
            && let Some(root) =
                local_import::marker_grants_read_root(data_dir, profile.org_id(), profile.user_id())
        {
            uploads.add_read_only_root(&root);
        }
        // Queued-attachment support: the doc host resolves `pending://` refs
        // against this store and pushes staged bytes to remote hosts.
        doc_host.set_uploads(uploads.clone());
        let account =
            account::Account::shared(data_dir).map_err(|e| EngineError::Other(e.to_string()))?;
        boot.mark("previews_uploads_account");
        let preview_owner = account.status().user.map(|user| user.id);
        let preview_ownership = profile.chat_ownership();
        if preview_ownership.is_some() {
            previews.use_dynamic_proxy_port();
        }
        let preview_account = account.clone();
        previews.set_access_authority(Arc::new(move |callback,peer|{
            let account=preview_account.clone();let actor=preview_owner.clone();let ownership=preview_ownership.clone();
            Box::pin(async move {
                anyhow::ensure!(account.status().user.map(|user|user.id)==actor,"Preview actor changed");
                if !callback && ownership.is_some(){anyhow::ensure!(peer.is_none(),"An authenticated personal-device preview grant is required");}
                let lease=account.session_cancellation().child_token();
                if !callback {if let Some(owner)=&ownership{let member=account.current_workspace_membership(&owner.workspace_id).await?;anyhow::ensure!(member==owner.creator_membership_id,"Preview creator membership changed");}}
                anyhow::ensure!(account.status().user.map(|user|user.id)==actor,"Preview actor changed");
                let monitor=lease.clone();
                tokio::spawn(async move {
                    loop {
                        tokio::select!{biased;_=monitor.cancelled()=>return,_=tokio::time::sleep(std::time::Duration::from_secs(5))=>{}}
                        if account.status().user.map(|user|user.id)!=actor {monitor.cancel();return}
                        if !callback {if let Some(owner)=&ownership{if !account.current_workspace_membership(&owner.workspace_id).await.is_ok_and(|membership|membership==owner.creator_membership_id){monitor.cancel();return}}}
                    }
                });
                Ok(lease)
            })
        }));
        let account = if let Some(membership) = profile.membership_id() {
            account.for_workspace_user(
                profile.org_id().to_owned(),
                membership,
                profile.user_id().to_owned(),
            )
        } else {
            account
        };
        let agent_accounts_config = AgentAccountsConfig::detect(data_dir);
        sessions.set_generated_images(
            uploads.clone(),
            agent_accounts_config.codex_home.join("generated_images"),
        );
        let local_import = (profile.scope() == WorkspaceScope::Synced).then(|| {
            local_import::LocalImporter::new(
                data_dir,
                &device_id,
                profile.org_id(),
                profile.user_id(),
                store_for_import.clone(),
                profile.store_root().join("journals"),
                workspace.clone(),
                uploads.clone(),
            )
        });
        // Logins started from another device publish their callback port to
        // the P2P service, which serves it to that device alone.
        let agent_accounts =
            AgentAccounts::with_callback_routes(agent_accounts_config, previews.callback_routes());
        // Agent logins here are this computer's, whichever Zuse account is
        // signed in. Bring back logins a preview build saved per account.
        agent_accounts.import_account_scoped_logins();
        let workspace_key = format!("{}/{}", profile.org_id(), profile.user_id());
        agent_accounts.adopt_legacy_proxy_chats(&workspace, workspace_key, default_harness);
        boot.mark("agent_accounts");
        // Claude runs launch against the connection picked in Accounts — the
        // CLI's own login, or a local proxy (see `agent_accounts::connection`).
        let connections: Arc<dyn zuse_providers::credentials::CredentialResolver> =
            Arc::new(agent_accounts::ClaudeConnections(agent_accounts.clone()));
        registry.set_factory(
            HarnessId::ClaudeCode,
            Box::new(move || {
                Ok(Arc::new(
                    zuse_providers::ClaudeHarness::new().with_credentials(connections.clone()),
                ) as Arc<dyn zuse_providers::Harness>)
            }),
        );
        let codex_accounts = agent_accounts.clone();
        registry.set_factory(
            HarnessId::Codex,
            Box::new(move || {
                Ok(Arc::new(
                    zuse_providers::CodexHarness::new().with_launch_environment(Arc::new(
                        agent_accounts::selection::CodexAccounts(codex_accounts.clone()),
                    )),
                ) as Arc<dyn zuse_providers::Harness>)
            }),
        );
        let (stamp_accounts, stamp_workspace) = (agent_accounts.clone(), workspace.clone());
        sessions.set_request_stamp(Arc::new(move |chat_id, mut harness, request| {
            let chat = stamp_workspace.chat_config(chat_id);
            agent_accounts::claude_chat_config(
                &mut harness,
                &mut request.model_options,
                chat.as_ref(),
                Some(stamp_accounts.claude_default()),
            );
            if harness == HarnessId::ClaudeCode {
                let connection = zuse_providers::claude::connection_options(&request.model_options);
                let _ = stamp_workspace
                    .keep_claude_connection(chat_id, connection)
                    .inspect_err(|error| tracing::warn!(%error, "chat connection not saved"));
            }
            stamp_accounts.stamp_selected_account(harness, request);
            if harness == HarnessId::ClaudeCode
                && !request
                    .model_options
                    .contains_key(zuse_providers::credentials::ACCOUNT_OPTION)
            {
                let connection = stamp_accounts.claude_connection(request);
                request.model_options.insert(
                    zuse_providers::claude::CONNECTION_OPTION.into(),
                    connection.into(),
                );
            }
        }));
        let execution_account = account.clone();
        let execution_origin = crate::api_origins::from_env().cloud;
        let execution_workspace = if (profile.scope() == WorkspaceScope::Synced
            || account.selected_workspace().as_deref() == Some(profile.org_id()))
            && !profile.durable_command_commits()
        {
            Some((profile.org_id().to_owned(), profile.user_id().to_owned()))
        } else {
            None
        };
        let execution_authority = execution_workspace
            .as_ref()
            .map(|(org, user)| {
                workspace_authority::WorkspaceAuthority::new(
                    account.clone(),
                    user.clone(),
                    org.clone(),
                    execution_origin.clone(),
                )
            })
            .transpose()?;
        if let Some(authority) = &execution_authority {
            sessions.monitor_workspace_authority(authority.clone());
        }
        let account_for_watch = account.clone();
        sessions.stop_on_account_change(account_for_watch.watch());
        sessions.set_execution_admission(Arc::new(move |_harness| {
            let account = execution_account.clone();
            let workspace = execution_workspace.clone();
            let authority = execution_authority.clone();
            Box::pin(async move {
                let Some(user) = account.status().user else {
                    return Ok(tokio_util::sync::CancellationToken::new());
                };
                let lifetime = account.session_cancellation();
                if let Some((_, profile_user)) = workspace {
                    if user.id != profile_user {
                        return Err(EngineError::Other(
                            "The active account does not own this workspace profile.".into(),
                        ));
                    }
                    return authority
                        .as_ref()
                        .expect("workspace authority is configured with its profile")
                        .admit()
                        .await;
                }
                if lifetime.is_cancelled()
                    || account
                        .status()
                        .user
                        .as_ref()
                        .map(|active| active.id.as_str())
                        != Some(user.id.as_str())
                {
                    return Err(EngineError::Other(
                        "Your account changed during admission.".into(),
                    ));
                }
                Ok(lifetime)
            })
        }))?;
        boot.mark("execution_admission");
        let harness_updates =
            harness_updates::HarnessUpdateCoordinator::new(data_dir, registry.clone());
        harness_updates.start();
        boot.mark("harness_updates");
        sessions.set_titles(TitleGenerator::new(
            workspace.clone(),
            registry.clone(),
            repos.clone(),
        ));
        let diff_sync = CheckoutDiffSync::start(repos.clone(), workspace.clone(), &device_id, edge);
        // Turn starts snapshot the checkout tree — the "Latest turn" diff base.
        let turn_diff = diff_sync.clone();
        sessions.set_turn_listener(Arc::new(move |chat_id, cwd| {
            let turn_diff = turn_diff.clone();
            Box::pin(async move {
                turn_diff.note_turn_start(&chat_id, &cwd).await;
            })
        }));
        let spaces_sync = SpacesSync::start(repos.clone(), workspace.clone(), &device_id);
        boot.mark("diff_spaces_sync");
        let managed_access =
            managed_access::AccountClient::new(account.clone(), profile.store_root())
                .map_err(|e| EngineError::Other(e.to_string()))?;
        let managed_host = managed_access::host::Owner::open(
            profile.store_root(),
            &device_id,
            managed_access.clone(),
        );
        let model_connections =
            model_connections::ModelConnections::new(data_dir.to_path_buf(), account.clone());
        let harness_models =
            harness_models::HarnessModels::new(model_connections.clone(), data_dir.join("harness"))
                .map(|models| {
                    models
                        .with_local(agent_accounts.clone(), Arc::downgrade(&registry))
                        .with_managed(
                            account.clone(),
                            profile.membership_id().map(|_| profile.org_id().to_owned()),
                        )
                })
                .map_err(|error| EngineError::Other(error.to_string()))?;
        boot.mark("managed_harness_models");
        #[cfg(unix)]
        registry.register(Arc::new(
            native_harness::NativeHarness::new(
                data_dir.to_path_buf(),
                device_id.clone(),
                harness_models.clone(),
                uploads.clone(),
            )
            .map_err(|error| EngineError::Other(error.to_string()))?,
        ));
        boot.mark("native_harness");
        // Hosted runtimes never launch commands configured on a user's computer.
        let plugins = plugins::Plugins::open(
            data_dir,
            account.clone(),
            cloud::configured_api_origin(),
            workspace.clone(),
            !profile.durable_command_commits(),
        )
        .map_err(|e| EngineError::Other(e.to_string()))?;
        boot.mark("plugins");
        {
            // A connector this computer enabled earlier comes back with the
            // engine, still bound to the account that enabled it.
            let plugins = plugins.clone();
            tokio::spawn(async move { plugins.resume_computer_bridge().await });
        }
        #[cfg(unix)]
        {
            // A chat synced into a checkout here tells the cloud where its
            // commands on this computer start.
            let plugins = plugins.clone();
            cloud::checkout_sync::set_reporter(move |account, workspace, chat| {
                let plugins = plugins.clone();
                tokio::spawn(async move {
                    let report = plugins.report_synced_checkout(&account, &workspace, &chat);
                    match tokio::time::timeout(std::time::Duration::from_secs(10), report).await {
                        Ok(Ok(())) => {}
                        Ok(Err(error)) => {
                            tracing::info!(%error, "checkout sync: folder not reported")
                        }
                        Err(_) => tracing::info!("checkout sync: folder report timed out"),
                    }
                });
            });
        }
        let plugins = if profile.scope() == WorkspaceScope::Synced
            || account.selected_workspace().as_deref() == Some(profile.org_id())
        {
            plugins.with_workspace_scope(profile.org_id(), profile.user_id())
        } else {
            plugins
        };
        let browser_access =
            browser_access::Owner::new(profile.store_root(), device_id.clone(), pairings.clone())
                .with_managed_authority(Arc::new(managed_host.control()));
        let relay_access = relay_access::Owner::new(
            profile.store_root().into(),
            device_id.clone(),
            pairings.clone(),
            browser_access.control().pairing_slots(),
        )
        .with_paired_state(
            browser_access.control().paired_sessions(),
            browser_access.control().advertised_routes(),
        );
        let direct_access = direct_access::Owner::new(
            profile.store_root().into(),
            device_id.clone(),
            pairings.clone(),
            &browser_access.control(),
        );
        direct_access
            .control()
            .set_other_routes(direct_access::OtherRoutes {
                relay: Some(relay_access.control()),
                browser: Some(browser_access.control()),
                managed: Some(managed_host.control()),
            });
        let usage = usage::Usage::local(profile.store_root().join("journals"));
        let pr_watches =
            pr_watch::PrWatches::open(profile.store_root(), workspace.clone(), doc_host.clone())?;
        pr_watches.start();
        pr_watches.follow_sessions(sessions.watch_sessions());
        boot.mark("access_pr_watches");
        let analytics = zuse_analytics::Analytics::open(data_dir);
        for (provider, models) in zuse_providers::analytics_model_catalogs() {
            analytics.register_vendor_models(provider, models);
        }
        workspace.set_analytics(analytics.clone());
        doc_host.set_analytics(analytics.clone());
        if !matches!(
            profile.scope(),
            WorkspaceScope::Local | WorkspaceScope::Development
        ) {
            analytics.set_account(Some(profile.user_id()));
        }
        if let Some(user) = account.status().user {
            analytics.set_account(Some(&user.id));
        }
        sessions.set_analytics(analytics.clone());
        analytics.capture("app opened", serde_json::json!({}));
        boot.mark("analytics");
        let memory_watchdog =
            memory_watchdog::MemoryWatchdog::start(sessions.clone(), doc_host.clone());
        let zapper_supervisor = zappers::ZapperSupervisor::start(
            zappers.clone(),
            sessions.clone(),
            workspace.clone(),
            doc_host.clone(),
            chat_runtime.clone(),
        );
        let pull_request_links = pull_request_links::PullRequestLinks::new(
            profile.store_root(),
            workspace.clone(),
            doc_host.clone(),
            chat_runtime.clone(),
            sessions.clone(),
            pr_watches.clone(),
        );
        let slack_links = slack_links::SlackLinks::new(
            profile.store_root(),
            zappers.clone(),
            workspace.clone(),
            doc_host.clone(),
            chat_runtime.clone(),
            sessions.clone(),
        );
        let core = Self {
            analytics,
            pr_watches,
            usage,
            relay_access,
            direct_access,
            browser_access,
            pairings,
            _zapper_supervisor: zapper_supervisor,
            _memory_watchdog: memory_watchdog,
            slack_links,
            pull_request_links,
            zappers,
            mcp_access,
            harness_models,
            model_connections,
            account: account.clone(),
            managed_access,
            managed_host,
            plugins,
            sessions,
            chat_runtime,
            doc_host,
            workspace,
            registry,
            repos,
            workspace_files,
            terminals,
            project_actions,
            automations,
            project_creation,
            previews,
            change_requests,
            github_launcher,
            diff_sync,
            spaces_sync,
            uploads,
            visuals: visuals::Visuals::default(),
            runtime_phones: std::sync::atomic::AtomicBool::new(false),
            simulators: zuse_simulator::Simulators::managed(
                profile.store_root().join("simulator-tools"),
            ),
            agent_accounts,
            harness_updates,
            device_id,
            local_import,
            workspace_scope: profile.scope(),
            workspace_account_profile: if account.selected_workspace().as_deref()
                == Some(profile.org_id())
            {
                Some((profile.user_id().to_owned(), profile.org_id().to_owned()))
            } else {
                None
            },
            desktop_import_profile: profile.store_root().to_path_buf(),
            auth: std::sync::Mutex::new(None),
            links: std::sync::Mutex::new(None),
            updater: std::sync::Mutex::new(None),
            updater_wake: std::sync::Mutex::new(None),
            cloud_mirror_reconcile: std::sync::Mutex::new(None),
            _instance_lock: lock,
            runtime_host_quiescent: Arc::new(std::sync::RwLock::new(None)),
        };
        if let Some(thread) = automation_thread {
            core.automations.set_hosted(thread);
        }
        core.automations.start();
        boot.mark("links_start");
        boot.finish();
        Ok(core)
    }

    pub fn workspace_scope(&self) -> WorkspaceScope {
        self.workspace_scope
    }

    /// Attach the auth service (before building the RPC service / relays).
    pub fn set_auth(&self, auth: Auth) {
        self.use_account_phones(
            cloud::identity::CloudIdentity::workspace(auth.clone())
                .with_account(Some(self.account.clone())),
        );
        self.automations.set_cloud_identity(
            cloud::identity::CloudIdentity::workspace(auth.clone())
                .with_account(Some(self.account.clone())),
        );
        if tokio::runtime::Handle::try_current().is_ok() {
            let mut task = self
                .cloud_mirror_reconcile
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(old) = task.take() {
                old.abort();
            }
            self.pull_request_links.attach(
                cloud::identity::CloudIdentity::workspace(auth.clone())
                    .with_account(Some(self.account.clone())),
            );
            *task = Some(cloud::start_mirror_reconciliation(
                cloud::identity::CloudIdentity::workspace(auth.clone())
                    .with_account(Some(self.account.clone())),
            ));
        }
        *self
            .auth
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(auth);
    }

    /// The attached auth service, or a lazily-created dev-mode one (in-process embeds
    /// that never wired WorkOS still answer AuthStatus honestly).
    pub fn auth(&self) -> Auth {
        let mut slot = self
            .auth
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        slot.get_or_insert_with(|| {
            let dev_user = std::env::var("ZUSE_EDGE_TOKEN")
                .ok()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| "dev-user".into());
            let mut config = AuthConfig::new("http://localhost:27640", std::env::temp_dir());
            config.dev_user_id = dev_user;
            Auth::new(config)
        })
        .clone()
    }

    /// Attach the peer link cache — enables `targetDeviceId` routing,
    /// [`Self::dial_device`], and the doc host's queued-attachment transfers.
    pub fn set_links(&self, links: Arc<zuse_rpc::LinkCache>) {
        self.zappers.set_peers(links.clone());
        self.doc_host.set_links(links.clone());
        *self
            .links
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(links);
    }

    pub fn links(&self) -> Option<Arc<zuse_rpc::LinkCache>> {
        self.links
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Attach the release checker (before building the RPC service).
    pub fn set_updater_wake(&self, handle: tokio::task::JoinHandle<()>) {
        *self
            .updater_wake
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(handle);
    }

    pub fn set_updater(&self, updater: zuse_update::Updater) {
        *self
            .updater
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(updater);
    }

    pub fn updater(&self) -> Option<zuse_update::Updater> {
        self.updater
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// A live RPC client to another device's engine through its relay DO (the router's
    /// dial seam). Cached per device; invalidated + re-dialed on failure.
    pub async fn dial_device(
        &self,
        device_id: &str,
    ) -> Result<Arc<zuse_rpc::RpcClient>, EngineError> {
        let links = self
            .links()
            .ok_or_else(|| EngineError::Other("peer links unavailable (offline)".into()))?;
        links
            .client(device_id)
            .await
            .map_err(|e| EngineError::Other(e.to_string()))
    }

    /// Start hosting our device room: serve the full RPC surface to relay clients and
    /// warm-open chat docs on nudges (§7 cold-chat command delivery). The token source
    /// re-reads auth on every (re)dial, so token refreshes take effect at reconnect.
    pub fn start_host_relay(&self, edge_url: &str) -> zuse_rpc::HostRelay {
        let auth = self.auth();
        let config =
            zuse_rpc::HostRelayConfig::new(edge_url, self.device_id.clone(), Arc::new(auth));
        let doc_host = self.doc_host.clone();
        let on_nudge: zuse_rpc::NudgeHandler = Arc::new(move |chat_id: String| {
            match doc_host.enqueue_wakeup(&chat_id) {
                Ok(()) => true,
                Err(err) => {
                    tracing::warn!(chat = %chat_id, %err, "nudge: durable admission failed; withholding ACK");
                    false
                }
            }
        });
        zuse_rpc::HostRelay::spawn(config, self.rpc_service(), on_nudge)
    }

    /// Managed tasks cannot borrow a configured desktop/guest GitHub account.
    pub fn require_github_launcher(&self) {
        self.github_launcher.require();
    }
    pub fn install_github_launcher(
        &self,
        path: PathBuf,
    ) -> Result<(), source_control::ChangeRequestError> {
        self.github_launcher.install(path)
    }
    pub fn rpc_service(&self) -> Arc<EngineRpc> {
        let mut rpc = EngineRpc::new(
            self.sessions.clone(),
            self.doc_host.clone(),
            self.workspace.clone(),
            self.registry.clone(),
            self.repos.clone(),
            self.workspace_files.clone(),
            self.terminals.clone(),
            self.project_actions.clone(),
            self.change_requests.clone(),
            self.diff_sync.clone(),
            self.uploads.clone(),
            self.agent_accounts.clone(),
            self.workspace_scope,
        )
        .with_analytics(self.analytics.clone())
        .with_pr_watches(self.pr_watches.clone())
        .with_automations(self.automations.clone())
        .with_project_creation(self.project_creation.clone())
        .with_github_launcher(self.github_launcher.clone())
        .with_usage(self.usage.clone())
        .with_desktop_import(self.desktop_import_profile.clone())
        .with_visuals(self.visuals.clone())
        .with_simulators(self.simulators.clone())
        .with_pairings(self.pairings.clone())
        .with_browser_access(self.browser_access.control())
        .with_relay_access(self.relay_access.control())
        .with_direct_access(self.direct_access.control())
        .with_zappers(self.zappers.clone())
        .with_mcp_access(self.mcp_access.clone())
        .with_model_connections(self.model_connections.clone())
        .with_model_api_keys(self.harness_models.api_keys())
        .with_account(self.account.clone(), self.plugins.clone())
        .with_workspace_account_profile(self.workspace_account_profile.clone())
        .with_managed_access(self.managed_access.clone())
        .with_managed_host(self.managed_host.control())
        .with_auth(self.auth())
        .with_slack_links(self.slack_links.clone())
        .with_pull_request_links(self.pull_request_links.clone())
        .with_previews(self.previews.clone())
        .with_harness_updates(self.harness_updates.clone());
        if let Some(links) = self.links() {
            rpc = rpc.with_links(links);
        }
        if let Some(updater) = self.updater() {
            rpc = rpc.with_updater(updater);
        }
        if let Some(importer) = self.local_import.clone() {
            rpc = rpc.with_local_import(importer);
        }
        Arc::new(rpc)
    }

    /// Revoke every account-scoped transport before any slower graceful
    /// draining. Connected sockets remain authorized by their handshake, so
    /// clearing credentials alone is not a security boundary.
    pub fn disconnect_edge(&self) {
        self.previews.stop();
        if let Some(links) = self.links() {
            links.disconnect_all();
        }
        self.doc_host.disconnect_edge();
        self.workspace.disconnect_edge();
    }

    /// Graceful teardown: settle live runs (streaming entries stamped `aborted`),
    /// kill live PTYs, stamp our workspace `lastSeenAt`, and flush every open doc
    /// snapshot.
    pub async fn shutdown(&self) {
        self.direct_access.begin_close();
        self.pr_watches.shutdown();
        self.automations.shutdown().await;
        self.managed_host.begin_close();
        self.browser_access.begin_close();
        self.relay_access.begin_close();
        self.pairings.close();
        if let Some(supervisor) = &self._zapper_supervisor {
            supervisor.stop();
        }
        // Freeze admission before any awaited cleanup: an Idle transition must
        // not release another queued command while credentials are draining.
        self.chat_runtime.pause_all();
        self.simulators.shutdown();
        // Stop cloud-chat commands while the account can still report how
        // they ended; the connector resumes on the next start.
        self.plugins.shutdown_computer_bridge().await;
        self.account.retire();
        self.slack_links.shutdown().await;
        self.pull_request_links.shutdown().await;
        self.project_creation.shutdown().await;
        let reconcile = self
            .cloud_mirror_reconcile
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        if let Some(mut task) = reconcile {
            task.stop().await;
        }
        // Admission is already closed on every transport. Drain them together
        // so slow connections share a grace period instead of stacking waits
        // ahead of session settlement and document persistence.
        tokio::join!(
            self.managed_host.close(),
            self.browser_access.close(),
            self.relay_access.close(),
            self.direct_access.close(),
        );
        self.chat_runtime.stop_runs().await;
        self.harness_models.shutdown().await;
        self.model_connections.retire().await;
        self.previews.shutdown().await;
        self.harness_updates.shutdown().await;
        self.visuals.shutdown();
        self.terminals.shutdown();
        self.agent_accounts.shutdown();
        self.change_requests.shutdown();
        // Cancel + await every worker that can reach Edge before flushing: a
        // replaced synced runtime must not keep polling releases or draining
        // the attachment outbox under the old identity after Local boots.
        let wake = self
            .updater_wake
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        if let Some(wake) = wake {
            wake.abort();
            let _ = wake.await;
        }
        let updater = self
            .updater
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        if let Some(updater) = updater {
            updater.shutdown().await;
        }
        self.diff_sync.shutdown().await;
        self.workspace_files.shutdown().await;
        self.spaces_sync.shutdown().await;
        self.chat_runtime.retire().await;
        self.workspace.shutdown();
        self.analytics.capture("app closed", serde_json::json!({}));
        self.analytics.shutdown().await;
    }
}

pub struct Engine {
    pub config: EngineConfig,
}

/// A fully assembled identity-scoped engine plus the relay handle whose lifetime
/// keeps this device reachable. Used by both the headless server and the headed
/// in-process engine so their production authentication paths cannot diverge.
pub struct EngineRuntime {
    core: EngineCore,
    host_relay: std::sync::Mutex<Option<zuse_rpc::HostRelay>>,
}

/// IPC-only lifecycle control owned by `zuse headless`. The regular
/// [`EngineRpc`] deliberately does not expose this method, so a viewport
/// attached to another headed process cannot shut down that process's engine.
struct HeadlessRpc {
    inner: Arc<dyn RpcService>,
    stop_tx: tokio::sync::mpsc::UnboundedSender<()>,
}

#[async_trait]
impl RpcService for HeadlessRpc {
    async fn handle(&self, method: &str, params: serde_json::Value) -> Result<RpcReply, RpcError> {
        if method != methods::STOP_ENGINE {
            return self.inner.handle(method, params).await;
        }

        let stop_tx = self.stop_tx.clone();
        // Let the unary success frame reach the client before `Engine::run`
        // aborts the IPC server and drains the runtime.
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(500)).await;
            let _ = stop_tx.send(());
        });
        RpcReply::value(&serde_json::json!({ "ok": true }))
    }
}

impl EngineRuntime {
    pub fn core(&self) -> &EngineCore {
        &self.core
    }

    pub fn workspace_scope(&self) -> WorkspaceScope {
        self.core.workspace_scope()
    }

    pub fn disconnect_edge(&self) {
        // Revoke remote reachability before graceful draining. Sessions may
        // need time to settle; no authenticated relay RPC may enter during
        // that window after sign-out.
        self.host_relay
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        self.core.disconnect_edge();
    }

    pub async fn shutdown(&self) {
        self.disconnect_edge();
        self.core.shutdown().await;
    }
}

impl Drop for EngineRuntime {
    fn drop(&mut self) {
        self.host_relay
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
    }
}

impl Engine {
    pub fn new(config: EngineConfig) -> Self {
        Self { config }
    }

    /// Resolve the shared dev/WorkOS auth configuration for headed and headless
    /// modes. A clean WorkOS boot deliberately avoids probing Edge: signed-out
    /// installations must be able to start locally without network access.
    pub async fn build_auth(config: &EngineConfig) -> Auth {
        let mut auth_config = AuthConfig::new(config.edge_url.clone(), config.data_dir.clone());
        auth_config.workos_client_id = config.workos_client_id.clone();
        if let Ok(base) = std::env::var("ZUSE_WORKOS_API_BASE")
            && !base.trim().is_empty()
        {
            auth_config.workos_api_base = base;
        }
        auth_config.callback_port = Some(
            std::env::var("ZUSE_CALLBACK_PORT")
                .ok()
                .and_then(|p| p.parse().ok())
                .unwrap_or(27641),
        );
        if let Some(token) = &config.edge_token {
            auth_config.dev_user_id = token.clone();
        }
        Auth::new(auth_config)
    }

    /// Capture the workspace boundary once, before refresh or sign-in can mutate auth.
    pub fn initial_workspace_scope(auth: &Auth) -> WorkspaceScope {
        if !auth.workos_enabled() {
            WorkspaceScope::Development
        } else if auth.loaded_workos_session() {
            WorkspaceScope::Synced
        } else {
            WorkspaceScope::Local
        }
    }

    /// The scope for `zuse serve`. It has no dev identity and no Edge token, so
    /// `Development` would only move a signed-out user's data from
    /// `profiles/local` to `orgs/dev-org/dev-user`. Keep that user on `Local`.
    pub fn serve_workspace_scope(auth: &Auth) -> WorkspaceScope {
        match Self::initial_workspace_scope(auth) {
            WorkspaceScope::Development => WorkspaceScope::Local,
            scope => scope,
        }
    }

    /// Resolve a profile for the captured scope. A synced session without an
    /// organization returns `None` until onboarding selects one; it never falls
    /// through to the local or development profile.
    pub fn resolve_profile(
        config: &EngineConfig,
        auth: &Auth,
        scope: WorkspaceScope,
    ) -> Result<Option<EngineProfile>, EngineError> {
        {
            let account = account::Account::shared(&config.data_dir)
                .map_err(|error| EngineError::Other(error.to_string()))?;
            if let (Some(user), Some(workspace)) =
                (account.status().user, account.selected_workspace())
            {
                // Legacy selections without an authoritative membership receipt
                // open an empty quarantine until selection validates membership.
                let membership = account
                    .selected_membership()
                    .unwrap_or_else(|| "unverified-selection".into());
                if scope == WorkspaceScope::Synced
                    && auth.state().org_id() == Some(workspace.as_str())
                    && auth
                        .state()
                        .user()
                        .is_some_and(|active| active.id == user.id)
                {
                    return Ok(Some(
                        EngineProfile::synced(&config.data_dir, &workspace, &user.id)
                            .with_membership_storage(&membership),
                    ));
                }
                return Ok(Some(
                    EngineProfile::account_workspace(&config.data_dir, &workspace, &user.id)
                        .with_membership_storage(&membership),
                ));
            }
        }
        Self::resolve_unselected_profile(config, auth, scope)
    }

    /// The profile for `scope` when no team workspace is selected: what the
    /// app opens as Personal.
    pub fn resolve_unselected_profile(
        config: &EngineConfig,
        auth: &Auth,
        scope: WorkspaceScope,
    ) -> Result<Option<EngineProfile>, EngineError> {
        match scope {
            WorkspaceScope::Local => EngineProfile::local(&config.data_dir).map(Some),
            WorkspaceScope::Development => {
                let dev_token_org = config
                    .edge_token
                    .as_deref()
                    .and_then(|token| token.split_once('@'))
                    .map(|(_, org)| org.to_string())
                    .filter(|org| !org.is_empty());
                let org_id = dev_token_org
                    .or(config.org_id.clone())
                    .unwrap_or_else(|| env_or("ZUSE_ORG_ID", DEFAULT_ORG_ID));
                let user_id = auth
                    .user_id()
                    .unwrap_or_else(|| env_or("ZUSE_USER_ID", DEFAULT_USER_ID));
                Ok(Some(EngineProfile::development(
                    &config.data_dir,
                    &org_id,
                    &user_id,
                )))
            }
            WorkspaceScope::Synced => {
                let state = auth.state();
                let Some(user) = state.user() else {
                    return Err(EngineError::Other(
                        "captured synced session no longer exposes its user identity".into(),
                    ));
                };
                let Some(org_id) = state.org_id() else {
                    return Ok(None);
                };
                Ok(Some(EngineProfile::synced(
                    &config.data_dir,
                    org_id,
                    &user.id,
                )))
            }
        }
    }

    /// Resolve the one-shot identity served before profile stores are available.
    pub fn engine_info(
        config: &EngineConfig,
        workspace_scope: WorkspaceScope,
    ) -> Result<EngineInfo, EngineError> {
        std::fs::create_dir_all(&config.data_dir)?;
        Ok(EngineInfo {
            profile_id: None,
            device_id: load_or_create_device_id(&config.data_dir)?,
            workspace_scope,
            cursor_sdk_version: Some(zuse_providers::CursorHarness::sdk_version().into()),
            capabilities: zuse_protocol::capabilities::current(),
        })
    }

    /// Open one already-resolved profile. Synced profiles always keep their
    /// Edge supervisors alive; temporary token or network failures are runtime
    /// states, not a reason to permanently assemble an offline engine.
    pub async fn assemble_runtime(
        config: &EngineConfig,
        auth: Auth,
        profile: EngineProfile,
    ) -> anyhow::Result<EngineRuntime> {
        Self::assemble_runtime_inner(config, auth, profile, None).await
    }

    /// Like [`Self::assemble_runtime`], but against an [`InstanceLock`] the
    /// caller already holds on the profile's device root (headed bootstrap
    /// acquires it before binding IPC).
    pub async fn assemble_runtime_with_lock(
        config: &EngineConfig,
        auth: Auth,
        profile: EngineProfile,
        lock: InstanceLock,
    ) -> anyhow::Result<EngineRuntime> {
        Self::assemble_runtime_inner(config, auth, profile, Some(Arc::new(lock))).await
    }

    pub(crate) async fn assemble_runtime_shared(
        config: &EngineConfig,
        auth: Auth,
        profile: EngineProfile,
        lock: Arc<InstanceLock>,
    ) -> anyhow::Result<EngineRuntime> {
        Self::assemble_runtime_inner(config, auth, profile, Some(lock)).await
    }
    async fn assemble_runtime_inner(
        config: &EngineConfig,
        auth: Auth,
        profile: EngineProfile,
        lock: Option<Arc<InstanceLock>>,
    ) -> anyhow::Result<EngineRuntime> {
        let mut boot = boot_timing::BootPhases::start("engine runtime");
        let edge_enabled = match profile.scope() {
            WorkspaceScope::Local => false,
            WorkspaceScope::Synced => {
                // Validate the persisted session in the BACKGROUND: the probe
                // still transitions auth to SignedOut on definitive revocation
                // (and warms the single-flight refresh every first dial waits
                // on), but assembly — and the viewport blocked on it — no
                // longer stalls on a WorkOS round trip that can take seconds
                // on a bad link. Everything shown at boot is local anyway.
                let auth_probe = auth.clone();
                tokio::spawn(async move {
                    let _ = auth_probe.access_token().await;
                });
                true
            }
            // Dev Auth always exposes `dev_user_id` as its synthetic access
            // token, including when WorkOS was merely disabled with
            // ZUSE_WORKOS_CLIENT_ID="". Only an explicitly configured,
            // non-empty bearer opts this runtime into Edge rooms and relays.
            WorkspaceScope::Development => config
                .edge_token
                .as_deref()
                .is_some_and(|token| !token.trim().is_empty()),
        };
        if edge_enabled {
            // OS network-path events (macOS NWPathMonitor): the instant the
            // path returns every parked reconnect backoff redials, and while
            // the OS says there is no path the dial loops park instead of
            // burning attempts. No-op on platforms without a monitor.
            zuse_sync::net_path::spawn_path_monitor();
        }
        let device_id = load_or_create_device_id(profile.device_root())?;
        let edge = edge_enabled.then(|| {
            EdgeConfig::new(config.edge_url.clone(), Arc::new(auth.clone())).with_device(device_id)
        });

        let preview_org = profile.org_id().to_string();
        let creator_private_previews = profile.chat_ownership().is_some();
        let core = match lock {
            Some(lock) => EngineCore::assemble_with_profile_shared(
                profile,
                Arc::new(default_registry()),
                config.default_harness,
                edge.clone(),
                lock,
            )?,
            None => EngineCore::assemble_with_profile(
                profile,
                Arc::new(default_registry()),
                config.default_harness,
                edge.clone(),
            )?,
        };
        core.set_auth(auth.clone());
        boot.mark("core");
        let preview_workspace = core.workspace.clone();
        let preview_device = core.device_id.clone();
        let projects = Arc::new(move || {
            preview_workspace
                .read_chats()
                .unwrap_or_default()
                .into_iter()
                .filter(|chat| chat.device_id == preview_device)
                .filter_map(|chat| chat.cwd.map(std::path::PathBuf::from))
                .collect()
        });
        let preview_signaling = edge_enabled.then(|| zuse_preview::signaling::Config {
            edge_url: config.edge_url.clone(),
            org_id: preview_org,
            tokens: Arc::new(auth.clone()),
            private_projects: creator_private_previews,
        });
        core.previews.start(projects, preview_signaling).await;
        boot.mark("previews_start");
        // Release checker: polls {edge}/releases hourly (wall clock); headless
        // installs with ZUSE_AUTO_UPDATE=1 apply + restart themselves — gated
        // on quiescence so a restart never lands under a live run or open PTY.
        // Spawned for every install: application updates must not depend on
        // workspace sync being enabled — the feed is the public release feed
        // (served without authentication), not an edge feature.
        let quiescent: zuse_update::QuiescentCheck = {
            let sessions = core.sessions.clone();
            let terminals = core.terminals.clone();
            let host = core.runtime_host_quiescent.clone();
            Arc::new(move || {
                !sessions.any_active()
                    && !terminals.any_open()
                    && host
                        .read()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .as_ref()
                        .is_none_or(|check| check())
            })
        };
        let updater = zuse_update::Updater::spawn_for_profile(
            config.edge_url.clone(),
            config.data_dir.clone(),
            Some(quiescent),
        );
        tokio::spawn(async {
            if let Err(error) = zuse_update::control::synchronize_bundled().await {
                tracing::warn!(%error,"bundled control update failed");
            }
        });
        if let Some(mut token_changes) = edge.as_ref().and_then(EdgeConfig::token_changes) {
            let updater_for_tokens = updater.clone();
            let wake = tokio::spawn(async move {
                while token_changes.changed().await.is_ok() {
                    updater_for_tokens.check_now();
                }
            });
            core.set_updater_wake(wake);
        }
        core.set_updater(updater);
        tracing::info!(device_id = %core.device_id, "engine core assembled");
        // Managed ACP adapters install in the background at boot (agents
        // whose CLI is present but whose adapter isn't yet), so a first chat
        // never waits on — or dies inside — an npm run.
        zuse_providers::acp::prewarm_managed_adapters();

        let host_relay = edge.as_ref().map(|edge| {
            let mut link_config =
                zuse_rpc::LinkCacheConfig::new(edge.url.clone(), Arc::new(auth.clone()));
            // Registry-dark dial gate: devices with no recent presence fail
            // fast with zero dials; presence returning un-parks them (the
            // peer-alive hook below clears any cooldown at the same moment).
            let workspace_for_liveness = core.workspace.clone();
            link_config.liveness = Some(Arc::new(move |device_id: &str| {
                workspace_for_liveness.peer_liveness(device_id)
            }));
            let links = zuse_rpc::LinkCache::new(link_config);
            let links_for_presence = links.clone();
            let mcp_access = core.mcp_access.clone();
            core.workspace
                .set_peer_alive_hook(Arc::new(move |device_id: &str| {
                    links_for_presence.reset_cooldown(device_id);
                    // Revocations it missed while away reach it before anything else.
                    if mcp_access.has_pending(device_id)
                        && let Ok(runtime) = tokio::runtime::Handle::try_current()
                    {
                        let (access, links, device) = (
                            mcp_access.clone(),
                            links_for_presence.clone(),
                            device_id.to_owned(),
                        );
                        runtime.spawn(async move {
                            let _ = access.deliver_pending(&links, &device).await;
                        });
                    }
                }));
            core.set_links(links);
            core.start_host_relay(&edge.url)
        });

        boot.mark("updater_relay");
        boot.finish();
        Ok(EngineRuntime {
            core,
            host_relay: std::sync::Mutex::new(host_relay),
        })
    }

    /// Run until ctrl-c: auth (dev or WorkOS), sessions engine + doc host + command
    /// executor, IPC server, and — when edge+auth are ready — the device-room host
    /// relay + peer link cache (targetDeviceId routing).
    pub async fn run(self) -> anyhow::Result<()> {
        let config = self.config;
        tracing::info!(data_dir = %config.data_dir.display(), "engine starting");

        std::fs::create_dir_all(&config.data_dir)?;
        let auth = Self::build_auth(&config).await;
        let mut auth_state = auth.watch_state();
        let workspace_scope = Self::initial_workspace_scope(&auth);
        let mut profile = Self::resolve_profile(&config, &auth, workspace_scope)?;
        let _refresh_loop = auth.spawn_refresh_loop();

        // A captured cloud session without an organization must finish onboarding
        // before its profile can open. A clean signed-out install is local and never
        // enters the terminal sign-in flow.
        if workspace_scope == WorkspaceScope::Synced && profile.is_none() {
            terminal_sign_in(&auth, TerminalSignIn::detect(false)).await?;
            profile = Self::resolve_profile(&config, &auth, workspace_scope)?;
        }
        let profile = profile
            .ok_or_else(|| EngineError::Other("synced workspace profile is not ready".into()))?;

        let runtime = Self::assemble_runtime(&config, auth.clone(), profile).await?;
        // The desktop app or `zuse update` may install a newer binary under
        // a running service; restart into it once no run or terminal is live.
        if let Some(updater) = runtime.core().updater() {
            updater.restart_when_superseded();
        }

        // A daemon exists to serve this port, so a bind failure is fatal here —
        // unlike the headed app, which can still work over its in-process
        // transport (see `serve_ipc`).
        let host = runtime_host::NativeRuntimeHost::new(config.clone(), auth, runtime).await?;
        let (stop_tx, mut stop_rx) = tokio::sync::mpsc::unbounded_channel();
        let service: Arc<dyn RpcService> = Arc::new(HeadlessRpc {
            inner: host.clone(),
            stop_tx,
        });
        let server = serve_ipc(config.ipc_port, service).await?;
        tokio::select! {
            result = shutdown_signal() => result?,
            requested = stop_rx.recv() => {
                if requested.is_some() {
                    tracing::info!("headless shutdown requested over IPC");
                }
            }
            _ = wait_for_signed_out(&mut auth_state), if workspace_scope == WorkspaceScope::Synced => {
                // Edge transports observe the same auth signal and close at
                // once. Leave a brief reply window for a SignOut RPC before
                // the localhost server itself is aborted.
                tracing::info!("headless authentication revoked; stopping workspace host");
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            }
        }
        tracing::info!("shutting down");
        server.abort();
        host.shutdown().await;
        Ok(())
    }
}

async fn wait_for_signed_out(state: &mut tokio::sync::watch::Receiver<AuthState>) {
    loop {
        if matches!(&*state.borrow(), AuthState::SignedOut) {
            return;
        }
        if state.changed().await.is_err() {
            return;
        }
    }
}

/// Ctrl-C or SIGTERM. systemd/launchd stop (and the auto-updater's service
/// restart) deliver SIGTERM — without catching it the daemon dies mid-write
/// and every stop takes the crash-recovery path instead of the graceful drain.
async fn shutdown_signal() -> std::io::Result<()> {
    #[cfg(unix)]
    {
        let mut sigterm =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
        tokio::select! {
            result = tokio::signal::ctrl_c() => result,
            _ = sigterm.recv() => Ok(()),
        }
    }
    #[cfg(not(unix))]
    {
        tokio::signal::ctrl_c().await
    }
}

/// Serve the typed RPC on the localhost IPC port.
///
/// Both engines call this: the headless daemon, and the headed app's embedded
/// engine. That second case is the point — an embedded engine that keeps the
/// port to itself forces anyone wanting a second viewport (the terminal app) to
/// stop the desktop app, start a daemon, and start it again in the right order.
/// Serving here means any viewport can just attach.
///
/// Localhost only, exactly as before: this widens *which process* can serve the
/// port, not who can reach it.
pub async fn serve_ipc(
    port: u16,
    service: std::sync::Arc<dyn zuse_rpc::RpcService>,
) -> std::io::Result<tokio::task::JoinHandle<()>> {
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", port)).await?;
    tracing::info!(port, "IPC server listening");
    Ok(tokio::spawn(zuse_rpc::serve_ws_listener(listener, service)))
}

/// Block until the WorkOS session is signed in AND org-scoped. On a TTY with a
/// local browser ([`TerminalSignIn::Browser`]), open the AuthKit page and wait for
/// its redirect to the loopback callback; otherwise (or when the loopback cannot
/// bind or no browser opens) print the headless paste-code URL and read the pasted
/// `state.code` from stdin. Then run workspace onboarding (create / auto-join /
/// numbered picker). Off a TTY this errors immediately — a daemon under
/// systemd/launchd must load the session that `zuse login` persisted, never wait
/// on a prompt nobody can see.
pub async fn terminal_sign_in(auth: &Auth, route: TerminalSignIn) -> Result<(), EngineError> {
    use std::io::IsTerminal;
    let interactive = std::io::stdin().is_terminal();
    let mut state_rx = auth.watch_state();
    let mut sign_in_started = false;
    let mut stdin_reader: Option<tokio::task::JoinHandle<()>> = None;
    let mut org_reader: Option<tokio::task::JoinHandle<()>> = None;
    loop {
        let state = state_rx.borrow().clone();
        match state {
            AuthState::SignedIn { user, org_id } => {
                tracing::info!(email = %user.email, org = org_id.as_deref().unwrap_or("<none>"),
                    "auth: session ready");
                break;
            }
            AuthState::NeedsOrganization { user } => {
                if !interactive {
                    // No reader tasks have been spawned on this path (both spawns
                    // are TTY-gated), so an early return leaks nothing.
                    return Err(EngineError::Other(format!(
                        "signed in as {} but no workspace is selected — run `zuse login` on this machine to pick one",
                        user.email
                    )));
                }
                if org_reader.is_none() {
                    // Workspace onboarding on the TTY (old zuse's
                    // `backend login` flow): create if none, auto-join a
                    // single membership, numbered picker otherwise.
                    println!("Signed in as {}.", user.email);
                    org_reader = Some(tokio::spawn(run_org_onboarding(auth.clone())));
                }
            }
            AuthState::SignedOut => {
                if !interactive {
                    return Err(EngineError::Other(
                        "not signed in — run `zuse login` on this machine first".into(),
                    ));
                }
                if !sign_in_started {
                    sign_in_started = true;
                    let browser = match route {
                        TerminalSignIn::Browser => {
                            auth.start_browser_sign_in(crate::auth::open_browser).await
                        }
                        TerminalSignIn::PasteCode => None,
                    };
                    if let Some(url) = browser {
                        println!(
                            "Opened your browser to sign in to Zuse. If it did not open, visit:\n\n  {url}\n"
                        );
                        println!(
                            "Waiting for the browser to finish… (no browser here? rerun `zuse login --no-browser`)"
                        );
                        // Completion arrives on `state_rx` from the loopback callback.
                    } else {
                        let url = auth.start_headless_sign_in();
                        println!("Sign in to Zuse:\n\n  {url}\n");
                        println!("Then paste the code shown in the browser here and press enter.");
                        let auth = auth.clone();
                        stdin_reader = Some(tokio::spawn(async move {
                            loop {
                                let Some(line) = read_stdin_line().await else {
                                    return;
                                };
                                let pasted = line.trim();
                                if pasted.is_empty() {
                                    continue;
                                }
                                match auth.complete_sign_in(pasted).await {
                                    Ok(()) => return,
                                    Err(err) => println!("Sign-in failed: {err}"),
                                }
                            }
                        }));
                    }
                }
            }
        }
        if state_rx.changed().await.is_err() {
            break;
        }
    }
    if let Some(reader) = stdin_reader {
        reader.abort();
    }
    if let Some(reader) = org_reader {
        reader.abort();
    }
    Ok(())
}

/// One line from stdin (blocking read off the runtime). `None` = stdin closed.
async fn read_stdin_line() -> Option<String> {
    tokio::task::spawn_blocking(|| {
        let mut line = String::new();
        match std::io::stdin().read_line(&mut line) {
            Ok(0) | Err(_) => None, // EOF / error
            Ok(_) => Some(line),
        }
    })
    .await
    .ok()
    .flatten()
}

/// TTY workspace onboarding for an org-less session (ports old zuse's
/// `backend login` flow): no memberships → prompt a name and create; exactly
/// one → auto-join; several → numbered picker. Success flips the auth state to
/// `SignedIn`, which ends [`wait_for_sign_in`]'s wait (and aborts this task).
async fn run_org_onboarding(auth: Auth) {
    let orgs = match auth.list_orgs().await {
        Ok(orgs) => orgs,
        Err(err) => {
            println!(
                "Could not list workspaces ({err}) — create or select one from the Zuse UI to continue."
            );
            return;
        }
    };
    match orgs.len() {
        0 => {
            println!("No workspaces yet — name your new workspace and press enter:");
            loop {
                let Some(line) = read_stdin_line().await else {
                    return;
                };
                let name = line.trim();
                if name.is_empty() {
                    continue;
                }
                match auth.create_org(name).await {
                    Ok(()) => return,
                    Err(err) => println!("Creating workspace failed: {err}"),
                }
            }
        }
        1 => {
            let only = &orgs[0];
            println!("Joining workspace \"{}\"…", only.name);
            if let Err(err) = auth.select_org(&only.organization_id).await {
                println!("Joining workspace failed: {err}");
            }
        }
        _ => {
            println!("\nYour workspaces:");
            for (index, org) in orgs.iter().enumerate() {
                println!("  {}. {}", index + 1, org.name);
            }
            println!("Pick a workspace [1-{}]:", orgs.len());
            loop {
                let Some(line) = read_stdin_line().await else {
                    return;
                };
                let choice = line
                    .trim()
                    .parse::<usize>()
                    .ok()
                    .and_then(|n| n.checked_sub(1))
                    .and_then(|index| orgs.get(index));
                let Some(org) = choice else {
                    println!("Pick a workspace [1-{}]:", orgs.len());
                    continue;
                };
                match auth.select_org(&org.organization_id).await {
                    Ok(()) => return,
                    Err(err) => println!("Joining workspace failed: {err}"),
                }
            }
        }
    }
}

/// Best-effort human name for this device's registry row.
fn local_device_name(device_id: &str) -> String {
    select_local_device_name(
        [
            std::env::var("ZUSE_DEVICE_NAME").ok(),
            native_friendly_device_name(),
            std::env::var("HOSTNAME").ok(),
            gethostname::gethostname().into_string().ok(),
            std::fs::read_to_string("/etc/hostname").ok(),
        ],
        device_id,
        std::env::consts::OS,
    )
}

fn select_local_device_name(
    candidates: impl IntoIterator<Item = Option<String>>,
    device_id: &str,
    platform: &str,
) -> String {
    candidates
        .into_iter()
        .flatten()
        .map(|name| name.trim().to_string())
        .find(|name| !name.is_empty())
        .unwrap_or_else(|| {
            let platform = match platform {
                "macos" => "macOS",
                "windows" => "Windows",
                "linux" => "Linux",
                _ => "Local",
            };
            let short_id: String = device_id.chars().take(8).collect();
            format!("{platform} device {short_id}")
        })
}

#[cfg(target_os = "macos")]
fn native_friendly_device_name() -> Option<String> {
    let output = std::process::Command::new("/usr/sbin/scutil")
        .args(["--get", "ComputerName"])
        .output()
        .ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).into_owned())
}

#[cfg(not(target_os = "macos"))]
fn native_friendly_device_name() -> Option<String> {
    #[cfg(target_os = "windows")]
    return std::env::var("COMPUTERNAME").ok();

    #[cfg(not(target_os = "windows"))]
    None
}

/// Trimmed env var or the given default.
fn env_or(key: &str, default: &str) -> String {
    std::env::var(key)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| default.to_string())
}

/// Stable per-installation device id, persisted at `{data_dir}/device-id`.
fn load_or_create_device_id(data_dir: &Path) -> Result<String, EngineError> {
    std::fs::create_dir_all(data_dir)?;
    // EngineInfo is resolved before the lifetime InstanceLock is acquired, so
    // identity creation and legacy repair need their own short critical section.
    // The OS releases this lock after a crash; unlike a create_new lockfile it
    // cannot strand an installation permanently.
    let _identity_lock = DeviceIdentityLock::acquire(data_dir)?;
    let path = data_dir.join("device-id");
    let recovering_empty = match std::fs::read_to_string(&path) {
        Ok(id) if !id.trim().is_empty() => return Ok(id.trim().to_string()),
        // Older releases used truncate+write. A crash between those operations
        // left a zero-byte file that is safe to replace with a fresh identity.
        Ok(_) => true,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => false,
        Err(err) => return Err(err.into()),
    };

    let id = new_id();
    let temp_path = data_dir.join(format!(
        ".device-id.tmp-{}-{}",
        std::process::id(),
        new_id()
    ));
    let write_result = (|| -> Result<(), EngineError> {
        let mut temp = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp_path)?;
        temp.write_all(id.as_bytes())?;
        temp.sync_all()?;
        Ok(())
    })();
    if let Err(err) = write_result {
        let _ = std::fs::remove_file(&temp_path);
        return Err(err);
    }

    // Fresh installs use create-if-absent. Legacy empty files need an atomic
    // same-directory replacement on Unix; the Windows fallback runs under the
    // identity lock and remains recoverable if interrupted.
    let publish_result = if recovering_empty {
        match std::fs::read_to_string(&path) {
            Ok(id) if !id.trim().is_empty() => {
                let _ = std::fs::remove_file(&temp_path);
                return Ok(id.trim().to_string());
            }
            Ok(_) => replace_empty_device_id(&temp_path, &path),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                std::fs::hard_link(&temp_path, &path)
            }
            Err(err) => Err(err),
        }
    } else {
        std::fs::hard_link(&temp_path, &path)
    };
    let _ = std::fs::remove_file(&temp_path);
    match publish_result {
        Ok(()) => Ok(id),
        Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
            let winner = std::fs::read_to_string(&path)?;
            if winner.trim().is_empty() {
                Err(EngineError::Other(format!(
                    "invalid device identity {}: file is empty",
                    path.display()
                )))
            } else {
                Ok(winner.trim().to_string())
            }
        }
        Err(err) => Err(err.into()),
    }
}

struct DeviceIdentityLock {
    _file: std::fs::File,
}

impl DeviceIdentityLock {
    fn acquire(data_dir: &Path) -> Result<Self, EngineError> {
        let path = data_dir.join("device-id.lock");
        let mut options = std::fs::OpenOptions::new();
        options.read(true).write(true).create(true).truncate(false);

        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            options.share_mode(0);
            let mut retries = 200;
            let file = loop {
                match options.open(&path) {
                    Ok(file) => break file,
                    // share_mode(0) means a concurrent holder fails the open
                    // with ERROR_SHARING_VIOLATION (raw os error 32), which
                    // Rust maps to ErrorKind::Uncategorized, not
                    // PermissionDenied. Retry through both.
                    Err(err)
                        if (err.raw_os_error()
                            == Some(
                                windows_sys::Win32::Foundation::ERROR_SHARING_VIOLATION as i32,
                            )
                            || err.kind() == std::io::ErrorKind::PermissionDenied)
                            && retries > 0 =>
                    {
                        retries -= 1;
                        std::thread::sleep(std::time::Duration::from_millis(5));
                    }
                    Err(err) => return Err(err.into()),
                }
            };
            return Ok(Self { _file: file });
        }

        #[cfg(not(windows))]
        let file = options.open(&path)?;

        #[cfg(unix)]
        {
            use std::os::unix::io::AsRawFd;
            loop {
                if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX) } == 0 {
                    break;
                }
                let err = std::io::Error::last_os_error();
                if err.raw_os_error() != Some(libc::EINTR) {
                    return Err(err.into());
                }
            }
        }

        #[cfg(not(windows))]
        Ok(Self { _file: file })
    }
}

fn replace_empty_device_id(temp_path: &Path, path: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        std::fs::rename(temp_path, path)
    }
    #[cfg(not(unix))]
    {
        match std::fs::remove_file(path) {
            Ok(()) => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => return Err(err),
        }
        std::fs::hard_link(temp_path, path)
    }
}

pub mod cloud;
pub mod cloud_phones;
pub mod cloud_ssh;
pub mod computer_bridge;
