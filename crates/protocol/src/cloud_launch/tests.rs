use super::*;
use crate::cloud_connections::ConnectionOwner;
use ReasoningLevel::{High, Medium};

fn model(id: &str) -> Model {
    Model {
        id: id.into(),
        label: id.into(),
        description: None,
        reasoning_levels: vec![Medium, High],
        options: vec![],
        unlimited: false,
    }
}
fn connected(agent: HarnessId, id: &str, models: &[&str]) -> Offer {
    Offer {
        id: format!("{agent:?}:{id}"),
        agent,
        name: format!("{agent:?}"),
        payer: OfferPayer::Connection {
            connection_id: id.into(),
            owner: ConnectionOwner::Member,
            label: None,
        },
        models: models.iter().map(|m| model(m)).collect(),
        default_model: models.first().map(|m| m.to_string()),
    }
}
fn credits(models: &[&str]) -> Offer {
    Offer {
        id: "zuse:credits".into(),
        agent: HarnessId::Zuse,
        name: "Zuse".into(),
        payer: OfferPayer::Credits,
        models: models.iter().map(|m| model(m)).collect(),
        default_model: None,
    }
}
fn unconnected(agent: HarnessId) -> Offer {
    Offer {
        id: format!("{agent:?}:connect"),
        agent,
        name: format!("{agent:?}"),
        payer: OfferPayer::ConnectRequired,
        models: vec![],
        default_model: None,
    }
}
fn team() -> Offers {
    Offers {
        offers: vec![
            unconnected(HarnessId::ClaudeCode),
            connected(
                HarnessId::Codex,
                "conn_codex",
                &["gpt-5.5", "chatgpt/gpt-5.5"],
            ),
            credits(&["managed/moonshotai/kimi-k2.6", "managed/z-ai/glm-5.3"]),
        ],
    }
}
fn prefer(model: &str) -> Preference {
    Preference {
        model: Some(model.into()),
        ..Default::default()
    }
}

#[test]
fn default_choice_is_a_connected_subscription_never_credits() {
    let choice = team().choose(&Preference::default()).unwrap();
    assert_eq!(choice.agent, HarnessId::Codex);
    assert_eq!(choice.model, "gpt-5.5");
    assert_eq!(choice.connection_id(), Some("conn_codex"));
    assert_eq!(choice.reasoning, Some(High));
}

#[test]
fn a_picked_credit_model_is_paid_with_credits_and_runs_natively() {
    let choice = team()
        .choose(&prefer("managed/moonshotai/kimi-k2.6"))
        .unwrap();
    assert_eq!(choice.payer, Payer::Credits);
    assert_eq!(choice.agent, HarnessId::Zuse);
    assert_eq!(choice.harness(), HarnessId::Zuse);
    assert_eq!(choice.model, "managed/moonshotai/kimi-k2.6");
}

#[test]
fn native_subscription_models_stay_on_the_connection() {
    let choice = team().choose(&prefer("chatgpt/gpt-5.5")).unwrap();
    assert_eq!(choice.agent, HarnessId::Codex);
    assert_eq!(choice.connection_id(), Some("conn_codex"));
    assert_eq!(choice.harness(), HarnessId::Zuse);
}

#[test]
fn credits_alone_need_an_explicit_pick() {
    let offers = Offers {
        offers: vec![credits(&["managed/z-ai/glm-5.3"])],
    };
    assert_eq!(
        offers.choose(&Preference::default()),
        Err(Refusal::CreditsNeedPick)
    );
    let zuse = Preference {
        agent: Some(HarnessId::Zuse),
        payer: Some(Payer::Credits),
        ..Default::default()
    };
    assert_eq!(offers.choose(&zuse), Err(Refusal::CreditsNeedPick));
}

#[test]
fn an_unconnected_agent_is_named_not_swapped() {
    let claude = Preference {
        agent: Some(HarnessId::ClaudeCode),
        ..Default::default()
    };
    let refusal = team().choose(&claude).unwrap_err();
    assert_eq!(refusal, Refusal::AgentNotConnected(HarnessId::ClaudeCode));
    assert_eq!(
        refusal.message(Purpose::Handoff),
        "Connect Claude for this workspace to hand off this chat."
    );
}

#[test]
fn a_default_on_an_unconnected_agent_runs_on_a_connected_one() {
    // A cloud Zapper seeded with Claude while only Codex is connected.
    let claude = Preference {
        agent: Some(HarnessId::ClaudeCode),
        model: Some("opus".into()),
        ..Default::default()
    };
    let choice = team().choose_default(&claude).unwrap();
    assert_eq!(choice.agent, HarnessId::Codex);
    assert_eq!(choice.model, "gpt-5.5");
    assert_eq!(choice.connection_id(), Some("conn_codex"));
    // A local-only agent the offers don't list at all falls back the same way.
    let local = Preference {
        agent: Some(HarnessId::Kiro),
        model: Some("local-model".into()),
        ..Default::default()
    };
    assert_eq!(
        team().choose_default(&local).unwrap().agent,
        HarnessId::Codex
    );
}

#[test]
fn claude_through_a_local_proxy_runs_on_the_connected_claude() {
    let mut offers = team();
    offers.offers[0] = connected(
        HarnessId::ClaudeCode,
        "conn_claude",
        &["claude-sonnet-5", "claude-opus-5-5"],
    );
    let picked = Preference::from_pick(
        HarnessId::ClaudeProxy,
        Some("claude-opus-5-5"),
        None,
        Map::new(),
        None,
    );
    assert_eq!(picked.agent, Some(HarnessId::ClaudeCode));
    let choice = offers.choose(&picked).unwrap();
    assert_eq!(choice.agent, HarnessId::ClaudeCode);
    assert_eq!(choice.model, "claude-opus-5-5");
    assert_eq!(choice.connection_id(), Some("conn_claude"));
}

#[test]
fn a_default_that_fits_is_honoured() {
    let credit = Preference {
        model: Some("managed/z-ai/glm-5.3".into()),
        payer: Some(Payer::Credits),
        ..Default::default()
    };
    let choice = team().choose_default(&credit).unwrap();
    assert_eq!(choice.payer, Payer::Credits);
    assert_eq!(choice.model, "managed/z-ai/glm-5.3");
    // A connected agent whose remembered model is gone keeps the agent.
    let codex = Preference {
        agent: Some(HarnessId::Codex),
        model: Some("retired".into()),
        ..Default::default()
    };
    let choice = team().choose_default(&codex).unwrap();
    assert_eq!(
        (choice.agent, choice.model.as_str()),
        (HarnessId::Codex, "gpt-5.5")
    );
}

#[test]
fn a_default_never_spends_credits_on_its_own() {
    let offers = Offers {
        offers: vec![
            unconnected(HarnessId::ClaudeCode),
            credits(&["managed/z-ai/glm-5.3"]),
        ],
    };
    let claude = Preference {
        agent: Some(HarnessId::ClaudeCode),
        ..Default::default()
    };
    assert_eq!(
        offers.choose_default(&claude),
        Err(Refusal::CreditsNeedPick)
    );
}

#[test]
fn a_local_sign_in_model_asks_for_the_same_model_on_cloud() {
    assert_eq!(
        cloud_candidates(HarnessId::Zuse, "local/codex/gpt-5.5"),
        vec![
            (HarnessId::Zuse, "chatgpt/gpt-5.5".to_owned()),
            (HarnessId::Codex, "gpt-5.5".to_owned()),
        ]
    );
    assert_eq!(
        cloud_candidates(HarnessId::Zuse, "local/claude/claude-opus-5-5"),
        vec![(HarnessId::ClaudeCode, "claude-opus-5-5".to_owned())]
    );
    assert_eq!(
        cloud_candidates(HarnessId::ClaudeProxy, "opus"),
        vec![(HarnessId::ClaudeCode, "opus".to_owned())]
    );
    assert!(cloud_candidates(HarnessId::Zuse, "local/other/x").is_empty());
    // The first candidate the offers list wins.
    let wanted: Vec<_> = cloud_candidates(HarnessId::Zuse, "local/codex/gpt-5.5")
        .into_iter()
        .map(|(harness, model)| {
            Preference::from_pick(harness, Some(&model), None, Map::new(), None)
        })
        .collect();
    let choice = team().choose_preferring(&wanted).unwrap();
    assert_eq!(choice.model, "chatgpt/gpt-5.5");
    assert_eq!(choice.connection_id(), Some("conn_codex"));
}

#[test]
fn several_defaults_fall_through_in_order() {
    let claude = Preference {
        agent: Some(HarnessId::ClaudeCode),
        model: Some("opus".into()),
        ..Default::default()
    };
    let retired_codex = Preference {
        agent: Some(HarnessId::Codex),
        model: Some("retired".into()),
        ..Default::default()
    };
    let credit = prefer("managed/z-ai/glm-5.3");
    // A later default that fits beats an earlier one that doesn't.
    let choice = team()
        .choose_preferring(&[claude.clone(), credit, retired_codex.clone()])
        .unwrap();
    assert_eq!(choice.model, "managed/z-ai/glm-5.3");
    // None fits: the first connected agent named keeps its default model.
    let choice = team().choose_preferring(&[claude, retired_codex]).unwrap();
    assert_eq!(
        (choice.agent, choice.model.as_str()),
        (HarnessId::Codex, "gpt-5.5")
    );
    // Nothing named: the offers' own pick.
    assert_eq!(team().choose_preferring(&[]).unwrap().model, "gpt-5.5");
}

#[test]
fn zapper_wording_never_mentions_handoff() {
    let empty = Offers::default();
    let message = empty
        .choose(&Preference::default())
        .unwrap_err()
        .message(Purpose::Zapper);
    assert!(message.contains("run this Zapper on Cloud"), "{message}");
    assert!(!message.contains("hand off"));
}

#[test]
fn admit_accepts_only_what_an_offer_pays_for() {
    let offers = team();
    let kimi = offers
        .choose(&prefer("managed/moonshotai/kimi-k2.6"))
        .unwrap();
    assert!(offers.admit(&kimi).is_ok());

    let mut smuggled = kimi.clone();
    smuggled.model = "gpt-5.5".into();
    assert_eq!(offers.admit(&smuggled), Err(Refusal::ModelUnavailable));

    let mut wrong_connection = offers.choose(&Preference::default()).unwrap();
    wrong_connection.payer = Payer::Connection {
        connection_id: "someone_else".into(),
    };
    assert_eq!(
        offers.admit(&wrong_connection),
        Err(Refusal::AgentNotConnected(HarnessId::Codex))
    );
}

#[test]
fn a_choice_round_trips_as_a_preference() {
    let offers = team();
    let choice = offers.choose(&prefer("chatgpt/gpt-5.5")).unwrap();
    assert_eq!(offers.choose(&Preference::from(&choice)), Ok(choice));
}

#[test]
fn reasoning_and_options_are_checked_against_the_model() {
    let offers = team();
    let low = Preference {
        reasoning: Some(ReasoningLevel::Low),
        ..prefer("gpt-5.5")
    };
    assert_eq!(offers.choose(&low), Err(Refusal::ReasoningInvalid));
    let mut options = Map::new();
    options.insert("speed".into(), Value::String("fast".into()));
    let fast = Preference {
        model_options: options,
        ..prefer("gpt-5.5")
    };
    assert_eq!(
        offers.choose(&fast),
        Err(Refusal::OptionInvalid("speed".into()))
    );
}

#[test]
fn wire_shape_is_tagged_and_camel_case() {
    let choice = team().choose(&prefer("chatgpt/gpt-5.5")).unwrap();
    let json = serde_json::to_value(&choice).unwrap();
    assert_eq!(json["payer"]["kind"], "connection");
    assert_eq!(json["payer"]["connectionId"], "conn_codex");
    assert_eq!(json["agent"], "codex");
    let back: LaunchChoice = serde_json::from_value(json).unwrap();
    assert_eq!(back, choice);
}

#[test]
fn billing_is_read_from_harness_and_model() {
    use HarnessId::*;
    assert_eq!(
        Billing::of(Zuse, "managed/kimi-k2.6"),
        Some(Billing::Credits)
    );
    assert_eq!(Billing::Credits.harness(), Zuse);
    let native = Billing::of(Zuse, "chatgpt/gpt-6.1-sol").unwrap();
    assert_eq!(native.agent(), Some(Codex));
    assert_eq!(native.harness(), Zuse);
    assert_eq!(
        Billing::of(Zuse, "supergrok/grok-5").and_then(Billing::agent),
        Some(Grok)
    );
    // Zuse's harness has no subscription of its own.
    assert_eq!(Billing::of(Zuse, "gpt-6.1-sol"), None);
    assert_eq!(Billing::of(Zuse, "managed/"), None);
    let cli = Billing::of(ClaudeCode, "claude-opus-5-5").unwrap();
    assert_eq!((cli.agent(), cli.harness()), (Some(ClaudeCode), ClaudeCode));
    // A native model named under its own agent still runs natively.
    assert_eq!(
        Billing::of(Codex, "chatgpt/gpt-6.1-sol").unwrap().harness(),
        Zuse
    );
}

/// Pins which runtime capability each kind of turn needs. Changing how one of
/// these turns runs in the runtime means a new capability string here (and in
/// the runtime's advertised list), never an edit to an old one.
#[test]
fn each_billed_turn_names_its_runtime_capability() {
    use HarnessId::*;
    let table = [
        (
            Billing::of(Zuse, "managed/kimi-k2.6"),
            Some("rust-managed-inference-v2"),
        ),
        (
            Billing::of(Zuse, "chatgpt/gpt-6.1-sol"),
            Some("rust-native-models-v2"),
        ),
        (
            Billing::of(Zuse, "supergrok/grok-5"),
            Some("rust-native-models-v2"),
        ),
        (Billing::of(Codex, "gpt-6.1-sol"), None),
        (Billing::of(ClaudeCode, "claude-opus-5-5"), None),
    ];
    for (billing, capability) in table {
        assert_eq!(
            billing.unwrap().turn_capability(),
            capability,
            "{billing:?}"
        );
    }
}

#[test]
fn the_unlimited_mark_is_additive_for_older_peers() {
    // An older peer's model (no mark) reads as not unlimited, and a model
    // without the mark is written exactly as before.
    let old: Model = serde_json::from_value(serde_json::json!({
        "id": "managed/qwen/qwen4-35b-a3b",
        "label": "Qwen",
        "reasoningLevels": [],
    }))
    .unwrap();
    assert!(!old.unlimited);
    assert!(
        serde_json::to_value(&old)
            .unwrap()
            .get("unlimited")
            .is_none()
    );
    let marked = Model {
        unlimited: true,
        ..old
    };
    assert_eq!(serde_json::to_value(&marked).unwrap()["unlimited"], true);
}
