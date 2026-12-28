//! The policy an administrator puts on a computer, as the engine enforces it
//! and clients show it. `zuse-policy` reads it; everything here is the
//! decision itself, so a client never judges a rule differently.
use crate::{HarnessId, SandboxLevel};
use serde::{Deserialize, Serialize};

/// Streams [`ManagedPolicy`]: the one in force, then each change.
pub const WATCH: &str = "WatchManagedPolicy";

/// The [`Rules::allowed_agents`] entry for every agent a person added.
pub const CUSTOM_AGENTS: &str = "custom";

/// The model option the engine sets on a run whose agent must not load the
/// MCP servers from its own settings. Only the host writes it.
pub const OWN_MCP_SERVERS_OPTION: &str = "zuseOwnMcpServers";

/// Something a policy can turn off for a whole computer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Capability {
    /// Other devices, and cloud chats, reaching this computer.
    RemoteAccess,
    CloudComputers,
    /// Showing chats, pages and previews to other people.
    Sharing,
    PluginsAndMcp,
    AutomaticUpdates,
    UsageData,
    /// A newer engine's; this build has nothing to show for it.
    #[serde(other)]
    Unknown,
}

impl Capability {
    pub const ALL: [Self; 6] = [
        Self::RemoteAccess,
        Self::CloudComputers,
        Self::Sharing,
        Self::PluginsAndMcp,
        Self::AutomaticUpdates,
        Self::UsageData,
    ];

    /// The rule's name in a policy.
    pub fn rule(self) -> &'static str {
        match self {
            Self::RemoteAccess => "remoteAccess",
            Self::CloudComputers => "cloudComputers",
            Self::Sharing => "sharing",
            Self::PluginsAndMcp => "pluginsAndMcp",
            Self::AutomaticUpdates => "automaticUpdates",
            Self::UsageData => "usageData",
            Self::Unknown => "",
        }
    }

    fn refused(self) -> &'static str {
        match self {
            Self::RemoteAccess => "remote access to this computer",
            Self::CloudComputers => "cloud computers",
            Self::Sharing => "sharing from this computer",
            Self::PluginsAndMcp => "plugins and MCP servers",
            Self::AutomaticUpdates => "automatic updates",
            Self::UsageData => "sending usage data",
            Self::Unknown => "this",
        }
    }
}

/// What a policy allows. The default allows everything: a rule only ever
/// takes something away.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Rules {
    /// Agent ids, and [`CUSTOM_AGENTS`]. `None` allows every agent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allowed_agents: Option<Vec<String>>,
    /// Model ids; one ending in `*` allows every id that starts like it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allowed_models: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_access: Option<SandboxLevel>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub blocked: Vec<Capability>,
}

impl Rules {
    /// Every rule at its strictest: what a policy nobody can read means.
    pub fn strictest() -> Self {
        Self {
            allowed_agents: Some(Vec::new()),
            allowed_models: Some(Vec::new()),
            max_access: Some(SandboxLevel::WorkspaceWrite),
            blocked: Capability::ALL.to_vec(),
        }
    }

    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    pub fn allows(&self, capability: Capability) -> bool {
        !self.blocked.contains(&capability)
    }

    pub fn block(&mut self, capability: Capability) {
        if self.allows(capability) {
            self.blocked.push(capability);
            self.blocked.sort();
        }
    }

    pub fn allows_agent(&self, agent: HarnessId) -> bool {
        let Some(allowed) = &self.allowed_agents else {
            return true;
        };
        let id = match agent {
            HarnessId::CustomAcp(_) => CUSTOM_AGENTS.to_owned(),
            // The same agent, through a local proxy.
            HarnessId::ClaudeProxy => agent_id(HarnessId::ClaudeCode),
            agent => agent_id(agent),
        };
        allowed.contains(&id)
    }

    pub fn allows_model(&self, model: &str) -> bool {
        self.allowed_models
            .as_ref()
            .is_none_or(|allowed| allowed.iter().any(|pattern| covers(pattern, model)))
    }

    /// `level`, or the highest one allowed when it is above that.
    pub fn clamp_access(&self, level: SandboxLevel) -> SandboxLevel {
        match self.max_access {
            Some(max) if rank(level) > rank(max) => max,
            _ => level,
        }
    }

    pub fn allows_access(&self, level: SandboxLevel) -> bool {
        self.clamp_access(level) == level
    }

    /// Both at once: only what each of them allows.
    pub fn stricter(&self, other: &Self) -> Self {
        let mut blocked = [self.blocked.clone(), other.blocked.clone()].concat();
        blocked.sort();
        blocked.dedup();
        Self {
            allowed_agents: both(&self.allowed_agents, &other.allowed_agents, |a, b| {
                (a == b).then(|| a.to_owned())
            }),
            allowed_models: both(&self.allowed_models, &other.allowed_models, |a, b| {
                if covers(a, b) {
                    Some(b.to_owned())
                } else {
                    covers(b, a).then(|| a.to_owned())
                }
            }),
            max_access: match (self.max_access, other.max_access) {
                (Some(a), Some(b)) => Some(if rank(a) < rank(b) { a } else { b }),
                (a, b) => a.or(b),
            },
            blocked,
        }
    }
}

fn both(
    a: &Option<Vec<String>>,
    b: &Option<Vec<String>>,
    shared: impl Fn(&str, &str) -> Option<String>,
) -> Option<Vec<String>> {
    let (Some(a), Some(b)) = (a, b) else {
        return a.clone().or_else(|| b.clone());
    };
    let mut kept: Vec<String> = a
        .iter()
        .flat_map(|a| b.iter().filter_map(|b| shared(a, b)))
        .collect();
    kept.sort();
    kept.dedup();
    Some(kept)
}

/// Whether `pattern` allows everything `model` names. `model` may be a
/// pattern itself.
fn covers(pattern: &str, model: &str) -> bool {
    match pattern.strip_suffix('*') {
        Some(start) => model
            .get(..start.len())
            .is_some_and(|head| head.eq_ignore_ascii_case(start)),
        None => pattern.eq_ignore_ascii_case(model),
    }
}

fn rank(level: SandboxLevel) -> u8 {
    match level {
        SandboxLevel::WorkspaceWrite => 0,
        SandboxLevel::Auto => 1,
        SandboxLevel::DangerFullAccess => 2,
    }
}

/// An agent's id as policies, requests and settings write it.
pub fn agent_id(agent: HarnessId) -> String {
    String::from(agent)
}

/// What became of the policy on a computer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PolicyState {
    Applied,
    /// People who use this computer could change it, so none of it counts.
    Refused,
    /// There is none.
    #[default]
    #[serde(other)]
    None,
}

/// Something wrong with a policy, for the administrator.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Problem {
    /// The rule it is about; `None` when it is the whole policy.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rule: Option<String>,
    pub message: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ManagedPolicy {
    pub state: PolicyState,
    /// Where it was read from, or would be.
    pub source: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub organization: Option<String>,
    pub rules: Rules,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub problems: Vec<Problem>,
}

impl ManagedPolicy {
    /// Why `capability` can't be used, or `Ok` when it can.
    pub fn require(&self, capability: Capability) -> Result<(), String> {
        if self.rules.allows(capability) {
            Ok(())
        } else {
            Err(self.refusal(capability.refused()))
        }
    }

    pub fn require_agent(&self, agent: HarnessId) -> Result<(), String> {
        if self.rules.allows_agent(agent) {
            Ok(())
        } else {
            Err(self.refusal(&format!("the agent “{}”", agent_id(agent))))
        }
    }

    /// `None` is whatever the agent picks itself, which nobody can judge.
    pub fn require_model(&self, model: Option<&str>) -> Result<(), String> {
        match model {
            Some(model) if !self.rules.allows_model(model) => {
                Err(self.refusal(&format!("the model “{model}”")))
            }
            None if self.rules.allowed_models.is_some() => {
                Err(self.refusal("the model this agent picks"))
            }
            _ => Ok(()),
        }
    }

    pub fn require_access(&self, level: SandboxLevel) -> Result<(), String> {
        if self.rules.allows_access(level) {
            Ok(())
        } else {
            Err(self.refusal("this access level"))
        }
    }

    fn refusal(&self, what: &str) -> String {
        let who = self.organization.as_deref().unwrap_or("Your organization");
        format!("{who} doesn’t allow {what}. A policy on this computer sets this.")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(items: &[&str]) -> Option<Vec<String>> {
        Some(items.iter().map(|item| (*item).to_owned()).collect())
    }

    #[test]
    fn no_rules_allow_everything_and_the_strictest_allow_nothing() {
        let open = Rules::default();
        let shut = Rules::strictest();
        for capability in Capability::ALL {
            assert!(open.allows(capability));
            assert!(!shut.allows(capability));
        }
        assert!(open.allows_agent(HarnessId::Codex) && open.allows_model("any"));
        assert!(!shut.allows_agent(HarnessId::Codex) && !shut.allows_model("any"));
        assert_eq!(
            shut.clamp_access(SandboxLevel::DangerFullAccess),
            SandboxLevel::WorkspaceWrite
        );
    }

    #[test]
    fn an_agent_someone_added_is_only_allowed_as_custom() {
        let custom = HarnessId::try_from("acp-mine".to_owned()).unwrap();
        let mut rules = Rules {
            allowed_agents: list(&["claude-code", "acp-mine"]),
            ..Rules::default()
        };
        assert!(rules.allows_agent(HarnessId::ClaudeCode));
        assert!(rules.allows_agent(HarnessId::ClaudeProxy));
        assert!(!rules.allows_agent(HarnessId::Codex));
        assert!(!rules.allows_agent(custom));
        rules.allowed_agents = list(&["custom"]);
        assert!(rules.allows_agent(custom));
    }

    #[test]
    fn a_model_pattern_covers_what_starts_like_it() {
        let rules = Rules {
            allowed_models: list(&["claude-*", "gpt-5"]),
            ..Rules::default()
        };
        for allowed in ["claude-opus", "Claude-Opus", "gpt-5", "GPT-5"] {
            assert!(rules.allows_model(allowed), "{allowed}");
        }
        for refused in ["gpt-5-mini", "claude", "", "clé"] {
            assert!(!rules.allows_model(refused), "{refused}");
        }
    }

    #[test]
    fn two_policies_together_allow_only_what_both_do() {
        let a = Rules {
            allowed_agents: list(&["claude-code", "codex"]),
            allowed_models: list(&["claude-*", "gpt-5"]),
            max_access: Some(SandboxLevel::Auto),
            blocked: vec![Capability::Sharing],
        };
        let b = Rules {
            allowed_agents: list(&["codex", "zuse"]),
            allowed_models: list(&["claude-opus*", "gpt-*"]),
            max_access: Some(SandboxLevel::WorkspaceWrite),
            blocked: vec![Capability::UsageData, Capability::Sharing],
        };
        let both = Rules {
            allowed_agents: list(&["codex"]),
            allowed_models: list(&["claude-opus*", "gpt-5"]),
            max_access: Some(SandboxLevel::WorkspaceWrite),
            blocked: vec![Capability::Sharing, Capability::UsageData],
        };
        assert_eq!(a.stricter(&b), both);
        assert_eq!(b.stricter(&a), both);
        assert_eq!(a.stricter(&Rules::default()), a);
        assert_eq!(a.stricter(&Rules::strictest()), Rules::strictest());
    }

    #[test]
    fn a_newer_engines_capability_still_reads() {
        let policy: ManagedPolicy = serde_json::from_str(
            r#"{"state":"applied","rules":{"blocked":["sharing","teleport"]},"later":1}"#,
        )
        .unwrap();
        assert!(!policy.rules.allows(Capability::Sharing));
        assert!(policy.rules.allows(Capability::UsageData));
        assert!(policy.require(Capability::Sharing).is_err());
    }
}
