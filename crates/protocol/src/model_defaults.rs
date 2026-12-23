//! Which models a provider starts with turned off.
//!
//! Pickers offer the current generation. Older releases stay installed and
//! usable, but the user turns them on in Settings → Providers → Models.
//! When a new generation ships, raise the floors here; every surface that
//! lists models through the engine follows.
//!
//! OpenCode is different: it lists whatever its own logins report, so its
//! closed models (Claude, GPT, …) start off unless the account has an
//! OpenCode subscription, which is what makes OpenCode itself offer them.
use std::collections::HashSet;

use crate::HarnessId;
use crate::model_offer::closed_model;

/// The oldest Claude release each family still offers. A family listed with
/// `None` is off altogether; one not listed is new to us and stays on.
const CLAUDE: [(&str, Option<Version>); 4] = [
    ("fable", Some((5, 2))),
    ("opus", Some((5, 5))),
    ("sonnet", Some((5, 5))),
    ("haiku", None),
];
/// The oldest GPT release still offered, whatever its tier (Astra, Sol, …).
const GPT: Version = (6, 1);

type Version = (u32, u32);

/// The ids in `catalog` that start turned off for `harness`. Empty when that
/// would leave nothing to pick (an older CLI that lists only old models).
pub fn off_by_default(harness: HarnessId, catalog: &[&str]) -> HashSet<String> {
    let subscribed = harness == HarnessId::Opencode && opencode_subscribed(catalog);
    let off: HashSet<String> = catalog
        .iter()
        .filter(|id| match harness {
            HarnessId::ClaudeCode | HarnessId::Codex => superseded(id),
            // The user's own ChatGPT, Claude and API logins. Credit models
            // are the server's list and follow `model_offer`.
            HarnessId::Zuse => !crate::cloud_launch::is_credit_model(id) && superseded(id),
            HarnessId::Opencode => !subscribed && closed_model(id),
            _ => false,
        })
        .map(|id| (*id).to_owned())
        .collect();
    if catalog.iter().all(|id| off.contains(*id)) {
        HashSet::new()
    } else {
        off
    }
}

/// OpenCode lists its own paid models only for an account that can use them;
/// without one its `opencode` provider carries just the free models.
fn opencode_subscribed(catalog: &[&str]) -> bool {
    catalog.iter().any(|id| {
        id.split_once('/').is_some_and(|(provider, model)| {
            provider == "opencode-go" || (provider == "opencode" && closed_model(model))
        })
    })
}

/// Whether a Claude or GPT id names a release older than the ones offered.
fn superseded(id: &str) -> bool {
    let id = id.rsplit('/').next().unwrap_or(id).to_ascii_lowercase();
    let id = id.strip_suffix("[1m]").unwrap_or(&id);
    if let Some(rest) = id.strip_prefix("claude-") {
        let mut parts = rest.split('-');
        let family = parts.next().unwrap_or_default();
        // "claude-3-5-sonnet": before families led the name.
        if family.parse::<u32>().is_ok() {
            return true;
        }
        let Some((_, floor)) = CLAUDE.iter().find(|(name, _)| *name == family) else {
            return false;
        };
        let Some(floor) = floor else {
            return true;
        };
        let Some(major) = parts.next().and_then(|part| part.parse().ok()) else {
            return false;
        };
        // A long number is a snapshot date, not a minor version.
        let minor = parts
            .next()
            .filter(|part| part.len() <= 2)
            .and_then(|part| part.parse().ok())
            .unwrap_or(0);
        return (major, minor) < *floor;
    }
    if let Some(rest) = id.strip_prefix("gpt-") {
        let version = rest.split('-').next().unwrap_or_default();
        if version == "daybreak" {
            return true;
        }
        let (major, minor) = version.split_once('.').unwrap_or((version, "0"));
        return match (major.parse(), minor.parse()) {
            (Ok(major), Ok(minor)) => (major, minor) < GPT,
            _ => false,
        };
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn on(harness: HarnessId, catalog: &[&str]) -> Vec<String> {
        let off = off_by_default(harness, catalog);
        catalog
            .iter()
            .filter(|id| !off.contains(**id))
            .map(|id| (*id).to_owned())
            .collect()
    }

    #[test]
    fn claude_offers_the_current_releases_only() {
        assert_eq!(
            on(
                HarnessId::ClaudeCode,
                &[
                    "claude-opus-4-8[1m]",
                    "claude-fable-5-2",
                    "claude-fable-5-1",
                    "claude-fable-5",
                    "claude-opus-5-6",
                    "claude-opus-5-5",
                    "claude-opus-5",
                    "claude-opus-4-7",
                    "claude-sonnet-5-6",
                    "claude-sonnet-5-5",
                    "claude-sonnet-5",
                    "claude-haiku-5-5",
                    "claude-haiku-4-5-20251001",
                    "claude-3-5-sonnet-20241022",
                    "my-proxy-model",
                    "claude-opus-6",
                ]
            ),
            [
                "claude-fable-5-2",
                "claude-opus-5-6",
                "claude-opus-5-5",
                "claude-sonnet-5-6",
                "claude-sonnet-5-5",
                "my-proxy-model",
                "claude-opus-6",
            ]
        );
    }

    #[test]
    fn gpt_offers_6_1_and_newer_in_codex_and_the_zuse_agent() {
        let ids = [
            "gpt-6.3-astra",
            "gpt-6.2-sol",
            "gpt-6.1-terra",
            "gpt-6-astra",
            "gpt-6-luna",
            "gpt-5.6-luna",
            "gpt-daybreak-blue-latest",
            "gpt-7",
            "gpt-oss-120b",
        ];
        let kept = [
            "gpt-6.3-astra",
            "gpt-6.2-sol",
            "gpt-6.1-terra",
            "gpt-7",
            "gpt-oss-120b",
        ];
        assert_eq!(on(HarnessId::Codex, &ids), kept);
        let native: Vec<String> = ids.iter().map(|id| format!("chatgpt/{id}")).collect();
        let mut native: Vec<&str> = native.iter().map(String::as_str).collect();
        native.push("managed/claude-sonnet-5");
        let mut expected: Vec<String> = kept.iter().map(|id| format!("chatgpt/{id}")).collect();
        expected.push("managed/claude-sonnet-5".into());
        assert_eq!(on(HarnessId::Zuse, &native), expected);
    }

    #[test]
    fn opencode_offers_closed_models_only_with_its_subscription() {
        let free = [
            "opencode/big-pickle",
            "anthropic/claude-fable-5-2",
            "openai/gpt-6.3-astra",
            "openrouter/qwen4",
        ];
        assert_eq!(
            on(HarnessId::Opencode, &free),
            ["opencode/big-pickle", "openrouter/qwen4"]
        );
        let mut paid = free.to_vec();
        paid.push("opencode/claude-opus-5-5");
        assert_eq!(on(HarnessId::Opencode, &paid).len(), paid.len());
    }

    #[test]
    fn a_catalog_of_only_old_models_stays_on_and_other_agents_are_untouched() {
        assert_eq!(on(HarnessId::Codex, &["gpt-5.5", "gpt-5.4"]).len(), 2);
        assert_eq!(on(HarnessId::Devin, &["claude-opus-4-8", "x"]).len(), 2);
    }
}
