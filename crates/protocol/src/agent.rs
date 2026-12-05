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

/// Per-device automatic session title preferences.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct TitleSettings {
    /// None follows the session harness, using a supported installed fallback.
    pub harness: Option<HarnessId>,
    /// None selects the cheapest model offered by the selected harness.
    pub model: Option<String>,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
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
            HarnessId::ClaudeCode | HarnessId::Codex | HarnessId::Mock => Ok(()),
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
    #[serde(default)]
    pub reasoning_levels: Vec<ReasoningLevel>,
    #[serde(default)]
    pub options: Vec<ModelOption>,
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
pub const AGENT_ACCOUNT_OPTION: &str = "zuseAgentAccount";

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
    /// Variable read when no key is saved.
    pub environment_variable: String,
    /// No key is saved, but the variable is set in the engine's environment.
    #[serde(default)]
    pub from_environment: bool,
    #[serde(default)]
    pub models: Vec<String>,
    pub console_url: String,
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

/// A decoded tool invocation, reduced to the fields each kind renders.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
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
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UserInputAnswer {
    pub question_id: String,
    pub labels: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DoneStatus {
    Completed,
    Interrupted,
    Errored,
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
    /// Latest context occupancy, independent of cumulative billing usage.
    /// Missing fields preserve the previous measurement; zero tokens is valid.
    #[serde(rename_all = "camelCase")]
    ContextUsage {
        tokens: Option<u64>,
        window: Option<u64>,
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
    #[serde(rename_all = "camelCase")]
    InputRequested {
        request_id: String,
        questions: Vec<UserInputQuestion>,
    },
    #[serde(rename_all = "camelCase")]
    InputResolved {
        request_id: String,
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

    /// Drivers spell the key differently; the chip must not care which one
    /// spawned the child. Non-spawns never answer, whatever they carry.
    #[test]
    fn subagent_model_reads_every_spelling_and_only_off_a_spawn() {
        let spawn = |input: serde_json::Value| ToolCall::Unknown {
            name: "Agent: scan".into(),
            input: Some(input),
        };
        for key in SUBAGENT_MODEL_KEYS {
            let call = spawn(serde_json::json!({ key: "haiku" }));
            assert_eq!(call.subagent_model(), Some("haiku"), "key {key}");
        }
        // An MCP-shaped spawn (cursor routes its `task` through MCP) too.
        assert_eq!(
            ToolCall::Mcp {
                server: "s".into(),
                tool: "Agent: scan".into(),
                input: Some(serde_json::json!({ "model": "sonnet" })),
            }
            .subagent_model(),
            Some("sonnet")
        );
        // Not a spawn: the name gate wins over the key.
        assert_eq!(
            ToolCall::Unknown {
                name: "Bash".into(),
                input: Some(serde_json::json!({ "model": "haiku" })),
            }
            .subagent_model(),
            None
        );
        // A spawn that named nothing usable inherits — nothing to render.
        assert_eq!(
            spawn(serde_json::json!({ "model": " " })).subagent_model(),
            None
        );
        assert_eq!(
            spawn(serde_json::json!({ "prompt": "x" })).subagent_model(),
            None
        );
        assert_eq!(
            ToolCall::Unknown {
                name: "Agent".into(),
                input: None
            }
            .subagent_model(),
            None
        );
        // Non-string values are not names.
        assert_eq!(
            spawn(serde_json::json!({ "model": 5 })).subagent_model(),
            None
        );
    }

    #[test]
    fn run_request_attachments_default_and_round_trip() {
        // Old-wire JSON without the field parses (additive compat)…
        let old = r#"{"prompt":"p","model":null,"reasoning":null,"cwd":".","sandbox":"workspace-write","resume":null}"#;
        let req: RunRequest = serde_json::from_str(old).unwrap();
        assert!(req.attachments.is_empty());
        // …and an empty list serializes away (old readers never see it).
        let json = serde_json::to_value(&req).unwrap();
        assert!(json.get("attachments").is_none());
        // Populated lists round-trip.
        let req = RunRequest {
            attachments: vec!["/tmp/a.png".into()],
            ..req
        };
        let round: RunRequest =
            serde_json::from_value(serde_json::to_value(&req).unwrap()).unwrap();
        assert_eq!(round.attachments, vec!["/tmp/a.png".to_string()]);
    }

    #[test]
    fn run_request_worktree_default_and_round_trip() {
        // Old-wire JSON without the field parses (additive compat)…
        let old = r#"{"prompt":"p","model":null,"reasoning":null,"cwd":".","sandbox":"workspace-write","resume":null}"#;
        let req: RunRequest = serde_json::from_str(old).unwrap();
        assert!(req.worktree.is_none());
        // …and `None` serializes away (old readers never see it).
        let json = serde_json::to_value(&req).unwrap();
        assert!(json.get("worktree").is_none());
        // A populated spec round-trips camelCased.
        let req = RunRequest {
            worktree: Some(WorktreeSpec {
                repo_path: "/repos/zuse".into(),
                base: "main".into(),
                space_id: Some("space-1".into()),
            }),
            ..req
        };
        let json = serde_json::to_value(&req).unwrap();
        assert_eq!(json["worktree"]["repoPath"], "/repos/zuse");
        assert_eq!(json["worktree"]["spaceId"], "space-1");
        let round: RunRequest = serde_json::from_value(json).unwrap();
        assert_eq!(round.worktree, req.worktree);
    }

    #[test]
    fn harness_update_installation_requires_a_known_release_and_host_ownership() {
        let mut status: HarnessUpdateStatus = serde_json::from_value(serde_json::json!({"harness":"codex","installedVersion":"1.0","latestVersion":"1.1","phase":"available","canApply":true})).unwrap();
        assert!(status.can_start_update());
        status.can_apply = false;
        assert!(!status.can_start_update());
        status.can_apply = true;
        status.latest_version = None;
        assert!(!status.can_start_update());
        status.latest_version = Some("1.0".into());
        assert!(!status.can_start_update());
        status.latest_version = Some("1.1".into());
        status.phase = HarnessUpdatePhase::Installing;
        assert!(!status.can_start_update());
        status.phase = HarnessUpdatePhase::Failed;
        assert!(!status.can_start_update());
        status.error = Some(HarnessUpdateFailure::from_raw(
            HarnessUpdateStep::Install,
            "Retry download",
            true,
        ));
        assert!(status.can_start_update());
    }

    #[test]
    fn update_failures_hide_installer_output_behind_a_plain_summary() {
        let raw = "/Users/me/.local/bin/hermes exited with exit status: 1: ⚕ Updating Hermes Agent...\n\
                   → Pulling updates...\n  ⚠ Fast-forward not possible (history diverged)\n\
                   ✗ Failed to reset to origin/main.\n  fatal: Unable to create \
                   '/Users/me/.hermes/hermes-agent/.git/index.lock': File exists.";
        let failure = HarnessUpdateFailure::from_raw(HarnessUpdateStep::Install, raw, true);
        assert_eq!(failure.code, HarnessUpdateFailureCode::Busy);
        assert_eq!(
            failure.message,
            "Another process was using its files. Try again in a moment."
        );
        assert!(!failure.message.contains('/'));
        assert_eq!(failure.details.as_deref(), Some(raw));
        assert!(failure.code.is_transient());
        assert!(!failure.is_generic());

        let unknown = HarnessUpdateFailure::from_raw(
            HarnessUpdateStep::Install,
            "/opt/bin/grok exited with exit status: 2",
            true,
        );
        assert_eq!(unknown.code, HarnessUpdateFailureCode::Unknown);
        assert_eq!(unknown.message, "The update didn’t finish.");
        assert!(unknown.details.is_some());
        assert!(unknown.is_generic());
    }

    #[test]
    fn check_failures_never_read_as_failed_updates() {
        let unknown = HarnessUpdateFailure::from_raw(
            HarnessUpdateStep::Check,
            "/opt/bin/grok exited with exit status: 2",
            true,
        );
        assert_eq!(unknown.step, HarnessUpdateStep::Check);
        assert_eq!(unknown.message, "Couldn’t check for updates.");
        assert!(unknown.is_generic());
        for code in [
            HarnessUpdateFailureCode::Busy,
            HarnessUpdateFailureCode::Interrupted,
            HarnessUpdateFailureCode::Network,
            HarnessUpdateFailureCode::Permission,
            HarnessUpdateFailureCode::DiskFull,
            HarnessUpdateFailureCode::TimedOut,
            HarnessUpdateFailureCode::Unknown,
        ] {
            let summary = code.summary(HarnessUpdateStep::Check);
            // Phrases that only fit an install.
            for install in ["the update.", "The update", "Update it", "download"] {
                assert!(!summary.contains(install), "{code:?}: {summary}");
            }
        }
    }

    #[test]
    fn update_failures_keep_short_engine_sentences_and_classify_common_causes() {
        let kept = HarnessUpdateFailure::from_raw(
            HarnessUpdateStep::Install,
            "the Antigravity release changed; check for updates again",
            true,
        );
        assert_eq!(kept.code, HarnessUpdateFailureCode::Unknown);
        assert_eq!(
            kept.message,
            "The Antigravity release changed; check for updates again."
        );
        assert_eq!(
            kept.details.as_deref(),
            Some("the Antigravity release changed; check for updates again")
        );
        for (raw, code) in [
            ("npm ERR! code EACCES", HarnessUpdateFailureCode::Permission),
            (
                "write failed: No space left on device",
                HarnessUpdateFailureCode::DiskFull,
            ),
            (
                "fatal: unable to access 'https://github.com/x/y/': Could not resolve host",
                HarnessUpdateFailureCode::Network,
            ),
            (
                "error: Another `brew upgrade` process has already locked /opt/homebrew",
                HarnessUpdateFailureCode::Busy,
            ),
            (
                "update ended before verification; inspect the CLI installation",
                HarnessUpdateFailureCode::Interrupted,
            ),
            (
                "verification returned 2.1.204, older than expected 2.1.337",
                HarnessUpdateFailureCode::VerificationFailed,
            ),
            (
                "post-update verification failed: command returned no recognizable version",
                HarnessUpdateFailureCode::VerificationFailed,
            ),
            (
                "/usr/local/bin/claude timed out",
                HarnessUpdateFailureCode::TimedOut,
            ),
        ] {
            assert_eq!(HarnessUpdateFailureCode::classify(raw), code, "{raw}");
        }
    }

    #[test]
    fn windows_paths_stay_out_of_the_message() {
        for raw in [
            r"could not run C:\Users\me\bin\grok.exe: file not found",
            "could not run C:/Users/me/bin/grok.exe: file not found",
            r"could not run \\build\tools\grok.exe: file not found",
            r"could not run 'D:\agents\grok.exe'",
        ] {
            let failure = HarnessUpdateFailure::from_raw(HarnessUpdateStep::Install, raw, true);
            assert_eq!(failure.message, "The update didn’t finish.", "{raw}");
            assert_eq!(failure.details.as_deref(), Some(raw));
        }
        // Other colons don't make a path.
        let kept = HarnessUpdateFailure::from_raw(
            HarnessUpdateStep::Install,
            "try again after 12:30",
            true,
        );
        assert_eq!(kept.message, "Try again after 12:30.");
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

    #[test]
    fn harness_update_status_uses_stable_wire_names() {
        let status = HarnessUpdateStatus {
            harness: HarnessId::ClaudeCode,
            installed_version: Some("1.0.0".into()),
            latest_version: Some("1.1.0".into()),
            channel: Some("stable".into()),
            source: HarnessInstallSource::Npm,
            policy: HarnessUpdatePolicy::AutoWhenIdle,
            phase: HarnessUpdatePhase::WaitingForIdle,
            progress: None,
            checked_at: Some(42),
            error: None,
            can_apply: true,
            manual_command: Some("claude update".into()),
        };
        let json = serde_json::to_value(&status).unwrap();
        assert_eq!(json["harness"], "claude-code");
        assert_eq!(json["installedVersion"], "1.0.0");
        assert_eq!(json["policy"], "auto-when-idle");
        assert_eq!(json["phase"], "waiting-for-idle");
        assert_eq!(json["canApply"], true);
        assert_eq!(
            serde_json::from_value::<HarnessUpdateStatus>(json.clone()).unwrap(),
            status
        );
        let mut legacy = json;
        legacy.as_object_mut().unwrap().remove("canApply");
        assert!(
            !serde_json::from_value::<HarnessUpdateStatus>(legacy)
                .unwrap()
                .can_apply
        );
    }

    #[test]
    fn manual_checks_do_not_claim_an_available_update() {
        let mut status: HarnessUpdateStatus = serde_json::from_value(serde_json::json!({
            "harness": "cursor",
            "phase": "manual-action-required",
            "canApply": true,
        }))
        .unwrap();
        assert!(!status.show_update_notice());
        status.phase = HarnessUpdatePhase::Available;
        status.latest_version = Some("2.0.0".into());
        status.can_apply = false;
        assert!(
            status.show_update_notice(),
            "known manual releases still need attention"
        );
        status.phase = HarnessUpdatePhase::Installing;
        assert!(status.show_update_notice());
    }
}

/// Host-owned context snapshot, replicated with the chat document.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContextUsage {
    pub tokens: Option<u64>,
    pub window: Option<u64>,
}

impl ContextUsage {
    pub fn fraction(self) -> Option<f64> {
        Some(self.tokens? as f64 / self.window.filter(|n| *n > 0)? as f64)
    }
}

#[cfg(test)]
mod generated_image_tests {
    use super::*;

    #[test]
    fn image_generation_inline_bytes_cannot_be_serialized() {
        let event = AgentEvent::GeneratedImageData {
            id: "image".into(),
            mime_type: "image/png".into(),
            data: "private-media".into(),
        };
        assert!(serde_json::to_string(&event).is_err());
    }

    #[test]
    fn generated_image_event_round_trip() {
        let event = AgentEvent::GeneratedImage {
            id: "item:image".into(),
            path: "/uploads/generated.png".into(),
            name: "generated.png".into(),
            mime_type: "image/png".into(),
        };
        let value = serde_json::to_value(&event).unwrap();
        assert_eq!(value["type"], "generatedImage");
        assert_eq!(value["mimeType"], "image/png");
        assert_eq!(serde_json::from_value::<AgentEvent>(value).unwrap(), event);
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
    fn only_in_progress_adds_a_field_so_other_docs_are_unchanged() {
        let pending = serde_json::to_value(TodoItem::new("a", TodoStatus::Pending)).unwrap();
        let done = serde_json::to_value(TodoItem::new("b", TodoStatus::Completed)).unwrap();
        let active = serde_json::to_value(TodoItem::new("c", TodoStatus::InProgress)).unwrap();
        assert_eq!(pending, json!({ "text": "a", "done": false }));
        assert_eq!(done, json!({ "text": "b", "done": true }));
        assert_eq!(
            active,
            json!({ "text": "c", "done": false, "status": "inProgress" })
        );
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

    #[test]
    fn done_outranks_a_stale_status() {
        let item = TodoItem {
            text: "a".into(),
            done: true,
            status: Some(TodoStatus::InProgress),
        };
        assert_eq!(item.status(), TodoStatus::Completed);
    }
}
