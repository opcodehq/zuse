//! The message contract as fixtures. The phone and web apps are held to the
//! same files, so a change here is a change for every app.
use serde_json::{Value, json};
use zuse_protocol::{
    cloud_task_commands::{Input, Request, RunSelection},
    messages::*,
};

fn fixture(name: &str) -> Value {
    let path = format!("{}/fixtures/messages/{name}", env!("CARGO_MANIFEST_DIR"));
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}
/// Null and absent read the same everywhere.
fn without_nulls(value: Value) -> Value {
    match value {
        Value::Object(fields) => fields
            .into_iter()
            .filter(|(_, value)| !value.is_null())
            .map(|(key, value)| (key, without_nulls(value)))
            .collect::<serde_json::Map<_, _>>()
            .into(),
        Value::Array(items) => items.into_iter().map(without_nulls).collect(),
        other => other,
    }
}
fn input() -> Input {
    let selection: RunSelection = serde_json::from_value(
        fixture("requests.json")["run"]["action"]["input"]["runSelection"].clone(),
    )
    .unwrap();
    Input {
        run_selection: Some(selection),
        ..Input::text("Fix the build".into())
    }
}
fn assert_request(name: &str, request: Request) {
    assert_eq!(
        without_nulls(serde_json::to_value(&request).unwrap()),
        fixture("requests.json")[name],
        "{name}"
    );
}

#[test]
fn a_message_is_one_request_whatever_was_asked_for() {
    for (name, intent) in [
        ("run", Intent::Run),
        ("queue", Intent::Queue),
        ("join-turn", Intent::JoinTurn),
    ] {
        assert_request(
            name,
            message_request("session-1", "message-1", input(), intent),
        );
    }
}

#[test]
fn an_act_names_its_message_as_the_server_knows_it() {
    let mut record: MessageRecord =
        serde_json::from_value(fixture("history.json")["messages"][3].clone()).unwrap();
    record.message_id = "message-1".into();
    for (name, verb) in [
        ("retry", Verb::Retry),
        ("dismiss", Verb::Dismiss),
        ("remove", Verb::Remove),
        ("move", Verb::Move { to_index: 0 }),
        ("send-now", Verb::SendNow),
        ("steer-now", Verb::JoinTurn),
        (
            "edit",
            Verb::Edit {
                input: Box::new(input()),
            },
        ),
    ] {
        assert_request(name, act_request("click-1", &record, verb));
    }
    record.queue_id = None;
    let request = json!(act_request("click-1", &record, Verb::Remove));
    assert_eq!(request["action"]["queueId"], "message-1");
}

#[test]
fn a_reply_reads_from_every_server() {
    let reply = |name: &str| -> SendReply {
        serde_json::from_value(fixture("replies.json")[name].clone()).unwrap()
    };
    assert_eq!(
        reply("accepted").message.unwrap().state,
        MessageState::Accepted
    );
    assert_eq!(
        reply("held").message.unwrap().held_reason.as_deref(),
        Some(held::COMPUTER_UPDATING)
    );
    assert_eq!(reply("before-message-records").message, None);
    let newer = reply("from-a-newer-server").message.unwrap();
    assert_eq!(newer.state, MessageState::Other);
    assert_eq!(newer.held_reason.as_deref(), Some("solar-flare"));
}

#[test]
fn a_history_read_carries_records_and_settings() {
    let page = fixture("history.json");
    assert_eq!(page["messageRecordVersion"], MESSAGE_RECORD_VERSION);
    assert_eq!(
        page["conversationSettingsVersion"],
        CONVERSATION_SETTINGS_VERSION
    );
    let messages: Vec<MessageRecord> = serde_json::from_value(page["messages"].clone()).unwrap();
    assert_eq!(
        messages.iter().map(|m| m.state).collect::<Vec<_>>(),
        [
            MessageState::Finished,
            MessageState::Interrupted,
            MessageState::Started,
            MessageState::Held
        ]
    );
    assert!(messages[1].can_retry && messages[1].notice_open);
    assert!(messages[2].waiting_for_person);
    let settings: SettingsView =
        serde_json::from_value(page["conversationSettings"].clone()).unwrap();
    assert_eq!(settings.revision, 41);
    assert_eq!(json!(settings), page["conversationSettings"]);
}

#[test]
fn a_pick_names_only_what_changed() {
    for (name, wire) in fixture("picks.json").as_object().unwrap() {
        let pick: SettingsPick = serde_json::from_value(wire.clone()).unwrap();
        assert_eq!(json!(pick), *wire, "{name}");
    }
}

#[test]
fn a_refusal_says_why_and_keeps_its_code() {
    for (code, reason) in REFUSALS {
        let refusal = Refusal::from_code(code);
        assert_eq!((&refusal.reason, refusal.code.as_str()), (reason, *code));
        assert!(!held::ALL.contains(code), "{code} is held, not refused");
    }
    assert_eq!(Refusal::from_code("new_code").reason, RefusalReason::Other);
}
