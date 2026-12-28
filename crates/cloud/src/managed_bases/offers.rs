//! Offers: what each payer makes available for each agent, per provider.
//! Built from the same verified releases, connections and credit catalog as
//! the legacy catalogs, but never merges one payer's models into another's.
use std::collections::BTreeMap;
use zuse_protocol::cloud_catalog::{CloudAgentCatalog, CloudAgentModels, native_catalog};
use zuse_protocol::cloud_computers::AgentId;
use zuse_protocol::cloud_connections::{
    AgentConnection, ConnectionMethod, ConnectionOwner, ConnectionState,
};
use zuse_protocol::cloud_launch::{Billing, Offer, OfferPayer, Offers};
use zuse_protocol::{HarnessId, Model};

/// What one provider's newest verified releases can run for this owner.
#[derive(Default)]
pub(crate) struct Source {
    /// First certified catalog per agent, connected or not.
    pub harnesses: Vec<(AgentId, CloudAgentModels)>,
    /// The credit catalog, when the owner may spend credits there.
    pub credits: Option<CloudAgentModels>,
}

pub(crate) fn build(
    sources: BTreeMap<String, Source>,
    connections: &[AgentConnection],
    live: &BTreeMap<&'static str, Vec<Model>>,
    native: bool,
) -> BTreeMap<String, Offers> {
    sources
        .into_iter()
        .map(|(provider, source)| (provider, offers(source, connections, live, native)))
        .collect()
}

/// Offers for an existing chat: what its computer has installed (its sealed
/// catalogs), paid by the member's connections in the chat's workspace or by
/// credits. The same rules as a new chat, narrowed to that computer.
pub(crate) fn for_chat(installed: &CloudAgentCatalog, connections: &[AgentConnection]) -> Offers {
    let mut source = Source::default();
    let mut add = |agent: AgentId, catalog: CloudAgentModels| match source
        .harnesses
        .iter_mut()
        .find(|(a, _)| *a == agent)
    {
        Some((_, existing)) => {
            for model in catalog.models {
                if !existing.models.iter().any(|m| m.id == model.id) {
                    existing.models.push(model);
                }
            }
        }
        None => source.harnesses.push((agent, catalog)),
    };
    for catalog in &installed.providers {
        if catalog.id != HarnessId::Zuse {
            if let Some(agent) = agent_of(catalog.id) {
                add(agent, catalog.clone());
            }
            continue;
        }
        // A Zuse catalog mixes credit models with native subscription
        // models; each goes to the payer that pays for it.
        for (agent, prefix, harness) in [
            (AgentId::Codex, "chatgpt/", HarnessId::Codex),
            (AgentId::Grok, "supergrok/", HarnessId::Grok),
        ] {
            let models: Vec<_> = catalog
                .models
                .iter()
                .filter(|m| m.id.starts_with(prefix))
                .cloned()
                .collect();
            if let Some(first) = models.first() {
                let default_model = if catalog.default_model.starts_with(prefix) {
                    catalog.default_model.clone()
                } else {
                    first.id.clone()
                };
                add(
                    agent,
                    CloudAgentModels {
                        id: harness,
                        name: catalog.name.clone(),
                        default_model,
                        models,
                    },
                );
            }
        }
        let credits: Vec<_> = catalog
            .models
            .iter()
            .filter(|m| zuse_protocol::cloud_catalog::is_managed_inference("zuse", &m.id))
            .cloned()
            .collect();
        if !credits.is_empty() {
            source.credits = Some(CloudAgentModels {
                id: HarnessId::Zuse,
                name: catalog.name.clone(),
                default_model: String::new(),
                models: credits,
            });
        }
    }
    offers(source, connections, &BTreeMap::new(), false)
}

/// What a thread an Intern starts can run on now, by harness: every usable
/// offer of a new computer, listed as the picker lists it. A ChatGPT or Grok
/// sign-in also runs its models in that agent's own CLI (`catalog`), and
/// keeps the ones the Intern's computer already runs (`known`) when the
/// provider's live list could not be read. Credit models, and the models an
/// agent lists itself, are only ever the current ones.
pub(crate) fn for_thread<'a>(
    offers: &Offers,
    catalog: Option<&'a CloudAgentCatalog>,
    known: impl IntoIterator<Item = &'a CloudAgentModels>,
) -> CloudAgentCatalog {
    let mut usable = offers
        .picker_catalog()
        .unwrap_or(CloudAgentCatalog { providers: vec![] });
    let connected = |agent: HarnessId| {
        offers.usable().any(|offer| {
            offer.agent == agent && matches!(offer.payer, OfferPayer::Connection { .. })
        })
    };
    for more in catalog
        .into_iter()
        .flat_map(|catalog| &catalog.providers)
        .chain(known)
    {
        for model in &more.models {
            let agent = Billing::of(more.id, &model.id).and_then(Billing::agent);
            if !agent.is_some_and(|agent| {
                matches!(agent, HarnessId::Codex | HarnessId::Grok) && connected(agent)
            }) {
                continue;
            }
            let entry = match usable.providers.iter().position(|p| p.id == more.id) {
                Some(index) => &mut usable.providers[index],
                None => {
                    usable.providers.push(CloudAgentModels {
                        models: vec![],
                        ..more.clone()
                    });
                    usable.providers.last_mut().expect("pushed")
                }
            };
            if !entry.models.iter().any(|m| m.id == model.id) {
                entry.models.push(model.clone());
            }
        }
    }
    usable
}

fn agent_of(harness: HarnessId) -> Option<AgentId> {
    match harness {
        HarnessId::ClaudeCode | HarnessId::ClaudeProxy => Some(AgentId::Claude),
        HarnessId::Codex => Some(AgentId::Codex),
        HarnessId::Grok => Some(AgentId::Grok),
        HarnessId::Antigravity => Some(AgentId::Antigravity),
        _ => None,
    }
}

fn offers(
    source: Source,
    connections: &[AgentConnection],
    live: &BTreeMap<&'static str, Vec<Model>>,
    native: bool,
) -> Offers {
    let mut offers = Vec::new();
    for (agent, mut catalog) in source.harnesses {
        let harness = catalog.id;
        if let Some(models) = live.get(agent.as_str()) {
            if zuse_protocol::cloud_catalog::advertises_own_models(harness) {
                // Shown exactly as the local picker shows it. Computers
                // still accept older ids through their policy's merge.
                catalog.models = models.clone();
            } else {
                catalog.merge_live(models.clone());
            }
        }
        if native && matches!(agent, AgentId::Codex | AgentId::Grok) {
            // Subscription models run in Zuse's own harness but stay paid
            // by this agent's connection.
            catalog = native_catalog(catalog, agent.as_str());
        }
        let default_model = catalog
            .resolve_model(&catalog.default_model)
            .map(|model| model.id.clone());
        let accounts: Vec<_> = connections.iter().filter(|c| c.agent == agent).collect();
        let mut connected: Vec<_> = accounts
            .iter()
            .copied()
            .filter(|c| c.state == ConnectionState::Connected)
            .collect();
        // The member's own connection first, then shared ones.
        connected.sort_by_key(|c| {
            (
                c.owner == Some(ConnectionOwner::Shared),
                c.connection_id.clone(),
            )
        });
        if connected.is_empty() {
            offers.push(Offer {
                id: format!("{}:connect", agent.as_str()),
                agent: harness,
                name: catalog.name.clone(),
                payer: OfferPayer::ConnectRequired,
                models: vec![],
                default_model: None,
            });
            continue;
        }
        for connection in connected {
            offers.push(Offer {
                id: format!("{}:{}", agent.as_str(), connection.connection_id),
                agent: harness,
                name: catalog.name.clone(),
                payer: OfferPayer::Connection {
                    connection_id: connection.connection_id.clone(),
                    owner: connection.owner.unwrap_or(ConnectionOwner::Member),
                    label: account_name(connection, &accounts),
                },
                models: catalog.models.clone(),
                default_model: default_model.clone(),
            });
        }
    }
    if let Some(credits) = source.credits {
        offers.push(Offer {
            id: "zuse:credits".into(),
            agent: HarnessId::Zuse,
            name: credits.name,
            payer: OfferPayer::Credits,
            models: credits.models,
            default_model: None,
        });
    }
    Offers { offers }
}

/// What `connection` is called among an agent's `accounts`: its own label,
/// else, with several, the name Settings lists it under.
fn account_name(connection: &AgentConnection, accounts: &[&AgentConnection]) -> Option<String> {
    let own = connection.account_label.clone();
    if accounts.len() < 2 || own.as_deref().is_some_and(|label| !label.trim().is_empty()) {
        return own;
    }
    let position = accounts
        .iter()
        .position(|account| account.connection_id == connection.connection_id)?;
    Some(match connection.method {
        ConnectionMethod::ApiKey => "API key".into(),
        _ => format!("Account {}", position + 1),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model(id: &str) -> Model {
        Model {
            id: id.into(),
            label: id.into(),
            description: None,
            reasoning_levels: vec![],
            options: vec![],
            unlimited: false,
        }
    }
    fn catalog(id: HarnessId, models: &[&str]) -> CloudAgentModels {
        CloudAgentModels {
            id,
            name: format!("{id:?}"),
            default_model: models[0].into(),
            models: models.iter().map(|m| model(m)).collect(),
        }
    }
    fn connection(agent: AgentId, id: &str, owner: ConnectionOwner) -> AgentConnection {
        serde_json::from_value(serde_json::json!({
            "ownerScope": if owner == ConnectionOwner::Shared { "workspace" } else { "personal" },
            "connectionId": id, "agent": agent.as_str(), "method": "device-code",
            "state": "connected", "accountLabel": null, "expiresAt": null,
            "version": 1, "errorCode": null
        }))
        .unwrap()
    }
    /// The Intern's list and the server's check read this: every usable offer,
    /// and nothing an old computer remembers but no sign-in or plan covers.
    #[test]
    fn a_threads_models_are_what_a_new_computer_runs_now() {
        let source = Source {
            harnesses: vec![
                (
                    AgentId::Claude,
                    catalog(HarnessId::ClaudeCode, &["opus-now"]),
                ),
                (AgentId::Codex, catalog(HarnessId::Codex, &["gpt-now"])),
                (AgentId::Grok, catalog(HarnessId::Grok, &["grok-now"])),
            ],
            credits: Some(catalog(HarnessId::Zuse, &["managed/now"])),
        };
        let connections = [
            connection(AgentId::Claude, "a", ConnectionOwner::Member),
            connection(AgentId::Codex, "c", ConnectionOwner::Member),
        ];
        let offers = offers(source, &connections, &BTreeMap::new(), true);
        let cli = CloudAgentCatalog {
            providers: vec![catalog(HarnessId::Codex, &["gpt-now"])],
        };
        let known = [
            catalog(HarnessId::ClaudeCode, &["opus-retired"]),
            catalog(HarnessId::Codex, &["gpt-discovered"]),
            catalog(HarnessId::Grok, &["grok-now"]),
            catalog(
                HarnessId::Zuse,
                &["managed/retired", "chatgpt/gpt-discovered"],
            ),
        ];
        let usable = for_thread(&offers, Some(&cli), &known);
        let ids = |harness: HarnessId| -> Vec<&str> {
            usable
                .providers
                .iter()
                .filter(|p| p.id == harness)
                .flat_map(|p| p.models.iter().map(|m| m.id.as_str()))
                .collect()
        };
        assert_eq!(ids(HarnessId::ClaudeCode), ["opus-now"]);
        assert_eq!(ids(HarnessId::Codex), ["gpt-now", "gpt-discovered"]);
        // No Grok sign-in: nothing of it runs, whatever the computer has.
        assert!(ids(HarnessId::Grok).is_empty());
        assert_eq!(
            ids(HarnessId::Zuse),
            ["chatgpt/gpt-now", "managed/now", "chatgpt/gpt-discovered"]
        );
    }
    fn team_source() -> Source {
        Source {
            harnesses: vec![
                (
                    AgentId::Claude,
                    catalog(HarnessId::ClaudeCode, &["claude-sonnet-5-5"]),
                ),
                (
                    AgentId::Codex,
                    catalog(HarnessId::Codex, &["gpt-5.5", "gpt-5.4"]),
                ),
            ],
            credits: Some(CloudAgentModels {
                default_model: String::new(),
                ..catalog(HarnessId::Zuse, &["managed/moonshotai/kimi-k2.6"])
            }),
        }
    }

    #[test]
    fn credits_never_absorb_subscription_models() {
        let conns = [connection(AgentId::Codex, "c1", ConnectionOwner::Member)];
        let offers = offers(team_source(), &conns, &BTreeMap::new(), true);
        let codex = offers
            .offers
            .iter()
            .find(|o| o.agent == HarnessId::Codex)
            .unwrap();
        assert_eq!(codex.default_model.as_deref(), Some("chatgpt/gpt-5.5"));
        assert!(codex.models.iter().all(|m| m.id.starts_with("chatgpt/")));
        let credits = offers
            .offers
            .iter()
            .find(|o| o.payer == OfferPayer::Credits)
            .unwrap();
        assert!(credits.models.iter().all(|m| m.id.starts_with("managed/")));
        assert_eq!(credits.default_model, None);
    }

    #[test]
    fn unconnected_agents_are_listed_as_needing_a_connection() {
        let conns = [connection(AgentId::Codex, "c1", ConnectionOwner::Member)];
        let offers = offers(team_source(), &conns, &BTreeMap::new(), false);
        let claude = offers
            .offers
            .iter()
            .find(|o| o.agent == HarnessId::ClaudeCode)
            .unwrap();
        assert_eq!(claude.payer, OfferPayer::ConnectRequired);
        assert!(!claude.usable());
    }

    #[test]
    fn member_connection_comes_before_shared_and_both_are_offered() {
        let conns = [
            connection(AgentId::Codex, "shared", ConnectionOwner::Shared),
            connection(AgentId::Codex, "mine", ConnectionOwner::Member),
        ];
        let offers = offers(team_source(), &conns, &BTreeMap::new(), false);
        let ids: Vec<_> = offers
            .offers
            .iter()
            .filter(|o| o.agent == HarnessId::Codex)
            .map(|o| o.id.as_str())
            .collect();
        assert_eq!(ids, ["codex:mine", "codex:shared"]);
    }

    #[test]
    fn an_existing_credit_chat_still_offers_connected_subscriptions() {
        let installed = zuse_protocol::cloud_catalog::CloudAgentCatalog {
            providers: vec![
                catalog(HarnessId::Codex, &["gpt-5.5"]),
                CloudAgentModels {
                    default_model: String::new(),
                    ..catalog(
                        HarnessId::Zuse,
                        &["managed/z-ai/glm-5.3", "chatgpt/gpt-5.5"],
                    )
                },
            ],
        };
        let conns = [connection(AgentId::Codex, "c1", ConnectionOwner::Member)];
        let offers = for_chat(&installed, &conns);
        let codex = offers
            .offers
            .iter()
            .find(|o| o.agent == HarnessId::Codex)
            .unwrap();
        let ids: Vec<_> = codex.models.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, ["gpt-5.5", "chatgpt/gpt-5.5"]);
        assert_eq!(codex.default_model.as_deref(), Some("gpt-5.5"));
        let credits = offers
            .offers
            .iter()
            .find(|o| o.payer == OfferPayer::Credits)
            .unwrap();
        let ids: Vec<_> = credits.models.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, ["managed/z-ai/glm-5.3"]);
    }

    /// The base's curated Antigravity catalog, as releases ship it.
    pub(crate) fn curated_antigravity() -> CloudAgentModels {
        serde_json::from_str(include_str!(
            "../../../../infra/cloud/managed-base-antigravity-catalog.json"
        ))
        .unwrap()
    }

    /// Prod 2026-12-21: the cloud picker's Antigravity section listed only
    /// the base's two curated models; the same account listed Gemini 4 Neon
    /// locally. Once its computer reported what agy advertises, the cloud
    /// offer lists exactly the local list.
    #[test]
    fn an_antigravity_offer_lists_what_the_local_picker_lists() {
        let local = crate::connections::advertised::local_antigravity_list();
        assert!(local.iter().any(|m| m.id == "gemini-4-neon"));
        let source = || Source {
            harnesses: vec![(AgentId::Antigravity, curated_antigravity())],
            credits: None,
        };
        let conns = [connection(
            AgentId::Antigravity,
            "g1",
            ConnectionOwner::Member,
        )];
        let antigravity = |offers: Offers| {
            offers
                .offers
                .into_iter()
                .find(|o| o.agent == HarnessId::Antigravity)
                .unwrap()
        };
        let before = antigravity(offers(source(), &conns, &BTreeMap::new(), false));
        let ids: Vec<_> = before.models.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(
            ids,
            ["gemini-3.7-flash", "gemini-3.1-pro"],
            "curated until a report"
        );

        let live = BTreeMap::from([("antigravity", local.clone())]);
        let after = antigravity(offers(source(), &conns, &live, false));
        assert_eq!(after.models, local);
        let neon = after
            .models
            .iter()
            .find(|m| m.id == "gemini-4-neon")
            .unwrap();
        assert_eq!(neon.label, "Gemini 4 Neon");
        assert_eq!(
            neon.reasoning_levels,
            [
                zuse_protocol::ReasoningLevel::Low,
                zuse_protocol::ReasoningLevel::High
            ]
        );
        assert_eq!(after.default_model.as_deref(), Some("gemini-3.7-flash"));
    }

    #[test]
    fn live_models_join_their_own_agent_only() {
        let conns = [connection(AgentId::Codex, "c1", ConnectionOwner::Member)];
        let live = BTreeMap::from([("codex", vec![model("gpt-6")])]);
        let offers = offers(team_source(), &conns, &live, false);
        let codex = offers
            .offers
            .iter()
            .find(|o| o.agent == HarnessId::Codex)
            .unwrap();
        assert!(codex.models.iter().any(|m| m.id == "gpt-6"));
        let credits = offers
            .offers
            .iter()
            .find(|o| o.payer == OfferPayer::Credits)
            .unwrap();
        assert!(credits.models.iter().all(|m| m.id != "gpt-6"));
    }
}
