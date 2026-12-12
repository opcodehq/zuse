//! The public ACP agent registry: the list behind the Add ACP agent dialog.
//!
//! The registry is fetched at runtime; offline, the dialog falls back to the
//! agents Zuse already ships as built-in providers. An entry distributed as an
//! npm or PyPI package becomes a custom ACP agent launched through `npx` or
//! `uvx`; a binary-only entry needs a manual install, so it prefills the
//! custom command form instead.
use crate::{HarnessId, custom_acp::CustomAcpAgent};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const GET: &str = "GetAcpCatalog";
pub const ICON: &str = "GetAcpCatalogIcon";

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Catalog {
    pub platform: String,
    pub agents: Vec<RegistryAgent>,
    pub error: Option<String>,
}

pub const REGISTRY_URL: &str =
    "https://cdn.agentclientprotocol.com/registry/v1/latest/registry.json";

/// Largest registry document accepted (the published one is ~60 KiB).
pub const MAX_REGISTRY_BYTES: usize = 2 * 1024 * 1024;
/// Largest icon accepted (icons are 16px SVGs).
pub const MAX_ICON_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, Deserialize)]
struct Registry {
    agents: Vec<RegistryAgent>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RegistryAgent {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub icon: Option<String>,
    #[serde(default)]
    pub distribution: Distribution,
    #[serde(default)]
    pub repository: Option<String>,
    #[serde(default)]
    pub version: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Distribution {
    #[serde(default)]
    pub npx: Option<Package>,
    #[serde(default)]
    pub uvx: Option<Package>,
    #[serde(default)]
    pub binary: BTreeMap<String, Binary>,
    #[serde(default)]
    pub local: Option<Local>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Local {
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Package {
    pub package: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Binary {
    pub cmd: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
}

/// How the dialog offers one registry entry.
#[derive(Debug, Clone, PartialEq)]
pub enum Offer {
    /// Zuse ships this agent as a provider already.
    BuiltIn(HarnessId),
    /// One click adds a custom ACP agent that launches the package.
    Add(CustomAcpAgent),
    /// A binary to install by hand: the custom form, prefilled.
    Manual(CustomAcpAgent),
}

/// Registry entries that are Zuse's own built-in providers.
const BUILT_IN: [(&str, HarnessId, &str); 8] = [
    ("claude-acp", HarnessId::ClaudeCode, "Claude Code"),
    ("codex-acp", HarnessId::Codex, "Codex"),
    ("cursor", HarnessId::Cursor, "Cursor"),
    ("devin", HarnessId::Devin, "Devin"),
    ("grok-build", HarnessId::Grok, "Grok"),
    ("opencode", HarnessId::Opencode, "OpenCode"),
    ("pi-acp", HarnessId::Pi, "Pi"),
    ("antigravity-acp", HarnessId::Antigravity, "Antigravity"),
];

pub fn built_in(registry_id: &str) -> Option<HarnessId> {
    BUILT_IN
        .iter()
        .find(|(id, ..)| *id == registry_id)
        .map(|(_, harness, _)| *harness)
}

/// The offline list: only the providers Zuse already ships.
pub fn fallback() -> Vec<RegistryAgent> {
    let mut agents: Vec<_> = BUILT_IN
        .iter()
        .map(|(id, _, name)| RegistryAgent {
            id: (*id).into(),
            name: (*name).into(),
            description: "Built in to Zuse".into(),
            ..Default::default()
        })
        .collect();
    agents.sort_by_key(|agent| agent.name.to_lowercase());
    agents
}

pub fn parse(bytes: &[u8]) -> Result<Vec<RegistryAgent>, String> {
    let registry: Registry = serde_json::from_slice(bytes).map_err(|error| error.to_string())?;
    let mut agents: Vec<_> = registry
        .agents
        .into_iter()
        .filter(|agent| !agent.id.is_empty() && !agent.name.trim().is_empty())
        .collect();
    agents.sort_by_key(|agent| agent.name.to_lowercase());
    agents.dedup_by(|a, b| a.id == b.id);
    Ok(agents)
}

/// The custom ACP identity a registry entry is added under.
pub fn custom_id(registry_id: &str) -> String {
    let mut slug = String::new();
    for ch in registry_id.chars() {
        let ch = ch.to_ascii_lowercase();
        if ch.is_ascii_lowercase() || ch.is_ascii_digit() {
            slug.push(ch);
        } else if !slug.is_empty() && !slug.ends_with('-') {
            slug.push('-');
        }
    }
    let slug = slug.trim_end_matches('-');
    let slug = slug.strip_suffix("-acp").unwrap_or(slug);
    let mut slug: String = slug.chars().take(96).collect();
    if slug.is_empty() {
        slug = "agent".into();
    }
    format!("acp-{slug}")
}

/// This machine's registry platform key (`darwin-aarch64`, `linux-x86_64`…).
pub fn platform() -> String {
    let os = match std::env::consts::OS {
        "macos" => "darwin",
        other => other,
    };
    format!("{os}-{}", std::env::consts::ARCH)
}

/// How to offer `agent` on `platform`.
pub fn offer(agent: &RegistryAgent, platform: &str) -> Option<Offer> {
    if let Some(harness) = built_in(&agent.id) {
        return Some(Offer::BuiltIn(harness));
    }
    let id = HarnessId::try_from(custom_id(&agent.id)).ok()?;
    let custom = |command: &str, args: Vec<String>, env: &BTreeMap<String, String>| {
        let agent = CustomAcpAgent {
            id,
            name: agent.name.trim().to_owned(),
            command: command.to_owned(),
            args,
            env: env.clone(),
            model_ids: Vec::new(),
        };
        agent.validate().ok().map(|_| agent)
    };
    if let Some(package) = &agent.distribution.npx {
        let mut args = vec!["-y".to_owned(), package.package.clone()];
        args.extend(package.args.iter().cloned());
        return custom("npx", args, &package.env).map(Offer::Add);
    }
    if let Some(package) = &agent.distribution.uvx {
        let mut args = vec![package.package.clone()];
        args.extend(package.args.iter().cloned());
        return custom("uvx", args, &package.env).map(Offer::Add);
    }
    let Some(binary) = agent.distribution.binary.get(platform) else {
        let local = agent.distribution.local.as_ref()?;
        return custom(&local.command, local.args.clone(), &local.env).map(Offer::Add);
    };
    // Installed by hand, the executable is on PATH under its own name.
    let name = binary
        .cmd
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(&binary.cmd)
        .to_owned();
    custom(&name, binary.args.clone(), &binary.env).map(Offer::Manual)
}

/// Case-insensitive match on the visible name and description.
pub fn matches(agent: &RegistryAgent, query: &str) -> bool {
    let query = query.trim().to_lowercase();
    query.is_empty()
        || format!("{} {}", agent.name, agent.description)
            .to_lowercase()
            .contains(&query)
}

/// Monochrome registry icons draw in `currentColor`; paint them in `color`
/// (`#rrggbb`) so they read on either theme.
pub fn tint_icon(svg: &str, color: &str) -> String {
    svg.replace("currentColor", color)
}
