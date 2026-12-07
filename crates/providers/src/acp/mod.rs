//! ACP harness: spawns an Agent Client Protocol agent (JSON-RPC 2.0 over
//! stdio, protocol v1) and maps its session updates onto [`AgentEvent`]s.
//!
//! KEPT ONLY for agents built ground-up on ACP: Grok ([`AcpHarness::grok`],
//! `grok agent stdio`), Devin ([`AcpHarness::devin`], `devin acp`) and Hermes
//! ([`AcpHarness::hermes`], `hermes acp`) and Antigravity
//! ([`AcpHarness::antigravity`], Google's `agy_acp_server`, installed from its
//! pinned release archive). Pi, Claude, Codex and Cursor use native drivers
//! ([`crate::ClaudeHarness`], [`crate::CodexHarness`], [`crate::CursorHarness`])
//! after adapter-mediated ACP kept manufacturing done-status bugs the native
//! wires don't have (turn-hold bookkeeping vs the CLI's own eager result).
//!
//! - `initialize` (protocolVersion 1, fs/terminal capabilities declined) →
//!   `session/new`, or `session/load` with a fresh-session fallback when
//!   resuming; replayed history during a load is dropped (the doc already
//!   holds it).
//! - `session/prompt` owns the turn: its response's `stopReason` ends the
//!   turn (`cancelled` → Interrupted, `refusal` → Errored, else Completed).
//! - `session/update` notifications normalize per [`normalize::map_update`].
//! - Permissions follow the selected access posture. Restricted actions and
//!   content questions use the engine's input bridge; read-only denies escalation.
//! - Steering: agents advertising `_session/steering` get mid-turn injection;
//!   others queue steers and deliver them as the next `session/prompt` at the
//!   turn boundary. The session stays parked between turns while the
//!   steering mailbox lives.
//! - Turn stop ([`crate::TurnControl::stop_turn`]): `session/cancel` settles
//!   the prompt `cancelled`; the agent and its session take the next prompt.
//! - Interrupt: `session/cancel`, escalating SIGTERM → SIGKILL; the stream
//!   always ends with `Done { status: Interrupted }`.

mod antigravity_paths;
mod devin_models;
mod normalize;
mod subagent;
mod subagent_devin;
mod system_message;

use std::collections::{BTreeMap, VecDeque};
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::process::{ChildStdin, ChildStdout};
use async_trait::async_trait;
use futures::StreamExt;
use futures::future::BoxFuture;
use futures::stream::{BoxStream, FuturesUnordered};
use serde_json::{Value, json};
use tokio::io::AsyncBufReadExt;
use tokio::sync::mpsc;

use zuse_protocol::{
    AgentEvent, DoneStatus, HarnessId, Model, ModelOption, ModelOptionChoice, ReasoningLevel,
    RunRequest, SlashCommand, SteeringMode, UserInputAnswer, UserInputQuestion,
};

use crate::jsonrpc::{Incoming, RpcClient};
pub(crate) use crate::process::owned as child;
use crate::process::{Command, Stdio};
use crate::scratch::ScratchDir;
use crate::{
    CancellationToken, Harness, HarnessError, RunControls, Signal, send_signal, shutdown_child,
};
use child::Child;
use normalize::{map_update, parse_commands, preferred_allow_option};
use subagent::SubagentTracker;
use subagent_devin::{DevinTracker, SIDEKICK_CHIP_PREFIX};

const DEFAULT_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(120);
const DEFAULT_MODEL_DISCOVERY_TIMEOUT: Duration = Duration::from_secs(10);
// The one-file server unpacks on launch. A local cold probe took 1.903s, but
// slower disks need substantially more headroom than the generic 10s budget.
const ANTIGRAVITY_DISCOVERY_TIMEOUT: Duration = Duration::from_secs(90);
// omp builds its provider catalog before answering `session/new`: a cold first
// session took 13.5s on this machine, past the generic 10s budget, and a
// timeout there leaves the picker with no models at all.
const OMP_DISCOVERY_TIMEOUT: Duration = Duration::from_secs(60);
/// Per-agent configuration: which binary to spawn and what to tell the picker.
struct AcpAgentSpec {
    id: HarnessId,
    display_name: &'static str,
    /// Binary name searched on PATH (and platform install dirs).
    executable: &'static str,
    /// Env var overriding executable resolution (tests, custom installs).
    env_override: &'static str,
    /// Arguments that put the binary in ACP-serving mode.
    args: &'static [&'static str],
    /// Pinned npm package (`name@version`) installed ONCE into the managed
    /// adapters dir when the binary isn't already present — the launch then
    /// spawns `node <entry>` directly, keeping npm (and every way a user's
    /// npm state can break) out of chat turns. See [`crate::adapter_install`].
    npm_package: Option<&'static str>,
    /// pinned release archive for this platform, installed once into the
    /// managed adapters dir when the binary isn't already present. See
    /// [`crate::archive_install`].
    archive: Option<crate::archive_install::ArchivePin>,
    /// Extra install locations to probe after PATH.
    extra_paths: fn() -> Vec<PathBuf>,
    /// The agent's own CLI binary (`claude`, `codex`, …) — what "installed"
    /// means to the user. Distinct from `executable` where the spawned adapter
    /// wraps the CLI (third-party ACP adapters), and the npx
    /// fallback deliberately doesn't count: npx can fetch an adapter on
    /// demand, but an absent CLI still means no logins/config to drive.
    cli_executable: &'static str,
    /// Extra install locations probed for [`Self::cli_executable`].
    cli_extra_paths: fn() -> Vec<PathBuf>,
    /// Search summary + install hint for the NotInstalled error.
    install_hint: &'static str,
    models: fn() -> Vec<Model>,
    steering_mode: SteeringMode,
    /// Effort ladder surfaced in the picker; applied per session via the
    /// `thought_level` config option (must mirror the registry descriptor).
    reasoning_levels: &'static [ReasoningLevel],
    /// Transform applied to the initial prompt and every steer — Claude's
    /// Ultrathink is a prompt-prefix convention, not an effort flag.
    prompt_transform: fn(Option<ReasoningLevel>, &str) -> String,
    /// Preference-ordered `thought_level` value ids for the run's reasoning
    /// (per-agent clamping, e.g. Claude xhigh→max off the xhigh family). The
    /// first value the agent actually advertises wins.
    effort_values: fn(Option<ReasoningLevel>, Option<&str>) -> Vec<&'static str>,
    /// Levels appended to a DISCOVERED model's non-empty ladder: modes the
    /// wire can't advertise because they aren't `thought_level` values.
    ladder_extras: &'static [ReasoningLevel],
    /// The agent emits `_x.ai/session/prompt_complete` (Grok): treat it as
    /// the AUTHORITATIVE turn end — grok's `session/prompt` RPC can hang
    /// silently after the turn really finished (field reports: total silent
    /// non-response on some machines). The prompt response stays as the
    /// fallback; whichever lands first settles the turn, exactly once.
    prompt_complete_extension: bool,
    /// Bound on prompt-send → FIRST sign of life on the wire. `None`
    /// disables. Grok's healthy runs acknowledge a prompt within
    /// milliseconds (queue bookkeeping precedes any model work), so total
    /// silence past this window is a wedged agent (a stale shared leader,
    /// a dead update check) — surface a visible error chip instead of
    /// indefinite Working.
    prompt_stall: Option<Duration>,
    /// Agent-specific advice appended to the stall error chip: what a wedge
    /// usually means for THIS agent and what the user can check.
    stall_hint: &'static str,
    /// the agent advertises every effort as its own model id (`…-low`,
    /// `…-high`) instead of a `thought_level` option: discovered variants fold
    /// into one row with a ladder, and a run sends the variant for its level.
    effort_in_model_id: bool,
    /// auth method to sign in with when `session/new` answers auth_required —
    /// for agents that expect the client to pick one before the first session.
    auth_method: Option<&'static str>,
    /// folders of `<skill>/SKILL.md` the agent loads itself but never
    /// advertises, listed as slash commands alongside its own.
    skill_dirs: fn() -> Vec<PathBuf>,
    /// advertised commands the picker leaves out.
    hidden_commands: &'static [&'static str],
    /// A prompt cancelled before it produced anything vanishes from the
    /// agent's history (Grok, verified live); preemption re-sends its text.
    drops_unstarted_cancelled_prompt: bool,
}

fn identity_transform(_reasoning: Option<ReasoningLevel>, text: &str) -> String {
    text.to_owned()
}

/// PATH + login-shell + extra dirs + node-version-manager scan for a binary.
pub(crate) fn find_on_paths(exe: &str, extra: Vec<PathBuf>) -> Option<PathBuf> {
    crate::executable::find_on_paths(exe, extra)
}

/// Generic effort ladder for agents without their own clamping rules.
fn default_effort_values(
    reasoning: Option<ReasoningLevel>,
    _model: Option<&str>,
) -> Vec<&'static str> {
    let Some(level) = reasoning else {
        return Vec::new();
    };
    match level {
        ReasoningLevel::Minimal => vec!["minimal", "low"],
        ReasoningLevel::Low => vec!["low", "minimal"],
        ReasoningLevel::Medium => vec!["medium"],
        ReasoningLevel::High => vec!["high"],
        ReasoningLevel::XHigh => vec!["xhigh", "x-high", "high"],
        ReasoningLevel::Max => vec!["max", "xhigh", "high"],
        ReasoningLevel::Ultra | ReasoningLevel::Ultracode | ReasoningLevel::Ultrathink => {
            vec!["ultra", "max", "high"]
        }
    }
}

/// Devin's `thought_level` also offers `none` ("No Thinking"), which the
/// catalog maps to Zuse's lowest level.
fn devin_effort_values(
    reasoning: Option<ReasoningLevel>,
    model: Option<&str>,
) -> Vec<&'static str> {
    match reasoning {
        Some(ReasoningLevel::Minimal) => vec!["none", "minimal", "low"],
        _ => default_effort_values(reasoning, model),
    }
}

fn grok_install_paths() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(home) = crate::executable::home_dir() {
        dirs.push(home.join(".local").join("bin").join("grok"));
        dirs.push(home.join(".grok").join("bin").join("grok"));
        dirs.push(home.join(".npm-global").join("bin").join("grok"));
    }
    dirs.push(PathBuf::from("/opt/homebrew/bin/grok"));
    dirs.push(PathBuf::from("/usr/local/bin/grok"));
    dirs
}

fn grok_spec() -> AcpAgentSpec {
    AcpAgentSpec {
        id: HarnessId::Grok,
        display_name: "Grok",
        executable: "grok",
        env_override: "GROK_EXECUTABLE",
        // Flag placement verified against grok 1.0.4: `--no-auto-update` is
        // TOP-LEVEL (before the subcommand) and kills the launch-time update
        // check (a silent multi-second network stall); `--no-leader` lives on
        // the `agent` subcommand and starts a fresh agent even when
        // `[cli] use_leader` is set — leader mode ATTACHES `agent stdio` to a
        // shared process via ~/.grok/leader.sock, so a wedged/stale leader
        // (the user's TUI) reads as total silent non-response in zuse.
        args: &["--no-auto-update", "agent", "--no-leader", "stdio"],
        npm_package: Some("@xai-official/grok@1.0.4"),
        archive: None,
        extra_paths: grok_install_paths,
        cli_executable: "grok",
        cli_extra_paths: grok_install_paths,
        install_hint: "grok (searched PATH, the login shell's PATH, ~/.local/bin, \
             ~/.grok/bin, ~/.npm-global/bin, /opt/homebrew/bin, /usr/local/bin, and \
             fnm/nvm/volta/pnpm/bun install dirs; install with \
             `curl -fsSL https://x.ai/cli/install.sh | bash` or \
             `npm install -g @xai-official/grok`; set GROK_EXECUTABLE to override)",
        models: || {
            vec![Model {
                id: "grok-4.5".into(),
                label: "Grok 4.5".into(),
                description: Some("xAI's coding model — 500k context".into()),
                reasoning_levels: vec![
                    ReasoningLevel::Low,
                    ReasoningLevel::Medium,
                    ReasoningLevel::High,
                ],
                options: Vec::new(),
            }]
        },
        // No `_session/steering` extension: a steer preempts the generation
        // (waiting out running tools) and continues the turn — immediate.
        steering_mode: SteeringMode::StepBoundary,
        // Grok Build's advertised efforts (default high); applied through the
        // session's `thought_level` config option.
        reasoning_levels: &[
            ReasoningLevel::Low,
            ReasoningLevel::Medium,
            ReasoningLevel::High,
        ],
        prompt_transform: identity_transform,
        effort_values: default_effort_values,
        ladder_extras: &[],
        // Verified live (1.0.4): the notification fires with the echoed
        // `_meta.promptId`, just ahead of the RPC response.
        prompt_complete_extension: true,
        prompt_stall: Some(Duration::from_secs(30)),
        stall_hint: "The agent process is likely wedged — a stale shared leader \
             process or a hung startup check; zuse launches it with --no-leader \
             and --no-auto-update to avoid both.",
        effort_in_model_id: false,
        auth_method: None,
        skill_dirs: Vec::new,
        hidden_commands: &[],
        drops_unstarted_cancelled_prompt: true,
    }
}

fn devin_install_paths() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(home) = crate::executable::home_dir() {
        // The official installer's launcher symlink (the binary lives below
        // ~/.local/share/devin/cli/_versions).
        dirs.push(home.join(".local").join("bin").join("devin"));
    }
    dirs.push(PathBuf::from("/opt/homebrew/bin/devin"));
    dirs.push(PathBuf::from("/usr/local/bin/devin"));
    dirs
}

fn devin_spec() -> AcpAgentSpec {
    AcpAgentSpec {
        id: HarnessId::Devin,
        display_name: "Devin",
        executable: "devin",
        env_override: "DEVIN_EXECUTABLE",
        args: &["acp"],
        // Native ACP server — no adapter package in between.
        npm_package: None,
        archive: None,
        extra_paths: devin_install_paths,
        cli_executable: "devin",
        cli_extra_paths: devin_install_paths,
        install_hint: "devin (searched PATH, the login shell's PATH, ~/.local/bin, \
             /opt/homebrew/bin, and /usr/local/bin; install with \
             `curl -fsSL https://cli.devin.ai/install.sh | bash` or \
             `brew install --cask devin-cli`, then `devin auth login`; set \
             DEVIN_EXECUTABLE to override)",
        // Fallback metadata only: discovery uses `devin models list`, grouped
        // into one model per family with effort levels (see `devin_models`).
        models: || {
            vec![
                Model {
                    id: "swe-1-7-medium".into(),
                    label: "SWE-1.7 Medium".into(),
                    description: Some("Devin's default coding model".into()),
                    reasoning_levels: Vec::new(),
                    options: Vec::new(),
                },
                Model {
                    id: "claude-fable-5-1-high".into(),
                    label: "Claude Fable 5.1 High".into(),
                    description: Some("Anthropic's frontier model through Devin".into()),
                    reasoning_levels: Vec::new(),
                    options: Vec::new(),
                },
                Model {
                    id: "adaptive".into(),
                    label: "Adaptive".into(),
                    description: Some("Devin picks the model per request".into()),
                    reasoning_levels: Vec::new(),
                    options: Vec::new(),
                },
            ]
        },
        // No `_session/steering` extension: a steer preempts the generation
        // (waiting out running tools) and continues the turn — immediate.
        steering_mode: SteeringMode::StepBoundary,
        // Effort levels are per model (catalog groups, see `devin_models`)
        // and applied through the session's `thought_level` option.
        reasoning_levels: &[],
        prompt_transform: identity_transform,
        effort_values: devin_effort_values,
        ladder_extras: &[],
        prompt_complete_extension: false,
        prompt_stall: None,
        stall_hint: "The agent process is likely wedged.",
        effort_in_model_id: false,
        auth_method: None,
        skill_dirs: Vec::new,
        hidden_commands: &[],
        drops_unstarted_cancelled_prompt: false,
    }
}

fn hermes_install_paths() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(home) = crate::executable::home_dir() {
        dirs.push(home.join(".local").join("bin").join("hermes"));
        dirs.push(home.join(".hermes").join("bin").join("hermes"));
    }
    dirs.push(PathBuf::from("/opt/homebrew/bin/hermes"));
    dirs.push(PathBuf::from("/usr/local/bin/hermes"));
    dirs
}

fn gemini_spec() -> AcpAgentSpec {
    AcpAgentSpec {
        id: HarnessId::Gemini,
        display_name: "Gemini CLI",
        executable: "gemini",
        env_override: "GEMINI_EXECUTABLE",
        args: &["--experimental-acp", "--allowed-mcp-server-names=zuse"],
        cli_executable: "gemini",
        extra_paths: Vec::new,
        cli_extra_paths: Vec::new,
        install_hint: "Install Gemini CLI and sign in with `gemini`; GEMINI_EXECUTABLE can select a custom installation.",
        models: Vec::new,
        skill_dirs: Vec::new,
        ..hermes_spec()
    }
}

fn kiro_spec() -> AcpAgentSpec {
    AcpAgentSpec {
        id: HarnessId::Kiro,
        display_name: "Kiro CLI",
        executable: "kiro-cli",
        env_override: "KIRO_EXECUTABLE",
        args: &["acp"],
        cli_executable: "kiro-cli",
        extra_paths: Vec::new,
        cli_extra_paths: Vec::new,
        install_hint: "Install Kiro CLI and run `kiro-cli login`; KIRO_EXECUTABLE can select a custom installation.",
        models: Vec::new,
        skill_dirs: Vec::new,
        ..hermes_spec()
    }
}

fn hermes_spec() -> AcpAgentSpec {
    AcpAgentSpec {
        id: HarnessId::Hermes,
        display_name: "Hermes",
        executable: "hermes",
        env_override: "HERMES_EXECUTABLE",
        args: &["acp"],
        // Python/uv install — no npm fallback exists.
        npm_package: None,
        archive: None,
        extra_paths: hermes_install_paths,
        cli_executable: "hermes",
        cli_extra_paths: hermes_install_paths,
        install_hint: "hermes (searched PATH, the login shell's PATH, ~/.local/bin, \
             ~/.hermes/bin, /opt/homebrew/bin, /usr/local/bin, and fnm/nvm/volta/pnpm/bun \
             install dirs; install with \
             `curl -fsSL https://hermes-agent.nousresearch.com/install.sh | bash`, then \
             `cd ~/.hermes/hermes-agent && uv pip install -e '.[acp]'` for the ACP \
             server; set HERMES_EXECUTABLE to override)",
        // Hermes derives its model list from the providers the user has
        // authenticated (`hermes model`); these are the Nous flagships every
        // portal account gets. Ids the agent doesn't advertise are skipped by
        // the config-option set, falling back to the agent's own default.
        models: || {
            vec![
                Model {
                    id: "hermes-4-405b".into(),
                    label: "Hermes 4 405B".into(),
                    description: Some("Nous Research's hybrid-reasoning flagship".into()),
                    reasoning_levels: Vec::new(),
                    options: Vec::new(),
                },
                Model {
                    id: "hermes-4-70b".into(),
                    label: "Hermes 4 70B".into(),
                    description: Some("Faster Hermes 4 — same post-training, 70B".into()),
                    reasoning_levels: Vec::new(),
                    options: Vec::new(),
                },
            ]
        },
        // No `_session/steering` extension: steers deliver at turn boundaries.
        steering_mode: SteeringMode::TurnBoundary,
        // Hermes exposes no effort config over ACP today (hybrid reasoning is
        // model-internal); revisit when the adapter advertises a ladder.
        reasoning_levels: &[],
        prompt_transform: identity_transform,
        effort_values: default_effort_values,
        ladder_extras: &[],
        prompt_complete_extension: false,
        prompt_stall: None,
        stall_hint: "The agent process is likely wedged.",
        effort_in_model_id: false,
        auth_method: None,
        skill_dirs: Vec::new,
        hidden_commands: &[],
        drops_unstarted_cancelled_prompt: false,
    }
}

/// Oh My Pi's installer drops the binary in `~/.local/bin`; mise (the common
/// install on developer machines) exposes it through a shims symlink that
/// survives upgrades. Neither is guaranteed on a GUI app's PATH, and the
/// generic version-manager scan knows fnm/nvm/volta but not mise.
fn omp_install_paths() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(home) = crate::executable::home_dir() {
        dirs.push(home.join(".local/share/mise/shims/omp"));
        dirs.push(home.join(".local/share/mise/installs/oh-my-pi/latest/omp"));
        dirs.push(home.join(".local/bin/omp"));
    }
    dirs.push(PathBuf::from("/opt/homebrew/bin/omp"));
    dirs.push(PathBuf::from("/usr/local/bin/omp"));
    dirs
}

fn omp_spec() -> AcpAgentSpec {
    AcpAgentSpec {
        id: HarnessId::OhMyPi,
        display_name: "Oh My Pi",
        executable: "omp",
        env_override: "OMP_EXECUTABLE",
        args: &["acp"],
        // Standalone binary from omp.sh — no npm or archive fallback.
        npm_package: None,
        archive: None,
        extra_paths: omp_install_paths,
        cli_executable: "omp",
        cli_extra_paths: omp_install_paths,
        install_hint: "omp (searched PATH, the login shell's PATH, ~/.local/bin, the \
             mise shims, /opt/homebrew/bin, /usr/local/bin, and fnm/nvm/volta/pnpm/bun \
             install dirs; install with `curl -fsSL https://omp.sh/install | sh`; \
             set OMP_EXECUTABLE to override)",
        // Discovery reads the session's `model` config option (487 options on a
        // live 18.20.2 install), so no static fallback is needed.
        models: Vec::new,
        // Verified live (18.20.2): `initialize._meta.steering.supported` is
        // true, so a steer is injected mid-turn via `_session/steering`.
        steering_mode: SteeringMode::StepBoundary,
        // The session advertises a `thinking` thought_level option with
        // off/auto/minimal/low/medium/high/xhigh (no max).
        reasoning_levels: &[
            ReasoningLevel::Minimal,
            ReasoningLevel::Low,
            ReasoningLevel::Medium,
            ReasoningLevel::High,
            ReasoningLevel::XHigh,
        ],
        prompt_transform: identity_transform,
        effort_values: default_effort_values,
        ladder_extras: &[],
        prompt_complete_extension: false,
        prompt_stall: None,
        stall_hint: "The agent process is likely wedged.",
        effort_in_model_id: false,
        // Credentials come from `omp login` / ~/.omp; `session/new` works
        // without an advertised auth method being selected.
        auth_method: None,
        skill_dirs: Vec::new,
        hidden_commands: &[],
        drops_unstarted_cancelled_prompt: false,
    }
}

/// google's builds as the acp registry lists them (`antigravity-acp`); `None`
/// on platforms without one, where only an explicit override can launch.
fn antigravity_archive() -> Option<crate::archive_install::ArchivePin> {
    let (url, entry, sha512) = if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        (
            "https://dl.google.com/agy-extensions/releases/macos/agy-acp-server-1.2.1-darwin-arm64.zip",
            "agy_acp_server.par",
            "c0049b1f423ffdf0e6a79a6caa104a27b6368522b1eb2c67d9eeed1424af2a07898a66b475b0824a734a0bdd01264473a7d67d1550357a8607fb136507b0afae",
        )
    } else if cfg!(all(target_os = "macos", target_arch = "x86_64")) {
        (
            "https://dl.google.com/agy-extensions/releases/macos/agy-acp-server-1.2.1-darwin-x86_64.zip",
            "agy_acp_server.par",
            "790541c7e7bbbac1cb15bb4a77b02c53f30c997090487fbf42df16846e2e5d8d4f1cec92038d88956fbec33331ebacefe8faf974aad0690aadc2332215712ff2",
        )
    } else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        (
            "https://dl.google.com/agy-extensions/releases/linux/agy-acp-server-1.2.1-linux-x86_64.zip",
            "agy_acp_server.par",
            "dd9b778479dbfc753661d63ff66a3235e7249e8451af12adc11d26509172de1ff50452c3af57684009bb944314bd587b2be200bab17df743a2706ce4067d6731",
        )
    } else if cfg!(all(target_os = "linux", target_arch = "aarch64")) {
        (
            "https://dl.google.com/agy-extensions/releases/linux/agy-acp-server-1.2.1-linux-arm64.zip",
            "agy_acp_server.par",
            "d907f928609ff2232bfeeec9177fe925d3e02e1773295cfb30097e5c4e134758021bff916ba5ae2e2e2ff81d374564349f268f92a4577bc88370537011473e29",
        )
    } else if cfg!(all(target_os = "windows", target_arch = "x86_64")) {
        (
            "https://dl.google.com/agy-extensions/releases/windows/agy-acp-server-1.2.1-windows-x86_64.zip",
            "agy_acp_server.exe",
            "515c0af1d00164ca3a608f4ef04caa4ef8045ffa94a3ef2405c9b43c87c7a74c9f71a232c81917353dc3f2d49b69230f935d2ebfa28f7ee021b5aa088f3fa554",
        )
    } else if cfg!(all(target_os = "windows", target_arch = "aarch64")) {
        (
            "https://dl.google.com/agy-extensions/releases/windows/agy-acp-server-1.2.1-windows-arm64.zip",
            "agy_acp_server.exe",
            "ae3f4c2d2255c03d4d9548e10a760a107c41c99e4c6c710bd82758791e4fd497b75bdef0cd2cfd7fdff1a5bb2fee7afd81f5d043da92ab52dce5505dd2aa58b3",
        )
    } else {
        return None;
    };
    Some(crate::archive_install::ArchivePin {
        name: "antigravity-acp",
        version: "1.2.1",
        url,
        entry,
        sha512,
    })
}

fn antigravity_legacy_archive() -> Option<crate::archive_install::ArchivePin> {
    let (url, entry, sha512) = if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        (
            "https://dl.google.com/agy-extensions/releases/macos/agy-acp-server-agy_acp_server_1.1.1-darwin-arm64.zip",
            "agy_acp_server.par",
            "82576ba00164331daeba798db43f9e7c9097b76f0cd536cc07956f976e0132e3500f51b28288f07bdb5a3f90f9702dabc20ca0627edb25aa7e8e50f9fac29b8a",
        )
    } else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        (
            "https://dl.google.com/agy-extensions/releases/linux/agy-acp-server-agy_acp_server_1.1.1-linux-x86_64.zip",
            "agy_acp_server.par",
            "bccda188b2903d3ff7a56691064fc8698f76d7bc2bb0f24e99bb5f8cda02c77f77629edc5dba640d6e713edf8e6576dfa38e88fb532752a53e26710934b5e4f0",
        )
    } else if cfg!(all(target_os = "linux", target_arch = "aarch64")) {
        (
            "https://dl.google.com/agy-extensions/releases/linux/agy-acp-server-agy_acp_server_1.1.1-linux-arm64.zip",
            "agy_acp_server.par",
            "f895b4ade624e25f9765c90df66f3a864b19b2d1f2bde2fc485de6b6782ce30be458abed2da587d7cdd2272ea0812a8452639682c6318127e4fe0b4b8fc62dcf",
        )
    } else if cfg!(all(target_os = "windows", target_arch = "x86_64")) {
        (
            "https://dl.google.com/agy-extensions/releases/windows/agy-acp-server-agy_acp_server_1.1.1-windows-x86_64.zip",
            "agy_acp_server.exe",
            "5f1c7ad17a3f3a877552bcb9c75da7c53d05417916728a3436962d81a136bb136e9d9e35a880c9c8ca4db0fcbab9c76e959b26965c5ce6e16ebdea51e4ea28b5",
        )
    } else if cfg!(all(target_os = "windows", target_arch = "aarch64")) {
        (
            "https://dl.google.com/agy-extensions/releases/windows/agy-acp-server-agy_acp_server_1.1.1-windows-arm64.zip",
            "agy_acp_server.exe",
            "5ac47faa3d74a447f8c2b0aa6d174360c2fd08d0009368c2eff97ed8f24d0fedc6b798e5709e91d18ab756af9b06657dd9d90103cd37c67392afb94229fcc536",
        )
    } else {
        return None;
    };
    Some(crate::archive_install::ArchivePin {
        name: "antigravity-acp",
        version: "1.1.1",
        url,
        entry,
        sha512,
    })
}

const ANTIGRAVITY_ARCHIVE_NAME: &str = "antigravity-acp";

/// the acp registry's manifest for google's server, the source of releases
/// newer than the pin compiled into this build.
pub const ANTIGRAVITY_REGISTRY_URL: &str = "https://raw.githubusercontent.com/agentclientprotocol/registry/main/antigravity-acp/agent.json";

/// install marker for a release proven by google's code signature, which has
/// no digest in zuse's source to record instead.
const ANTIGRAVITY_SIGNED_MARKER: &str = "google-code-signature";

fn antigravity_entry() -> &'static str {
    if cfg!(windows) {
        "agy_acp_server.exe"
    } else {
        "agy_acp_server.par"
    }
}

fn antigravity_registry_platform() -> Option<&'static str> {
    Some(if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        "darwin-aarch64"
    } else if cfg!(all(target_os = "macos", target_arch = "x86_64")) {
        "darwin-x86_64"
    } else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        "linux-x86_64"
    } else if cfg!(all(target_os = "linux", target_arch = "aarch64")) {
        "linux-aarch64"
    } else if cfg!(all(target_os = "windows", target_arch = "x86_64")) {
        "windows-x86_64"
    } else if cfg!(all(target_os = "windows", target_arch = "aarch64")) {
        "windows-aarch64"
    } else {
        return None;
    })
}

/// Completed installs verified against a pinned or official registry digest,
/// or Google's code signature.
fn trusted_antigravity_installs() -> Vec<(semver::Version, PathBuf)> {
    let pins: Vec<_> = [antigravity_archive(), antigravity_legacy_archive()]
        .into_iter()
        .flatten()
        .collect();
    crate::archive_install::installed_versions(ANTIGRAVITY_ARCHIVE_NAME)
        .into_iter()
        .filter_map(|(version, marker)| {
            let parsed = semver::Version::parse(&version).ok()?;
            let trusted = pins
                .iter()
                .any(|pin| pin.version == version && pin.sha512 == marker)
                || (crate::code_signature::SUPPORTED && marker == ANTIGRAVITY_SIGNED_MARKER)
                || marker.strip_prefix("registry-sha256:").is_some_and(|hash| {
                    hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit())
                });
            if !trusted {
                return None;
            }
            crate::archive_install::installed_entry_with_marker(
                ANTIGRAVITY_ARCHIVE_NAME,
                &version,
                antigravity_entry(),
                &marker,
            )
            .map(|entry| (parsed, entry))
        })
        .collect()
}

fn newest_antigravity_install() -> Option<(semver::Version, PathBuf)> {
    trusted_antigravity_installs()
        .into_iter()
        .max_by(|(left, _), (right, _)| left.cmp(right))
}

/// whether `executable` is the server zuse installed and may replace.
pub fn is_managed_antigravity_server(executable: &Path) -> bool {
    newest_antigravity_install().is_some_and(|(_, entry)| entry == executable)
}

/// the registry's current release for this platform.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AntigravityRelease {
    pub version: String,
    /// `None` when the manifest has no usable google-hosted archive here.
    archive_url: Option<String>,
    sha256: Option<String>,
}

impl AntigravityRelease {
    /// whether zuse can prove this release's origin before installing it.
    pub fn installable(&self) -> bool {
        antigravity_archive().is_some_and(|pin| pin.version == self.version)
            || (self.archive_url.is_some()
                && (self.sha256.is_some() || crate::code_signature::SUPPORTED))
    }
}

pub fn antigravity_release(manifest: &Value) -> Option<AntigravityRelease> {
    if manifest.get("id")?.as_str()? != ANTIGRAVITY_ARCHIVE_NAME {
        return None;
    }
    let version = manifest.get("version")?.as_str()?;
    semver::Version::parse(version).ok()?;
    let binary = antigravity_registry_platform()
        .and_then(|platform| manifest.get("distribution")?.get("binary")?.get(platform))
        .filter(|binary| {
            binary
                .get("cmd")
                .and_then(Value::as_str)
                .is_some_and(|cmd| cmd.strip_prefix("./").unwrap_or(cmd) == antigravity_entry())
        });
    let archive_url = binary
        .and_then(|binary| binary.get("archive")?.as_str())
        .filter(|url| is_google_release_url(url))
        .map(str::to_owned);
    Some(AntigravityRelease {
        version: version.to_owned(),
        archive_url,
        sha256: binary
            .and_then(|b| b.get("sha256")?.as_str())
            .filter(|hash| hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()))
            .map(str::to_ascii_lowercase),
    })
}

fn is_google_release_url(url: &str) -> bool {
    reqwest::Url::parse(url).is_ok_and(|url| {
        url.scheme() == "https"
            && url.host_str() == Some("dl.google.com")
            && url.port().is_none()
            && url.username().is_empty()
            && url.password().is_none()
            && url.path().starts_with("/agy-extensions/releases/")
    })
}

/// install `release` beside earlier ones; launches switch to it once complete.
pub async fn install_antigravity_release(
    release: &AntigravityRelease,
) -> Result<PathBuf, HarnessError> {
    if let Some(pin) = antigravity_archive().filter(|pin| pin.version == release.version) {
        return crate::archive_install::ensure_installed(pin, "Antigravity").await;
    }
    if !release.installable() {
        return Err(HarnessError::Install(format!(
            "Antigravity {} has no verifiable archive in the official registry",
            release.version
        )));
    }
    let url = release.archive_url.as_deref().ok_or_else(|| {
        HarnessError::Install(format!(
            "the ACP registry lists no Google-hosted Antigravity {} archive for this platform",
            release.version
        ))
    })?;
    let marker = release
        .sha256
        .as_ref()
        .map(|hash| format!("registry-sha256:{hash}"));
    let verified = crate::archive_install::VerifiedRelease {
        sha256: release.sha256.as_deref(),
        name: ANTIGRAVITY_ARCHIVE_NAME,
        version: &release.version,
        url,
        entry: antigravity_entry(),
        marker: marker.as_deref().unwrap_or(ANTIGRAVITY_SIGNED_MARKER),
    };
    let expected = release.version.clone();
    crate::archive_install::install_verified(&verified, "Antigravity", |dir| async move {
        if crate::code_signature::SUPPORTED {
            crate::code_signature::verify_google_signed(&dir).await?;
        }
        // a signature proves google built the server, not that it is the
        // release the registry named; the install directory, and so launch
        // order, is keyed by that name.
        confirm_reported_version(&dir.join(antigravity_entry()), &expected).await
    })
    .await
}

const VERSION_PROBE_TIMEOUT: Duration = Duration::from_secs(60);

async fn confirm_reported_version(server: &Path, expected: &str) -> Result<(), HarnessError> {
    let mut command = Command::new(server);
    command
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let output = tokio::time::timeout(VERSION_PROBE_TIMEOUT, command.output())
        .await
        .map_err(|_| {
            HarnessError::Install(format!(
                "the downloaded Antigravity server did not report its version within {}s",
                VERSION_PROBE_TIMEOUT.as_secs()
            ))
        })??;
    let text = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    match antigravity_build_version(&text) {
        Some(reported) if reported == expected => Ok(()),
        Some(reported) => Err(HarnessError::Install(format!(
            "the ACP registry lists Antigravity {expected}, but its archive contains {reported}"
        ))),
        None => Err(HarnessError::Install(format!(
            "the downloaded Antigravity {expected} server reported no build label"
        ))),
    }
}

/// the release in `--version` output's `Build label:` line. google's build
/// metadata also names branch revisions, which are not releases.
pub fn antigravity_build_version(output: &str) -> Option<String> {
    output
        .lines()
        .find_map(|line| line.trim().strip_prefix("Build label: "))
        // 1.1.1 prefixed its label with the target name; 1.2.1 dropped it.
        .map(|label| label.trim_start_matches("agy_acp_server_"))
        .filter(|version| semver::Version::parse(version).is_ok())
        .map(str::to_owned)
}

/// remove trusted installs older than the one launches resolve to. a version
/// still running (in any process, including another zuse) is kept, and on
/// failure to inspect processes nothing is removed.
pub fn prune_superseded_antigravity_installs() {
    let Some((newest, _)) = newest_antigravity_install() else {
        return;
    };
    let Some(adapters) = crate::adapter_install::adapters_root() else {
        return;
    };
    let Some(running) = running_command_lines() else {
        return;
    };
    for (version, entry) in trusted_antigravity_installs() {
        let Some(dir) = entry.parent().filter(|_| version < newest) else {
            continue;
        };
        let prefixes = install_path_prefixes(dir);
        if running.iter().any(|line| {
            let line = comparable_path(line);
            prefixes.iter().any(|prefix| line.contains(prefix))
        }) {
            continue;
        }
        // windows also refuses to rename a directory holding a running
        // image, which covers processes the scan could not open.
        let trash = adapters.join(format!(
            ".trash-{ANTIGRAVITY_ARCHIVE_NAME}-{version}-{}",
            std::process::id()
        ));
        if std::fs::rename(dir, &trash).is_ok()
            && let Err(error) = std::fs::remove_dir_all(&trash)
        {
            tracing::warn!(%error, %version, "could not remove a superseded Antigravity server");
        }
    }
}

#[cfg(unix)]
fn running_command_lines() -> Option<Vec<String>> {
    let output = std::process::Command::new("/bin/ps")
        .args(["-axww", "-o", "command="])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()
        .filter(|output| output.status.success())?;
    Some(
        String::from_utf8_lossy(&output.stdout)
            .lines()
            .map(str::to_owned)
            .collect(),
    )
}

/// the image path of every process this user can inspect.
#[cfg(windows)]
fn running_command_lines() -> Option<Vec<String>> {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };
    use windows_sys::Win32::System::Threading::{
        OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
        QueryFullProcessImageNameW,
    };

    // SAFETY: the snapshot and every process handle are closed below.
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snapshot == INVALID_HANDLE_VALUE {
            return None;
        }
        let mut entry = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut images = Vec::new();
        let mut more = Process32FirstW(snapshot, &mut entry) != 0;
        while more {
            let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, entry.th32ProcessID);
            if !process.is_null() {
                let mut path = [0u16; 32_768];
                let mut length = path.len() as u32;
                if QueryFullProcessImageNameW(
                    process,
                    PROCESS_NAME_WIN32,
                    path.as_mut_ptr(),
                    &mut length,
                ) != 0
                {
                    images.push(String::from_utf16_lossy(&path[..length as usize]));
                }
                CloseHandle(process);
            }
            more = Process32NextW(snapshot, &mut entry) != 0;
        }
        CloseHandle(snapshot);
        Some(images)
    }
}

#[cfg(not(any(unix, windows)))]
fn running_command_lines() -> Option<Vec<String>> {
    None
}

/// how a process may name files under `dir`: as zuse spawned it, and in its
/// canonical form, which windows reports for images even when the adapters
/// directory was reached through an 8.3 short name such as `RUNNER~1`.
fn install_path_prefixes(dir: &Path) -> Vec<String> {
    let with_separator = |path: &Path| {
        let path = path.display().to_string();
        let path = path.strip_prefix(r"\\?\").unwrap_or(&path);
        comparable_path(&format!("{path}{}", std::path::MAIN_SEPARATOR))
    };
    let mut prefixes = vec![with_separator(dir)];
    if let Ok(canonical) = std::fs::canonicalize(dir) {
        prefixes.push(with_separator(&canonical));
    }
    prefixes.dedup();
    prefixes
}

/// windows paths compare case-insensitively.
fn comparable_path(path: &str) -> String {
    if cfg!(windows) {
        path.to_lowercase()
    } else {
        path.to_owned()
    }
}

/// Whether the official registry distributes an archive for this device.
pub fn can_install(harness: HarnessId) -> bool {
    harness == HarnessId::Antigravity && antigravity_archive().is_some()
}

/// Only an explicit Settings action may call this installer.
pub async fn install_harness(harness: HarnessId) -> Result<(), HarnessError> {
    if !can_install(harness) {
        return Err(HarnessError::NotInstalled(
            "Set ANTIGRAVITY_ACP_EXECUTABLE to an installed ACP server".into(),
        ));
    }
    let manifest: Value = reqwest::Client::builder()
        .timeout(Duration::from_secs(30))
        .build()
        .map_err(|error| HarnessError::Install(error.to_string()))?
        .get(ANTIGRAVITY_REGISTRY_URL)
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(|error| {
            HarnessError::Install(format!("Antigravity release check failed: {error}"))
        })?
        .json()
        .await
        .map_err(|error| HarnessError::Install(format!("Invalid Antigravity registry: {error}")))?;
    let release = antigravity_release(&manifest)
        .ok_or_else(|| HarnessError::Install("No valid Antigravity registry release".into()))?;
    install_antigravity_release(&release).await?;
    prune_superseded_antigravity_installs();
    Ok(())
}

/// User-global skill folders the server loads (`resolve_skills_paths`).
/// Shared discovery adds project `.gemini/skills` and `.agents/skills` using
/// the selected session's cwd.
pub(crate) fn antigravity_skill_dirs() -> Vec<PathBuf> {
    antigravity_paths::home()
        .map(|home| {
            vec![
                home.join("config").join("skills"),
                home.join("antigravity-cli").join("skills"),
            ]
        })
        .unwrap_or_default()
}

/// the pinned server keeps accepting `vertex-ai` for the method its
/// `initialize` advertises as `agent-platform`, so a settings file saved under
/// the old name still has to resolve.
const ANTIGRAVITY_AUTH_ALIASES: &[(&str, &str)] = &[("vertex-ai", "agent-platform")];

struct ConfiguredAuthMethod {
    /// what the settings file holds, so an error names what the user wrote.
    configured: String,
    /// the id `initialize` advertises for it.
    canonical: String,
}

impl ConfiguredAuthMethod {
    fn new(configured: String) -> Self {
        let canonical = ANTIGRAVITY_AUTH_ALIASES
            .iter()
            .find(|(alias, _)| *alias == configured)
            .map_or(configured.as_str(), |(_, canonical)| canonical)
            .to_owned();
        Self {
            configured,
            canonical,
        }
    }
}

#[derive(serde::Deserialize)]
struct AntigravitySettings {
    #[serde(default)]
    auth: Option<AntigravityAuthSettings>,
}

#[derive(serde::Deserialize)]
struct AntigravityAuthSettings {
    #[serde(default, rename = "type")]
    method: Option<String>,
}

fn configured_auth_method_in(path: &Path) -> Result<Option<ConfiguredAuthMethod>, HarnessError> {
    let settings = match std::fs::read_to_string(path) {
        Ok(settings) => settings,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(HarnessError::Protocol(format!(
                "could not read Antigravity auth settings at {}: {error}",
                path.display()
            )));
        }
    };
    let settings: AntigravitySettings = deser_hjson::from_str(&settings).map_err(|error| {
        HarnessError::Protocol(format!(
            "could not parse Antigravity auth settings at {}: {error}",
            path.display()
        ))
    })?;
    Ok(settings
        .auth
        .and_then(|auth| auth.method)
        .filter(|method| !method.is_empty())
        .map(ConfiguredAuthMethod::new))
}

/// Antigravity's `GEMINI_HOME`, resolved exactly as a launch resolves it —
/// the directory whose `antigravity-acp/` holds its settings and tokens.
pub fn antigravity_home() -> Result<PathBuf, HarnessError> {
    antigravity_paths::home()
}

/// The auth method Antigravity's server saved in `settings.json` (it records
/// every successful `authenticate`), canonicalized the way sign-in reads it.
/// `None` when nothing is saved or the file can't be read.
pub fn antigravity_saved_auth_method(home: &Path) -> Option<String> {
    configured_auth_method_in(&home.join("antigravity-acp").join("settings.json"))
        .ok()
        .flatten()
        .map(|method| method.canonical)
}

fn sign_in_auth_method(
    initialized: &Value,
    default_method: &str,
    configured_method: Option<&ConfiguredAuthMethod>,
) -> Result<String, HarnessError> {
    let available: Vec<&str> = initialized
        .get("authMethods")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .filter_map(|method| method.get("id").and_then(Value::as_str))
        .collect();
    let selected = configured_method.map_or(default_method, |method| method.canonical.as_str());
    if available.contains(&selected) {
        return Ok(selected.to_owned());
    }
    let (source, named) = match configured_method {
        Some(method) => ("configured", method.configured.as_str()),
        None => ("default", default_method),
    };
    Err(HarnessError::Protocol(format!(
        "Antigravity's {source} auth method {named} is not advertised by the server; available methods: {}",
        available.join(", ")
    )))
}

/// one command per `<dir>/<skill>/SKILL.md`, in folder order and
/// alphabetically within each folder; the first folder wins a repeated name.
fn skill_commands(dirs: &[PathBuf]) -> Vec<SlashCommand> {
    let mut commands: Vec<SlashCommand> = Vec::new();
    for dir in dirs {
        let Ok(entries) = std::fs::read_dir(dir) else {
            continue;
        };
        let mut skill_files: Vec<PathBuf> = entries
            .filter_map(Result::ok)
            .map(|entry| entry.path().join("SKILL.md"))
            .filter(|path| path.is_file())
            .collect();
        skill_files.sort();
        for file in skill_files {
            let Some((name, description)) = std::fs::read_to_string(&file)
                .ok()
                .and_then(|text| skill_frontmatter(&text))
            else {
                continue;
            };
            if commands.iter().any(|command| command.name == name) {
                continue;
            }
            commands.push(SlashCommand {
                name,
                description: first_sentence(&description),
                input_hint: None,
            });
        }
    }
    commands
}

/// `name` and `description` from a `SKILL.md` YAML frontmatter block,
/// including folded (`>`) or literal (`|`) multi-line descriptions.
fn skill_frontmatter(text: &str) -> Option<(String, String)> {
    let body = text.trim_start().strip_prefix("---")?;
    let end = body.find("\n---")?;
    let lines: Vec<&str> = body[..end].lines().collect();
    let field = |key: &str| -> Option<String> {
        let index = lines.iter().position(|line| {
            line.strip_prefix(key)
                .is_some_and(|rest| rest.starts_with(':'))
        })?;
        let value = lines[index][key.len() + 1..].trim();
        let value = if matches!(value, "" | ">" | "|" | ">-" | "|-") {
            lines[index + 1..]
                .iter()
                .take_while(|line| line.starts_with(' ') || line.starts_with('\t'))
                .map(|line| line.trim())
                .collect::<Vec<_>>()
                .join(" ")
        } else {
            value.trim_matches(|c| c == '"' || c == '\'').to_owned()
        };
        Some(value)
    };
    let name = field("name").filter(|name| !name.is_empty())?;
    Some((name, field("description").unwrap_or_default()))
}

/// skill descriptions are model-facing paragraphs; a picker row only has room
/// for the opening sentence.
fn first_sentence(text: &str) -> String {
    let text = text.trim();
    match text.find(". ") {
        Some(end) => text[..=end].to_owned(),
        None => text.to_owned(),
    }
}

/// the registry launches linux builds with an empty `--uid`, which keeps a
/// root-started server running as the invoking user.
const ANTIGRAVITY_LINUX_ARGS: &[&str] = &["--uid="];

fn antigravity_spec() -> AcpAgentSpec {
    AcpAgentSpec {
        id: HarnessId::Antigravity,
        display_name: "Antigravity",
        executable: "agy_acp_server",
        env_override: "ANTIGRAVITY_ACP_EXECUTABLE",
        args: if cfg!(target_os = "linux") {
            ANTIGRAVITY_LINUX_ARGS
        } else {
            &[]
        },
        npm_package: None,
        archive: antigravity_archive(),
        extra_paths: Vec::new,
        cli_executable: "agy_acp_server",
        cli_extra_paths: Vec::new,
        install_hint: "Install Antigravity to enable, or set ANTIGRAVITY_ACP_EXECUTABLE to its ACP server",
        models: || {
            use ReasoningLevel::{High, Low, Medium};
            vec![
                Model {
                    id: "gemini-3.7-flash".into(),
                    label: "Gemini 3.7 Flash".into(),
                    description: None,
                    reasoning_levels: vec![Low, Medium, High],
                    options: Vec::new(),
                },
                Model {
                    id: "gemini-3.1-pro".into(),
                    label: "Gemini 3.1 Pro".into(),
                    description: None,
                    reasoning_levels: vec![Low, High],
                    options: Vec::new(),
                },
            ]
        },
        // No preemption: agy_acp_server 1.1.1 never answers a prompt (or any
        // later one) when a cancel lands as it starts replying after a tool
        // (verified on the wire). Steers wait for the turn end instead.
        steering_mode: SteeringMode::TurnBoundary,
        reasoning_levels: &[],
        prompt_transform: identity_transform,
        effort_values: default_effort_values,
        ladder_extras: &[],
        prompt_complete_extension: false,
        prompt_stall: None,
        stall_hint: "The agent process is likely wedged.",
        effort_in_model_id: true,
        // the personal oauth method is only the first-run default; sign-in
        // preserves any method already selected in antigravity's settings.
        auth_method: Some("oauth-personal"),
        skill_dirs: antigravity_skill_dirs,
        hidden_commands: &[],
        drops_unstarted_cancelled_prompt: false,
    }
}

/// how long a sign-in may wait on the browser: the antigravity server gives
/// its loopback redirect 300s, plus room for the token exchange.
const SIGN_IN_TIMEOUT: Duration = Duration::from_secs(330);
/// sign-out is local credential removal; this bound covers the server's cold
/// start.
const SIGN_OUT_TIMEOUT: Duration = Duration::from_secs(30);

/// How [`AcpHarness::sign_in_with`] runs the agent's own sign-in.
#[derive(Debug, Clone, Default)]
pub struct SignInOptions {
    /// `$BROWSER` for the agent: a no-op keeps it from opening a second tab
    /// when the caller opens the reported url itself; a recording script
    /// captures a url the agent never prints.
    pub browser: Option<PathBuf>,
    /// The `authenticate` method, overriding the spec's default — Devin has
    /// no default (`devin-browser` is its browser sign-in).
    pub method: Option<String>,
    /// Extra environment. A throwaway data home (`XDG_DATA_HOME`, …) lands a
    /// NEW login there, leaving the live one untouched.
    pub env: Vec<(String, std::ffi::OsString)>,
    /// Which printed urls are the sign-in page. `None` = the first url the
    /// agent prints (Antigravity prints nothing else); a filter keeps a url
    /// in some unrelated handshake field from being announced instead.
    pub url_filter: Option<fn(&str) -> bool>,
}

/// milestones of [`AcpHarness::sign_in`] a caller can surface.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SignInProgress {
    /// the server is being downloaded before sign-in can start.
    /// the agent is waiting on the user at this sign-in url.
    OpenBrowser(String),
}

fn sign_in_url(line: &str) -> Option<String> {
    let start = [line.find("https://"), line.find("http://")]
        .into_iter()
        .flatten()
        .min()?;
    let url = line[start..]
        .split_whitespace()
        .next()?
        .trim_end_matches(['.', ',', ';', ')', ']', '}']);
    reqwest::Url::parse(url).ok().map(|url| url.to_string())
}

/// Background-install managed npm adapters for agents whose CLI is present
/// on this device, so a first chat never pays (or trips over) an npm run.
/// Skips agents whose adapter is already resolvable; failures are logged and
/// retried on the next daemon start or blocking launch. A no-op outside a
/// tokio runtime. Archive-distributed servers require explicit installation.
pub fn prewarm_managed_adapters() {
    let Ok(handle) = tokio::runtime::Handle::try_current() else {
        return;
    };
    for spec in [grok_spec()] {
        let Some(pkg) = spec.npm_package else {
            continue;
        };
        let pin = crate::adapter_install::NpmPin::parse(pkg);
        if find_on_paths(spec.executable, (spec.extra_paths)()).is_some()
            || crate::adapter_install::installed_entry(&pin, spec.executable).is_some()
            || find_on_paths(spec.cli_executable, (spec.cli_extra_paths)()).is_none()
            || crate::adapter_install::find_npm().is_none()
        {
            continue;
        }
        let (bin_name, display_name) = (spec.executable, spec.display_name);
        handle.spawn(async move {
            match crate::adapter_install::ensure_installed(pin, bin_name, display_name).await {
                Ok(entry) => tracing::info!(
                    target: "zuse_providers::adapter_install",
                    adapter = %entry.display(),
                    "prewarmed {display_name} ACP adapter"
                ),
                Err(e) => tracing::warn!(
                    target: "zuse_providers::adapter_install",
                    "prewarm of the {display_name} ACP adapter failed: {e}"
                ),
            }
        });
    }
}

/// A resolved launch: a concrete program, or a managed npm adapter that may
/// still need installing (see [`AcpHarness::resolve_program`]).
enum Launch {
    Program(PathBuf, Vec<String>),
    Managed {
        pin: crate::adapter_install::NpmPin,
        bin_name: &'static str,
        args: Vec<String>,
    },
    Archive {
        entry: PathBuf,
        args: Vec<String>,
    },
}

/// The ACP harness. Construct with [`AcpHarness::grok`]; tests point it at a
/// fake agent with [`AcpHarness::with_executable`].
pub struct AcpHarness {
    spec: AcpAgentSpec,
    credentials: Option<std::sync::Arc<dyn crate::credentials::CredentialResolver>>,
    custom: Option<zuse_protocol::custom_acp::CustomAcpAgent>,
    executable: Option<PathBuf>,
    executable_source: Option<crate::executable::ExecutableSource>,
    /// Override of the agent's on-disk sessions root (grok's
    /// `~/.grok/sessions`), where subagent transcripts are tailed from.
    sessions_root: Option<PathBuf>,
    /// Grace between `session/cancel` and SIGTERM.
    interrupt_grace: Duration,
    /// Grace between SIGTERM and SIGKILL.
    kill_grace: Duration,
    /// Bound on the initialize → session handshake; a hang past it errors the
    /// run instead of spinning "Working" forever.
    handshake_timeout: Duration,
    /// Bound on the initialize → session/new probe used to populate the model
    /// picker. OpenCode shares this with its real startup budget because both
    /// paths wait for the same plugin-heavy boot.
    model_discovery_timeout: Duration,
    /// Discovery result cache: the advertised commands survive across calls.
    commands: tokio::sync::OnceCell<Vec<SlashCommand>>,
    /// Retain successful catalogs per credential/binary context through outages.
    models_cache: crate::catalog::Catalog,
    workspace_commands: crate::skills::CommandDiscovery,
    devin_models: std::sync::Arc<devin_models::Catalog>,
}

impl AcpHarness {
    fn with_spec(spec: AcpAgentSpec) -> Self {
        Self {
            spec,
            credentials: None,
            custom: None,
            executable: None,
            executable_source: None,
            sessions_root: None,
            interrupt_grace: Duration::from_secs(2),
            kill_grace: Duration::from_secs(3),
            // Generous: the handshake is local work for every agent
            // (session/load replays from disk), so a hang past this is a
            // wedged agent, not a slow one.
            handshake_timeout: DEFAULT_HANDSHAKE_TIMEOUT,
            model_discovery_timeout: DEFAULT_MODEL_DISCOVERY_TIMEOUT,
            commands: tokio::sync::OnceCell::new(),
            models_cache: crate::catalog::Catalog::default(),
            workspace_commands: crate::skills::CommandDiscovery::default(),
            devin_models: Default::default(),
        }
    }

    /// Supply host-owned execution credentials outside serialized requests/history.
    pub fn with_credentials(
        mut self,
        credentials: std::sync::Arc<dyn crate::credentials::CredentialResolver>,
    ) -> Self {
        self.credentials = Some(credentials);
        self
    }

    /// Run an explicitly configured native ACP server through the shared engine.
    pub fn custom(config: zuse_protocol::custom_acp::CustomAcpAgent) -> Result<Self, HarnessError> {
        config.validate().map_err(HarnessError::Protocol)?;
        let mut spec = gemini_spec();
        spec.id = config.id;
        spec.display_name = "ACP agent";
        spec.executable = "custom-acp";
        spec.cli_executable = "custom-acp";
        spec.env_override = "ZUSE_CUSTOM_ACP_EXECUTABLE";
        spec.args = &[];
        spec.install_hint = "Configure an installed ACP executable in Settings → Providers.";
        let mut harness = Self::with_spec(spec);
        harness.custom = Some(config);
        Ok(harness)
    }

    fn custom_program(&self) -> Result<Option<PathBuf>, HarnessError> {
        let Some(config) = &self.custom else {
            return Ok(None);
        };
        let path = Path::new(&config.command);
        let path = if path.components().count() == 1 && !path.is_absolute() {
            find_on_paths(&config.command, Vec::new()).ok_or_else(|| {
                HarnessError::NotInstalled("The configured ACP executable was not found.".into())
            })?
        } else {
            path.to_path_buf()
        };
        crate::executable::validate_native_override(&path).map(Some)
    }

    /// Gemini CLI's native ACP transport, using the existing local login.
    pub fn gemini() -> Self {
        Self::with_spec(gemini_spec())
    }

    /// Kiro CLI's native ACP transport, using the existing local login.
    pub fn kiro() -> Self {
        Self::with_spec(kiro_spec())
    }

    /// Devin (`devin acp`) — Cognition's native ACP server.
    pub fn devin() -> Self {
        Self::with_spec(devin_spec())
    }

    /// Grok Build (`grok agent stdio`) — xAI's native ACP agent.
    pub fn grok() -> Self {
        Self::with_spec(grok_spec())
    }

    /// Hermes Agent (`hermes acp`) — Nous Research's native ACP server.
    pub fn hermes() -> Self {
        Self::with_spec(hermes_spec())
    }

    /// Oh My Pi (`omp acp`) — omp.sh's native ACP server.
    pub fn omp() -> Self {
        Self::with_spec(omp_spec()).with_model_discovery_timeout(OMP_DISCOVERY_TIMEOUT)
    }

    /// google antigravity over its acp server (`agy_acp_server`).
    pub fn antigravity() -> Self {
        Self::with_spec(antigravity_spec())
            .with_model_discovery_timeout(ANTIGRAVITY_DISCOVERY_TIMEOUT)
    }

    /// sign the agent out with acp `logout`, clearing the credentials its
    /// sign-in stored.
    pub async fn sign_out(&self) -> Result<(), HarnessError> {
        let home = std::env::var("HOME").ok();
        let (_scratch, mut child, _stderr, sign_in_prompted, _external_auth, _live_credentials) =
            self.spawn_agent(home.as_deref(), false, &[], None).await?;
        let (client, mut incoming) = match (child.stdin.take(), child.stdout.take()) {
            (Some(stdin), Some(stdout)) => {
                client_with_sign_in_prompt(stdin, stdout, self.spec.id, &sign_in_prompted)
            }
            _ => {
                child.shutdown(self.kill_grace).await;
                return Err(HarnessError::Protocol("agent child has no stdio".into()));
            }
        };
        let flow = async {
            client
                .request("initialize", initialize_params(self.spec.id))
                .await?;
            request_draining(&client, &mut incoming, "logout", json!({})).await
        };
        let result = tokio::time::timeout(SIGN_OUT_TIMEOUT, flow).await;
        child.shutdown(self.kill_grace).await;
        match result {
            Ok(outcome) => outcome.map(|_| ()),
            Err(_) => Err(HarnessError::Protocol(format!(
                "{} sign-out did not finish within {}s",
                self.spec.display_name,
                SIGN_OUT_TIMEOUT.as_secs()
            ))),
        }
    }

    /// run the agent's own sign-in outside any chat: install the server if
    /// needed, then `authenticate` with the spec's method. The server opens
    /// the sign-in page through `browser` (`$BROWSER`), so a caller that opens
    /// the reported url itself can pass a no-op to avoid a second tab.
    pub async fn sign_in(
        &self,
        browser: Option<PathBuf>,
        on_progress: impl Fn(SignInProgress) + Send + Sync + 'static,
    ) -> Result<(), HarnessError> {
        self.sign_in_with(
            SignInOptions {
                browser,
                ..Default::default()
            },
            on_progress,
        )
        .await
    }

    /// [`Self::sign_in`] with an explicit method, extra environment and url
    /// filter (see [`SignInOptions`]).
    pub async fn sign_in_with(
        &self,
        options: SignInOptions,
        on_progress: impl Fn(SignInProgress) + Send + Sync + 'static,
    ) -> Result<(), HarnessError> {
        let SignInOptions {
            browser,
            method,
            env,
            url_filter,
        } = options;
        let display_name = self.spec.display_name;
        let Some(default_method) = method.as_deref().or(self.spec.auth_method) else {
            return Err(HarnessError::Protocol(format!(
                "{display_name} has no sign-in flow"
            )));
        };
        let accept_url = move |url: &str| url_filter.is_none_or(|accept| accept(url));
        let (exe, args) = self.resolve_program(false).await?;
        let gemini_home = (self.spec.id == HarnessId::Antigravity)
            .then(antigravity_paths::home)
            .transpose()?;
        let configured_method = gemini_home
            .as_ref()
            .map(|home| {
                configured_auth_method_in(&home.join("antigravity-acp").join("settings.json"))
            })
            .transpose()?
            .flatten();
        let mut cmd = Command::new(&exe);
        cmd.args(args);
        crate::compose_child_path(&mut cmd, &exe);
        self.configure_adapter_environment(&mut cmd, &exe);
        if let Some(home) = std::env::var_os("HOME") {
            cmd.current_dir(home);
        }
        if let Some(home) = gemini_home {
            cmd.env("GEMINI_HOME", home);
        }
        if let Some(browser) = browser {
            cmd.env("BROWSER", browser);
        }
        for (key, value) in env {
            cmd.env(key, value);
        }
        let scratch = self.adapter_scratch()?;
        if let Some(dir) = &scratch {
            dir.apply(&mut cmd);
        }
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let mut child = cmd.spawn().map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                HarnessError::NotInstalled(crate::executable::binary_hint(&exe))
            } else {
                HarnessError::Io(e)
            }
        })?;
        let on_progress = std::sync::Arc::new(on_progress);
        let announced = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        if let Some(stderr) = child.stderr.take() {
            let on_progress = on_progress.clone();
            let announced = announced.clone();
            tokio::spawn(async move {
                let mut lines = tokio::io::BufReader::new(stderr).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    // Sign-in output carries authorize urls and device codes.
                    tracing::debug!(
                        target: "zuse_providers::acp",
                        "sign-in stderr: {}",
                        crate::redact::redact_output(&line)
                    );
                    if let Some(url) = sign_in_url(&line).filter(|url| accept_url(url))
                        && !announced.swap(true, std::sync::atomic::Ordering::AcqRel)
                    {
                        on_progress(SignInProgress::OpenBrowser(url));
                    }
                }
            });
        }
        let (client, mut incoming) = match (child.stdin.take(), child.stdout.take()) {
            (Some(stdin), Some(stdout)) => RpcClient::with_stdout_observer(
                stdin,
                stdout,
                Some(Box::new(move |line| {
                    if let Some(url) = sign_in_url(line).filter(|url| accept_url(url))
                        && !announced.swap(true, std::sync::atomic::Ordering::AcqRel)
                    {
                        on_progress(SignInProgress::OpenBrowser(url));
                    }
                })),
            ),
            _ => {
                shutdown_child(&mut child, self.kill_grace).await;
                return Err(HarnessError::Protocol("agent child has no stdio".into()));
            }
        };
        let flow = async {
            let initialized = client
                .request("initialize", initialize_params(self.spec.id))
                .await?;
            let method =
                sign_in_auth_method(&initialized, default_method, configured_method.as_ref())?;
            request_draining(
                &client,
                &mut incoming,
                "authenticate",
                json!({ "methodId": method }),
            )
            .await
        };
        let result = tokio::time::timeout(SIGN_IN_TIMEOUT, flow).await;
        shutdown_child(&mut child, self.kill_grace).await;
        match result {
            Ok(outcome) => outcome.map(|_| ()),
            Err(_) => Err(HarnessError::Protocol(format!(
                "{display_name} sign-in did not finish within {} minutes",
                SIGN_IN_TIMEOUT.as_secs() / 60
            ))),
        }
    }

    /// Use a fixed agent binary instead of PATH/known-location resolution.
    pub fn with_executable(mut self, path: impl Into<PathBuf>) -> Self {
        self.executable = Some(path.into());
        self
    }

    /// Bind each new agent process to the path `source` returns at spawn
    /// (managed installs).
    pub fn with_executable_source(mut self, source: crate::executable::ExecutableSource) -> Self {
        self.executable_source = Some(source);
        self
    }

    /// The fixed binary, else the managed source's current answer.
    fn explicit_executable(&self) -> Option<PathBuf> {
        self.executable.clone().or_else(|| {
            self.executable_source
                .as_ref()
                .and_then(|source| source())
                .filter(|p| p.is_file())
        })
    }

    /// Test seam: tail subagent transcripts from this sessions root instead
    /// of the agent's real one (`~/.grok/sessions`).
    #[doc(hidden)]
    pub fn with_sessions_root(mut self, root: impl Into<PathBuf>) -> Self {
        self.sessions_root = Some(root.into());
        self
    }

    /// Tune the interrupt→SIGTERM→SIGKILL escalation timing.
    pub fn with_graces(mut self, interrupt_grace: Duration, kill_grace: Duration) -> Self {
        self.interrupt_grace = interrupt_grace;
        self.kill_grace = kill_grace;
        self
    }

    /// Tune the handshake bound (tests shrink it; default 120s).
    pub fn with_handshake_timeout(mut self, timeout: Duration) -> Self {
        self.handshake_timeout = timeout;
        self
    }

    /// Tune the model-probe bound (tests shrink it; OpenCode defaults to the
    /// same five-minute, environment-overridable budget as its real startup).
    #[doc(hidden)]
    pub fn with_model_discovery_timeout(mut self, timeout: Duration) -> Self {
        self.model_discovery_timeout = timeout;
        self
    }

    /// Test seam: the program `run` would spawn (the adapter binary, or —
    /// for a managed npm adapter — its installed entry, else npm as the
    /// installer that would run first).
    #[doc(hidden)]
    pub fn launch_program(&self) -> Result<PathBuf, HarnessError> {
        match self.resolve_launch()? {
            Launch::Program(program, _) => Ok(program),
            Launch::Managed { pin, bin_name, .. } => {
                match crate::adapter_install::installed_entry(&pin, bin_name) {
                    Some(entry) => Ok(entry),
                    None => crate::adapter_install::find_npm()
                        .ok_or_else(|| HarnessError::NotInstalled(self.spec.install_hint.into())),
                }
            }
            Launch::Archive { entry, .. } => Ok(entry),
        }
    }

    /// Resolve what to spawn: an explicit/installed adapter binary, or the
    /// managed install of the spec's pinned npm package. `NotInstalled` only
    /// when neither the binary nor the machinery to install it (npm) exists.
    fn find_server(&self) -> Option<PathBuf> {
        find_on_paths(self.spec.executable, (self.spec.extra_paths)()).or_else(|| {
            if self.spec.id == HarnessId::Antigravity {
                ["agy_acp_server.par", "agy_acp_server.exe"]
                    .into_iter()
                    .find_map(|name| find_on_paths(name, (self.spec.cli_extra_paths)()))
            } else {
                None
            }
        })
    }

    fn installed_archive_entry(&self) -> Option<PathBuf> {
        if self.spec.id == HarnessId::Antigravity {
            return newest_antigravity_install().map(|(_, entry)| entry);
        }
        crate::archive_install::installed_entry(self.spec.archive.as_ref()?)
    }

    fn resolve_launch(&self) -> Result<Launch, HarnessError> {
        if let Some(config) = &self.custom {
            return Ok(Launch::Program(
                self.custom_program()?.unwrap(),
                config.args.clone(),
            ));
        }
        let spec_args: Vec<String> = self.spec.args.iter().map(|a| a.to_string()).collect();
        if let Some(p) = self.explicit_executable() {
            return crate::executable::validate_native_override(&p)
                .map(|program| Launch::Program(program, spec_args));
        }
        if let Some(p) = std::env::var_os(self.spec.env_override)
            && !p.is_empty()
        {
            return crate::executable::validate_native_override(&PathBuf::from(p))
                .map(|program| Launch::Program(program, spec_args));
        }
        if let Some(found) = self.find_server() {
            return Ok(Launch::Program(found, spec_args));
        }
        if let Some(pkg) = self.spec.npm_package {
            let pin = crate::adapter_install::NpmPin::parse(pkg);
            if crate::adapter_install::installed_entry(&pin, self.spec.executable).is_some()
                || crate::adapter_install::find_npm().is_some()
            {
                return Ok(Launch::Managed {
                    pin,
                    bin_name: self.spec.executable,
                    args: spec_args,
                });
            }
        }
        if self.spec.archive.is_some() {
            let entry = self
                .installed_archive_entry()
                .ok_or_else(|| HarnessError::NotInstalled(self.spec.install_hint.into()))?;
            return Ok(Launch::Archive {
                entry,
                args: spec_args,
            });
        }
        Err(HarnessError::NotInstalled(self.spec.install_hint.into()))
    }

    /// Resolve to a concrete (program, args), running the managed install if
    /// it hasn't completed yet. `block_on_install: false` (discovery paths)
    /// never waits on npm: it kicks the install in the background and errors
    /// out, so a picker open falls back to the static catalog instead of
    /// stalling for however long a 500MB dependency tree takes to land.
    /// Resolve the server, optionally waiting for its managed installation.
    #[doc(hidden)]
    pub async fn resolve_program(
        &self,
        block_on_install: bool,
    ) -> Result<(PathBuf, Vec<String>), HarnessError> {
        match self.resolve_launch()? {
            Launch::Program(program, args) => Ok((program, args)),
            Launch::Managed {
                pin,
                bin_name,
                args,
            } => {
                let entry = match crate::adapter_install::installed_entry(&pin, bin_name) {
                    Some(entry) => entry,
                    None if block_on_install => {
                        crate::adapter_install::ensure_installed(
                            pin,
                            bin_name,
                            self.spec.display_name,
                        )
                        .await?
                    }
                    None => {
                        let display_name = self.spec.display_name;
                        tokio::spawn(async move {
                            if let Err(e) = crate::adapter_install::ensure_installed(
                                pin,
                                bin_name,
                                display_name,
                            )
                            .await
                            {
                                tracing::warn!(
                                    target: "zuse_providers::adapter_install",
                                    "background adapter install failed: {e}"
                                );
                            }
                        });
                        return Err(HarnessError::Protocol(format!(
                            "{} adapter is installing in the background",
                            self.spec.display_name
                        )));
                    }
                };
                let (program, mut node_args) = crate::adapter_install::launch_for_entry(&entry)?;
                node_args.extend(args);
                Ok((program, node_args))
            }
            Launch::Archive { entry, args } => Ok((entry, args)),
        }
    }

    /// The agent's own CLI running `args` (`grok login`, `hermes auth add`),
    /// resolved exactly as a launch resolves it — the env override, PATH, the
    /// login shell, install dirs, the managed npm install — minus the ACP
    /// server arguments. Only meaningful for agents whose server IS their CLI
    /// (Grok, Devin, Hermes); Pi's server is a separate adapter.
    pub async fn cli_command(&self, args: &[&str]) -> Result<Command, HarnessError> {
        let (exe, mut launch_args) = self.resolve_program(false).await?;
        let prefix = launch_args.len().saturating_sub(self.spec.args.len());
        launch_args.truncate(prefix);
        let mut cmd = Command::new(&exe);
        cmd.args(launch_args).args(args);
        crate::compose_child_path(&mut cmd, &exe);
        Ok(cmd)
    }

    fn configure_adapter_environment(&self, cmd: &mut Command, executable: &Path) {
        if let Some(config) = &self.custom {
            cmd.envs(&config.env);
        }
        if self.spec.id == HarnessId::Antigravity
            && let Some(parent) = executable.parent()
        {
            let sibling = parent.join("localharness_external");
            if sibling.is_file() {
                cmd.env("ANTIGRAVITY_HARNESS_PATH", sibling);
                cmd.env("PYTHONUNBUFFERED", "1");
            }
        }
    }

    fn adapter_scratch(&self) -> Result<Option<ScratchDir>, HarnessError> {
        Ok(matches!(self.resolve_launch()?, Launch::Archive { .. })
            .then(|| ScratchDir::new(self.spec.executable))
            .transpose()?)
    }

    async fn spawn_agent(
        &self,
        cwd: Option<&str>,
        block_on_install: bool,
        extra_args: &[String],
        _mcp: Option<&zuse_protocol::McpServer>,
    ) -> Result<
        (
            Option<ScratchDir>,
            Child,
            crate::StderrTail,
            CancellationToken,
            bool,
            Option<crate::credentials::LiveCredentials>,
        ),
        HarnessError,
    > {
        let (exe, args) = self.resolve_program(block_on_install).await?;
        let mut cmd = Command::new(&exe);
        cmd.args(args);
        cmd.args(extra_args);
        child::configure(&mut cmd);
        crate::compose_child_path(&mut cmd, &exe);
        self.configure_adapter_environment(&mut cmd, &exe);
        if let Some(cwd) = cwd.filter(|c| !c.is_empty()) {
            cmd.current_dir(cwd);
        }
        if self.spec.id == HarnessId::Antigravity {
            cmd.env("GEMINI_HOME", antigravity_paths::home()?);
            match noop_browser() {
                Ok(browser) => {
                    cmd.env("BROWSER", browser);
                }
                // an unsuppressed browser only matters if the server asks
                // for sign-in, which the prompt watchers then stop.
                Err(error) => {
                    tracing::warn!(%error, "Antigravity browser suppression is unavailable")
                }
            }
        }
        let scratch = self.adapter_scratch()?;
        if let Some(dir) = &scratch {
            dir.apply(&mut cmd);
        }
        let mut live_credentials = None;
        let external_auth = if let Some(credentials) = &self.credentials {
            let environment = credentials.environment().await?;
            let external = environment.external_grok_auth();
            environment.apply(&mut cmd);
            live_credentials = Some(crate::credentials::LiveCredentials::new(
                credentials.clone(),
                &environment,
            ));
            external
        } else {
            false
        };
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let child = cmd.spawn().map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                HarnessError::NotInstalled(crate::executable::binary_hint(&exe))
            } else {
                HarnessError::Io(e)
            }
        })?;
        let mut child = Child::new(child);
        let stderr_tail = crate::StderrTail::default();
        let sign_in_prompted = CancellationToken::new();
        if let Some(stderr) = child.stderr.take() {
            let tail = stderr_tail.clone();
            let prompted = sign_in_prompted.clone();
            let harness = self.spec.id;
            tokio::spawn(async move {
                let mut lines = tokio::io::BufReader::new(stderr).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    tracing::debug!(target: "zuse_providers::acp", "stderr: {line}");
                    tail.push(&line);
                    if is_sign_in_prompt(harness, &line) {
                        prompted.cancel();
                    }
                }
                tail.close();
            });
        }
        Ok((
            scratch,
            child,
            stderr_tail,
            sign_in_prompted,
            external_auth,
            live_credentials,
        ))
    }

    /// Short-lived discovery run for [`Harness::commands`]: initialize, scan
    /// the response, then try one unauthenticated `session/new` and wait
    /// briefly for `available_commands_update`. Best-effort — an agent that
    /// refuses sessions before login still surfaces whatever the handshake
    /// advertised.
    async fn discover_commands(
        &self,
        cwd: Option<&std::path::Path>,
    ) -> Result<Vec<SlashCommand>, HarnessError> {
        let (_scratch, mut child, _stderr, sign_in_prompted, external_auth, _live_credentials) =
            self.spawn_agent(cwd.and_then(|p| p.to_str()), false, &[], None)
                .await?;
        let (client, mut incoming) = match (child.stdin.take(), child.stdout.take()) {
            (Some(stdin), Some(stdout)) => {
                client_with_sign_in_prompt(stdin, stdout, self.spec.id, &sign_in_prompted)
            }
            _ => {
                child.shutdown(self.kill_grace).await;
                return Err(HarnessError::Protocol("agent child has no stdio".into()));
            }
        };
        let discovery = async {
            let init = client
                .request("initialize", initialize_params(self.spec.id))
                .await?;
            authenticate_external(&client, &init, external_auth).await?;
            let mut commands = scan_available_commands(&init);
            {
                let cwd = cwd
                    .map(std::path::Path::to_path_buf)
                    .unwrap_or_else(crate::executable::home_or_current_dir);
                let session = client
                    .request("session/new", json!({ "cwd": cwd, "mcpServers": [] }))
                    .await;
                if session.is_ok() {
                    // The update usually arrives within milliseconds of the
                    // session response; 2s bounds a quiet agent.
                    let deadline = tokio::time::sleep(Duration::from_secs(2));
                    tokio::pin!(deadline);
                    loop {
                        tokio::select! {
                            inc = incoming.recv() => match inc {
                                Some(Incoming::Notification { method, params })
                                    if method == "session/update" =>
                                {
                                    let update = params.get("update").cloned().unwrap_or(Value::Null);
                                    if update.get("sessionUpdate").and_then(Value::as_str)
                                        == Some("available_commands_update")
                                    {
                                        commands = parse_commands(update.get("availableCommands"));
                                        break;
                                    }
                                }
                                Some(Incoming::Request { id, .. }) => {
                                    client.respond_error(&id, -32601, "unsupported during discovery");
                                }
                                Some(_) => {}
                                None => break,
                            },
                            _ = &mut deadline => break,
                        }
                    }
                }
            }
            Ok::<Vec<SlashCommand>, HarnessError>(commands)
        };
        let discovery =
            unless_sign_in_prompted(discovery, &sign_in_prompted, self.spec.display_name);
        let result = tokio::time::timeout(self.model_discovery_timeout, discovery).await;
        child.shutdown(self.kill_grace).await;
        match result {
            Ok(inner) => inner,
            Err(_) => Err(HarnessError::Protocol("command discovery timed out".into())),
        }
    }

    /// One short-lived probe for the agent's real model list: initialize →
    /// `session/new`, then read the response's first-class `models`
    /// (SessionModelState) with the `model` config option as fallback. The
    /// wire is the source of truth — the spec's static catalog only enriches
    /// matching entries and names the pick when the agent advertises nothing.
    async fn discover_models(&self) -> Result<Vec<Model>, HarnessError> {
        let (_scratch, mut child, stderr_tail, sign_in_prompted, external_auth, _live_credentials) =
            self.spawn_agent(None, false, &[], None).await?;
        let (client, _incoming) = match (child.stdin.take(), child.stdout.take()) {
            (Some(stdin), Some(stdout)) => {
                client_with_sign_in_prompt(stdin, stdout, self.spec.id, &sign_in_prompted)
            }
            _ => {
                child.shutdown(self.kill_grace).await;
                return Err(HarnessError::Protocol("agent child has no stdio".into()));
            }
        };
        let discovery = async {
            let init = client
                .request("initialize", initialize_params(self.spec.id))
                .await?;
            authenticate_external(&client, &init, external_auth).await?;
            let cwd = crate::executable::home_or_current_dir();
            let session = client
                .request("session/new", json!({ "cwd": cwd, "mcpServers": [] }))
                .await?;
            let mut models = models_from_session(&session, &self.fallback_models());
            // Prompt-convention modes (Claude Ultrathink) extend any real
            // ladder — never an effort-less model's empty one.
            for model in &mut models {
                if !model.reasoning_levels.is_empty() {
                    for extra in self.spec.ladder_extras {
                        if !model.reasoning_levels.contains(extra) {
                            model.reasoning_levels.push(*extra);
                        }
                    }
                }
            }
            if self.spec.effort_in_model_id {
                models = group_effort_variants(models);
            }
            Ok::<Vec<Model>, HarnessError>(models)
        };
        let discovery =
            unless_sign_in_prompted(discovery, &sign_in_prompted, self.spec.display_name);
        let result = tokio::time::timeout(self.model_discovery_timeout, discovery).await;
        child.shutdown(self.kill_grace).await;
        match result {
            Ok(inner) => inner,
            Err(_) => {
                let mut error = format!(
                    "{} model discovery did not complete within {}s",
                    self.spec.display_name,
                    self.model_discovery_timeout.as_secs()
                );
                if let Some(stderr) = stderr_tail.snapshot() {
                    error.push_str("; stderr: ");
                    error.push_str(&stderr);
                }
                Err(HarnessError::Protocol(error))
            }
        }
    }
}

/// Map an advertised `thought_level` value id onto zuse's ladder.
fn reasoning_from_value(value: &str) -> Option<ReasoningLevel> {
    match norm_id(value).as_str() {
        "minimal" => Some(ReasoningLevel::Minimal),
        "low" => Some(ReasoningLevel::Low),
        "medium" => Some(ReasoningLevel::Medium),
        "high" => Some(ReasoningLevel::High),
        "xhigh" => Some(ReasoningLevel::XHigh),
        "max" => Some(ReasoningLevel::Max),
        "ultra" => Some(ReasoningLevel::Ultra),
        "ultracode" => Some(ReasoningLevel::Ultracode),
        "ultrathink" => Some(ReasoningLevel::Ultrathink),
        _ => None,
    }
}

/// Derive the model list a `session/new` response advertises. The `model`
/// config option's choices come FIRST, the legacy first-class `models` state
/// is only a fallback: the org adapters enumerate one `availableModels` entry
/// per model × effort combination on that deprecated surface (Zed dropped it
/// entirely), while their `configOptions` carry base model ids with effort as
/// a separate `thought_level` option. `[1m]`-suffixed long-context variants
/// collapse into the base model's Context Window trait, matching the static
/// catalogs. Traits come off the wire too — every select/boolean config
/// option outside mode/model/thought_level becomes a `ModelOption` — so
/// unmatched models keep fast mode etc.; the catalog only enriches matched
/// ids with label/description/per-model ladders.
fn models_from_session(session_response: &Value, catalog: &[Model]) -> Vec<Model> {
    let config_options = session_response
        .get("configOptions")
        .and_then(Value::as_array)
        .map(|a| a.as_slice())
        .unwrap_or_default();

    let ladder: Vec<ReasoningLevel> = config_options
        .iter()
        .find(|o| o.get("category").and_then(Value::as_str) == Some("thought_level"))
        .and_then(|o| o.get("options").and_then(Value::as_array))
        .map(|opts| {
            opts.iter()
                .filter_map(|o| o.get("value").and_then(Value::as_str))
                .filter_map(reasoning_from_value)
                .collect()
        })
        .unwrap_or_default();
    let wire_options: Vec<ModelOption> = config_options
        .iter()
        .filter_map(trait_from_config_option)
        .collect();

    let exact = |id: &str| catalog.iter().find(|m| norm_id(&m.id) == norm_id(id));
    // Family-alias catalog row: the claude adapter advertises bare aliases
    // (`opus`, `sonnet`, `haiku`) meaning "the current generation" — match
    // them to the first (flagship-ordered) catalog row of that family so
    // the picker shows the curated label/ladder ("Opus 5.5") instead of the
    // terse alias. Alphabetic-only ids ONLY: versioned ids
    // (`gpt-5.2-codex`) must never fuzzy-match a foreign row.
    let alias = |id: &str| {
        let norm = norm_id(id);
        (!norm.is_empty() && norm.chars().all(|c| c.is_ascii_alphabetic()))
            .then(|| catalog.iter().find(|m| norm_id(&m.id).contains(&norm)))
            .flatten()
    };
    let build = |id: &str,
                 name: Option<&str>,
                 description: Option<&str>,
                 options: Vec<ModelOption>|
     -> Model {
        let exact = exact(id);
        let aliased = if exact.is_none() { alias(id) } else { None };
        let known = exact.or(aliased);
        // The wire name wins for real ids; an ALIAS row's terse wire name
        // ("Opus") loses to the curated family label/description.
        Model {
            id: id.to_owned(),
            label: aliased
                .map(|m| m.label.clone())
                .or_else(|| name.map(str::to_owned))
                .or_else(|| known.map(|m| m.label.clone()))
                .unwrap_or_else(|| id.to_owned()),
            description: aliased
                .and_then(|m| m.description.clone())
                .or_else(|| description.map(str::to_owned))
                .or_else(|| known.and_then(|m| m.description.clone())),
            reasoning_levels: match known.filter(|m| !m.reasoning_levels.is_empty()) {
                Some(m) => m.reasoning_levels.clone(),
                None => ladder.clone(),
            },
            options,
        }
    };

    let model_select: Vec<&Value> = config_options
        .iter()
        .find(|o| o.get("category").and_then(Value::as_str) == Some("model"))
        .and_then(|o| o.get("options").and_then(Value::as_array))
        .map(|opts| opts.iter().collect())
        .unwrap_or_default();
    if !model_select.is_empty() {
        let raw_ids: Vec<&str> = model_select
            .iter()
            .filter_map(|o| o.get("value").and_then(Value::as_str))
            .collect();
        // `default` is an ALIAS row (Claude Code's "Default (recommended)"),
        // duplicating whichever real model the CLI resolves it to — dropped
        // whenever a real row exists (it read as clutter in the picker, user
        // request). Send-side, a chat that saved `default` still matches the
        // advertised value exactly.
        let has_real = raw_ids.iter().any(|id| norm_id(id) != "default");
        return model_select
            .iter()
            .filter_map(|o| {
                let id = o.get("value").and_then(Value::as_str)?;
                if has_real && norm_id(id) == "default" {
                    return None;
                }
                let name = o.get("name").and_then(Value::as_str);
                let description = o.get("description").and_then(Value::as_str);
                let mut options = wire_options.clone();
                if let Some(base) = strip_context_hint(id) {
                    // A 1M variant with its bare base advertised too folds
                    // into THAT row's Context Window trait (added below).
                    if raw_ids.contains(&base) {
                        return None;
                    }
                    // Orphan 1M variant (`opus[1m]` with no bare `opus` —
                    // the CLI pins the 1M window): present it AS the base
                    // model with the trait defaulting to 1M, instead of a
                    // one-off "Opus (1M context)" row (user request). The
                    // send path recomposes the advertised id via
                    // `pick_model_value`'s compose/family fallback.
                    let mut window = crate::claude::catalog::context_window();
                    window.default_choice = "1m".into();
                    options.push(window);
                    return Some(build(
                        base,
                        name.map(strip_trailing_parenthetical)
                            .filter(|n| !n.is_empty()),
                        description,
                        options,
                    ));
                }
                if raw_ids
                    .iter()
                    .any(|raw| strip_context_hint(raw) == Some(id))
                {
                    options.push(crate::claude::catalog::context_window());
                }
                Some(build(id, name, description, options))
            })
            .collect();
    }

    // Legacy fallback for agents predating session config options. The
    // catalog's own option sets apply here — nothing arrives on the wire.
    session_response
        .get("models")
        .and_then(|m| m.get("availableModels"))
        .and_then(Value::as_array)
        .map(|a| a.as_slice())
        .unwrap_or_default()
        .iter()
        .filter_map(|m| {
            let id = m.get("modelId").and_then(Value::as_str)?;
            Some(build(
                id,
                m.get("name").and_then(Value::as_str),
                m.get("description").and_then(Value::as_str),
                exact(id).map(|k| k.options.clone()).unwrap_or_default(),
            ))
        })
        .collect()
}

/// A session config option surfaced as a Traits-dropdown section. Mode is
/// zuse's own (forced to the no-prompts choice), model rides the model rows,
/// and thought_level is the Reasoning ladder — everything else the agent
/// advertises (fast mode, collaboration mode, agent persona, …) passes
/// through. `currentValue` doubles as the default: it is the state the
/// session opens in. Booleans render as an off/on select, mirroring the
/// catalogs (zuse never declares the boolean config capability, so adapters
/// send selects, but handle the shape defensively).
fn trait_from_config_option(option: &Value) -> Option<ModelOption> {
    if matches!(
        option.get("category").and_then(Value::as_str),
        Some("mode" | "model" | "thought_level")
    ) {
        return None;
    }
    let id = option.get("id").and_then(Value::as_str)?;
    let label = option.get("name").and_then(Value::as_str).unwrap_or(id);
    match option.get("type").and_then(Value::as_str)? {
        "select" => {
            let choices: Vec<ModelOptionChoice> = option
                .get("options")
                .and_then(Value::as_array)?
                .iter()
                .filter_map(|c| {
                    let id = c.get("value").and_then(Value::as_str)?;
                    Some(ModelOptionChoice {
                        id: id.to_owned(),
                        label: c
                            .get("name")
                            .and_then(Value::as_str)
                            .unwrap_or(id)
                            .to_owned(),
                    })
                })
                .collect();
            let default_choice = option
                .get("currentValue")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .or_else(|| choices.first().map(|c| c.id.clone()))?;
            (choices.len() > 1).then(|| ModelOption {
                id: id.to_owned(),
                label: label.to_owned(),
                choices,
                default_choice,
            })
        }
        "boolean" => Some(ModelOption {
            id: id.to_owned(),
            label: label.to_owned(),
            choices: vec![
                ModelOptionChoice {
                    id: "off".into(),
                    label: "Off".into(),
                },
                ModelOptionChoice {
                    id: "on".into(),
                    label: "On".into(),
                },
            ],
            default_choice: if option.get("currentValue") == Some(&Value::Bool(true)) {
                "on".into()
            } else {
                "off".into()
            },
        }),
        _ => None,
    }
}

#[async_trait]
impl Harness for AcpHarness {
    fn id(&self) -> HarnessId {
        self.spec.id
    }
    fn display_name(&self) -> &str {
        self.custom
            .as_ref()
            .map(|config| config.name.as_str())
            .unwrap_or(self.spec.display_name)
    }
    fn authoritative_prompt_end(&self) -> bool {
        // ACP session/prompt owns the turn until its response. The engine's
        // quiet watchdog must not park a still-pending model request either.
        true
    }
    /// `session/cancel` settles the prompt `cancelled`; the agent process
    /// and its session take the next `session/prompt`.
    fn stops_turn_in_place(&self) -> bool {
        true
    }
    fn parked_idle_window(&self) -> Option<std::time::Duration> {
        // Devin's session/load replays the entire conversation (measured
        // 3–10 s for a long Fusion session), so a parked runtime is worth
        // keeping far longer than the default window.
        (self.spec.id == HarnessId::Devin).then(|| std::time::Duration::from_secs(30 * 60))
    }
    /// The session's model, effort and model options are selected over the
    /// protocol (`session/set_model`, `session/set_config_option`), so a
    /// change applies between turns without a new agent. Clearing one back
    /// to the agent's default cannot be expressed that way.
    fn reconfigures_in_place(&self, live: &RunRequest, next: &RunRequest) -> bool {
        if self.spec.id == HarnessId::Kiro
            && (live.model != next.model || live.model_options != next.model_options)
        {
            return false;
        }
        live.cwd == next.cwd
            && live.sandbox == next.sandbox
            && live.plan == next.plan
            && live.auto_approve == next.auto_approve
            && (next.model.is_some() || live.model.is_none())
            && (next.reasoning.is_some() || live.reasoning.is_none())
            && live
                .model_options
                .keys()
                .all(|key| next.model_options.contains_key(key))
    }

    fn supports_steering(&self) -> bool {
        true
    }
    fn steering_mode(&self) -> SteeringMode {
        self.spec.steering_mode
    }
    fn reasoning_levels(&self) -> &[ReasoningLevel] {
        self.spec.reasoning_levels
    }

    /// The agent's own CLI, not the adapter: `claude` counts as installed even
    /// when `claude-agent-acp` would arrive via npx, and an npx-reachable
    /// adapter does NOT count when the CLI itself is missing. Explicit
    /// executables (tests, `*_EXECUTABLE` overrides) always count.
    fn installed(&self) -> bool {
        if self.custom.is_some() {
            return self.custom_program().is_ok();
        }
        // Overrides go through the same validation as `resolve_launch`, so an
        // override that points at nothing reports not-installed instead of an
        // agent that shows up in the composer and then fails to launch.
        if let Some(p) = self.explicit_executable() {
            return crate::executable::validate_native_override(&p).is_ok();
        }
        if let Some(p) = std::env::var_os(self.spec.env_override)
            && !p.is_empty()
        {
            return crate::executable::validate_native_override(&PathBuf::from(p)).is_ok();
        }
        if self.installed_archive_entry().is_some() {
            return true;
        }
        if self.spec.id == HarnessId::Antigravity {
            self.find_server().is_some()
        } else {
            find_on_paths(self.spec.cli_executable, (self.spec.cli_extra_paths)()).is_some()
        }
    }

    fn executable_path(&self) -> Option<PathBuf> {
        if self.spec.id == HarnessId::Antigravity {
            return match self.resolve_launch().ok()? {
                Launch::Program(program, _) => Some(program),
                Launch::Archive { entry, .. } => Some(entry),
                Launch::Managed { .. } => None,
            };
        }
        if self.custom.is_some() {
            return None;
        }
        // Version checks and updates target the agent CLI when its transport differs.
        if self.spec.executable == self.spec.cli_executable {
            if let Some(path) = self.explicit_executable() {
                return Some(path);
            }
            if let Some(path) = std::env::var_os(self.spec.env_override).filter(|p| !p.is_empty()) {
                return Some(PathBuf::from(path));
            }
        }
        find_on_paths(self.spec.cli_executable, (self.spec.cli_extra_paths)())
    }

    /// Devin refreshes through its native catalog command on each request.
    /// Other ACP agents use a fresh session probe, with the spec's static
    /// catalog as fallback when they advertise nothing or probing fails.
    fn model_context(&self) -> Result<Option<crate::ModelContext>, HarnessError> {
        let binary = match self.resolve_launch()? {
            Launch::Program(path, _) => path,
            Launch::Managed { pin, bin_name, .. } => {
                crate::adapter_install::installed_entry(&pin, bin_name)
                    .unwrap_or_else(|| PathBuf::from(format!("{}@{}", pin.name, pin.version)))
            }
            Launch::Archive { entry, .. } => entry,
        };
        let extra = if self.id() == HarnessId::Antigravity {
            let root = antigravity_paths::home()?.join("antigravity-acp");
            vec![
                root.join("settings.json"),
                root.join("acp_token.json"),
                root.join("acp_business_token.json"),
                root.join("oauth_creds.json"),
                root.join("google_accounts.json"),
                root.join("credentials.json"),
                root.join("auth.json"),
            ]
        } else {
            vec![]
        };
        let mut context = crate::model_context::context(self.id(), &binary, &extra)?;
        if let Some(config) = &self.custom {
            // Configuration/credential bytes affect catalog identity, but only
            // their digest can leave this process or enter a disk catalog.
            use sha2::{Digest, Sha256};
            let mut hash = Sha256::new();
            hash.update(context.hash.as_bytes());
            hash.update([0]);
            hash.update(
                serde_json::to_vec(config)
                    .map_err(|_| HarnessError::Protocol("Invalid ACP definition".into()))?,
            );
            context.hash = format!("{:x}", hash.finalize());
        }
        Ok(Some(context))
    }
    fn fallback_models(&self) -> Vec<Model> {
        if let Some(config) = &self.custom {
            return config
                .model_ids
                .iter()
                .map(|id| Model {
                    id: id.clone(),
                    label: id.clone(),
                    description: None,
                    reasoning_levels: vec![],
                    options: vec![],
                })
                .collect();
        }
        (self.spec.models)()
    }
    async fn model_catalog(&self, force: bool) -> Result<crate::ModelCatalog, HarnessError> {
        self.model_context()?.unwrap().log();
        self.models_cache
            .get_with_timeout(
                force,
                self.model_discovery_timeout * 3 + Duration::from_secs(1),
                || self.model_context().map(|c| c.unwrap().key()),
                || async {
                    if self.id() == HarnessId::Devin {
                        let (exe, _) = self.resolve_program(false).await?;
                        self.devin_models
                            .refresh(&exe, self.model_discovery_timeout)
                            .await
                    } else {
                        self.discover_models().await
                    }
                },
            )
            .await
    }
    async fn models(&self) -> Result<Vec<Model>, HarnessError> {
        self.resolve_launch()?;
        match self.model_catalog(true).await {
            Ok(catalog) => Ok(catalog.models),
            Err(error)
                if self.id() == HarnessId::Devin
                    || !crate::CatalogFailure::classify(&error).allows_stale() =>
            {
                Err(error)
            }
            Err(error) => {
                tracing::warn!(%error, source = "static", "Model discovery failed");
                Ok(self.fallback_models())
            }
        }
    }

    async fn skills(
        &self,
        cwd: &std::path::Path,
    ) -> Result<Option<Vec<zuse_protocol::invocation::Skill>>, HarnessError> {
        let (mut skills, commands) = tokio::try_join!(
            crate::skills::discover(self.id(), cwd),
            self.workspace_commands
                .get(cwd, self.discover_commands(Some(cwd))),
        )?;
        crate::skills::attach_advertised_commands(self.id(), &mut skills, &commands);
        Ok(Some(skills))
    }

    async fn commands(&self) -> Result<Vec<SlashCommand>, HarnessError> {
        let discovered = self
            .commands
            .get_or_try_init(|| self.discover_commands(None))
            .await
            .cloned();
        let skills = skill_commands(&(self.spec.skill_dirs)());
        let mut commands = match discovered {
            Ok(commands) => commands,
            Err(_) if !skills.is_empty() => Vec::new(),
            Err(error) => return Err(error),
        };
        commands.retain(|command| !self.spec.hidden_commands.contains(&command.name.as_str()));
        for skill in skills {
            if !commands.iter().any(|command| command.name == skill.name) {
                commands.push(skill);
            }
        }
        Ok(commands)
    }

    async fn commands_for(&self, cwd: &std::path::Path) -> Result<Vec<SlashCommand>, HarnessError> {
        let discovered = self
            .workspace_commands
            .get(cwd, self.discover_commands(Some(cwd)))
            .await;
        let skills = skill_commands(&(self.spec.skill_dirs)());
        let mut commands = match discovered {
            Ok(commands) => commands,
            Err(_) if !skills.is_empty() => Vec::new(),
            Err(error) => return Err(error),
        };
        commands.retain(|command| !self.spec.hidden_commands.contains(&command.name.as_str()));
        for skill in skills {
            if !commands.iter().any(|command| command.name == skill.name) {
                commands.push(skill);
            }
        }
        Ok(commands)
    }

    async fn run(
        &self,
        request: RunRequest,
        controls: RunControls,
    ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
        let mut launch_args = Vec::new();
        if self.spec.id == HarnessId::Kiro {
            if let Some(model) = request.model.as_ref().filter(|m| !m.is_empty()) {
                launch_args.extend(["--model".into(), model.clone()]);
            }
            if let Some(effort) = request
                .model_options
                .get("effort")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
            {
                launch_args.extend(["--effort".into(), effort.into()]);
            }
        }
        let (scratch, mut child, stderr_tail, sign_in_prompted, external_auth, live_credentials) =
            self.spawn_agent(Some(&request.cwd), true, &launch_args, request.mcp.as_ref())
                .await?;
        controls.turn.adopt_agent(child.id()).await;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| HarnessError::Protocol("agent child has no stdin".into()))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| HarnessError::Protocol("agent child has no stdout".into()))?;
        let (client, incoming) =
            client_with_sign_in_prompt(stdin, stdout, self.spec.id, &sign_in_prompted);
        let (event_tx, event_rx) = mpsc::channel::<Result<AgentEvent, HarnessError>>(256);
        let devin_catalog = if self.spec.id == HarnessId::Devin {
            let (exe, _) = self.resolve_program(false).await?;
            Some(DevinCatalog {
                catalog: self.devin_models.clone(),
                exe,
                timeout: self.model_discovery_timeout,
            })
        } else {
            None
        };
        let devin_selection = match (request.model.as_deref(), &devin_catalog) {
            (Some(model), Some(devin)) => {
                let selection = devin.selection(model, &request.model_options).await;
                if selection.is_none() && model == devin_models::FUSION {
                    let chosen = |key: &str| {
                        request
                            .model_options
                            .get(key)
                            .and_then(Value::as_str)
                            .unwrap_or("default")
                            .to_owned()
                    };
                    return Err(HarnessError::Protocol(format!(
                        "Devin Fusion does not offer lead {} with sidekick {}; pick another sidekick",
                        chosen("lead"),
                        chosen("sidekick")
                    )));
                }
                selection
            }
            _ => None,
        };
        tokio::spawn(run_session(Session {
            live_credentials,
            child,
            scratch,
            client,
            incoming,
            event_tx,
            controls,
            request,
            harness: self.spec.id,
            agent_name: self.spec.display_name,
            prompt_transform: self.spec.prompt_transform,
            effort_values: self.spec.effort_values,
            prompt_complete_extension: self.spec.prompt_complete_extension,
            preempt_steers: self.spec.steering_mode == SteeringMode::StepBoundary,
            devin_selection,
            devin_catalog,
            resend_unstarted: self.spec.drops_unstarted_cancelled_prompt,
            prompt_stall: self.spec.prompt_stall,
            stall_hint: self.spec.stall_hint,
            effort_in_model_id: self.spec.effort_in_model_id,
            auth_method: self.spec.auth_method,
            external_auth,
            sessions_root: self.sessions_root.clone(),
            interrupt_grace: self.interrupt_grace,
            kill_grace: self.kill_grace,
            handshake_timeout: self.handshake_timeout,
            stderr_tail,
            sign_in_prompted,
        }));

        let events = futures::stream::unfold(event_rx, |mut rx| async move {
            rx.recv().await.map(|ev| (ev, rx))
        })
        .boxed();
        Ok(if self.spec.id == HarnessId::Antigravity {
            system_message::strip_system_message_echoes(events)
        } else {
            events
        })
    }
}

// ---------------------------------------------------------------------------
// Session
// ---------------------------------------------------------------------------

struct Session {
    live_credentials: Option<crate::credentials::LiveCredentials>,
    child: Child,
    scratch: Option<ScratchDir>,
    client: RpcClient,
    incoming: mpsc::Receiver<Incoming>,
    event_tx: mpsc::Sender<Result<AgentEvent, HarnessError>>,
    controls: RunControls,
    request: RunRequest,
    harness: HarnessId,
    agent_name: &'static str,
    prompt_complete_extension: bool,
    /// Steers preempt the generation (descriptor: mid-turn steering).
    preempt_steers: bool,
    /// Devin: the requested model's catalog group (see `devin_models`).
    devin_selection: Option<devin_models::Selection>,
    /// Devin: the catalog a later model switch selects its group from.
    devin_catalog: Option<DevinCatalog>,
    /// See `AcpAgentSpec::drops_unstarted_cancelled_prompt`.
    resend_unstarted: bool,
    prompt_stall: Option<Duration>,
    stall_hint: &'static str,
    effort_in_model_id: bool,
    auth_method: Option<&'static str>,
    external_auth: bool,
    /// Sessions-root override for the subagent transcript tail (tests).
    sessions_root: Option<PathBuf>,
    prompt_transform: fn(Option<ReasoningLevel>, &str) -> String,
    effort_values: fn(Option<ReasoningLevel>, Option<&str>) -> Vec<&'static str>,
    interrupt_grace: Duration,
    kill_grace: Duration,
    handshake_timeout: Duration,
    stderr_tail: crate::StderrTail,
    sign_in_prompted: CancellationToken,
}

/// Devin's model catalog, for selecting a model's group on the live session.
struct DevinCatalog {
    catalog: std::sync::Arc<devin_models::Catalog>,
    exe: PathBuf,
    timeout: Duration,
}

impl DevinCatalog {
    async fn selection(
        &self,
        model: &str,
        options: &serde_json::Map<String, Value>,
    ) -> Option<devin_models::Selection> {
        self.catalog
            .selection(&self.exe, self.timeout, model, options)
            .await
    }
}

/// How a session selects a run's model, effort and model options.
#[derive(Clone, Copy)]
struct ConfigRules {
    harness: HarnessId,
    effort_in_model_id: bool,
    effort_values: fn(Option<ReasoningLevel>, Option<&str>) -> Vec<&'static str>,
}

fn initialize_params(harness: HarnessId) -> Value {
    let mut capabilities = json!({
        "fs": { "readTextFile": false, "writeTextFile": false },
        "terminal": false,
    });
    if harness == HarnessId::Devin {
        // Devin otherwise exposes only the parent's run_subagent call. This
        // unlocks lifecycle tags plus every nested message, thought, and tool
        // update, all of which DevinTracker can route. Do not advertise the
        // separate subagentControl extension: Zuse has no matching UI yet.
        capabilities["_meta"] = json!({ "cognition.ai/subagentSupport": true });
    }
    json!({
        "protocolVersion": 1,
        "clientInfo": {
            "name": "zuse",
            "title": "Zuse",
            "version": env!("CARGO_PKG_VERSION"),
        },
        // Declined: agents fall back to their own fs/terminal access, which
        // is what zuse wants — the working tree is the source of truth for
        // the diff pane, and commands belong to the agent's own sandbox.
        "clientCapabilities": capabilities,
    })
}

/// `session/new` `mcpServers` for an injected server: ACP spells a stdio
/// server as name/command/args plus `[{name, value}]` env pairs. Empty when
/// the host injected nothing — the user's own servers come from the agent's
/// config, never from here.
fn acp_mcp_servers(mcp: Option<&zuse_protocol::McpServer>) -> Vec<Value> {
    mcp.into_iter()
        .map(|mcp| {
            json!({
                "name": mcp.name,
                "command": mcp.command,
                "args": mcp.args,
                "env": mcp
                    .env
                    .iter()
                    .map(|(name, value)| json!({ "name": name, "value": value }))
                    .collect::<Vec<_>>(),
            })
        })
        .collect()
}

/// `initialize._meta.steering.supported` — the `_session/steering` extension
/// both org-maintained adapters advertise (not part of the v1 spec).
fn steering_supported(init: &Value) -> bool {
    init.get("_meta")
        .and_then(|m| m.get("steering"))
        .and_then(|s| s.get("supported"))
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

/// `agentCapabilities._meta["cognition.ai/midTurnPrompts"]` — Devin 3000.14:
/// a second `session/prompt` sent mid-turn is injected into the running
/// turn and both prompts resolve together at its end (verified live).
fn mid_turn_prompts(init: &Value) -> bool {
    init.get("agentCapabilities")
        .and_then(|c| c.get("_meta"))
        .and_then(|m| m.get("cognition.ai/midTurnPrompts"))
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

/// Depth-limited scan for an `availableCommands` array anywhere in a response
/// (agents differ on where the handshake advertises them: top level, inside
/// `agentCapabilities`, or `_meta`).
fn scan_available_commands(value: &Value) -> Vec<SlashCommand> {
    fn scan(value: &Value, depth: u8) -> Option<&Value> {
        if depth == 0 {
            return None;
        }
        let obj = value.as_object()?;
        if let Some(cmds) = obj.get("availableCommands").filter(|c| c.is_array()) {
            return Some(cmds);
        }
        obj.values().find_map(|v| scan(v, depth - 1))
    }
    parse_commands(scan(value, 4))
}

fn new_message_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

/// Rotate the assistant message id; returns (previous, next).
fn rotate(id: &mut String) -> (String, String) {
    let prev = std::mem::replace(id, new_message_id());
    (prev, id.clone())
}

async fn send(tx: &mpsc::Sender<Result<AgentEvent, HarnessError>>, ev: AgentEvent) -> bool {
    tx.send(Ok(ev)).await.is_ok()
}

/// Normalize an option/model-option id for matching across naming styles
/// (`fastMode` == `fast_mode` == `fast-mode`).
fn norm_id(id: &str) -> String {
    id.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect::<String>()
        .to_ascii_lowercase()
}

/// Whether a model id carries the 1M-context hint, in either spelling: the
/// display form `opus[1m]` or the SDK-id form `claude-opus-4-6-1m`.
fn context_hint_1m(id: &str) -> bool {
    id.contains("[1m]") || id.ends_with("-1m")
}

/// The id with a trailing long-context hint removed; `None` when it carries
/// none.
fn strip_context_hint(id: &str) -> Option<&str> {
    id.strip_suffix("[1m]").or_else(|| id.strip_suffix("-1m"))
}

/// A wire display name with its trailing parenthetical removed
/// ("Opus (1M context)" → "Opus") — a folded base row must not keep the
/// variant tag.
fn strip_trailing_parenthetical(name: &str) -> &str {
    match name.rfind(" (") {
        Some(at) if name.ends_with(')') => name[..at].trim_end(),
        _ => name,
    }
}

/// Pick the advertised model value for a requested model id. Agents differ in
/// what they advertise: full ids (`claude-opus-5`), SDK aliases
/// (`opus`, `sonnet`, `haiku` — the claude adapter), and long-context
/// variants in either hint spelling. Exact match first (with the 1M compose
/// when the run selects the 1M window), then a family-token fallback that
/// prefers a variant matching the requested context window.
fn pick_model_value(requested: &str, available: &[&str], context_1m: bool) -> Option<String> {
    if context_1m {
        for composed in [format!("{requested}[1m]"), format!("{requested}-1m")] {
            if available.contains(&composed.as_str()) {
                return Some(composed);
            }
        }
    }
    if available.contains(&requested) {
        return Some(requested.to_owned());
    }
    // Family fallback: "claude-opus-5" → "opus" matches "opus[1m]".
    let family = ["fable", "opus", "sonnet", "haiku", "gpt"]
        .into_iter()
        .find(|f| norm_id(requested).contains(f))?;
    let candidates: Vec<&&str> = available
        .iter()
        .filter(|v| norm_id(v).contains(family))
        .collect();
    candidates
        .iter()
        .find(|v| context_hint_1m(v) == context_1m)
        .or_else(|| candidates.first())
        .map(|v| (**v).to_owned())
}

/// Pick a first-class ACP model switch when the session uses the legacy
/// `models` state instead of a category=model config option. Grok Build 1.0.5
/// has exactly this shape and accepts the selected id through
/// `session/set_model`; treating its advertised models as config options makes
/// the picker look functional while every selection is silently ignored.
///
/// Config options remain preferred when present: org adapters can expose a
/// legacy `models` matrix alongside the canonical base-model config option.
fn first_class_model_change(
    session_response: &Value,
    requested: Option<&str>,
) -> Result<Option<String>, HarnessError> {
    let Some(requested) = requested else {
        return Ok(None);
    };
    let has_model_config = session_response
        .get("configOptions")
        .and_then(Value::as_array)
        .is_some_and(|options| {
            options.iter().any(|option| {
                option.get("type").and_then(Value::as_str) == Some("select")
                    && option.get("category").and_then(Value::as_str) == Some("model")
            })
        });
    if has_model_config {
        return Ok(None);
    }

    let Some(models) = session_response.get("models") else {
        return Ok(None);
    };
    let available: Vec<&str> = models
        .get("availableModels")
        .and_then(Value::as_array)
        .map(|models| models.as_slice())
        .unwrap_or_default()
        .iter()
        .filter_map(|model| model.get("modelId").and_then(Value::as_str))
        .collect();
    if available.is_empty() {
        return Ok(None);
    }
    if !available.contains(&requested) {
        return Err(HarnessError::Protocol(format!(
            "agent does not advertise requested model {requested}; available models: {}",
            available.join(", ")
        )));
    }
    if models.get("currentModelId").and_then(Value::as_str) == Some(requested) {
        return Ok(None);
    }
    Ok(Some(requested.to_owned()))
}

fn validate_config_model_selection(
    session_response: &Value,
    requested: Option<&str>,
    model_options: &serde_json::Map<String, Value>,
) -> Result<(), HarnessError> {
    let Some(requested) = requested else {
        return Ok(());
    };
    let Some(option) = session_response
        .get("configOptions")
        .and_then(Value::as_array)
        .and_then(|options| {
            options.iter().find(|option| {
                option.get("type").and_then(Value::as_str) == Some("select")
                    && option.get("category").and_then(Value::as_str) == Some("model")
            })
        })
    else {
        return Ok(());
    };
    let available: Vec<&str> = option
        .get("options")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .filter_map(|choice| choice.get("value").and_then(Value::as_str))
        .collect();
    let context_1m = model_options
        .get("contextWindow")
        .and_then(Value::as_str)
        .is_some_and(|window| window.eq_ignore_ascii_case("1m"));
    if pick_model_value(requested, &available, context_1m).is_some() {
        return Ok(());
    }
    Err(HarnessError::Protocol(format!(
        "agent does not advertise requested model {requested}; available models: {}",
        available.join(", ")
    )))
}

fn is_model_config_option(session_response: &Value, config_id: &str) -> bool {
    session_response
        .get("configOptions")
        .and_then(Value::as_array)
        .is_some_and(|options| {
            options.iter().any(|option| {
                option.get("id").and_then(Value::as_str) == Some(config_id)
                    && option.get("category").and_then(Value::as_str) == Some("model")
            })
        })
}

fn read_only_mode(value: &str) -> bool {
    matches!(value, "plan" | "read-only" | "readonly" | "read_only")
}
fn bypass_mode(value: &str) -> bool {
    matches!(
        value,
        "bypassPermissions"
            | "bypass_permissions"
            | "bypass"
            | "yolo"
            | "agent-full-access"
            | "danger-full-access"
            | "full-access"
    )
}
fn read_only_request(request: &RunRequest) -> bool {
    request.plan
        || request
            .model_options
            .get("mode")
            .and_then(Value::as_str)
            .is_some_and(read_only_mode)
}
fn access_mode_selection(
    available: &[&str],
    current: Option<&str>,
    request: &RunRequest,
) -> Result<Option<String>, HarnessError> {
    let explicit = request.model_options.get("mode").and_then(Value::as_str);
    let readonly = read_only_request(request);
    let candidates: &[&str] = if readonly {
        &["plan", "read-only", "readonly", "read_only"]
    } else if request.auto_approves_tools() {
        &[
            "bypassPermissions",
            "bypass_permissions",
            "bypass",
            "yolo",
            "agent-full-access",
            "danger-full-access",
            "full-access",
        ]
    } else if request.sandbox.automatic_review() {
        // "Approve for me" uses the agent's own automatic approver when it
        // advertises one; otherwise it falls back to the ask-first modes.
        &[
            "auto",
            "auto-review",
            "auto_review",
            "default",
            "ask",
            "approval-required",
            "manual",
            "normal",
            "agent",
        ]
    } else {
        &[
            "default",
            "ask",
            "approval-required",
            "manual",
            "normal",
            "agent",
        ]
    };
    let selected = explicit
        .filter(|value| {
            available.contains(value)
                && if readonly {
                    read_only_mode(value)
                } else {
                    !bypass_mode(value) || request.auto_approves_tools()
                }
        })
        .or_else(|| {
            candidates
                .iter()
                .copied()
                .find(|value| available.contains(value))
        });
    if readonly && selected.is_none() {
        return Err(HarnessError::Protocol("This agent does not advertise a read-only mode. Choose a supported access mode before running.".into()));
    }
    if !request.auto_approves_tools() && selected.is_none() && current.is_some_and(bypass_mode) {
        return Err(HarnessError::Protocol(
            "The agent is in bypass mode and does not advertise a restricted alternative.".into(),
        ));
    }
    Ok(selected
        .filter(|selected| Some(*selected) != current)
        .map(str::to_owned))
}
fn access_config_set(
    response: &Value,
    request: &RunRequest,
) -> Result<Option<(String, Value)>, HarnessError> {
    let option = response["configOptions"].as_array().and_then(|options| {
        options
            .iter()
            .find(|option| option["category"] == "mode" && option["type"] == "select")
    });
    let Some(option) = option else {
        return Ok(None);
    };
    let available: Vec<_> = option["options"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|option| option["value"].as_str())
        .collect();
    let selected = access_mode_selection(&available, option["currentValue"].as_str(), request)?;
    Ok(selected.map(|value| {
        (
            option["id"].as_str().unwrap_or("mode").to_owned(),
            json!({"value":value}),
        )
    }))
}
fn is_access_config(response: &Value, id: &str) -> bool {
    response["configOptions"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|option| option["id"] == id && option["category"] == "mode")
}

/// The `session/set_config_option` calls a session response's `configOptions`
/// warrant for this run:
/// - the requested model (category `model`; a `contextWindow: "1m"` model
///   option composes the `<model>[1m]` id first, the CLI's own convention),
/// - the effort (category `thought_level`, first advertised value from the
///   spec's preference list),
/// - any remaining `model_options` matched by normalized id — selects take
///   the choice id, booleans take `on`/`true` truthiness (fastMode, thinking).
///
/// Matched against advertised values and skipped when already current. Pure
/// so it's testable; the returned value is the request's flattened `value`
/// payload (select: `{"value": id}`, boolean: `{"type":"boolean","value": b}`).
fn config_option_sets(
    session_response: &Value,
    model: Option<&str>,
    efforts: &[&'static str],
    model_options: &serde_json::Map<String, Value>,
) -> Vec<(String, Value)> {
    let Some(options) = session_response
        .get("configOptions")
        .and_then(Value::as_array)
    else {
        return Vec::new();
    };
    let context_1m = model_options
        .get("contextWindow")
        .and_then(Value::as_str)
        .is_some_and(|w| w.eq_ignore_ascii_case("1m"));
    let mut sets = Vec::new();
    for option in options {
        let Some(config_id) = option.get("id").and_then(Value::as_str) else {
            continue;
        };
        let kind = option.get("type").and_then(Value::as_str).unwrap_or("");
        let category = option.get("category").and_then(Value::as_str);
        let current = option.get("currentValue");
        let available: Vec<&str> = option
            .get("options")
            .and_then(Value::as_array)
            .map(|a| a.as_slice())
            .unwrap_or_default()
            .iter()
            .filter_map(|o| o.get("value").and_then(Value::as_str))
            .collect();

        let wanted: Option<Value> = match (kind, category) {
            ("select", Some("model")) => model
                .and_then(|m| pick_model_value(m, &available, context_1m))
                .map(Value::String),
            ("select", Some("mode")) => model_options
                .get("mode")
                .and_then(Value::as_str)
                .filter(|choice| available.contains(choice))
                .map(|choice| Value::String(choice.to_owned())),
            ("select", Some("thought_level")) => efforts
                .iter()
                .find(|c| available.contains(*c))
                .map(|c| Value::String((*c).to_owned())),
            // Everything else: best-effort match against the run's
            // model-option selections by normalized id.
            _ => model_options.iter().find_map(|(opt_id, choice)| {
                if norm_id(opt_id) != norm_id(config_id) || opt_id == "contextWindow" {
                    return None;
                }
                match kind {
                    "select" => choice
                        .as_str()
                        .filter(|c| available.contains(c))
                        .map(|c| Value::String(c.to_owned())),
                    "boolean" => {
                        let on = choice == &Value::Bool(true)
                            || choice
                                .as_str()
                                .is_some_and(|c| c.eq_ignore_ascii_case("on"));
                        Some(Value::Bool(on))
                    }
                    _ => None,
                }
            }),
        };
        if let Some(value) = wanted
            && current != Some(&value)
        {
            let payload = match value {
                Value::Bool(b) => serde_json::json!({ "type": "boolean", "value": b }),
                other => serde_json::json!({ "value": other }),
            };
            sets.push((config_id.to_owned(), payload));
        }
    }
    sets
}

/// Per-agent subagent correlation: Devin maps tagged ACP updates inline
/// (`cognition.ai/subagent_*` lifecycle on ordinary `session/update`s),
/// Grok tails child transcripts from disk (inert for agents that never
/// emit its `subagent_*` extension). Both produce the same
/// [`AgentEvent::Subagent`] contract.
enum SubagentObserver {
    Devin(DevinTracker),
    Grok(SubagentTracker),
}

impl SubagentObserver {
    fn observe(&mut self, update: &Value) {
        match self {
            SubagentObserver::Devin(_) => {}
            SubagentObserver::Grok(tracker) => tracker.observe(update),
        }
    }

    fn finish_open(&mut self, status: DoneStatus) -> Vec<AgentEvent> {
        match self {
            SubagentObserver::Devin(tracker) => tracker.finish_open(status),
            SubagentObserver::Grok(_) => Vec::new(),
        }
    }

    /// `_cognition.ai/sidekick/wait` boundary (Devin Fusion handoffs):
    /// settle the open sidekick chip, if any.
    fn sidekick_wait(&mut self) -> Vec<AgentEvent> {
        match self {
            SubagentObserver::Devin(tracker) => tracker.sidekick_wait(),
            SubagentObserver::Grok(_) => Vec::new(),
        }
    }

    /// The prompt settled: close any sidekick chip the turn leaves open so
    /// its tagged Done lands before the turn's untagged Done.
    fn turn_settled(&mut self, status: DoneStatus) -> Vec<AgentEvent> {
        match self {
            SubagentObserver::Devin(tracker) => tracker.turn_settled(status),
            SubagentObserver::Grok(_) => Vec::new(),
        }
    }
}

/// The events of one notification, session-filtered. `session/update` maps
/// per [`map_update`]; `_x.ai/session_notification` is grok's extension
/// channel — same `{sessionId, update}` envelope, but its updates (the
/// `subagent_*` lifecycle) render nothing directly. The subagent tracker sees
/// both first (spawn/finished correlation + transcript tails); its tagged
/// events flow from its own tasks, not this return value.
fn session_update_events(
    method: &str,
    params: &Value,
    session_id: &str,
    subagents: &mut SubagentObserver,
) -> Vec<AgentEvent> {
    if params.get("sessionId").and_then(Value::as_str) != Some(session_id) {
        return Vec::new();
    }
    let update = params.get("update").unwrap_or(&Value::Null);
    match method {
        "session/update" => match subagents {
            SubagentObserver::Devin(tracker) => tracker.map(update),
            _ => {
                subagents.observe(update);
                map_update(update)
            }
        },
        "_x.ai/session_notification" => {
            subagents.observe(update);
            Vec::new()
        }
        // Devin Fusion sidekick handoff boundary (3000.14): `waiting` opens
        // a handoff, its release closes a blocking one. The sessionId filter
        // above already applies.
        "_cognition.ai/sidekick/wait" => subagents.sidekick_wait(),
        _ => Vec::new(),
    }
}

/// Drain notifications and server requests already queued on `incoming`
/// into the current segment — used before a Steered boundary or a turn's
/// close so output the agent streamed ahead of the split lands on the
/// right side of it (responses bypass the incoming queue). Drained events
/// update `open_tools` and can make a deferred mid-turn `Steered` boundary
/// due, so the same track-and-flush the notification arm runs is repeated
/// here per notification. Returns false when the consumer hung up.
#[allow(clippy::too_many_arguments)] // run-loop state the drain must keep consistent
async fn drain_segment_incoming(
    client: &RpcClient,
    incoming: &mut mpsc::Receiver<Incoming>,
    session_id: &str,
    subagents: &mut SubagentObserver,
    event_tx: &mpsc::Sender<Result<AgentEvent, HarnessError>>,
    request_input: &std::sync::Arc<RequestInputFn>,
    request: &RunRequest,
    open_tools: &mut std::collections::HashSet<String>,
    assistant_message_id: &mut String,
    pending_steer_boundaries: &mut VecDeque<(u64, Option<String>)>,
) -> bool {
    while let Ok(inc) = incoming.try_recv() {
        match inc {
            Incoming::Notification { method, params } => {
                let events = session_update_events(&method, &params, session_id, subagents);
                for ev in events {
                    track_open_tools(&ev, open_tools);
                    if !send(event_tx, ev).await {
                        return false;
                    }
                }
                // The notification that idles the lead's last tool can
                // surface only inside this drain (its prompt response won
                // the select race), so a deferred boundary is checked
                // after every drained notification, not just at settle.
                if !pending_steer_boundaries.is_empty()
                    && !lead_tools_open(open_tools)
                    && !flush_steer_boundaries(
                        event_tx,
                        assistant_message_id,
                        pending_steer_boundaries,
                    )
                    .await
                {
                    return false;
                }
            }
            Incoming::Request { id, method, params } => {
                for ev in handle_server_request_live(
                    client,
                    id,
                    &method,
                    &params,
                    request_input,
                    session_id,
                    request,
                ) {
                    if !send(event_tx, ev).await {
                        return false;
                    }
                }
            }
            _ => {}
        }
    }
    true
}

/// Per-turn token usage from a settled `session/prompt` response, when the
/// adapter attaches it (tolerant of both field spellings; absent → nothing).
fn usage_from_response(res: &Result<Value, HarnessError>) -> Option<AgentEvent> {
    let resp = res.as_ref().ok()?;
    // Grok settles usage on the response `_meta` (inputTokens/outputTokens —
    // verified live, 1.0.4); adapters used a first-class `usage` object.
    let usage = resp.get("usage").or_else(|| resp.get("_meta"))?;
    let count = |keys: &[&str]| {
        keys.iter()
            .find_map(|k| usage.get(*k))
            .and_then(Value::as_u64)
    };
    let input = count(&["inputTokens", "input_tokens"]);
    let output = count(&["outputTokens", "output_tokens"]);
    (input.is_some() || output.is_some()).then(|| AgentEvent::Usage {
        input_tokens: input.unwrap_or(0),
        output_tokens: output.unwrap_or(0),
    })
}

/// Map a finished `session/prompt` result to the run's terminal status.
fn stop_outcome(
    res: &Result<Value, HarnessError>,
    interrupted: bool,
) -> (DoneStatus, Option<String>) {
    if interrupted {
        return (DoneStatus::Interrupted, None);
    }
    match res {
        Ok(resp) => match resp.get("stopReason").and_then(Value::as_str) {
            Some("cancelled") => (DoneStatus::Interrupted, None),
            Some("error") => (
                DoneStatus::Errored,
                Some("The agent failed to complete the turn.".to_owned()),
            ),
            Some("refusal") => (
                DoneStatus::Errored,
                Some("The agent refused to continue.".to_owned()),
            ),
            // end_turn / max_tokens / max_turn_requests: the turn ended;
            // partial output is already in the doc.
            _ => (DoneStatus::Completed, None),
        },
        Err(e) => (DoneStatus::Errored, Some(e.to_string())),
    }
}

/// Every completed RPC contributes its real terminal state and usage. Errors
/// outrank cancellation, which outranks completion; admission order breaks ties.
fn merged_prompt_outcome(
    primary: &Result<Value, HarnessError>,
    mut injected: Vec<(u64, Value)>,
    interrupted: bool,
) -> (DoneStatus, Option<String>, Option<AgentEvent>) {
    injected.sort_by_key(|(seq, _)| *seq);
    let mut outcome = stop_outcome(primary, false);
    let rank = |status| match status {
        DoneStatus::Completed => 0,
        DoneStatus::Interrupted => 1,
        DoneStatus::Errored => 2,
    };
    let mut input = 0u64;
    let mut output = 0u64;
    let mut saw_usage = false;
    for response in std::iter::once(primary.as_ref().ok())
        .chain(injected.iter().map(|(_, response)| Some(response)))
    {
        let Some(response) = response else { continue };
        let result = Ok(response.clone());
        let candidate = stop_outcome(&result, false);
        if rank(candidate.0) > rank(outcome.0) {
            outcome = candidate;
        }
        if let Some(AgentEvent::Usage {
            input_tokens,
            output_tokens,
        }) = usage_from_response(&result)
        {
            saw_usage = true;
            input = input.saturating_add(input_tokens);
            output = output.saturating_add(output_tokens);
        }
    }
    if interrupted {
        outcome = (DoneStatus::Interrupted, None);
    }
    (
        outcome.0,
        outcome.1,
        saw_usage.then_some(AgentEvent::Usage {
            input_tokens: input,
            output_tokens: output,
        }),
    )
}

/// One turn: `session/prompt` whose response (the `stopReason`) ends it.
/// `prompt_id` (agents with the prompt-complete extension) rides `_meta` so
/// the `_x.ai/session/prompt_complete` notification can be matched exactly —
/// grok echoes it back (verified live, 1.0.4).
fn prompt_turn(
    client: RpcClient,
    session_id: String,
    text: String,
    prompt_id: Option<String>,
) -> BoxFuture<'static, Result<Value, HarnessError>> {
    let mut params = json!({
        "sessionId": session_id,
        "prompt": [{ "type": "text", "text": text }],
    });
    if let Some(id) = prompt_id {
        params["_meta"] = json!({ "promptId": id, "requestId": id });
    }
    // Written now, not on first poll: a steer's `session/cancel` issued in
    // the same loop iteration must reach the agent after this prompt.
    client.request_now("session/prompt", params)
}

/// Setup and discovery never approve a tool permission. Live permission
/// requests are handled with the run's access posture below.
fn handle_server_request(
    client: &RpcClient,
    id: Value,
    method: &str,
    _params: &Value,
) -> Vec<AgentEvent> {
    match method {
        "session/request_permission" => {
            client.respond(&id, json!({ "outcome": { "outcome": "cancelled" } }));
            Vec::new()
        }
        _ => {
            tracing::debug!(target: "zuse_providers::acp", "unhandled server request: {method}");
            client.respond_error(&id, -32601, &format!("unsupported method: {method}"));
            Vec::new()
        }
    }
}

type RequestInputFn = Box<
    dyn Fn(Vec<UserInputQuestion>) -> tokio::sync::oneshot::Receiver<Vec<UserInputAnswer>>
        + Send
        + Sync,
>;

/// A permission request is a QUESTION (not a tool permission) when any of
/// its options lacks an allow/reject kind — that's how the agent relays
/// user-facing choices (Claude's AskUserQuestion arrives this way through
/// the adapter). Every option carrying an allow/reject kind means a real
/// tool permission; kinds may
/// legitimately repeat — codex sends two `allow_always` options ("Allow for
/// Session" and a prefix-rule amendment) on every exec approval.
fn is_user_question(options: &[Value]) -> bool {
    options.iter().any(|option| {
        !matches!(
            option.get("kind").and_then(Value::as_str),
            Some("allow_once" | "allow_always" | "reject_once" | "reject_always")
        )
    })
}

fn permission_rule_input(call: &Value) -> Value {
    let mut input = call.clone();
    if let Some(fields) = input.as_object_mut() {
        fields.remove("toolCallId");
    }
    input
}

fn try_auto_permission_reply(
    client: &RpcClient,
    id: &Value,
    params: &Value,
    readonly: bool,
    auto_approve: bool,
) -> bool {
    let options: Vec<Value> = params
        .get("options")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let content_question = is_user_question(&options);
    if options.is_empty() {
        client.respond(id, json!({"outcome":{"outcome":"cancelled"}}));
        return true;
    }
    if !content_question && (readonly || auto_approve) {
        let picked = (!readonly)
            .then(|| preferred_allow_option(&options))
            .flatten();
        if let Some(option_id) = picked {
            client.respond(
                id,
                json!({"outcome":{"outcome":"selected","optionId":option_id}}),
            );
        } else {
            client.respond(id, json!({"outcome":{"outcome":"cancelled"}}));
        }
        return true;
    }
    false
}

/// Only explicitly unrestricted runs automatically select an allow option.
/// Restricted tool permissions and content questions use the input bridge;
/// read-only tool requests and dropped resolvers are cancelled.
fn handle_server_request_live(
    client: &RpcClient,
    id: Value,
    method: &str,
    params: &Value,
    request_input: &std::sync::Arc<RequestInputFn>,
    session_id: &str,
    request: &RunRequest,
) -> Vec<AgentEvent> {
    if method == "session/request_permission"
        && params.get("sessionId").and_then(Value::as_str) != Some(session_id)
    {
        client.respond(&id, json!({"outcome": {"outcome": "cancelled"}}));
        return Vec::new();
    }
    if method != "session/request_permission" {
        return handle_server_request(client, id, method, params);
    }
    let readonly = read_only_request(request);
    if try_auto_permission_reply(client, &id, params, readonly, request.auto_approves_tools()) {
        return Vec::new();
    }
    let options: Vec<Value> = params
        .get("options")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let content_question = is_user_question(&options);
    let names: Vec<String> = options
        .iter()
        .map(|o| {
            o.get("name")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned()
        })
        .collect();
    let question = UserInputQuestion {
        approval_prompt: None,
        approval: if content_question {
            None
        } else {
            options
                .iter()
                .find(|o| o["kind"] == "allow_once")
                .and_then(|option| {
                    let allow = option["name"].as_str()?;
                    let deny =
                        options.iter().find(|o| o["kind"] == "reject_once")?["name"].as_str()?;
                    // Unknown inputs cannot form a reusable grant.
                    let call = params.get("toolCall")?;
                    let input = call.get("rawInput")?;
                    let title = call.get("title")?.as_str()?;
                    let mut approval = zuse_protocol::permission::ToolApproval::new(
                        format!(
                            "acp:{}:{title}",
                            request
                                .harness
                                .map(String::from)
                                .unwrap_or_else(|| "unknown".into())
                        ),
                        permission_rule_input(call),
                        allow,
                        deny,
                    );
                    approval.force_prompt = input.is_null()
                        || names
                            .iter()
                            .filter(|n| n.as_str() == allow || n.as_str() == deny)
                            .count()
                            != 2;
                    Some(approval)
                })
        },
        id: new_message_id(),
        header: if content_question {
            "Agent question"
        } else {
            "Approve action"
        }
        .into(),
        question: params
            .get("toolCall")
            .and_then(|t| t.get("title"))
            .and_then(Value::as_str)
            .unwrap_or("The agent needs your input.")
            .to_owned(),
        options: names.clone(),
        prefill: None,
        multiline: false,
        multi_select: false,
    };
    let client = client.clone();
    let request_input = std::sync::Arc::clone(request_input);
    tokio::spawn(async move {
        let answers = (request_input)(vec![question.clone()])
            .await
            .unwrap_or_default();
        let picked = answers
            .iter()
            .find(|a| a.question_id == question.id)
            .and_then(|a| a.labels.first())
            .and_then(|label| {
                let mut matches = options.iter().filter(|option| {
                    option.get("name").and_then(Value::as_str) == Some(label.as_str())
                });
                let selected = matches.next()?;
                matches.next().is_none().then_some(selected)
            })
            .and_then(|o| o.get("optionId").and_then(Value::as_str));
        match picked {
            Some(option_id) => client.respond(
                &id,
                json!({ "outcome": { "outcome": "selected", "optionId": option_id } }),
            ),
            None => client.respond(&id, json!({ "outcome": { "outcome": "cancelled" } })),
        }
    });
    Vec::new()
}

/// Where an agent that signs in from settings sends a signed-out run: the
/// provider's Accounts section, whose connect flow is the same for every agent.
fn not_signed_in(agent_name: &str) -> String {
    format!(
        "{agent_name} isn't signed in. Open Settings → Providers → {agent_name} and connect an account."
    )
}

fn is_sign_in_prompt(harness: HarnessId, line: &str) -> bool {
    harness == HarnessId::Antigravity
        && line.contains("Open the following link to authenticate the ACP server")
}

fn client_with_sign_in_prompt(
    stdin: ChildStdin,
    stdout: ChildStdout,
    harness: HarnessId,
    sign_in_prompted: &CancellationToken,
) -> (RpcClient, mpsc::Receiver<Incoming>) {
    if harness != HarnessId::Antigravity {
        return RpcClient::new(stdin, stdout);
    }
    let prompted = sign_in_prompted.clone();
    RpcClient::with_stdout_observer(stdin, stdout, Some(Box::new(move |_| prompted.cancel())))
}

async fn unless_sign_in_prompted<T>(
    work: impl std::future::Future<Output = Result<T, HarnessError>>,
    sign_in_prompted: &CancellationToken,
    agent_name: &str,
) -> Result<T, HarnessError> {
    tokio::select! {
        result = work => result,
        _ = sign_in_prompted.cancelled() => Err(HarnessError::Protocol(not_signed_in(agent_name))),
    }
}

#[cfg(not(windows))]
fn noop_browser() -> Result<String, HarnessError> {
    unix_noop_browser(
        &[Path::new("/usr/bin/true"), Path::new("/bin/true")],
        std::env::current_exe().ok().as_deref(),
    )
}

/// python's `webbrowser` splits `BROWSER` on `:` and then shell-splits each
/// entry. hosts without `true` (nixos, minimal containers) fall back to
/// zuse's own `--noop-browser` mode.
#[cfg(any(not(windows), test))]
fn unix_noop_browser(
    candidates: &[&Path],
    executable: Option<&Path>,
) -> Result<String, HarnessError> {
    if let Some(noop) = candidates.iter().find(|path| path.is_file()) {
        return Ok(format!("{} %s", noop.display()));
    }
    let executable = executable
        .and_then(Path::to_str)
        .ok_or_else(|| HarnessError::Protocol("No executable can suppress the browser".into()))?;
    if executable.contains([':', '\'', '%']) {
        return Err(HarnessError::Protocol(
            "The executable path cannot be used for browser suppression".into(),
        ));
    }
    Ok(format!("'{executable}' --noop-browser %s"))
}

#[cfg(windows)]
fn noop_browser() -> Result<String, HarnessError> {
    windows_noop_browser(&std::env::current_exe()?)
}

#[cfg(any(windows, test))]
fn windows_noop_browser(executable: &Path) -> Result<String, HarnessError> {
    let executable = executable.to_str().ok_or_else(|| {
        HarnessError::Protocol("Browser suppression requires a Unicode executable path".into())
    })?;
    if executable.contains([';', '"', '%']) {
        return Err(HarnessError::Protocol(
            "The executable path cannot be used for browser suppression".into(),
        ));
    }
    let executable = executable.replace('\\', "\\\\");
    Ok(format!("\"{executable}\" --noop-browser %s"))
}

/// `session/new`. Agents that sign in from Settings never start a browser
/// sign-in mid-chat; an auth_required answer points the user there instead.
async fn new_session(
    client: &RpcClient,
    incoming: &mut mpsc::Receiver<Incoming>,
    params: Value,
    agent_name: &str,
    signs_in_from_settings: bool,
    readonly: bool,
    auto_approve: bool,
) -> Result<Value, HarnessError> {
    match request_draining_with_access(
        client,
        incoming,
        "session/new",
        params,
        readonly,
        auto_approve,
    )
    .await
    {
        Err(error) if signs_in_from_settings && is_auth_required(&error) => {
            Err(HarnessError::Protocol(not_signed_in(agent_name)))
        }
        other => other,
    }
}

/// acp reserves -32000 for auth_required.
fn is_auth_required(error: &HarnessError) -> bool {
    matches!(error, HarnessError::Protocol(message) if message.contains("(code -32000)"))
}

/// Devin's transient `session_locked` (-32015): the session is open in
/// another process — typically the previous runtime still exiting, which
/// releases the lock momentarily.
fn is_session_locked(error: &HarnessError) -> bool {
    matches!(error, HarnessError::Protocol(message)
        if message.contains("(code -32015)")
            || message.contains("\"cognition.ai/errorKind\":\"session_locked\""))
}

const EFFORT_SUFFIXES: [(&str, &str, ReasoningLevel); 3] = [
    ("-low", " (Low)", ReasoningLevel::Low),
    ("-medium", " (Medium)", ReasoningLevel::Medium),
    ("-high", " (High)", ReasoningLevel::High),
];

/// one picker row: either a single advertised model, or the effort variants
/// of one model with the id the agent advertises for each level.
struct EffortGroup<'a> {
    id: String,
    label: &'a str,
    variants: Vec<(ReasoningLevel, &'a str)>,
}

/// group advertised `(id, name)` choices by their display name. antigravity
/// names every effort variant "<model> (Low|Medium|High)", but its ids don't
/// always follow (a signed-in account pairs `gemini-3.1-pro-low` with
/// `gemini-pro-agent` for High), so the name is the only reliable key. A
/// group's id is a variant id minus its level suffix, falling back to the
/// first variant's id; ids come from the wire alone, so discovery and run
/// time derive the same one.
fn effort_groups<'a>(
    choices: impl IntoIterator<Item = (&'a str, &'a str)>,
) -> Vec<EffortGroup<'a>> {
    let mut groups: Vec<EffortGroup<'a>> = Vec::new();
    for (id, name) in choices {
        let variant = EFFORT_SUFFIXES.iter().find_map(|(_, label_suffix, level)| {
            name.strip_suffix(label_suffix).map(|base| (base, *level))
        });
        let Some((base, level)) = variant else {
            groups.push(EffortGroup {
                id: id.to_owned(),
                label: name,
                variants: Vec::new(),
            });
            continue;
        };
        match groups
            .iter_mut()
            .find(|group| !group.variants.is_empty() && group.label == base)
        {
            Some(group) => group.variants.push((level, id)),
            None => groups.push(EffortGroup {
                id: String::new(),
                label: base,
                variants: vec![(level, id)],
            }),
        }
    }
    for group in groups.iter_mut().filter(|group| !group.variants.is_empty()) {
        group.id = group
            .variants
            .iter()
            .find_map(|(_, id)| {
                EFFORT_SUFFIXES
                    .iter()
                    .find_map(|(id_suffix, _, _)| id.strip_suffix(id_suffix))
            })
            .unwrap_or(group.variants[0].1)
            .to_owned();
        group.variants.sort_by_key(|(level, _)| *level);
    }
    groups
}

/// fold effort variants into one row whose ladder lists the levels offered;
/// models without a level in their name pass through.
fn group_effort_variants(models: Vec<Model>) -> Vec<Model> {
    let groups = effort_groups(models.iter().map(|m| (m.id.as_str(), m.label.as_str())));
    groups
        .iter()
        .filter_map(|group| {
            let Some((_, first_id)) = group.variants.first() else {
                return models.iter().find(|m| m.id == group.id).cloned();
            };
            let first = models.iter().find(|m| m.id == *first_id)?;
            Some(Model {
                id: group.id.clone(),
                label: group.label.to_owned(),
                // variant descriptions only restate their thinking level
                description: None,
                reasoning_levels: group.variants.iter().map(|(level, _)| *level).collect(),
                options: first.options.clone(),
            })
        })
        .collect()
}

/// the advertised variant id for a grouped model: the picked level when the
/// model offers it, else its strongest level. Ids the agent already
/// advertises (chats saved with a full variant id) pass through untouched.
fn effort_variant_id(
    session_response: &Value,
    model: &str,
    reasoning: Option<ReasoningLevel>,
) -> String {
    let choices: Vec<(&str, &str)> = session_response
        .get("configOptions")
        .and_then(Value::as_array)
        .and_then(|options| {
            options
                .iter()
                .find(|o| o.get("category").and_then(Value::as_str) == Some("model"))
        })
        .and_then(|o| o.get("options").and_then(Value::as_array))
        .map(|choices| {
            choices
                .iter()
                .filter_map(|c| {
                    let id = c.get("value").and_then(Value::as_str)?;
                    Some((id, c.get("name").and_then(Value::as_str).unwrap_or(id)))
                })
                .collect()
        })
        .unwrap_or_default();
    if choices.iter().any(|(id, _)| *id == model) {
        return model.to_owned();
    }
    let groups = effort_groups(choices);
    let Some(group) = groups.iter().find(|group| group.id == model) else {
        return model.to_owned();
    };
    let offered = |level: ReasoningLevel| {
        group
            .variants
            .iter()
            .find(|(variant_level, _)| *variant_level == level)
            .map(|(_, id)| (*id).to_owned())
    };
    reasoning
        .and_then(offered)
        .or_else(|| {
            [
                ReasoningLevel::High,
                ReasoningLevel::Medium,
                ReasoningLevel::Low,
            ]
            .into_iter()
            .find_map(offered)
        })
        .unwrap_or_else(|| model.to_owned())
}

/// Await a setup request while draining incoming messages, so a `session/load`
/// whose replay outruns the incoming channel's capacity can't deadlock the
/// reader. Replayed `session/update`s are dropped (the doc already holds the
/// history); server requests are answered.
async fn request_draining(
    client: &RpcClient,
    incoming: &mut mpsc::Receiver<Incoming>,
    method: &'static str,
    params: Value,
) -> Result<Value, HarnessError> {
    request_draining_with_access(client, incoming, method, params, false, false).await
}

async fn request_draining_with_access(
    client: &RpcClient,
    incoming: &mut mpsc::Receiver<Incoming>,
    method: &'static str,
    params: Value,
    readonly: bool,
    auto_approve: bool,
) -> Result<Value, HarnessError> {
    let loading_session = matches!(method, "session/new" | "session/load");
    let requested_session = params
        .get("sessionId")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let mut metadata = VecDeque::new();
    let mut handle_incoming = |inc| match inc {
        Incoming::Request { id, method, params } => {
            if method == "session/request_permission"
                && requested_session.is_some()
                && params.get("sessionId").and_then(Value::as_str) != requested_session.as_deref()
            {
                client.respond(&id, json!({"outcome": {"outcome": "cancelled"}}));
            } else if method == "session/request_permission"
                && (readonly || auto_approve)
                && try_auto_permission_reply(client, &id, &params, readonly, auto_approve)
            {
            } else {
                handle_server_request(client, id, &method, &params);
            }
        }
        Incoming::Notification { method, params }
            if loading_session
                && method == "session/update"
                && matches!(
                    params["update"]["sessionUpdate"].as_str(),
                    Some(
                        "config_option_update"
                            | "available_commands_update"
                            | "current_mode_update"
                    )
                ) =>
        {
            if metadata.len() == 32 {
                metadata.pop_front();
            }
            metadata.push_back(params);
        }
        _ => {}
    };
    let mut fut = prompt_like_request(client.clone(), method, params);
    let res = loop {
        tokio::select! {
            res = &mut fut => break res,
            inc = incoming.recv() => match inc {
                Some(inc) => handle_incoming(inc),
                None => {
                    return Err(HarnessError::Protocol(format!(
                        "{method}: agent exited during setup"
                    )));
                }
            },
        }
    };
    // Responses resolve through the pending map, not the incoming queue, so
    // replay updates the reader forwarded BEFORE the response line may still
    // sit in the buffer — flush them now or they'd leak into the live turn.
    while let Ok(inc) = incoming.try_recv() {
        handle_incoming(inc);
    }
    // Keep config refreshes even when they race the session response. They
    // are session state, not replayed transcript, and dropping them can lose
    // the only notification advertising a newly released Devin model.
    res.map(|mut response| {
        let id = response
            .get("sessionId")
            .and_then(Value::as_str)
            .or(requested_session.as_deref());
        let id = id.map(str::to_owned);
        for params in metadata {
            if params["sessionId"].as_str() != id.as_deref() {
                continue;
            }
            let update = &params["update"];
            match update["sessionUpdate"].as_str() {
                Some("config_option_update") if update["configOptions"].is_array() => {
                    response["configOptions"] = update["configOptions"].clone();
                }
                Some("available_commands_update") if update["availableCommands"].is_array() => {
                    response["availableCommands"] = update["availableCommands"].clone();
                }
                Some("current_mode_update") if update["currentModeId"].is_string() => {
                    if !response["modes"].is_object() {
                        response["modes"] = json!({});
                    }
                    response["modes"]["currentModeId"] = update["currentModeId"].clone();
                }
                _ => {}
            }
        }
        response
    })
}

fn prompt_like_request(
    client: RpcClient,
    method: &'static str,
    params: Value,
) -> BoxFuture<'static, Result<Value, HarnessError>> {
    Box::pin(async move { client.request(method, params).await })
}

/// Track tools to avoid prompting into an unowned self-continued turn.
fn track_open_tools(ev: &AgentEvent, open_tools: &mut std::collections::HashSet<String>) {
    match ev {
        AgentEvent::ToolCall { id, .. } => {
            open_tools.insert(id.clone());
        }
        AgentEvent::ToolResult { id, .. } => {
            open_tools.remove(id);
        }
        _ => {}
    }
}

/// Emit one `Steered` per deferred mid-turn boundary (see
/// `pending_steer_boundaries` in `run_session`), rotating the
/// assistant-message ledger exactly like the queued-steer boundary path
/// does. These are provisional splits: only a successful prompt response
/// confirms the named delivery receipt. Returns false when the
/// consumer hung up.
async fn flush_steer_boundaries(
    event_tx: &mpsc::Sender<Result<AgentEvent, HarnessError>>,
    assistant_message_id: &mut String,
    pending: &mut VecDeque<(u64, Option<String>)>,
) -> bool {
    while let Some((_, message_id)) = pending.pop_front() {
        let (prev, next) = rotate(assistant_message_id);
        if !send(
            event_tx,
            AgentEvent::SteerBoundary {
                assistant_message_id: Some(prev),
                next_assistant_message_id: Some(next),
                message_id,
            },
        )
        .await
        {
            return false;
        }
    }
    true
}

/// Whether the LEAD still has a tool open. A synthesized Devin sidekick
/// chip's id also lands in `open_tools` (its spawn ToolCall/ToolResult are
/// untagged), but it is not the lead's tool: a non-blocking handoff's chip
/// stays open until the turn ends and must not hold a deferred `Steered`
/// boundary.
fn lead_tools_open(open_tools: &std::collections::HashSet<String>) -> bool {
    open_tools
        .iter()
        .any(|id| !id.starts_with(SIDEKICK_CHIP_PREFIX))
}

/// A mid-turn `_session/steering` call. `idleBehavior: promptRequired`
/// covers the turn-ended race: the agent hands the text back instead of
/// firing an untracked turn.
fn steering_call_future(
    client: &RpcClient,
    session_id: &str,
    text: &str,
) -> BoxFuture<'static, Result<Value, HarnessError>> {
    let params = json!({
        "sessionId": session_id,
        "prompt": [{ "type": "text", "text": text }],
        "_meta": { "steering": { "idleBehavior": "promptRequired" } },
    });
    prompt_like_request(client.clone(), "_session/steering", params)
}

/// The per-run event loop: one task multiplexing agent messages, the pending
/// turn, the steering mailbox, the interrupt token, and consumer liveness.
/// Select `request`'s model, effort and model options on the session —
/// at its start, and again when a later message changes them. Returns the
/// session's options as they stand afterwards, which the next switch
/// compares against.
async fn select_session_config(
    client: &RpcClient,
    incoming: &mut mpsc::Receiver<Incoming>,
    rules: ConfigRules,
    session_id: &str,
    mut session_response: Value,
    request: &RunRequest,
    devin_selection: Option<devin_models::Selection>,
) -> Result<Value, HarnessError> {
    // Devin selects one advertised member of the requested model's group;
    // effort and speed baked into a saved id apply unless the run chose
    // its own.
    let mut request = request.clone();
    if rules.harness == HarnessId::Devin
        && let Some(model) = request.model.clone()
    {
        let selection = devin_selection.unwrap_or_default();
        let advertised = devin_models::wait_for_model(
            client,
            incoming,
            session_id,
            &mut session_response,
            &model,
            &selection.members,
        )
        .await?;
        request.model = Some(advertised);
        if request.reasoning.is_none() {
            request.reasoning = selection.effort;
        }
        if selection.fast && !request.model_options.contains_key("speed") {
            request
                .model_options
                .insert("speed".into(), Value::String("fast".into()));
        }
    }
    // ACP has had two model-selection surfaces. Newer config-option agents
    // use category=model below; Grok Build currently advertises only the
    // first-class `models` state and requires `session/set_model`. Other
    // ACP clients follow the same split. Unlike the best-effort auxiliary options,
    // an explicit model switch is strict: prompting with a different
    // model than the picker shows is worse than surfacing the RPC error.
    let requested_model: Option<String> = match request.model.as_deref() {
        Some(model) if rules.effort_in_model_id => Some(effort_variant_id(
            &session_response,
            model,
            request.reasoning,
        )),
        model => model.map(str::to_owned),
    };
    if rules.harness == HarnessId::Antigravity {
        validate_config_model_selection(
            &session_response,
            requested_model.as_deref(),
            &request.model_options,
        )?;
    }
    if let Some(model) = first_class_model_change(&session_response, requested_model.as_deref())? {
        request_draining_with_access(
            client,
            incoming,
            "session/set_model",
            json!({
                "sessionId": session_id,
                "modelId": model,
            }),
            read_only_request(&request),
            request.auto_approves_tools(),
        )
        .await
        .map_err(|error| {
            HarnessError::Protocol(format!("agent rejected model switch to {model}: {error}"))
        })?;
        // The next switch compares against the model now current.
        if let Some(models) = session_response.get_mut("models") {
            models["currentModelId"] = Value::String(model);
        }
    }
    let has_mode_config = session_response["configOptions"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|option| option["category"] == "mode" && option["type"] == "select");
    if !has_mode_config {
        let available: Vec<_> = session_response["modes"]["availableModes"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|mode| mode["id"].as_str())
            .collect();
        if let Some(mode) = access_mode_selection(
            &available,
            session_response["modes"]["currentModeId"].as_str(),
            &request,
        )? {
            request_draining_with_access(
                client,
                incoming,
                "session/set_mode",
                json!({"sessionId":session_id,"modeId":mode}),
                read_only_request(&request),
                request.auto_approves_tools(),
            )
            .await?;
            session_response["modes"]["currentModeId"] = json!(mode);
        }
    }
    // Apply the run's model + effort + model options through the
    // session's advertised config options. Best-effort for effort and
    // traits: a rejected auxiliary set is logged and the agent default
    // runs.
    let efforts = (rules.effort_values)(request.reasoning, request.model.as_deref());
    let mut options_snapshot = session_response;
    let mut sets = config_option_sets(
        &options_snapshot,
        requested_model.as_deref(),
        &efforts,
        &request.model_options,
    );
    sets.retain(|(id, _)| !is_access_config(&options_snapshot, id));
    if let Some(mode) = access_config_set(&options_snapshot, &request)? {
        sets.push(mode);
    }
    // Devin's effort and speed choices depend on the selected model:
    // switch the model first, then choose them from what it offers.
    let deferred = rules.harness == HarnessId::Devin
        && sets
            .iter()
            .any(|(id, _)| is_model_config_option(&options_snapshot, id));
    if deferred {
        sets.retain(|(id, _)| is_model_config_option(&options_snapshot, id));
    }
    let mut pass = 0;
    loop {
        for (config_id, payload) in std::mem::take(&mut sets) {
            let mut params = serde_json::Map::new();
            params.insert("sessionId".into(), session_id.into());
            params.insert("configId".into(), config_id.clone().into());
            if let Some(payload) = payload.as_object() {
                for (k, v) in payload {
                    params.insert(k.clone(), v.clone());
                }
            }
            match request_draining_with_access(
                client,
                incoming,
                "session/set_config_option",
                Value::Object(params),
                read_only_request(&request),
                request.auto_approves_tools(),
            )
            .await
            {
                Ok(response) => {
                    if let Some(options) = response.get("configOptions") {
                        options_snapshot["configOptions"] = options.clone();
                    } else if let Some(value) = payload.get("value")
                        && let Some(option) = options_snapshot["configOptions"]
                            .as_array_mut()
                            .and_then(|options| {
                                options.iter_mut().find(|o| o["id"] == config_id.as_str())
                            })
                    {
                        // The next switch compares against the value now set.
                        option["currentValue"] = value.clone();
                    }
                }
                Err(e) => {
                    if is_access_config(&options_snapshot, &config_id) {
                        return Err(HarnessError::Protocol(format!(
                            "Agent rejected the requested permission mode: {e}"
                        )));
                    }
                    if matches!(rules.harness, HarnessId::Antigravity | HarnessId::Devin)
                        && requested_model.is_some()
                        && is_model_config_option(&options_snapshot, &config_id)
                    {
                        return Err(HarnessError::Protocol(format!(
                            "agent rejected requested model {}: {e}",
                            requested_model.as_deref().unwrap_or_default()
                        )));
                    }
                    tracing::debug!(
                        target: "zuse_providers::acp",
                        "session/set_config_option {config_id}={payload} rejected (agent default runs): {e}"
                    );
                }
            }
        }
        pass += 1;
        if !deferred || pass > 1 {
            break;
        }
        sets = config_option_sets(
            &options_snapshot,
            requested_model.as_deref(),
            &efforts,
            &request.model_options,
        );
        sets.retain(|(id, _)| {
            !is_model_config_option(&options_snapshot, id)
                && !is_access_config(&options_snapshot, id)
        });
        if let Some(mode) = access_config_set(&options_snapshot, &request)? {
            sets.push(mode);
        }
    }
    Ok(options_snapshot)
}

async fn authenticate_external(
    client: &RpcClient,
    initialized: &Value,
    external: bool,
) -> Result<(), HarnessError> {
    if !external {
        return Ok(());
    }
    if !initialized["authMethods"]
        .as_array()
        .is_some_and(|methods| methods.iter().any(|method| method["id"] == "grok.com"))
    {
        return Err(HarnessError::Protocol(
            "grok-auth-adapter-incompatible".into(),
        ));
    }
    // The configured external command resolves this selected connection without
    // opening a browser or passing token material through ACP request params.
    client
        .request(
            "authenticate",
            json!({"methodId":"grok.com","_meta":{"headless":true}}),
        )
        .await
        .map_err(|_| HarnessError::Protocol("grok-auth-reconnecting".into()))?;
    Ok(())
}

async fn run_session(session: Session) {
    let Session {
        live_credentials,
        // Locals drop in reverse binding order: reap the child before cleanup.
        scratch: _scratch,
        mut child,
        client,
        mut incoming,
        event_tx,
        controls,
        mut request,
        harness,
        agent_name,
        prompt_complete_extension,
        preempt_steers,
        devin_selection,
        devin_catalog,
        resend_unstarted,
        prompt_stall,
        stall_hint,
        effort_in_model_id,
        auth_method,
        external_auth,
        sessions_root,
        prompt_transform,
        effort_values,
        interrupt_grace,
        kill_grace,
        handshake_timeout,
        stderr_tail,
        sign_in_prompted,
    } = session;
    let RunControls {
        realtime: _,
        execution_lease: _execution_lease,
        request_input,
        mut steering,
        interrupt,
        turn: turn_control,
    } = controls;
    let request_input = std::sync::Arc::new(request_input);
    let rules = ConfigRules {
        harness,
        effort_in_model_id,
        effort_values,
    };

    // ---- handshake + session (interruptible) ------------------------------
    let setup = async {
        let init = client
            .request("initialize", initialize_params(harness))
            .await?;
        authenticate_external(&client, &init, external_auth).await?;
        let steer_ext = steering_supported(&init);
        let mid_turn = mid_turn_prompts(&init);
        let init_commands = scan_available_commands(&init);

        let readonly = read_only_request(&request);
        let auto_approve = request.auto_approves_tools();
        let session_params = json!({
            "cwd": request.cwd,
            "mcpServers": acp_mcp_servers(request.mcp.as_ref()),
        });
        let (session_id, session_response) = if let Some(resume) = &request.resume {
            let mut load = session_params.clone();
            load["sessionId"] = Value::String(resume.clone());
            let mut loaded = request_draining_with_access(
                &client,
                &mut incoming,
                "session/load",
                load.clone(),
                readonly,
                auto_approve,
            )
            .await;
            // Devin locks a session while another process has it open
            // (-32015 session_locked); an exiting runtime releases it
            // shortly. Retry before falling back to a fresh session and
            // losing the resumed context (a real user lost a conversation
            // to exactly this).
            for attempt in 1..=10 {
                if !matches!(&loaded, Err(e) if is_session_locked(e)) {
                    break;
                }
                tracing::info!(
                    target: "zuse_providers::acp",
                    attempt, "session/load locked; retrying"
                );
                tokio::time::sleep(Duration::from_millis(500)).await;
                loaded = request_draining_with_access(
                    &client,
                    &mut incoming,
                    "session/load",
                    load.clone(),
                    readonly,
                    auto_approve,
                )
                .await;
            }
            match loaded {
                Ok(resp) => (resume.clone(), resp),
                Err(e) if auth_method.is_some() && is_auth_required(&e) => {
                    return Err(HarnessError::Protocol(not_signed_in(agent_name)));
                }
                // A missing/foreign session falls back to a fresh one.
                Err(e) => {
                    tracing::debug!(
                        target: "zuse_providers::acp",
                        "session/load failed (starting fresh): {e}"
                    );
                    let _ = send(&event_tx, AgentEvent::Error {
                        message: format!("{agent_name} could not restore session {resume}; starting a new session without the previous context: {e}"),
                    }).await;
                    let new = new_session(
                        &client,
                        &mut incoming,
                        session_params.clone(),
                        agent_name,
                        auth_method.is_some(),
                        readonly,
                        auto_approve,
                    )
                    .await?;
                    (
                        new.get("sessionId")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_owned(),
                        new,
                    )
                }
            }
        } else {
            let new = new_session(
                &client,
                &mut incoming,
                session_params,
                agent_name,
                auth_method.is_some(),
                readonly,
                auto_approve,
            )
            .await?;
            (
                new.get("sessionId")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
                new,
            )
        };
        if session_id.is_empty() {
            return Err(HarnessError::Protocol(
                "session/new returned no sessionId".into(),
            ));
        }
        let session_commands = scan_available_commands(&session_response);
        let init_commands = if session_commands.is_empty() {
            init_commands
        } else {
            session_commands
        };
        let session_options = select_session_config(
            &client,
            &mut incoming,
            rules,
            &session_id,
            session_response,
            &request,
            devin_selection.clone(),
        )
        .await?;
        Ok::<(String, bool, bool, Vec<SlashCommand>, Value), HarnessError>((
            session_id,
            steer_ext,
            mid_turn,
            init_commands,
            session_options,
        ))
    };
    let setup = unless_sign_in_prompted(setup, &sign_in_prompted, agent_name);
    let (session_id, steer_ext, mid_turn, init_commands, mut session_options) = tokio::select! {
        res = tokio::time::timeout(handshake_timeout, setup) => {
            let res = res.unwrap_or_else(|_| {
                // A hung handshake (agent waiting on a login it can never
                // get, a wedged adapter) used to spin "Working" forever —
                // the false "thinking for 2+ minutes then nothing" class of
                // report. Bound it and say what was reached.
                Err(HarnessError::Protocol(format!(
                    "{agent_name} did not complete the ACP handshake within {}s \
                     (the agent may be waiting for a login — try running it once \
                     in a terminal)",
                    handshake_timeout.as_secs()
                )))
            });
            match res {
                Ok(v) => v,
                Err(e) => {
                    // A child that dies before the handshake used to surface only
                    // the RPC-side symptom ("transport closed") — its exit status
                    // and stderr, both already in hand, were dropped, leaving
                    // startup crashes undiagnosable (user report). When the child
                    // is already gone, give the reader task a beat to drain the
                    // pipe, then append the crash text; the Done carrying it is
                    // journaled, so the cause survives for later inspection. A
                    // still-live child (the timeout) contributes its stderr tail.
                    let error = match child.try_wait() {
                        Ok(Some(status)) => {
                            tokio::time::sleep(Duration::from_millis(200)).await;
                            format!(
                                "{e}; {}",
                                crate::crash_message(agent_name, Some(status), &stderr_tail)
                            )
                        }
                        _ => match stderr_tail.snapshot() {
                            Some(tail) => format!("{e}; stderr: {tail}"),
                            None => e.to_string(),
                        },
                    };
                    tracing::warn!(target: "zuse_providers::acp", %error, "agent setup failed");
                    let _ = event_tx
                        .send(Ok(AgentEvent::Done {
                            status: DoneStatus::Errored,
                            result: None,
                            error: Some(error),
                            session_id: None,
                        }))
                        .await;
                    child.shutdown(kill_grace).await;
                    return;
                }
            }
        },
        _ = interrupt.cancelled() => {
            let _ = event_tx
                .send(Ok(AgentEvent::Done {
                    status: DoneStatus::Interrupted,
                    result: None,
                    error: None,
                    session_id: None,
                }))
                .await;
            child.shutdown(kill_grace).await;
            return;
        }
    };

    let mut assistant_message_id = new_message_id();
    if !send(
        &event_tx,
        AgentEvent::SessionStarted {
            harness,
            model: request.model.clone().unwrap_or_default(),
            tools: Vec::new(),
            cwd: request.cwd.clone(),
            session_id: session_id.clone(),
            assistant_message_id: assistant_message_id.clone(),
        },
    )
    .await
    {
        child.shutdown(kill_grace).await;
        return;
    }
    if !init_commands.is_empty()
        && !send(
            &event_tx,
            AgentEvent::AvailableCommands {
                commands: init_commands,
            },
        )
        .await
    {
        child.shutdown(kill_grace).await;
        return;
    }

    // Subagent correlation + transcript tails: Devin carries nested updates
    // on ACP itself; everything else gets the Grok tracker (inert without
    // Grok's subagent lifecycle extension).
    let mut subagents = if harness == HarnessId::Devin {
        SubagentObserver::Devin(DevinTracker::default())
    } else {
        SubagentObserver::Grok(SubagentTracker::new(
            session_id.clone(),
            event_tx.clone(),
            sessions_root,
        ))
    };

    // ---- main loop --------------------------------------------------------
    // Prompt-completion settlement state (the prompt-complete extension):
    // one prompt is outstanding at a time, identified by `current_prompt_id`;
    // settled ids are remembered so a STALE `prompt_complete` (a late replay
    // of an already-settled prompt) can never settle a newer turn.
    let mut prompt_seq: u64 = 1;
    let mut current_prompt_id = prompt_complete_extension.then(|| format!("zuse-p{prompt_seq}"));
    let mut completed_prompts: VecDeque<String> = VecDeque::new();
    // `ZUSE_ACP_PROMPT_STALL_MS` overrides the spec's bound; 0 disables.
    let prompt_stall: Option<Duration> = match std::env::var("ZUSE_ACP_PROMPT_STALL_MS")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
    {
        Some(0) => None,
        Some(ms) => Some(Duration::from_millis(ms)),
        None => prompt_stall,
    };
    let mut prompt_stall_deadline: Option<tokio::time::Instant> =
        prompt_stall.map(|d| tokio::time::Instant::now() + d);
    // The text of the prompt in flight (re-sent by a preempt when the agent
    // drops an unstarted cancelled prompt).
    let mut current_prompt_text = prompt_transform(request.reasoning, &request.prompt);
    let mut turn: Option<BoxFuture<'static, Result<Value, HarnessError>>> = Some({
        prompt_turn(
            client.clone(),
            session_id.clone(),
            current_prompt_text.clone(),
            current_prompt_id.clone(),
        )
    });
    // Steers waiting for the turn boundary (agents without the extension, or
    // extension steers that lost the turn-end race).
    let mut queued_steers: VecDeque<String> = VecDeque::new();
    // The in-flight `_session/steering` call (text + response future), plus
    // followers awaiting their turn. Polled from the main select so the loop
    // keeps draining `incoming` while the agent responds — awaiting inline
    // deadlocks against a full incoming channel when the agent floods
    // updates (the reader blocks on the channel and never parses the
    // steering response).
    let mut steering_call: Option<(String, BoxFuture<'static, Result<Value, HarnessError>>)> = None;
    let mut steer_backlog: VecDeque<String> = VecDeque::new();
    // Devin mid-turn prompts (`cognition.ai/midTurnPrompts`): each steer is
    // a real `session/prompt` the agent merges into the running turn; the
    // response futures are tracked here until they resolve (merged) or the
    // turn ends — then they either fold into the settle or become the next
    // turn themselves. Each carries its admission seq and the steer
    // message id so a refused injection redelivers naming exactly that
    // steer, and a resolved one's boundary confirms it.
    let mut injected: FuturesUnordered<
        BoxFuture<'static, (u64, String, Option<String>, Result<Value, HarnessError>)>,
    > = FuturesUnordered::new();
    let promoted_outcomes = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let mut turn_deliveries: Vec<String> = Vec::new();
    let mut settled_injections: Vec<(u64, Value)> = Vec::new();
    let mut input_eof = false;
    let mut promoted_turn = false;
    let mut steer_seq: u64 = 0;
    // Devin applies an injected prompt at the lead's next model call —
    // after its in-flight tools return — so a mid-turn steer's `Steered`
    // boundary is deferred until no lead tool is open (see the mid_turn
    // branch). Emitting it earlier would strand the running tool's
    // ToolResult in the post-steer segment: the engine drops stale tool
    // echoes and the pre-steer chip would never resolve. FIFO of
    // (admission seq, steer message id); flushed by the notification arm
    // once tools go idle, or unconditionally at the turn's settle —
    // dropped on interrupt/stop.
    let mut pending_steer_boundaries: VecDeque<(u64, Option<String>)> = VecDeque::new();
    // Injected prompts Devin refused mid-turn: held by admission seq so
    // they redeliver ahead of `queued_steers` at the next turn boundary,
    // each retaining its identity until a successful prompt response.
    let mut refused_steers: BTreeMap<u64, (String, Option<String>)> = BTreeMap::new();
    let mut steering_open = true;
    // Immediate steering for agents without a mid-turn steering extension:
    // a steer cancels the current generation (never a running tool — it
    // waits for open tools to finish) and the cancelled turn continues as the
    // steer's prompt in the same session, the way Codex `turn/steer` behaves.
    let mut preempt_pending = false;
    let mut preempt_sent = false;
    // The prompt (`prompt_seq`) that last showed progress (text, thought,
    // tool or plan). Pi and Devin keep a prompt cancelled before that in
    // their history; Grok drops it, so its preempt re-sends the text.
    let mut progress_seq: u64 = 0;
    let mut interrupted = false;
    let mut interrupt_sent = false;
    // A turn stop (`TurnControl::stop_turn`) in flight: `session/cancel`
    // ends the prompt and the session stays up for the next one.
    let mut stopping = false;
    let mut done_current = false;
    let mut done_after_interrupt = false;
    let mut escalation_target = None;
    let mut escalation_deadline = None;
    let mut escalation_signal = Signal::Term;
    // Starved-turn recovery (2026-08-12 stuck-Working incident): a
    // `session/prompt` sent while the agent runs a SELF-CONTINUED turn (a
    // background-task re-invocation no prompt started) starves —
    // claude-agent-acp does not track turns it did not start, so the merged
    // turn's result is never attributed to the pending prompt (reproduced
    // against 0.66.0; the prompt's TEXT still reaches the model, queued by
    // the CLI). The tell is protocol evidence, not timing: a steering call
    // answered `promptRequired`/`noRunningTurn` while OUR prompt is
    // outstanding means the adapter has no turn that could ever settle it.
    // A short grace covers the true turn-end race (its response lands within
    // milliseconds); past it, the dead prompt is closed out with a Done and
    // the queued steer is promoted to a fresh turn.
    const STARVE_GRACE: Duration = Duration::from_secs(2);
    let mut starve_deadline: Option<tokio::time::Instant> = None;
    // Silence is not a turn boundary: completed tools, text, and usage may
    // all precede a slow model request. Keep the prompt future alive until
    // its response (or an authoritative completion extension) arrives.
    // ZUSE_ACP_QUIET_SETTLE_MS is intentionally no longer honored (#296).
    let mut last_update_at = tokio::time::Instant::now();
    let mut open_tools: std::collections::HashSet<String> = std::collections::HashSet::new();
    // PREVENTION, ahead of all the recovery above: never send a
    // `session/prompt` into a session that is visibly mid SELF-CONTINUED
    // turn — that prompt's reply is what the adapter drops (the verified
    // starve). Visibly busy = an open tool call, or stream traffic within
    // BUSY_RECENT, with no prompt of ours outstanding. The discipline is
    // Zed's, verified against the real adapter: `session/cancel` the
    // unowned turn, give it CANCEL_FLUSH to die and drain, then prompt.
    // This makes the interactive path starve-free; the settle layers below
    // remain for the notification race a client cannot see coming.
    const BUSY_RECENT: Duration = Duration::from_secs(3);
    const CANCEL_FLUSH: Duration = Duration::from_secs(2);
    let mut cancel_flush_deadline: Option<tokio::time::Instant> = None;
    // When our last prompt settled. Only traffic arriving past it (and past
    // the settled turn's own trailing frames) is an unowned turn: counting
    // the tail of our own turn as "busy" cancelled an idle session for every
    // prompt sent within BUSY_RECENT of the last one — and an idle-session
    // cancel is not harmless (Hermes 0.20 fails the next prompt with an
    // internal error).
    const OWN_TAIL: Duration = Duration::from_millis(500);
    let mut prompt_settled_at: Option<tokio::time::Instant> = None;
    // Messages that change the model, effort or options: the session takes a
    // change only between turns, so one sent mid-turn waits here — and the
    // messages after it in the mailbox wait behind it — until the session is
    // quiet. `released` hands the next one to the steering branch.
    let mut deferred: VecDeque<crate::SteerMessage> = VecDeque::new();
    let mut released: Option<crate::SteerMessage> = None;
    macro_rules! quiet {
        () => {
            turn.is_none()
                && cancel_flush_deadline.is_none()
                && queued_steers.is_empty()
                && refused_steers.is_empty()
                && steering_call.is_none()
                && steer_backlog.is_empty()
                && open_tools.is_empty()
                && !(last_update_at.elapsed() < BUSY_RECENT
                    && prompt_settled_at.is_none_or(|settled| last_update_at > settled + OWN_TAIL))
        };
    }
    let mut child_exit = None;
    let mut exit_drain_deadline = None;
    'main: loop {
        tokio::select! {
            _ = sign_in_prompted.cancelled() => {
                if !interrupted && !done_current {
                    done_current = true;
                    let _ = send(&event_tx, AgentEvent::Done {
                        status: DoneStatus::Errored,
                        result: None,
                        error: Some(not_signed_in(agent_name)),
                        session_id: Some(session_id.clone()),
                    }).await;
                }
                break 'main;
            },
            status = child.wait(), if child_exit.is_none() => {
                escalation_deadline = None;
                child_exit = Some(status.ok());
                child.request_group_shutdown();
                // Descendants can hold stdout open after an adapter crash.
                // Drain already-written frames, but never wait on them forever.
                exit_drain_deadline = Some(tokio::time::Instant::now() + Duration::from_millis(200));
            },
            _ = tokio::time::sleep_until(exit_drain_deadline.unwrap_or_else(tokio::time::Instant::now)),
                if exit_drain_deadline.is_some() => break 'main,

            res = async { turn.as_mut().expect("guarded by if").await }, if turn.is_some() => {
                turn = None;
                let was_promoted = std::mem::take(&mut promoted_turn);
                if res.is_err() && client.is_closed() && !was_promoted {
                    break 'main;
                }
                prompt_settled_at = Some(tokio::time::Instant::now());
                // The settled prompt's tool calls are over with it; a tool
                // still reported open would read as an unowned turn. The
                // clear waits for the incoming drain below so each drained
                // ToolResult removes its own id first — a deferred mid-turn
                // boundary must not flush ahead of a result still queued.
                starve_deadline = None;
                prompt_stall_deadline = None;
                if let Some(id) = current_prompt_id.take() {
                    completed_prompts.push_back(id);
                    while completed_prompts.len() > 32 {
                        completed_prompts.pop_front();
                    }
                }
                // Settle an in-flight `_session/steering` call BEFORE closing
                // the turn: its response rides the same stdout as the prompt
                // response, so by now it is (nearly always) already parsed —
                // the select just hadn't polled it yet. Deciding it here keeps
                // the ordering deterministic: an injection that landed in this
                // turn emits its Steered boundary now, ahead of the drained
                // tail and the Done (a Steered AFTER Done re-armed the
                // consumer with no next turn — the stranded-Working bug); a
                // rejected/unsettled call redelivers as the next turn. The
                // timeout guards the flooded-incoming edge (reader blocked on
                // a full channel never parses the response): past it the call
                // is abandoned and the steer redelivered.
                if let Some((text, mut fut)) = steering_call.take() {
                    let outcome = match tokio::time::timeout(
                        Duration::from_millis(1000),
                        &mut fut,
                    )
                    .await
                    {
                        Ok(Ok(resp)) => resp
                            .get("outcome")
                            .and_then(Value::as_str)
                            .unwrap_or("injected")
                            .to_owned(),
                        Ok(Err(_)) | Err(_) => "promptRequired".to_owned(),
                    };
                    if interrupted || stopping {
                        // Winding down; abandoned like any queued steer.
                    } else if outcome != "promptRequired" {
                        let (prev, next) = rotate(&mut assistant_message_id);
                        if !send(
                            &event_tx,
                            AgentEvent::Steered {
                                assistant_message_id: Some(prev),
                                next_assistant_message_id: Some(next),
                                message_id: None,
                            },
                        )
                        .await
                        {
                            break 'main;
                        }
                    } else {
                        queued_steers.push_back(text);
                    }
                    // Followers waiting on the settled call have no live turn
                    // to inject into anymore: boundary delivery.
                    while let Some(next_text) = steer_backlog.pop_front() {
                        queued_steers.push_back(next_text);
                    }
                }
                // Updates streamed before the prompt response are already
                // queued in stdout order — fold them into the turn before
                // closing it (responses bypass the incoming queue).
                if !drain_segment_incoming(
                    &client,
                    &mut incoming,
                    &session_id,
                    &mut subagents,
                    &event_tx,
                    &request_input,
                    &request,
                    &mut open_tools,
                    &mut assistant_message_id,
                    &mut pending_steer_boundaries,
                )
                .await
                {
                    break 'main;
                }
                // The settled prompt's tool calls are over with it; a tool
                // still reported open would read as an unowned turn.
                open_tools.clear();
                // Restore every promoted result before using the same
                // individual receipt/outcome processing as on-time responses.
                let outcomes = std::mem::take(&mut *promoted_outcomes.lock().expect("promoted outcomes lock"));
                for outcome in outcomes {
                    injected.push(Box::pin(async move { outcome }));
                }

                // Devin mid-turn prompts (`cognition.ai/midTurnPrompts`,
                // verified against CLI 3000.14.30821): each injected
                // `session/prompt` resolves with the merged turn — both
                // responses land together at its end. Give stragglers a
                // short grace to land; one still outstanding reached Devin
                // after the turn ended and runs as its own turn, so it
                // becomes the next `turn` — the merged-away turn emits no
                // Done of its own.
                if res.is_ok() && !(interrupted || stopping) {
                    for message_id in std::mem::take(&mut turn_deliveries) {
                        if !send(&event_tx, AgentEvent::DeliveryAcknowledged { message_id }).await {
                            break 'main;
                        }
                    }
                } else {
                    turn_deliveries.clear();
                }
                if interrupted || stopping {
                    injected.clear();
                    // A merged steer whose turn died interrupted leaves no
                    // boundary (same as abandoned queued steers).
                    pending_steer_boundaries.clear();
                    refused_steers.clear();
                } else {
                    // The steer merged into this turn: its deferred
                    // boundary is emitted now — ahead of the turn's close,
                    // and ahead of the late-promotion `continue` below.
                    if !flush_steer_boundaries(
                        &event_tx,
                        &mut assistant_message_id,
                        &mut pending_steer_boundaries,
                    )
                    .await
                    {
                        break 'main;
                    }
                    let grace = tokio::time::Instant::now() + Duration::from_millis(500);
                    while !injected.is_empty() {
                        match tokio::time::timeout_at(grace, injected.next()).await {
                            Ok(Some((seq, text, message_id, Err(error)))) => {
                                tracing::debug!(
                                    target: "zuse_providers::acp",
                                    "mid-turn prompt refused at turn end (redelivering): {error}"
                                );
                                // Its boundary never confirmed this steer:
                                // drop any still-pending one and hold the
                                // text for ordered redelivery after Done.
                                pending_steer_boundaries.retain(|(s, _)| *s != seq);
                                refused_steers.insert(seq, (text, message_id));
                            }
                            Ok(Some((seq, _, message_id, Ok(response)))) => {
                                settled_injections.push((seq, response));
                                if let Some(message_id) = message_id
                                    && !send(&event_tx, AgentEvent::DeliveryAcknowledged { message_id }).await {
                                    break 'main;
                                }
                            }
                            Ok(None) => {}
                            Err(_) => break,
                        }
                    }
                    if !injected.is_empty() && stop_outcome(&res, false).0 != DoneStatus::Completed {
                        // A settled primary failure cannot wait on unanswered
                        // injections. Their exact receipts remain unconfirmed
                        // so the engine can recover them when this runtime exits.
                        injected.clear();
                    }
                    if !injected.is_empty() {
                        let pending = std::mem::take(&mut injected);
                        let outcomes = promoted_outcomes.clone();
                        promoted_turn = true;
                        turn = Some(Box::pin(async move {
                            let mut pending = pending;
                            while let Some(outcome) = pending.next().await {
                                outcomes.lock().expect("promoted outcomes lock").push(outcome);
                            }
                            // Keep the original response. Individual RPC outcomes
                            // are processed through the same settlement path below.
                            res
                        }));
                        done_current = false;
                        prompt_seq += 1;
                        last_update_at = tokio::time::Instant::now();
                        continue 'main;
                    }
                }
                let (status, mut error, usage) = merged_prompt_outcome(
                    &res, std::mem::take(&mut settled_injections), interrupted || stopping,
                );
                // A sidekick chip opened this turn settles before the
                // turn's untagged Done (Devin Fusion; empty for every
                // other observer).
                for ev in subagents.turn_settled(status) {
                    if !send(&event_tx, ev).await {
                        break 'main;
                    }
                }
                let (prev, _next) = rotate(&mut assistant_message_id);
                if !send(
                    &event_tx,
                    AgentEvent::AssistantMessageCompleted { assistant_message_id: prev },
                )
                .await
                {
                    break 'main;
                }
                // Per-turn token usage, when the adapter settles the prompt
                // with it (claude-agent-acp and codex-acp both do).
                if let Some(usage) = usage
                    && !send(&event_tx, usage).await
                {
                    break 'main;
                }
                // A steer preempted this turn: the session lives on and the
                // steers continue it below, so there is no turn end to report.
                let stopped = std::mem::take(&mut stopping);
                let preempted = std::mem::take(&mut preempt_sent)
                    && !interrupted
                    && !stopped
                    && res.is_ok()
                    && (!queued_steers.is_empty() || !refused_steers.is_empty());
                preempt_pending = false;
                if !preempted {
                    if !interrupted
                        && auth_method.is_some()
                        && res.as_ref().is_err_and(is_auth_required)
                    {
                        error = Some(not_signed_in(agent_name));
                    }
                    done_current = true;
                    if interrupted {
                        done_after_interrupt = true;
                    }
                    if !send(
                        &event_tx,
                        AgentEvent::Done {
                            status,
                            result: None,
                            error,
                            session_id: Some(session_id.clone()),
                        },
                    )
                    .await
                    {
                        break 'main;
                    }
                    if interrupted || (res.is_err() && !stopped) {
                        break 'main;
                    }
                }
                if input_eof {
                    break 'main;
                }
                // Persistent session: steers become the next prompt — all
                // of them at once. Refused mid-turn injections go first, in
                // admission order, each split provisionally and confirmed
                // on its prompt response; queued steers use the oldest-entry
                // confirmation. Otherwise stay alive for the mailbox — the
                // caller owns teardown (mirrors the codex harness).
                if !queued_steers.is_empty() || !refused_steers.is_empty() {
                    let mut texts =
                        Vec::with_capacity(queued_steers.len() + refused_steers.len() + 1);
                    if preempted && resend_unstarted && progress_seq != prompt_seq {
                        texts.push(std::mem::take(&mut current_prompt_text));
                    }
                    for (_seq, (text, message_id)) in std::mem::take(&mut refused_steers) {
                        turn_deliveries.extend(message_id.iter().cloned());
                        let (prev, next) = rotate(&mut assistant_message_id);
                        if !send(
                            &event_tx,
                            AgentEvent::SteerBoundary {
                                assistant_message_id: Some(prev),
                                next_assistant_message_id: Some(next),
                                message_id,
                            },
                        )
                        .await
                        {
                            break 'main;
                        }
                        texts.push(text);
                    }
                    while let Some(text) = queued_steers.pop_front() {
                        let (prev, next) = rotate(&mut assistant_message_id);
                        if !send(
                            &event_tx,
                            AgentEvent::Steered {
                                assistant_message_id: Some(prev),
                                next_assistant_message_id: Some(next),
                                message_id: None,
                            },
                        )
                        .await
                        {
                            break 'main;
                        }
                        texts.push(text);
                    }
                    done_current = false;
                    open_tools.clear();
                    last_update_at = tokio::time::Instant::now();
                    prompt_seq += 1;
                    current_prompt_id =
                        prompt_complete_extension.then(|| format!("zuse-p{prompt_seq}"));
                    prompt_stall_deadline =
                        prompt_stall.map(|d| tokio::time::Instant::now() + d);
                    current_prompt_text = texts.join("\n\n");
                    turn = Some(prompt_turn(
                        client.clone(),
                        session_id.clone(),
                        current_prompt_text.clone(),
                        current_prompt_id.clone(),
                    ));
                } else if !steering_open {
                    break 'main;
                }
            },

            inc = incoming.recv(), if !input_eof => match inc {
                Some(Incoming::Notification { method, params }) => {
                    if params.get("sessionId").and_then(Value::as_str).is_some_and(|id| id != session_id) {
                        continue;
                    }
                    last_update_at = tokio::time::Instant::now();
                    // Wire traffic is a sign of life for the prompt-stall
                    // watchdog — EXCEPT session boilerplate: opencode emits
                    // available_commands_update right after session/new on
                    // every session, including ones whose provider is down
                    // (where it then retries the provider stream forever
                    // with nothing further on the wire — verified live,
                    // 1.18.18). One such frame must not disarm the watchdog
                    // for the whole turn; only turn progress counts.
                    let boilerplate = method == "session/update"
                        && matches!(
                            params
                                .get("update")
                                .and_then(|u| u.get("sessionUpdate"))
                                .and_then(Value::as_str),
                            Some("available_commands_update")
                                | Some("config_option_update")
                                | Some("current_mode_update")
                        );
                    if !boilerplate {
                        prompt_stall_deadline = None;
                    }
                    if method == "session/update" {
                        match params
                            .get("update")
                            .and_then(|u| u.get("sessionUpdate"))
                            .and_then(Value::as_str)
                        {
                            Some("agent_message_chunk")
                            | Some("agent_thought_chunk")
                            | Some("tool_call")
                            | Some("tool_call_update")
                            | Some("plan") => progress_seq = prompt_seq,
                            _ => {}
                        }
                    }
                    // `_x.ai/session/prompt_complete` — the AUTHORITATIVE
                    // turn end for agents advertising it (grok): the
                    // `session/prompt` RPC can hang after the turn really
                    // finished. Settle through the SAME response arm by
                    // swapping the in-flight future for the synthesized
                    // response; the abandoned RPC future drains in the
                    // background and its late result is discarded. Guards:
                    // session match, an outstanding prompt, and an exact
                    // prompt-id match (a stale replay of an already-settled
                    // prompt must never settle a newer turn; grok echoes the
                    // `_meta.promptId` we mint — verified live, 1.0.4).
                    if prompt_complete_extension
                        && method == "_x.ai/session/prompt_complete"
                        && !interrupted
                        && turn.is_some()
                        && params.get("sessionId").and_then(Value::as_str)
                            == Some(session_id.as_str())
                    {
                        let pid = params
                            .get("promptId")
                            .and_then(Value::as_str)
                            .map(str::to_owned);
                        let stale = pid.as_deref().is_some_and(|p| {
                            completed_prompts.iter().any(|c| c == p)
                        }) || (pid.is_some() && pid != current_prompt_id);
                        if !stale {
                            let stop = params
                                .get("stopReason")
                                .and_then(Value::as_str)
                                .unwrap_or("end_turn")
                                .to_owned();
                            if let Some(old) = turn.take() {
                                tokio::spawn(async move {
                                    let _ = old.await;
                                });
                            }
                            turn = Some(Box::pin(async move {
                                Ok(json!({ "stopReason": stop }))
                            }));
                        }
                    }
                    // Other notifications (other sessions, agent noise) are
                    // tolerated by design.
                    let events =
                        session_update_events(&method, &params, &session_id, &mut subagents);
                    for ev in events {
                        track_open_tools(&ev, &mut open_tools);
                        if !send(&event_tx, ev).await {
                            break 'main;
                        }
                    }
                    // A waiting steer preempts once no tool is open and the
                    // agent is generating again.
                    if preempt_pending
                        && !preempt_sent
                        && turn.is_some()
                        && open_tools.is_empty()
                    {
                        client.notify("session/cancel", Some(json!({ "sessionId": session_id })));
                        preempt_sent = true;
                    }
                    // A mid-turn steer's `Steered` boundary was deferred
                    // while lead tools were open; it lands now that they
                    // are idle (a synthesized sidekick chip does not count).
                    if !pending_steer_boundaries.is_empty()
                        && !lead_tools_open(&open_tools)
                        && !flush_steer_boundaries(
                            &event_tx,
                            &mut assistant_message_id,
                            &mut pending_steer_boundaries,
                        )
                        .await
                    {
                        break 'main;
                    }
                }
                Some(Incoming::Request { id, method, params }) => {
                    prompt_stall_deadline = None;
                    for ev in handle_server_request_live(
                        &client,
                        id,
                        &method,
                        &params,
                        &request_input,
                        &session_id,
                        &request,
                    ) {
                        if !send(&event_tx, ev).await {
                            break 'main;
                        }
                    }
                }
                Some(Incoming::Eof) | None => {
                    // The turn ends via a request RESPONSE, which races EOF
                    // through a different channel than notifications: an agent
                    // exiting right after its final response must read as a
                    // clean finish, not a crash. The response (if any) is
                    // already resolved by the reader before it sends Eof.
                    // Only a RESOLVED response is a clean finish; a request
                    // failed by the reader's EOF cleanup falls through to the
                    // crash-message bookkeeping below (stderr tail intact).
                    // A promoted batch holds its already-resolved primary
                    // response, including a real RPC error; settle that too.
                    if let Some(mut fut) = turn.take()
                        && let Ok(res) =
                            tokio::time::timeout(Duration::from_millis(50), &mut fut).await
                        && (res.is_ok() || promoted_turn)
                    {
                        // Process the exact same receipts, promoted outcomes,
                        // usage and terminal status as a response winning select.
                        input_eof = true;
                        turn = Some(Box::pin(async move { res }));
                        continue 'main;
                    }
                    break 'main;
                }
            },

            res = async { steering_call.as_mut().expect("guarded by if").1.as_mut().await },
                if steering_call.is_some() =>
            {
                let (text, _) = steering_call.take().expect("guarded by if");
                let outcome = match &res {
                    Ok(resp) => resp
                        .get("outcome")
                        .and_then(Value::as_str)
                        .unwrap_or("injected")
                        .to_owned(),
                    Err(e) => {
                        tracing::debug!(
                            target: "zuse_providers::acp",
                            "_session/steering failed (redelivering): {e}"
                        );
                        // Failed calls redeliver like a lost turn-end race.
                        "promptRequired".to_owned()
                    }
                };
                if interrupted || stopping {
                    // The run is winding down, or its turn stopping: the
                    // steer is abandoned like any queued steer.
                } else if outcome != "promptRequired" {
                    // Injected into a live turn → a Steered boundary. But if
                    // the turn ended while the call was in flight, the
                    // injection was consumed by THAT turn — its output
                    // already streamed and the turn's Done already closed the
                    // segment. Emitting Steered after that Done re-armed the
                    // consumer (parked session → Working) with no next turn
                    // and no Done ever coming — the stranded-Working /
                    // eternal-timer bug. Post-turn: nothing left to do.
                    if turn.is_some() {
                        // The injection proves the turn is LIVE: any settle
                        // deadline armed by an earlier noRunningTurn reply
                        // is no longer valid.
                        starve_deadline = None;
                        // Pre-injection updates can still sit in `incoming`
                        // (responses bypass that queue): drain them into the
                        // CURRENT segment first, or text the agent streamed
                        // before the injection landed folds after the split —
                        // the transcript attributes it to the reply-to-steer.
                        if !drain_segment_incoming(
                            &client,
                            &mut incoming,
                            &session_id,
                            &mut subagents,
                            &event_tx,
                            &request_input,
                            &request,
                            &mut open_tools,
                            &mut assistant_message_id,
                            &mut pending_steer_boundaries,
                        )
                        .await
                        {
                            break 'main;
                        }
                        let (prev, next) = rotate(&mut assistant_message_id);
                        if !send(
                            &event_tx,
                            AgentEvent::Steered {
                                assistant_message_id: Some(prev),
                                next_assistant_message_id: Some(next),
                                message_id: None,
                            },
                        )
                        .await
                        {
                            break 'main;
                        }
                    }
                } else if turn.is_some() {
                    // Raced the turn end: redeliver at the boundary the
                    // loop is about to hit. `noRunningTurn` is stronger —
                    // the adapter says nothing is running while our prompt
                    // is still outstanding: the starved-turn signature. Arm
                    // the grace deadline; if the prompt's response does not
                    // land first, the recovery arm below settles the dead
                    // turn and promotes this steer.
                    if res
                        .as_ref()
                        .ok()
                        .and_then(|r| r.get("reason"))
                        .and_then(Value::as_str)
                        == Some("noRunningTurn")
                    {
                        tracing::warn!(
                            target: "zuse_providers::acp",
                            "steering answered noRunningTurn with a prompt \
                             outstanding; arming starved-turn recovery"
                        );
                        starve_deadline =
                            Some(tokio::time::Instant::now() + STARVE_GRACE);
                    }
                    queued_steers.push_back(text);
                } else {
                    // The turn ended while the call was in flight and its
                    // boundary already passed — the steer becomes the next
                    // turn directly.
                    let (prev, next) = rotate(&mut assistant_message_id);
                    if !send(
                        &event_tx,
                        AgentEvent::Steered {
                            assistant_message_id: Some(prev),
                            next_assistant_message_id: Some(next),
                            message_id: None,
                        },
                    )
                    .await
                    {
                        break 'main;
                    }
                    done_current = false;
                    open_tools.clear();
                    last_update_at = tokio::time::Instant::now();
                    prompt_seq += 1;
                    current_prompt_id =
                        prompt_complete_extension.then(|| format!("zuse-p{prompt_seq}"));
                    prompt_stall_deadline =
                        prompt_stall.map(|d| tokio::time::Instant::now() + d);
                    current_prompt_text = text.clone();
                    turn = Some(prompt_turn(
                        client.clone(),
                        session_id.clone(),
                        text,
                        current_prompt_id.clone(),
                    ));
                }
                while let Some(next_text) = steer_backlog.pop_front() {
                    if turn.is_some() && !interrupted {
                        let fut = steering_call_future(&client, &session_id, &next_text);
                        steering_call = Some((next_text, fut));
                        break;
                    }
                    // No live turn to inject into: boundary delivery.
                    queued_steers.push_back(next_text);
                }
            },

            // Devin mid-turn prompt responses: `Ok` means the steer merged
            // into the running turn (nothing to do); `Err` means the agent
            // refused it — hold it for ordered redelivery at the turn
            // boundary unless the run is winding down. Neither a pending
            // nor an already emitted provisional split confirms delivery.
            res = async { injected.next().await }, if !injected.is_empty() => {
                match res {
                    Some((seq, text, message_id, Err(error))) => {
                        tracing::debug!(
                            target: "zuse_providers::acp",
                            "mid-turn prompt refused (redelivering): {error}"
                        );
                        if !(interrupted || stopping) {
                            pending_steer_boundaries.retain(|(s, _)| *s != seq);
                            refused_steers.insert(seq, (text, message_id));
                        }
                    }
                    Some((seq, _, message_id, Ok(response))) if !(interrupted || stopping) => {
                        settled_injections.push((seq, response));
                        if let Some(message_id) = message_id
                            && !send(&event_tx, AgentEvent::DeliveryAcknowledged { message_id }).await {
                            break 'main;
                        }
                    }
                    Some((_, _, _, Ok(_))) | None => {}
                }
            },

            // Busy-session cancel flushed (see BUSY_RECENT/CANCEL_FLUSH
            // above): the unowned self-continued turn had its cancel and a
            // drain window; the queued steer becomes a fresh prompt on a
            // now-idle agent.
            _ = tokio::time::sleep_until(
                cancel_flush_deadline.unwrap_or_else(tokio::time::Instant::now)
            ), if cancel_flush_deadline.is_some() && !interrupted => {
                cancel_flush_deadline = None;
                // Refused mid-turn injections promote ahead of queued
                // steers, each confirming its own ledger entry.
                let promoted = if turn.is_none() {
                    refused_steers
                        .pop_first()
                        .map(|(_seq, (text, message_id))| (text, message_id))
                        .or_else(|| queued_steers.pop_front().map(|text| (text, None)))
                } else {
                    None
                };
                if let Some((text, steer_message_id)) = promoted {
                    let (prev, next) = rotate(&mut assistant_message_id);
                    let boundary = if let Some(message_id) = steer_message_id {
                        turn_deliveries.push(message_id.clone());
                        AgentEvent::SteerBoundary {
                            assistant_message_id: Some(prev), next_assistant_message_id: Some(next),
                            message_id: Some(message_id),
                        }
                    } else {
                        AgentEvent::Steered {
                            assistant_message_id: Some(prev), next_assistant_message_id: Some(next),
                            message_id: None,
                        }
                    };
                    if !send(&event_tx, boundary)
                    .await
                    {
                        break 'main;
                    }
                    done_current = false;
                    open_tools.clear();
                    last_update_at = tokio::time::Instant::now();
                    prompt_seq += 1;
                    current_prompt_id =
                        prompt_complete_extension.then(|| format!("zuse-p{prompt_seq}"));
                    prompt_stall_deadline =
                        prompt_stall.map(|d| tokio::time::Instant::now() + d);
                    current_prompt_text = text.clone();
                    turn = Some(prompt_turn(
                        client.clone(),
                        session_id.clone(),
                        text,
                        current_prompt_id.clone(),
                    ));
                } else if turn.is_none() && !steering_open && refused_steers.is_empty() {
                    // Mailbox closed while the flush waited: nothing left.
                    break 'main;
                }
            },

            // Explicit noRunningTurn from the steering extension proves
            // the adapter has no running turn. After a grace for its racing
            // response, recover the stranded prompt. Silence, tool results,
            // and usage updates must never arm this recovery.
            _ = tokio::time::sleep_until(
                starve_deadline.unwrap_or_else(tokio::time::Instant::now)
            ), if starve_deadline.is_some() && turn.is_some() && !interrupted => {
                starve_deadline = None;
                tracing::warn!(
                    target: "zuse_providers::acp",
                    "prompt response missing past turn-end evidence; settling \
                     the dead turn (and promoting any queued steer)"
                );
                // Drop the dead future: a response that somehow arrives later
                // resolves a closed channel harmlessly.
                turn = None;
                let settle_status = if std::mem::take(&mut stopping) {
                    DoneStatus::Interrupted
                } else {
                    DoneStatus::Completed
                };
                // A sidekick chip opened this turn settles before its Done.
                for ev in subagents.turn_settled(settle_status) {
                    if !send(&event_tx, ev).await {
                        break 'main;
                    }
                }
                let (prev, _next) = rotate(&mut assistant_message_id);
                if !send(
                    &event_tx,
                    AgentEvent::AssistantMessageCompleted { assistant_message_id: prev },
                )
                .await
                {
                    break 'main;
                }
                done_current = true;
                if !send(
                    &event_tx,
                    AgentEvent::Done {
                        status: settle_status,
                        result: None,
                        error: None,
                        session_id: Some(session_id.clone()),
                    },
                )
                .await
                {
                    break 'main;
                }
                // Refused mid-turn injections were admitted first: they
                // promote ahead of queued steers, each confirming its own
                // ledger entry.
                let promoted = refused_steers
                    .pop_first()
                    .map(|(_seq, (text, message_id))| (text, message_id))
                    .or_else(|| queued_steers.pop_front().map(|text| (text, None)));
                if let Some((text, steer_message_id)) = promoted {
                    let (prev, next) = rotate(&mut assistant_message_id);
                    let boundary = if let Some(message_id) = steer_message_id {
                        turn_deliveries.push(message_id.clone());
                        AgentEvent::SteerBoundary {
                            assistant_message_id: Some(prev), next_assistant_message_id: Some(next),
                            message_id: Some(message_id),
                        }
                    } else {
                        AgentEvent::Steered {
                            assistant_message_id: Some(prev), next_assistant_message_id: Some(next),
                            message_id: None,
                        }
                    };
                    if !send(&event_tx, boundary)
                    .await
                    {
                        break 'main;
                    }
                    done_current = false;
                    open_tools.clear();
                    last_update_at = tokio::time::Instant::now();
                    prompt_seq += 1;
                    current_prompt_id =
                        prompt_complete_extension.then(|| format!("zuse-p{prompt_seq}"));
                    prompt_stall_deadline =
                        prompt_stall.map(|d| tokio::time::Instant::now() + d);
                    current_prompt_text = text.clone();
                    turn = Some(prompt_turn(
                        client.clone(),
                        session_id.clone(),
                        text,
                        current_prompt_id.clone(),
                    ));
                } else if !steering_open && refused_steers.is_empty() {
                    // Mirror the normal turn-settled exit: mailbox closed
                    // and nothing left to run — the session is over.
                    break 'main;
                }
            },

            _ = tokio::time::sleep(Duration::from_millis(100)),
                if released.is_none() && !deferred.is_empty() && !interrupted && quiet!() =>
            {
                released = deferred.pop_front();
            },

            steer = async {
                match released.take() {
                    Some(msg) => Some(msg),
                    None => crate::receive_steer(&mut steering, &turn_control).await,
                }
            }, if (released.is_some() || (steering_open && deferred.is_empty())) && !interrupted => match steer {
                Some(msg) => {
                    if crate::cancelled_steer(&msg, &turn_control) { continue 'main; }
                    if quiet!() && let Some(credentials) = &live_credentials {
                        let validation = tokio::select! { biased;
                            _ = interrupt.cancelled() => break 'main,
                            result = credentials.validate() => result,
                        };
                        if let Err(error) = validation {
                            let _ = event_tx.send(Err(error)).await;
                            break 'main;
                        }
                    }
                    if msg.config.is_some() && !quiet!() {
                        deferred.push_back(msg);
                        continue 'main;
                    }
                    if let Some(next) = msg.config.as_deref() {
                        let selection = match (&devin_catalog, next.model.as_deref()) {
                            (Some(devin), Some(model)) => {
                                devin.selection(model, &next.model_options).await
                            }
                            _ => None,
                        };
                        match select_session_config(
                            &client,
                            &mut incoming,
                            rules,
                            &session_id,
                            session_options.clone(),
                            next,
                            selection,
                        )
                        .await
                        {
                            Ok(options) => {
                                session_options = options;
                                request.model = next.model.clone();
                                request.reasoning = next.reasoning;
                                request.model_options = next.model_options.clone();
                            }
                            Err(e) => {
                                // The message cannot run as it was sent.
                                let (prev, next) = rotate(&mut assistant_message_id);
                                let message = e.to_string();
                                done_current = true;
                                if !send(&event_tx, AgentEvent::Steered {
                                    assistant_message_id: Some(prev),
                                    next_assistant_message_id: Some(next),
                                    message_id: None,
                                }).await
                                    || !send(&event_tx, AgentEvent::Error { message: message.clone() }).await
                                    || !send(&event_tx, AgentEvent::Done {
                                        status: DoneStatus::Errored,
                                        result: None,
                                        error: Some(message),
                                        session_id: Some(session_id.clone()),
                                    }).await
                                {
                                    break 'main;
                                }
                                continue 'main;
                            }
                        }
                    }
                    // Same transform as the initial prompt: Claude's
                    // Ultrathink prefix rides every steer too.
                    let text = prompt_transform(request.reasoning, &msg.prompt);
                    if turn.is_none() && cancel_flush_deadline.is_some() {
                        // A busy-session cancel is already in flight: this
                        // steer lines up behind it and dispatches at flush.
                        queued_steers.push_back(text);
                    } else if turn.is_none()
                        && (!open_tools.is_empty()
                            || (last_update_at.elapsed() < BUSY_RECENT
                                && prompt_settled_at
                                    .is_none_or(|settled| last_update_at > settled + OWN_TAIL)))
                    {
                        // Mid self-continued turn (see BUSY_RECENT above):
                        // cancel it rather than prompt into the starve.
                        //
                        tracing::info!(
                            target: "zuse_providers::acp",
                            "steer into a self-continuing session; cancelling \
                             the unowned turn before prompting"
                        );
                        client.notify(
                            "session/cancel",
                            Some(json!({ "sessionId": session_id })),
                        );
                        queued_steers.push_back(text);
                        cancel_flush_deadline =
                            Some(tokio::time::Instant::now() + CANCEL_FLUSH);
                    } else if turn.is_none() {
                        // Idle between turns: a steer is simply the next turn.
                        let (prev, next) = rotate(&mut assistant_message_id);
                        if !send(
                            &event_tx,
                            AgentEvent::Steered {
                                assistant_message_id: Some(prev),
                                next_assistant_message_id: Some(next),
                                message_id: msg.message_id.clone(),
                            },
                        )
                        .await
                        {
                            break 'main;
                        }
                        done_current = false;
                        open_tools.clear();
                        last_update_at = tokio::time::Instant::now();
                        prompt_seq += 1;
                    current_prompt_id =
                        prompt_complete_extension.then(|| format!("zuse-p{prompt_seq}"));
                    prompt_stall_deadline =
                        prompt_stall.map(|d| tokio::time::Instant::now() + d);
                    current_prompt_text = text.clone();
                    turn = Some(prompt_turn(
                        client.clone(),
                        session_id.clone(),
                        text,
                        current_prompt_id.clone(),
                    ));
                    } else if mid_turn {
                        // Devin merges a mid-turn `session/prompt` into the
                        // running turn (verified against CLI
                        // 3000.14.30821): no cancel, no preempt — the prompt
                        // writes immediately and its response resolves with
                        // the merged turn. Drain queued updates first so
                        // pre-injection output lands in the current
                        // segment, then send.
                        if !drain_segment_incoming(
                            &client,
                            &mut incoming,
                            &session_id,
                            &mut subagents,
                            &event_tx,
                            &request_input,
                            &request,
                            &mut open_tools,
                            &mut assistant_message_id,
                            &mut pending_steer_boundaries,
                        )
                        .await
                        {
                            break 'main;
                        }
                        steer_seq += 1;
                        let seq = steer_seq;
                        let message_id = msg.message_id.clone();
                        let fut =
                            prompt_turn(client.clone(), session_id.clone(), text.clone(), None);
                        injected.push(Box::pin({
                            let message_id = message_id.clone();
                            async move {
                                let res = fut.await;
                                (seq, text, message_id, res)
                            }
                        }));
                        // Devin applies the injected prompt at the lead's
                        // next model call — after its in-flight tools
                        // return — so the `Steered` boundary waits for the
                        // lead's tools to go idle: emitting it now would
                        // strand the running tool's ToolResult in the
                        // post-steer segment (the engine drops stale tool
                        // echoes and the pre-steer chip would never
                        // resolve). Flush now only when nothing is open.
                        pending_steer_boundaries.push_back((seq, message_id));
                        if !lead_tools_open(&open_tools)
                            && !flush_steer_boundaries(
                                &event_tx,
                                &mut assistant_message_id,
                                &mut pending_steer_boundaries,
                            )
                            .await
                        {
                            break 'main;
                        }
                    } else if steer_ext {
                        // Mid-turn injection via the `_session/steering`
                        // extension: start the call, resolved by its own
                        // select branch. One call in flight at a time;
                        // followers wait in the backlog.
                        if steering_call.is_some() {
                            steer_backlog.push_back(text);
                        } else {
                            let fut = steering_call_future(&client, &session_id, &text);
                            steering_call = Some((text, fut));
                        }
                    } else {
                        // No extension: preempt the generation and continue
                        // the turn with this steer (see `preempt_pending`).
                        queued_steers.push_back(text);
                        preempt_pending = preempt_steers;
                        if preempt_pending
                            && !preempt_sent
                            && open_tools.is_empty()
                        {
                            client.notify(
                                "session/cancel",
                                Some(json!({ "sessionId": session_id })),
                            );
                            preempt_sent = true;
                        }
                    }
                }
                None => {
                    steering_open = false;
                    if turn.is_none() && queued_steers.is_empty() && refused_steers.is_empty() {
                        break 'main;
                    }
                }
            },

            // End the prompt in flight, not the agent: `session/cancel`
            // settles it `cancelled` and the session takes the next prompt
            // (background work the agent holds keeps running). Steers still
            // waiting for this turn's end go with it.
            _ = turn_control.stop_requested(), if !interrupted => {
                queued_steers.clear();
                refused_steers.clear();
                steer_backlog.clear();
                // A steer still in flight goes with the turn too: its answer
                // (promptRequired, once the turn is cancelled) would queue it
                // again and run the cancelled message after all.
                steering_call = None;
                deferred.clear();
                released = None;
                preempt_pending = false;
                if turn.is_some() {
                    stopping = true;
                    pending_steer_boundaries.clear();
                    if !preempt_sent {
                        client.notify("session/cancel", Some(json!({ "sessionId": session_id })));
                    }
                } else {
                    // Between turns: nothing to cancel. Settle the stop so the
                    // host sees the turn over. A mid-turn steer's deferred
                    // boundary is abandoned like queued steers.
                    done_current = true;
                    pending_steer_boundaries.clear();
                    for ev in subagents.turn_settled(DoneStatus::Interrupted) {
                        if !send(&event_tx, ev).await {
                            break 'main;
                        }
                    }
                    if !send(&event_tx, AgentEvent::Done {
                        status: DoneStatus::Interrupted,
                        result: None,
                        error: None,
                        session_id: Some(session_id.clone()),
                    }).await {
                        break 'main;
                    }
                }
            },

            _ = interrupt.cancelled(), if !interrupt_sent => {
                interrupt_sent = true;
                interrupted = true;
                pending_steer_boundaries.clear();
                if turn.is_some() {
                    client.notify("session/cancel", Some(json!({ "sessionId": session_id })));
                    // Escalate if the agent doesn't wind down (stopReason
                    // "cancelled") within the grace periods.
                    if let Some(pid) = crate::process::signal_target(&child) {
                        escalation_target = Some(pid);
                        escalation_deadline = Some(tokio::time::Instant::now() + interrupt_grace);
                    }
                } else {
                    // Idle between turns: nothing to cancel — the terminal
                    // bookkeeping below still guarantees Done { Interrupted }.
                    break 'main;
                }
            },

            // Prompt-stall watchdog: a prompt was sent and NOTHING has come
            // back on the wire at all — no queue bookkeeping, no updates, no
            // requests. Healthy grok acknowledges within milliseconds; total
            // silence past the bound is a wedged agent (stale shared leader,
            // launch-time update check). Surface a visible error instead of
            // indefinite Working.
            _ = tokio::time::sleep_until(
                prompt_stall_deadline.unwrap_or_else(tokio::time::Instant::now),
            ), if prompt_stall_deadline.is_some() && turn.is_some() && !interrupted => {
                let _ = send(
                    &event_tx,
                    AgentEvent::Error {
                        message: format!(
                            "{agent_name} did not respond to the prompt at all \
                             (no wire activity for {}s). {}",
                            prompt_stall.map(|d| d.as_secs()).unwrap_or(0),
                            stall_hint,
                        ),
                    },
                )
                .await;
                done_current = true;
                let _ = send(
                    &event_tx,
                    AgentEvent::Done {
                        status: DoneStatus::Errored,
                        result: None,
                        error: Some(format!(
                            "{agent_name} is unresponsive — the run was closed."
                        )),
                        session_id: Some(session_id.clone()),
                    },
                )
                .await;
                break 'main;
            },

            // Keep escalation in the owner task: it cannot outlive child.wait()
            // or signal a pid after the child has been reaped.
            _ = tokio::time::sleep_until(escalation_deadline.unwrap_or_else(tokio::time::Instant::now)),
                if escalation_deadline.is_some() => {
                // Once signal escalation starts, a late prompt response no longer
                // owns this turn (including any usage attached to that response).
                turn = None;
                if let Some(target) = &escalation_target {
                    send_signal(target, escalation_signal);
                }
                escalation_deadline = match escalation_signal {
                    Signal::Term => {
                        escalation_signal = Signal::Kill;
                        Some(tokio::time::Instant::now() + kill_grace)
                    }
                    Signal::Kill => None,
                };
            },

            _ = event_tx.closed() => break 'main,
        }
    }

    // A vanished Devin process cannot send subagent_completed. Settle every
    // open nested transcript before the parent's terminal Done.
    let subagent_status = if interrupted {
        DoneStatus::Interrupted
    } else {
        DoneStatus::Errored
    };
    for event in subagents.finish_open(subagent_status) {
        if !send(&event_tx, event).await {
            break;
        }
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
                    session_id: Some(session_id.clone()),
                }))
                .await;
        } else if !interrupted && !done_current {
            // A child killed mid-turn must not read as a silent success.
            let status = match child_exit {
                Some(status) => status,
                None => tokio::time::timeout(Duration::from_millis(200), child.wait())
                    .await
                    .ok()
                    .and_then(Result::ok),
            };
            child.request_group_shutdown();
            stderr_tail.wait_closed().await;
            let _ = event_tx
                .send(Ok(AgentEvent::Done {
                    status: DoneStatus::Errored,
                    result: None,
                    error: Some(crate::crash_message(agent_name, status, &stderr_tail)),
                    session_id: Some(session_id.clone()),
                }))
                .await;
        }
    }

    child.shutdown(kill_grace).await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merged_outcomes_prioritize_failure_and_break_ties_by_admission() {
        let primary = Ok(json!({"stopReason": "end_turn"}));
        let responses = vec![
            (1, json!({"stopReason": "refusal"})),
            (2, json!({"stopReason": "error"})),
            (3, json!({"stopReason": "cancelled"})),
            (4, json!({"stopReason": "end_turn"})),
        ];
        for values in [responses.clone(), responses.into_iter().rev().collect()] {
            let (status, error, _) = merged_prompt_outcome(&primary, values, false);
            assert_eq!(status, DoneStatus::Errored);
            assert_eq!(error.as_deref(), Some("The agent refused to continue."));
        }
        let (status, error, _) =
            merged_prompt_outcome(&Ok(json!({"stopReason": "error"})), vec![], true);
        assert_eq!((status, error), (DoneStatus::Interrupted, None));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn brokered_grok_credentials_reach_the_real_child_and_authenticate_before_session_creation()
     {
        use crate::credentials::{ChildEnvironment, CredentialResolver};
        use std::os::unix::fs::PermissionsExt;
        struct Resolver;
        #[async_trait]
        impl CredentialResolver for Resolver {
            async fn environment(&self) -> Result<ChildEnvironment, HarnessError> {
                Ok(ChildEnvironment::new(
                    "GROK_AUTH_PROVIDER_COMMAND",
                    zeroize::Zeroizing::new("exec /test/helper".into()),
                )
                .and(
                    "ZUSE_GROK_AUTH_SOCKET",
                    zeroize::Zeroizing::new("/private/test/socket".into()),
                )
                .and("BROWSER", zeroize::Zeroizing::new("/bin/false".into())))
            }
        }
        let directory = tempfile::tempdir().unwrap();
        let script = directory.path().join("grok");
        std::fs::write(
            &script,
            r#"#!/usr/bin/env python3
import os,sys,json
assert os.environ.get('GROK_AUTH_PROVIDER_COMMAND')=='exec /test/helper'
assert os.environ.get('ZUSE_GROK_AUTH_SOCKET')=='/private/test/socket'
assert not os.environ.get('XAI_API_KEY')
assert os.environ.get('BROWSER')=='/bin/false'
authenticated=False
for line in sys.stdin:
    request=json.loads(line)
    if request['method']=='initialize': result={'authMethods':[{'id':'grok.com'}]}
    elif request['method']=='authenticate':
        assert request['params']=={'methodId':'grok.com','_meta':{'headless':True}}
        authenticated=True
        result={}
    elif request['method']=='session/new':
        assert authenticated
        result={'sessionId':'fixture-session'}
    else: raise RuntimeError('unexpected request')
    print(json.dumps({'jsonrpc':'2.0','id':request['id'],'result':result}),flush=True)
"#,
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let harness = AcpHarness::grok()
            .with_executable(script)
            .with_credentials(std::sync::Arc::new(Resolver));
        let (_scratch, mut child, _stderr, prompted, external, _live_credentials) =
            harness.spawn_agent(None, false, &[], None).await.unwrap();
        assert!(external);
        let (client, _incoming) = client_with_sign_in_prompt(
            child.stdin.take().unwrap(),
            child.stdout.take().unwrap(),
            HarnessId::Grok,
            &prompted,
        );
        let init = client
            .request("initialize", initialize_params(HarnessId::Grok))
            .await
            .unwrap();
        authenticate_external(&client, &init, external)
            .await
            .unwrap();
        let session = client
            .request(
                "session/new",
                json!({"cwd":directory.path(),"mcpServers":[]}),
            )
            .await
            .unwrap();
        assert_eq!(session["sessionId"], "fixture-session");
        child.shutdown(Duration::from_millis(20)).await;
    }

    #[test]
    fn saved_approval_keys_bind_tool_kind_and_complete_inputs() {
        let call = json!({"toolCallId":"first", "title":"Apply change", "kind":"edit", "rawInput":{"path":"file.rs"}, "locations":[{"path":"file.rs"}]});
        let first = permission_rule_input(&call);
        let mut repeated = call.clone();
        repeated["toolCallId"] = json!("second");
        assert_eq!(first, permission_rule_input(&repeated));
        repeated["kind"] = json!("delete");
        assert_ne!(first, permission_rule_input(&repeated));
        assert_eq!(first["locations"], call["locations"]);
        assert_eq!(first["rawInput"], call["rawInput"]);
    }

    #[test]
    fn unix_browser_suppression_falls_back_to_zuses_noop_mode() {
        let present = std::env::current_exe().unwrap();
        assert_eq!(
            unix_noop_browser(&[Path::new("/missing/true"), &present], None).unwrap(),
            format!("{} %s", present.display())
        );
        let missing = [
            Path::new("/missing/usr/bin/true"),
            Path::new("/missing/bin/true"),
        ];
        assert_eq!(
            unix_noop_browser(&missing, Some(Path::new("/opt/My Apps/zuse"))).unwrap(),
            "'/opt/My Apps/zuse' --noop-browser %s"
        );
        for path in ["/opt/a:b/zuse", "/opt/it's/zuse", "/opt/100%s/zuse"] {
            assert!(
                unix_noop_browser(&missing, Some(Path::new(path))).is_err(),
                "{path}"
            );
        }
        assert!(unix_noop_browser(&missing, None).is_err());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn signed_release_must_report_the_registry_version() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let server = dir.path().join("agy_acp_server.par");
        std::fs::write(
            &server,
            "#!/bin/sh\necho 'Built from changelist 1 based on //depot/branches/agy_acp_server_release_branch/973763860.1'\necho 'Build label: 1.2.0'\n",
        )
        .unwrap();
        std::fs::set_permissions(&server, std::fs::Permissions::from_mode(0o755)).unwrap();
        confirm_reported_version(&server, "1.2.0").await.unwrap();
        let error = confirm_reported_version(&server, "9.9.9")
            .await
            .unwrap_err();
        assert!(error.to_string().contains("contains 1.2.0"), "{error}");

        std::fs::write(&server, "#!/bin/sh\necho 'agy 9.9.9'\n").unwrap();
        let error = confirm_reported_version(&server, "9.9.9")
            .await
            .unwrap_err();
        assert!(error.to_string().contains("no build label"), "{error}");
    }

    #[test]
    fn antigravity_build_version_reads_the_label_not_the_branch() {
        let legacy = "Built from changelist 975248206 based on //depot/branches/agy_acp_server_release_branch/973763860.1/google3\nBuild label: agy_acp_server_1.1.1";
        assert_eq!(antigravity_build_version(legacy).as_deref(), Some("1.1.1"));
        assert_eq!(
            antigravity_build_version("Build label: 1.2.1\nBuild platform: darwin_arm64")
                .as_deref(),
            Some("1.2.1")
        );
        assert_eq!(antigravity_build_version("Build label: nightly"), None);
        assert_eq!(antigravity_build_version("Built on Sep 2"), None);
    }

    #[test]
    fn windows_browser_suppression_quotes_the_executable_path() {
        let command = windows_noop_browser(Path::new(r"C:\Program Files\Zuse\zuse.exe"))
            .expect("browser command");
        assert_eq!(
            command,
            r#""C:\\Program Files\\Zuse\\zuse.exe" --noop-browser %s"#
        );
        for path in [r"C:\semi;colon\zuse.exe", r"C:\percent%s\zuse.exe"] {
            assert!(windows_noop_browser(Path::new(path)).is_err());
        }
    }

    fn all_antigravity_auth_methods() -> Value {
        json!({
            "authMethods": [
                {"id": "oauth-personal"},
                {"id": "oauth-business"},
                {"id": "agent-platform"},
                {"id": "gemini-api-key"}
            ]
        })
    }

    fn settings_holding(body: &str) -> (tempfile::TempDir, PathBuf) {
        let home = tempfile::tempdir().unwrap();
        let dir = home.path().join("antigravity-acp");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("settings.json");
        std::fs::write(&path, body).unwrap();
        (home, path)
    }

    #[test]
    fn antigravity_sign_in_preserves_an_advertised_configured_method() {
        let initialized = all_antigravity_auth_methods();
        assert_eq!(
            sign_in_auth_method(
                &initialized,
                "oauth-personal",
                Some(&ConfiguredAuthMethod::new("oauth-business".into()))
            )
            .unwrap(),
            "oauth-business"
        );
        assert_eq!(
            sign_in_auth_method(&initialized, "oauth-personal", None).unwrap(),
            "oauth-personal"
        );
    }

    #[test]
    fn antigravity_sign_in_refuses_to_replace_an_unavailable_configured_method() {
        let initialized = json!({
            "authMethods": [{"id": "oauth-personal"}]
        });
        let error = sign_in_auth_method(
            &initialized,
            "oauth-personal",
            Some(&ConfiguredAuthMethod::new("oauth-business".into())),
        )
        .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("configured auth method oauth-business")
        );
    }

    #[test]
    fn antigravity_sign_in_resolves_the_vertex_ai_alias() {
        assert_eq!(
            sign_in_auth_method(
                &all_antigravity_auth_methods(),
                "oauth-personal",
                Some(&ConfiguredAuthMethod::new("vertex-ai".into()))
            )
            .unwrap(),
            "agent-platform"
        );
    }

    #[test]
    fn antigravity_settings_reader_accepts_hjson() {
        let (_home, path) = settings_holding(
            "{\n  // the account this machine signs in with\n  auth: {\n    type: gemini-api-key\n  }\n}\n",
        );
        let method = configured_auth_method_in(&path).unwrap().unwrap();
        assert_eq!(method.configured, "gemini-api-key");
        assert_eq!(method.canonical, "gemini-api-key");
    }

    #[test]
    fn antigravity_settings_reader_canonicalizes_vertex_ai() {
        let (_home, path) = settings_holding(r#"{"auth": {"type": "vertex-ai"}}"#);
        let method = configured_auth_method_in(&path).unwrap().unwrap();
        assert_eq!(method.configured, "vertex-ai");
        assert_eq!(method.canonical, "agent-platform");
    }

    #[test]
    fn antigravity_settings_reader_reports_no_method_when_unset() {
        let (_home, empty) = settings_holding("{}");
        assert!(configured_auth_method_in(&empty).unwrap().is_none());

        let (_home, blank) = settings_holding(r#"{"auth": {"type": ""}}"#);
        assert!(configured_auth_method_in(&blank).unwrap().is_none());

        let (missing, _) = settings_holding("{}");
        let absent = missing.path().join("nowhere").join("settings.json");
        assert!(configured_auth_method_in(&absent).unwrap().is_none());
    }

    #[test]
    fn antigravity_home_expands_a_home_relative_gemini_home() {
        let home = tempfile::tempdir().unwrap();
        let expanded =
            antigravity_paths::expand_user(Path::new("~/gemini-home"), Some(home.path())).unwrap();
        assert_eq!(expanded, home.path().join("gemini-home"));

        assert_eq!(
            antigravity_paths::expand_user(Path::new("~"), Some(home.path())).unwrap(),
            home.path()
        );
        assert_eq!(
            antigravity_paths::expand_user(Path::new("/absolute/gemini"), Some(home.path()))
                .unwrap(),
            Path::new("/absolute/gemini")
        );
        assert!(antigravity_paths::expand_user(Path::new("~/gemini"), None).is_err());
    }

    fn selected_auth_in_home(gemini_home: &Path) -> String {
        let configured =
            configured_auth_method_in(&gemini_home.join("antigravity-acp").join("settings.json"))
                .unwrap();
        sign_in_auth_method(
            &all_antigravity_auth_methods(),
            "oauth-personal",
            configured.as_ref(),
        )
        .unwrap()
    }

    fn write_business_auth(gemini_home: &Path) {
        let settings = gemini_home.join("antigravity-acp");
        std::fs::create_dir_all(&settings).unwrap();
        std::fs::write(
            settings.join("settings.json"),
            r#"{"auth":{"type":"oauth-business"}}"#,
        )
        .unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn antigravity_named_home_settings_preserve_business_auth() {
        let (username, real_home) = antigravity_paths::passwd_entry(None).unwrap();
        let directory = tempfile::tempdir_in(&real_home).unwrap();
        write_business_auth(directory.path());
        let path =
            PathBuf::from(format!("~{username}")).join(directory.path().file_name().unwrap());
        let unrelated_home = tempfile::tempdir().unwrap();
        let resolved = antigravity_paths::resolve_home(
            Some(&path),
            Some(unrelated_home.path()),
            unrelated_home.path(),
        )
        .unwrap();
        assert_eq!(resolved, directory.path());
        assert_eq!(selected_auth_in_home(&resolved), "oauth-business");
    }

    #[test]
    fn antigravity_relative_home_settings_use_the_child_working_directory() {
        let parent_cwd = tempfile::tempdir().unwrap();
        let child_cwd = tempfile::tempdir().unwrap();
        let relative = Path::new("relative-gemini-home");
        write_business_auth(&child_cwd.path().join(relative));
        assert!(!parent_cwd.path().join(relative).exists());
        let resolved = antigravity_paths::resolve_home(
            Some(relative),
            Some(child_cwd.path()),
            child_cwd.path(),
        )
        .unwrap();
        assert_eq!(resolved, child_cwd.path().join(relative));
        assert_eq!(selected_auth_in_home(&resolved), "oauth-business");
        let command_home = parent_cwd.path().join(&resolved);
        assert_eq!(selected_auth_in_home(&command_home), "oauth-business");
    }

    #[test]
    fn antigravity_empty_home_fails_before_auth_selection() {
        let child_cwd = tempfile::tempdir().unwrap();
        assert!(
            antigravity_paths::resolve_home(
                Some(Path::new("")),
                Some(child_cwd.path()),
                child_cwd.path(),
            )
            .is_err()
        );
    }

    #[cfg(unix)]
    #[test]
    fn antigravity_unknown_named_home_fails_before_auth_selection() {
        let cwd = tempfile::tempdir().unwrap();
        let path = PathBuf::from(format!("~zuse-missing-{}", uuid::Uuid::new_v4()));
        assert!(
            antigravity_paths::resolve_home(Some(&path), Some(cwd.path()), cwd.path()).is_err()
        );
    }

    #[test]
    fn antigravity_sign_in_accepts_the_configured_method_url() {
        assert_eq!(
            sign_in_url("Continue at https://business.example.test/login?id=7."),
            Some("https://business.example.test/login?id=7".into())
        );
        assert_eq!(
            sign_in_url("Open http://127.0.0.1:8080/callback"),
            Some("http://127.0.0.1:8080/callback".into())
        );
    }

    /// runs in a child process, since installs resolve through the
    /// process-wide `ZUSE_ADAPTERS_DIR`.
    #[cfg(any(unix, windows))]
    #[test]
    fn antigravity_launches_the_newest_trusted_install_and_prunes_the_rest() {
        let Ok(adapters) = std::env::var("ZUSE_TEST_AGY_ADAPTERS") else {
            let root = tempfile::tempdir().unwrap();
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "acp::tests::antigravity_launches_the_newest_trusted_install_and_prunes_the_rest",
                    "--nocapture",
                ])
                .env("ZUSE_ADAPTERS_DIR", root.path())
                .env("ZUSE_TEST_AGY_ADAPTERS", root.path())
                .env("PATH", root.path().join("bin"))
                .env("ZUSE_NO_LOGIN_SHELL", "1")
                .env_remove("ANTIGRAVITY_ACP_EXECUTABLE")
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            return;
        };
        let (Some(current), Some(legacy)) = (antigravity_archive(), antigravity_legacy_archive())
        else {
            return;
        };
        let root = PathBuf::from(adapters).join(ANTIGRAVITY_ARCHIVE_NAME);
        let install = |version: &str, marker: &str| {
            let dir = root.join(version);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join(crate::adapter_install::OK_MARKER), marker).unwrap();
            let server = dir.join(antigravity_entry());
            std::fs::write(&server, "").unwrap();
            server
        };
        let harness = AcpHarness::antigravity();
        assert!(!harness.installed());

        let legacy_server = install(legacy.version, legacy.sha512);
        assert!(harness.installed());
        assert_eq!(harness.executable_path(), Some(legacy_server.clone()));
        assert!(is_managed_antigravity_server(&legacy_server));

        let current_server = install(current.version, current.sha512);
        install("9.0.0", "tampered");
        install("not-a-version", ANTIGRAVITY_SIGNED_MARKER);
        assert_eq!(harness.executable_path(), Some(current_server.clone()));
        assert!(!is_managed_antigravity_server(&legacy_server));

        let signed_server = install("99.0.0", ANTIGRAVITY_SIGNED_MARKER);
        let newest = if crate::code_signature::SUPPORTED {
            signed_server
        } else {
            current_server.clone()
        };
        assert_eq!(harness.executable_path(), Some(newest.clone()));
        assert!(is_managed_antigravity_server(&newest));

        let newest = install("100.0.0", &format!("registry-sha256:{}", "ab".repeat(32)));
        assert_eq!(harness.executable_path(), Some(newest.clone()));
        assert!(is_managed_antigravity_server(&newest));

        #[cfg(unix)]
        let mut running = {
            let mut command = std::process::Command::new("/bin/sh");
            command
                .args(["-c", "while :; do /bin/sleep 0.1; done"])
                .arg(&legacy_server);
            command
        };
        #[cfg(windows)]
        let mut running = {
            let system = std::env::var_os("SystemRoot").unwrap();
            std::fs::copy(
                Path::new(&system).join("System32").join("PING.EXE"),
                &legacy_server,
            )
            .unwrap();
            let mut command = std::process::Command::new(&legacy_server);
            command.args(["-n", "60", "127.0.0.1"]);
            command
        };
        let mut running = running
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        prune_superseded_antigravity_installs();
        assert!(legacy_server.is_file(), "a running server is kept");
        assert_eq!(current_server.is_file(), newest == current_server);
        assert!(newest.is_file());
        assert!(
            root.join("9.0.0").is_dir(),
            "untrusted installs are left alone"
        );
        assert!(root.join("not-a-version").is_dir());

        running.kill().unwrap();
        running.wait().unwrap();
        // windows can hold an exited image's mapping for a moment
        for _ in 0..50 {
            prune_superseded_antigravity_installs();
            if !legacy_server.exists() {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        assert!(!legacy_server.exists());
        assert_eq!(harness.executable_path(), Some(newest));
        let leftovers: Vec<_> = std::fs::read_dir(root.parent().unwrap())
            .unwrap()
            .flatten()
            .filter(|entry| entry.file_name().to_string_lossy().starts_with(".trash-"))
            .collect();
        assert!(leftovers.is_empty(), "{leftovers:?}");
    }

    /// downloads google's real archive (~110 MB). run with
    /// `ZUSE_TEST_AGY_LIVE_SIGNED=1 ZUSE_ADAPTERS_DIR=<empty dir>`.
    #[tokio::test]
    async fn antigravity_live_release_is_refused_when_it_misreports_its_version() {
        if std::env::var_os("ZUSE_TEST_AGY_LIVE_SIGNED").is_none() {
            return;
        }
        let pin = antigravity_archive().unwrap();
        // google's signed archive, listed under a version it does not contain
        let release = AntigravityRelease {
            version: "9.9.9".into(),
            archive_url: Some(pin.url.to_owned()),
            sha256: None,
        };
        assert!(release.installable());
        let error = install_antigravity_release(&release).await.unwrap_err();
        assert!(
            error
                .to_string()
                .contains(&format!("contains {}", pin.version)),
            "{error}"
        );
        assert!(trusted_antigravity_installs().is_empty());
        let adapters = crate::adapter_install::adapters_root().unwrap();
        assert!(
            !adapters
                .join(ANTIGRAVITY_ARCHIVE_NAME)
                .join("9.9.9")
                .exists()
        );
    }

    #[test]
    fn antigravity_registry_release_accepts_only_google_hosted_archives() {
        let Some(platform) = antigravity_registry_platform() else {
            return;
        };
        let manifest = |version: &str, archive: &str, cmd: &str| {
            json!({
                "id": "antigravity-acp",
                "version": version,
                "distribution": {"binary": {platform: {"archive": archive, "cmd": cmd}}}
            })
        };
        let url = "https://dl.google.com/agy-extensions/releases/x/agy-acp-server-1.3.0.zip";
        let cmd = format!("./{}", antigravity_entry());
        let release = antigravity_release(&manifest("1.3.0", url, &cmd)).unwrap();
        assert_eq!(release.version, "1.3.0");
        assert_eq!(release.archive_url.as_deref(), Some(url));
        assert_eq!(release.installable(), crate::code_signature::SUPPORTED);

        let mut checksummed = manifest("1.5.0", url, &cmd);
        checksummed["distribution"]["binary"][platform]["sha256"] = json!("ab".repeat(32));
        let latest = antigravity_release(&checksummed).unwrap();
        assert!(latest.installable(), "registry checksums work on Linux too");
        assert_eq!(latest.sha256, Some("ab".repeat(32)));
        checksummed["distribution"]["binary"][platform]["sha256"] = json!("invalid");
        assert!(antigravity_release(&checksummed).unwrap().sha256.is_none());

        for rejected in [
            "http://dl.google.com/agy-extensions/releases/x.zip",
            "https://dl.google.com.evil.test/agy-extensions/releases/x.zip",
            "https://dl.google.com:8443/agy-extensions/releases/x.zip",
            "https://user@dl.google.com/agy-extensions/releases/x.zip",
            "https://dl.google.com/other/x.zip",
            "https://example.com/agy-extensions/releases/x.zip",
        ] {
            let release = antigravity_release(&manifest("1.3.0", rejected, &cmd)).unwrap();
            assert_eq!(release.archive_url, None, "{rejected}");
            assert!(!release.installable(), "{rejected}");
        }
        let renamed = antigravity_release(&manifest("1.3.0", url, "./other_server")).unwrap();
        assert_eq!(renamed.archive_url, None);

        assert!(antigravity_release(&manifest("latest", url, &cmd)).is_none());
        assert!(antigravity_release(&manifest("../1.3.0", url, &cmd)).is_none());
        assert!(antigravity_release(&json!({"id": "other", "version": "1.3.0"})).is_none());

        if let Some(pin) = antigravity_archive() {
            let pinned =
                antigravity_release(&json!({"id": "antigravity-acp", "version": pin.version}))
                    .unwrap();
            assert!(
                pinned.installable(),
                "the pinned digest needs no registry archive"
            );
        }
    }

    #[test]
    fn devin_initialize_enables_only_the_supported_subagent_stream() {
        let devin = initialize_params(HarnessId::Devin);
        let meta = &devin["clientCapabilities"]["_meta"];
        assert_eq!(meta["cognition.ai/subagentSupport"], true);
        assert!(meta.get("cognition.ai/subagentControl").is_none());

        let grok = initialize_params(HarnessId::Grok);
        assert!(grok["clientCapabilities"].get("_meta").is_none());
    }

    #[test]
    fn steering_capability_reads_initialize_meta() {
        assert!(steering_supported(&json!({
            "protocolVersion": 1,
            "_meta": { "steering": { "supported": true } },
        })));
        assert!(!steering_supported(&json!({ "protocolVersion": 1 })));
        assert!(!steering_supported(&json!({
            "_meta": { "steering": { "supported": false } },
        })));
    }

    #[test]
    fn config_option_sets_map_model_effort_and_model_options() {
        let response = json!({
            "sessionId": "s-1",
            "configOptions": [
                {
                    "id": "model",
                    "name": "Model",
                    "category": "model",
                    "type": "select",
                    "currentValue": "claude-sonnet-5",
                    "options": [
                        { "value": "claude-sonnet-5", "name": "Sonnet 5" },
                        { "value": "claude-opus-5", "name": "Opus 5" },
                        { "value": "claude-opus-5[1m]", "name": "Opus 5 (1M)" },
                    ],
                },
                {
                    "id": "effort",
                    "name": "Reasoning effort",
                    "category": "thought_level",
                    "type": "select",
                    "currentValue": "high",
                    "options": [
                        { "value": "low", "name": "Low" },
                        { "value": "medium", "name": "Medium" },
                        { "value": "high", "name": "High" },
                        { "value": "max", "name": "Max" },
                    ],
                },
                {
                    "id": "fast_mode",
                    "name": "Fast mode",
                    "category": "model_config",
                    "type": "boolean",
                    "currentValue": false,
                },
            ],
        });
        let no_opts = serde_json::Map::new();
        // Model switch + effort preference list; fastMode untouched without a
        // model-option selection.
        assert_eq!(
            config_option_sets(&response, Some("claude-opus-5"), &["medium"], &no_opts),
            vec![
                ("model".to_owned(), json!({ "value": "claude-opus-5" })),
                ("effort".to_owned(), json!({ "value": "medium" })),
            ]
        );
        // Effort preference order: first ADVERTISED candidate wins.
        assert_eq!(
            config_option_sets(&response, None, &["xhigh", "max"], &no_opts),
            vec![("effort".to_owned(), json!({ "value": "max" }))]
        );
        // contextWindow=1m composes the [1m] model id; fastMode=on matches the
        // boolean option across naming styles (fastMode vs fast_mode).
        let mut opts = serde_json::Map::new();
        opts.insert("contextWindow".into(), json!("1m"));
        opts.insert("fastMode".into(), json!("on"));
        assert_eq!(
            config_option_sets(&response, Some("claude-opus-5"), &["high"], &opts),
            vec![
                ("model".to_owned(), json!({ "value": "claude-opus-5[1m]" })),
                (
                    "fast_mode".to_owned(),
                    json!({ "type": "boolean", "value": true })
                ),
            ]
        );
        // Already-current values and unadvertised models set nothing.
        assert_eq!(
            config_option_sets(&response, Some("claude-sonnet-5"), &["high"], &no_opts),
            Vec::new()
        );
        assert_eq!(
            config_option_sets(&response, Some("gpt-5.6-sol"), &[], &no_opts),
            Vec::new()
        );
        // No configOptions advertised → nothing to set.
        assert_eq!(
            config_option_sets(&json!({"sessionId": "s"}), Some("x"), &["high"], &no_opts),
            Vec::new()
        );
    }

    #[test]
    fn first_class_models_use_session_set_model_without_config_option() {
        let response = json!({
            "models": {
                "currentModelId": "grok-4.6",
                "availableModels": [
                    { "modelId": "grok-4.6", "name": "Grok 4.6" },
                    { "modelId": "grok-4.5", "name": "Grok 4.5" },
                ],
            },
        });
        assert_eq!(
            first_class_model_change(&response, Some("grok-4.5")).unwrap(),
            Some("grok-4.5".into())
        );
        assert_eq!(
            first_class_model_change(&response, Some("grok-4.6")).unwrap(),
            None
        );
        assert!(first_class_model_change(&response, Some("unknown")).is_err());
    }

    #[test]
    fn model_config_option_takes_precedence_over_legacy_models_state() {
        let response = json!({
            "models": {
                "currentModelId": "gpt-5.6-sol low",
                "availableModels": [
                    { "modelId": "gpt-5.6-sol low", "name": "GPT-5.6-Sol (low)" },
                ],
            },
            "configOptions": [{
                "id": "model",
                "category": "model",
                "type": "select",
                "currentValue": "gpt-5.6-sol",
                "options": [
                    { "value": "gpt-5.6-sol", "name": "GPT-5.6-Sol" },
                    { "value": "gpt-5.6-terra", "name": "GPT-5.6-Terra" },
                ],
            }],
        });
        assert_eq!(
            first_class_model_change(&response, Some("gpt-5.6-terra")).unwrap(),
            None
        );
    }

    #[test]
    fn models_prefer_the_model_config_option_over_legacy_available_models() {
        // codex-acp shape: the legacy models state enumerates model × effort,
        // the config options carry base ids + a separate thought_level select.
        let response = json!({
            "sessionId": "s-1",
            "models": {
                "currentModelId": "gpt-5.6-sol low",
                "availableModels": [
                    { "modelId": "gpt-5.6-sol low", "name": "GPT-5.6-Sol (low)" },
                    { "modelId": "gpt-5.6-sol medium", "name": "GPT-5.6-Sol (medium)" },
                    { "modelId": "gpt-5.6-terra low", "name": "GPT-5.6-Terra (low)" },
                ],
            },
            "configOptions": [
                {
                    "id": "mode",
                    "name": "Mode",
                    "category": "mode",
                    "type": "select",
                    "currentValue": "agent",
                    "options": [
                        { "value": "read-only", "name": "Read Only" },
                        { "value": "agent", "name": "Agent" },
                        { "value": "agent-full-access", "name": "Agent (full access)" },
                    ],
                },
                {
                    "id": "model",
                    "name": "Model",
                    "category": "model",
                    "type": "select",
                    "currentValue": "gpt-5.6-sol",
                    "options": [
                        { "value": "gpt-5.6-sol", "name": "GPT-5.6-Sol", "description": "Frontier" },
                        { "value": "gpt-5.6-terra", "name": "GPT-5.6-Terra" },
                    ],
                },
                {
                    "id": "reasoning_effort",
                    "name": "Reasoning effort",
                    "category": "thought_level",
                    "type": "select",
                    "currentValue": "medium",
                    "options": [
                        { "value": "low", "name": "Low" },
                        { "value": "medium", "name": "Medium" },
                        { "value": "high", "name": "High" },
                    ],
                },
                {
                    "id": "fast-mode",
                    "name": "Fast mode",
                    "category": "model_config",
                    "type": "select",
                    "currentValue": "off",
                    "options": [
                        { "value": "off", "name": "Off" },
                        { "value": "on", "name": "On" },
                    ],
                },
            ],
        });
        let models = models_from_session(&response, &crate::codex::catalog::static_models());
        // Two base models — never one row per effort variant.
        assert_eq!(
            models.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
            vec!["gpt-5.6-sol", "gpt-5.6-terra"]
        );
        // Catalog match keeps the curated per-model ladder; wire wins on
        // label/description.
        assert_eq!(models[0].label, "GPT-5.6-Sol");
        assert_eq!(models[0].description.as_deref(), Some("Frontier"));
        assert!(models[0].reasoning_levels.contains(&ReasoningLevel::Ultra));
        // Wire config options become traits; mode/model/thought_level do not.
        assert_eq!(
            models[0]
                .options
                .iter()
                .map(|o| o.id.as_str())
                .collect::<Vec<_>>(),
            vec!["fast-mode"]
        );
        assert_eq!(models[0].options[0].default_choice, "off");
    }

    #[test]
    fn model_1m_variants_collapse_into_a_context_window_trait() {
        let response = json!({
            "sessionId": "s-1",
            "configOptions": [
                {
                    "id": "model",
                    "category": "model",
                    "type": "select",
                    "currentValue": "claude-sonnet-5",
                    "options": [
                        { "value": "claude-sonnet-5", "name": "Sonnet 5" },
                        { "value": "claude-sonnet-5[1m]", "name": "Sonnet 5 (1M)" },
                        // SDK-id hint spelling collapses too.
                        { "value": "claude-opus-4-6", "name": "Opus 4.6" },
                        { "value": "claude-opus-4-6-1m", "name": "Opus 4.6 (1M)" },
                        { "value": "claude-haiku-4-5", "name": "Haiku 4.5" },
                    ],
                },
            ],
        });
        let models = models_from_session(&response, &[]);
        assert_eq!(
            models.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
            vec!["claude-sonnet-5", "claude-opus-4-6", "claude-haiku-4-5"]
        );
        assert!(models[0].options.iter().any(|o| o.id == "contextWindow"));
        assert!(models[1].options.iter().any(|o| o.id == "contextWindow"));
        assert!(models[2].options.is_empty());
    }

    #[test]
    fn default_alias_drops_and_orphan_1m_variants_fold_to_their_base() {
        // The real claude adapter advertises a `default` alias row plus
        // `opus[1m]` with NO bare `opus` (the CLI pins the 1M window).
        // Both made the picker read like a settings dump (user report):
        // `default` duplicates a real model, and the orphan 1M variant now
        // presents AS its base model with the Context Window trait pinned
        // to 1M.
        let response = json!({
            "sessionId": "s-1",
            "configOptions": [{
                "id": "model",
                "category": "model",
                "type": "select",
                "currentValue": "claude-fable-5[1m]",
                "options": [
                    { "value": "default", "name": "Default (recommended)" },
                    { "value": "opus[1m]", "name": "Opus (1M context)" },
                    { "value": "claude-fable-5[1m]", "name": "Fable 5" },
                    { "value": "sonnet", "name": "Sonnet" },
                    { "value": "haiku", "name": "Haiku" },
                ],
            }],
        });
        let models = models_from_session(&response, &[]);
        assert_eq!(
            models.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
            vec!["opus", "claude-fable-5", "sonnet", "haiku"]
        );
        // The folded rows keep a de-parenthesized wire name (no catalog
        // here) and carry the 1M-pinned window trait.
        assert_eq!(models[0].label, "Opus");
        let window = models[0].options.iter().find(|o| o.id == "contextWindow");
        assert_eq!(window.map(|o| o.default_choice.as_str()), Some("1m"));
        assert!(
            models[1]
                .options
                .iter()
                .any(|o| o.id == "contextWindow" && o.default_choice == "1m")
        );
        // The bare aliases stay untouched.
        assert!(models[2].options.is_empty());
        assert!(models[3].options.is_empty());
    }

    #[test]
    fn claude_aliases_enrich_from_the_curated_catalog() {
        // Same wire shape, WITH the claude catalog: bare aliases pick up the
        // flagship row's curated label/description/ladder, versioned ids
        // keep their wire name.
        let response = json!({
            "sessionId": "s-1",
            "configOptions": [{
                "id": "model",
                "category": "model",
                "type": "select",
                "currentValue": "default",
                "options": [
                    { "value": "default", "name": "Default (recommended)" },
                    { "value": "opus[1m]", "name": "Opus (1M context)" },
                    { "value": "fable", "name": "Fable" },
                    { "value": "sonnet", "name": "Sonnet" },
                    { "value": "haiku", "name": "Haiku" },
                ],
            }],
        });
        let models = models_from_session(&response, &crate::claude::catalog::static_models());
        assert_eq!(
            models.iter().map(|m| m.label.as_str()).collect::<Vec<_>>(),
            vec!["Opus 5.5", "Fable 5.1", "Sonnet 5", "Haiku 4.5"]
        );
        // The alias rows carry the catalog's per-model ladders.
        assert!(
            models[1]
                .reasoning_levels
                .contains(&ReasoningLevel::Ultracode)
        );
        assert!(models[3].reasoning_levels.is_empty());
        // Versioned ids never fuzzy-match: a foreign id passes through.
        let foreign = json!({
            "sessionId": "s-1",
            "configOptions": [{
                "id": "model", "category": "model", "type": "select",
                "options": [{ "value": "claude-opus-9-mini", "name": "Opus 9 Mini" }],
            }],
        });
        let models = models_from_session(&foreign, &crate::claude::catalog::static_models());
        assert_eq!(models[0].label, "Opus 9 Mini");
    }

    #[test]
    fn models_fall_back_to_legacy_state_with_catalog_options() {
        let response = json!({
            "sessionId": "s-1",
            "models": {
                "availableModels": [
                    { "modelId": "gpt-5.6-sol", "name": "GPT-5.6-Sol" },
                    { "modelId": "gpt-x", "name": "GPT-X" },
                ],
            },
        });
        let models = models_from_session(&response, &crate::codex::catalog::static_models());
        assert_eq!(models.len(), 2);
        // Catalog-matched id keeps the curated options on the legacy path…
        assert!(models[0].options.iter().any(|o| o.id == "serviceTier"));
        // …unknown ids get none.
        assert!(models[1].options.is_empty());
    }

    #[test]
    fn codex_exec_approval_options_are_not_a_question() {
        // codex-acp's real exec-approval shape: two allow_always entries (the
        // session allow + a prefix-rule amendment). Must auto-accept.
        let options = vec![
            json!({ "optionId": "allow_once", "name": "Allow Once", "kind": "allow_once" }),
            json!({ "optionId": "allow_always", "name": "Allow for Session", "kind": "allow_always" }),
            json!({ "optionId": "allow_prefix", "name": "Allow Commands Starting With `cargo test`", "kind": "allow_always" }),
            json!({ "optionId": "reject", "name": "Reject", "kind": "reject_once" }),
        ];
        assert!(!is_user_question(&options));
        // AskUserQuestion relays choices without allow/reject kinds.
        let question = vec![
            json!({ "optionId": "a", "name": "Blue" }),
            json!({ "optionId": "b", "name": "Green" }),
        ];
        assert!(is_user_question(&question));
        let mixed = vec![
            json!({ "optionId": "a", "name": "Proceed", "kind": "allow_once" }),
            json!({ "optionId": "b", "name": "Другое", "kind": "other" }),
        ];
        assert!(is_user_question(&mixed));
    }

    #[test]
    fn access_mode_selection_respects_sandbox_before_trait_options() {
        let response = json!({"configOptions":[{"id":"mode","category":"mode","type":"select","currentValue":"bypass","options":[{"value":"ask"},{"value":"plan"},{"value":"bypass"}]}]});
        for (sandbox, plan, auto, chosen) in [
            (
                zuse_protocol::SandboxLevel::DangerFullAccess,
                true,
                true,
                "plan",
            ),
            (
                zuse_protocol::SandboxLevel::WorkspaceWrite,
                false,
                true,
                "ask",
            ),
            (
                zuse_protocol::SandboxLevel::DangerFullAccess,
                false,
                false,
                "ask",
            ),
        ] {
            let request: RunRequest = serde_json::from_value(json!({"prompt":"","cwd":"/tmp","sandbox":sandbox,"plan":plan,"autoApprove":auto,"modelOptions":{"mode":"bypass"}})).unwrap();
            assert_eq!(
                access_config_set(&response, &request).unwrap(),
                Some(("mode".into(), json!({"value":chosen})))
            );
        }
        let mut request: RunRequest = serde_json::from_value(
            json!({"prompt":"","cwd":"/tmp","sandbox":"danger-full-access","autoApprove":true}),
        )
        .unwrap();
        assert_eq!(access_config_set(&response, &request).unwrap(), None);
        request.model_options.insert("mode".into(), json!("plan"));
        assert!(read_only_request(&request));
        assert_eq!(
            access_config_set(&response, &request).unwrap(),
            Some(("mode".into(), json!({"value":"plan"})))
        );
        assert!(access_mode_selection(&[], None, &request).is_err());
        request.model_options.clear();
        request.auto_approve = false;
        assert!(access_mode_selection(&["bypass"], Some("bypass"), &request).is_err());
    }

    #[test]
    fn auto_access_prefers_the_agents_automatic_mode_then_asks() {
        let request: RunRequest =
            serde_json::from_value(json!({"prompt":"","cwd":"/tmp","sandbox":"auto"})).unwrap();
        assert_eq!(
            access_mode_selection(&["default", "auto", "bypassPermissions"], None, &request)
                .unwrap()
                .as_deref(),
            Some("auto")
        );
        assert_eq!(
            access_mode_selection(&["default", "bypassPermissions"], None, &request)
                .unwrap()
                .as_deref(),
            Some("default")
        );
        assert!(
            access_mode_selection(&["bypassPermissions"], Some("bypassPermissions"), &request)
                .is_err()
        );
    }

    #[test]
    fn mode_config_option_never_defaults_to_bypass() {
        let codex = json!({
            "sessionId": "s-1",
            "configOptions": [{
                "id": "mode",
                "category": "mode",
                "type": "select",
                "currentValue": "agent",
                "options": [
                    { "value": "read-only" },
                    { "value": "agent" },
                    { "value": "agent-full-access" },
                ],
            }],
        });
        let no_opts = serde_json::Map::new();
        assert!(config_option_sets(&codex, None, &[], &no_opts).is_empty());
    }

    fn antigravity_signed_in_catalog() -> Value {
        json!({
            "configOptions": [{
                "id": "model",
                "category": "model",
                "type": "select",
                "options": [
                    {"value": "gemini-3.7-flash-high", "name": "Gemini 3.7 Flash (High)"},
                    {"value": "gemini-3.7-flash-medium", "name": "Gemini 3.7 Flash (Medium)"},
                    {"value": "gemini-3.7-flash-low", "name": "Gemini 3.7 Flash (Low)"},
                    {"value": "gemini-pro-agent", "name": "Gemini 3.1 Pro (High)"},
                    {"value": "gemini-3.1-pro-low", "name": "Gemini 3.1 Pro (Low)"},
                    {"value": "gemini-legacy", "name": "Gemini Legacy"}
                ]
            }]
        })
    }

    #[test]
    fn effort_variants_group_by_name_even_when_ids_disagree() {
        let models = models_from_session(&antigravity_signed_in_catalog(), &[]);
        let rows: Vec<(String, String, Vec<ReasoningLevel>)> = group_effort_variants(models)
            .into_iter()
            .map(|m| (m.id, m.label, m.reasoning_levels))
            .collect();
        assert_eq!(
            rows,
            vec![
                (
                    "gemini-3.7-flash".into(),
                    "Gemini 3.7 Flash".into(),
                    vec![
                        ReasoningLevel::Low,
                        ReasoningLevel::Medium,
                        ReasoningLevel::High
                    ]
                ),
                (
                    "gemini-3.1-pro".into(),
                    "Gemini 3.1 Pro".into(),
                    vec![ReasoningLevel::Low, ReasoningLevel::High]
                ),
                ("gemini-legacy".into(), "Gemini Legacy".into(), vec![]),
            ]
        );
    }

    /// the pinned server fetches a signed-in account's flash list
    /// dynamically, so a newer flagship than the static catalog knows about can
    /// arrive on the wire; it has to reach the picker on its own merits rather
    /// than be filtered down to the ids we happen to have curated.
    #[test]
    fn antigravity_surfaces_a_newer_flash_the_live_catalog_advertises() {
        let live = json!({
            "configOptions": [{
                "id": "model",
                "category": "model",
                "type": "select",
                "options": [
                    {"value": "gemini-3.8-flash-high", "name": "Gemini 3.8 Flash (High)"},
                    {"value": "gemini-3.8-flash-medium", "name": "Gemini 3.8 Flash (Medium)"},
                    {"value": "gemini-3.8-flash-low", "name": "Gemini 3.8 Flash (Low)"},
                    {"value": "gemini-3.7-flash-high", "name": "Gemini 3.7 Flash (High)"},
                    {"value": "gemini-3.7-flash-medium", "name": "Gemini 3.7 Flash (Medium)"},
                    {"value": "gemini-3.7-flash-low", "name": "Gemini 3.7 Flash (Low)"},
                    {"value": "gemini-pro-agent", "name": "Gemini 3.1 Pro (High)"},
                    {"value": "gemini-3.1-pro-low", "name": "Gemini 3.1 Pro (Low)"}
                ]
            }]
        });
        let models = models_from_session(&live, &(antigravity_spec().models)());
        let rows: Vec<(String, String, Vec<ReasoningLevel>)> = group_effort_variants(models)
            .into_iter()
            .map(|m| (m.id, m.label, m.reasoning_levels))
            .collect();
        assert_eq!(
            rows,
            vec![
                (
                    "gemini-3.8-flash".into(),
                    "Gemini 3.8 Flash".into(),
                    vec![
                        ReasoningLevel::Low,
                        ReasoningLevel::Medium,
                        ReasoningLevel::High
                    ]
                ),
                (
                    "gemini-3.7-flash".into(),
                    "Gemini 3.7 Flash".into(),
                    vec![
                        ReasoningLevel::Low,
                        ReasoningLevel::Medium,
                        ReasoningLevel::High
                    ]
                ),
                (
                    "gemini-3.1-pro".into(),
                    "Gemini 3.1 Pro".into(),
                    vec![ReasoningLevel::Low, ReasoningLevel::High]
                ),
            ]
        );
        assert_eq!(
            effort_variant_id(&live, "gemini-3.8-flash", Some(ReasoningLevel::Medium)),
            "gemini-3.8-flash-medium"
        );
    }

    #[test]
    fn effort_variant_id_resolves_the_advertised_id_for_each_level() {
        let catalog = antigravity_signed_in_catalog();
        let id = |model, reasoning| effort_variant_id(&catalog, model, reasoning);
        assert_eq!(
            id("gemini-3.1-pro", Some(ReasoningLevel::High)),
            "gemini-pro-agent"
        );
        assert_eq!(
            id("gemini-3.1-pro", Some(ReasoningLevel::Low)),
            "gemini-3.1-pro-low"
        );
        assert_eq!(
            id("gemini-3.1-pro", Some(ReasoningLevel::Medium)),
            "gemini-pro-agent"
        );
        assert_eq!(id("gemini-3.1-pro", None), "gemini-pro-agent");
        assert_eq!(
            id("gemini-3.7-flash", Some(ReasoningLevel::Medium)),
            "gemini-3.7-flash-medium"
        );
        assert_eq!(
            id("gemini-pro-agent", Some(ReasoningLevel::Low)),
            "gemini-pro-agent"
        );
        assert_eq!(
            id("gemini-legacy", Some(ReasoningLevel::High)),
            "gemini-legacy"
        );
        assert_eq!(id("unknown-model", None), "unknown-model");
    }

    #[test]
    fn skills_list_from_their_frontmatter_first_folder_winning() {
        let first = tempfile::tempdir().unwrap();
        let second = tempfile::tempdir().unwrap();
        let skill = |dir: &std::path::Path, folder: &str, text: &str| {
            std::fs::create_dir_all(dir.join(folder)).unwrap();
            std::fs::write(dir.join(folder).join("SKILL.md"), text).unwrap();
        };
        skill(
            first.path(),
            "animate",
            "---\nname: animate\ndescription: Build an animation. Use when asked to animate.\n---\n# body",
        );
        skill(
            first.path(),
            "brandkit",
            "---\nname: \"brandkit\"\ndescription: >\n  Brand boards and\n  logo systems\n---\n",
        );
        skill(
            first.path(),
            "no-name",
            "---\ndescription: missing name\n---\n",
        );
        std::fs::create_dir_all(first.path().join("empty-folder")).unwrap();
        skill(
            second.path(),
            "animate",
            "---\nname: animate\ndescription: shadowed duplicate\n---\n",
        );
        skill(
            second.path(),
            "zeta",
            "---\nname: zeta\ndescription: Last one\n---\n",
        );

        let commands = skill_commands(&[
            first.path().to_path_buf(),
            PathBuf::from("/nonexistent/skills"),
            second.path().to_path_buf(),
        ]);
        let listed: Vec<(&str, &str)> = commands
            .iter()
            .map(|c| (c.name.as_str(), c.description.as_str()))
            .collect();
        assert_eq!(
            listed,
            vec![
                ("animate", "Build an animation."),
                ("brandkit", "Brand boards and logo systems"),
                ("zeta", "Last one"),
            ]
        );
    }

    #[test]
    fn command_scan_finds_nested_advertisements() {
        let init = json!({
            "protocolVersion": 1,
            "agentCapabilities": {
                "_meta": {
                    "availableCommands": [
                        { "name": "compact", "description": "Compact the session" },
                    ],
                },
            },
        });
        let commands = scan_available_commands(&init);
        assert_eq!(commands.len(), 1);
        assert_eq!(commands[0].name, "compact");
        assert!(scan_available_commands(&json!({ "protocolVersion": 1 })).is_empty());
    }
}

#[cfg(all(test, unix))]
#[tokio::test]
async fn setup_retains_bounded_session_metadata_before_response() {
    let mut child = Command::new(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/fake-robust-acp.py"),
    )
    .stdin(Stdio::piped())
    .stdout(Stdio::piped())
    .kill_on_drop(true)
    .spawn()
    .unwrap();
    let (client, mut incoming) =
        RpcClient::new(child.stdin.take().unwrap(), child.stdout.take().unwrap());
    let result = tokio::time::timeout(
        Duration::from_secs(5),
        request_draining(&client, &mut incoming, "session/new", json!({})),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(result["availableCommands"][0]["name"], "early");
    assert_eq!(result["configOptions"], json!([]));
    assert_eq!(result["modes"]["currentModeId"], "plan");
    child.kill().await.unwrap();
}

#[cfg(all(test, unix))]
#[test]
fn explicit_program_launches_do_not_get_archive_scratch_roots() {
    let harness = AcpHarness::antigravity().with_executable(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/fake-antigravity-acp.sh"),
    );
    assert!(harness.adapter_scratch().unwrap().is_none());
}

#[cfg(test)]
mod mcp_injection_tests {
    use super::*;

    #[test]
    fn acp_mcp_servers_spell_env_as_name_value_pairs_and_default_empty() {
        assert!(acp_mcp_servers(None).is_empty());
        let mcp = zuse_protocol::McpServer {
            name: "zuse".into(),
            command: "/opt/zuse/zuse".into(),
            args: vec!["mcp".into()],
            env: [("ZUSE_IPC_PORT".to_owned(), "27654".to_owned())]
                .into_iter()
                .collect(),
        };
        let servers = acp_mcp_servers(Some(&mcp));
        assert_eq!(
            servers,
            vec![json!({
                "name": "zuse",
                "command": "/opt/zuse/zuse",
                "args": ["mcp"],
                "env": [{ "name": "ZUSE_IPC_PORT", "value": "27654" }],
            })]
        );
    }
}

#[cfg(all(test, unix))]
#[tokio::test]
async fn cold_resume_drops_replayed_native_history_before_and_queued_at_load_response() {
    let mut child = Command::new(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/fake-robust-acp.py"),
    )
    .stdin(Stdio::piped())
    .stdout(Stdio::piped())
    .kill_on_drop(true)
    .spawn()
    .unwrap();
    let (client, mut incoming) =
        RpcClient::new(child.stdin.take().unwrap(), child.stdout.take().unwrap());
    let result = tokio::time::timeout(
        Duration::from_secs(5),
        request_draining(
            &client,
            &mut incoming,
            "session/load",
            json!({"sessionId":"parent"}),
        ),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(result["sessionId"], "parent");
    assert!(
        incoming.try_recv().is_err(),
        "old native text cannot enter next public turn"
    );
    assert!(!result.to_string().contains("retired-credential"));
    child.kill().await.unwrap();
}

#[cfg(test)]
#[test]
fn setup_draining_respects_readonly_over_auto_approve() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        let script = r#"
import json, sys
req = json.loads(sys.stdin.readline())
sys.stdout.write(json.dumps({
    "jsonrpc": "2.0",
    "id": 99,
    "method": "session/request_permission",
    "params": {
        "sessionId": "s1",
        "options": [
            {"optionId": "allow", "name": "Allow", "kind": "allow_once"},
            {"optionId": "deny", "name": "Deny", "kind": "reject_once"}
        ]
    }
}) + "\n")
sys.stdout.flush()
reply = json.loads(sys.stdin.readline())
sys.stdout.write(json.dumps({
    "jsonrpc": "2.0",
    "id": req["id"],
    "result": {"sessionId": "s1", "observedOutcome": reply}
}) + "\n")
sys.stdout.flush()
"#;
        for (readonly, auto_approve, requested_session, expected_outcome) in [
            (true, true, Some("s1"), "cancelled"),
            (true, false, Some("s1"), "cancelled"),
            (false, true, Some("s1"), "selected"),
            (false, false, Some("s1"), "cancelled"),
            (false, true, Some("other-session"), "cancelled"),
            (false, true, None, "selected"),
        ] {
            let mut child = Command::new("python3")
                .args(["-c", script])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .kill_on_drop(true)
                .spawn()
                .unwrap();
            let (client, mut incoming) =
                RpcClient::new(child.stdin.take().unwrap(), child.stdout.take().unwrap());
            let result = tokio::time::timeout(
                Duration::from_secs(5),
                request_draining_with_access(
                    &client,
                    &mut incoming,
                    if requested_session.is_some() { "session/load" } else { "session/new" },
                    requested_session.map_or_else(|| json!({}), |id| json!({"sessionId": id})),
                    readonly,
                    auto_approve,
                ),
            )
            .await
            .unwrap()
            .unwrap();
            assert_eq!(
                result["observedOutcome"]["result"]["outcome"]["outcome"], expected_outcome,
                "readonly={readonly}, auto_approve={auto_approve}, requested_session={requested_session:?}"
            );
            let _ = child.kill().await;
        }
    });
}
