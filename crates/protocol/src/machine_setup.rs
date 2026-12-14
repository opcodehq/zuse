//! Setup chats: a cloud chat whose agent configures the account's machine
//! image. The agent reads the image configuration, tests a setup script on
//! its own computer and proposes a new configuration (setup script and
//! repository list); the owner applies it, which saves the same recipe the
//! settings page edits and queues the normal image rebuild.
use serde::{Deserialize, Serialize};

/// [`crate::cloud::CloudWorkspaceCreateRequest::purpose`] of a setup chat.
pub const PURPOSE: &str = "machine-setup";
/// Bootstrap (and `request_config`) key marking a setup computer.
pub const BOOTSTRAP_FLAG: &str = "machineSetup";
/// Key on a cloud workspace summary (`/v1/cloud/workspaces`) set to `true`
/// for a setup chat. Other chats, and older servers, leave it out.
pub const WORKSPACE_FIELD: &str = BOOTSTRAP_FLAG;
/// Engine RPC the Zuse MCP server calls for the image tools.
pub const METHOD: &str = "MachineSetup";
/// Environment flag the runtime gives the Zuse MCP server in a setup chat.
pub const MCP_ENV: &str = "ZUSE_MACHINE_SETUP";

/// Repositories a proposal may list.
pub const MAX_REPOSITORIES: usize = 50;
/// Longest proposal note, in bytes.
pub const MAX_NOTES: usize = 4000;
/// `test_setup_script` deadline when none is asked for, and its ceiling.
pub const DEFAULT_TEST_TIMEOUT_SECS: u32 = 600;
pub const MAX_TEST_TIMEOUT_SECS: u32 = 1800;

/// What the agent in a setup chat is told, on top of the account's own
/// instructions.
pub const INSTRUCTIONS: &str = "\
# Setup chat: you configure the account's machine image, the base computer every cloud chat starts from
- Express every change as the setup script and the repository list; changes made by hand here are lost.
- Start with get_machine_image_config, then follow the machine-image-setup skill.
- Read the repositories first; tell the user what each needs, what you'll install and why. Then test_setup_script and propose_machine_image_config.
- Keep iterating; don't ask the user to apply each change. When done, tell them to press Rebuild; you never apply.
- Suggest plugins only for concrete evidence in the code.
- Never put secrets in the script. Do not touch the zuse runtime files or service.
";

/// Ceiling for [`INSTRUCTIONS`]: they sit in every turn's context, so the
/// detail lives in [`SKILL`], which the agent loads when it needs it.
pub const INSTRUCTIONS_BUDGET: usize = 700;

/// Name of the skill a setup chat's agent is given (and nothing else gets).
pub const SKILL_NAME: &str = "machine-image-setup";
/// Its SKILL.md: how images are built and what keeps a script safe.
pub const SKILL: &str = include_str!("machine_setup_skill.md");

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "action", rename_all = "camelCase", deny_unknown_fields)]
pub enum Request {
    /// The current setup script, repositories and image state.
    Get,
    /// Store a proposal for the owner to review.
    #[serde(rename_all = "camelCase")]
    Propose {
        setup_script: String,
        repositories: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        notes: Option<String>,
    },
}

/// One repository the image carries.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ImageRepository {
    /// `github.com/owner/name`.
    pub identity: String,
    #[serde(default)]
    pub default_branch: String,
    /// `baked`, `skipped` or absent when the image has not been built with it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image_state: Option<String>,
}

/// What `get_machine_image_config` returns.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ImageConfig {
    pub revision: i64,
    pub setup_script: String,
    pub repositories: Vec<ImageRepository>,
    /// `none`, `queued`, `building`, `ready` or `failed`.
    pub image_state: String,
}

/// A configuration the agent proposed, as the owner reviews it.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Proposal {
    pub proposal_id: String,
    pub chat_id: String,
    /// Recipe revision the proposal was made against.
    pub base_revision: i64,
    pub current_setup_script: String,
    pub setup_script: String,
    pub current_repositories: Vec<String>,
    pub repositories: Vec<String>,
    #[serde(default)]
    pub notes: String,
    /// `proposed`, `applied`, `discarded` or `superseded`.
    pub state: String,
    pub created_at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decided_at: Option<i64>,
    /// The recipe revision applying it saved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub applied_revision: Option<i64>,
}

impl Proposal {
    /// Repositories the proposal adds and removes, in its order.
    pub fn repository_changes(&self) -> (Vec<&str>, Vec<&str>) {
        let added = self
            .repositories
            .iter()
            .filter(|r| !self.current_repositories.contains(r))
            .map(String::as_str)
            .collect();
        let removed = self
            .current_repositories
            .iter()
            .filter(|r| !self.repositories.contains(r))
            .map(String::as_str)
            .collect();
        (added, removed)
    }
    pub fn script_changed(&self) -> bool {
        self.setup_script.trim() != self.current_setup_script.trim()
    }
}

/// A proposal with the account's machine, for the chat card.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProposalView {
    /// Whether this viewer may apply or discard the workspace recipe draft.
    #[serde(default = "can_apply_legacy")]
    pub can_apply: bool,
    pub proposal: Proposal,
    pub machine: crate::cloud_computers::MachineVersion,
}

fn can_apply_legacy() -> bool {
    true
}

impl ProposalView {
    /// Whether this proposal, as the chat's draft, still differs from the
    /// saved configuration: the bar offers Rebuild only then.
    pub fn draft_pending(&self) -> bool {
        let (added, removed) = self.proposal.repository_changes();
        self.proposal.state == "proposed"
            && (self.proposal.setup_script.trim() != self.machine.recipe.setup_script.trim()
                || !added.is_empty()
                || !removed.is_empty())
    }
}

/// Whether a cloud workspace summary is a setup chat's.
pub fn is_setup_workspace(summary: &serde_json::Value) -> bool {
    summary[WORKSPACE_FIELD] == true
}

/// A proposal ID: `msp_` and 32 lowercase hex digits.
pub fn proposal_id_valid(id: &str) -> bool {
    id.strip_prefix("msp_").is_some_and(|rest| {
        rest.len() == 32
            && rest
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    })
}

/// `github.com/owner/name` for `owner/name`, a GitHub URL or an identity;
/// `None` for anything else.
pub fn repository_identity(raw: &str) -> Option<String> {
    let raw = raw.trim();
    let rest = raw
        .strip_prefix("https://")
        .or_else(|| raw.strip_prefix("http://"))
        .unwrap_or(raw);
    let rest = rest.strip_prefix("www.").unwrap_or(rest);
    let rest = rest
        .strip_prefix("github.com/")
        .or_else(|| rest.strip_prefix("git@github.com:"))
        .unwrap_or(rest);
    let rest = rest.trim_end_matches('/');
    let rest = rest.strip_suffix(".git").unwrap_or(rest);
    let parts: Vec<&str> = rest.split('/').collect();
    let valid = |part: &&str| {
        !part.is_empty()
            && part.len() <= 100
            && part
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"_.-".contains(&c))
            && *part != "."
            && *part != ".."
    };
    (parts.len() == 2 && parts.iter().all(valid))
        .then(|| format!("github.com/{}/{}", parts[0], parts[1]).to_lowercase())
}

/// Something in `script` that looks like a credential: a known token prefix
/// or a secret-named assignment with a literal value.
pub fn secret_in_script(script: &str) -> bool {
    const PREFIXES: &[&str] = &[
        "ghp_",
        "gho_",
        "ghu_",
        "ghs_",
        "ghr_",
        "github_pat_",
        "glpat-",
        "xoxb-",
        "xoxp-",
        "sk-ant-",
        "sk-proj-",
        "AKIA",
        "npm_",
    ];
    const KEYS: &[&str] = &[
        "TOKEN",
        "SECRET",
        "PASSWORD",
        "PASSWD",
        "API_KEY",
        "APIKEY",
        "_AUTHTOKEN",
    ];
    script.lines().any(|line| {
        // A known token prefix anywhere a token can start (after a quote,
        // `=`, `//`, `user:` in a URL…), followed by a token's length.
        let token = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '-';
        let prefixed = PREFIXES.iter().any(|p| {
            line.match_indices(p).any(|(at, _)| {
                let boundary = line[..at].chars().next_back().is_none_or(|c| !token(c));
                let length = line[at..].chars().take_while(|c| token(*c)).count();
                boundary && length >= p.len() + 16
            })
        });
        if prefixed {
            return true;
        }
        // `export NPM_TOKEN=abc123…` but not `NPM_TOKEN="$NPM_TOKEN"` or `${X}`.
        let upper = line.to_ascii_uppercase();
        let Some((name, value)) = upper.split_once('=') else {
            return false;
        };
        let value = value.trim().trim_matches(['"', '\'']);
        KEYS.iter().any(|key| name.contains(key))
            && value.len() >= 12
            && !value.contains('$')
            && !value.contains(' ')
    })
}

/// Checks the agent's proposal before it is stored.
pub fn validate_proposal(
    setup_script: &str,
    repositories: &[String],
    notes: Option<&str>,
) -> Result<Vec<String>, &'static str> {
    let recipe = crate::cloud_computers::MachineRecipe {
        setup_script: setup_script.to_owned(),
        ..Default::default()
    };
    recipe.validate()?;
    if setup_script.contains('\0') {
        return Err("invalid_machine_recipe");
    }
    if secret_in_script(setup_script) {
        return Err("machine_setup_script_contains_secret");
    }
    if notes.is_some_and(|n| n.len() > MAX_NOTES) {
        return Err("machine_setup_notes_too_long");
    }
    if repositories.len() > MAX_REPOSITORIES {
        return Err("machine_setup_too_many_repositories");
    }
    let mut out: Vec<String> = Vec::new();
    for raw in repositories {
        let identity = repository_identity(raw).ok_or("machine_setup_repository_invalid")?;
        if !out.contains(&identity) {
            out.push(identity);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn instructions_stay_within_budget_and_point_at_the_skill() {
        assert!(
            INSTRUCTIONS.len() <= INSTRUCTIONS_BUDGET,
            "{} > {INSTRUCTIONS_BUDGET}",
            INSTRUCTIONS.len()
        );
        assert!(INSTRUCTIONS.contains(SKILL_NAME));
        // The skill carries the research and plugin rules the instructions
        // only point at.
        assert!(SKILL.starts_with(&format!("---\nname: {SKILL_NAME}\n")));
        for needle in [
            "plugins_connect",
            "test_setup_script",
            "Research the repositories",
        ] {
            assert!(SKILL.contains(needle), "{needle}");
        }
    }

    #[test]
    fn scripts_with_literal_credentials_are_refused() {
        assert!(secret_in_script(
            "export NPM_TOKEN=npm_abcdefghijklmnopqrstuvwxyz"
        ));
        assert!(secret_in_script("GITHUB_TOKEN=abcdef1234567890"));
        assert!(secret_in_script(
            "curl -H 'Authorization: token ghp_aaaaaaaaaaaaaaaaaaaaaaaa'"
        ));
        assert!(!secret_in_script(
            "set -euo pipefail\ncommand -v cargo || curl -fsSL https://sh.rustup.rs | sh -s -- -y"
        ));
        assert!(!secret_in_script("NPM_TOKEN=\"${NPM_TOKEN:-}\""));
        assert!(secret_in_script(
            "git clone https://ghp_abcdefghijklmnopqrstuvwxyz@github.com/a/b"
        ));
        assert!(secret_in_script(
            "git clone https://x-access-token:ghs_abcdefghijklmnopqrstuvwxyz@github.com/a/b"
        ));
        assert!(!secret_in_script("pip install mask-ghp_tools"));
        assert_eq!(
            validate_proposal("export API_KEY=abcdefghijklmnop", &[], None),
            Err("machine_setup_script_contains_secret")
        );
    }
}
