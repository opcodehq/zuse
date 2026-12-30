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
/// The cloud server's origin, as the engine resolves it from the environment.
pub fn cloud_origin() -> String {
    api_origins::from_env().cloud
}

pub fn runtime() -> std::io::Result<tokio::runtime::Runtime> {
    let workers = std::thread::available_parallelism()
        .map(|n| n.get().clamp(2, 6))
        .unwrap_or(4);
    // Cap the blocking pool and retire idle threads quickly: Tokio's default
    // limit (512) paired with 16 MiB stacks and macOS mimalloc thread arenas
    // kept 140+ idle blocking threads and hundreds of MiB alive after boot.
    // Never wait for a lock or a queue on one of these threads: waiters count
    // against the cap and can stall the whole engine.
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(workers)
        .max_blocking_threads(32)
        .thread_keep_alive(std::time::Duration::from_secs(5))
        .thread_stack_size(WORKER_STACK_BYTES)
        .enable_all()
        .build()?;
    runtime.spawn(blocking_watch::run());
    Ok(runtime)
}
use zuse_rpc::{RpcError, RpcReply, RpcService, methods};

use zuse_sync::DocsStore;

pub mod account;
pub mod agent_accounts;
mod api_origins;
pub mod archives;
pub mod auth;
pub mod automations;
mod blocking_watch;
pub mod boot_timing;
mod branch_base;
mod branch_graph;
pub mod browser_access;
mod change_request_store;
pub mod change_requests;
pub mod chat2_host;
pub mod chat_runtime;
mod chat_search;
pub use chat_runtime::{ChatRuntime, ParkedExecution};
pub mod chat_commands;
mod chat_persistence;
mod code_reviews;
pub mod desktop_import;
pub mod desktop_shutdown;
pub mod diff_sync;
pub mod direct_access;
pub mod doc_host;
pub mod doctor;
pub mod execution;
pub mod execution_progress;
pub mod local_mcp;
pub mod machine_resources;
mod mcp_apps;
mod memory_watchdog;
pub mod model_prefs;
mod picker_labels;
pub mod runtime_host;
pub mod ssh_access;
pub mod tailscale_access;
pub(crate) mod workspace_authority;
mod workspace_models;
pub use cloud::hosted as hosted_cloud;
mod dictation;
mod external_chats;
mod fs_watch;
mod git_defaults;
mod git_fetch;
mod git_text;
mod git_workspace;
pub mod handoff_sessions;
pub mod harness_updates;
pub(crate) mod home_index;
mod http_error;
pub mod instance_lock;
pub mod managed_access;
pub mod relay_access;
pub use dictation::host as speech_host;
pub use zuse_harness::processes::supervisor as command_host;
mod acp_catalog;
pub mod github_graphql;
pub mod github_http;
pub mod github_skills;
mod harness_api;
pub(crate) mod harness_endpoints;
mod harness_local;
mod harness_managed;
pub mod harness_models;
pub(crate) mod harness_vendors;
pub mod interns;
mod keep_awake;
mod model_catalogs;
pub mod model_connections;
#[cfg(unix)]
mod native_harness;
mod native_recovery;
mod pasted_keys;
pub mod permission_rules;
mod personal_migration;
pub mod phone_progress;
pub mod phone_widgets;
mod plugin_callback;
pub mod plugins;
pub mod pr_watch;
pub mod profile;
pub mod project_actions;
pub mod project_creation;
pub mod pull_request_links;
pub mod registry;
pub mod repos;
mod rewind;
pub mod rpc;
pub mod run_journal;
mod running;
mod secret_broker;
pub mod sessions;
pub mod shared_chats;
pub mod shutdown;
#[cfg(test)]
mod signed_in_execution_tests;
pub mod slack_links;
pub mod source_control;
mod source_control_refresh;
pub mod spaces;
mod submit;
pub mod t3_import;
pub mod telemetry;
pub mod terminals;
mod text_generation;
pub mod titles;
mod transcript_history;
pub mod uploads;
pub mod usage;
mod visuals;
pub mod voice;
pub mod website;
pub mod workspace_files;
pub mod workspace_folders;
pub mod workspace_host;
pub mod workspace_search;
mod worktree_settings;

pub use agent_accounts::{AgentAccounts, AgentAccountsConfig};
pub use auth::{Auth, AuthConfig, AuthState, AuthUser};
pub use change_requests::{ChangeRequestCacheKey, CheckoutChangeRequests};
pub use diff_sync::{
    CheckoutDiffSync, DiffFileTextPair, DiffSidecar, DiffSnapshot, TreeSnapshot, TurnSnapshot,
    capture_commit_diff, capture_diff, capture_diff_against, capture_turn_diff,
    discard_working_tree, merge_base, read_diff_file_text, snapshot_tree, working_diff_base,
};
pub use doc_host::{ChatDocHandle, DocHost, DocHostConfig, EdgeConfig};
pub use instance_lock::InstanceLock;
pub use profile::{EngineProfile, ProfileWorkspace};
pub use project_actions::ProjectActionsStore;
pub use registry::{HarnessDescriptor, HarnessRegistry, default_registry};
pub use repos::{CheckoutIdentity, Repos, worktree_branch_from_title};
pub use rpc::EngineRpc;
pub use run_journal::{JournalError, RunJournal};
pub use sessions::{BackgroundWork, JournaledEvent, Runs, SessionsEngine, SteerOutcome};
pub use source_control::{
    BranchHeadContext, ChangeRequestError, ChangeRequestProvider, ChangeRequestResolution,
    ChangeRequestResolver, CheckoutChangeRequestLookup, CheckoutSourceContext, GitHubCli,
    GitRemote, parse_git_remote,
};
pub use spaces::SpacesSync;
pub use terminals::Terminals;
pub use text_generation::TextGenerator;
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

/// How long quitting waits for the user's own collector.
const TELEMETRY_PATIENCE: std::time::Duration = std::time::Duration::from_secs(2);

/// The assembled engine core — also constructible without the IPC server for tests
/// and the in-process (headed) mode.
pub struct EngineCore {
    pub analytics: zuse_analytics::Analytics,
    telemetry: telemetry::Telemetry,
    _telemetry_usage: tokio_util::task::AbortOnDropHandle<()>,
    pub pairings: zuse_remote::authority::Authority,
    pub browser_access: browser_access::Owner,
    pub relay_access: relay_access::Owner,
    pub direct_access: direct_access::Owner,
    pub tailscale_access: tailscale_access::Owner,
    pub interns: interns::Interns,
    texts: TextGenerator,
    mcp_access: rpc::mcp_access::Access,
    submit: submit::Shared,
    _intern_supervisor: Option<interns::InternSupervisor>,
    _memory_watchdog: Option<memory_watchdog::MemoryWatchdog>,
    slack_links: slack_links::SlackLinks,
    pull_request_links: pull_request_links::PullRequestLinks,
    phone_progress: phone_progress::PhoneProgress,
    phone_widgets: phone_widgets::PhoneWidgets,
    shared_chats: shared_chats::SharedChats,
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
    archives: archives::Archives,
    /// Absent on cloud computers: the cloud decides when they sleep.
    keep_awake: Option<keep_awake::KeepAwake>,
    /// Absent on cloud computers.
    chat_search: Option<chat_search::ChatSearch>,
    pub pr_watches: pr_watch::PrWatches,
    pub pull_request_work: source_control::pull_request_flows::PullRequestWork,
    pub pull_request_reviews: source_control::pull_request_review::PullRequestReviews,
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
    pasted_keys: Arc<pasted_keys::PastedKeys>,
    visuals: visuals::Visuals,
    /// Keeps the device's review service open between requests.
    _code_reviews: code_reviews::CodeReviews,
    simulators: zuse_simulator::Simulators,
    /// Shared by every [`Self::rpc_service`]: one call opens a tunnel, later
    /// ones write to it.
    port_tunnels: zuse_preview::tunnel::Tunnels,
    /// Set on cloud computers: phones use the runtime credential, never a sign-in.
    runtime_phones: std::sync::atomic::AtomicBool,
    pub agent_accounts: AgentAccounts,
    pub harness_updates: harness_updates::HarnessUpdateCoordinator,
    speech: dictation::OnDevice,
    pub device_id: String,
    workspace_scope: WorkspaceScope,
    /// The selection this runtime's folder answers (see [`EngineProfile::selection`]).
    profile_selection: Option<(String, String)>,
    workspace_account_profile: Option<(String, String)>,
    desktop_import_profile: PathBuf,
    _website_desktop: Arc<website::Desktop>,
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
    /// Open the local workspace under `data_dir`, wire sessions ⇄ doc host ⇄
    /// workspace host, and recover stale journals from a previous crash. Use
    /// [`Self::assemble_with_profile`] to open another workspace.
    pub fn assemble(
        data_dir: &Path,
        registry: Arc<HarnessRegistry>,
        default_harness: HarnessId,
        edge: Option<EdgeConfig>,
    ) -> Result<Self, EngineError> {
        let profile = EngineProfile::local(data_dir)?;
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
        let search_store = store.clone();
        let submit = submit::Shared::new(store.clone(), data_dir.join("outbox"));
        let interns = interns::Interns::open(profile.store_root(), &device_id)
            .map_err(|e| EngineError::Other(e.to_string()))?;
        if let Some(thread) = automation_thread {
            interns.set_hosted(thread);
        }
        let mcp_access = rpc::mcp_access::Access::open(profile.store_root())
            .map_err(|e| EngineError::Other(e.to_string()))?;
        let journal = Arc::new(RunJournal::open(profile.store_root().join("journals"))?);
        boot.mark("interns_journals");
        let sessions = SessionsEngine::new(device_id.clone(), journal, registry.clone());
        if profile.preparation_pending() {
            sessions.require_preparation();
        }
        sessions.set_interns(interns.clone());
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
        let workspace = WorkspaceHost::open_owned_with_sidebar_readiness(
            store,
            WorkspaceHostConfig {
                device_id: device_id.clone(),
                device_name: local_device_name(&device_id),
                platform: std::env::consts::OS.to_string(),
                org_id: profile.org_id().to_string(),
                user_id: profile.user_id().to_string(),
                // Workspace data stays on this computer unless a caller
                // attaches an edge itself (tests of the sync transport).
                local_only: edge.is_none(),
                edge: edge.clone(),
            },
            false,
            profile.chat_ownership(),
        )?;
        boot.mark("workspace");
        workspace.set_interns(interns.clone());
        interns.set_projects(workspace.space_lookup());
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
        // A cloud computer holds a few chats for one thread and is billed by
        // the minute; its chats are searched from no palette yet.
        let chat_search = (!profile.durable_command_commits()).then(|| {
            chat_search::ChatSearch::start(
                &search_store,
                profile.store_root(),
                workspace.watch_chats(),
                &device_id,
            )
        });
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
        if let Some(thread) = automation_thread {
            automations.set_hosted(thread);
        }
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
        let limited_accounts = agent_accounts.clone();
        sessions.set_usage_limit_observer(Arc::new(move |harness, request, window, resets_at| {
            limited_accounts.note_usage_limit(harness, request, window, resets_at);
        }));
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
        // Organization workspaces admit each run against the member's
        // current membership.
        let execution_workspace = profile
            .workspace()
            .organization_id()
            .filter(|_| !profile.durable_command_commits())
            .map(|org| (org.to_owned(), profile.user_id().to_owned()));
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
        let texts = TextGenerator::new(registry.clone(), account.clone());
        sessions.set_titles(TitleGenerator::new(
            workspace.clone(),
            texts.clone(),
            repos.clone(),
        ));
        let diff_sync = CheckoutDiffSync::start(repos.clone(), workspace.clone(), &device_id, edge);
        // Shared with the RPC service, so its watchers hear of upkeep's changes.
        let archives = archives::Archives::new(repos.data_dir());
        archives.start_upkeep(
            workspace.clone(),
            device_id.to_string(),
            sessions.clone(),
            diff_sync.stopped(),
        );
        // Turn starts snapshot the checkout tree — the "Latest turn" diff base.
        let turn_diff = diff_sync.clone();
        sessions.set_turn_listener(Arc::new(move |chat_id, message_id, cwd| {
            let turn_diff = turn_diff.clone();
            Box::pin(async move {
                turn_diff.note_turn_start(&chat_id, &message_id, &cwd).await;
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
                .map(|models| models.with_local(agent_accounts.clone(), Arc::downgrade(&registry)))
                .map_err(|error| EngineError::Other(error.to_string()))?;
        boot.mark("managed_harness_models");
        #[cfg(unix)]
        registry.register(Arc::new(
            native_harness::NativeHarness::new(
                data_dir.to_path_buf(),
                device_id.clone(),
                harness_models.clone(),
                uploads.clone(),
                interns.clone(),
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
        let plugins = match profile.workspace().organization_id() {
            Some(org) => plugins.with_workspace_scope(org, profile.user_id()),
            None => plugins,
        };
        let browser_access =
            browser_access::Owner::new(profile.store_root(), device_id.clone(), pairings.clone())
                .with_managed_authority(Arc::new(managed_host.control()));
        managed_host
            .control()
            .set_advertised_routes(browser_access.control().advertised_routes().subscribe());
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
        let tailscale_access =
            tailscale_access::Owner::new(profile.store_root().into(), device_id.clone());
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
                tailscale: Some(tailscale_access.control()),
            });
        let usage = usage::Usage::local(profile.store_root().join("journals"));
        let pr_watches =
            pr_watch::PrWatches::open(profile.store_root(), workspace.clone(), doc_host.clone())?;
        pr_watches.start();
        pr_watches.follow_sessions(sessions.watch_sessions());
        let github = pr_watches
            .github()
            .unwrap_or_default()
            .with_launcher(github_launcher.clone());
        let pull_request_work = source_control::pull_request_flows::PullRequestWork::open(
            profile.store_root(),
            workspace.clone(),
            doc_host.clone(),
            repos.clone(),
            pr_watches.clone(),
            github.clone(),
        )?;
        pull_request_work.start();
        let pull_request_reviews = source_control::pull_request_review::PullRequestReviews::open(
            profile.store_root(),
            github,
        )?;
        boot.mark("access_pr_watches");
        let analytics = zuse_analytics::Analytics::open(data_dir);
        for (provider, models) in zuse_providers::analytics_model_catalogs() {
            analytics.register_vendor_models(provider, models);
        }
        workspace.set_analytics(analytics.clone());
        doc_host.set_analytics(analytics.clone());
        if let Some(user) = account.status().user {
            analytics.set_account(Some(&user.id));
        }
        sessions.set_analytics(analytics.clone());
        analytics.capture("app opened", serde_json::json!({}));
        boot.mark("analytics");
        // Nothing wakes or bills a cloud computer for this.
        if !profile.durable_command_commits() {
            sessions.start_compacting_idle_chats();
        }
        let keep_awake = (!profile.durable_command_commits())
            .then(|| keep_awake::KeepAwake::start(data_dir, sessions.watch_chats_at_work()));
        let telemetry = telemetry::Telemetry::open(data_dir);
        sessions.set_telemetry(telemetry.clone());
        let telemetry_usage = tokio_util::task::AbortOnDropHandle::new(telemetry.watch_usage(
            usage.clone(),
            workspace.clone(),
            device_id.clone(),
        ));
        let memory_watchdog =
            memory_watchdog::MemoryWatchdog::start(sessions.clone(), doc_host.clone());
        let intern_supervisor = interns::InternSupervisor::start(
            interns.clone(),
            sessions.clone(),
            workspace.clone(),
            doc_host.clone(),
            chat_runtime.clone(),
            texts.clone(),
        );
        let pull_request_links = pull_request_links::PullRequestLinks::new(
            profile.store_root(),
            workspace.clone(),
            doc_host.clone(),
            chat_runtime.clone(),
            sessions.clone(),
            pr_watches.clone(),
        );
        let phone_progress = phone_progress::PhoneProgress::new(
            data_dir,
            format!(
                "{device_id}:{}",
                profile.workspace().organization_id().unwrap_or("personal")
            ),
            workspace.clone(),
            sessions.clone(),
            interns.clone(),
        );
        let shared_chats = shared_chats::SharedChats::open(
            profile.store_root(),
            doc_host.clone(),
            workspace.clone(),
        )
        .map_err(|e| EngineError::Other(e.to_string()))?;
        let slack_links = slack_links::SlackLinks::new(
            profile.store_root(),
            interns.clone(),
            workspace.clone(),
            doc_host.clone(),
            chat_runtime.clone(),
            sessions.clone(),
        );
        let core = Self {
            _website_desktop: website::Desktop::register(
                profile.store_root(),
                &device_id,
                account.clone(),
                interns.clone(),
            ),
            analytics,
            telemetry,
            _telemetry_usage: telemetry_usage,
            pr_watches,
            pull_request_work,
            pull_request_reviews,
            usage,
            relay_access,
            direct_access,
            tailscale_access,
            browser_access,
            pairings,
            _intern_supervisor: intern_supervisor,
            _memory_watchdog: memory_watchdog,
            slack_links,
            pull_request_links,
            phone_progress,
            phone_widgets: phone_widgets::PhoneWidgets::new(data_dir),
            shared_chats,
            interns,
            texts,
            mcp_access,
            submit,
            harness_models,
            model_connections,
            account: account.clone(),
            managed_access,
            managed_host,
            plugins,
            sessions,
            chat_runtime,
            archives,
            keep_awake,
            chat_search,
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
            pasted_keys: pasted_keys::PastedKeys::open(data_dir),
            visuals: visuals::Visuals::default(),
            _code_reviews: code_reviews::CodeReviews::shared(data_dir),
            runtime_phones: std::sync::atomic::AtomicBool::new(false),
            simulators: zuse_simulator::Simulators::managed(
                profile.store_root().join("simulator-tools"),
            ),
            port_tunnels: Default::default(),
            agent_accounts,
            harness_updates,
            speech: dictation::OnDevice::shared(data_dir),
            device_id,
            workspace_scope: profile.scope(),
            workspace_account_profile: profile
                .workspace()
                .organization_id()
                .map(|org| (profile.user_id().to_owned(), org.to_owned())),
            profile_selection: profile.selection(),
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
            core.set_hosted_thread(thread);
        }
        core.automations.start();
        boot.mark("links_start");
        boot.finish();
        Ok(core)
    }

    /// This engine is a cloud computer whose chats live in `thread`.
    /// Automation and Intern chats join it.
    pub fn set_hosted_thread(&self, thread: &str) {
        self.automations.set_hosted(thread);
        self.interns.set_hosted(thread);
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
            self.phone_progress.attach(
                cloud::identity::CloudIdentity::workspace(auth.clone())
                    .with_account(Some(self.account.clone())),
            );
            self.shared_chats.attach(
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
        self.interns.set_peers(links.clone());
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
        .with_archives(self.archives.clone())
        .with_pasted_keys(self.pasted_keys.clone())
        .with_analytics(self.analytics.clone())
        .with_telemetry(self.telemetry.exporter.clone())
        .with_pr_watches(self.pr_watches.clone())
        .with_pull_request_work(self.pull_request_work.clone())
        .with_pull_request_reviews(self.pull_request_reviews.clone())
        .with_automations(self.automations.clone())
        .with_project_creation(self.project_creation.clone())
        .with_github_launcher(self.github_launcher.clone())
        .with_usage(self.usage.clone())
        .with_desktop_import(self.desktop_import_profile.clone())
        .with_visuals(self.visuals.clone())
        .with_simulators(self.simulators.clone())
        .with_port_tunnels(self.port_tunnels.clone())
        .with_pairings(self.pairings.clone())
        .with_browser_access(self.browser_access.control())
        .with_relay_access(self.relay_access.control())
        .with_direct_access(self.direct_access.control())
        .with_tailscale_access(self.tailscale_access.control())
        .with_interns(self.interns.clone())
        .with_texts(self.texts.clone())
        .with_mcp_access(self.mcp_access.clone())
        .with_model_connections(self.model_connections.clone())
        .with_model_api_keys(self.harness_models.api_keys())
        .with_custom_endpoints(self.harness_models.custom_endpoints())
        .with_account(self.account.clone(), self.plugins.clone())
        .with_workspace_account_profile(self.workspace_account_profile.clone())
        .with_managed_access(self.managed_access.clone())
        .with_managed_host(self.managed_host.control())
        .with_auth(self.auth())
        .with_submit(self.submit.clone())
        .with_slack_links(self.slack_links.clone())
        .with_pull_request_links(self.pull_request_links.clone())
        .with_phone_progress(self.phone_progress.clone())
        .with_phone_widgets(self.phone_widgets.clone())
        .with_shared_chats(self.shared_chats.clone())
        .with_previews(self.previews.clone())
        .with_harness_updates(self.harness_updates.clone())
        .with_speech(self.speech.clone());
        if let Some(keep_awake) = &self.keep_awake {
            rpc = rpc.with_keep_awake(keep_awake.clone());
        }
        if let Some(search) = &self.chat_search {
            rpc = rpc.with_chat_search(search.clone());
        }
        if let Some(links) = self.links() {
            rpc = rpc.with_links(links);
        }
        if let Some(updater) = self.updater() {
            rpc = rpc.with_updater(updater);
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
        self.tailscale_access.begin_close();
        self.pr_watches.shutdown();
        self.pull_request_work.shutdown();
        self.pull_request_reviews.shutdown();
        self.automations.shutdown().await;
        self.managed_host.begin_close();
        self.browser_access.begin_close();
        self.relay_access.begin_close();
        self.pairings.close();
        if let Some(supervisor) = &self._intern_supervisor {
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
        self.shared_chats.shutdown().await;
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
            self.tailscale_access.close(),
            self.pull_request_work.finish_starting(),
            self.pull_request_reviews.finish_sending(),
        );
        self.chat_runtime.stop_runs().await;
        if let Some(keep_awake) = &self.keep_awake {
            keep_awake.stop();
        }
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
        if let Some(search) = self.chat_search.clone() {
            // Joins the indexing thread, which may be reading one chat.
            let _ = tokio::task::spawn_blocking(move || search.shutdown()).await;
        }
        self.analytics.capture("app closed", serde_json::json!({}));
        tokio::join!(
            self.analytics.shutdown(),
            self.telemetry.exporter.close(TELEMETRY_PATIENCE),
        );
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

    /// The workspace folder the account saved on this computer works in: its
    /// selected workspace when signed in (the legacy personal workspace unless
    /// another is selected), the local workspace when signed out. Older
    /// profile folders are moved into workspace folders first, once.
    pub fn resolve_profile(config: &EngineConfig) -> Result<EngineProfile, EngineError> {
        let account = account::Account::shared(&config.data_dir)
            .map_err(|error| EngineError::Other(error.to_string()))?;
        let user = account.status().user.map(|user| user.id);
        workspace_folders::move_legacy_folders(&config.data_dir, user.as_deref())?;
        Self::selected_profile(config, &account)
    }

    /// The folder of `account`'s selected workspace (see [`Self::resolve_profile`]).
    pub(crate) fn selected_profile(
        config: &EngineConfig,
        account: &account::Account,
    ) -> Result<EngineProfile, EngineError> {
        let Some(user) = account.status().user else {
            return EngineProfile::local(&config.data_dir);
        };
        let workspace = account
            .selected_workspace_id()
            .unwrap_or(zuse_protocol::workspace_account::WorkspaceId::LegacyPersonal);
        Self::workspace_profile(config, &workspace, &user.id, account.selected_membership())
    }

    /// The folder `user` works in inside `workspace`. An organization without
    /// a membership receipt (a selection older builds saved) opens an empty
    /// quarantine until selecting it again verifies the membership.
    pub(crate) fn workspace_profile(
        config: &EngineConfig,
        workspace: &zuse_protocol::workspace_account::WorkspaceId,
        user: &str,
        membership: Option<String>,
    ) -> Result<EngineProfile, EngineError> {
        Ok(match ProfileWorkspace::from_id(workspace) {
            ProfileWorkspace::Organization(org) => EngineProfile::new(
                &config.data_dir,
                ProfileWorkspace::Organization(org),
                &membership.unwrap_or_else(|| "unverified-selection".into()),
                user,
            ),
            _ => {
                workspace_folders::adopt_legacy_desktop_folder(&config.data_dir, user)?;
                EngineProfile::legacy_personal(&config.data_dir, user)
            }
        })
    }

    /// Resolve the one-shot identity served before profile stores are available.
    pub fn engine_info(config: &EngineConfig) -> Result<EngineInfo, EngineError> {
        std::fs::create_dir_all(&config.data_dir)?;
        let device_name = gethostname::gethostname()
            .to_string_lossy()
            .split('.')
            .next()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        Ok(EngineInfo {
            profile_id: None,
            device_id: load_or_create_device_id(&config.data_dir)?,
            device_name,
            workspace_scope: WorkspaceScope::Local,
            cursor_sdk_version: Some(zuse_providers::CursorHarness::sdk_version().into()),
            capabilities: zuse_protocol::capabilities::current(),
        })
    }

    /// Open one already-resolved workspace folder.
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
        let device_id = load_or_create_device_id(profile.device_root())?;
        let core = match lock {
            Some(lock) => EngineCore::assemble_with_profile_shared(
                profile,
                Arc::new(default_registry()),
                config.default_harness,
                None,
                lock,
            )?,
            None => EngineCore::assemble_with_profile(
                profile,
                Arc::new(default_registry()),
                config.default_harness,
                None,
            )?,
        };
        core.set_auth(auth.clone());
        // An agent may print a key it was given outside the chat.
        let given = zuse_providers::credentials::redaction::handed_over();
        core.registry.set_secret_filter(given.clone());
        core.sessions.set_secret_filter(given.clone());
        core.doc_host.set_secret_filter(given);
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
        core.previews.start(projects, None).await;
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
        core.set_updater(updater);
        tracing::info!(device_id = %core.device_id, "engine core assembled");
        // Managed ACP adapters install in the background at boot (agents
        // whose CLI is present but whose adapter isn't yet), so a first chat
        // never waits on — or dies inside — an npm run.
        zuse_providers::acp::prewarm_managed_adapters();

        boot.mark("updater");
        boot.finish();
        let _ = device_id;
        Ok(EngineRuntime {
            core,
            host_relay: std::sync::Mutex::new(None),
        })
    }

    /// Run until ctrl-c or a shutdown request: sessions engine, doc host,
    /// command executor and the IPC server, hosting every workspace the
    /// account opens.
    pub async fn run(self) -> anyhow::Result<()> {
        let config = self.config;
        tracing::info!(data_dir = %config.data_dir.display(), "engine starting");

        std::fs::create_dir_all(&config.data_dir)?;
        let auth = Self::build_auth(&config).await;
        let profile = Self::resolve_profile(&config)?;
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
            result = shutdown::requested() => result?,
            requested = stop_rx.recv() => {
                if requested.is_some() {
                    tracing::info!("headless shutdown requested over IPC");
                }
            }
        }
        tracing::info!("shutting down");
        server.abort();
        host.shutdown().await;
        Ok(())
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
    rpc::port_tunnels::reserve(listener.local_addr()?.port());
    tracing::info!(port, "IPC server listening");
    Ok(tokio::spawn(zuse_rpc::serve_ws_listener(listener, service)))
}

/// Keep `port` out of reach of connected computers. Call it for every
/// listener that serves this process's local, unauthenticated RPC.
pub fn reserve_local_port(port: u16) {
    rpc::port_tunnels::reserve(port);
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
