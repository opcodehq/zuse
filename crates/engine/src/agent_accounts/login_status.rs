//! Which agents can actually run here: the ones that only work signed in
//! need a live login, an API key in the environment, or (Claude) a saved
//! account a chat can run on.
//! The composer hides the rest; Settings still lists them with "Not signed
//! in" so they can be set up.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use zuse_protocol::HarnessId;

use super::{
    AgentAccounts, AgentAccountsConfig, cursor_key_usable, detect_antigravity_login, harness_slug,
    lock, parse_codex_auth, read_json, stores, str_field,
};

/// How long a list's view of live logins answers `ListHarnesses`. Every
/// switch, removal and sign-in relists, so this only bounds outside changes
/// (a login made in a terminal).
const FRESH: Duration = Duration::from_secs(20);

/// Agents that refuse to run without a login, and the environment variables
/// their CLIs accept in its place. Everything else (OpenCode's free models,
/// Pi, Kiro, custom ACP agents, Zuse) is never hidden.
fn requirement(harness: HarnessId) -> Option<&'static [&'static str]> {
    Some(match harness {
        HarnessId::ClaudeCode => &[
            "ANTHROPIC_API_KEY",
            "ANTHROPIC_AUTH_TOKEN",
            "CLAUDE_CODE_OAUTH_TOKEN",
        ],
        HarnessId::Codex => &["OPENAI_API_KEY", "CODEX_API_KEY"],
        HarnessId::Cursor => &["CURSOR_API_KEY"],
        HarnessId::Grok => &["XAI_API_KEY", "GROK_API_KEY"],
        HarnessId::Devin => &["DEVIN_API_KEY"],
        HarnessId::Antigravity => &["GEMINI_API_KEY", "GOOGLE_API_KEY"],
        HarnessId::Hermes => &[],
        _ => return None,
    })
}

/// Whether the environment alone lets `harness` run.
fn key_in_environment(harness: HarnessId, keys: &[&str]) -> bool {
    keys.iter().any(|key| env_set(key))
        || (harness == HarnessId::ClaudeCode
            && zuse_providers::claude::API_SWITCHES
                .iter()
                .any(|key| env_set(key)))
}

fn env_set(name: &str) -> bool {
    std::env::var_os(name).is_some_and(|v| !v.is_empty())
}

impl AgentAccountsConfig {
    /// Whether `harness` can run signed in, `None` for one that needs no
    /// login. Only looks at the login files: unlike [`AgentAccounts`] it
    /// saves no copy, asks no keychain for a secret and never goes online.
    pub(crate) async fn signed_in(&self, harness: HarnessId) -> Option<bool> {
        let keys = requirement(harness)?;
        let saved = match harness {
            HarnessId::ClaudeCode => {
                let live = read_json(&self.claude_config_file)
                    .and_then(|config| str_field(config.get("oauthAccount")?, "emailAddress"))
                    .is_some();
                live || self.has_saved_account(harness)
            }
            HarnessId::Codex => read_json(&self.codex_auth_file())
                .and_then(parse_codex_auth)
                .is_some(),
            HarnessId::Cursor => {
                read_json(&self.cursor_sdk_auth_file).is_some_and(|auth| cursor_key_usable(&auth))
            }
            HarnessId::Grok => read_json(&self.grok_home.join("auth.json"))
                .and_then(stores::parse_grok_auth)
                .is_some(),
            HarnessId::Devin => std::fs::read_to_string(&self.devin_credentials_file)
                .ok()
                .and_then(|text| stores::parse_devin_toml(&text))
                .and_then(stores::parse_devin_credentials)
                .is_some(),
            HarnessId::Antigravity => match &self.antigravity_home {
                Some(home) => detect_antigravity_login(home, self.antigravity_keychain)
                    .await
                    .is_some(),
                None => false,
            },
            HarnessId::Hermes => read_json(&self.hermes_home.join("auth.json"))
                .and_then(|auth| {
                    let provider = str_field(&auth, "active_provider")?;
                    let logins = auth.get("credential_pool")?.get(provider)?.as_array()?;
                    Some(!logins.is_empty())
                })
                .unwrap_or(false),
            _ => false,
        };
        Some(saved || key_in_environment(harness, keys))
    }

    fn has_saved_account(&self, harness: HarnessId) -> bool {
        std::fs::read_dir(self.root_dir().join(harness_slug(harness))).is_ok_and(|entries| {
            entries
                .flatten()
                .any(|entry| entry.path().extension().is_some_and(|ext| ext == "json"))
        })
    }
}

#[derive(Default)]
pub(super) struct LoginCache {
    at: Option<Instant>,
    signed_in: HashSet<HarnessId>,
}

impl AgentAccounts {
    /// Record which agents a fresh list found signed in, counting a saved
    /// Claude account a chat can switch to.
    pub(super) fn note_logins(&self, accounts: &[zuse_protocol::AgentAccount]) {
        let mut cache = lock(&self.inner.logins);
        cache.signed_in = accounts
            .iter()
            .filter(|a| a.active || (a.harness == HarnessId::ClaudeCode && a.switchable))
            .map(|a| a.harness)
            .collect();
        cache.at = Some(Instant::now());
    }

    /// For each agent that needs a login: whether it can run right now.
    pub async fn login_status(&self) -> HashMap<HarnessId, bool> {
        let stale = lock(&self.inner.logins)
            .at
            .is_none_or(|at| at.elapsed() > FRESH);
        if stale && let Err(error) = self.list(false).await {
            tracing::debug!(%error, "login status refresh failed");
        }
        let signed_in = lock(&self.inner.logins).signed_in.clone();
        let all = [
            HarnessId::ClaudeCode,
            HarnessId::Codex,
            HarnessId::Cursor,
            HarnessId::Grok,
            HarnessId::Devin,
            HarnessId::Antigravity,
            HarnessId::Hermes,
        ];
        all.into_iter()
            .filter_map(|harness| {
                let keys = requirement(harness)?;
                let usable = signed_in.contains(&harness) || key_in_environment(harness, keys);
                Some((harness, usable))
            })
            .collect()
    }
}
