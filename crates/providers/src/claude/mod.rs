//! Claude Code harness: spawns the installed `claude` CLI and speaks its
//! stream-json protocol directly — no adapter process in between. Resurrected
//! from the pre-ACP driver (see docs/research/harness.md) and modernized
//! against CLI 2.1.228.
//!
//! - stdout JSONL frames are normalized into [`AgentEvent`]s (init dedupe,
//!   subagent tagging, typed tool decoding, error-code mapping).
//! - PERMISSIONS ride the stdio control channel: `--permission-prompt-tool
//!   stdio` (undocumented — absent from `claude --help`, but it is the same
//!   transport the Claude Agent SDK's `query()` drives, and was re-validated
//!   live against 2.1.228: `can_use_tool` control requests arrive and
//!   allow/deny responses are honored). The alternative channel — an MCP
//!   permission tool — needs a server process and was rejected. Tool calls
//!   respect the run's access posture; approvals and `AskUserQuestion`
//!   round-trip through [`RunControls::request_input`].
//! - DONE is the CLI's own `result` frame, eagerly: background work (a
//!   spawned subagent) never holds the turn. The CLI natively runs a second
//!   wake turn when a background task finishes — a fresh `init` (same
//!   session id, deduped) plus another `result` — and both are forwarded;
//!   the engine's parked-session resume path turns them into the
//!   done→Working→done wake.
//! - SUBAGENT frames arrive on the same stdout tagged with a top-level
//!   `parent_tool_use_id`; they are wrapped in [`AgentEvent::Subagent`] and
//!   NEVER folded into the parent feed (a background subagent interleaves
//!   with the parent's own stream — folding them in split contiguous text
//!   around phantom tool calls).
//! - A `result` that is not a turn's end: every stdin user line carries a
//!   uuid, and the CLI reports each one's `command_lifecycle`. A result
//!   while one of ours is still written/queued is a boundary (a `now` steer
//!   aborting the turn, resume settling dead background tasks) — that
//!   message's turn ends with its own result. See [`Commands`].
//! - Steering: queued [`SteerMessage`]s are written to stdin as user lines at
//!   any time; the CLI folds them into the running turn at its own step
//!   boundary. A steer's changed model/effort/options apply to the live
//!   process first (`set_model`, `apply_flag_settings`) — never a restart.
//! - Turn stop ([`crate::TurnControl::stop_turn`]): the `interrupt` control
//!   request with `cancel_queued` ends the turn and the CLI keeps reading
//!   stdin. The run opens with an `initialize` declaring
//!   `perTaskStopAffordance`, which makes that interrupt spare background
//!   agents (the CLI otherwise stops them all); background shells survive
//!   either way. `background_tasks_changed` reports the live set to the host.
//! - Interrupt: cancelling [`RunControls::interrupt`] tears the runtime down —
//!   the interrupt control request, then SIGTERM and SIGKILL.

pub mod catalog;
mod discovery;
mod fork;
mod login;
mod mcp;
mod normalize;
mod prompt_cache;
mod shell;
mod wire;
mod workflow;

/// Where the CLI keeps its sessions.
fn config_root() -> PathBuf {
    crate::model_context::root(
        "CLAUDE_CONFIG_DIR",
        crate::executable::home_or_current_dir().join(".claude"),
    )
}

/// Translate saved native rows with the same tool/reasoning decoder as live traffic.
pub fn history_decoder() -> impl FnMut(&serde_json::Value) -> Vec<AgentEvent> {
    let mut normalizer = normalize::Normalizer::new();
    move |row| {
        // Live main-thread text arrives as deltas; saved history contains the
        // completed blocks instead. Keep their order around the tool calls.
        if row["type"] == "assistant" && row["parent_tool_use_id"].is_null() {
            return row["message"]["content"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|block| match block["type"].as_str()? {
                    "text" => Some(AgentEvent::TextDelta {
                        text: format!("{}\n\n", block["text"].as_str()?.trim_end()),
                    }),
                    "thinking" => Some(AgentEvent::ReasoningDelta {
                        text: block["thinking"].as_str()?.to_owned(),
                    }),
                    "tool_use" => Some(AgentEvent::ToolCall {
                        id: block["id"].as_str()?.to_owned(),
                        call: normalize::decode_tool_use(block["name"].as_str()?, &block["input"]),
                    }),
                    _ => None,
                })
                .collect();
        }
        wire::parse_frame(&row.to_string())
            .map(|frame| normalizer.normalize(frame, false))
            .unwrap_or_default()
    }
}

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use futures::StreamExt;
use futures::stream::BoxStream;
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::mpsc;

use zuse_protocol::{
    AgentEvent, DoneStatus, HarnessId, Model, ReasoningLevel, RunRequest, SlashCommand,
    SteeringMode, UserInputAnswer, UserInputQuestion,
};

use crate::process::{Child, ChildStdin, Command, Stdio};
use crate::{
    Harness, HarnessError, RunControls, Signal, interrupted_start, send_signal, shutdown_child,
};
pub use catalog::proxy_models;
use catalog::{apply_ultrathink, to_effort};
use normalize::Normalizer;
use wire::{ControlRequestFrame, Frame, allow_response, control_response_line};

/// Locate the device's installed Claude Code CLI: our own PATH, then the
/// login-shell PATH snapshot (the user's shell init shapes PATH in ways a
/// GUI/service launch never sees — see [`crate::shell_env`]), then known
/// install locations as a last resort. The `CLAUDE_CODE_EXECUTABLE` override
/// is applied by [`ClaudeHarness::resolve_executable`], so availability and
/// launches agree on one resolution order. Resolved per call — cheap after
/// the snapshot is cached.
fn resolve_claude_executable() -> Option<PathBuf> {
    let mut extra = Vec::new();
    if let Some(home) = crate::executable::home_dir() {
        extra.push(home.join(".claude").join("local").join("claude"));
        extra.push(home.join(".local").join("bin").join("claude"));
    }
    extra.push(PathBuf::from("/opt/homebrew/bin/claude"));
    extra.push(PathBuf::from("/usr/local/bin/claude"));
    crate::executable::find_on_paths("claude", extra)
}

/// The inline `--mcp-config` JSON for an injected server (the CLI accepts a
/// JSON string as well as a file path).
fn mcp_config_arg(mcp: &zuse_protocol::McpServer) -> String {
    serde_json::json!({
        "mcpServers": {
            &mcp.name: {
                "command": mcp.command,
                "args": mcp.args,
                "env": mcp.env,
            }
        }
    })
    .to_string()
}

/// The request's context size (`contextWindow`), else the default.
fn context_choice(request: &RunRequest) -> &str {
    request
        .model_options
        .get("contextWindow")
        .and_then(Value::as_str)
        .filter(|id| catalog::CONTEXT_CHOICES.iter().any(|(c, ..)| c == id))
        .unwrap_or(catalog::DEFAULT_CONTEXT)
}

/// The request's auto-compact window in tokens, when it names a size other
/// than the CLI's default.
fn compact_tokens(request: &RunRequest) -> Option<u64> {
    request.model_options.get("contextWindow")?;
    let choice = context_choice(request);
    catalog::CONTEXT_CHOICES
        .iter()
        .find(|(id, ..)| *id == choice)
        .and_then(|(_, _, tokens)| *tokens)
}

/// The `--model` value: a context past the CLI's default 400K needs the 1M
/// window, selected via a model-id suffix (`sonnet[1m]`), exactly how the CLI
/// itself does it.
fn model_arg(request: &RunRequest) -> Option<String> {
    let model = request.model.as_ref()?;
    let one_m = compact_tokens(request).is_some_and(|tokens| tokens > 400_000);
    Some(if one_m && !model.ends_with("[1m]") {
        format!("{model}[1m]")
    } else {
        model.clone()
    })
}

/// Claude Code's `autoCompactWindow` for the request's context size; `null`
/// keeps the CLI's own (and the user's settings).
fn auto_compact_window(request: &RunRequest) -> Value {
    compact_tokens(request).map_or(Value::Null, Value::from)
}

/// Every flag-layer setting a request launches with, for
/// `apply_flag_settings` on a live process: `null` drops the override back
/// to the user's own settings, exactly as a launch without the flag
/// (verified live on 2.1.286 through `get_settings`).
fn flag_settings(request: &RunRequest) -> Value {
    let on = |set: bool| if set { Value::Bool(true) } else { Value::Null };
    serde_json::json!({
        "effortLevel": to_effort(request.reasoning, request.model.as_deref()),
        "fastMode": on(option_is_on(&request.model_options, "fastMode")),
        "alwaysThinkingEnabled": on(option_is_on(&request.model_options, "thinking")),
        "ultracode": on(request.reasoning == Some(ReasoningLevel::Ultracode)),
        "autoCompactWindow": auto_compact_window(request),
    })
}

fn option_is_on(options: &serde_json::Map<String, Value>, key: &str) -> bool {
    match options.get(key) {
        Some(Value::Bool(b)) => *b,
        Some(Value::String(s)) => s == "on" || s == "true",
        _ => false,
    }
}

pub use zuse_protocol::{
    CLAUDE_COMPUTER_CONNECTION as COMPUTER_CONNECTION,
    CLAUDE_CONNECTION_OPTION as CONNECTION_OPTION, claude_connection_options as connection_options,
};
pub const PROXY_CONNECTION: &str = "proxy";
pub const DIRECT_CONNECTION: &str = "direct";
pub const API_SWITCHES: [&str; 7] = [
    "CLAUDE_CODE_USE_ANTHROPIC_AWS",
    "CLAUDE_CODE_USE_ANTHROPIC_GOOGLE_CLOUD",
    "CLAUDE_CODE_USE_BEDROCK",
    "CLAUDE_CODE_USE_FOUNDRY",
    "CLAUDE_CODE_USE_GATEWAY",
    "CLAUDE_CODE_USE_MANTLE",
    "CLAUDE_CODE_USE_VERTEX",
];
pub fn asks_computer(options: &serde_json::Map<String, Value>) -> bool {
    options.get(CONNECTION_OPTION).and_then(Value::as_str) == Some(COMPUTER_CONNECTION)
}

/// Run option the host stamps on a request whose standing instructions belong
/// in the system prompt rather than in every user turn (an Intern's brief).
/// It launches as `--append-system-prompt`, so Claude Code's own prompt and
/// tools stay intact. It is fixed at spawn: a different value needs a new
/// process, which resumes the same session with the new instructions.
pub const SYSTEM_PROMPT_OPTION: &str = "zuseSystemPrompt";

fn system_prompt(request: &RunRequest) -> Option<&str> {
    request
        .model_options
        .get(SYSTEM_PROMPT_OPTION)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
}

fn same_connection(live: &RunRequest, next: &RunRequest) -> bool {
    live.model_options.get("zuseAgentAccountVersion")
        == next.model_options.get("zuseAgentAccountVersion")
        && live.model_options.get(crate::credentials::ACCOUNT_OPTION)
            == next.model_options.get(crate::credentials::ACCOUNT_OPTION)
        && live.model_options.get(CONNECTION_OPTION) == next.model_options.get(CONNECTION_OPTION)
}

/// The Claude Code harness. Construct with [`ClaudeHarness::new`]; tests point
/// it at a fake CLI with [`ClaudeHarness::with_executable`].
pub struct ClaudeHarness {
    executable: Option<PathBuf>,
    executable_source: Option<crate::executable::ExecutableSource>,
    credentials: Option<std::sync::Arc<dyn crate::credentials::CredentialResolver>>,
    /// Grace between the interrupt control request and SIGTERM.
    interrupt_grace: Duration,
    /// Grace between SIGTERM and SIGKILL.
    kill_grace: Duration,
    initialize: discovery::InitializeCache,
    models_cache: crate::catalog::Catalog,
    workspace_commands: crate::skills::CommandDiscovery,
}

impl Default for ClaudeHarness {
    fn default() -> Self {
        Self {
            executable: None,
            executable_source: None,
            credentials: None,
            interrupt_grace: Duration::from_secs(2),
            kill_grace: Duration::from_secs(3),
            initialize: discovery::InitializeCache::default(),
            models_cache: crate::catalog::Catalog::default(),
            workspace_commands: crate::skills::CommandDiscovery::default(),
        }
    }
}

impl ClaudeHarness {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn with_credentials(
        mut self,
        credentials: std::sync::Arc<dyn crate::credentials::CredentialResolver>,
    ) -> Self {
        self.credentials = Some(credentials);
        self
    }

    /// Use a fixed CLI binary instead of PATH/known-location resolution.
    pub fn with_executable(mut self, path: impl Into<PathBuf>) -> Self {
        self.executable = Some(path.into());
        self
    }

    /// Tune the interrupt→SIGTERM→SIGKILL escalation timing.
    pub fn with_graces(mut self, interrupt_grace: Duration, kill_grace: Duration) -> Self {
        self.interrupt_grace = interrupt_grace;
        self.kill_grace = kill_grace;
        self
    }

    /// Bind each new CLI process to the path `source` returns at spawn
    /// (managed installs). Such installs never update themselves.
    pub fn with_executable_source(mut self, source: crate::executable::ExecutableSource) -> Self {
        self.executable_source = Some(source);
        self
    }

    fn resolve_executable(&self) -> Result<PathBuf, HarnessError> {
        if let Some(p) = &self.executable {
            return crate::executable::validate_native_override(p);
        }
        if let Some(p) = self
            .executable_source
            .as_ref()
            .and_then(|source| source())
            .filter(|p| p.is_file())
        {
            return crate::executable::validate_native_override(&p);
        }
        if let Some(p) = std::env::var_os("CLAUDE_CODE_EXECUTABLE")
            && !p.is_empty()
        {
            return crate::executable::validate_native_override(&PathBuf::from(p));
        }
        resolve_claude_executable().ok_or_else(|| {
            HarnessError::NotInstalled(
                "claude (searched PATH, the login shell's PATH, ~/.claude/local, \
                 ~/.local/bin, /opt/homebrew/bin, /usr/local/bin, and \
                 fnm/nvm/volta/pnpm/bun install dirs; Windows also checks USERPROFILE \
                 and explicit NVM_SYMLINK/VOLTA_HOME/PNPM_HOME; set \
                 CLAUDE_CODE_EXECUTABLE to override)"
                    .into(),
            )
        })
    }

    /// The configuration arguments a run launches with — everything the
    /// process bakes in at spawn except the session to resume. Two requests
    /// with equal arguments (and cwd) are the same runtime.
    fn launch_args(request: &RunRequest) -> Vec<String> {
        let mut args: Vec<String> = [
            "--print",
            "--input-format",
            "stream-json",
            "--output-format",
            "stream-json",
            // Required by the CLI alongside `-p --output-format stream-json`.
            "--verbose",
            "--include-partial-messages",
            "--replay-user-messages",
            // Newer Claude models emit no readable thinking text unless a
            // summary is asked for (raw reasoning stays provider-private).
            "--thinking-display",
            "summarized",
            // Route permission prompts to the stdio control channel so
            // `can_use_tool` (and AskUserQuestion in particular) reaches us.
            // Undocumented flag; validated live against 2.1.228.
            "--permission-prompt-tool",
            "stdio",
        ]
        .map(str::to_owned)
        .into();
        if request.prompt_suggestions_enabled() {
            args.push("--prompt-suggestions=true".into());
        }
        if let Some(model) = model_arg(request) {
            args.push("--model".into());
            args.push(model);
        }
        if let Some(effort) = to_effort(request.reasoning, request.model.as_deref()) {
            args.extend(["--effort".into(), effort.into()]);
        }
        args.extend(permission_args(request).iter().map(|arg| (*arg).to_owned()));
        if let Some(prompt) = system_prompt(request) {
            args.extend(["--append-system-prompt".into(), prompt.to_owned()]);
        }
        let mut settings = serde_json::Map::new();
        if option_is_on(&request.model_options, "fastMode") {
            settings.insert("fastMode".into(), Value::Bool(true));
        }
        if option_is_on(&request.model_options, "thinking") {
            settings.insert("alwaysThinkingEnabled".into(), Value::Bool(true));
        }
        if request.reasoning == Some(ReasoningLevel::Ultracode) {
            settings.insert("ultracode".into(), Value::Bool(true));
        }
        if !settings.is_empty() {
            args.push("--settings".into());
            args.push(Value::Object(settings).to_string());
        }
        args
    }

    fn build_command(&self, exe: &PathBuf, request: &RunRequest) -> Command {
        let mut cmd = Command::new(exe);
        crate::compose_child_path(&mut cmd, exe);
        if self.executable_source.is_some() {
            // The release pipeline owns a managed install's version.
            cmd.env("DISABLE_AUTOUPDATER", "1")
                .env("DISABLE_UPDATES", "1");
        }
        cmd.args(Self::launch_args(request));
        if let Some(resume) = &request.resume {
            cmd.arg(format!("--resume={resume}"));
        }
        if !request.cwd.is_empty() {
            cmd.current_dir(&request.cwd);
        }
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        cmd
    }

    /// Share the complete initialize response between model and command discovery.
    /// No user message is written; the short-lived child is retired after initialize.
    async fn initialize(&self) -> Result<Value, HarnessError> {
        self.initialize
            .get(
                || self.model_context().map(|c| c.unwrap().key()),
                || self.probe_initialize(None),
            )
            .await
    }

    async fn discover_commands(
        &self,
        cwd: Option<&std::path::Path>,
    ) -> Result<Vec<SlashCommand>, HarnessError> {
        let response = match cwd {
            Some(cwd) => self.probe_initialize(Some(cwd)).await?,
            None => self.initialize().await?,
        };
        Ok(parse_initialize_commands(&response))
    }

    async fn probe_initialize(&self, cwd: Option<&std::path::Path>) -> Result<Value, HarnessError> {
        let exe = self.resolve_executable()?;
        let mut cmd = Command::new(&exe);
        if let Some(credentials) = &self.credentials
            && let Some(environment) = credentials.environment_for(None).await?
        {
            environment.apply(&mut cmd);
        }
        if let Some(cwd) = cwd {
            cmd.current_dir(cwd);
        }
        crate::compose_child_path(&mut cmd, &exe);
        cmd.args([
            "--print",
            "--input-format",
            "stream-json",
            "--output-format",
            "stream-json",
            // Mandatory with --print + stream-json output; without it the
            // CLI exits immediately with a usage error.
            "--verbose",
        ]);
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        let mut child = cmd.spawn().map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                HarnessError::NotInstalled(crate::executable::binary_hint(&exe))
            } else {
                HarnessError::Io(e)
            }
        })?;
        let (Some(mut stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
            shutdown_child(&mut child, self.kill_grace).await;
            return Err(HarnessError::Protocol("claude child has no stdio".into()));
        };
        const PROBE_ID: &str = "zuse-command-probe";
        let discovery = async {
            let request = serde_json::json!({
                "type": "control_request",
                "request_id": PROBE_ID,
                "request": { "subtype": "initialize" },
            });
            stdin
                .write_all(format!("{request}\n").as_bytes())
                .await
                .map_err(HarnessError::Io)?;
            stdin.flush().await.map_err(HarnessError::Io)?;
            let mut lines = BufReader::new(stdout).lines();
            while let Some(line) = lines.next_line().await.map_err(HarnessError::Io)? {
                let Ok(frame) = serde_json::from_str::<Value>(&line) else {
                    continue;
                };
                if frame.get("type").and_then(Value::as_str) != Some("control_response") {
                    continue;
                }
                let response = frame.get("response").cloned().unwrap_or(Value::Null);
                if response.get("request_id").and_then(Value::as_str) != Some(PROBE_ID) {
                    continue;
                }
                if response.get("subtype").and_then(Value::as_str) == Some("error") {
                    let msg = response
                        .get("error")
                        .and_then(Value::as_str)
                        .unwrap_or("initialize control request failed");
                    return Err(HarnessError::Protocol(msg.into()));
                }
                return Ok(response);
            }
            Err(HarnessError::Protocol(
                "claude exited before answering the initialize control request".into(),
            ))
        };
        let result = tokio::time::timeout(Duration::from_secs(10), discovery).await;
        // The reply is all a picker waits for; the CLI takes about a second
        // longer to exit, so it is reaped off the caller's path.
        let kill_grace = self.kill_grace;
        tokio::spawn(async move { shutdown_child(&mut child, kill_grace).await });
        match result {
            Ok(inner) => inner,
            Err(_) => Err(HarnessError::Protocol("Claude initialize timed out".into())),
        }
    }
}

/// The CLI suffixes a command's description with where it was installed from;
/// that is noise in a picker. Other trailing parentheses are real description.
fn without_source_tag(description: &str) -> &str {
    let text = description.trim_end();
    [" (user)", " (project)", " (claude.ai sync)"]
        .iter()
        .find_map(|tag| text.strip_suffix(tag))
        .unwrap_or(text)
}

/// `commands` out of an `initialize` control_response payload
/// (`response.response.commands`: name / description / argumentHint).
fn parse_initialize_commands(response: &Value) -> Vec<SlashCommand> {
    response
        .get("response")
        .and_then(|r| r.get("commands"))
        .and_then(Value::as_array)
        .map(|a| a.as_slice())
        .unwrap_or_default()
        .iter()
        .filter_map(|c| {
            let name = c.get("name").and_then(Value::as_str)?.trim();
            if name.is_empty() {
                return None;
            }
            Some(SlashCommand {
                name: name.to_owned(),
                description: without_source_tag(
                    c.get("description")
                        .and_then(Value::as_str)
                        .unwrap_or_default(),
                )
                .to_owned(),
                input_hint: c
                    .get("argumentHint")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|h| !h.is_empty())
                    .map(str::to_owned),
            })
        })
        .collect()
}

#[async_trait]
impl Harness for ClaudeHarness {
    fn id(&self) -> HarnessId {
        HarnessId::ClaudeCode
    }
    fn display_name(&self) -> &str {
        "Claude Code"
    }
    async fn fork_session_before(
        &self,
        cut: &crate::SessionCut,
    ) -> Result<Option<String>, HarnessError> {
        fork::before(config_root(), cut.clone()).await
    }
    fn supports_steering(&self) -> bool {
        true
    }
    fn steering_mode(&self) -> SteeringMode {
        SteeringMode::StepBoundary
    }
    fn reasoning_levels(&self) -> &[ReasoningLevel] {
        &[
            ReasoningLevel::Low,
            ReasoningLevel::Medium,
            ReasoningLevel::High,
            ReasoningLevel::XHigh,
            ReasoningLevel::Max,
        ]
    }
    fn installed(&self) -> bool {
        // The launch resolver, not bare discovery: a valid CLAUDE_CODE_EXECUTABLE
        // (or a test `executable`) must report installed, and an invalid one
        // must not — availability and launches share one resolution.
        self.resolve_executable().is_ok()
    }
    fn executable_path(&self) -> Option<PathBuf> {
        self.resolve_executable().ok()
    }
    /// Done is the CLI's own terminal frame, for wake turns too.
    fn deterministic_turn_end(&self) -> bool {
        true
    }
    /// The `interrupt` control request ends the turn and the CLI keeps
    /// reading stdin; background agents and shells run on.
    fn stops_turn_in_place(&self) -> bool {
        true
    }
    /// Same launch arguments and cwd, including the read-only permission mode.
    fn same_runtime(&self, live: &RunRequest, next: &RunRequest) -> bool {
        same_connection(live, next)
            && live.cwd == next.cwd
            && live.sandbox == next.sandbox
            && live.plan == next.plan
            && live.auto_approve == next.auto_approve
            && Self::launch_args(live) == Self::launch_args(next)
    }
    /// Model, context window, effort, fast mode, thinking and ultracode all
    /// change on the live process (`set_model`, `apply_flag_settings`). Only
    /// the directory, the permission mode and the system prompt it launched
    /// with need a new one.
    fn reconfigures_in_place(&self, live: &RunRequest, next: &RunRequest) -> bool {
        same_connection(live, next)
            && system_prompt(live) == system_prompt(next)
            && live.cwd == next.cwd
            && live.auto_approve == next.auto_approve
            && live.sandbox == next.sandbox
            && live.plan == next.plan
    }

    /// Credential and executable identity scopes both initialize and catalog caches.
    fn model_context(&self) -> Result<Option<crate::ModelContext>, HarnessError> {
        crate::model_context::context(self.id(), &self.resolve_executable()?, &[]).map(Some)
    }
    fn fallback_models(&self) -> Vec<Model> {
        catalog::configured_models()
    }
    async fn model_catalog(&self, force: bool) -> Result<crate::ModelCatalog, HarnessError> {
        self.model_context()?.unwrap().log();
        self.models_cache
            .get_with_timeout(
                force,
                Duration::from_secs(35),
                || self.model_context().map(|c| c.unwrap().key()),
                || async {
                    let response = self.initialize().await?;
                    catalog::with_discovered_models(catalog::configured_models(), &response)
                },
            )
            .await
    }
    async fn models(&self) -> Result<Vec<Model>, HarnessError> {
        self.resolve_executable()?;
        match self.model_catalog(false).await {
            Ok(catalog) => Ok(catalog.models),
            Err(error) => {
                tracing::warn!(%error, source = "static", "Claude model discovery failed");
                Ok(self.fallback_models())
            }
        }
    }

    /// Slash commands from the CLI's `initialize` control-request handshake —
    /// the same channel the Claude Agent SDK's `query()` opens. The response
    /// carries every command with description + argument hint and involves no
    /// model turn (verified live, 2.1.228: the control_response is the first
    /// stdout line, well before any API traffic). Cached on success.
    async fn skills(
        &self,
        cwd: &std::path::Path,
    ) -> Result<Option<Vec<zuse_protocol::invocation::Skill>>, HarnessError> {
        let (skills, commands) = tokio::try_join!(
            crate::skills::discover(self.id(), cwd),
            self.workspace_commands
                .get(cwd, self.discover_commands(Some(cwd)))
        )?;
        // The native advertised catalog controls availability (including plugin
        // enablement and skillOverrides). Shared Agent Skills can use file delivery.
        Ok(Some(
            skills
                .into_iter()
                .filter_map(|mut skill| {
                    if crate::skills::is_shared_skill(&skill.path) {
                        // Shared files are not Claude command definitions. A
                        // same-named built-in must not replace their identity.
                        Some(skill)
                    } else if zuse_protocol::invocation::valid_skill_command_name(&skill.name)
                        && commands.iter().any(|command| command.name == skill.name)
                    {
                        skill.command = Some(zuse_protocol::invocation::SkillCommand {
                            name: skill.name.clone(),
                            harness: self.id(),
                        });
                        Some(skill)
                    } else {
                        None
                    }
                })
                .collect(),
        ))
    }

    async fn commands(&self) -> Result<Vec<SlashCommand>, HarnessError> {
        self.discover_commands(None).await
    }

    async fn commands_for(&self, cwd: &std::path::Path) -> Result<Vec<SlashCommand>, HarnessError> {
        self.workspace_commands
            .get(cwd, self.discover_commands(Some(cwd)))
            .await
    }

    async fn run(
        &self,
        request: RunRequest,
        controls: RunControls,
    ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
        self.run_with_mode(request, controls, None).await
    }

    async fn run_isolated(
        &self,
        mut request: RunRequest,
        controls: RunControls,
        instructions: &'static str,
    ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
        request.resume = None;
        request.worktree = None;
        request.attachments.clear();
        request.mcp = None;
        request.model_options = connection_options(&request.model_options);
        request.auto_approve = false;
        self.run_with_mode(request, controls, Some(instructions))
            .await
    }
}

impl ClaudeHarness {
    async fn run_with_mode(
        &self,
        request: RunRequest,
        controls: RunControls,
        isolated: Option<&'static str>,
    ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
        let exe = self.resolve_executable()?;
        let mut cmd = self.build_command(&exe, &request);
        let live_credentials = if let Some(credentials) = &self.credentials {
            let environment = tokio::select! {biased;
                _=controls.interrupt.cancelled()=>return Ok(interrupted_start(request.resume.clone())),
                environment=credentials.environment_for(Some(&request))=>environment?,
            };
            match environment {
                Some(environment) => {
                    environment.apply(&mut cmd);
                    credentials.revalidates().then(|| {
                        crate::credentials::LiveCredentials::new(credentials.clone(), &environment)
                    })
                }
                None => None,
            }
        } else {
            None
        };
        shell::apply(&mut cmd);
        if controls.interrupt.is_cancelled() {
            return Ok(interrupted_start(request.resume.clone()));
        }
        if let Some(instructions) = isolated {
            cmd.args([
                "--system-prompt",
                instructions,
                "--tools",
                "",
                "--strict-mcp-config",
                "--mcp-config",
                "{\"mcpServers\":{}}",
                "--setting-sources",
                "",
            ]);
        } else if let Some(mcp) = &request.mcp {
            // Zuse's own server rides beside the user's configured servers
            // (no `--strict-mcp-config`): the CLI merges an inline JSON
            // config with settings-sourced ones.
            cmd.args(["--mcp-config", &mcp_config_arg(mcp)]);
        }
        let mut normalizer = if let Some(session_id) = &request.resume {
            Normalizer::for_resume(&config_root(), session_id).await
        } else {
            Normalizer::new()
        };
        normalizer.proxied = request
            .model_options
            .get(CONNECTION_OPTION)
            .and_then(Value::as_str)
            .is_some_and(|connection| connection.starts_with(PROXY_CONNECTION));
        let mut child = cmd.spawn().map_err(|e| {
            crate::executable::spawn_error(
                e,
                &exe,
                (!request.cwd.is_empty()).then(|| std::path::Path::new(&request.cwd)),
            )
        })?;
        controls.turn.adopt_agent(child.id()).await;

        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| HarnessError::Protocol("claude child has no stdin".into()))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| HarnessError::Protocol("claude child has no stdout".into()))?;
        let stderr_tail = crate::StderrTail::default();
        if let Some(stderr) = child.stderr.take() {
            let tail = stderr_tail.clone();
            tokio::spawn(async move {
                let mut lines = BufReader::new(stderr).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    tracing::debug!(target: "zuse_providers::claude", "stderr: {line}");
                    tail.push(&line);
                }
            });
        }

        let (stdin_tx, stdin_rx) = mpsc::unbounded_channel::<StdinMsg>();
        tokio::spawn(stdin_writer(stdin, stdin_rx));
        if isolated.is_none() {
            let _ = stdin_tx.send(StdinMsg::Line(wire::initialize_request_line(
                "zuse_initialize",
                request.prompt_suggestions_enabled(),
            )));
        }

        // The initial prompt as the first stdin user line (streaming-input
        // mode). Ultrathink rides every user message — steers included.
        // Staged image attachments are inlined as base64 image content blocks
        // ahead of the text (verified against the real CLI); their path refs
        // also ride the prompt text, so a skipped/unreadable file degrades to
        // the old-app behavior (the agent opens the path with its Read tool).
        let images = load_image_blocks(&request.attachments).await;
        let first_command = uuid::Uuid::new_v4().to_string();
        let first = wire::prompt_line(
            &apply_ultrathink(request.reasoning, &request.prompt),
            &first_command,
            &images,
        );
        let _ = stdin_tx.send(StdinMsg::Line(first));

        let (event_tx, event_rx) = mpsc::channel::<Result<AgentEvent, HarnessError>>(256);
        tokio::spawn(run_session(Session {
            live_credentials,
            normalizer,
            title_only: isolated.is_some(),
            child,
            stdout_lines: BufReader::new(stdout).lines(),
            first_command,
            stdin_tx,
            event_tx,
            controls,
            config: request,
            interrupt_grace: self.interrupt_grace,
            kill_grace: self.kill_grace,
            stderr_tail,
        }));

        Ok(futures::stream::unfold(event_rx, |mut rx| async move {
            rx.recv().await.map(|ev| (ev, rx))
        })
        .boxed())
    }
}

enum StdinMsg {
    Line(String),
    /// Close stdin (end of steering input): the CLI finishes the current turn
    /// and exits, which ends the run stream at stdout EOF.
    Close,
}

/// Anthropic's API caps inline images at 5MB of raw bytes; larger files stay
/// path refs only.
const MAX_INLINE_IMAGE_BYTES: u64 = 5 * 1024 * 1024;

/// Media type for an inline image block — extension first, magic bytes as the
/// fallback (pasted screenshots may carry odd names). Only the API-supported
/// inline types map; anything else (svg/bmp/tiff/…) returns `None`.
fn image_media_type(path: &std::path::Path, bytes: &[u8]) -> Option<&'static str> {
    let by_ext = match path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .as_deref()
    {
        Some("png") => Some("image/png"),
        Some("jpg" | "jpeg") => Some("image/jpeg"),
        Some("gif") => Some("image/gif"),
        Some("webp") => Some("image/webp"),
        _ => None,
    };
    by_ext.or(match bytes {
        [0x89, b'P', b'N', b'G', ..] => Some("image/png"),
        [0xFF, 0xD8, 0xFF, ..] => Some("image/jpeg"),
        [b'G', b'I', b'F', b'8', ..] => Some("image/gif"),
        [
            b'R',
            b'I',
            b'F',
            b'F',
            _,
            _,
            _,
            _,
            b'W',
            b'E',
            b'B',
            b'P',
            ..,
        ] => Some("image/webp"),
        _ => None,
    })
}

/// Load `RunRequest::attachments` into inline image blocks, best-effort: an
/// unreadable, oversized, or unsupported file is skipped — its path ref still
/// rides the prompt text — never fatal to the run.
async fn load_image_blocks(paths: &[String]) -> Vec<wire::ImageBlock> {
    use base64::Engine as _;
    let mut blocks = Vec::new();
    for path in paths {
        let bytes = match tokio::fs::read(path).await {
            Ok(bytes) => bytes,
            Err(err) => {
                tracing::warn!(target: "zuse_providers::claude", %path, error = %err, "attachment unreadable; path ref only");
                continue;
            }
        };
        if bytes.len() as u64 > MAX_INLINE_IMAGE_BYTES {
            tracing::debug!(target: "zuse_providers::claude", %path, "attachment over inline cap; path ref only");
            continue;
        }
        let Some(media_type) = image_media_type(std::path::Path::new(path), &bytes) else {
            tracing::debug!(target: "zuse_providers::claude", %path, "attachment not an inline-supported image; path ref only");
            continue;
        };
        blocks.push(wire::ImageBlock {
            media_type: media_type.to_string(),
            data: base64::engine::general_purpose::STANDARD.encode(&bytes),
        });
    }
    blocks
}

/// Owns the child's stdin; a write failure (EPIPE after the child died) is
/// tolerated and logged.
async fn stdin_writer(mut stdin: ChildStdin, mut rx: mpsc::UnboundedReceiver<StdinMsg>) {
    while let Some(msg) = rx.recv().await {
        match msg {
            StdinMsg::Line(line) => {
                let write = async {
                    stdin.write_all(line.as_bytes()).await?;
                    stdin.write_all(b"\n").await?;
                    stdin.flush().await
                };
                if let Err(e) = write.await {
                    tracing::debug!(target: "zuse_providers::claude", "stdin write failed (tolerated): {e}");
                    return;
                }
            }
            StdinMsg::Close => {
                let _ = stdin.shutdown().await;
                return;
            }
        }
    }
}

struct Session {
    live_credentials: Option<crate::credentials::LiveCredentials>,
    normalizer: Normalizer,
    title_only: bool,
    child: Child,
    stdout_lines: tokio::io::Lines<BufReader<crate::process::ChildStdout>>,
    /// The uuid the opening prompt was written with.
    first_command: String,
    stdin_tx: mpsc::UnboundedSender<StdinMsg>,
    event_tx: mpsc::Sender<Result<AgentEvent, HarnessError>>,
    controls: RunControls,
    /// The configuration the process runs with now: its launch request, then
    /// whatever a steer's `config` applied in place.
    config: RunRequest,
    interrupt_grace: Duration,
    kill_grace: Duration,
    /// Rolling stderr tail for the crash message on an unexpected exit.
    stderr_tail: crate::StderrTail,
}

/// The per-run event loop: one task multiplexing stdout frames, the steering
/// mailbox, the interrupt token, and consumer liveness.
async fn run_session(session: Session) {
    let Session {
        live_credentials,
        normalizer: mut norm,
        title_only,
        mut child,
        mut stdout_lines,
        first_command,
        stdin_tx,
        event_tx,
        controls,
        mut config,
        interrupt_grace,
        kill_grace,
        stderr_tail,
    } = session;
    let RunControls {
        realtime: _,
        execution_lease: _execution_lease,
        request_input,
        mut steering,
        interrupt,
        turn,
    } = controls;
    let request_input = Arc::new(request_input);

    let mut pending_steers = std::collections::VecDeque::new();
    let mut reconfigures = 0u64;
    // Top-level tool calls in flight: a steer must not abort them (see
    // `wire::steer_message_line`).
    let mut open_tools = std::collections::HashSet::new();
    let mut steering_open = true;
    let mut interrupted = false;
    let mut interrupt_sent = false;
    let mut any_done = false;
    let mut credential_boundary = false;
    // A turn stop in flight (`TurnControl::stop_turn`): its request id, and
    // once the CLI has answered, how long a turn-ending `result` may still
    // take. The CLI answers a stop between turns without any result — the
    // deadline settles that shape so the host never waits on it.
    const STOP_SETTLE: Duration = Duration::from_secs(3);
    let mut stops_sent = 0u64;
    let mut stopping: Option<String> = None;
    let mut stop_settle_at: Option<tokio::time::Instant> = None;
    // A turn end held for steers when the stop came: that turn's end, sent
    // as stopped once the stop settles — never before. Released early, the
    // host started the replacement prompt while the stopped turn could still
    // report, and that late result settled the replacement.
    let mut stopped_end: Option<AgentEvent> = None;
    // When the stopped turn's one Done went out, and whether anything has
    // happened since — a message of ours written, or new output streamed. A
    // result in that window with neither can only be the stopped turn
    // reporting late, and is dropped. Anything else is reconciled like any
    // result (held for unconfirmed messages, settled by their fallback):
    // dropping on time alone lost a quick replacement's own end.
    let mut stop_done_at: Option<tokio::time::Instant> = None;
    let mut active_since_stop = false;
    let mut commands = Commands::default();
    let mut background_commands = wire::BackgroundCommands::default();
    commands.written(first_command);
    let mut mcp_calls = mcp::McpCalls::default();
    let mut mcp_jobs: Option<mpsc::UnboundedReceiver<crate::mcp::McpJob>> = None;
    // A `result` that is a steer boundary rather than the turn's end (see
    // [`Commands`]). It is superseded — dropped — once the waiting message
    // starts its own turn, which ends with its own result; it is released
    // as the turn's end if that message is cancelled before it starts.
    let mut held_done: Option<AgentEvent> = None;
    // Last stdout activity, for the held result's settle fallback.
    let mut last_frame_at = tokio::time::Instant::now();
    let mut done_after_interrupt = false;
    let mut escalation: Option<tokio::task::JoinHandle<()>> = None;
    // The runtime's process tree when its teardown began (see
    // [`crate::shutdown_agent`]).
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut torn_down: Vec<i32> = Vec::new();

    'main: loop {
        tokio::select! {
            line = stdout_lines.next_line() => match line {
                Ok(Some(line)) => {
                    let line = line.trim();
                    if line.is_empty() {
                        continue;
                    }
                    // The CLI is still producing: whatever it is doing is not
                    // the quiet end a held turn end's fallback waits for.
                    last_frame_at = tokio::time::Instant::now();
                    let frame = match wire::parse_frame(line) {
                        Ok(frame) => frame,
                        Err(e) => {
                            tracing::debug!(target: "zuse_providers::claude", "unparseable frame (skipped): {e}");
                            continue;
                        }
                    };
                    background_commands.observe(&frame);
                    if let Frame::ControlResponse(response) = &frame {
                        if stopping.as_deref() == Some(response.response.request_id.as_str()) {
                            stop_settle_at = Some(tokio::time::Instant::now() + STOP_SETTLE);
                        }
                        mcp_calls.answer(&response.response);
                        continue;
                    }
                    if let Frame::System(system) = &frame
                        && system.subtype == "init"
                        && mcp_jobs.is_none()
                        && !title_only
                        && mcp::supported(&system.capabilities)
                    {
                        mcp_jobs = Some(turn.serve_mcp());
                    }
                    if let Frame::System(system) = &frame
                        && system.subtype == "background_tasks_changed"
                    {
                        turn.set_background(system.tasks.as_ref().map_or(0, Vec::len));
                        turn.set_background_tasks(wire::live_background_tasks(
                            system.tasks.as_deref().unwrap_or_default(),
                            &background_commands,
                        ));
                    }
                    if let Frame::System(system) = &frame
                        && system.subtype == "task_notification"
                        && let (Some(id), Some(outcome)) = (
                            system.task_id.as_deref(),
                            system.status.as_deref().and_then(wire::background_outcome),
                        )
                    {
                        turn.note_background_outcome(id, outcome);
                    }
                    if let Frame::PromptSuggestion(ps) = frame {
                        if !title_only
                            && config.prompt_suggestions_enabled()
                            && !interrupted
                            && stopping.is_none()
                            && pending_steers.is_empty()
                            && !commands.waiting()
                            && let Some(text) = crate::prompt_suggestion::offerable_prompt_suggestion(
                                &ps.suggestion,
                                &config.prompt,
                                !config.attachments.is_empty(),
                            )
                        {
                            if event_tx
                                .send(Ok(AgentEvent::PromptSuggestion { text }))
                                .await
                                .is_err()
                            {
                                break 'main;
                            }
                        }
                        continue;
                    }
                    if let Frame::ControlRequest(req) = frame {
                        if title_only {
                            let line = control_response_line(&req.request_id, serde_json::json!({
                                "behavior": "deny", "message": "Tools are disabled for title generation"
                            }));
                            let _ = stdin_tx.send(StdinMsg::Line(line));
                        } else if let Some(line) = mcp_calls.permission(&req) {
                            let _ = stdin_tx.send(StdinMsg::Line(line));
                        } else {
                            handle_control_request(req, config.plan, config.auto_approves_tools(), &request_input, &stdin_tx);
                        }
                        continue;
                    }
                    // Only the CLI confirms that a prompt joined its
                    // conversation — its lifecycle or its replay, whichever
                    // comes first. Writing stdin must not split ongoing text.
                    // A confirmation covers its steer and every earlier one:
                    // superseded steers are never replayed themselves. A
                    // message a turn took up (started, or replayed) also
                    // supersedes a result held for it: that result was only
                    // the boundary, and the message's turn ends with its own.
                    let (confirmed, taken_up) = match &frame {
                        Frame::CommandLifecycle(cmd) => {
                            let started = commands.lifecycle(&cmd.command_uuid, &cmd.state);
                            // Once stopped, a message that ends without a
                            // start is one the Stop dropped.
                            let confirmed = started
                                || (!interrupted && Commands::is_terminal(&cmd.state));
                            (confirmed.then(|| cmd.command_uuid.clone()), started)
                        }
                        Frame::User(user) if user.parent_tool_use_id.is_none() => {
                            let replayed = user.uuid.clone().filter(|id| pending_steers.contains(id));
                            let taken_up = replayed.is_some();
                            (replayed, taken_up)
                        }
                        _ => (None, false),
                    };
                    if taken_up {
                        credential_boundary = false;
                        held_done = None;
                        active_since_stop = true;
                    }
                    if let Some(at) = confirmed
                        .and_then(|id| pending_steers.iter().position(|p| *p == id))
                    {
                        for _ in 0..=at {
                            pending_steers.pop_front();
                            let (prev, next) = norm.rotate_for_steer();
                            if event_tx.send(Ok(AgentEvent::Steered {
                                assistant_message_id: Some(prev), next_assistant_message_id: Some(next),
                                message_id: None,
                            })).await.is_err() { break 'main; }
                        }
                    }
                    // Every waiting message was cancelled before it started:
                    // the held result was the turn's real end after all.
                    if matches!(frame, Frame::CommandLifecycle(_))
                        && !commands.waiting()
                        && let Some(done) = held_done.take()
                    {
                        if event_tx.send(Ok(done)).await.is_err() {
                            break 'main;
                        }
                        any_done = true;
                        credential_boundary = true;
                    }
                    // The stopped turn reporting late: a result with nothing
                    // since the stop's Done. Judged on the frame, before it
                    // expands — its own Usage is not new activity — and
                    // dropped whole, usage included.
                    if matches!(frame, Frame::Result(_))
                        && !interrupted
                        && stopping.is_none()
                        && !active_since_stop
                        && stop_done_at.is_some_and(|at| at.elapsed() < STOP_SETTLE)
                    {
                        tracing::debug!(
                            target: "zuse_providers::claude",
                            "late result of a stopped turn dropped"
                        );
                        continue;
                    }
                    for ev in norm.normalize(frame, interrupted || stopping.is_some()) {
                        match &ev {
                            AgentEvent::ToolCall { id, .. } => {
                                credential_boundary = false;
                                open_tools.insert(id.clone());
                            }
                            AgentEvent::ToolResult { id, .. } => {
                                open_tools.remove(id);
                            }
                            AgentEvent::Done { .. } => open_tools.clear(),
                            AgentEvent::TextDelta { .. } | AgentEvent::ReasoningDelta { .. } => {
                                credential_boundary = false;
                            }
                            _ => {}
                        }
                        let is_done = matches!(ev, AgentEvent::Done { .. });
                        // A `now` steer ends the turn it interrupts with a
                        // result frame, and a message queued behind a turn
                        // that just ended starts another: either way that
                        // result is a steer boundary, not the end of the turn.
                        let boundary = if commands.reported {
                            commands.waiting()
                        } else {
                            !pending_steers.is_empty()
                        };
                        // New content is a new turn's: its result is its own.
                        if stop_done_at.is_some()
                            && match &ev {
                                AgentEvent::TextDelta { text }
                                | AgentEvent::ReasoningDelta { text } => !text.is_empty(),
                                AgentEvent::ToolCall { .. }
                                | AgentEvent::ToolResult { .. }
                                | AgentEvent::InputRequested { .. }
                                | AgentEvent::Subagent { .. } => true,
                                _ => false,
                            }
                        {
                            active_since_stop = true;
                        }
                        if is_done && !interrupted && stopping.is_none() && boundary {
                            held_done = Some(ev);
                            continue;
                        }
                        if is_done {
                            held_done = None;
                            // The stopped turn has ended; the runtime lives on.
                            if stopping.take().is_some() {
                                stopped_end = None;
                                stop_done_at = Some(tokio::time::Instant::now());
                                active_since_stop = false;
                            }
                            stop_settle_at = None;
                        }
                        if event_tx.send(Ok(ev)).await.is_err() {
                            break 'main; // consumer gone — reap below
                        }
                        if is_done {
                            any_done = true;
                        credential_boundary = true;
                            if interrupted {
                                done_after_interrupt = true;
                                break 'main;
                            }
                        }
                    }
                }
                Ok(None) => break 'main, // stdout EOF: the CLI exited
                Err(e) => {
                    let _ = event_tx.send(Err(HarnessError::Io(e))).await;
                    break 'main;
                }
            },

            steer = crate::receive_steer(&mut steering, &turn), if steering_open && !interrupted => match steer {
                Some(msg) => {
                    if credential_boundary && let Some(credentials) = &live_credentials {
                        let validation = tokio::select! { biased;
                            _ = interrupt.cancelled() => break 'main,
                            result = credentials.validate() => result,
                        };
                        if let Err(error) = validation {
                            let _ = event_tx.send(Err(error)).await;
                            break 'main;
                        }
                    }
                    credential_boundary = false;
                    // A new turn is starting on this live process; clear `any_done`
                    // so an unexpected exit mid-turn still emits `Done::Errored`.
                    any_done = false;
                    // A message of ours now owns whatever result comes next.
                    active_since_stop = true;
                    // A changed configuration applies before the prompt, on
                    // the same stdin the CLI reads in order.
                    if let Some(next) = msg.config {
                        reconfigures += 1;
                        if model_arg(&next) != model_arg(&config) {
                            let line = wire::set_model_request_line(
                                &format!("zuse_model_{reconfigures}"),
                                model_arg(&next).as_deref(),
                            );
                            if stdin_tx.send(StdinMsg::Line(line)).is_err() { break 'main; }
                        }
                        if flag_settings(&next) != flag_settings(&config) {
                            let line = wire::apply_flag_settings_line(
                                &format!("zuse_settings_{reconfigures}"),
                                flag_settings(&next),
                            );
                            if stdin_tx.send(StdinMsg::Line(line)).is_err() { break 'main; }
                        }
                        config = *next;
                    }
                    let id = uuid::Uuid::new_v4().to_string();
                    let images = load_image_blocks(&msg.attachments).await;
                    let line = wire::steer_message_line_with_images(
                        &apply_ultrathink(config.reasoning, &msg.prompt),
                        &id,
                        open_tools.is_empty(),
                        &images,
                    );
                    pending_steers.push_back(id.clone());
                    commands.written(id);
                    if stdin_tx.send(StdinMsg::Line(line)).is_err() { break 'main; }
                }
                None => {
                    // Mailbox closed: end the input so the run can finish
                    // after the current turn.
                    steering_open = false;
                    let _ = stdin_tx.send(StdinMsg::Close);
                }
            },

            // Stop one background task; the turn and the CLI's other tasks
            // run on. The CLI's next `background_tasks_changed` drops it.
            task = turn.background_stop_requested() => {
                stops_sent += 1;
                let line = wire::stop_task_request_line(&format!("zuse_stop_task_{stops_sent}"), &task);
                if stdin_tx.send(StdinMsg::Line(line)).is_err() {
                    break 'main;
                }
            },

            // A tool's view reaches its server beside the turn.
            Some(job) = async { mcp_jobs.as_mut()?.recv().await }, if mcp_jobs.is_some() => {
                if stdin_tx.send(StdinMsg::Line(mcp_calls.start(job))).is_err() {
                    break 'main;
                }
            },

            // End the in-flight turn, not the session: the CLI stays up, so
            // its background agents and shells keep running. Steers written
            // before the stop are cancelled with it (`cancel_queued`) — a
            // stopped turn must not continue into them.
            _ = turn.stop_requested(), if !interrupted => {
                stops_sent += 1;
                let id = format!("zuse_stop_{stops_sent}");
                pending_steers.clear();
                commands.cancel_waiting();
                stopping = Some(id.clone());
                stop_settle_at = None;
                stop_done_at = None;
                if stdin_tx.send(StdinMsg::Line(wire::stop_turn_request_line(&id))).is_err() {
                    break 'main;
                }
                // A turn end held for steer replays is that turn's real end:
                // its steers were just cancelled, so it ends stopped — once
                // the stop settles. A turn the CLI had already begun for
                // those steers reports first, and that report is the end.
                if let Some(mut done) = held_done.take() {
                    if let AgentEvent::Done { status, .. } = &mut done {
                        *status = DoneStatus::Interrupted;
                    }
                    stopped_end = Some(done);
                }
            },

            // The CLI answered the stop and no turn ended: it was between
            // turns. Settle the stop so the host sees the turn over.
            _ = tokio::time::sleep_until(stop_settle_at.unwrap_or_else(tokio::time::Instant::now)),
                if stop_settle_at.is_some() => {
                stop_settle_at = None;
                if stopping.take().is_some() {
                    let done = stopped_end.take().unwrap_or(AgentEvent::Done {
                        status: DoneStatus::Interrupted,
                        result: None,
                        error: None,
                        session_id: norm.session_id.clone(),
                    });
                    if event_tx.send(Ok(done)).await.is_err() {
                        break 'main;
                    }
                    any_done = true;
                        credential_boundary = true;
                    stop_done_at = Some(tokio::time::Instant::now());
                    active_since_stop = false;
                }
            },

            _ = interrupt.cancelled(), if !interrupt_sent => {
                interrupt_sent = true;
                interrupted = true;
                // The runtime is going: so is everything it started.
                #[cfg(unix)]
                if let Some(pid) = child.id() {
                    torn_down = crate::process::descendants(pid).await;
                }
                let _ = stdin_tx.send(StdinMsg::Line(wire::stop_turn_request_line("int_1")));
                // Escalate if the CLI doesn't wind down within the grace
                // periods: SIGTERM (kills bash trees, runs SessionEnd hooks),
                // then SIGKILL. Aborted once the child is reaped.
                if let Some(pid) = crate::process::signal_target(&child) {
                    escalation = Some(tokio::spawn(async move {
                        tokio::time::sleep(interrupt_grace).await;
                        send_signal(&pid, Signal::Term);
                        tokio::time::sleep(kill_grace).await;
                        send_signal(&pid, Signal::Kill);
                    }));
                }
            },

            _ = tokio::time::sleep_until(
                last_frame_at + commands.held_settle().unwrap_or_default()
            ), if held_done.is_some() && commands.held_settle().is_some() => {
                // The steers were absorbed into the turn that just ended.
                commands.cancel_waiting();
                while pending_steers.pop_front().is_some() {
                    let (prev, next) = norm.rotate_for_steer();
                    if event_tx.send(Ok(AgentEvent::Steered {
                        assistant_message_id: Some(prev), next_assistant_message_id: Some(next),
                        message_id: None,
                    })).await.is_err() { break 'main; }
                }
                let done = held_done.take().expect("guarded by if");
                if event_tx.send(Ok(done)).await.is_err() {
                    break 'main;
                }
                any_done = true;
                        credential_boundary = true;
            },

            _ = event_tx.closed() => break 'main,
        }
    }

    // A turn end still held when the CLI exited is the run's real end.
    if let Some(done) = held_done.take()
        && !event_tx.is_closed()
        && event_tx.send(Ok(done)).await.is_ok()
    {
        any_done = true;
    }

    // Terminal bookkeeping: never end the stream without a Done unless the
    // consumer already hung up.
    if !event_tx.is_closed() {
        if interrupted && !done_after_interrupt {
            let _ = event_tx
                .send(Ok(AgentEvent::Done {
                    status: DoneStatus::Interrupted,
                    result: None,
                    error: None,
                    session_id: norm.session_id.clone(),
                }))
                .await;
        } else if !interrupted && !any_done {
            let status = match tokio::time::timeout(Duration::from_millis(50), child.wait()).await {
                Ok(Ok(status)) => Some(status),
                _ => child.try_wait().ok().flatten(),
            };
            let _ = event_tx
                .send(Ok(AgentEvent::Done {
                    status: DoneStatus::Errored,
                    result: None,
                    error: Some(crate::crash_message("claude", status, &stderr_tail)),
                    session_id: norm.session_id.clone(),
                }))
                .await;
        }
    }

    crate::shutdown_agent(&mut child, torn_down, kill_grace).await;
    if let Some(handle) = escalation {
        handle.abort();
    }
}

/// How far the CLI has taken each stdin user message we wrote, by the uuid
/// it was written with. A `result` frame ends the TURN only when no message
/// is still waiting to be taken up. A waiting one makes the result a steer
/// boundary — a `now` steer aborting the turn it interrupts, or a message
/// queued behind a turn that just finished — and that message's own turn
/// ends with its own result. Deciding this from the CLI's own lifecycle
/// rather than from quiet time: a held result released by a quiet timer
/// marked the steered turn done mid-way through any long tool call.
#[derive(Default)]
struct Commands {
    /// Uuid → how far it got. Ended commands are dropped.
    open: std::collections::HashMap<String, CommandState>,
    /// The CLI reports `command_lifecycle`. Older CLIs never do: their only
    /// confirmation is the replay, and the settle fallback covers the rest.
    reported: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum CommandState {
    /// On stdin; the CLI has not acknowledged it yet.
    Written,
    /// The CLI read it and will start or cancel it.
    Queued,
    /// A turn took it up.
    Started,
}

impl Commands {
    /// Without lifecycle reports, how long a held result waits in silence
    /// for the replay that supersedes it.
    const UNREPORTED_SETTLE: Duration = Duration::from_secs(5);
    /// A lifecycle-reporting CLI acknowledges a message as soon as it reads
    /// it. A hold resting only on unacknowledged messages is a safety net
    /// against a message the CLI never reports, not a timing guess.
    const UNACKNOWLEDGED_SETTLE: Duration = Duration::from_secs(30);

    fn written(&mut self, id: String) {
        self.open.insert(id, CommandState::Written);
    }

    fn is_terminal(state: &str) -> bool {
        matches!(state, "completed" | "cancelled" | "canceled" | "failed")
    }

    /// Apply one `command_lifecycle` frame. True when a turn took the
    /// command up (`started`).
    fn lifecycle(&mut self, id: &str, state: &str) -> bool {
        self.reported = true;
        if Self::is_terminal(state) {
            self.open.remove(id);
            return false;
        }
        let next = match state {
            "started" => CommandState::Started,
            "queued" => CommandState::Queued,
            _ => return false,
        };
        if let Some(current) = self.open.get_mut(id)
            && *current != CommandState::Started
        {
            *current = next;
        }
        next == CommandState::Started
    }

    /// A message is written or queued but no turn has taken it up.
    fn waiting(&self) -> bool {
        self.open.values().any(|s| *s != CommandState::Started)
    }

    /// A stop's `cancel_queued` drops every message not yet taken up.
    fn cancel_waiting(&mut self) {
        self.open.retain(|_, s| *s == CommandState::Started);
    }

    /// The quiet time after which a held result is released as the turn's
    /// end; `None` = only the CLI's own lifecycle settles it.
    fn held_settle(&self) -> Option<Duration> {
        if !self.reported {
            Some(Self::UNREPORTED_SETTLE)
        } else if self.open.values().any(|s| *s == CommandState::Queued) {
            // A queued message always starts or is cancelled.
            None
        } else {
            Some(Self::UNACKNOWLEDGED_SETTLE)
        }
    }
}

/// The CLI permission mode for each access level. "Approve for me" is
/// Claude Code's own `auto` mode: its classifier approves routine actions and
/// the tool calls it still escalates reach `can_use_tool`, which asks the user.
fn permission_args(request: &RunRequest) -> &'static [&'static str] {
    if request.plan {
        &["--permission-mode", "plan"]
    } else if request.auto_approves_tools() {
        &[
            "--permission-mode",
            "bypassPermissions",
            "--dangerously-skip-permissions",
        ]
    } else if request.sandbox.automatic_review() {
        &["--permission-mode", "auto"]
    } else {
        &["--permission-mode", "default"]
    }
}

type RequestInputFn = Box<
    dyn Fn(Vec<UserInputQuestion>) -> tokio::sync::oneshot::Receiver<Vec<UserInputAnswer>>
        + Send
        + Sync,
>;

/// Permission requests use the selected posture. Plan mode never grants a
/// requested escalation; full access bypasses approval only when explicitly
/// enabled. Content questions always use the engine's input bridge.
fn handle_control_request(
    req: ControlRequestFrame,
    plan: bool,
    auto_approve: bool,
    request_input: &Arc<RequestInputFn>,
    stdin_tx: &mpsc::UnboundedSender<StdinMsg>,
) {
    if req.request.subtype != "can_use_tool" {
        tracing::debug!(
            target: "zuse_providers::claude",
            "unhandled control_request subtype: {}", req.request.subtype
        );
        return;
    }
    if req.request.tool_name != "AskUserQuestion" {
        if plan {
            let line =
                control_response_line(&req.request_id, plan_mode_denial(&req.request.tool_name));
            let _ = stdin_tx.send(StdinMsg::Line(line));
        } else if auto_approve {
            let line = control_response_line(&req.request_id, allow_response(req.request.input));
            let _ = stdin_tx.send(StdinMsg::Line(line));
        } else {
            let question = tool_approval_question(&req.request.tool_name, &req.request.input);
            let request_input = Arc::clone(request_input);
            let stdin_tx = stdin_tx.clone();
            tokio::spawn(async move {
                let answers = (request_input)(vec![question.clone()])
                    .await
                    .unwrap_or_default();
                let approved = answers.iter().any(|answer| {
                    answer.question_id == question.id
                        && answer
                            .labels
                            .iter()
                            .any(|label| label.eq_ignore_ascii_case("yes"))
                });
                let response = if approved {
                    allow_response(req.request.input)
                } else {
                    serde_json::json!({"behavior":"deny","message":"The user did not approve this action."})
                };
                let _ = stdin_tx.send(StdinMsg::Line(control_response_line(
                    &req.request_id,
                    response,
                )));
            });
        }
        return;
    }
    let request_input = Arc::clone(request_input);
    let stdin_tx = stdin_tx.clone();
    tokio::spawn(async move {
        let request_id = req.request_id;
        let input = req.request.input;
        let questions = parse_questions(&input);
        // The engine's input bridge is the SOLE emitter of
        // `InputRequested`/`InputResolved`: it mints the request id, parks the
        // resolver for `respond_input`, and surfaces both events. Emitting our
        // own copy here (keyed by Claude's control-request id) folded a SECOND
        // input part into the doc whose id no resolver knew — the QuestionPanel
        // answered that unanswerable twin and the run never resumed.
        //
        // A dropped sender (caller went away) degrades to empty answers so the
        // agent is unblocked rather than wedged.
        let answers = (request_input)(questions.clone()).await.unwrap_or_default();
        let updated = updated_input_with_answers(&input, &questions, &answers);
        let line = control_response_line(&request_id, allow_response(updated));
        let _ = stdin_tx.send(StdinMsg::Line(line));
    });
}

/// What plan mode answers a permission request. Leaving plan mode is the
/// user's call in Zuse: the finished turn's plan gets Approve / Keep planning
/// in place of the composer, so the exit-plan tool is told to end the turn
/// with the plan written out rather than to ask for plan mode to be turned off.
fn plan_mode_denial(tool: &str) -> Value {
    let message = if tool.eq_ignore_ascii_case("ExitPlanMode") {
        "The user reviews plans in Zuse, which offers to approve this one once your turn ends. Write the complete plan as your final message and end your turn; do not call ExitPlanMode again."
    } else {
        "This chat is in plan mode. Turn plan mode off before allowing this action."
    };
    serde_json::json!({ "behavior": "deny", "message": message })
}

fn tool_approval_question(tool: &str, input: &Value) -> UserInputQuestion {
    let preview: String = input.to_string().chars().take(4000).collect();
    UserInputQuestion {
        approval_prompt: None,
        approval: Some(zuse_protocol::permission::ToolApproval::new(
            format!("claude:{tool}"),
            input.clone(),
            "Yes",
            "No",
        )),
        id: uuid::Uuid::new_v4().to_string(),
        header: format!("Approve {tool}"),
        question: format!("Claude wants to use {tool}. Allow this action?\n\n{preview}"),
        options: vec!["Yes".into(), "No".into()],
        prefill: None,
        multiline: false,
        multi_select: false,
        takes_files: false,
    }
}

/// Parse Claude's `AskUserQuestion` tool input into [`UserInputQuestion`]s
/// (tolerant of `header`/`title`, `question`/`prompt`, string or object
/// options — option descriptions are dropped, the wire type carries labels).
fn parse_questions(input: &Value) -> Vec<UserInputQuestion> {
    let raw = input.get("questions").and_then(Value::as_array);
    raw.map(|a| a.as_slice())
        .unwrap_or_default()
        .iter()
        .map(|q| {
            let field =
                |keys: [&str; 2]| keys.iter().find_map(|k| q.get(*k).and_then(Value::as_str));
            UserInputQuestion {
                approval_prompt: None,
                approval: None,
                id: uuid::Uuid::new_v4().to_string(),
                header: field(["header", "title"]).unwrap_or("Question").into(),
                question: field(["question", "prompt"]).unwrap_or("").into(),
                prefill: None,
                multiline: false,
                multi_select: ["multiSelect", "multi_select"]
                    .iter()
                    .find_map(|k| q.get(*k).and_then(Value::as_bool))
                    .unwrap_or(false),
                options: q
                    .get("options")
                    .and_then(Value::as_array)
                    .map(|a| a.as_slice())
                    .unwrap_or_default()
                    .iter()
                    .map(|op| match op {
                        Value::String(s) => s.clone(),
                        other => other
                            .get("label")
                            .or_else(|| other.get("value"))
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .into(),
                    })
                    .collect(),
                takes_files: true,
            }
        })
        .collect()
}

/// Merge the user's answers back into the tool input, keyed by question text
/// (single-select ⇒ a string, multi-select ⇒ an array), as the tool expects.
fn updated_input_with_answers(
    input: &Value,
    questions: &[UserInputQuestion],
    answers: &[UserInputAnswer],
) -> Value {
    let mut updated = match input {
        Value::Object(map) => map.clone(),
        _ => serde_json::Map::new(),
    };
    let mut by_question = serde_json::Map::new();
    for q in questions {
        let labels: Vec<String> = answers
            .iter()
            .find(|a| a.question_id == q.id)
            .map(|a| a.labels.clone())
            .unwrap_or_default();
        let value = if q.multi_select {
            Value::Array(labels.into_iter().map(Value::String).collect())
        } else {
            Value::String(labels.into_iter().next().unwrap_or_default())
        };
        by_question.insert(q.question.clone(), value);
    }
    updated.insert("answers".into(), Value::Object(by_question));
    Value::Object(updated)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn saved_tool_approval_keeps_the_complete_input_and_questions_have_no_grant() {
        let input = json!({"command": "x".repeat(9000), "timeout": 5000});
        let question = tool_approval_question("Bash", &input);
        assert_eq!(question.approval.unwrap().input, input);
        let questions = parse_questions(
            &json!({"questions":[{"question":"Continue?", "options":[{"label":"Yes"},{"label":"No"}]}]}),
        );
        assert_eq!(questions.len(), 1);
        assert!(questions[0].approval.is_none());
    }

    #[test]
    fn access_levels_map_to_claude_permission_modes() {
        let plan: RunRequest = serde_json::from_value(
            json!({"prompt":"","cwd":"/tmp","sandbox":"danger-full-access","autoApprove":true,"plan":true}),
        )
        .unwrap();
        assert_eq!(permission_args(&plan), ["--permission-mode", "plan"]);
        for (sandbox, auto, mode) in [
            (zuse_protocol::SandboxLevel::WorkspaceWrite, true, "default"),
            (zuse_protocol::SandboxLevel::Auto, true, "auto"),
            (zuse_protocol::SandboxLevel::Auto, false, "auto"),
            (
                zuse_protocol::SandboxLevel::DangerFullAccess,
                true,
                "bypassPermissions",
            ),
            (
                zuse_protocol::SandboxLevel::DangerFullAccess,
                false,
                "default",
            ),
        ] {
            let request: RunRequest = serde_json::from_value(
                json!({"prompt":"","cwd":"/tmp","sandbox":sandbox,"autoApprove":auto}),
            )
            .unwrap();
            assert_eq!(
                permission_args(&request)[..2],
                ["--permission-mode", mode],
                "{sandbox:?}"
            );
        }
    }

    #[test]
    fn answers_key_by_question_text() {
        let input =
            json!({"questions": [{"header": "H", "question": "Pick one", "options": ["A", "B"]}]});
        let qs = parse_questions(&input);
        let answers = vec![UserInputAnswer {
            question_id: qs[0].id.clone(),
            labels: vec!["B".into()],
            attachments: Vec::new(),
        }];
        let updated = updated_input_with_answers(&input, &qs, &answers);
        assert_eq!(updated["answers"]["Pick one"], json!("B"));
        // Original input is preserved alongside the answers.
        assert!(updated["questions"].is_array());
    }

    #[test]
    fn files_reach_claude_with_the_answer_they_belong_to() {
        let input = json!({"questions": [
            {"header": "Layout", "question": "Which layout?", "options": ["Grid", "List"]},
            {"header": "Parts", "question": "Which parts?", "options": ["Head", "Foot"], "multiSelect": true}
        ]});
        let asked = parse_questions(&input);
        assert!(asked.iter().all(|question| question.takes_files));
        let given = |ix: usize, label: &str, file: &str| UserInputAnswer {
            question_id: asked[ix].id.clone(),
            labels: vec![label.into()],
            attachments: vec![file.into()],
        };
        let answers = zuse_protocol::answer_files::for_agent(
            &asked,
            &[
                given(0, "Like this", "/up/sketch.png"),
                given(1, "Head", "/up/notes.txt"),
            ],
        );
        let updated = updated_input_with_answers(&input, &asked, &answers);
        let layout = updated["answers"]["Which layout?"].as_str().unwrap();
        assert!(layout.starts_with("Like this\n"));
        assert!(layout.ends_with("- /up/sketch.png"));
        // Several can be picked, so the files are one more entry.
        let parts = updated["answers"]["Which parts?"].as_array().unwrap();
        assert_eq!(parts.len(), 2);
        assert_eq!(parts[0], "Head");
        assert!(parts[1].as_str().unwrap().ends_with("- /up/notes.txt"));
    }
}

#[cfg(test)]
mod mcp_injection_tests {
    use super::*;

    #[test]
    fn mcp_config_arg_spells_the_server_the_way_the_cli_reads_it() {
        let mcp = zuse_protocol::McpServer {
            name: "zuse".into(),
            command: "/opt/zuse/zuse".into(),
            args: vec!["mcp".into()],
            env: [("ZUSE_CHAT_ID".to_owned(), "chat-1".to_owned())]
                .into_iter()
                .collect(),
        };
        let parsed: Value = serde_json::from_str(&mcp_config_arg(&mcp)).unwrap();
        assert_eq!(parsed["mcpServers"]["zuse"]["command"], "/opt/zuse/zuse");
        assert_eq!(
            parsed["mcpServers"]["zuse"]["args"],
            serde_json::json!(["mcp"])
        );
        assert_eq!(
            parsed["mcpServers"]["zuse"]["env"]["ZUSE_CHAT_ID"],
            "chat-1"
        );
    }
}

#[cfg(test)]
mod context_window_tests {
    use super::*;

    fn request(context: Option<&str>) -> RunRequest {
        let mut options = serde_json::Map::new();
        if let Some(context) = context {
            options.insert("contextWindow".into(), context.into());
        }
        serde_json::from_value(serde_json::json!({
            "prompt": "x", "cwd": "/tmp", "sandbox": "workspace-write", "autoApprove": false,
            "model": "claude-opus-5-5",
            "modelOptions": options,
        }))
        .unwrap()
    }

    /// 400K is Claude Code's own default: the model as named, its own
    /// compaction. Other sizes set `autoCompactWindow`; past 400K they need
    /// the 1M window.
    #[test]
    fn context_sizes_map_to_the_model_and_auto_compact_window() {
        for (context, model, window) in [
            (None, "claude-opus-5-5", Value::Null),
            (Some("400k"), "claude-opus-5-5", Value::Null),
            (Some("200k"), "claude-opus-5-5", Value::from(200_000)),
            (Some("600k"), "claude-opus-5-5[1m]", Value::from(600_000)),
            (Some("1m"), "claude-opus-5-5[1m]", Value::from(1_000_000)),
        ] {
            let request = request(context);
            assert_eq!(model_arg(&request).as_deref(), Some(model), "{context:?}");
            assert_eq!(
                flag_settings(&request)["autoCompactWindow"],
                window,
                "{context:?}"
            );
        }
    }
}
