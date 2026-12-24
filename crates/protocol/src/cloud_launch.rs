//! The Launch choice of a cloud chat: which agent runs it, on which model, and
//! who pays (a member connection or Zuse credits).
//!
//! The server publishes [`Offers`] for one member in one workspace. Every
//! entry point (new chat, handoff, cloud Intern, Slack) turns a
//! [`Preference`] into a [`LaunchChoice`] with [`Offers::choose`]; the server
//! re-checks it with [`Offers::admit`], seals it once, and the runtime reads it
//! as given. Nothing else decides agent, model or billing.
use crate::{HarnessId, Model, ReasoningLevel};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// Advertised by runtimes that start from the sealed [`LaunchChoice`].
pub const LAUNCH_CHOICE_CAPABILITY: &str = "rust-launch-choice-v1";
/// Bootstrap key carrying the sealed choice to such runtimes.
pub const LAUNCH_CHOICE_KEY: &str = "launchChoice";

/// Advertised by runtimes whose credit-model turns run as hosted credit
/// models on Zuse's harness (never the native path). Older runtimes attest
/// `rust-managed-inference-v1` yet fail those turns.
pub const CREDIT_TURNS_CAPABILITY: &str = "rust-managed-inference-v2";
/// Advertised by runtimes that run native subscription models (`chatgpt/…`,
/// `supergrok/…`) from the hosted model list. Older runtimes attest
/// `rust-native-models-v1` yet answer "model unavailable".
pub const NATIVE_TURNS_CAPABILITY: &str = "rust-native-models-v2";

/// What runs a turn and who answers for it, read from the harness and model
/// alone. The one rule the server, the runtime and the apps share; nothing
/// else inspects model prefixes to decide agent or billing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Billing {
    /// A `managed/…` model on Zuse's harness, paid with Zuse credits.
    Credits,
    /// `agent`'s own connection pays. `native` when Zuse's harness runs the
    /// agent's subscription model itself (`chatgpt/…`, `supergrok/…`).
    Agent { agent: HarnessId, native: bool },
}

impl Billing {
    /// `None` when nothing could run it: Zuse's harness with a model that is
    /// neither a credit model nor a native subscription model.
    pub fn of(harness: HarnessId, model: &str) -> Option<Self> {
        let native = native_agent(model);
        match harness {
            HarnessId::Zuse if is_credit_model(model) => Some(Self::Credits),
            HarnessId::Zuse => native.map(|agent| Self::Agent {
                agent,
                native: true,
            }),
            agent => Some(Self::Agent {
                agent,
                native: native == Some(agent),
            }),
        }
    }
    /// The agent whose connection pays; `None` for credits.
    pub fn agent(self) -> Option<HarnessId> {
        match self {
            Self::Credits => None,
            Self::Agent { agent, .. } => Some(agent),
        }
    }
    /// The harness that executes the turn: Zuse's own for credit and native
    /// subscription models, else the agent's CLI.
    pub fn harness(self) -> HarnessId {
        match self {
            Self::Credits | Self::Agent { native: true, .. } => HarnessId::Zuse,
            Self::Agent { agent, .. } => agent,
        }
    }
    pub fn is_credits(self) -> bool {
        self == Self::Credits
    }
    /// The runtime capability a turn billed this way needs. When a runtime
    /// change alters how one of these turns runs, bump its capability (a new
    /// string, advertised by the runtime) so a computer still on older code
    /// waits for its update instead of failing the turn.
    pub fn turn_capability(self) -> Option<&'static str> {
        match self {
            Self::Credits => Some(CREDIT_TURNS_CAPABILITY),
            Self::Agent { native: true, .. } => Some(NATIVE_TURNS_CAPABILITY),
            Self::Agent { native: false, .. } => None,
        }
    }
}

/// A model served through Zuse and charged to credits (`managed/<slug>`).
pub fn is_credit_model(model: &str) -> bool {
    model
        .strip_prefix("managed/")
        .is_some_and(|slug| !slug.is_empty())
}

/// The agent whose subscription a native model id belongs to.
pub fn native_agent(model: &str) -> Option<HarnessId> {
    match crate::cloud_catalog::native_provider(model)? {
        "codex" => Some(HarnessId::Codex),
        "grok" => Some(HarnessId::Grok),
        _ => None,
    }
}

/// The agent a cloud offer lists for `harness`. Claude through a local
/// proxy is still Claude: Cloud offers and connections name it Claude Code,
/// so a local Claude default must not ask the member to connect another
/// agent. Every other harness is its own agent.
pub fn cloud_agent(harness: HarnessId) -> HarnessId {
    match harness {
        HarnessId::ClaudeProxy => HarnessId::ClaudeCode,
        harness => harness,
    }
}

/// What a pick made for a computer asks of Cloud, as harness and model
/// pairs, most exact first. A model Zuse's harness runs through this
/// computer's own sign-in (`local/codex/gpt-6`) is that agent's model on
/// Cloud: its native subscription id (`chatgpt/gpt-6`), then the agent's
/// own id. Anything else asks for itself, with [`cloud_agent`] applied.
pub fn cloud_candidates(harness: HarnessId, model: &str) -> Vec<(HarnessId, String)> {
    let Some((login, id)) = model
        .strip_prefix("local/")
        .and_then(|rest| rest.split_once('/'))
    else {
        return vec![(cloud_agent(harness), model.to_owned())];
    };
    let (agent, native) = match login {
        "codex" => (HarnessId::Codex, Some("chatgpt")),
        "grok" => (HarnessId::Grok, Some("supergrok")),
        "claude" => (HarnessId::ClaudeCode, None),
        _ => return vec![],
    };
    let mut candidates = Vec::new();
    if let Some(prefix) = native {
        candidates.push((HarnessId::Zuse, format!("{prefix}/{id}")));
    }
    candidates.push((agent, id.to_owned()));
    candidates
}

/// Who pays for a chosen model.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Payer {
    /// A member or shared connection of the workspace (subscription or key).
    #[serde(rename_all = "camelCase")]
    Connection { connection_id: String },
    /// The workspace's Zuse credits (`managed/…` models).
    Credits,
}

/// One decided launch: always names a model, always says who pays.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LaunchChoice {
    /// The agent whose offer was picked: the credential's agent for a
    /// connection (Codex for `chatgpt/…`), [`HarnessId::Zuse`] for credits.
    pub agent: HarnessId,
    pub model: String,
    pub payer: Payer,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<ReasoningLevel>,
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub model_options: Map<String, Value>,
}

impl LaunchChoice {
    /// The harness that executes the turn. Native subscription models
    /// (`chatgpt/…`, `supergrok/…`) and credit models run in Zuse's own
    /// harness; everything else runs in the agent's CLI.
    pub fn harness(&self) -> HarnessId {
        if self.payer == Payer::Credits {
            return HarnessId::Zuse;
        }
        Billing::of(self.agent, &self.model).map_or(self.agent, Billing::harness)
    }
    pub fn connection_id(&self) -> Option<&str> {
        match &self.payer {
            Payer::Connection { connection_id } => Some(connection_id),
            Payer::Credits => None,
        }
    }
}

/// How an offer is paid for, as the picker shows it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum OfferPayer {
    #[serde(rename_all = "camelCase")]
    Connection {
        connection_id: String,
        /// `personal` (the member's own) or `workspace` (shared by admins).
        owner: crate::cloud_connections::ConnectionOwner,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
    },
    Credits,
    /// The agent runs on this workspace's computers, but the member has not
    /// connected it here. Listed so the picker can say so; never chosen.
    ConnectRequired,
}

/// Everything one payer makes available for one agent.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Offer {
    /// Stable within an [`Offers`] revision: `{agent}:{connectionId}` or `{agent}:credits`.
    pub id: String,
    pub agent: HarnessId,
    pub name: String,
    pub payer: OfferPayer,
    pub models: Vec<Model>,
    /// The model picked when the member names none. Never set for credits:
    /// credits are only spent on a model the member picked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_model: Option<String>,
}

impl Offer {
    pub fn usable(&self) -> bool {
        !matches!(self.payer, OfferPayer::ConnectRequired) && !self.models.is_empty()
    }
    pub fn resolve(&self, model: &str) -> Option<&Model> {
        crate::cloud_catalog::resolve_model(self.agent, &self.models, model)
    }
    fn payer(&self) -> Option<Payer> {
        match &self.payer {
            OfferPayer::Connection { connection_id, .. } => Some(Payer::Connection {
                connection_id: connection_id.clone(),
            }),
            OfferPayer::Credits => Some(Payer::Credits),
            OfferPayer::ConnectRequired => None,
        }
    }
    fn pays(&self, payer: &Payer) -> bool {
        self.payer().as_ref() == Some(payer)
    }
}

/// The offers one member has in one workspace (optionally narrowed to what
/// one chat's computer can run).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Offers {
    pub offers: Vec<Offer>,
}

/// What a caller asks for. Every field is optional: an empty preference
/// means "the member's default".
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Preference {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<HarnessId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub payer: Option<Payer>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<ReasoningLevel>,
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub model_options: Map<String, Value>,
}

impl Preference {
    /// What a model picker's selection asks for. Zuse's own harness runs
    /// credit and native subscription models, so their agent comes from the
    /// model (the native provider) or is left to the offers (credits).
    pub fn from_pick(
        harness: HarnessId,
        model: Option<&str>,
        reasoning: Option<ReasoningLevel>,
        model_options: Map<String, Value>,
        payer: Option<Payer>,
    ) -> Self {
        let harness = cloud_agent(harness);
        let agent = match (harness, model) {
            (HarnessId::Zuse, Some(model)) => Billing::of(harness, model).and_then(Billing::agent),
            (HarnessId::Zuse, None) => None,
            (harness, _) => Some(harness),
        };
        // A connection only means something for a named agent.
        let payer = payer.filter(|payer| *payer == Payer::Credits || agent.is_some());
        Self {
            agent,
            model: model.map(str::to_owned),
            payer,
            reasoning,
            model_options,
        }
    }
}

impl From<&LaunchChoice> for Preference {
    fn from(choice: &LaunchChoice) -> Self {
        Self {
            agent: Some(choice.agent),
            model: Some(choice.model.clone()),
            payer: Some(choice.payer.clone()),
            reasoning: choice.reasoning,
            model_options: choice.model_options.clone(),
        }
    }
}

/// Why no choice could be made. Wording depends on what the caller was doing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// No usable offer at all.
    NothingConnected,
    /// The preferred agent exists here but is not connected for this member.
    AgentNotConnected(HarnessId),
    /// The model is not in any usable offer (or not in the preferred one).
    ModelUnavailable,
    /// Only credit models fit, and none was picked explicitly.
    CreditsNeedPick,
    ReasoningInvalid,
    OptionInvalid(String),
}

/// What the caller was doing, for refusal wording.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Purpose {
    NewChat,
    Handoff,
    Intern,
    Slack,
}

impl Refusal {
    /// Stable error code shared by server responses and runtime failures.
    pub fn code(&self) -> &'static str {
        match self {
            Self::NothingConnected => "launch_no_agent_connected",
            Self::AgentNotConnected(_) => "launch_agent_not_connected",
            Self::ModelUnavailable => "launch_model_unavailable",
            Self::CreditsNeedPick => "launch_credits_need_pick",
            Self::ReasoningInvalid => "launch_reasoning_invalid",
            Self::OptionInvalid(_) => "launch_model_option_invalid",
        }
    }
    /// The refusal a [`Refusal::code`] names, when only the code travelled
    /// (a server error). The agent of `AgentNotConnected` is not recoverable.
    pub fn from_code(code: &str) -> Option<Self> {
        Some(match code {
            "launch_no_agent_connected" => Self::NothingConnected,
            "launch_agent_not_connected" => Self::AgentNotConnected(HarnessId::Zuse),
            "launch_model_unavailable" => Self::ModelUnavailable,
            "launch_credits_need_pick" => Self::CreditsNeedPick,
            "launch_reasoning_invalid" => Self::ReasoningInvalid,
            "launch_model_option_invalid" => Self::OptionInvalid("model setting".into()),
            _ => return None,
        })
    }
    pub fn message(&self, purpose: Purpose) -> String {
        let what = match purpose {
            Purpose::NewChat => "start this chat",
            Purpose::Handoff => "hand off this chat",
            Purpose::Intern => "run this Intern on Cloud",
            Purpose::Slack => "answer in Slack",
        };
        match self {
            Self::NothingConnected => format!(
                "Connect Claude or Codex for this workspace, or pick a credit model, to {what}."
            ),
            Self::AgentNotConnected(agent) => {
                format!(
                    "Connect {} for this workspace to {what}.",
                    agent_name(*agent)
                )
            }
            Self::ModelUnavailable => {
                format!("That model isn't available here. Choose another model to {what}.")
            }
            Self::CreditsNeedPick => format!("Choose a credit model to {what}."),
            Self::ReasoningInvalid => {
                format!(
                    "That reasoning level isn't available for this model. Choose another to {what}."
                )
            }
            Self::OptionInvalid(option) => {
                format!("The model setting “{option}” isn't available. Reset it to {what}.")
            }
        }
    }
}

fn agent_name(agent: HarnessId) -> &'static str {
    match agent {
        HarnessId::ClaudeCode | HarnessId::ClaudeProxy => "Claude",
        HarnessId::Codex => "Codex",
        HarnessId::Grok => "Grok",
        HarnessId::Antigravity => "Antigravity",
        _ => "this agent",
    }
}

impl Offers {
    pub fn usable(&self) -> impl Iterator<Item = &Offer> {
        self.offers.iter().filter(|offer| offer.usable())
    }

    /// The picker's per-harness catalog of `offers`. Credit and native
    /// subscription models run in Zuse's own harness, so they list under it
    /// (each still shows who pays); everything else lists under its agent.
    pub fn picker_catalog(&self) -> Option<crate::cloud_catalog::CloudAgentCatalog> {
        use crate::cloud_catalog::{CloudAgentCatalog, CloudAgentModels};
        let mut providers: Vec<CloudAgentModels> = Vec::new();
        for offer in self.usable() {
            for model in &offer.models {
                let native = Billing::of(offer.agent, &model.id)
                    .is_some_and(|billing| billing.harness() == HarnessId::Zuse);
                let id = if native { HarnessId::Zuse } else { offer.agent };
                let entry = match providers.iter_mut().position(|p| p.id == id) {
                    Some(index) => &mut providers[index],
                    None => {
                        providers.push(CloudAgentModels {
                            id,
                            name: if native {
                                "Zuse".into()
                            } else {
                                offer.name.clone()
                            },
                            default_model: String::new(),
                            models: vec![],
                        });
                        providers.last_mut().expect("pushed")
                    }
                };
                if !entry.models.iter().any(|m| m.id == model.id) {
                    entry.models.push(model.clone());
                }
                if entry.default_model.is_empty()
                    && offer.default_model.as_deref() == Some(&model.id)
                {
                    entry.default_model = model.id.clone();
                }
            }
        }
        providers.retain(|p| !p.models.is_empty());
        for provider in &mut providers {
            // Credits are never a default; a subscription model always is.
            if provider.default_model.is_empty()
                && let Some(model) = provider.models.iter().find(|m| !is_credit_model(&m.id))
            {
                provider.default_model = model.id.clone();
            }
        }
        (!providers.is_empty()).then_some(CloudAgentCatalog { providers })
    }

    /// Turn a preference into a choice. Rules, in order:
    /// 1. A preferred payer picks exactly that offer.
    /// 2. A preferred model picks the first usable offer that has it
    ///    (preferring the preferred agent).
    /// 3. A preferred agent alone picks that agent's first usable
    ///    connection offer and its default model.
    /// 4. Nothing preferred picks the first usable connection offer with a
    ///    default model.
    ///
    /// Credits are only ever chosen for an explicitly named credit model.
    pub fn choose(&self, preference: &Preference) -> Result<LaunchChoice, Refusal> {
        let offer = self.pick_offer(preference)?;
        let model = match preference.model.as_deref() {
            Some(model) => offer.resolve(model).ok_or(Refusal::ModelUnavailable)?,
            None => offer
                .default_model
                .as_deref()
                .and_then(|model| offer.resolve(model))
                .ok_or(if offer.payer == OfferPayer::Credits {
                    Refusal::CreditsNeedPick
                } else {
                    Refusal::ModelUnavailable
                })?,
        };
        let reasoning = preference
            .reasoning
            .filter(|level| model.reasoning_levels.contains(level))
            .or_else(|| {
                (preference.reasoning.is_none())
                    .then(|| model.default_reasoning())
                    .flatten()
            });
        if preference.reasoning.is_some() && reasoning.is_none() {
            return Err(Refusal::ReasoningInvalid);
        }
        let choice = LaunchChoice {
            agent: offer.agent,
            model: model.id.clone(),
            payer: offer
                .payer()
                .ok_or(Refusal::AgentNotConnected(offer.agent))?,
            reasoning,
            model_options: preference.model_options.clone(),
        };
        check_options(model, &choice.model_options)?;
        Ok(choice)
    }

    /// Turn a remembered default (not something the member picked for this
    /// launch) into a choice. The default is honoured when it fits; else its
    /// agent alone (that agent's default model); else whatever [`Self::choose`]
    /// picks with no preference. A default never turns into a hard
    /// requirement, so an agent the member hasn't connected here, or a
    /// local-only agent, can't refuse a launch another offer can serve.
    pub fn choose_default(&self, default: &Preference) -> Result<LaunchChoice, Refusal> {
        self.choose_preferring(std::slice::from_ref(default))
    }

    /// [`Self::choose_default`] over several defaults, most wanted first:
    /// the first that fits as given; else the first named agent that is
    /// connected (its default model); else the offers' own pick.
    pub fn choose_preferring(&self, defaults: &[Preference]) -> Result<LaunchChoice, Refusal> {
        if let Some(choice) = defaults.iter().find_map(|wanted| self.choose(wanted).ok()) {
            return Ok(choice);
        }
        if let Some(choice) = defaults
            .iter()
            .filter_map(|wanted| wanted.agent)
            .find_map(|agent| {
                self.choose(&Preference {
                    agent: Some(agent),
                    ..Default::default()
                })
                .ok()
            })
        {
            return Ok(choice);
        }
        self.choose(&Preference::default())
    }

    /// Re-check a choice made elsewhere (by a client, or sealed earlier)
    /// against these offers. Returns the offer that admits it.
    pub fn admit(&self, choice: &LaunchChoice) -> Result<&Offer, Refusal> {
        let offer = self
            .usable()
            .find(|offer| offer.agent == choice.agent && offer.pays(&choice.payer))
            .ok_or_else(|| match &choice.payer {
                Payer::Credits => Refusal::ModelUnavailable,
                Payer::Connection { .. } => Refusal::AgentNotConnected(choice.agent),
            })?;
        let model = offer
            .models
            .iter()
            .find(|model| model.id == choice.model)
            .ok_or(Refusal::ModelUnavailable)?;
        if choice
            .reasoning
            .is_some_and(|level| !model.reasoning_levels.contains(&level))
        {
            return Err(Refusal::ReasoningInvalid);
        }
        check_options(model, &choice.model_options)?;
        Ok(offer)
    }

    fn pick_offer(&self, preference: &Preference) -> Result<&Offer, Refusal> {
        if let Some(payer) = &preference.payer {
            return self
                .usable()
                .find(|offer| {
                    offer.pays(payer) && preference.agent.is_none_or(|agent| offer.agent == agent)
                })
                .ok_or_else(|| match (payer, preference.agent) {
                    (Payer::Connection { .. }, Some(agent)) => Refusal::AgentNotConnected(agent),
                    _ => Refusal::ModelUnavailable,
                });
        }
        if let Some(model) = preference.model.as_deref() {
            let has = |offer: &&Offer| offer.resolve(model).is_some();
            return self
                .usable()
                .filter(has)
                .find(|offer| preference.agent.is_none_or(|agent| offer.agent == agent))
                .or_else(|| self.usable().find(has))
                .ok_or_else(|| self.missing(preference.agent));
        }
        let connected = |offer: &&Offer| {
            matches!(offer.payer, OfferPayer::Connection { .. }) && offer.default_model.is_some()
        };
        if let Some(agent) = preference.agent {
            return self
                .usable()
                .filter(connected)
                .find(|offer| offer.agent == agent)
                .ok_or_else(|| self.missing(Some(agent)));
        }
        self.usable().find(connected).ok_or_else(|| {
            if self
                .usable()
                .any(|offer| offer.payer == OfferPayer::Credits)
            {
                Refusal::CreditsNeedPick
            } else {
                Refusal::NothingConnected
            }
        })
    }

    fn missing(&self, agent: Option<HarnessId>) -> Refusal {
        match agent {
            Some(agent)
                if !self.usable().any(|offer| {
                    offer.agent == agent && matches!(offer.payer, OfferPayer::Connection { .. })
                }) =>
            {
                Refusal::AgentNotConnected(agent)
            }
            _ if self.usable().next().is_none() => Refusal::NothingConnected,
            _ => Refusal::ModelUnavailable,
        }
    }
}

pub(crate) fn check_options(model: &Model, options: &Map<String, Value>) -> Result<(), Refusal> {
    match options
        .iter()
        .find(|(name, value)| !option_valid(model, name, value))
    {
        Some((name, _)) => Err(Refusal::OptionInvalid(name.clone())),
        None => Ok(()),
    }
}

/// Whether `model` has option `name` with choice `value`.
pub(crate) fn option_valid(model: &Model, name: &str, value: &Value) -> bool {
    value.as_str().is_some_and(|choice| {
        model
            .options
            .iter()
            .any(|option| option.id == name && option.choices.iter().any(|c| c.id == choice))
    })
}

#[cfg(test)]
mod tests;
