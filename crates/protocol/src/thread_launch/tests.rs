use super::*;
use serde_json::json;

fn usable() -> CloudAgentCatalog {
    serde_json::from_value(json!({"providers": [
        {"id": "claude-code", "name": "Claude", "defaultModel": "claude-opus-5-5", "models": [
            {"id": "claude-opus-5-5", "label": "Opus", "reasoningLevels": ["low", "high"], "options": [
                {"id": "contextWindow", "label": "Context", "defaultChoice": "200k",
                 "choices": [{"id": "200k", "label": "200k"}, {"id": "1m", "label": "1M"}]},
                {"id": "speed", "label": "Speed", "defaultChoice": "standard",
                 "choices": [{"id": "standard", "label": "Standard"}, {"id": "fast", "label": "Fast"}]}]},
            {"id": "claude-haiku-4-5", "label": "Haiku", "reasoningLevels": ["low"]}]},
        {"id": "zuse", "name": "Zuse", "defaultModel": "", "models": [
            {"id": "managed/claude-opus-5.5", "label": "Opus", "reasoningLevels": ["low", "high"]}]}]}))
    .unwrap()
}
fn own() -> ChatConfig {
    serde_json::from_value(json!({
        "harness": "claude-code", "model": "claude-opus-5-5", "reasoning": "high",
        "modelOptions": {"contextWindow": "1m", "zuseClaudeConnection": "direct"},
        "sandbox": "auto", "plan": false}))
    .unwrap()
}
fn asked(value: serde_json::Value) -> InternModel {
    serde_json::from_value(value).unwrap()
}
fn chosen(value: serde_json::Value, reasoning: Option<ReasoningLevel>) -> ChatConfig {
    choose(Some(&asked(value)), reasoning, &own(), &usable().into()).unwrap()
}
fn refusal(value: serde_json::Value, reasoning: Option<ReasoningLevel>) -> Refusal {
    match choose(Some(&asked(value)), reasoning, &own(), &usable().into()) {
        Err(Undecided::Refused(refusal)) => refusal,
        other => panic!("not refused: {other:?}"),
    }
}

#[test]
fn a_named_model_always_wins() {
    let thread = chosen(
        json!({"harness": "zuse", "model": "managed/claude-opus-5.5"}),
        None,
    );
    assert_eq!(thread.harness, HarnessId::Zuse);
    assert_eq!(thread.model.as_deref(), Some("managed/claude-opus-5.5"));
    // The chat's level and options are another agent's: not carried over,
    // though this model has that level too.
    assert_eq!(thread.reasoning, None);
    assert!(thread.model_options.is_empty());
    assert_eq!(thread.sandbox, own().sandbox);
}

#[test]
fn what_the_intern_left_out_is_its_own_chats_where_the_model_has_it() {
    let opus = json!({"harness": "claude-code", "model": "claude-opus-5-5"});
    let thread = chosen(opus.clone(), None);
    assert_eq!(thread.reasoning, Some(ReasoningLevel::High));
    assert_eq!(json!(thread.model_options), json!({"contextWindow": "1m"}));
    // Haiku has neither the high level nor the option.
    let thread = chosen(
        json!({"harness": "claude-code", "model": "claude-haiku-4-5"}),
        None,
    );
    assert_eq!(thread.reasoning, None);
    assert!(thread.model_options.is_empty());
    // What was named wins; one named option leaves the others inherited.
    let mut fast = opus;
    fast["modelOptions"] = json!({"speed": "fast"});
    let thread = chosen(fast, Some(ReasoningLevel::Low));
    assert_eq!(thread.reasoning, Some(ReasoningLevel::Low));
    assert_eq!(
        json!(thread.model_options),
        json!({"contextWindow": "1m", "speed": "fast"})
    );
}

#[test]
fn without_a_choice_the_thread_runs_as_the_intern_does() {
    let thread = choose(None, None, &own(), &usable().into()).unwrap();
    assert_eq!(thread.model, own().model);
    assert_eq!(thread.reasoning, own().reasoning);
    // The agent alone means that agent's model of the chat; another agent
    // needs a model named, never one picked for the Intern.
    let thread = chosen(json!({"harness": "claude-code"}), None);
    assert_eq!(thread.model, own().model);
    assert_eq!(
        refusal(json!({"harness": "zuse"}), None),
        Refusal::ModelUnavailable
    );
}

#[test]
fn an_app_sending_its_devices_sign_in_is_no_model_setting() {
    let thread = chosen(
        json!({"harness": "claude-code", "model": "claude-opus-5-5",
               "modelOptions": {"zuseClaudeConnection": "direct", "zuseAgentAccount": "a"}}),
        None,
    );
    assert_eq!(json!(thread.model_options), json!({"contextWindow": "1m"}));
}

#[test]
fn a_choice_that_cannot_run_is_refused_never_replaced() {
    let opus = json!({"harness": "claude-code", "model": "claude-opus-5-5"});
    assert_eq!(
        refusal(json!({"harness": "claude-code", "model": "gone"}), None),
        Refusal::ModelUnavailable
    );
    assert_eq!(
        refusal(json!({"harness": "codex", "model": "gpt-6"}), None),
        Refusal::AgentNotConnected(HarnessId::Codex)
    );
    assert_eq!(
        refusal(opus.clone(), Some(ReasoningLevel::Ultra)),
        Refusal::ReasoningInvalid
    );
    let mut option = opus;
    option["modelOptions"] = json!({"speed": "warp"});
    assert_eq!(
        refusal(option, None),
        Refusal::OptionInvalid("speed".into())
    );
}

#[test]
fn a_refusal_names_the_model_the_reason_and_what_runs_now() {
    let gone = asked(json!({"harness": "claude-code", "model": "claude-opus-9"}));
    let text = explain(&Refusal::ModelUnavailable, &gone, None, &usable());
    for part in [
        "claude-opus-9 on claude-code",
        "does not offer that model",
        "claude-code: claude-opus-5-5, claude-haiku-4-5; zuse: managed/claude-opus-5.5",
        "new commandId",
    ] {
        assert!(text.contains(part), "{part:?} not in {text}");
    }
    let codex = asked(json!({"harness": "codex", "model": "gpt-6"}));
    let text = explain(
        &Refusal::AgentNotConnected(HarnessId::Codex),
        &codex,
        None,
        &usable(),
    );
    assert!(text.contains("codex has no sign-in"), "{text}");
    let haiku = asked(json!({"harness": "claude-code", "model": "claude-haiku-4-5"}));
    let text = explain(
        &Refusal::ReasoningInvalid,
        &haiku,
        Some(ReasoningLevel::Max),
        &usable(),
    );
    assert!(
        text.contains("no max reasoning level; it has low"),
        "{text}"
    );
}

#[test]
fn only_answers_a_retry_cannot_change_are_refusals() {
    for code in REFUSALS {
        assert!(refused(code).is_some(), "{code}");
    }
    assert_eq!(
        refused("managed_inference_not_enabled"),
        Some(Refusal::ModelUnavailable)
    );
    for code in [
        "runtime_authority_unreachable",
        "runtime_authority_unavailable",
        "managed_inference_disabled",
        "cloud_workspace_idempotency_conflict",
    ] {
        assert_eq!(refused(code), None, "{code}");
    }
}

/// A list that could not be read refuses nothing of the agent it is about;
/// what is known to run still runs, and every other agent is still decided.
#[test]
fn a_list_that_could_not_be_read_refuses_nothing() {
    let mut lists: ThreadModels = serde_json::from_value(json!({"providers": [
        {"id": "codex", "name": "Codex", "defaultModel": "gpt-5", "models": [
            {"id": "gpt-5", "label": "5", "reasoningLevels": ["low"]}]},
        {"id": "antigravity", "name": "Antigravity", "defaultModel": "gemini-4", "models": [
            {"id": "gemini-4", "label": "4"}]},
        {"id": "claude-code", "name": "Claude", "defaultModel": "claude-opus-5-5", "models": [
            {"id": "claude-opus-5-5", "label": "Opus"}]}],
        "unread": ["codex", "antigravity", "zuse", "from-the-future"]}))
    .unwrap();
    let decide = |lists: &ThreadModels, harness: &str, model: &str, level| {
        let asked = asked(json!({"harness": harness, "model": model}));
        choose(Some(&asked), level, &own(), lists).map(|thread| thread.model.unwrap())
    };
    for (harness, model) in [
        ("codex", "gpt-6"),
        // The same sign-in's model on Zuse's own harness.
        ("zuse", "chatgpt/gpt-6"),
        ("antigravity", "gemini-5"),
        ("zuse", "managed/plan-only"),
    ] {
        assert_eq!(
            decide(&lists, harness, model, None),
            Err(Undecided::Unread),
            "{harness} {model}"
        );
    }
    // Its levels are the list's to say as well.
    let high = Some(ReasoningLevel::High);
    assert_eq!(
        decide(&lists, "codex", "gpt-5", high),
        Err(Undecided::Unread)
    );
    assert_eq!(decide(&lists, "codex", "gpt-5", None), Ok("gpt-5".into()));
    let gone = Err(Undecided::Refused(Refusal::ModelUnavailable));
    assert_eq!(decide(&lists, "claude-code", "claude-opus-9", None), gone);
    // The list is back, and says no.
    lists.unread.clear();
    assert_eq!(decide(&lists, "codex", "gpt-6", None), gone);
    assert!(!REFUSALS.contains(&UNREAD) && refused(UNREAD).is_none());
}
