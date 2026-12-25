//! The message contract as fixtures. Every app is held to the same files, so
//! a change here is a change for every app.
use serde_json::{Value, json};
use zuse_protocol::{cloud_assets::Asset, cloud_task_commands::RunSelection, messages::*};

const BASE: &str = "/v1/cloud/workspaces/ws-1/conversations/session-1/messages";

fn fixture(name: &str) -> Value {
    let path = format!("{}/fixtures/messages/{name}", env!("CARGO_MANIFEST_DIR"));
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}
fn settings() -> RunSelection {
    serde_json::from_value(fixture("requests.json")["submit-run"]["body"]["settings"].clone())
        .unwrap()
}
fn submit(intent: Intent) -> Submit {
    Submit {
        message_id: "message-1".into(),
        content: Content::text("Fix the build"),
        settings: Some(settings()),
        intent,
    }
}
fn cases(file: &str) -> Vec<(String, Value)> {
    fixture(file)
        .as_object()
        .unwrap()
        .iter()
        .filter(|(name, _)| !name.starts_with('_'))
        .map(|(name, case)| (name.clone(), case.clone()))
        .collect()
}

#[test]
fn a_message_is_one_request_whatever_was_asked_for() {
    let requests = fixture("requests.json");
    assert_eq!(
        format!("/{}", messages_path("ws-1", "session-1").join("/")),
        BASE
    );
    for (name, intent) in [
        ("submit-run", Intent::Run),
        ("submit-queue", Intent::Queue),
        ("submit-join-turn", Intent::JoinTurn),
    ] {
        assert_eq!(requests[name]["path"], BASE, "{name}");
        assert_eq!(json!(submit(intent)), requests[name]["body"], "{name}");
    }
    let asset: Asset = serde_json::from_value(
        requests["submit-with-files"]["body"]["content"]["attachments"][0].clone(),
    )
    .unwrap();
    let with_files = Submit {
        content: Content {
            attachments: vec![asset],
            computer_files: vec!["/home/zuse/uploads/trace.log".into()],
            ..Content::text("Look at this")
        },
        ..submit(Intent::Run)
    };
    assert_eq!(json!(with_files), requests["submit-with-files"]["body"]);
    let plain = Submit {
        settings: None,
        ..submit(Intent::Run)
    };
    assert_eq!(
        json!(plain),
        requests["submit-on-conversation-settings"]["body"]
    );
    // The least a sender may write: an id and a text.
    let least: Submit =
        serde_json::from_value(json!({"messageId":"m","content":{"text":"Hi"}})).unwrap();
    assert_eq!(least.intent, Intent::Run);
    // What is sent is what is stored, with its settings.
    let stored = with_files.content.clone().into_input(with_files.settings);
    assert_eq!(Content::of(&stored), with_files.content);
}

#[test]
fn an_act_names_its_message_in_the_path() {
    let requests = fixture("requests.json");
    assert_eq!(
        format!("/{}", act_path("ws-1", "session-1", "message-1").join("/")),
        requests["act-cancel"]["path"].as_str().unwrap()
    );
    let act = |verb, revision| Act { verb, revision };
    for (name, act) in [
        ("act-cancel", act(Verb::Cancel, None)),
        ("act-retry", act(Verb::Retry, None)),
        ("act-dismiss", act(Verb::Dismiss, None)),
        ("act-move", act(Verb::Move { to_index: 0 }, Some(3))),
        ("act-send-now", act(Verb::SendNow, None)),
        ("act-join-turn", act(Verb::JoinTurn, None)),
        (
            "act-edit",
            act(
                Verb::Edit {
                    content: Box::new(Content::text("Fix the build and the tests")),
                },
                Some(3),
            ),
        ),
    ] {
        assert_eq!(json!(act), requests[name]["body"], "{name}");
        let read: Act = serde_json::from_value(requests[name]["body"].clone()).unwrap();
        assert_eq!(read, act, "{name}");
    }
    for name in ["read-first", "read-since", "read-ids"] {
        let query: ReadQuery = serde_json::from_value(requests[name]["query"].clone()).unwrap();
        assert_eq!(json!(query), requests[name]["query"], "{name}");
    }
}

#[test]
fn every_reply_is_a_receipt_a_refusal_or_no_answer() {
    for (name, reply) in cases("replies.json") {
        let status = reply["status"].as_u64().unwrap() as u16;
        let body = match &reply["body"] {
            Value::Null => vec![],
            Value::String(text) => text.clone().into_bytes(),
            other => serde_json::to_vec(other).unwrap(),
        };
        let kind = match answer_of(status, &body) {
            Answer::Receipt(_) => "receipt",
            Answer::Refused(_) => "refused",
            Answer::None => "none",
        };
        assert_eq!(kind, reply["answer"], "{name}");
    }
    let reply = |name: &str| -> Receipt {
        serde_json::from_value(fixture("replies.json")[name]["body"].clone()).unwrap()
    };
    assert_eq!(reply("accepted").state, MessageState::Accepted);
    assert_eq!(
        reply("held").held_reason.as_deref(),
        Some(held::COMPUTER_ASLEEP)
    );
    assert_eq!(
        reply("cancel-of-an-id-never-seen"),
        reply("late-submit-after-its-cancel")
    );
    assert_eq!(
        reply("cancel-of-a-started-message").state,
        MessageState::Started
    );
    let newer = reply("from-a-newer-server");
    assert_eq!(newer.state, MessageState::Other);
    assert_eq!(newer.held_reason.as_deref(), Some("solar-flare"));
}

#[test]
fn a_refusal_says_why_and_keeps_its_code() {
    for (name, refusal) in cases("refusals.json") {
        let status = refusal["status"].as_u64().unwrap() as u16;
        let body = serde_json::to_vec(&refusal["body"]).unwrap();
        let Answer::Refused(read) = answer_of(status, &body) else {
            panic!("{name} is a refusal");
        };
        assert_eq!(read.code, refusal["body"]["code"], "{name}");
        if name == "from-a-newer-server" {
            assert_eq!(read.reason, RefusalReason::Other);
        } else {
            let reason = name.split('/').next().unwrap();
            assert_eq!(json!(read.reason), reason, "{name}");
            assert_eq!(json!(read), refusal["body"], "{name}");
        }
        assert!(!held::ALL.contains(&name.as_str()) || name == held::PLAN_OR_CREDITS_NEEDED);
    }
}

#[test]
fn a_read_carries_records_a_revision_and_the_settings() {
    for (name, page) in cases("records.json") {
        let read: Records = serde_json::from_value(page.clone()).unwrap();
        let mut written = json!(read);
        if let Some(asked) = page.get("asked") {
            written["asked"] = asked.clone();
            let _: ReadQuery = serde_json::from_value(asked.clone()).unwrap();
        }
        assert_eq!(written, page, "{name}");
        assert!(
            read.records.iter().all(|r| r.revision <= read.revision),
            "{name}"
        );
        assert!(read.records.len() <= MAX_READ);
    }
    let first: Records = serde_json::from_value(fixture("records.json")["first"].clone()).unwrap();
    assert_eq!(
        first.records.iter().map(|m| m.state).collect::<Vec<_>>(),
        [
            MessageState::Finished,
            MessageState::Interrupted,
            MessageState::Started,
            MessageState::Held
        ]
    );
    assert!(first.records[1].can_retry && first.records[1].notice_open);
    assert!(first.records[2].waiting_for_person);
    assert_eq!(first.settings.revision, 41);
}

/// The desktop reads a sender's header with these functions, and the phones
/// are held to the same cases.
#[test]
fn a_header_shows_as_its_sender_and_words_never_as_text() {
    use zuse_protocol::presentation::{intern_message::*, intern_threads::*};
    for (name, case) in cases("sender-headers.json") {
        let text = case["text"].as_str().unwrap();
        let shown = parse_display(text).map(|(sender, body)| {
            let mut shown = json!({"name": sender.name, "text": body});
            if sender.activity {
                // The desktop's line (`thread_report` in crates/ui/src/transcript.rs)
                // for a thread its Intern doesn't list.
                let source = sender.name.strip_suffix(" · Activity");
                let source = without_delegation_header(source.unwrap_or(&sender.name));
                let source: String = zuse_protocol::view::single_line(source)
                    .chars()
                    .take(60)
                    .collect();
                let source = if source.is_empty() {
                    "A thread"
                } else {
                    &source
                };
                shown["report"] = match report_outcome(body) {
                    (outcome, 1) => format!("{source} {}", outcome.label()),
                    (_, updates) => format!("{source} {updates} updates"),
                }
                .into();
            }
            shown
        });
        assert_eq!(json!(shown), case["shown"], "{name}");
    }
}

#[test]
fn a_chats_models_are_listed_as_the_desktop_lists_them() {
    use zuse_protocol::{cloud_catalog::CloudAgentCatalog, cloud_launch::Offers};
    for (name, case) in cases("chat-models.json") {
        let answer = &case["answer"];
        let offers: Offers = serde_json::from_value(answer["offers"].clone()).unwrap_or_default();
        let listed = offers.picker_catalog().unwrap_or_else(|| {
            serde_json::from_value::<CloudAgentCatalog>(answer["catalog"].clone()).unwrap()
        });
        let shown: Vec<Value> = listed
            .providers
            .iter()
            .filter(|agent| !agent.models.is_empty())
            .map(|agent| {
                let models: Vec<&str> = agent.models.iter().map(|m| m.id.as_str()).collect();
                json!({"id": agent.id, "name": agent.name, "defaultModel": agent.default_model, "models": models})
            })
            .collect();
        assert_eq!(json!(shown), case["shown"], "{name}");
    }
}
