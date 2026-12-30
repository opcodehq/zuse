use super::watch::case_id;
use super::*;
use crate::interns::tests::{command, config, worker};
use chrono::{DateTime, Duration, Utc};
use zuse_protocol::presentation::intern_message;
use zuse_protocol::{Session, SessionStatus};

const PNG: &[u8] = b"\x89PNG\r\n\x1a\nfixture";

struct Fixture {
    core: crate::EngineCore,
    now: DateTime<Utc>,
    dir: tempfile::TempDir,
}

fn set_mode(mode: LeadMode) -> LeadCommand {
    LeadCommand::SetMode {
        mode,
        model: Some(config().coordinator_model),
    }
}

impl Fixture {
    fn new(mode: LeadMode) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let core = crate::EngineCore::assemble_with_profile(
            crate::EngineProfile::local(&dir.path().join("engine")).unwrap(),
            Arc::new(crate::HarnessRegistry::new()),
            zuse_protocol::HarnessId::Mock,
            None,
        )
        .unwrap();
        let f = Self {
            core,
            now: Utc::now(),
            dir,
        };
        f.owner(set_mode(mode)).unwrap();
        f
    }

    fn act(&self, id: &str, lead: InternAction, owner: bool) -> Result<Option<Intern>> {
        let command = command(INTERN_ID, id, lead);
        let input = serde_json::to_string(&command).unwrap();
        let actor = (!owner).then_some("Lead");
        self.core
            .interns
            .command_received(&input, command, actor, !owner, |_, _| Ok(None))
    }
    fn owner(&self, lead: LeadCommand) -> Result<Option<Intern>> {
        let id = uuid::Uuid::new_v4().to_string();
        self.act(&id, InternAction::Lead { lead }, true)
    }
    /// The lead's own command, as its agent sends it.
    fn lead(&self, lead: LeadCommand) -> Result<Option<Intern>> {
        let id = uuid::Uuid::new_v4().to_string();
        self.act(&id, InternAction::Lead { lead }, false)
    }

    fn write(&self, chat: &str, id: &str, role: &str, part: serde_json::Value) {
        let entry = serde_json::from_value(serde_json::json!({
            "id": id, "role": role, "deviceId": self.core.device_id,
            "createdAt": self.now.timestamp_millis(), "parts": [part],
        }))
        .unwrap();
        let doc = self.core.doc_host.open(chat).unwrap().doc_arc();
        doc.push_message(&entry).unwrap();
    }
    fn says(&self, chat: &str, id: &str, role: &str, text: &str) {
        let part = serde_json::json!({"kind": "text", "id": "t", "text": text});
        self.write(chat, id, role, part);
    }
    fn chat(&self, id: &str, said: &str) {
        self.core
            .workspace
            .create_chat(id, None, Some(&self.core.device_id), None, None)
            .unwrap();
        self.says(id, &format!("{id}-turn"), "assistant", said);
    }
    /// `id`, idle since `minutes` ago.
    fn stopped(&self, id: &str, minutes: i64) -> Session {
        let at = self.now - Duration::minutes(minutes);
        serde_json::from_value(serde_json::json!({
            "chatId": id, "deviceId": self.core.device_id, "status": "idle",
            "updatedAt": at, "lastCompletedTurn": format!("{id}-turn"),
            "lastCompletedTurnAt": at,
        }))
        .unwrap()
    }

    fn intern(&self) -> Intern {
        self.core.interns.get(INTERN_ID).unwrap()
    }
    fn list(&self, sessions: &[Session], now: DateTime<Utc>) -> usize {
        let core = &self.core;
        core.interns
            .list_stopped_chats(
                &self.intern(),
                sessions,
                &core.workspace,
                &core.doc_host,
                now,
            )
            .unwrap()
    }
    fn last_list(&self) -> String {
        let mut events = self.core.interns.events(INTERN_ID).unwrap();
        events.retain(|event| event.kind == KIND);
        events.pop().unwrap().summary
    }
    /// The lists so far reached the lead, recorded as a real wake is.
    fn read(&self) {
        let interns = &self.core.interns;
        let chat = self.intern().coordinator_chat_id;
        let pending: Vec<_> = interns
            .events(INTERN_ID)
            .unwrap()
            .into_iter()
            .map(|event| (supervision::event_id(&[&chat, &event.id]), event))
            .collect();
        supervision::mark_woken(interns, &chat, &pending, "turn").unwrap();
    }
    fn cards(&self) -> Vec<String> {
        let cases = self.intern().lead.unwrap().cases;
        cases.into_iter().map(|case| case.chat_id).collect()
    }
    /// The owner writes in the lead's chat.
    fn owner_writes(&self) {
        let chat = self.intern().coordinator_chat_id;
        std::thread::sleep(std::time::Duration::from_millis(2));
        person::wrote_now(&self.core.interns.inner.db.lock().unwrap(), &chat).unwrap();
    }

    /// Hands queued answers out, with `sessions` as they are now.
    fn deliver(&self, sessions: &[Session]) -> Vec<(String, String)> {
        let core = &self.core;
        let mut told = vec![];
        for (id, _, chat, action, _) in core.interns.outbox().unwrap() {
            let InternAction::Lead {
                lead: LeadCommand::Send { case_id, text },
            } = action
            else {
                continue;
            };
            core.interns
                .deliver_lead_reply(
                    &self.intern(),
                    &id,
                    &case_id,
                    &text,
                    sessions,
                    &core.doc_host,
                    &core.chat_runtime,
                )
                .unwrap();
            let doc = core.doc_host.open(&chat).unwrap().doc_arc();
            for command in doc.read_commands().unwrap() {
                if let zuse_doc::SessionCommandPayload::Run { request, .. } = command.payload {
                    told.push((chat.clone(), request.prompt));
                }
            }
        }
        told
    }
}

fn case(chat: &str) -> String {
    case_id(chat, &format!("{chat}-turn"))
}
fn answer(chat: &str) -> LeadCommand {
    LeadCommand::Answer {
        case_id: case(chat),
        ask: "Wants to run the tests.".into(),
        reply: "Go on.".into(),
        images: vec![],
        asks_owner: false,
    }
}
fn send(chat: &str) -> LeadCommand {
    LeadCommand::Send {
        case_id: case(chat),
        text: "Go on.".into(),
    }
}

#[tokio::test]
async fn a_stopped_chat_is_listed_once_and_none_is_lost_while_a_list_is_on_its_way() {
    let f = Fixture::new(LeadMode::Ask);
    f.chat("a", "Should I run the tests?");
    f.chat("b", "Done.");
    assert_eq!(
        f.list(&[f.stopped("a", 2)], f.now),
        0,
        "the owner had no time"
    );
    assert_eq!(f.list(&[f.stopped("a", 60 * 25)], f.now), 0);
    assert_eq!(f.list(&[f.stopped("a", 5)], f.now), 1);
    assert!(f.last_list().contains("Should I run the tests?"));

    let later = f.now + Duration::minutes(20);
    let sessions = [f.stopped("a", 5), f.stopped("b", 5)];
    assert_eq!(f.list(&sessions, later), 0, "the first list is unread");
    f.read();
    assert_eq!(f.list(&sessions, later), 1);
    let list = f.last_list();
    assert!(list.contains(&case("b")) && list.contains("still without your answer"));
    f.core.shutdown().await;
}

#[tokio::test]
async fn chats_that_are_not_waiting_for_the_owner_are_left_out() {
    let f = Fixture::new(LeadMode::Auto);
    for id in [
        "running",
        "asking",
        "archived",
        "answered",
        "elsewhere",
        "planning",
    ] {
        f.chat(id, "Next?");
    }
    let with = |id: &str, status| Session {
        status,
        ..f.stopped(id, 5)
    };
    let workspace = &f.core.workspace;
    workspace.set_chat_archived("archived", true).unwrap();
    let plan = serde_json::json!({"harness": "mock", "plan": true, "sandbox": "auto"});
    workspace
        .set_chat_config("planning", &serde_json::from_value(plan).unwrap())
        .unwrap();
    // A Stop after the finished turn: the owner was there.
    f.core
        .doc_host
        .queue_identified_command(
            "answered",
            zuse_doc::SessionCommandPayload::Interrupt {},
            vec![],
            "stop".into(),
        )
        .unwrap();
    let own = f.intern().coordinator_chat_id;
    f.chat(&own, "Hello");
    let sessions = [
        with("running", SessionStatus::Working),
        with("asking", SessionStatus::AwaitingInput),
        f.stopped("archived", 5),
        f.stopped("planning", 5),
        f.stopped("answered", 5),
        f.stopped(&own, 5),
        Session {
            device_id: "other".into(),
            ..f.stopped("elsewhere", 5)
        },
    ];
    assert_eq!(f.list(&sessions, f.now), 0);
    f.core.shutdown().await;
}

#[tokio::test]
async fn asking_first_nothing_leaves_without_the_owner() {
    let f = Fixture::new(LeadMode::Ask);
    f.chat("a", "Run the tests?");
    f.chat("b", "Ship it?");
    assert!(f.lead(answer("a")).is_err(), "nothing was listed");
    let sessions = [f.stopped("a", 5), f.stopped("b", 6)];
    assert_eq!(f.list(&sessions, f.now), 2);
    f.owner_writes();
    assert!(f.lead(send("a")).is_err(), "there is no card yet");
    f.lead(answer("a")).unwrap();
    f.lead(answer("b")).unwrap();
    assert_eq!(f.cards(), ["b", "a"], "the longest waiting first");
    assert!(f.lead(send("a")).is_err(), "the owner hasn't seen it");
    assert!(f.deliver(&sessions).is_empty());

    f.owner_writes();
    f.lead(send("a")).unwrap();
    let told = f.deliver(&sessions);
    assert_eq!(told.len(), 1);
    let (sender, body) = intern_message::parse(&told[0].1).unwrap();
    assert_eq!((sender.intern_id.as_str(), body), (INTERN_ID, "Go on."));
    assert!(f.owner(send("a")).is_err(), "one answer for each stop");

    // The owner's own button needs no words.
    f.owner(send("b")).unwrap();
    assert_eq!(f.deliver(&sessions).len(), 1);
    assert!(f.cards().is_empty());
    f.core.shutdown().await;
}

#[tokio::test]
async fn phones_hear_of_a_card_while_it_is_news() {
    let f = Fixture::new(LeadMode::Ask);
    f.chat("a", "Run the tests?");
    assert_eq!(f.list(&[f.stopped("a", 5)], f.now), 1);
    let on_phones = |after: i64| {
        let now = crate::now_ms() + after;
        f.core.interns.lead_on_phones(now).unwrap()
    };
    assert!(on_phones(0).cards.is_empty(), "listed, but no card yet");
    f.lead(answer("a")).unwrap();
    assert!(on_phones(0).cards.contains_key("a"));
    assert_eq!(
        on_phones(0).coordinator,
        Some(f.intern().coordinator_chat_id)
    );
    assert!(on_phones(ON_PHONES_MS + 1000).cards.is_empty());
    f.owner(set_mode(LeadMode::Off)).unwrap();
    assert!(on_phones(0).cards.is_empty(), "off is off");
    f.owner(set_mode(LeadMode::Ask)).unwrap();
    f.owner(send("a")).unwrap();
    assert!(on_phones(0).cards.is_empty());
    f.core.shutdown().await;
}

#[tokio::test]
async fn auto_leaves_the_owners_choices_to_the_owner() {
    let f = Fixture::new(LeadMode::Auto);
    let shot = f.dir.path().join("shot.png");
    std::fs::write(&shot, PNG).unwrap();
    for id in ["plain", "price", "looks", "often"] {
        f.chat(id, "Next?");
    }
    let read = serde_json::json!({
        "kind": "tool", "id": "r", "resolved": true,
        "call": {"kind": "readFile", "path": shot},
    });
    f.write("looks", "looks-read", "assistant", read);
    let nudge = intern_message::envelope(&f.intern(), "Go on.");
    f.says("often", "p", "user", "Build it");
    for id in ["n1", "n2", "n3"] {
        f.says("often", id, "user", &nudge);
    }
    let sessions = ["plain", "price", "looks", "often"].map(|id| f.stopped(id, 5));
    assert_eq!(f.list(&sessions, f.now), 4);

    f.lead(answer("plain")).unwrap();
    f.lead(answer("often")).unwrap();
    let mut asks = answer("price");
    let LeadCommand::Answer { asks_owner, .. } = &mut asks else {
        unreachable!()
    };
    *asks_owner = true;
    f.lead(asks).unwrap();
    let with_picture = |path: String| LeadCommand::Answer {
        case_id: case("looks"),
        ask: "Which one?".into(),
        reply: "This one.".into(),
        images: vec![LeadImage {
            name: "Cards".into(),
            path,
            reply: None,
        }],
        asks_owner: false,
    };
    let list = f.last_list();
    let kept = list
        .lines()
        .find_map(|line| line.strip_prefix("- ")?.split(" (").next())
        .unwrap();
    let outside = f.lead(with_picture(shot.to_string_lossy().into()));
    assert!(outside.is_err(), "only a listed picture is shown");
    f.lead(with_picture(kept.into())).unwrap();
    // The card keeps the picture as it was.
    std::fs::write(&shot, b"something else").unwrap();
    let uploads = f.core.doc_host.uploads().unwrap();
    assert_eq!(
        uploads.read_chunk(kept, 0, &[]).unwrap().mime_type,
        "image/png"
    );

    let mut cards = f.cards();
    cards.sort();
    assert_eq!(cards, ["looks", "often", "price"]);
    let told: Vec<String> = f.deliver(&sessions).into_iter().map(|(c, _)| c).collect();
    assert_eq!(told, ["plain"]);
    f.core.shutdown().await;
}

#[tokio::test]
async fn an_answer_never_lands_in_a_chat_that_moved_on() {
    let f = Fixture::new(LeadMode::Auto);
    f.chat("a", "Run the tests?");
    f.chat("b", "Next?");
    let sessions = [f.stopped("a", 5), f.stopped("b", 5)];
    assert_eq!(f.list(&sessions, f.now), 2);
    f.read();
    f.lead(answer("a")).unwrap();
    let mut newer = f.stopped("a", 0);
    newer.last_completed_turn = Some("a-newer-turn".into());
    assert!(f.deliver(&[newer]).is_empty());

    // A card goes with its stop.
    f.owner(set_mode(LeadMode::Ask)).unwrap();
    f.lead(answer("b")).unwrap();
    f.core.interns.settle_lead_cases(&sessions).unwrap();
    assert_eq!(f.cards(), ["b"]);
    let working = Session {
        status: SessionStatus::Working,
        ..f.stopped("b", 5)
    };
    f.core.interns.settle_lead_cases(&[working]).unwrap();
    assert!(f.cards().is_empty());
    assert!(f.owner(send("b")).is_err());

    // It hears about the first one with the next list.
    f.chat("c", "Next?");
    let later = f.now + Duration::minutes(20);
    assert_eq!(f.list(&[f.stopped("c", 5)], later), 1);
    assert!(f.last_list().contains("wasn't sent: the chat had moved on"));
    f.core.shutdown().await;
}

#[tokio::test]
async fn a_chat_that_stopped_before_a_restart_is_still_listed_and_answered() {
    let f = Fixture::new(LeadMode::Ask);
    f.chat("a", "Next?");
    // All that is left of a stop once the engine that ran it is gone.
    f.core.workspace.record_session(&f.stopped("a", 5));
    let pass = || {
        let core = &f.core;
        supervision::reconcile(
            &core.interns,
            &core.sessions,
            &core.workspace,
            &core.doc_host,
            &core.chat_runtime,
            &Default::default(),
        )
        .unwrap();
    };
    pass();
    f.lead(answer("a")).unwrap();
    pass();
    assert_eq!(f.cards(), ["a"]);
    f.owner(send("a")).unwrap();
    pass();
    assert!(f.cards().is_empty());
    let doc = f.core.doc_host.open("a").unwrap().doc_arc();
    assert_eq!(doc.read_commands().unwrap().len(), 1);
    f.core.shutdown().await;
}

#[tokio::test]
async fn an_answer_that_could_not_be_sent_comes_back_as_its_card() {
    let f = Fixture::new(LeadMode::Ask);
    f.chat("a", "Next?");
    assert_eq!(f.list(&[f.stopped("a", 5)], f.now), 1);
    f.lead(answer("a")).unwrap();
    let mut mine = send("a");
    if let LeadCommand::Send { text, .. } = &mut mine {
        *text = "Push it first.".into();
    }
    f.owner(mine).unwrap();
    assert!(f.cards().is_empty());
    assert!(f.deliver(&[]).is_empty());
    let cases = f.intern().lead.unwrap().cases;
    assert_eq!(cases.len(), 1);
    assert_eq!(cases[0].reply, "Push it first.");
    f.owner(send("a")).unwrap();
    assert_eq!(f.deliver(&[f.stopped("a", 5)]).len(), 1);
    f.core.shutdown().await;
}

#[tokio::test]
async fn only_the_owner_starts_the_lead_and_sets_its_mode() {
    let f = Fixture::new(LeadMode::Ask);
    assert!(f.lead(set_mode(LeadMode::Auto)).is_err());
    let worker = InternWorker {
        chat_id: "a".into(),
        device_id: f.core.device_id.clone(),
        ..worker()
    };
    let adopt = InternAction::AdoptWorker { worker };
    let error = f.act("adopt", adopt, false).unwrap_err();
    assert!(error.to_string().contains("runs no threads"));
    let rename = InternAction::SetIdentity {
        name: Some("Iris".into()),
        mascot: None,
        color: None,
    };
    assert!(f.act("rename", rename, false).is_err());
    assert_eq!(f.intern().config.name, "Lead");

    f.chat("a", "Next?");
    f.owner(set_mode(LeadMode::Off)).unwrap();
    assert_eq!(f.list(&[f.stopped("a", 5)], f.now), 0);
    f.owner(set_mode(LeadMode::Auto)).unwrap();
    assert_eq!(f.intern().lead.unwrap().mode, LeadMode::Auto);

    f.act("delete", InternAction::Delete, true).unwrap();
    assert!(f.lead(set_mode(LeadMode::Auto)).is_err());
    assert!(f.core.interns.get(INTERN_ID).is_err());
    f.core.shutdown().await;
}

#[tokio::test]
async fn what_the_lead_learns_from_holds_no_secrets_and_no_agent_messages() {
    let f = Fixture::new(LeadMode::Ask);
    f.chat("a", "Which key?");
    let key = format!("sk-{}", "aB3dE5fG7hJ9kL1m".repeat(3));
    f.says("a", "1", "user", &format!("use {key} and push"));
    f.says("a", "2", "assistant", "Pushed.");
    let nudge = intern_message::envelope(&f.intern(), "Ship it.");
    f.says("a", "3", "user", &nudge);
    let core = &f.core;
    let replies = core
        .interns
        .owner_replies(&core.doc_host, &core.workspace)
        .unwrap();
    let text = serde_json::to_string(&replies).unwrap();
    assert_eq!(replies.len(), 1, "{text}");
    assert!(text.contains("and push") && text.contains("Which key?"));
    assert!(!text.contains(&key[..20]), "{text}");
    f.core.shutdown().await;
}
