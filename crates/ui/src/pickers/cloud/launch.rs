//! The desktop side of the Launch choice: every cloud entry point (new chat,
//! handoff, cloud Zapper) turns what the member picked into a
//! [`LaunchChoice`] here, from the server's offers. Nothing else in the
//! desktop decides agent, connection or billing for a cloud launch.
use super::*;
use zuse_protocol::cloud_catalog::CloudAgentCatalog;
use zuse_protocol::cloud_launch::{LaunchChoice, Offers, Payer, Preference, Purpose};

impl Pickers {
    /// The offers for the current destination: the chat's own (narrowed to
    /// its computer) when bound to one, else the selected provider's.
    pub(crate) fn cloud_offers(&self) -> Offers {
        let provider = match &self.cloud.task_binding {
            Some(binding) => Some(binding.provider.clone()),
            None => providers::select(&self.cloud.context).ok(),
        };
        offers_in(
            &self.cloud.context,
            provider.as_deref(),
            self.cloud.task_binding.as_ref(),
        )
    }

    /// One Launch choice for `purpose`, or the reason there is none, worded
    /// for that purpose.
    pub(crate) fn cloud_launch_choice(
        &self,
        preference: &Preference,
        purpose: Purpose,
    ) -> Result<LaunchChoice, String> {
        if self.cloud.catalog.is_none() && self.cloud.task.is_some() {
            return Err("Loading your cloud agents…".into());
        }
        self.cloud_offers()
            .choose(preference)
            .map_err(|refusal| refusal.message(purpose))
    }

    /// What the member picked in this composer, as a preference: the picked
    /// account (if any) pays, a credit model is paid with credits.
    pub(crate) fn cloud_preference(
        &self,
        harness: HarnessId,
        model: Option<&str>,
        reasoning: Option<ReasoningLevel>,
        model_options: Option<serde_json::Map<String, Value>>,
    ) -> Preference {
        let billed = model.is_some_and(super::is_billed_by_zuse);
        let payer = if billed {
            Some(Payer::Credits)
        } else {
            self.cloud_connection_for(harness)
                .map(|connection_id| Payer::Connection { connection_id })
        };
        preference(harness, model, reasoning, model_options, payer)
    }
}

/// The offers `context` carries for `provider`, or for the bound chat.
pub(super) fn offers_in(
    context: &Value,
    provider: Option<&str>,
    binding: Option<&TaskBinding>,
) -> Offers {
    let value = match binding {
        Some(binding)
            if context["taskWorkspaceId"] == binding.target.workspace
                && context["taskOffers"].is_object() =>
        {
            &context["taskOffers"]
        }
        _ => match provider {
            Some(provider) => &context["providerOffers"][provider],
            None => &Value::Null,
        },
    };
    serde_json::from_value(value.clone()).unwrap_or_default()
}

/// The picker's per-harness catalog of `offers`. Credit and native
/// subscription models run in Zuse's own harness, so they list under it
/// (each still shows who pays); everything else lists under its agent.
pub(super) fn picker_catalog(offers: &Offers) -> Option<CloudAgentCatalog> {
    use zuse_protocol::cloud_catalog::{CloudAgentModels, native_provider};
    let mut providers: Vec<CloudAgentModels> = Vec::new();
    for offer in offers.usable() {
        for model in &offer.models {
            let native = native_provider(&model.id).is_some()
                || zuse_protocol::cloud_catalog::is_managed_inference("zuse", &model.id);
            let id = if native { HarnessId::Zuse } else { offer.agent };
            let entry = match providers.iter_mut().position(|p| p.id == id) {
                Some(index) => &mut providers[index],
                None => {
                    providers.push(CloudAgentModels {
                        id,
                        name: if native { "Zuse".into() } else { offer.name.clone() },
                        default_model: String::new(),
                        models: vec![],
                    });
                    providers.last_mut().expect("pushed")
                }
            };
            if !entry.models.iter().any(|m| m.id == model.id) {
                entry.models.push(model.clone());
            }
            if entry.default_model.is_empty() && offer.default_model.as_deref() == Some(&model.id)
            {
                entry.default_model = model.id.clone();
            }
        }
    }
    providers.retain(|p| !p.models.is_empty());
    for provider in &mut providers {
        // Credits are never a default; a subscription model always is.
        if provider.default_model.is_empty()
            && let Some(model) = provider
                .models
                .iter()
                .find(|m| !super::super::is_billed_by_zuse(&m.id))
        {
            provider.default_model = model.id.clone();
        }
    }
    (!providers.is_empty()).then_some(CloudAgentCatalog { providers })
}

/// A preference from a picked harness and model.
pub(crate) fn preference(
    harness: HarnessId,
    model: Option<&str>,
    reasoning: Option<ReasoningLevel>,
    model_options: Option<serde_json::Map<String, Value>>,
    payer: Option<Payer>,
) -> Preference {
    Preference::from_pick(harness, model, reasoning, model_options.unwrap_or_default(), payer)
}

/// The create-request fields a choice decides.
pub(crate) fn launch_fields(choice: &LaunchChoice) -> serde_json::Map<String, Value> {
    let mut fields = serde_json::Map::new();
    fields.insert("agent".into(), json!(choice.agent));
    fields.insert("model".into(), json!(choice.model));
    fields.insert("reasoning".into(), json!(choice.reasoning));
    if !choice.model_options.is_empty() {
        fields.insert("modelOptions".into(), json!(choice.model_options));
    }
    fields.insert("agentConnectionId".into(), json!(choice.connection_id()));
    fields
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_and_credit_models_leave_the_agent_to_the_offers() {
        let native = preference(HarnessId::Zuse, Some("chatgpt/gpt-5.5"), None, None, None);
        assert_eq!(native.agent, Some(HarnessId::Codex));
        let credit = preference(
            HarnessId::Zuse,
            Some("managed/z-ai/glm-5.3"),
            None,
            None,
            Some(Payer::Credits),
        );
        assert_eq!(credit.agent, None);
        assert_eq!(credit.payer, Some(Payer::Credits));
    }

    #[test]
    fn picker_lists_subscription_models_beside_credits_for_a_credit_chat() {
        use zuse_protocol::cloud_connections::ConnectionOwner;
        use zuse_protocol::cloud_launch::{Offer, OfferPayer};
        let model = |id: &str| zuse_protocol::Model {
            id: id.into(),
            label: id.into(),
            description: None,
            reasoning_levels: vec![],
            options: vec![],
        };
        let offers = Offers {
            offers: vec![
                Offer {
                    id: "codex:c1".into(),
                    agent: HarnessId::Codex,
                    name: "Codex".into(),
                    payer: OfferPayer::Connection {
                        connection_id: "c1".into(),
                        owner: ConnectionOwner::Member,
                        label: None,
                    },
                    models: vec![model("gpt-5.5"), model("chatgpt/gpt-5.5")],
                    default_model: Some("gpt-5.5".into()),
                },
                Offer {
                    id: "zuse:credits".into(),
                    agent: HarnessId::Zuse,
                    name: "Zuse".into(),
                    payer: OfferPayer::Credits,
                    models: vec![model("managed/z-ai/glm-5.3")],
                    default_model: None,
                },
            ],
        };
        let catalog = picker_catalog(&offers).unwrap();
        let codex = catalog.providers.iter().find(|p| p.id == HarnessId::Codex).unwrap();
        assert_eq!(codex.default_model, "gpt-5.5");
        let zuse = catalog.providers.iter().find(|p| p.id == HarnessId::Zuse).unwrap();
        assert_eq!(zuse.default_model, "chatgpt/gpt-5.5");
        assert!(zuse.models.iter().any(|m| m.id == "managed/z-ai/glm-5.3"));
    }

    #[test]
    fn a_choice_fills_exactly_the_fields_it_decides() {
        let choice = LaunchChoice {
            agent: HarnessId::Zuse,
            model: "managed/z-ai/glm-5.3".into(),
            payer: Payer::Credits,
            reasoning: None,
            model_options: Default::default(),
        };
        let fields = launch_fields(&choice);
        assert_eq!(fields["agent"], "zuse");
        assert_eq!(fields["agentConnectionId"], Value::Null);
        assert!(!fields.contains_key("modelOptions"));
    }
}
