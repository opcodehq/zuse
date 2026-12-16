//! The desktop side of the Launch choice: every cloud entry point (new chat,
//! handoff, cloud Zapper) turns what the member picked into a
//! [`LaunchChoice`] here, from the server's offers. Nothing else in the
//! desktop decides agent, connection or billing for a cloud launch.
use super::*;
use zuse_protocol::cloud_catalog::CloudAgentCatalog;
use zuse_protocol::cloud_launch::{Billing, LaunchChoice, Offers, Payer, Preference, Purpose};

impl Pickers {
    /// The offers for the current destination: the chat's own (narrowed to
    /// its computer) when bound to one, else the selected provider's.
    pub(crate) fn cloud_offers(&self) -> Offers {
        self.offers_for(self.cloud.task_binding.as_ref())
    }

    /// The offers for a new launch that belongs to no chat (a new cloud
    /// Zapper): the selected provider's, even when these pickers are bound
    /// to an open cloud chat whose computer narrows its own offers.
    fn new_launch_offers(&self) -> Offers {
        self.offers_for(None)
    }

    fn offers_for(&self, binding: Option<&TaskBinding>) -> Offers {
        let provider = match binding {
            Some(binding) => Some(binding.provider.clone()),
            None => providers::select(&self.cloud.context).ok(),
        };
        let offers = offers_in(&self.cloud.context, provider.as_deref(), binding);
        if !offers.offers.is_empty() {
            return offers;
        }
        self.legacy_offers(provider.as_deref())
    }

    /// Whether the server published offers for the current destination
    /// (else the picker lists an older per-provider catalogue).
    pub(crate) fn cloud_offers_published(&self) -> bool {
        let provider = match &self.cloud.task_binding {
            Some(binding) => Some(binding.provider.clone()),
            None => providers::select(&self.cloud.context).ok(),
        };
        !offers_in(
            &self.cloud.context,
            provider.as_deref(),
            self.cloud.task_binding.as_ref(),
        )
        .offers
        .is_empty()
    }

    /// Servers without offers: the loaded per-harness catalog, paid by the
    /// connection picked for each agent or, for credit models, by credits.
    fn legacy_offers(&self, provider: Option<&str>) -> Offers {
        use zuse_protocol::cloud_connections::ConnectionOwner;
        use zuse_protocol::cloud_launch::{Offer, OfferPayer};
        let loaded = self.cloud.catalog.clone().or_else(|| {
            let provider = provider?;
            serde_json::from_value(self.cloud.context["providerAgentCatalogs"][provider].clone())
                .ok()
        });
        let Some(catalog) = &loaded else {
            return Offers::default();
        };
        let mut offers = Vec::new();
        for provider in &catalog.providers {
            let mut groups: Vec<(HarnessId, Vec<zuse_protocol::Model>)> = Vec::new();
            for model in &provider.models {
                let agent = Billing::of(provider.id, &model.id)
                    .and_then(Billing::agent)
                    .unwrap_or(provider.id);
                match groups.iter_mut().find(|(a, _)| *a == agent) {
                    Some((_, models)) => models.push(model.clone()),
                    None => groups.push((agent, vec![model.clone()])),
                }
            }
            for (agent, models) in groups {
                let default_model = models
                    .iter()
                    .find(|m| m.id == provider.default_model)
                    .or_else(|| {
                        models
                            .iter()
                            .find(|m| !super::super::is_billed_by_zuse(&m.id))
                    })
                    .map(|m| m.id.clone());
                let (credits, subscription): (Vec<_>, Vec<_>) = models
                    .into_iter()
                    .partition(|m| super::super::is_billed_by_zuse(&m.id));
                if !credits.is_empty() {
                    offers.push(Offer {
                        id: "zuse:credits".into(),
                        agent: HarnessId::Zuse,
                        name: provider.name.clone(),
                        payer: OfferPayer::Credits,
                        models: credits,
                        default_model: None,
                    });
                }
                if subscription.is_empty() {
                    continue;
                }
                let connection = self.cloud.connection_choices.borrow_mut().resolve(
                    &self.cloud.context,
                    self.cloud.owner.as_deref().unwrap_or_default(),
                    self.cloud.organization.as_deref(),
                    agent,
                );
                offers.push(Offer {
                    id: format!("{}:legacy", String::from(agent)),
                    agent,
                    name: provider.name.clone(),
                    payer: match connection {
                        Some(connection_id) => OfferPayer::Connection {
                            connection_id,
                            owner: ConnectionOwner::Member,
                            label: None,
                        },
                        None => OfferPayer::ConnectRequired,
                    },
                    models: subscription,
                    default_model,
                });
            }
        }
        Offers { offers }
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

    /// The Launch choice of a new launch that belongs to no chat, from a
    /// remembered default rather than a pick (see [`Offers::choose_default`]):
    /// the default is used when it fits, else the offers decide, as for a
    /// new chat with nothing picked. While fresh offers are loading (an agent
    /// may just have been connected), a refusal from the older ones waits.
    pub(crate) fn cloud_new_launch_choice(
        &self,
        default: &Preference,
        purpose: Purpose,
    ) -> Result<LaunchChoice, String> {
        self.new_launch_offers()
            .choose_default(default)
            .map_err(|refusal| {
                if self.cloud.task.is_some() {
                    "Loading your cloud agents…".into()
                } else {
                    refusal.message(purpose)
                }
            })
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
        // The paying agent comes from the model being launched (a native
        // `chatgpt/…` model on Zuse's harness is paid by Codex), never from
        // whatever the draft last picked.
        let harness = zuse_protocol::cloud_launch::cloud_agent(harness);
        let billing = model.and_then(|model| Billing::of(harness, model));
        let payer = match billing {
            Some(Billing::Credits) => Some(Payer::Credits),
            Some(Billing::Agent { agent, .. }) => self
                .cloud_connection_of(agent)
                .map(|connection_id| Payer::Connection { connection_id }),
            None => self
                .cloud_connection_for(harness)
                .map(|connection_id| Payer::Connection { connection_id }),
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
    use zuse_protocol::cloud_catalog::CloudAgentModels;
    let mut providers: Vec<CloudAgentModels> = Vec::new();
    for offer in offers.usable() {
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
            if entry.default_model.is_empty() && offer.default_model.as_deref() == Some(&model.id) {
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
    Preference::from_pick(
        harness,
        model,
        reasoning,
        model_options.unwrap_or_default(),
        payer,
    )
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
        let codex = catalog
            .providers
            .iter()
            .find(|p| p.id == HarnessId::Codex)
            .unwrap();
        assert_eq!(codex.default_model, "gpt-5.5");
        let zuse = catalog
            .providers
            .iter()
            .find(|p| p.id == HarnessId::Zuse)
            .unwrap();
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
