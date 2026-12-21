//! Which models a chat may offer and run, given where it runs.
//!
//! The one rule the pickers, the engine and the server share:
//!
//! - A chat on a cloud computer offers every credit model the server lists,
//!   with an Unlimited mark on the ones the account's add-on covers.
//! - A chat on the user's own computer never offers a credit model. It offers
//!   an Unlimited model only when the account's add-on covers it, and the
//!   server serves it on the add-on, never on credits.
//! - A closed model (Claude, GPT, Gemini, Grok, ...) is never Unlimited,
//!   whatever a catalogue says.
//! - A plan-only model (one the credits upstream cannot serve) is offered
//!   only where the add-on covers it, in either placement.
//!
//! Models that are not credit models (agent subscriptions, API keys, local
//! models) are outside this rule: they are always offered.
use crate::cloud_launch::is_credit_model;

/// Where a chat runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Placement {
    /// The user's own computer.
    Local,
    /// A cloud computer.
    Cloud,
}

/// Whether a chat at `placement` may offer and run `model`. `unlimited`: the
/// server says the account's add-on covers it. `plan_only`: the model runs
/// only on the add-on, never on credits. Clients pass `false`: the server
/// never lists a plan-only model to an account its add-on does not cover.
pub fn offered(placement: Placement, model: &str, unlimited: bool, plan_only: bool) -> bool {
    if !is_credit_model(model) {
        return true;
    }
    match placement {
        Placement::Cloud => unlimited || !plan_only,
        Placement::Local => unlimited && plan_eligible(model),
    }
}

/// Whether `model` (a catalogue id, with or without its `managed/` prefix)
/// may ever run on the Unlimited add-on. Closed models never do: the add-on's
/// provider bills those to Zuse at list price.
pub fn plan_eligible(model: &str) -> bool {
    !closed_model(model.strip_prefix("managed/").unwrap_or(model))
}

/// A closed model family. Matches a maker prefix (`anthropic/…`) or the
/// model's own name (`claude-…`, `gpt-…`).
pub fn closed_model(id: &str) -> bool {
    let id = id.trim().to_ascii_lowercase();
    let (maker, name) = id.split_once('/').unwrap_or(("", id.as_str()));
    matches!(
        maker,
        "anthropic" | "openai" | "google" | "x-ai" | "xai" | "cohere"
    ) || ["claude", "gpt", "gemini", "grok", "o1", "o3", "o4"]
        .iter()
        .any(|family| name.starts_with(family))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_chats_never_offer_credit_models() {
        assert!(!offered(Placement::Local, "managed/kimi-k3", false, false));
        assert!(!offered(
            Placement::Local,
            "managed/deepseek-v4.1-flash",
            false,
            false
        ));
    }

    #[test]
    fn local_chats_offer_unlimited_open_models_only() {
        assert!(offered(
            Placement::Local,
            "managed/kimi-k3.1-pro",
            true,
            false
        ));
        assert!(offered(
            Placement::Local,
            "managed/qwen4-35b-a3b",
            true,
            false
        ));
        // A closed model marked Unlimited by mistake is still never offered.
        assert!(!offered(
            Placement::Local,
            "managed/claude-sonnet-5",
            true,
            false
        ));
        assert!(!offered(
            Placement::Local,
            "managed/openai/gpt-6.1",
            true,
            false
        ));
    }

    #[test]
    fn plan_only_models_are_offered_only_where_the_add_on_covers_them() {
        for placement in [Placement::Local, Placement::Cloud] {
            assert!(offered(placement, "managed/kimi-k3.1-pro", true, true));
            assert!(!offered(placement, "managed/kimi-k3.1-pro", false, true));
        }
    }

    #[test]
    fn cloud_chats_offer_every_credit_model() {
        assert!(offered(Placement::Cloud, "managed/kimi-k3", false, false));
        assert!(offered(Placement::Cloud, "managed/kimi-k3", true, false));
        assert!(offered(
            Placement::Cloud,
            "managed/claude-sonnet-5",
            false,
            false
        ));
    }

    #[test]
    fn models_outside_credits_are_always_offered() {
        for placement in [Placement::Local, Placement::Cloud] {
            assert!(offered(placement, "claude-sonnet-5", false, false));
            assert!(offered(placement, "chatgpt/gpt-6.1", false, false));
            assert!(offered(placement, "local/ollama/qwen", false, false));
        }
    }

    #[test]
    fn closed_models_are_never_plan_eligible() {
        for id in [
            "anthropic/claude-opus",
            "claude-sonnet-5",
            "openai/gpt-6",
            "gpt-6.1",
            "google/gemini-3",
            "x-ai/grok-5",
            "o3-mini",
        ] {
            assert!(closed_model(id), "{id}");
            assert!(!plan_eligible(&format!("managed/{id}")), "{id}");
        }
        for id in [
            "qwen/qwen4-35b-a3b",
            "z-ai/glm-5.3-flash",
            "deepseek-v4.1-flash",
            "moonshotai/kimi-k3.1-pro",
        ] {
            assert!(!closed_model(id), "{id}");
            assert!(plan_eligible(id), "{id}");
        }
    }
}
