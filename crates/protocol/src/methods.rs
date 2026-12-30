//! Canonical native/browser engine RPC method names. [`spec`] describes each one.
pub mod local;
pub mod outbox;
mod spec;
pub use spec::*;

pub const SIMULATOR_STATE: &str = "SimulatorState";
pub const CONFIGURE_SIMULATORS: &str = "ConfigureSimulators";
pub const OPEN_SIMULATOR: &str = "OpenSimulator";
pub const CLOSE_SIMULATOR: &str = "CloseSimulator";
pub const SIMULATOR_INPUT: &str = "SimulatorInput";
pub const SIMULATOR_SCREENSHOT: &str = "SimulatorScreenshot";
pub const SIMULATOR_FRAMES: &str = "SimulatorFrames";
pub const SIMULATOR_TOOL: &str = "SimulatorTool";
pub const VOICE_CAPABILITIES_V2: &str = "VoiceCapabilitiesV2";
pub const PREPARE_VOICE_V2: &str = "PrepareVoiceV2";
pub const OWN_VOICE_V2: &str = "OwnVoiceV2";
pub const NEGOTIATE_VOICE_V2: &str = "NegotiateVoiceV2";
pub const CONFIRM_VOICE_MEDIA_V2: &str = "ConfirmVoiceMediaV2";
pub const REPORT_VOICE_MEDIA_V2: &str = "ReportVoiceMediaV2";
pub const STOP_VOICE_V2: &str = "StopVoiceV2";
pub const CANCEL_VOICE_ATTEMPT_V2: &str = "CancelVoiceAttemptV2";
pub const WATCH_PREVIEWS: &str = "WatchPreviews";
/// Reach a loopback port of the connected computer.
pub const OPEN_PORT_TUNNEL: &str = "OpenPortTunnel";
pub const WRITE_PORT_TUNNEL: &str = "WritePortTunnel";
pub const LIST_HARNESSES: &str = "ListHarnesses";
pub const CANCEL_INSTALL: &str = "CancelInstall";
pub const INSTALL_HARNESS: &str = "InstallHarness";
/// Read the owning host's saved checkpoint and checkout cleanup phase.
pub const GET_CHAT_ARCHIVE_STATUS: &str = "GetChatArchiveStatus";
/// Read a conversation directly from its owning host's registry.
pub const GET_THREAD_CONVERSATION: &str = "GetThreadConversation";
pub const GET_CUSTOM_ACP_AGENTS: &str = "GetCustomAcpAgents";
pub const SET_CUSTOM_ACP_AGENT: &str = "SetCustomAcpAgent";
pub const DELETE_CUSTOM_ACP_AGENT: &str = "DeleteCustomAcpAgent";
pub const GET_USAGE_RESUME: &str = "GetUsageResume";
pub const SET_USAGE_RESUME: &str = "SetUsageResume";
pub const RESUME_USAGE_LIMIT: &str = "ResumeUsageLimit";
/// Whether a long, idle chat is compacted ([`crate::compact_idle`]).
pub const WATCH_COMPACT_IDLE: &str = "WatchCompactIdle";
pub const SET_COMPACT_IDLE: &str = "SetCompactIdle";
pub const WATCH_COMPACT_IDLE_OFFER: &str = "WatchCompactIdleOffer";
pub const GET_TITLE_SETTINGS: &str = "GetTitleSettings";
pub const RECORD_DESKTOP_EVENT: &str = "RecordDesktopEvent";
pub const RECORD_CHAT_OPENED: &str = "RecordChatOpened";
pub const GET_ANALYTICS_SETTINGS: &str = "GetAnalyticsSettings";
pub const SET_ANALYTICS_SETTINGS: &str = "SetAnalyticsSettings";
pub const SET_TITLE_SETTINGS: &str = "SetTitleSettings";
/// Flip a harness's enablement on the target device (Settings → Providers);
/// replies with the device's fresh `ListHarnesses` catalog.
pub const SET_HARNESS_ENABLED: &str = "SetHarnessEnabled";
pub const LIST_MODELS: &str = "ListModels";
/// Settings' model list for one provider: `{harness, force?}` → `[ProviderModel]`.
pub const LIST_PROVIDER_MODELS: &str = "ListProviderModels";
/// `{harness, prefs: ProviderModelPrefs}` → `[ProviderModel]`.
pub const SET_PROVIDER_MODELS: &str = "SetProviderModels";
/// `{}` → `ClaudeConnection`: the saved CLIProxyAPI, else one running here,
/// with its health checked.
pub const GET_CLAUDE_CONNECTION: &str = "GetClaudeConnection";
/// `{baseUrl?, apiKey?, enabled?, forget?}` → `ClaudeConnection`. An address
/// is checked before it is saved.
pub const SET_CLAUDE_CONNECTION: &str = "SetClaudeConnection";
/// `{}` → `[ModelApiKey]`: the Zuse agent's built-in API-key connections.
pub const GET_MODEL_API_KEYS: &str = "GetModelApiKeys";
/// `{id, apiKey}` → `[ModelApiKey]`. An empty `apiKey` removes the saved key.
pub const SET_MODEL_API_KEY: &str = "SetModelApiKey";
/// `{}` → `[InferenceEndpoint]`: user-configured custom inference endpoints.
pub const LIST_INFERENCE_ENDPOINTS: &str = "ListInferenceEndpoints";
/// `SaveInferenceEndpointRequest` → `[InferenceEndpoint]`.
pub const SAVE_INFERENCE_ENDPOINT: &str = "SaveInferenceEndpoint";
/// `{id}` → `[InferenceEndpoint]`.
pub const DELETE_INFERENCE_ENDPOINT: &str = "DeleteInferenceEndpoint";
/// `{id?, endpoint, protocol?, apiKey?}` → `ProbeInferenceEndpointResult`.
pub const PROBE_INFERENCE_ENDPOINT: &str = "ProbeInferenceEndpoint";
pub const LIST_SKILLS: &str = "ListSkills";
pub const PROJECT_SKILL_CATALOG: &str = "ProjectSkillCatalog";
pub const LIST_COMMANDS: &str = "ListCommands";
/// Transient secret submission; never enqueue or persist its parameters.
pub const REQUEST_PRIVATE_OPERATION: &str = "RequestPrivateOperation";
pub const SUBMIT_PRIVATE_SECRET: &str = "SubmitPrivateSecret";
/// Store a key pasted into a message in a private file on this computer.
/// `StorePastedKey` → `StoredPastedKey`. Never enqueue or log its parameters.
pub const STORE_PASTED_KEY: &str = "StorePastedKey";
/// Read a 1Password reference on this computer and say what went wrong, if
/// anything. `CheckSecretReference` → `SecretReferenceCheck`, never the value.
pub const CHECK_SECRET_REFERENCE: &str = "CheckSecretReference";
pub const QUEUE_COMMAND: &str = "QueueCommand";
pub const TAKE_PROJECT_ACTION_SETUP: &str = "TakeProjectActionSetup";
/// Peer-to-peer delivery fallback: the SENDER's engine forwards a queued
/// command entry (client-minted id and all) straight over the device-room
/// link when its chat2 rows can't reach the edge but the host's peer link
/// is alive. The host claims the id in its processed ledger before
/// executing, so the doc row arriving later dedupes to a no-op —
/// exactly-once by construction. Params `{chatId, entry}`.
pub const RELAY_COMMAND: &str = "RelayCommand";
/// User-driven delivery retry for a chat with unadopted queued sends:
/// fresh chat2 socket, host nudge, drain pass, and a new delivery escort
/// per pending command. Params `{chatId}`; IPC-only.
pub const RETRY_DELIVERY: &str = "RetryDelivery";
pub const CREATE_THREAD_SESSION: &str = "CreateThreadSession";
pub const FORK_SIDE_CHAT: &str = "ForkSideChat";
/// An external MCP connection's call for one of this account's other
/// computers. `{ targetDeviceId, grant, method, params }`; the destination
/// derives a local grant from `grant` and runs `method` under it.
pub const DELEGATED_MCP_REQUEST: &str = "DelegatedMcpRequest";
pub const WATCH_DOC_MESSAGES: &str = "WatchDocMessages";
/// Explicit user navigation, `{chatId}`. Prioritizes this device's sync
/// connection; automatic subscriptions and retries must not call it.
pub const FOCUS_CHAT: &str = "FocusChat";
/// Messages typed while the agent was busy, held on the chat doc so every
/// device sees the same queue. `{ chatId }` → `{ items: QueuedMessage[] }`.
pub const WATCH_QUEUE: &str = "WatchQueue";
/// Append to the queue. `{ chatId, text, attachments?, holdForTurnEnd? }` → `{ id }`.
pub const QUEUE_MESSAGE: &str = "QueueMessage";
/// Retype a queued message; empty text deletes it.
/// `{ chatId, id, text }` → `{ changed }`.
pub const UPDATE_QUEUED_MESSAGE: &str = "UpdateQueuedMessage";
/// Acquire a host-authoritative edit lease for one queued row.
pub const BEGIN_QUEUED_MESSAGE_EDIT: &str = "BeginQueuedMessageEdit";
/// Renew an acquired queue edit lease.
pub const RENEW_QUEUED_MESSAGE_EDIT: &str = "RenewQueuedMessageEdit";
/// Commit, cancel, discard, or explicitly release an acquired edit.
pub const FINISH_QUEUED_MESSAGE_EDIT: &str = "FinishQueuedMessageEdit";
/// Reorder. `{ chatId, id, toIndex }` → `{ changed }`.
pub const MOVE_QUEUED_MESSAGE: &str = "MoveQueuedMessage";
pub const REMOVE_QUEUED_MESSAGE: &str = "RemoveQueuedMessage";
/// Interrupt whatever is running and send this one. `{ chatId, id }` → `{ sent }`.
pub const SEND_QUEUED_MESSAGE_NOW: &str = "SendQueuedMessageNow";
/// Steer this row into the live turn without interrupting it.
/// `{ chatId, id }` → `{ sent }`.
pub const STEER_QUEUED_MESSAGE_NOW: &str = "SteerQueuedMessageNow";
/// Nudge every open room client to verify liveness NOW (window focus,
/// app foregrounded). No params; IPC-only. Each room ignores the hint
/// unless it has been broadcast-quiet ≥30s, so this is cheap to spam.
pub const PROBE_SYNC: &str = "ProbeSync";
/// Live sync introspection (`zuse sync` / debug surfaces): per-room
/// connection state, last pushed-frame/ack ages, rejoin/probe/resync
/// counters for the workspace room and every open chat doc. No params;
/// IPC-only.
pub const SYNC_STATUS: &str = "SyncStatus";
/// Pushed edge-connectivity posture (`zuse_protocol::Connectivity`):
/// current value first, then every change — the connection pill /
/// composer-honesty / queued-badge feed. No params; IPC-only.
pub const WATCH_CONNECTIVITY: &str = "WatchConnectivity";
/// In-flight queued-attachment transfers (`zuse_protocol::TransferProgress`
/// list): current set first, then a fresh snapshot per landed chunk —
/// the sending thumbnail's percent-ring feed. No params; IPC-only.
pub const WATCH_TRANSFERS: &str = "WatchTransfers";
pub const WATCH_CHATS: &str = "WatchChats";
pub const WATCH_CHAT_CONFIG: &str = "WatchChatConfig";
pub const WATCH_SIDEBAR_PREFERENCES: &str = "WatchSidebarPreferences";
pub const WATCH_DEVICES: &str = "WatchDevices";
pub const WATCH_SESSIONS: &str = "WatchSessions";
/// Spaces registry (device+folder pairs) from the workspace doc.
pub const WATCH_SPACES: &str = "WatchSpaces";
/// Entity mutations against the workspace doc (feature-inventory §2 DataRpc).
/// Params are tagged `{op: createChat|createSpace|renameSpace|deleteSpace|
/// renameChat|setChatArchived|deleteChat|forceDeleteChat|renameDevice|markChatSeen, …}`.
pub const MUTATE: &str = "Mutate";
/// This engine's identity → `{deviceId}` (IPC-only; never relay-forwarded —
/// the answer is about whichever engine you are directly connected to).
pub const LOCAL_DEVICE: &str = "LocalDevice";
/// This engine runtime's fixed device and workspace identity.
pub const ENGINE_INFO: &str = "EngineInfo";
/// Readiness barrier for the engine runtime. The call completes once stores
/// and journals are assembled, or fails with the assembly error.
pub const ENGINE_READY: &str = "EngineReady";
/// Ask a headless IPC owner to drain its runtime and exit successfully.
/// Headed IPC owners do not implement this method: closing another app's
/// engine behind its windows would leave that process unusable.
pub const STOP_ENGINE: &str = "StopEngine";
pub const AUTH_STATUS: &str = "AuthStatus";
// AuthRpc mutations (feature-inventory §2 AuthRpc; IPC-only).
pub const SIGN_IN: &str = "SignIn";
pub const SIGN_IN_HEADLESS: &str = "SignInHeadless";
pub const COMPLETE_SIGN_IN: &str = "CompleteSignIn";
pub const SIGN_OUT: &str = "SignOut";
pub const LIST_ORGS: &str = "ListOrgs";
pub const CREATE_ORG: &str = "CreateOrg";
pub const SELECT_ORG: &str = "SelectOrg";
/// One-time local→synced profile import: what's importable (unary).
pub const LOCAL_IMPORT_STATUS: &str = "LocalImportStatus";
/// MCP servers configured in this computer's agent apps, for import.
pub const DISCOVER_LOCAL_MCP_SERVERS: &str = "DiscoverLocalMcpServers";
/// One-time local→synced profile import: run it (stream of progress items).
pub const IMPORT_LOCAL_WORKSPACE: &str = "ImportLocalWorkspace";
// Repos / worktrees / folders (ControlRpc, relay-forwardable).
pub const LIST_REPOS: &str = "ListRepos";
pub const ADD_REPO: &str = "AddRepo";
pub const CLONE_REPO: &str = "CloneRepo";
pub const CREATE_REPO: &str = "CreateRepo";
pub const LIST_BRANCHES: &str = "ListBranches";
pub const LIST_REFS: &str = "ListRefs";
pub const LIST_GIT_HISTORY: &str = "ListGitHistory";
/// A branch's commits beside its base's since they forked, and a merge
/// preview (`branch_graph::BranchGraphRequest`). Read-only.
pub const GET_BRANCH_GRAPH: &str = "GetBranchGraph";
/// Fuzzy commit-subject / SHA search over the complete public history.
pub const SEARCH_GIT_HISTORY: &str = "SearchGitHistory";
/// Resolve hosted profile images for a page of Git commit authors.
pub const RESOLVE_GIT_AVATARS: &str = "ResolveGitAvatars";
/// The profile image of one hosted account, as image bytes the engine fetched and cached.
pub const RESOLVE_AVATAR: &str = "ResolveAvatar";
/// Update remote-tracking refs without changing HEAD, the index, or files.
pub const FETCH_ALL: &str = "FetchAll";
pub const SWITCH_REF: &str = "SwitchRef";
pub const LIST_FOLDERS: &str = "ListFolders";
/// Whether a folder is empty or a Git checkout, and of which repository.
pub const INSPECT_FOLDER: &str = "InspectFolder";
pub const GET_WORKTREE_SETTINGS: &str = "GetWorktreeSettings";
pub const SET_WORKTREE_SETTINGS: &str = "SetWorktreeSettings";
/// Whether the device stays awake while agents work ([`crate::keep_awake`]).
pub const WATCH_KEEP_AWAKE: &str = "WatchKeepAwake";
pub const SET_KEEP_AWAKE: &str = "SetKeepAwake";
/// What Zuse keeps on the device's disk ([`crate::storage`]).
pub const GET_STORAGE_USAGE: &str = "GetStorageUsage";
pub const SET_STORAGE_SETTINGS: &str = "SetStorageSettings";
/// Permanently remove large files from one archive.
pub const CLEAR_ARCHIVE_FILES: &str = "ClearArchiveFiles";
/// What Zuse runs on the device and what it uses ([`crate::running`]).
pub const RUNNING_NOW: &str = "RunningNow";
pub const STOP_RUNNING: &str = "StopRunning";
/// The runs that failed on the device lately.
pub const RECENT_ERRORS: &str = "RecentErrors";
/// The user's own collector for traces and metrics ([`crate::telemetry`]).
pub const GET_TELEMETRY_SETTINGS: &str = "GetTelemetrySettings";
pub const SET_TELEMETRY_SETTINGS: &str = "SetTelemetrySettings";
pub const TEST_TELEMETRY: &str = "TestTelemetry";
/// The checks of `zuse doctor` ([`crate::doctor`]), in the caller's `language`.
pub const EXAMINE: &str = "Examine";
/// The device's browse roots: home plus mounted drives/volumes.
pub const LIST_DRIVES: &str = "ListDrives";
/// Make one empty folder inside an existing one (new-project picker).
pub const CREATE_FOLDER: &str = "CreateFolder";
/// Folders under the host's home by name (new-project picker).
pub const SEARCH_HOME_FOLDERS: &str = "SearchHomeFolders";
/// The new-project picker closed: drop the host's home index if unpinned.
pub const RELEASE_HOME_FOLDER_SEARCH: &str = "ReleaseHomeFolderSearch";
/// Fuzzy relative-path search rooted in a known chat or space checkout.
pub const SEARCH_FILES: &str = "SearchFiles";
// Device-local workspace filesystem operations. All are relay-forwardable;
// WatchWorkspaceFiles and WorkspaceSyncSnapshot stream their replies.
pub const WORKSPACE_SYNC_SNAPSHOT: &str = "WorkspaceSyncSnapshot";
pub const LIST_WORKSPACE_DIRECTORY: &str = "ListWorkspaceDirectory";
pub const SEARCH_WORKSPACE_FILES: &str = "SearchWorkspaceFiles";
/// Start or keep alive a workspace's search index (fire-and-forget warm).
pub const WARM_WORKSPACE_SEARCH: &str = "WarmWorkspaceSearch";
/// Plain-text search over a workspace's file contents.
pub const SEARCH_WORKSPACE_CONTENT: &str = "SearchWorkspaceContent";
/// Full-text search over the messages of every chat this device hosts.
pub const SEARCH_MESSAGES: &str = "SearchMessages";
pub const READ_WORKSPACE_IMAGE: &str = "ReadWorkspaceImage";
pub const READ_WORKSPACE_FILE: &str = "ReadWorkspaceFile";
pub const READ_WORKSPACE_FILE_CHUNK: &str = "ReadWorkspaceFileChunk";
pub const MOVE_WORKSPACE_ENTRY: &str = "MoveWorkspaceEntry";
pub const DELETE_WORKSPACE_ENTRY: &str = "DeleteWorkspaceEntry";
pub const WRITE_WORKSPACE_FILE: &str = "WriteWorkspaceFile";
pub const WATCH_WORKSPACE_FILES: &str = "WatchWorkspaceFiles";
pub const CREATE_WORKTREE: &str = "CreateWorktree";
pub const DELETE_WORKTREE: &str = "DeleteWorktree";
pub const CHECK_CHAT_DIRECTORY: &str = "CheckChatDirectory";
pub const RESTORE_CHAT_DIRECTORY: &str = "RestoreChatDirectory";
// Project Actions are private state on the device that owns the project.
pub const LIST_PROJECT_ACTIONS: &str = "ListProjectActions";
pub const UPSERT_PROJECT_ACTION: &str = "UpsertProjectAction";
pub const DELETE_PROJECT_ACTION: &str = "DeleteProjectAction";
pub const RUN_PROJECT_ACTION: &str = "RunProjectAction";
// Terminals (ControlRpc, relay-forwardable; SubscribeTerminal streams).
pub const LIST_TERMINALS: &str = "ListTerminals";
pub const OPEN_TERMINAL: &str = "OpenTerminal";
pub const SUBSCRIBE_TERMINAL: &str = "SubscribeTerminal";
pub const WRITE_TERMINAL: &str = "WriteTerminal";
pub const RESIZE_TERMINAL: &str = "ResizeTerminal";
pub const CLOSE_TERMINAL: &str = "CloseTerminal";
/// Checkout-diff stream for the target device's chats (DataRpc,
/// relay-forwardable — diffs are produced where the checkout lives).
pub const WATCH_CHECKOUT_DIFFS: &str = "WatchCheckoutDiffs";
pub const WATCH_WORKSPACE_GIT_STATUS: &str = "WatchWorkspaceGitStatus";
/// Current pull request for one checkout, resolved on the checkout's host device.
pub const WATCH_CHECKOUT_CHANGE_REQUEST: &str = "WatchCheckoutChangeRequest";
/// One page of a repository's open pull requests (`filter`, `after`
/// cursor), with the total count.
pub const LIST_CHANGE_REQUEST_PAGE: &str = "ListChangeRequestPage";
/// Resolve a selected checkout through local Git metadata only.
pub const GET_CHANGE_REQUEST_REPOSITORY: &str = "GetChangeRequestRepository";
pub const GET_CHANGE_REQUEST: &str = "GetChangeRequest";
pub const GET_GITHUB_APP_STATUS: &str = "GetGithubAppStatus";
pub const START_GITHUB_APP_SIGN_IN: &str = "StartGithubAppSignIn";
pub const CANCEL_GITHUB_APP_SIGN_IN: &str = "CancelGithubAppSignIn";
pub const SIGN_OUT_GITHUB_APP: &str = "SignOutGithubApp";
/// Creates an issue about Zuse in Zuse's own public repository, from the
/// GitHub account this computer is signed in to. Only a person's click sends it.
pub const REPORT_BUG: &str = "ReportBug";
pub const POST_CHANGE_REQUEST_COMMENT: &str = "PostChangeRequestComment";
/// Merge, toggle auto-merge, or change a pull request's status, on the
/// device whose `gh` acts for the user. `{url, update}` →
/// `{refusal?: string}`: GitHub's reason when it declined.
pub const UPDATE_CHANGE_REQUEST: &str = "UpdateChangeRequest";
/// A merge tied to the commit the user inspected. Older hosts reject this method.
pub const UPDATE_CHANGE_REQUEST_AT_HEAD: &str = "UpdateChangeRequestAtHead";
pub const GET_CHANGE_REQUEST_DIFF: &str = "GetChangeRequestDiff";
pub const GET_CHECKOUT_DIFF: &str = "GetCheckoutDiff";
/// Permanently restore one chat-owned checkout to its current HEAD and
/// remove only its untracked, non-ignored paths.
pub const DISCARD_WORKING_TREE: &str = "DiscardWorkingTree";
pub const GET_CHECKOUT_FILE_DIFF_TEXT: &str = "GetCheckoutFileDiffText";
// Agent accounts (ControlRpc, relay-forwardable — CLI logins are per-device).
pub const LIST_PICKER_LABELS: &str = "ListPickerLabels";
pub const SET_PICKER_LABEL: &str = "SetPickerLabel";
pub const LIST_AGENT_ACCOUNTS: &str = "ListAgentAccounts";
pub const ACTIVATE_AGENT_ACCOUNT: &str = "ActivateAgentAccount";
pub const FORGET_AGENT_ACCOUNT: &str = "ForgetAgentAccount";
pub const START_AGENT_LOGIN: &str = "StartAgentLogin";
pub const COMPLETE_AGENT_LOGIN: &str = "CompleteAgentLogin";
pub const POLL_AGENT_LOGIN: &str = "PollAgentLogin";
pub const CANCEL_AGENT_LOGIN: &str = "CancelAgentLogin";
// Uploads / attachments (ControlRpc, relay-forwardable — target the chat's host device).
pub const UPLOAD_CHUNK: &str = "UploadChunk";
pub const UPLOAD_COMMIT: &str = "UploadCommit";
pub const READ_ATTACHMENT_CHUNK: &str = "ReadAttachmentChunk";
/// A transient host-owned visual subscription; cancellation retires its lease.
pub const OPEN_VISUAL: &str = "OpenVisual";
pub const CONTROL_VISUAL: &str = "ControlVisual";
pub const DRAW_VISUAL: &str = "DrawVisual";
/// An MCP tool's interactive view: its page, then whether its server answers.
pub const OPEN_MCP_APP: &str = "OpenMcpApp";
/// A call an open view makes to its own server.
pub const CALL_MCP_APP: &str = "CallMcpApp";
/// Store an agent's sandboxed visual in its live turn (`show_visual`).
/// Local only: the calling agent runs on this device.
pub const PUBLISH_VISUAL: &str = "PublishVisual";
/// Store an agent's UI block in its live turn (`show_ui`). Local only.
pub const PUBLISH_UI_BLOCK: &str = "PublishUiBlock";
/// Lazy full-tool-output fetch from the R2 sidecar by doc-resident ref
/// (chat2-sync A3). Edge-direct from any device — never relay-forwarded.
pub const FETCH_TOOL_BLOB: &str = "FetchToolBlob";
/// One part of a message in full, for a viewer whose `WatchDocMessages` asked for finished tool
/// calls in short (`summarizeSteps`).
pub const READ_MESSAGE_PART: &str = "ReadMessagePart";
// Updates (ControlRpc, relay-forwardable — a device reports/applies its own
// binary's update). Stream: current UpdateStatus, then every change.
pub const UPDATE_STATUS: &str = "UpdateStatus";
/// Download + apply the newest release on the target device (symlink-managed
/// installs; the service restart is scheduled after the reply flushes).
pub const APPLY_UPDATE: &str = "ApplyUpdate";
/// Device-local agent CLI update lifecycle. The stream emits the complete
/// ordered status list initially and after every transition.
pub const WATCH_HARNESS_UPDATES: &str = "WatchHarnessUpdates";
pub const CHECK_HARNESS_UPDATES: &str = "CheckHarnessUpdates";
pub const APPLY_HARNESS_UPDATE: &str = "ApplyHarnessUpdate";
pub const CANCEL_HARNESS_UPDATE: &str = "CancelHarnessUpdate";
pub const DISMISS_HARNESS_UPDATE: &str = "DismissHarnessUpdate";
pub const SET_HARNESS_UPDATE_POLICY: &str = "SetHarnessUpdatePolicy";

/// Speech to text for the message box. Streams what this computer can listen
/// with, then every change to it. See [`crate::dictation`].
pub const WATCH_DICTATION: &str = "WatchDictation";
pub const CHANGE_DICTATION_MODEL: &str = "ChangeDictationModel";
pub const CHANGE_DICTATION_WORDS: &str = "ChangeDictationWords";
pub const WARM_DICTATION: &str = "WarmDictation";
pub const DICTATE: &str = "Dictate";

/// Engine-owned Zuse account and managed Executor gateway.
pub const LIST_ACCOUNT_ROUTES: &str = "ListAccountRoutes";
pub const REMEMBER_ACCOUNT_ROUTE: &str = "RememberAccountRoute";
pub const FORGET_ACCOUNT_ROUTE: &str = "ForgetAccountRoute";
/// Unlink a computer from the account and forget this controller's saved route.
pub const REMOVE_ACCOUNT_COMPUTER: &str = "RemoveAccountComputer";
pub const BOOTSTRAP_ACCOUNT_CONNECTION: &str = "BootstrapAccountConnection";
pub const LIST_ACCOUNT_ENVIRONMENTS: &str = "ListAccountEnvironments";
/// Other computers/environments this device is connected to (saved routes).
pub const LIST_CONNECTED_COMPUTERS: &str = "ListConnectedComputers";
pub const MANAGED_HOST_STATUS: &str = "ManagedHostStatus";
pub const WATCH_MANAGED_HOST: &str = "WatchManagedHost";
pub const LINK_MANAGED_HOST: &str = "LinkManagedHost";
pub const UNLINK_MANAGED_HOST: &str = "UnlinkManagedHost";
pub const LIST_ACCOUNT_DEVICES: &str = "ListAccountDevices";
pub const REVOKE_ACCOUNT_DEVICE: &str = "RevokeAccountDevice";
/// Host-authorized cloud catalog and saved history; neither wakes compute.
pub const CLOUD_CONTEXT: &str = "CloudContext";
/// Shared account invalidation subscription. Never transports executable actions.
pub const CLOUD_EVENTS: &str = "CloudEvents";
pub const CLOUD_CREATE: &str = "CloudCreate";
pub const CLOUD_ENVIRONMENT: &str = "CloudEnvironment";
/// Ask a watched cloud computer connection to try again now: the same retry
/// its own timer runs (a waiting one skips its backoff, a ready one is
/// replaced). `interactiveResume` may also resume a sleeping computer.
pub const CLOUD_ENVIRONMENT_RETRY: &str = "CloudEnvironmentRetry";
pub const CLOUD_RPC: &str = "CloudRpc";
pub const CLOUD_WORKSPACES: &str = "CloudWorkspaces";
pub const CLOUD_LIST_PUBLICATIONS: &str = "CloudListPublications";
pub const CLOUD_SET_PUBLICATION_VISIBILITY: &str = "CloudSetPublicationVisibility";
pub const CLOUD_UNPUBLISH_OUTPUT: &str = "CloudUnpublishOutput";
pub const CLOUD_LIST_PUBLICATION_VERSIONS: &str = "CloudListPublicationVersions";
pub const CLOUD_ACTIVATE_PUBLICATION_VERSION: &str = "CloudActivatePublicationVersion";
pub const CLOUD_LIST_PREVIEWS: &str = "CloudListPreviews";
pub const CLOUD_WAKE_PREVIEW: &str = "CloudWakePreview";
pub const CLOUD_STOP_PREVIEW: &str = "CloudStopPreview";
pub const CLOUD_CONFIGURE_PREVIEW: &str = "CloudConfigurePreview";
pub const CLOUD_SET_PREVIEW_ACCESS: &str = "CloudSetPreviewAccess";
pub const CLOUD_HISTORY: &str = "CloudHistory";
/// CPU, memory and disk of the machine the engine runs on.
pub const MACHINE_RESOURCES: &str = "MachineResources";
/// Authorize an SSH key on this machine and start its loopback sshd.
pub const SSH_PREPARE: &str = "SshPrepare";
/// Stream a connection to the loopback sshd: `{tunnel}`, then `{data}` items.
pub const SSH_TUNNEL: &str = "SshTunnel";
/// Send `{tunnel, data}` (base64) into an open SSH tunnel.
pub const SSH_TUNNEL_WRITE: &str = "SshTunnelWrite";
/// Close an SSH tunnel.
pub const SSH_TUNNEL_CLOSE: &str = "SshTunnelClose";
/// Start Poof (`zuse-monitor attach-control`) on this computer without SSH.
pub const POOF_ATTACH: &str = "PoofAttach";
/// Open a local binary proxy to a cloud computer's Poof desktop (streamed; drop closes it).
pub const CLOUD_POOF_OPEN: &str = "CloudPoofOpen";
/// Explicit lifecycle mutation. Never automatically retry on reconnect.
pub const CLOUD_CLEANUP_MIRROR: &str = "CloudCleanupMirror";
pub const CLOUD_DELETE: &str = "CloudDelete";
pub const CLOUD_UNARCHIVE: &str = "CloudUnarchive";
/// Archive a cloud chat: its computer sleeps now and is deleted after the
/// archive retention; the chat stays restorable.
pub const CLOUD_ARCHIVE: &str = "CloudArchive";
pub const CLOUD_LOCAL_TERMINAL: &str = "CloudLocalTerminal";
pub const CLOUD_SYNC_STATUS: &str = "CloudSyncStatus";
pub const CLOUD_SYNC_CONFIGURE: &str = "CloudSyncConfigure";
pub const CLOUD_SYNC_RETRY: &str = "CloudSyncRetry";
/// One cloud chat's files in a dedicated folder on this computer, one way
/// (a git worktree of the user's own clone, or a fresh clone). Status is a
/// read; Configure turns it on or off (off keeps the folder); Resume
/// discards edits made in the folder and continues; DeleteFolder stops sync
/// and removes the folder.
pub const CLOUD_CHECKOUT_SYNC_STATUS: &str = "CloudCheckoutSyncStatus";
pub const CLOUD_CHECKOUT_SYNC_CONFIGURE: &str = "CloudCheckoutSyncConfigure";
pub const CLOUD_CHECKOUT_SYNC_RESUME: &str = "CloudCheckoutSyncResume";
pub const CLOUD_CHECKOUT_SYNC_DELETE_FOLDER: &str = "CloudCheckoutSyncDeleteFolder";
pub const CLOUD_PAUSE: &str = "CloudPause";
/// Explicit supervised repair; start and resolve retain uncertain delivery.
pub const CLOUD_RUNTIME_REPAIR: &str = "CloudRuntimeRepair";
pub const CLOUD_ALLOCATION_RETRY: &str = "CloudAllocationRetry";
/// Verified backup followed by explicit replacement of the task computer.
pub const CLOUD_COMPUTER_RECREATION: &str = "CloudComputerRecreation";
/// Read a cloud computer's in-place runtime update
/// ([`crate::cloud_runtime_updates::UpdateStatus`]) while a message waits on it.
pub const CLOUD_RUNTIME_UPDATE_STATUS: &str = "CloudRuntimeUpdateStatus";
pub const CLOUD_WORKSPACE: &str = "CloudWorkspace";
pub const CLOUD_WORKSPACE_RENAME: &str = "CloudWorkspaceRename";
/// Read-only copies of the Interns living on one cloud computer, readable
/// while it sleeps (`{workspaceId}` → `[InternSnapshot]`).
pub const CLOUD_INTERNS: &str = "CloudInterns";
/// The caller's Intern computers, one per Intern and never chats
/// (`{}` → `{internComputers: [{internId, workspace, launch}]}`).
pub const CLOUD_INTERN_COMPUTERS: &str = "CloudInternComputers";
/// Delete a cloud Intern with the computer it lives on (`{internId}`).
/// Repeats succeed once the computer is gone.
pub const CLOUD_INTERN_COMPUTER_DELETE: &str = "CloudInternComputerDelete";
/// The account's cloud computers: list, pending and finished tasks.
pub const CLOUD_COMPUTER_CONTROL: &str = "CloudComputerControl";
pub const CLOUD_ACCOUNT_STATUS: &str = "CloudAccountStatus";
pub const CLOUD_ACCOUNT_SIGN_IN: &str = "CloudAccountSignIn";
pub const CLOUD_ACCOUNT_SIGN_OUT: &str = "CloudAccountSignOut";
pub const PLUGINS: &str = "Plugins";
pub const PLUGIN_TOOLS: &str = "PluginTools";

/// Public model connection metadata and sign-in controls; no credential read RPC.
pub const MODEL_CONNECTIONS: &str = "ModelConnections";
pub const MODEL_CONNECT: &str = "ModelConnect";
pub const MODEL_RENAME: &str = "ModelConnectionRename";
pub const MODEL_PREFERRED: &str = "ModelConnectionPreferred";
pub const MODEL_DISCONNECT: &str = "ModelConnectionDisconnect";
pub const MODEL_ACKNOWLEDGE_PLAN: &str = "ModelConnectionAcknowledgePlan";
pub const MODEL_CANCEL_LOGIN: &str = "ModelConnectionCancelLogin";

pub const MODEL_COMPLETE_LOGIN: &str = "ModelConnectionCompleteLogin";

/// Authenticated user controls; these methods must never be model tools.
pub const INSPECT_RECOVERY: &str = "InspectRecovery";
pub const RESOLVE_RECOVERY: &str = "ResolveRecovery";

/// Profile-owned pairing grants; only creation returns a private invitation.
pub const LIST_PAIRINGS: &str = "ListPairings";
pub const CREATE_PAIRING: &str = "CreatePairing";
pub const REVOKE_PAIRING: &str = "RevokePairing";

/// Engine-owned browser listener controls. Status never includes an access token.
pub const BROWSER_ACCESS_STATUS: &str = "BrowserAccessStatus";
pub const START_BROWSER_ACCESS: &str = "StartBrowserAccess";
pub const STOP_BROWSER_ACCESS: &str = "StopBrowserAccess";

/// Profile-owned outbound relay; routing credentials never appear in status.
pub const DIRECT_ACCESS_STATUS: &str = "DirectAccessStatus";
pub const START_DIRECT_ACCESS: &str = "StartDirectAccess";
pub const STOP_DIRECT_ACCESS: &str = "StopDirectAccess";
/// Built-in userspace Tailscale (`tsnet`) node controls; secrets never appear in status.
pub const TAILSCALE_STATUS: &str = "TailscaleStatus";
pub const START_TAILSCALE: &str = "StartTailscale";
pub const STOP_TAILSCALE: &str = "StopTailscale";
pub const LOGOUT_TAILSCALE: &str = "LogoutTailscale";
/// Devices on the tailnet waiting for this host to allow them.
pub const LIST_PAIR_REQUESTS: &str = "ListPairRequests";
pub const WATCH_PAIR_REQUESTS: &str = "WatchPairRequests";
pub const ANSWER_PAIR_REQUEST: &str = "AnswerPairRequest";
/// Zuse computers on this host's tailnet, and asking one to connect.
pub const DISCOVER_TAILNET_HOSTS: &str = "DiscoverTailnetHosts";
pub const ASK_TAILNET_HOST: &str = "AskTailnetHost";
pub const TAILNET_ASK_STATUS: &str = "TailnetAskStatus";
pub const CANCEL_TAILNET_ASK: &str = "CancelTailnetAsk";
pub const RELAY_ACCESS_STATUS: &str = "RelayAccessStatus";
/// Resume the saved profile-local relay configuration; never automatically retry.
pub const RESUME_RELAY_ACCESS: &str = "ResumeRelayAccess";
/// Persist the next-launch preference; `{enabled}`. Does not start/stop a connector.
pub const SET_RELAY_AUTO_START: &str = "SetRelayAutoStart";
/// Whether other apps may ask for this computer over the relay.
pub const SET_RELAY_APPS: &str = "SetRelayApps";
pub const START_RELAY_ACCESS: &str = "StartRelayAccess";
pub const STOP_RELAY_ACCESS: &str = "StopRelayAccess";
/// Whether a chat on this computer has a link others can watch it with.
pub const CHAT_LINK_STATUS: &str = "ChatLinkStatus";
/// Makes that link, or changes who the one there is opens for and how long.
pub const SHARE_CHAT_LINK: &str = "ShareChatLink";
pub const STOP_CHAT_LINK: &str = "StopChatLink";

/// Explicit user selection for new agent plugin sessions; never retried as a read.
pub const SELECT_PLUGIN_WORKSPACE: &str = "SelectPluginWorkspace";

/// User-owned Git workflow; only the workspace read may reconnect automatically.
pub const GET_GIT_WORKSPACE: &str = "GetGitWorkspace";
pub const WATCH_GIT_WORKSPACE: &str = "WatchGitWorkspace";
pub const WATCH_CHANGE_REQUEST: &str = "WatchChangeRequest";
pub const GIT_WORKSPACE_ACTION: &str = "GitWorkspaceAction";
/// Write a commit message or pull request text (`git_text::WriteGitText` →
/// `git_text::GitText`). Changes nothing; cancelling the call stops the model.
pub const WRITE_GIT_TEXT: &str = "WriteGitText";

/// Account-scoped cloud administration; handled by the host authority.
pub const CLOUD_WORKSPACE_TEAM: &str = "CloudWorkspaceTeam";
pub const CLOUD_WORKSPACE_INVITATIONS_RECEIVED: &str = "CloudWorkspaceInvitationsReceived";
pub const CLOUD_WORKSPACE_INVITATION_ACCEPT: &str = "CloudWorkspaceInvitationAccept";
pub const CLOUD_WORKSPACE_INVITATION_DECLINE: &str = "CloudWorkspaceInvitationDecline";
pub const CLOUD_WORKSPACE_MEMBER_UPDATE: &str = "CloudWorkspaceMemberUpdate";
pub const CLOUD_WORKSPACE_INVITE: &str = "CloudWorkspaceInvite";
pub const CLOUD_WORKSPACE_INVITE_RESEND: &str = "CloudWorkspaceInviteResend";
pub const CLOUD_WORKSPACE_INVITE_REVOKE: &str = "CloudWorkspaceInviteRevoke";
pub const CLOUD_WORKSPACE_CLEANUP: &str = "CloudWorkspaceCleanup";
pub const CLOUD_WORKSPACE_LIST: &str = "CloudWorkspaceList";
pub const CLOUD_WORKSPACE_CREATE: &str = "CloudWorkspaceCreate";
pub const CLOUD_WORKSPACE_DEFAULT: &str = "CloudWorkspaceDefault";
pub const CLOUD_WORKSPACE_AGREEMENT: &str = "CloudWorkspaceAgreement";
/// Owner/admin workspace defaults, e.g. `{newChatSharing, expectedRevision}`.
/// The current values arrive with `CloudWorkspaceTeam` as `defaults`.
pub const CLOUD_WORKSPACE_DEFAULTS_UPDATE: &str = "CloudWorkspaceDefaultsUpdate";
/// Who else in the workspace can open a cloud chat; only its creator changes it.
pub const CLOUD_CHAT_SHARING: &str = "CloudChatSharing";
pub const CLOUD_CHAT_SHARING_UPDATE: &str = "CloudChatSharingUpdate";
pub const CLOUD_BILLING_SUMMARY: &str = "CloudBillingSummary";
pub const USAGE_SUMMARY: &str = "UsageSummary";
/// What agents did on one computer in a year, for Wrapped.
pub const WRAPPED_YEAR: &str = "WrappedYear";
/// Several computers' years told as one story.
pub const WRAPPED_STORY: &str = "WrappedStory";
pub const SET_INTERN_REACTION: &str = "SetInternReaction";
pub const INTERN_USAGE_SUMMARY: &str = "InternUsageSummary";
pub const CLOUD_AGENT_USAGE: &str = "CloudAgentUsage";
pub const CLOUD_BILLING_USAGE: &str = "CloudBillingUsage";
pub const CLOUD_PREPAID_BALANCE: &str = "CloudPrepaidBalance";
pub const CLOUD_PREPAID_CHECKOUT: &str = "CloudPrepaidCheckout";
pub const CLOUD_BILLING_ENTITLEMENTS: &str = "CloudBillingEntitlements";
pub const CLOUD_BILLING_CHECKOUT: &str = "CloudBillingCheckout";
pub const CLOUD_BILLING_PORTAL: &str = "CloudBillingPortal";
pub const CLOUD_BILLING_CAP: &str = "CloudBillingSetCap";
/// Cloud phones for the active workspace: settings, the admin switch and its own Revyl key.
pub const CLOUD_PHONE_SETTINGS: &str = "CloudPhoneSettings";
pub const CLOUD_PHONE_SETTINGS_UPDATE: &str = "CloudPhoneSettingsUpdate";
pub const CLOUD_PHONE_KEY_CONNECT: &str = "CloudPhoneKeyConnect";
pub const CLOUD_PHONE_KEY_DISCONNECT: &str = "CloudPhoneKeyDisconnect";
/// Per-member monthly machine-minute limits of a workspace and this period's
/// usage against them.
pub const CLOUD_BILLING_MEMBER_LIMITS: &str = "CloudBillingMemberLimits";
/// Replace the per-member limits (owners, admins and billing members).
pub const CLOUD_BILLING_MEMBER_LIMITS_UPDATE: &str = "CloudBillingMemberLimitsUpdate";

pub const CLOUD_PROJECTS: &str = "CloudProjects";
pub const CLOUD_PROJECT_CONNECT: &str = "CloudProjectConnect";
pub const CLOUD_PROJECT_REMOVE: &str = "CloudProjectRemove";
pub const CLOUD_GITHUB: &str = "CloudGithubCatalog";
pub const CLOUD_GITHUB_INSTALL: &str = "CloudGithubInstall";
pub const CLOUD_CAPABILITIES: &str = "CloudCapabilities";
pub const CLOUD_AGENT_CONNECTIONS: &str = "CloudAgentConnections";
pub const CLOUD_AGENT_CONFIGURE: &str = "CloudAgentConfigure";
pub const CLOUD_AGENT_LOGIN: &str = "CloudAgentLogin";
pub const CLOUD_AGENT_LOGIN_STATUS: &str = "CloudAgentLoginStatus";
pub const CLOUD_AGENT_LOGIN_CANCEL: &str = "CloudAgentLoginCancel";
/// Send the code a Google sign-in page showed to the pending login.
pub const CLOUD_AGENT_LOGIN_CODE: &str = "CloudAgentLoginCode";
pub const CLOUD_AGENT_DISCONNECT: &str = "CloudAgentDisconnect";
pub const CLOUD_PROJECT_ENVIRONMENT: &str = "CloudProjectEnvironment";
pub const CLOUD_PROJECT_ENVIRONMENT_SAVE: &str = "CloudProjectEnvironmentSave";
/// The account machine recipe every cloud computer's image is built from.
pub const CLOUD_MACHINE: &str = "CloudMachine";
pub const CLOUD_MACHINE_SAVE: &str = "CloudMachineSave";
/// Rebuild the account's user image from its current setup script now.
pub const CLOUD_MACHINE_REBUILD: &str = "CloudMachineRebuild";
/// A setup chat's proposed image configuration, with the account machine.
pub const CLOUD_MACHINE_SETUP_PROPOSAL: &str = "CloudMachineSetupProposal";
/// Apply a proposal: save its setup script and repositories, then rebuild.
pub const CLOUD_MACHINE_SETUP_APPLY: &str = "CloudMachineSetupApply";
pub const CLOUD_MACHINE_SETUP_DISCARD: &str = "CloudMachineSetupDiscard";
pub const CLOUD_PROJECT_SECRETS: &str = "CloudProjectSecrets";
pub const CLOUD_PROJECT_SECRET_SAVE: &str = "CloudProjectSecretSave";
pub const CLOUD_PROJECT_SECRET_REVOKE: &str = "CloudProjectSecretRevoke";
pub const CLOUD_IMAGE: &str = "CloudImage";
pub const CLOUD_IMAGE_BUILD: &str = "CloudImageBuild";
pub const CLOUD_IMAGE_DELETE: &str = "CloudImageDelete";

/// Ensure observation without changing an existing watch or repair permission.
pub const OBSERVE_PR_WATCH: &str = "ObservePrWatch";
pub const SET_PR_WATCH: &str = "SetPrWatch";
pub const WATCH_PR_WATCHES: &str = "WatchPrWatches";
/// Host-wide auto-fix defaults for new watches (`PrWatchDefaults`).
pub const GET_PR_WATCH_DEFAULTS: &str = "GetPrWatchDefaults";
pub const SET_PR_WATCH_DEFAULTS: &str = "SetPrWatchDefaults";
/// Branch prefix, branch naming and how pull requests open on this host
/// (`pull_request_settings::GitDefaults`).
pub const GET_GIT_DEFAULTS: &str = "GetGitDefaults";
pub const SET_GIT_DEFAULTS: &str = "SetGitDefaults";
/// Pull requests owned by chats on this engine (`{chatId?}`); streams updates.
pub const WATCH_PULL_REQUEST_LINKS: &str = "WatchPullRequestLinks";
/// Make a chat the owner of a pull request (`{chatId, url}` or
/// `{chatId, repository, number|branch}`, optional `source`).
pub const CLAIM_PULL_REQUEST: &str = "ClaimPullRequest";
/// Stop a chat owning a pull request (`{chatId, url}`).
pub const RELEASE_PULL_REQUEST: &str = "ReleasePullRequest";
/// Change which pull request events wake an owning chat (`{chatId, url, policy}`).
pub const SET_PULL_REQUEST_POLICY: &str = "SetPullRequestPolicy";
/// A phone asks this computer to report its chats' progress for the lock
/// screen, or to stop (`phone_progress::FollowPhone`).
pub const FOLLOW_PHONE_PROGRESS: &str = "FollowPhoneProgress";
/// Widgets agents made on this computer for a phone's Home Screen
/// (`phone_widgets`). An agent saves one from its running turn; phones read
/// and delete them.
pub const SAVE_PHONE_WIDGET: &str = "SavePhoneWidget";
pub const DELETE_PHONE_WIDGET: &str = "DeletePhoneWidget";
pub const LIST_PHONE_WIDGETS: &str = "ListPhoneWidgets";
/// A pull request's stack and whether it needs restacking (`PullRequestRequest`).
pub const GET_PULL_REQUEST_STACK: &str = "GetPullRequestStack";
/// Open a pull request on top of another, with its own branch, worktree and chat.
pub const START_STACKED_PULL_REQUEST: &str = "StartStackedPullRequest";
/// Rebase the pull requests above a changed or merged one (`PullRequestRequest`).
pub const RESTACK_PULL_REQUESTS: &str = "RestackPullRequests";
/// Merge a whole stack from the bottom up (`MergeQueueRequest`).
pub const MERGE_PULL_REQUEST_STACK: &str = "MergePullRequestStack";
/// Merge a pull request when it is ready, in queue order (`MergeQueueRequest`).
pub const ADD_TO_MERGE_QUEUE: &str = "AddToMergeQueue";
/// Take a pull request out of the queue, or clear its finished entry.
pub const REMOVE_FROM_MERGE_QUEUE: &str = "RemoveFromMergeQueue";
/// Restacks and queue entries on this engine (`PullRequestFlows`).
pub const WATCH_PULL_REQUEST_FLOWS: &str = "WatchPullRequestFlows";
/// The comments being written on a pull request and what the account may do (`PullRequestReview`).
pub const WATCH_PULL_REQUEST_REVIEW: &str = "WatchPullRequestReview";
/// Change what is kept of a review here (`EditPullRequestReview`); never reaches GitHub.
pub const EDIT_PULL_REQUEST_REVIEW: &str = "EditPullRequestReview";
/// Post a review, or one of its comments (`SendPullRequestReview`).
pub const SEND_PULL_REQUEST_REVIEW: &str = "SendPullRequestReview";
/// Continue here a review that was started on GitHub (`PullRequestReviewRequest`).
pub const IMPORT_PULL_REQUEST_REVIEW: &str = "ImportPullRequestReview";
/// Resolve or reopen a thread on GitHub (`SetReviewThreadResolved`).
pub const SET_REVIEW_THREAD_RESOLVED: &str = "SetReviewThreadResolved";
/// Mark files as viewed on GitHub, or not (`SetPullRequestFilesViewed`).
pub const SET_PULL_REQUEST_FILES_VIEWED: &str = "SetPullRequestFilesViewed";
/// Read cloud Git & pull request settings (personal, org defaults, effective, bot identity).
pub const GET_GIT_PR_SETTINGS: &str = "GetGitPrSettings";
/// Update personal Git commit identity and pull request policy overrides.
pub const SET_PERSONAL_GIT_PR_SETTINGS: &str = "SetPersonalGitPrSettings";
/// Update organization-wide pull request and review bot defaults (owner/admin only).
pub const SET_ORG_GIT_PR_SETTINGS: &str = "SetOrgGitPrSettings";
/// Explicit controller admission; never a guest RPC fallback.
pub const CLOUD_TASK_COMMAND: &str = "CloudTaskCommand";
/// The server's message routes, passed through and never kept
/// (`crates/engine/src/cloud/messages.rs`). Every call names its conversation:
/// `{expectedAccountId, expectedOrganizationId?, workspaceId, sessionId}`.
/// Any error is no answer: send the same call again.
///
/// `{…, submit: Submit}` → `{receipt: Receipt}` or `{refusal: Refusal}`.
pub const SUBMIT_MESSAGE: &str = "SubmitMessage";
/// `{…, messageId, act: Act}` → `{receipt: Receipt}` or `{refusal: Refusal}`.
pub const ACT_ON_MESSAGE: &str = "ActOnMessage";
/// `{…, since?, ids?: [messageId], limit?: 1..=200}` → `Records`.
pub const READ_MESSAGES: &str = "ReadMessages";
/// The error of a message call the server did not answer.
pub const MESSAGE_NO_ANSWER: &str = "cloud_message_no_answer";

/// Save a message for a cloud conversation on this device and send it until
/// the server answers ([`outbox::Send`] → [`outbox::Row`]). Desktop only.
pub const OUTBOX_SEND: &str = "OutboxSend";
/// A conversation's unsent messages, records and settings, now and on every
/// change ([`outbox::Watch`] → stream of [`outbox::Watched`]).
pub const OUTBOX_WATCH: &str = "OutboxWatch";
/// A refused or cancelled message is saved in a draft ([`outbox::Ack`]).
pub const OUTBOX_ACK: &str = "OutboxAck";
/// Upload a draft's file ahead of its message ([`outbox::Prepare`] → stream
/// of [`outbox::Prepared`]).
pub const OUTBOX_PREPARE: &str = "OutboxPrepare";

/// Scoped API-owned workspace asset transfer; does not acquire execution.
pub const CLOUD_TASK_ASSET: &str = "CloudTaskAsset";

pub const SLACK_CONNECTIONS: &str = "SlackConnections";
pub const SLACK_CONNECT: &str = "SlackConnect";
pub const SLACK_DISCONNECT: &str = "SlackDisconnect";
/// Change the repository, agent and model new Slack threads use.
pub const SLACK_UPDATE: &str = "SlackUpdate";
/// Accept or decline a Slack sign-in that is waiting for confirmation in Zuse.
pub const SLACK_CONFIRM: &str = "SlackConfirm";
/// Slack channels the connected Slack workspaces offer for linking a chat.
pub const SLACK_CHANNELS: &str = "SlackChannels";
/// The Slack thread a chat is linked to, if any (`{chatId}`).
pub const SLACK_CHAT_LINK: &str = "SlackChatLink";
/// Link a chat to a new thread in a Slack channel (`{chatId, teamId, channelId}`).
pub const SLACK_CHAT_LINK_CREATE: &str = "SlackChatLinkCreate";
/// Turn mirroring of a linked chat on or off (`{chatId, sync}`).
pub const SLACK_CHAT_LINK_UPDATE: &str = "SlackChatLinkUpdate";
/// Unlink a chat from its Slack thread (`{chatId}`).
pub const SLACK_CHAT_LINK_REMOVE: &str = "SlackChatLinkRemove";
/// Account/workspace-level Discord OAuth app connections (`GET /v1/cloud/discord`).
pub const DISCORD_CONNECTIONS: &str = "DiscordConnections";
/// Start Discord OAuth app installation (`{install?: bool}`).
pub const DISCORD_CONNECT: &str = "DiscordConnect";
/// Confirm or decline a pending Discord OAuth installation (`{pendingId, accept}`).
pub const DISCORD_CONFIRM: &str = "DiscordConfirm";
/// Disconnect a Discord server (`{guildId}`).
pub const DISCORD_DISCONNECT: &str = "DiscordDisconnect";
/// A cloud Intern's Discord bot and the caller's linked Discord account
/// (`{cloudWorkspaceId, internId}`).
pub const DISCORD_INTERN: &str = "DiscordIntern";
/// Connect Discord, choose the servers where people can tag the Intern, or
/// manage its own bot (`{cloudWorkspaceId, internId, action}` plus the
/// action's fields: `install`, `pendingId`, `accept`, `guildId`, `on`, `token`).
pub const DISCORD_INTERN_CHANGE: &str = "DiscordInternChange";

pub const PUBLISH_OUTPUT: &str = "PublishOutput";
pub const LIST_PUBLICATIONS: &str = "ListPublications";
pub const UNPUBLISH_OUTPUT: &str = "UnpublishOutput";
/// Switch a publication this computer created between private and public.
pub const SET_OUTPUT_VISIBILITY: &str = "SetOutputVisibility";

pub const CONFIGURE_PREVIEW: &str = "ConfigurePreview";

pub const LIST_PREVIEWS: &str = "ListPreviews";
// Subscription-backed review runs, owned and executed by the addressed device.
pub const START_CODE_REVIEW: &str = "StartCodeReview";
pub const LIST_CODE_REVIEWS: &str = "ListCodeReviews";
pub const GET_CODE_REVIEW: &str = "GetCodeReview";
pub const CANCEL_CODE_REVIEW: &str = "CancelCodeReview";
pub const GET_CODE_REVIEW_SETUP: &str = "GetCodeReviewSetup";

pub const CLOUD_WORKSPACE_NAME_UPDATE: &str = "CloudWorkspaceNameUpdate";
pub const CLOUD_WORKSPACE_DELETION: &str = "CloudWorkspaceDeletion";
pub const CLOUD_WORKSPACE_DELETION_REQUEST: &str = "CloudWorkspaceDeletionRequest";
pub const CLOUD_WORKSPACE_AUTOMATIONS: &str = "CloudWorkspaceAutomations";
pub const CLOUD_WORKSPACE_AUTOMATION_SAVE: &str = "CloudWorkspaceAutomationSave";
pub const CLOUD_WORKSPACE_AUTOMATION_TRIGGER: &str = "CloudWorkspaceAutomationTrigger";
pub const CLOUD_WORKSPACE_AUTOMATION_RUNS: &str = "CloudWorkspaceAutomationRuns";

pub const CLOUD_MODEL_POLICY: &str = "CloudModelPolicy";
pub const CLOUD_MODEL_POLICY_UPDATE: &str = "CloudModelPolicyUpdate";
pub const CLOUD_MODEL_PREFERENCES: &str = "CloudModelPreferences";
pub const CLOUD_MODEL_PREFERENCES_UPDATE: &str = "CloudModelPreferencesUpdate";

/// Profile-pinned content eligibility; billing/account controls remain available.
pub const WATCH_WORKSPACE_CONTENT_ACCESS: &str = "WatchWorkspaceContentAccess";
