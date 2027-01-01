//! Agent-side wire types: harness identity, run requests, streaming events, tool calls.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub enum HarnessId {
    CustomAcp(crate::custom_acp::CustomAcpId),
    Zuse,
    ClaudeCode,
    Codex,
    Cursor,
    /// Gemini CLI through its native ACP server.
    Gemini,
    /// Kiro CLI through its native ACP server.
    Kiro,
    /// Cognition's Devin agent, driven over ACP (`devin acp`).
    Devin,
    /// xAI's Grok Build agent, driven over ACP (`grok agent stdio`).
    Grok,
    /// Nous Research's Hermes Agent, driven over ACP (`hermes acp`).
    Hermes,
    /// The Pi coding agent (pi.dev), driven over its native JSONL RPC protocol.
    Pi,
    /// Oh My Pi (omp.sh), driven over its ACP server (`omp acp`).
    OhMyPi,
    /// SST's opencode agent, driven natively over its own HTTP/SSE server
    /// protocol (`opencode serve` — the same wire the opencode desktop app
    /// speaks).
    Opencode,
    /// google's antigravity agent over acp (`agy_acp_server`, installed from
    /// its pinned release archive).
    Antigravity,
    /// Meta's Muse Code agent, driven over its native stdio session protocol
    /// (`muse serve`).
    Muse,
    ClaudeProxy,
    /// Test harness; never shown in production pickers.
    Mock,
}

/// Per-device preferences for the short text Zuse writes: session titles,
/// commit messages, and pull request titles and descriptions.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct TitleSettings {
    /// None follows the session harness, using a supported installed fallback.
    pub harness: Option<HarnessId>,
    /// None selects the cheapest model offered by the selected harness.
    pub model: Option<String>,
    /// How the user wants commit messages and pull requests written. A host
    /// that writes them always answers with it; None in a change keeps it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub git_instructions: Option<String>,
}

impl TitleSettings {
    /// The most `git_instructions` may hold, in characters.
    pub const GIT_INSTRUCTIONS_MAX: usize = 4_000;
}

/// Durable user preference for one agent's independently-installed CLI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum HarnessUpdatePolicy {
    /// Check and surface an update, but never mutate the installation without
    /// an explicit action.
    #[default]
    Notify,
    /// Apply a discovered update after the harness execution gate becomes idle.
    AutoWhenIdle,
    /// Do not probe or update this harness.
    Off,
}

/// Best-effort classification of the installation that owns an agent CLI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum HarnessInstallSource {
    Npm,
    Homebrew,
    Cargo,
    Vendor,
    ManagedByZuse,
    #[default]
    Unknown,
}

/// The externally visible harness-update state machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum HarnessUpdatePhase {
    Dormant,
    Checking,
    Current,
    Available,
    WaitingForIdle,
    Preparing,
    Downloading,
    Installing,
    Verifying,
    Updated,
    ManualActionRequired,
    Failed,
}

/// Real provider progress only. An absent value means the UI must render an
/// indeterminate activity indicator rather than inventing a percentage.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HarnessUpdateProgress {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completed_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

/// Why an agent update or check stopped, so clients can pick wording and
/// actions without parsing installer output. Unknown future codes read as
/// [`HarnessUpdateFailureCode::Unknown`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HarnessUpdateFailureCode {
    /// Another process (an updater, git, a package manager or another Zuse)
    /// was using the agent's files.
    Busy,
    /// A restart or shutdown stopped the update partway.
    Interrupted,
    Network,
    Permission,
    DiskFull,
    TimedOut,
    /// The active CLI could not be verified against the requested release.
    VerificationFailed,
    #[default]
    #[serde(other)]
    Unknown,
}

impl HarnessUpdateFailureCode {
    /// Failures that usually clear on their own, worth retrying quietly
    /// before telling anyone.
    pub fn is_transient(self) -> bool {
        matches!(self, Self::Busy | Self::Network)
    }

    /// One plain sentence about what happened during `step`, without the
    /// agent's name (surfaces already show it) or any command output.
    pub fn summary(self, step: HarnessUpdateStep) -> &'static str {
        let check = step == HarnessUpdateStep::Check;
        match self {
            Self::Busy => "Another process was using its files. Try again in a moment.",
            Self::Interrupted if check => "A restart interrupted the check. Try again.",
            Self::Interrupted => "A restart interrupted the update. Try again.",
            Self::Network if check => {
                "Couldn’t reach the update server. Check your connection and try again."
            }
            Self::Network => {
                "Couldn’t reach the download server. Check your connection and try again."
            }
            Self::Permission if check => "Zuse doesn’t have permission to access its files.",
            Self::Permission => {
                "Zuse doesn’t have permission to change its files. Update it from a terminal."
            }
            Self::DiskFull => "Your disk is full. Free up space and try again.",
            Self::TimedOut if check => "The check took too long and was stopped. Try again.",
            Self::TimedOut => "The update took too long and was stopped. Try again.",
            Self::VerificationFailed => {
                "Couldn’t verify the requested update. Check the update details."
            }
            Self::Unknown if check => "Couldn’t check for updates.",
            Self::Unknown => "The update didn’t finish.",
        }
    }

    /// Best-effort reading of installer, git, package-manager and engine
    /// error text. Order matters: the most specific causes win.
    pub fn classify(raw: &str) -> Self {
        let text = raw.to_ascii_lowercase();
        let any = |needles: &[&str]| needles.iter().any(|needle| text.contains(needle));
        if any(&["no space left on device", "enospc", "disk quota exceeded"]) {
            Self::DiskFull
        } else if any(&[
            "permission denied",
            "eacces",
            "operation not permitted",
            "eperm",
        ]) {
            Self::Permission
        } else if any(&[
            "index.lock",
            "another git process",
            "already in progress",
            "another zuse process",
            "has already locked",
            "is locked by",
            "resource temporarily unavailable",
            "ebusy",
            "text file busy",
        ]) {
            Self::Busy
        } else if any(&[
            "could not resolve host",
            "temporary failure in name resolution",
            "getaddrinfo",
            "enotfound",
            "econnreset",
            "econnrefused",
            "etimedout",
            "enetunreach",
            "network is unreachable",
            "connection refused",
            "connection reset",
            "failed to connect",
            "unable to access 'http",
            "error sending request",
        ]) {
            Self::Network
        } else if any(&[
            "update ended before verification",
            "signal: 9",
            "signal: 15",
            "sigkill",
            "sigterm",
        ]) {
            Self::Interrupted
        } else if any(&["older than expected", "post-update verification failed:"]) {
            Self::VerificationFailed
        } else if text.contains("timed out") {
            Self::TimedOut
        } else {
            Self::Unknown
        }
    }
}

/// Which step of keeping an agent current failed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HarnessUpdateStep {
    /// Installing a new version.
    Install,
    /// Looking up the installed and latest versions. Older engines don't say
    /// which step failed; their failures read as checks, as older apps
    /// labelled them.
    #[default]
    #[serde(other)]
    Check,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HarnessUpdateFailure {
    /// One plain sentence for people. Never raw command output; that goes in
    /// [`Self::details`].
    pub message: String,
    #[serde(default)]
    pub retryable: bool,
    /// Older engines omit this; it then reads as `Unknown`.
    #[serde(default)]
    pub code: HarnessUpdateFailureCode,
    #[serde(default)]
    pub step: HarnessUpdateStep,
    /// The raw error (command output, paths) for "Copy details" and logs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub details: Option<String>,
}

impl HarnessUpdateFailure {
    /// Turns raw error text from `step` into a classified failure. Short
    /// sentences the engine wrote itself are kept as the message; installer
    /// output is replaced by the code's summary and kept only in `details`.
    pub fn from_raw(step: HarnessUpdateStep, raw: impl Into<String>, retryable: bool) -> Self {
        let raw: String = raw.into();
        let code = HarnessUpdateFailureCode::classify(&raw);
        let trimmed = raw.trim();
        let message = if code == HarnessUpdateFailureCode::Unknown && is_plain_sentence(trimmed) {
            sentence(trimmed)
        } else {
            code.summary(step).to_owned()
        };
        let details = (!trimmed.is_empty() && trimmed != message).then(|| trimmed.to_owned());
        Self {
            message,
            retryable,
            code,
            step,
            details,
        }
    }

    /// Whether the message is only the generic "didn't finish" line, so a
    /// surface that already says that can leave it out.
    pub fn is_generic(&self) -> bool {
        self.message == HarnessUpdateFailureCode::Unknown.summary(self.step)
    }
}

/// Whether engine-authored text is fit to show as is: one short line that
/// is not command output and names no file paths.
fn is_plain_sentence(text: &str) -> bool {
    !text.is_empty()
        && text.chars().count() <= 160
        && !text.contains('\n')
        && !text.contains(" exited with ")
        && !text.split_whitespace().any(looks_like_path)
}

/// A Unix (`/…`, `~/…`), Windows drive (`C:\…`, `C:/…`) or UNC (`\\host\…`)
/// path, ignoring quotes and punctuation around it. Any backslash counts:
/// plain sentences don't use them.
fn looks_like_path(word: &str) -> bool {
    let word = word.trim_matches(|c: char| !c.is_alphanumeric() && !matches!(c, '/' | '~' | '\\'));
    let mut chars = word.chars();
    let drive = matches!(
        (chars.next(), chars.next(), chars.next()),
        (Some(letter), Some(':'), Some('/' | '\\')) if letter.is_ascii_alphabetic()
    );
    drive || word.contains('\\') || word.starts_with('/') || word.starts_with("~/")
}

fn sentence(text: &str) -> String {
    let mut chars = text.chars();
    let mut out: String = chars
        .next()
        .map(|first| first.to_uppercase().chain(chars).collect())
        .unwrap_or_default();
    if !out.ends_with(['.', '!', '?']) {
        out.push('.');
    }
    out
}

/// One row in the device-local harness-update stream.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HarnessUpdateStatus {
    pub harness: HarnessId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub installed_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel: Option<String>,
    #[serde(default)]
    pub source: HarnessInstallSource,
    #[serde(default)]
    pub policy: HarnessUpdatePolicy,
    pub phase: HarnessUpdatePhase,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress: Option<HarnessUpdateProgress>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checked_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<HarnessUpdateFailure>,
    /// Whether this device can safely apply the update without guessing which
    /// package manager owns the installation. Older engines omit this field,
    /// so clients must default to the conservative read-only behavior.
    #[serde(default)]
    pub can_apply: bool,
    /// Provider command shown when mutation cannot be safely automated.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manual_command: Option<String>,
}

impl HarnessUpdateStatus {
    /// Only a discovered, host-owned release can start an installation.
    pub fn can_start_update(&self) -> bool {
        self.can_apply
            && matches!((&self.installed_version, &self.latest_version), (Some(installed), Some(latest)) if !installed.is_empty() && !latest.is_empty() && installed != latest)
            && (self.phase == HarnessUpdatePhase::Available
                || (self.phase == HarnessUpdatePhase::Failed
                    && self.error.as_ref().is_some_and(|error| error.retryable)))
    }

    /// Home notices describe discovered releases or an update in progress.
    /// Manual checks remain available in Settings without implying that a
    /// newer release exists.
    pub fn show_update_notice(&self) -> bool {
        matches!(
            self.phase,
            HarnessUpdatePhase::Available
                | HarnessUpdatePhase::WaitingForIdle
                | HarnessUpdatePhase::Preparing
                | HarnessUpdatePhase::Downloading
                | HarnessUpdatePhase::Installing
                | HarnessUpdatePhase::Verifying
                | HarnessUpdatePhase::Updated
                | HarnessUpdatePhase::Failed
        )
    }
}

#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Serialize,
    Deserialize,
    ts_rs::TS,
    schemars::JsonSchema,
)]
#[serde(rename_all = "lowercase")]
pub enum ReasoningLevel {
    Minimal,
    Low,
    Medium,
    High,
    XHigh,
    Max,
    Ultra,
    /// xhigh + harness-specific setting.
    Ultracode,
    /// Prompt-prefix driven (Claude).
    Ultrathink,
    /// Long-running tasks on supported Codex models.
    Persistent,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SandboxLevel {
    /// Ask before restricted actions. Chats stored with the retired
    /// `read-only` level load here; plan mode is now [`RunRequest::plan`].
    #[default]
    #[serde(alias = "read-only")]
    WorkspaceWrite,
    /// "Approve for me": workspace writes, with the agent's own automatic
    /// approver deciding escalations (Claude Code's `auto` permission mode,
    /// Codex's `auto_review` approvals reviewer). Agents without one fall
    /// back to [`SandboxLevel::WorkspaceWrite`]'s ask-first behaviour; see
    /// [`SandboxLevel::automatic_review_support`]. Serialized as `auto`;
    /// older hosts that predate it cannot parse a chat stored with it.
    #[serde(alias = "auto-review")]
    Auto,
    DangerFullAccess,
}

impl SandboxLevel {
    /// Whether this level lets the agent's automatic approver decide.
    pub fn automatic_review(self) -> bool {
        self == Self::Auto
    }

    /// Whether `harness` maps [`SandboxLevel::Auto`] to a native automatic
    /// approver. `Err` carries the reason shown beside the disabled option.
    pub fn automatic_review_support(harness: &HarnessId) -> Result<(), &'static str> {
        match harness {
            HarnessId::ClaudeCode | HarnessId::Codex | HarnessId::Antigravity | HarnessId::Mock => {
                Ok(())
            }
            _ => Err("Not available for this agent"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SteeringMode {
    /// Steer delivered at the next step boundary within the live turn.
    StepBoundary,
    /// Steer delivered only between turns.
    TurnBoundary,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Model {
    pub id: String,
    pub label: String,
    /// Short tagline rendered under the name in the model picker (11px muted),
    /// mirroring the Electron app's `ModelInfo.description`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// A level a newer peer added is dropped, never the whole catalog.
    #[serde(default, deserialize_with = "crate::skew::known_items")]
    pub reasoning_levels: Vec<ReasoningLevel>,
    #[serde(default, deserialize_with = "crate::skew::known_items")]
    pub options: Vec<ModelOption>,
    /// The account's plan covers this credit model: it runs without
    /// spending credits. Set only by the server's credit catalog; absent
    /// (false) everywhere else, and ignored by older peers.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unlimited: bool,
}

impl Model {
    /// The reasoning level a run uses when none is picked: High when the
    /// ladder offers it, else Medium, else the ladder's first entry. `None`
    /// only for ladder-less models (e.g. Haiku's thinking toggle instead).
    pub fn default_reasoning(&self) -> Option<ReasoningLevel> {
        default_reasoning(&self.reasoning_levels)
    }
}

/// See [`Model::default_reasoning`].
pub fn default_reasoning(ladder: &[ReasoningLevel]) -> Option<ReasoningLevel> {
    if ladder.contains(&ReasoningLevel::High) {
        return Some(ReasoningLevel::High);
    }
    if ladder.contains(&ReasoningLevel::Medium) {
        return Some(ReasoningLevel::Medium);
    }
    ladder.first().copied()
}

/// A model ID the user added for a provider (Settings → Providers → Models).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomModel {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

/// One provider's model choices on a device: hidden catalog models and
/// added model IDs.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderModelPrefs {
    #[serde(default)]
    pub hidden: Vec<String>,
    #[serde(default)]
    pub custom: Vec<CustomModel>,
}

/// A model as Settings lists it: the full catalog plus added IDs, flagged.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderModel {
    pub id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default)]
    pub custom: bool,
    #[serde(default)]
    pub hidden: bool,
}

/// Run option naming a Claude request's connection: the CLIProxyAPI
/// (`proxy`), else the CLI's own login. The host stamps it with the endpoint's
/// identity (`direct`, `proxy-<id>`) before launch. Its environment is fixed
/// at spawn, so a different value needs a new process.
pub const CLAUDE_CONNECTION_OPTION: &str = "zuseClaudeConnection";
pub const CLAUDE_COMPUTER_CONNECTION: &str = "computer";

/// Saved device account selected for this chat; never contains credentials.
/// On a cloud computer it names one of the account's cloud connections
/// ([`cloud_account`]) instead.
pub const AGENT_ACCOUNT_OPTION: &str = "zuseAgentAccount";

/// The cloud connection picked in a chat's settings, if any. An account saved
/// on a device is never one: its id has no such prefix.
pub fn cloud_account(options: &serde_json::Map<String, serde_json::Value>) -> Option<&str> {
    options
        .get(AGENT_ACCOUNT_OPTION)?
        .as_str()
        .filter(|id| id.starts_with("connection_") && id.len() <= 512)
        .filter(|id| !id.chars().any(char::is_control))
}

/// Client opt-in for predicting the next composer prompt after a completed turn.
/// Engine-internal runs (titles, side chats, automations) never set it.
pub const PROMPT_SUGGESTIONS_OPTION: &str = "zusePromptSuggestions";

pub fn claude_connection_options(
    options: &serde_json::Map<String, serde_json::Value>,
) -> serde_json::Map<String, serde_json::Value> {
    [AGENT_ACCOUNT_OPTION, CLAUDE_CONNECTION_OPTION]
        .into_iter()
        .find_map(|option| {
            options
                .get_key_value(option)
                .filter(|(_, value)| !value.is_null())
        })
        .map(|(option, value)| (option.clone(), value.clone()))
        .into_iter()
        .collect()
}

/// `Proxy`: the device ran every Claude chat through its proxy before the
/// proxy had its own picker entry; those chats name it since.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ClaudeConnectionMode {
    /// The CLI's own claude.ai login (Accounts).
    #[default]
    Account,
    /// A local Anthropic-compatible proxy the user runs.
    Proxy,
}

/// Whether the configured proxy answered just now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ProxyHealth {
    Connected,
    Unreachable,
    Rejected,
}

/// One built-in API-key connection of the Zuse agent (`GetModelApiKeys` /
/// `SetModelApiKey` reply rows). The key itself never leaves the engine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelApiKey {
    pub id: String,
    pub label: String,
    pub description: String,
    /// A key is saved in Zuse for this connection.
    #[serde(default)]
    pub has_key: bool,
    /// The saved key is this 1Password reference.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secret_reference: Option<String>,
    /// Variable read when no key is saved.
    pub environment_variable: String,
    /// No key is saved, but the variable is set in the engine's environment.
    #[serde(default)]
    pub from_environment: bool,
    #[serde(default)]
    pub models: Vec<String>,
    pub console_url: String,
}

/// Wire protocol spoken by a user-configured inference endpoint.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum InferenceProtocol {
    #[default]
    ChatCompletions,
    Responses,
    Messages,
}

/// One model exposed by a user-configured inference endpoint.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InferenceEndpointModel {
    pub id: String,
    pub label: String,
    #[serde(default = "default_inference_context_window")]
    pub context_window_tokens: u64,
}

fn default_inference_context_window() -> u64 {
    128_000
}

/// Public metadata for one user-configured inference endpoint
/// (`ListInferenceEndpoints` / `SaveInferenceEndpoint` / `DeleteInferenceEndpoint`).
/// The API key never leaves the engine; `has_key` reports whether one is stored.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InferenceEndpoint {
    pub id: String,
    pub label: String,
    /// Normalized base or full endpoint URL (e.g. `https://ai-gateway.vercel.sh/v1`).
    pub endpoint: String,
    pub protocol: InferenceProtocol,
    #[serde(default)]
    pub has_key: bool,
    /// The saved key is this 1Password reference.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secret_reference: Option<String>,
    /// Whether this endpoint is synced to Zuse Cloud workspaces (always false for
    /// loopback HTTP and for a key in 1Password).
    #[serde(default)]
    pub cloud_sync: bool,
    /// Optional preset identifier (e.g. `"vercel-token-pass"`, `"openrouter"`, `"local"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preset: Option<String>,
    #[serde(default)]
    pub models: Vec<InferenceEndpointModel>,
}

/// Parameters for `SaveInferenceEndpoint`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveInferenceEndpointRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    pub label: String,
    pub endpoint: String,
    #[serde(default)]
    pub protocol: InferenceProtocol,
    /// `None` keeps an existing saved key on edit; `Some("")` clears it; `Some(k)` saves `k`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_key: Option<String>,
    #[serde(default)]
    pub cloud_sync: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preset: Option<String>,
    /// Optional explicit model list; when empty, the engine probes `GET <base>/models`.
    #[serde(default)]
    pub models: Vec<InferenceEndpointModel>,
}

/// Reply from `ProbeInferenceEndpoint`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProbeInferenceEndpointResult {
    pub endpoint: String,
    pub models: Vec<InferenceEndpointModel>,
}

/// `GetClaudeConnection` / `SetClaudeConnection` reply. The access key never
/// leaves the engine; `has_key` says whether one is saved.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClaudeConnection {
    pub mode: ClaudeConnectionMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    #[serde(default)]
    pub has_key: bool,
    /// The saved key is this 1Password reference.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secret_reference: Option<String>,
    #[serde(default)]
    pub saved: bool,
    #[serde(default)]
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub health: Option<ProxyHealth>,
    /// Why the proxy isn't usable, in words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelOption {
    pub id: String,
    pub label: String,
    pub choices: Vec<ModelOptionChoice>,
    pub default_choice: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelOptionChoice {
    pub id: String,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunRequest {
    pub prompt: String,
    /// The harness picked at send time. Rides the command plane so
    /// claim-on-first-command (chat row still in flight on the registry
    /// channel) dispatches — and records — the picked harness instead of the
    /// engine default. Additive + serde-defaulted for wire compat.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub harness: Option<HarnessId>,
    pub model: Option<String>,
    pub reasoning: Option<ReasoningLevel>,
    /// Harness-specific option selections (option id -> choice id), JSON round-tripped.
    #[serde(default)]
    pub model_options: serde_json::Map<String, serde_json::Value>,
    pub cwd: String,
    pub sandbox: SandboxLevel,
    /// Plan mode: the agent inspects and proposes without changing files.
    /// Independent of the access level. Engine-internal runs that must not
    /// write (titles, coordinators) set it too. Additive + serde-defaulted.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub plan: bool,
    #[serde(default)]
    pub auto_approve: bool,
    /// Harness-native session id to resume, if any.
    pub resume: Option<String>,
    /// Absolute paths of image attachments already staged on the run device
    /// (composer uploads: UploadChunk/UploadCommit → durable path). The same
    /// paths also ride the prompt text as `Attached images (local files …)`
    /// refs (zuse's `withAttachments` transport — that's what persists in the
    /// doc); this field additionally lets a harness inline the bytes as image
    /// content blocks. Additive + serde-defaulted for wire compat.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<String>,
    /// Host-side isolated-worktree creation (see [`WorktreeSpec`]): when set,
    /// the HOST materializes the worktree at command-drain time and runs there
    /// instead of `cwd`. Additive + serde-defaulted for wire compat — an old
    /// host ignores it and runs in `cwd` (the repo's main checkout).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree: Option<WorktreeSpec>,
    /// Zuse's own MCP server, injected by the HOST engine as it starts the
    /// run: the `zuse mcp` subcommand of this same binary, pointed at the
    /// engine's loopback IPC and stamped with the originating chat so the
    /// agent can spawn, read, and message side chats. Additive +
    /// serde-defaulted — an old host leaves it unset and the agent simply has
    /// no Zuse tools; title runs never carry it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp: Option<McpServer>,
}

impl RunRequest {
    /// Bypassing approvals requires both explicit full access and the opt-in.
    /// A stale auto-approval flag must never weaken a restricted sandbox,
    /// and plan mode never approves tools on the agent's behalf.
    pub fn auto_approves_tools(&self) -> bool {
        self.auto_approve && !self.plan && self.sandbox == SandboxLevel::DangerFullAccess
    }

    /// Whether the caller asked this turn's provider to predict a follow-up prompt
    /// once the turn completes.
    pub fn prompt_suggestions_enabled(&self) -> bool {
        self.model_options
            .get(PROMPT_SUGGESTIONS_OPTION)
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false)
    }
}

#[cfg(test)]
mod access_posture_tests {
    use super::*;
    #[test]
    fn approval_bypass_requires_both_full_access_and_explicit_opt_in() {
        for sandbox in [
            SandboxLevel::WorkspaceWrite,
            SandboxLevel::Auto,
            SandboxLevel::DangerFullAccess,
        ] {
            for enabled in [false, true] {
                let request: RunRequest = serde_json::from_value(serde_json::json!({"prompt":"test","cwd":"/tmp","sandbox":sandbox,"autoApprove":enabled})).unwrap();
                assert_eq!(
                    request.auto_approves_tools(),
                    sandbox == SandboxLevel::DangerFullAccess && enabled
                );
            }
        }
        let planned: RunRequest = serde_json::from_value(serde_json::json!({"prompt":"test","cwd":"/tmp","sandbox":"danger-full-access","autoApprove":true,"plan":true})).unwrap();
        assert!(!planned.auto_approves_tools());
    }

    #[test]
    fn sandbox_levels_round_trip_and_keep_legacy_words() {
        for (level, word) in [
            (SandboxLevel::WorkspaceWrite, "workspace-write"),
            (SandboxLevel::Auto, "auto"),
            (SandboxLevel::DangerFullAccess, "danger-full-access"),
        ] {
            assert_eq!(
                serde_json::to_value(level).unwrap(),
                serde_json::json!(word)
            );
            assert_eq!(
                serde_json::from_value::<SandboxLevel>(serde_json::json!(word)).unwrap(),
                level
            );
        }
        assert_eq!(
            serde_json::from_value::<SandboxLevel>(serde_json::json!("auto-review")).unwrap(),
            SandboxLevel::Auto
        );
        assert_eq!(
            serde_json::from_value::<SandboxLevel>(serde_json::json!("read-only")).unwrap(),
            SandboxLevel::WorkspaceWrite
        );
        let legacy: crate::ChatConfig =
            serde_json::from_value(serde_json::json!({"harness":"codex","sandbox":"read-only"}))
                .unwrap();
        assert_eq!(legacy.sandbox, SandboxLevel::WorkspaceWrite);
        assert!(!legacy.plan);
        let config: crate::ChatConfig =
            serde_json::from_value(serde_json::json!({"harness":"codex","sandbox":"auto"}))
                .unwrap();
        assert!(config.sandbox.automatic_review());
        assert!(SandboxLevel::automatic_review_support(&HarnessId::Codex).is_ok());
        assert!(SandboxLevel::automatic_review_support(&HarnessId::ClaudeCode).is_ok());
        assert!(SandboxLevel::automatic_review_support(&HarnessId::Cursor).is_err());
    }
}

/// A stdio MCP server the harness should add to the agent's session, on top
/// of whatever the user configured. Each driver spells it in its own dialect
/// (Claude `--mcp-config`, ACP `session/new` `mcpServers`, Codex
/// `mcp_servers.*` config overrides).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpServer {
    pub name: String,
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env: std::collections::BTreeMap<String, String>,
}

/// Isolated-worktree directive riding [`RunRequest`]. The worktree is created
/// by the HOST while draining the queued Run — not by the sender over a
/// blocking CreateWorktree RPC — so the send path stays durable: a lost relay
/// frame can't wedge the composer on "Sending…" while the session runs anyway
/// (2026-08-18 user report).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeSpec {
    /// The repo whose worktree to create (the space's folder on the host).
    pub repo_path: String,
    /// Base ref the fresh `zuse/<name>` branch is created off.
    pub base: String,
    /// Owning project used to resolve host-local setup Actions. Optional for
    /// wire compatibility with clients that only request worktree creation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub space_id: Option<String>,
}

/// Where a host is while materializing a [`WorktreeSpec`], reported through
/// the non-durable setup handoff so the sender can show it above the
/// composer. `branch` names the base the worktree is created from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "phase", rename_all = "camelCase")]
pub enum WorktreeProgress {
    /// Fetching `branch` from its remote.
    #[serde(rename_all = "camelCase")]
    Fetching { branch: String },
    /// Checking out the worktree. `offline` when the fetch failed and the
    /// local ref stands in.
    #[serde(rename_all = "camelCase")]
    Creating { branch: String, offline: bool },
}

/// The session-scoped singleton id for the live plan/todo chip. ACP plan
/// updates carry no wire id; adapters emit every update under this one id so
/// the fold refreshes the same chip in place. Consumers that de-duplicate
/// tool ids across segment boundaries (the engine's stale-echo filter) must
/// EXEMPT this id — it legitimately reappears in every segment for the whole
/// life of a run.
pub const LIVE_PLAN_TOOL_ID: &str = "acp-plan";

impl Serialize for ToolCall {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        ToolCall::serialize(self, serializer)
    }
}
impl<'de> Deserialize<'de> for ToolCall {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = serde_json::Value::deserialize(deserializer)?;
        match ToolCall::deserialize(&value) {
            Ok(call) => Ok(call),
            Err(_) if value["kind"].is_string() => Ok(ToolCall::Unknown {
                name: value["kind"].as_str().unwrap_or_default().to_owned(),
                input: Some(value),
            }),
            Err(error) => Err(serde::de::Error::custom(error)),
        }
    }
}

/// A decoded tool invocation, reduced to the fields each kind renders.
///
/// A kind this build can't read (a newer peer's) reads as
/// [`ToolCall::Unknown`] named by that kind, so the chip still shows.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(remote = "Self")]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ToolCall {
    Exec {
        command: String,
    },
    ReadFile {
        path: String,
    },
    WriteFile {
        path: String,
        /// Full content; STRIPPED by the render-parts policy before entering the doc.
        #[serde(skip_serializing_if = "Option::is_none")]
        content: Option<String>,
    },
    EditFile {
        path: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        old_string: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        new_string: Option<String>,
    },
    ApplyPatch {
        #[serde(skip_serializing_if = "Option::is_none")]
        path: Option<String>,
    },
    Search {
        pattern: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        path: Option<String>,
    },
    Glob {
        pattern: String,
    },
    WebFetch {
        url: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        prompt: Option<String>,
    },
    WebSearch {
        query: String,
    },
    Todo {
        #[serde(default)]
        items: Vec<TodoItem>,
    },
    Mcp {
        server: String,
        tool: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        input: Option<serde_json::Value>,
    },
    Unknown {
        name: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        input: Option<serde_json::Value>,
    },
}

impl ToolCall {
    /// A subagent SPAWN call — the `Agent[: <description>]` naming convention
    /// every driver decodes its spawn tool into (claude/codex `Task`, cursor
    /// `task`, grok `spawn_subagent`, opencode `task`). This is the single
    /// genus gate for subagent binding: tagged subagent traffic may only ever
    /// stamp a ref/status onto a spawn call, so a driver keying bug can never
    /// turn an ordinary Run/Read chip into a spawn chip (2026-08-20: claude's
    /// background-shell `task_notification` did exactly that — the chip
    /// linked to a never-created doc and opened an empty panel).
    pub fn is_subagent_spawn(&self) -> bool {
        let name = match self {
            ToolCall::Unknown { name, .. } => name,
            ToolCall::Mcp { tool, .. } => tool,
            _ => return false,
        };
        name == "Agent" || name.starts_with("Agent: ")
    }

    /// The model a subagent SPAWN was given, when the spawn named one.
    ///
    /// Read off the spawn's own input rather than the session's picked model:
    /// a spawn may override it per child (claude's `Agent` takes `model`, grok
    /// `spawn_subagent` a `model_id`), and two chips spawned in one turn can
    /// legitimately name different models. `None` means the spawn didn't say —
    /// the child inherits the parent's model, which the chip already implies,
    /// so nothing is rendered rather than guessing a name.
    ///
    /// Only ever answers for [`is_subagent_spawn`](Self::is_subagent_spawn)
    /// calls: an ordinary tool with a stray `model` argument is not a spawn.
    pub fn subagent_model(&self) -> Option<&str> {
        if !self.is_subagent_spawn() {
            return None;
        }
        let input = match self {
            ToolCall::Unknown { input, .. } | ToolCall::Mcp { input, .. } => input.as_ref()?,
            _ => return None,
        };
        SUBAGENT_MODEL_KEYS
            .iter()
            .find_map(|key| input.get(key).and_then(serde_json::Value::as_str))
            .map(str::trim)
            .filter(|model| !model.is_empty())
    }
}

/// Spawn-input keys that carry a child model, in precedence order. Drivers
/// disagree on the spelling, so the lookup is by key set, not by harness —
/// a new adapter naming it any of these needs no code change here.
pub const SUBAGENT_MODEL_KEYS: [&str; 4] = ["model", "modelId", "model_id", "subagent_model"];

/// The spawn-input keys [`sanitize_tool_call`](crate::) must preserve so the
/// chip can name the child's model. Deliberately tiny: everything else on a
/// spawn's input (the whole prompt, most of all) stays host-local.
pub const SUBAGENT_INPUT_KEEP: [&str; 5] = [
    "model",
    "modelId",
    "model_id",
    "subagent_model",
    "subagent_type",
];

/// Largest UI block spec ([`AgentEvent::UiBlock`]) in bytes: the spec
/// crate caps the source at 32,768 UTF-16 units, at most 3 bytes each.
pub const UI_BLOCK_MAX_BYTES: usize = 3 * 32_768;

/// Bounds on an agent's inline visual ([`AgentEvent::Visual`]): a Luau
/// script Zuse runs in a sandbox and renders natively.
pub const VISUAL_MAX_BYTES: usize = 256 * 1024;
/// `ReadAttachmentChunk`'s error for a path inside an attachment root whose
/// file is gone; readers show an expired state instead of retrying.
pub const ATTACHMENT_NOT_FOUND: &str = "Attachment not found";
pub const VISUAL_MAX_TITLE_CHARS: usize = 200;
/// Files a visual may ship with (models, textures, environment maps).
pub const VISUAL_MAX_ASSETS: usize = 16;
pub const VISUAL_MAX_ASSET_BYTES: usize = 8 * 1024 * 1024;
pub const VISUAL_MAX_TOTAL_ASSET_BYTES: usize = 10 * 1024 * 1024;

// The MCP server sends a visual to the engine in one WebSocket message, its
// assets base64-encoded; that message must fit the engine's 16 MiB frame
// (tungstenite's default), with room for the script escaped as JSON.
const _: () = assert!(
    VISUAL_MAX_TOTAL_ASSET_BYTES.div_ceil(3) * 4 + VISUAL_MAX_BYTES * 6 + 64 * 1024
        < 16 * 1024 * 1024
);

/// Whether `name` can name a visual's asset: a plain file name.
pub fn valid_visual_asset_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && !name.starts_with('.')
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
}

/// Where one checklist item stands. Claude's TodoWrite, OpenCode and ACP plans
/// distinguish the item being worked on from those still waiting; Codex and
/// Cursor only report done / not done.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TodoStatus {
    #[default]
    Pending,
    InProgress,
    Completed,
}

impl TodoStatus {
    /// Decode a harness status string. Anything unrecognised (including
    /// `cancelled`) is `Pending`: not finished, not being worked on.
    pub fn parse(raw: &str) -> Self {
        match raw {
            "completed" | "complete" | "done" => Self::Completed,
            "in_progress" | "inProgress" | "in-progress" | "active" => Self::InProgress,
            _ => Self::Pending,
        }
    }
}

/// One checklist entry.
///
/// `done` is the original wire field and stays authoritative for completion,
/// so docs written before `status` existed (and readers that ignore it) keep
/// working. `status` is additive and written only when it adds information —
/// i.e. for an in-progress item; a missing or unreadable value derives from
/// `done`. Build items with [`TodoItem::new`] to keep the two consistent.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TodoItem {
    pub text: String,
    pub done: bool,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient_todo_status"
    )]
    pub status: Option<TodoStatus>,
}

impl TodoItem {
    pub fn new(text: impl Into<String>, status: TodoStatus) -> Self {
        Self {
            text: text.into(),
            done: status == TodoStatus::Completed,
            status: (status == TodoStatus::InProgress).then_some(status),
        }
    }

    /// Effective status: `done` wins, then the explicit status, else pending.
    pub fn status(&self) -> TodoStatus {
        if self.done {
            TodoStatus::Completed
        } else {
            self.status.unwrap_or_default()
        }
    }
}

/// A status this build does not know (a future `blocked`, say) must not fail
/// the whole tool call — the part would vanish from the transcript. Treat it
/// as absent so the item falls back to `done`.
fn lenient_todo_status<'de, D>(deserializer: D) -> Result<Option<TodoStatus>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = Option::<serde_json::Value>::deserialize(deserializer)?;
    Ok(value.and_then(|v| serde_json::from_value(v).ok()))
}

/// A slash command advertised by the agent (ACP `availableCommands`): typed as
/// `/name` at the start of the composer, sent to the agent as prompt text.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SlashCommand {
    pub name: String,
    #[serde(default)]
    pub description: String,
    /// Placeholder hint for the command's argument, when it takes one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_hint: Option<String>,
}

/// One of the harness's own MCP servers (not Zuse plugins), as the harness
/// reported it when its session started. Feeds the `/mcp` card.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HarnessMcpServer {
    pub name: String,
    /// The harness's wording: `connected`, `needs-auth`, `failed`,
    /// `pending` or `disabled`.
    pub status: String,
    /// Where it is configured, in the harness's terms (`user`, `project`,
    /// `plugin`, `claudeai`, …).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// Tools it contributed to the session.
    #[serde(default)]
    pub tools: usize,
}

/// A file modification carried inline on a tool result (ACP
/// `ToolCallContent::Diff`). `old_text: None` means a new file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolDiff {
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub old_text: Option<String>,
    pub new_text: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UserInputQuestion {
    /// Sanitized display context supplied by the engine, with no grant authority.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval_prompt: Option<crate::permission::ApprovalPrompt>,
    /// Present only on a provider tool-approval callback, never a content question.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval: Option<crate::permission::ToolApproval>,
    pub id: String,
    pub header: String,
    pub question: String,
    pub options: Vec<String>,
    #[serde(default)]
    pub multi_select: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prefill: Option<String>,
    #[serde(default)]
    pub multiline: bool,
    /// The agent takes an answer in the person's own words, and files with it
    /// ([`crate::answer_files`]). An engine that can't pass them on leaves
    /// it out, so nobody is offered to attach any.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub takes_files: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UserInputAnswer {
    pub question_id: String,
    pub labels: Vec<String>,
    /// The files given with it, by their paths on the chat's computer.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<String>,
}

impl UserInputAnswer {
    /// What an agent is told of a question that was closed without an answer.
    /// The message that closed it may be another person's.
    pub const UNANSWERED: &str = "Nobody has answered this question yet. A new message may be waiting for you: read it before you ask again, and end your turn if there is nothing else to do. Do not assume an answer, and do nothing irreversible because of it.";

    /// Closes `questions` without an answer, so that the agent goes on. No
    /// answers at all would be a dismissal, which ends some agents' turn.
    pub fn unanswered(questions: &[UserInputQuestion]) -> Vec<Self> {
        questions
            .iter()
            .map(|question| Self {
                question_id: question.id.clone(),
                labels: vec![Self::UNANSWERED.into()],
                attachments: Vec::new(),
            })
            .collect()
    }

    pub fn is_unanswered(&self) -> bool {
        self.labels.iter().any(|label| label == Self::UNANSWERED)
    }

    /// The answers a transcript may keep: everything but private-secret
    /// values, which never leave the secret broker.
    pub fn for_transcript(answers: &[UserInputAnswer]) -> Vec<UserInputAnswer> {
        answers
            .iter()
            .filter(|answer| !answer.question_id.starts_with("private-secret:"))
            .cloned()
            .collect()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DoneStatus {
    Completed,
    Interrupted,
    Errored,
}

/// Provider-owned objective, independent of the current turn's checklist.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadGoal {
    pub objective: String,
    pub status: String,
    /// Unix timestamp in milliseconds when the goal started, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<i64>,
    /// Cumulative active time reported by the provider in seconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time_used_seconds: Option<u64>,
    /// Number of automatic continuations (e.g. Antigravity stop hook).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub continuations: Option<u32>,
}

/// The normalized streaming event every harness emits.
///
/// Mirrors zuse's `AgentEvent` tagged enum.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum AgentEvent {
    #[serde(rename_all = "camelCase")]
    SessionStarted {
        harness: HarnessId,
        model: String,
        #[serde(default)]
        tools: Vec<String>,
        cwd: String,
        /// Harness-native session id (used for resume).
        session_id: String,
        assistant_message_id: String,
    },
    TextDelta {
        text: String,
    },
    /// Transient provider media. The engine stores it as an attachment before
    /// any journal/doc/relay publication; raw media is never serializable.
    #[serde(skip)]
    GeneratedImageData {
        id: String,
        mime_type: String,
        data: String,
    },
    /// A generated raster asset. The engine materializes this path before publication.
    #[serde(rename_all = "camelCase")]
    GeneratedImage {
        id: String,
        path: String,
        name: String,
        mime_type: String,
    },
    /// An agent-authored visual shown inline in the reply: a Luau script
    /// that builds native UI (`zuse-visual`). The engine emits it when the
    /// agent calls Zuse's `show_visual` MCP tool; `path` is the stored
    /// script on the host device.
    Visual {
        id: String,
        path: String,
        title: String,
    },
    /// An agent-authored UI block shown in the reply: a declarative
    /// component spec (`zuse-ui-block`), stored inline. The engine emits it
    /// when the agent calls Zuse's `show_ui` MCP tool.
    UiBlock {
        id: String,
        spec: String,
    },
    /// The full reply to one MCP tool call, as the agent reports it. Only the
    /// engine reads it, to show the tool's view; it is never stored or sent on.
    #[serde(skip)]
    McpToolReply {
        id: String,
        reply: serde_json::Value,
    },
    /// An MCP tool's interactive view (`zuse-mcp-apps`), shown under the call
    /// `tool_id`. The engine emits it once it holds the page and the result.
    #[serde(rename_all = "camelCase")]
    McpApp {
        id: String,
        tool_id: String,
        title: String,
        server: String,
    },
    ReasoningDelta {
        text: String,
    },
    /// Backend-internal steering boundary marker.
    #[serde(rename_all = "camelCase")]
    AssistantMessageCompleted {
        assistant_message_id: String,
    },
    ToolCall {
        id: String,
        call: ToolCall,
    },
    #[serde(rename_all = "camelCase")]
    ToolResult {
        id: String,
        is_error: bool,
        /// Tool output text, capped by the emitting harness (ACP tool-call
        /// content or native provider results). The doc-side
        /// fold applies its own byte cap before anything persists.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        output: Option<String>,
        /// Inline file diff for edit-shaped tools (ACP `Diff` content).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        diff: Option<ToolDiff>,
    },
    /// Per-physical-request diagnostics, including failed requests and cache
    /// counters. Observational only; never grants execution or billing authority.
    RequestUsage {
        details: serde_json::Value,
    },
    /// Full replacement; `None` clears the thread's goal.
    ThreadGoal {
        goal: Option<ThreadGoal>,
    },
    /// Latest context occupancy, independent of cumulative billing usage.
    /// Missing fields preserve the previous measurement; zero tokens is valid.
    #[serde(rename_all = "camelCase")]
    ContextUsage {
        tokens: Option<u64>,
        window: Option<u64>,
    },
    /// The provider keeps the conversation cached until then, in Unix
    /// milliseconds, unless it is used again. Only from a provider that says
    /// how long it keeps one.
    #[serde(rename_all = "camelCase")]
    PromptCache {
        expires_at: i64,
    },
    /// Kept as a harness passthrough (rate-limit probes); never persisted to docs.
    #[serde(rename_all = "camelCase")]
    Usage {
        input_tokens: u64,
        output_tokens: u64,
    },
    /// The agent advertised (or changed) its slash-command set — ACP
    /// `available_commands_update`. The engine caches the latest list per
    /// harness for the composer's `/` popup; never persisted to docs.
    #[serde(rename_all = "camelCase")]
    AvailableCommands {
        commands: Vec<SlashCommand>,
    },
    /// The harness's own MCP servers and their state at session start.
    /// The engine keeps the latest list per chat for `/mcp`; never
    /// persisted to docs.
    McpServers {
        servers: Vec<HarnessMcpServer>,
    },
    /// A provider usage window that blocked the current turn. Epoch milliseconds.
    #[serde(rename_all = "camelCase")]
    UsageLimit {
        resets_at: Option<i64>,
        /// Which plan window hit the limit when the provider names it
        /// (e.g. Claude's `"five_hour"` / `"seven_day"`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        window: Option<String>,
    },
    Error {
        message: String,
    },
    /// A transient, non-error status the agent reports mid-turn — today the
    /// model stream dropped and the agent is reconnecting on its own
    /// ("Reconnecting to the model… 2/5"). The engine shows it on the
    /// session's working row and clears it when the agent streams again or
    /// the turn ends; it never reaches the transcript. `None` clears it.
    Notice {
        message: Option<String>,
    },
    /// A predicted next user prompt emitted by the provider after a completed
    /// turn (Tab-complete ghost text in the empty composer). Transient: rides
    /// the session row and never enters the transcript.
    PromptSuggestion {
        text: String,
    },
    #[serde(rename_all = "camelCase")]
    InputRequested {
        request_id: String,
        questions: Vec<UserInputQuestion>,
    },
    #[serde(rename_all = "camelCase")]
    InputResolved {
        request_id: String,
        /// What the user chose, so the transcript keeps the answered question
        /// (additive: empty on auto-declines, cancels and old writers). Never
        /// carries private-secret values.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        answers: Vec<UserInputAnswer>,
    },
    /// A delivery was consumed successfully, including saved host replays.
    /// Retire its exact ledger entry without resetting streamed content.
    #[serde(rename_all = "camelCase")]
    DeliveryAcknowledged {
        message_id: String,
    },
    /// Split the transcript without confirming delivery. A named boundary
    /// selects the execution owner but leaves its recovery receipt pending.
    /// An unnamed boundary represents autonomous background work.
    #[serde(rename_all = "camelCase")]
    SteerBoundary {
        assistant_message_id: Option<String>,
        next_assistant_message_id: Option<String>,
        message_id: Option<String>,
    },
    /// A confirmed new assignment. When tagged as Subagent, this reopens the
    /// same child transcript even if the provider does not echo the user text.
    #[serde(rename_all = "camelCase")]
    Steered {
        assistant_message_id: Option<String>,
        next_assistant_message_id: Option<String>,
        /// The steer this boundary delivers, when the driver knows it: confirms
        /// exactly that ledger entry (nothing, if it was already confirmed).
        /// `None` confirms the oldest pending steer.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        message_id: Option<String>,
    },
    #[serde(rename_all = "camelCase")]
    Done {
        status: DoneStatus,
        result: Option<String>,
        error: Option<String>,
        session_id: Option<String>,
    },
    /// A USER-role message injected into a running session — today only seen
    /// wrapped in [`AgentEvent::Subagent`]: the PARENT agent steering its
    /// subagent mid-run (claude: a tagged user frame's text blocks). The
    /// engine writes it to the subagent doc as its own user entry, closing
    /// the streaming assistant segment above it — the subagent transcript
    /// then reads like any steered chat. Never emitted untagged (the parent
    /// chat's user messages come from doc commands, not the wire).
    #[serde(rename_all = "camelCase")]
    UserMessage {
        text: String,
    },
    /// An event belonging to a SUBAGENT's nested transcript, attributed to
    /// the spawning tool call (`parent_tool_use_id` = the parent-feed
    /// `ToolCall::id` that launched it). Never folded into the parent chat
    /// doc — the engine routes these to the subagent's own doc; the parent
    /// keeps only the spawn chip. Additive: old consumers that don't match
    /// this variant drop the nested traffic, which is the pre-subagent-viz
    /// behavior.
    #[serde(rename_all = "camelCase")]
    Subagent {
        parent_tool_use_id: String,
        event: Box<AgentEvent>,
    },
    /// A background workflow run's refreshed call (its name and latest
    /// phase/agent snapshot, see [`crate::WorkflowProgress`]), replacing the
    /// chip `tool_use_id` names in place. Runs outlive the turn that launched
    /// them, so this is routed like subagent lifecycle: it never opens a turn
    /// and never mints a new part. The run settles through a tagged
    /// [`AgentEvent::Subagent`] `Done`, exactly like a background subagent.
    #[serde(rename_all = "camelCase")]
    WorkflowProgress {
        tool_use_id: String,
        call: ToolCall,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transcript_answers_never_keep_private_secrets() {
        let answers = [
            UserInputAnswer {
                question_id: "private-secret:token".into(),
                labels: vec!["sk-live".into()],
                attachments: Vec::new(),
            },
            UserInputAnswer {
                question_id: "env".into(),
                labels: vec!["Staging".into()],
                attachments: Vec::new(),
            },
        ];
        assert_eq!(
            UserInputAnswer::for_transcript(&answers),
            [answers[1].clone()]
        );
        // Old peers' resolutions carry no answers and still read.
        let old: AgentEvent =
            serde_json::from_value(serde_json::json!({"type":"inputResolved","requestId":"r"}))
                .unwrap();
        assert!(matches!(old, AgentEvent::InputResolved { answers, .. } if answers.is_empty()));
    }

    #[test]
    fn update_failure_codes_read_older_and_newer_engines() {
        let old: HarnessUpdateFailure =
            serde_json::from_value(serde_json::json!({"message":"boom","retryable":true})).unwrap();
        assert_eq!(old.code, HarnessUpdateFailureCode::Unknown);
        assert_eq!(old.step, HarnessUpdateStep::Check);
        assert_eq!(old.details, None);
        let newer: HarnessUpdateFailure = serde_json::from_value(
            serde_json::json!({"message":"x","code":"somethingNew","step":"later","details":"raw"}),
        )
        .unwrap();
        assert_eq!(newer.code, HarnessUpdateFailureCode::Unknown);
        assert_eq!(newer.step, HarnessUpdateStep::Check);
        let wire = serde_json::to_value(HarnessUpdateFailure::from_raw(
            HarnessUpdateStep::Install,
            "index.lock: File exists",
            true,
        ))
        .unwrap();
        assert_eq!(wire["code"], "busy");
        assert_eq!(wire["step"], "install");
        assert_eq!(wire["details"], "index.lock: File exists");
    }
}

/// Host-owned context snapshot, replicated with the chat document.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContextUsage {
    pub tokens: Option<u64>,
    pub window: Option<u64>,
    /// See [`AgentEvent::PromptCache`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cached_until: Option<i64>,
}

impl ContextUsage {
    pub fn fraction(self) -> Option<f64> {
        Some(self.tokens? as f64 / self.window.filter(|n| *n > 0)? as f64)
    }
}

#[cfg(test)]
mod todo_item_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn legacy_items_without_status_derive_from_done() {
        let done: TodoItem = serde_json::from_value(json!({ "text": "a", "done": true })).unwrap();
        let open: TodoItem = serde_json::from_value(json!({ "text": "b", "done": false })).unwrap();
        assert_eq!(done.status(), TodoStatus::Completed);
        assert_eq!(open.status(), TodoStatus::Pending);
        assert_eq!(open.status, None);
    }

    #[test]
    fn unknown_status_falls_back_to_done_instead_of_failing_the_call() {
        let call: ToolCall = serde_json::from_value(json!({
            "kind": "todo",
            "items": [
                { "text": "a", "done": false, "status": "blocked" },
                { "text": "b", "done": true, "status": 7 },
            ]
        }))
        .unwrap();
        let ToolCall::Todo { items } = call else {
            panic!("expected a todo call");
        };
        assert_eq!(items[0].status(), TodoStatus::Pending);
        assert_eq!(items[1].status(), TodoStatus::Completed);
    }
}
