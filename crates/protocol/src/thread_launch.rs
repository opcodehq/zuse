//! What a thread an Intern starts runs on. The Intern decides: the agent and
//! model it names are what the thread launches on, or the thread is refused.
//! Nothing here ever puts another model in their place.
//!
//! The server (a thread on its own computer) and the engine (the Intern's
//! preflight, and threads on the Intern's own device) all call [`choose`], so
//! there is one answer to what was asked and one wording of a refusal.
use crate::cloud_catalog::CloudAgentCatalog;
use crate::cloud_launch::{Billing, Refusal, check_options, cloud_agent, option_valid};
use crate::interns::InternModel;
use crate::{ChatConfig, HarnessId, ReasoningLevel};
use serde::{Deserialize, Serialize};

/// Why the server refuses a thread for what it would run on, besides the
/// [`Refusal`] codes: a sign-in the member can't use or a model the workspace
/// or its plan does not allow. Repeating the request can't change the answer,
/// so the Intern is told instead.
pub const REFUSALS: &[&str] = &[
    "launch_no_agent_connected",
    "launch_agent_not_connected",
    "launch_model_unavailable",
    "launch_credits_need_pick",
    "launch_reasoning_invalid",
    "launch_model_option_invalid",
    "agent_connection_required",
    "agent_connection_reconnect_required",
    "agent_connection_personal_only",
    "agent_connection_not_owned",
    "agent_connection_owner_mismatch",
    "cloud_task_agent_not_installed",
    "workspace_model_connection_required_for_shared_edit",
    "workspace_model_personal_history_requires_new_chat",
    "workspace_model_not_allowed",
    "managed_inference_not_enabled",
    "managed_inference_subscription_required",
];

/// The server could not read what the asked agent offers now, so it can't tell
/// whether the thread can run. Never a refusal: the same request is tried
/// again and starts once the list is back.
pub const UNREAD: &str = "thread_models_unread";

/// What a thread can run on now.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadModels {
    #[serde(flatten)]
    pub catalog: CloudAgentCatalog,
    /// Agents whose list could not be read just now, by who pays: `zuse` for
    /// credits. `catalog` may lack models they offer.
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "crate::skew::known_items"
    )]
    pub unread: Vec<HarnessId>,
}

impl From<CloudAgentCatalog> for ThreadModels {
    fn from(catalog: CloudAgentCatalog) -> Self {
        Self {
            catalog,
            unread: vec![],
        }
    }
}

/// Why [`choose`] decided nothing.
#[derive(Clone, Debug, PartialEq)]
pub enum Undecided {
    /// It can't run. Asking again gives the same answer.
    Refused(Refusal),
    /// It is not on the list, but the list could not be read; see [`UNREAD`].
    Unread,
}

/// The refusal a server error names, when it is one of [`REFUSALS`]. Anything
/// else (no network, a server from before thread models) may still work later.
pub fn refused(code: &str) -> Option<Refusal> {
    if !REFUSALS.contains(&code) {
        return None;
    }
    Some(match Refusal::from_code(code) {
        Some(refusal) => refusal,
        None if code.starts_with("managed_inference_") => Refusal::ModelUnavailable,
        None if code == "workspace_model_not_allowed" => Refusal::ModelUnavailable,
        None => Refusal::AgentNotConnected(HarnessId::Zuse),
    })
}

/// Options of the sending device, not of a model.
const DEVICE_OPTIONS: [&str; 3] = [
    crate::AGENT_ACCOUNT_OPTION,
    crate::CLAUDE_CONNECTION_OPTION,
    crate::PROMPT_SUGGESTIONS_OPTION,
];

/// The most models of one agent a refusal names; `list_models` has them all.
const NAMED_MODELS: usize = 12;

/// The harness an Intern's choice names, if this build knows it.
pub fn harness(model: &InternModel) -> Option<HarnessId> {
    serde_json::from_value(serde_json::Value::String(model.harness.clone())).ok()
}

/// Decide a thread's agent, model, reasoning and options from what its Intern
/// asked for and what the Intern's own conversation runs on (`own`), among the
/// models usable now. The access level and plan mode of `own` are kept.
///
/// - A named agent, model, reasoning level or option is used exactly, or
///   refused when it can't run.
/// - What the Intern left out is `own`'s current value, where it is valid for
///   the chosen model: never a level or option of another agent, and never
///   `own`'s model on another agent.
/// - Only a list that was read can refuse.
pub fn choose(
    asked: Option<&InternModel>,
    reasoning: Option<ReasoningLevel>,
    own: &ChatConfig,
    usable: &ThreadModels,
) -> Result<ChatConfig, Undecided> {
    pick(asked, reasoning, own, &usable.catalog).map_err(|refusal| {
        let wanted = asked.map_or(Some(own.harness), harness);
        let model = asked.map_or(own.model.as_deref(), |asked| asked.model.as_deref());
        // Who pays also lists: a subscription model on Zuse's own harness is
        // on its agent's list.
        let payer = wanted.map(|wanted| {
            Billing::of(wanted, model.unwrap_or_default())
                .and_then(Billing::agent)
                .unwrap_or(wanted)
        });
        if payer.is_some_and(|payer| usable.unread.contains(&cloud_agent(payer))) {
            Undecided::Unread
        } else {
            Undecided::Refused(refusal)
        }
    })
}

fn pick(
    asked: Option<&InternModel>,
    reasoning: Option<ReasoningLevel>,
    own: &ChatConfig,
    usable: &CloudAgentCatalog,
) -> Result<ChatConfig, Refusal> {
    let wanted = match asked {
        Some(model) => harness(model).ok_or(Refusal::ModelUnavailable)?,
        None => own.harness,
    };
    let agent = usable
        .providers
        .iter()
        .find(|agent| cloud_agent(agent.id) == cloud_agent(wanted))
        .ok_or(Refusal::AgentNotConnected(wanted))?;
    // What the Intern left out comes from its own chat, on the same agent only.
    let inherited = Some(own).filter(|own| cloud_agent(own.harness) == cloud_agent(wanted));
    let model = asked
        .and_then(|asked| asked.model.as_deref())
        .or_else(|| inherited.and_then(|own| own.model.as_deref()))
        .and_then(|model| agent.resolve_model(model))
        .ok_or(Refusal::ModelUnavailable)?;
    let has_level = |level: &ReasoningLevel| model.reasoning_levels.contains(level);
    if reasoning.is_some_and(|level| !has_level(&level)) {
        return Err(Refusal::ReasoningInvalid);
    }
    let mut model_options = inherited.map_or_else(Default::default, |own| {
        own.model_options
            .iter()
            .filter(|(name, value)| option_valid(model, name, value))
            .map(|(name, value)| (name.clone(), value.clone()))
            .collect::<serde_json::Map<_, _>>()
    });
    if let Some(options) = asked.and_then(|asked| asked.model_options.as_ref()) {
        // Apps also send what only means something on their own device (its
        // Claude sign-in, for one). Those are no settings of the model.
        let mut options = options.clone();
        options.retain(|name, _| !DEVICE_OPTIONS.contains(&name.as_str()));
        check_options(model, &options)?;
        model_options.extend(options);
    }
    Ok(ChatConfig {
        harness: agent.id,
        model: Some(model.id.clone()),
        reasoning: reasoning.or_else(|| inherited.and_then(|own| own.reasoning).filter(has_level)),
        model_options,
        sandbox: own.sandbox,
        plan: own.plan,
    })
}

/// What the Intern reads when its thread was refused: what it asked for, why
/// that can't run, what can run now, and how to try again.
pub fn explain(
    refusal: &Refusal,
    asked: &InternModel,
    reasoning: Option<ReasoningLevel>,
    usable: &CloudAgentCatalog,
) -> String {
    let agent = usable
        .providers
        .iter()
        .find(|agent| harness(asked).is_some_and(|id| cloud_agent(id) == cloud_agent(agent.id)));
    let row = asked
        .model
        .as_deref()
        .and_then(|model| agent?.resolve_model(model));
    let wanted = match &asked.model {
        Some(model) => format!("{model} on {}", asked.harness),
        None => asked.harness.clone(),
    };
    let why = match refusal {
        Refusal::NothingConnected | Refusal::AgentNotConnected(_) => {
            format!("{} has no sign-in this Intern can use", asked.harness)
        }
        Refusal::ModelUnavailable | Refusal::CreditsNeedPick if asked.model.is_none() => {
            "name the model too".into()
        }
        Refusal::ModelUnavailable | Refusal::CreditsNeedPick => {
            format!("{} does not offer that model here now", asked.harness)
        }
        Refusal::ReasoningInvalid => format!(
            "the model has no {} reasoning level; it has {}",
            reasoning.map(level).unwrap_or_else(|| "such".into()),
            row.map(|row| list(row.reasoning_levels.iter().copied().map(level)))
                .unwrap_or_else(|| "none".into()),
        ),
        Refusal::OptionInvalid(option) => format!(
            "the model has no such setting for \"{option}\"; its settings are {}",
            row.map(|row| list(row.options.iter().map(|option| {
                let choices: Vec<_> = option.choices.iter().map(|c| c.id.as_str()).collect();
                format!("{} ({})", option.id, choices.join(", "))
            })))
            .unwrap_or_else(|| "none".into()),
        ),
    };
    format!(
        "The thread was not started: it can't run {wanted}, because {why}. Usable now: {}. \
         Delegate again with a new commandId and a harness and model from this list.",
        usable_now(usable)
    )
}

/// `harness: model, model; harness: …` for everything usable now.
pub fn usable_now(usable: &CloudAgentCatalog) -> String {
    if usable.providers.is_empty() {
        return "nothing; ask the user to connect an agent or turn on credits".into();
    }
    usable
        .providers
        .iter()
        .map(|agent| {
            let named: Vec<_> = agent
                .models
                .iter()
                .take(NAMED_MODELS)
                .map(|model| model.id.as_str())
                .collect();
            let more = match agent.models.len().saturating_sub(NAMED_MODELS) {
                0 => String::new(),
                more => format!(" and {more} more in list_models"),
            };
            if named.is_empty() {
                return format!("{} (see list_models)", harness_id(agent.id));
            }
            format!("{}: {}{more}", harness_id(agent.id), named.join(", "))
        })
        .collect::<Vec<_>>()
        .join("; ")
}

/// The id an Intern names a harness by.
pub fn harness_id(harness: HarnessId) -> String {
    wire(harness)
}

fn level(level: ReasoningLevel) -> String {
    wire(level)
}

fn wire(value: impl serde::Serialize) -> String {
    serde_json::to_value(value)
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned))
        .unwrap_or_default()
}

fn list(items: impl Iterator<Item = String>) -> String {
    match items.collect::<Vec<_>>() {
        items if items.is_empty() => "none".into(),
        items => items.join(", "),
    }
}

#[cfg(test)]
mod tests;
