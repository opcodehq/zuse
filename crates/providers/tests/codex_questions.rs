//! Questions Codex asks without waiting for the answer (0.177.3), against
//! `tests/fixtures/fake-codex-questions.sh`. For a person they are questions
//! like any other: a card, a run that waits, and an answer that is heard once.

#![cfg(unix)]

use std::path::PathBuf;
use std::time::Duration;

use futures::StreamExt;
use tokio::sync::{mpsc, oneshot};
use zuse_protocol::{
    AgentEvent, DoneStatus, RunRequest, SandboxLevel, UserInputAnswer, UserInputQuestion,
};
use zuse_providers::{
    CancellationToken, CodexHarness, Harness, RunControls, SteerMessage, TurnControl,
};

const WAIT: Duration = Duration::from_secs(10);
/// Long enough for anything that should not happen to be seen.
const QUIET: Duration = Duration::from_millis(400);

type Card = (
    Vec<UserInputQuestion>,
    oneshot::Sender<Vec<UserInputAnswer>>,
);

struct Chat {
    events: mpsc::UnboundedReceiver<AgentEvent>,
    seen: Vec<AgentEvent>,
    cards: mpsc::UnboundedReceiver<Card>,
    steer: mpsc::Sender<SteerMessage>,
    turn: TurnControl,
    log: PathBuf,
    _dir: tempfile::TempDir,
}

fn request(prompt: String) -> RunRequest {
    RunRequest {
        plan: false,
        mcp: None,
        prompt,
        harness: None,
        model: None,
        reasoning: None,
        model_options: serde_json::Map::new(),
        cwd: String::new(),
        sandbox: SandboxLevel::WorkspaceWrite,
        auto_approve: true,
        attachments: Vec::new(),
        worktree: None,
        resume: None,
    }
}

impl Chat {
    async fn start(scenario: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("log");
        std::fs::write(&log, "").unwrap();
        let (asked, cards) = mpsc::unbounded_channel();
        let (steer, steering) = mpsc::channel(8);
        let turn = TurnControl::default();
        let controls = RunControls {
            realtime: None,
            execution_lease: None,
            request_input: Box::new(move |questions| {
                let (tx, rx) = oneshot::channel();
                let _ = asked.send((questions, tx));
                rx
            }),
            steering,
            interrupt: CancellationToken::new(),
            turn: turn.clone(),
        };
        let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/fake-codex-questions.sh");
        let prompt = format!("scenario:{scenario} log={}", log.display());
        let mut stream = CodexHarness::new()
            .with_executable(fixture)
            .run(request(prompt), controls)
            .await
            .expect("run starts");
        let (tx, events) = mpsc::unbounded_channel();
        tokio::spawn(async move {
            while let Some(event) = stream.next().await {
                let _ = tx.send(event.expect("stream event"));
            }
        });
        Self {
            events,
            seen: Vec::new(),
            cards,
            steer,
            turn,
            log,
            _dir: dir,
        }
    }

    async fn card(&mut self) -> Card {
        tokio::time::timeout(WAIT, self.cards.recv())
            .await
            .expect("the question is a card")
            .unwrap()
    }

    /// Everything until the turn's end.
    async fn end(&mut self) -> DoneStatus {
        loop {
            let event = tokio::time::timeout(WAIT, self.events.recv())
                .await
                .unwrap_or_else(|_| panic!("no end: {:?} {:?}", self.seen, self.sent()))
                .expect("the run lives on");
            self.seen.push(event);
            if let Some(AgentEvent::Done { status, .. }) = self.seen.last() {
                return *status;
            }
        }
    }

    async fn quiet(&mut self) {
        tokio::time::sleep(QUIET).await;
        while let Ok(event) = self.events.try_recv() {
            self.seen.push(event);
        }
        let done = |event: &AgentEvent| matches!(event, AgentEvent::Done { .. });
        assert!(!self.seen.iter().any(done), "still waits: {:?}", self.seen);
    }

    /// Codex's turn is being ended, and has not ended yet.
    async fn interrupted(&self) {
        let asked = async {
            while self.sent().is_empty() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        };
        tokio::time::timeout(WAIT, asked).await.unwrap();
    }

    async fn write(&self, prompt: &str, config: Option<RunRequest>) {
        let message = SteerMessage {
            prompt: prompt.into(),
            message_id: None,
            attachments: Vec::new(),
            config: config.map(Box::new),
        };
        self.steer.send(message).await.unwrap();
    }

    /// What Codex was sent after the first prompt: "interrupt", or the method
    /// and the text.
    fn sent(&self) -> Vec<String> {
        let log = std::fs::read_to_string(&self.log).unwrap();
        log.lines()
            .map(|line| {
                let Ok(line) = serde_json::from_str::<serde_json::Value>(line) else {
                    return line.to_owned();
                };
                let text = line.pointer("/params/input/0/text");
                match (line["method"].as_str(), text.and_then(|text| text.as_str())) {
                    (Some(method), Some(text)) => format!("{method}: {text}"),
                    _ => line["result"].to_string(),
                }
            })
            .collect()
    }

    fn text(&self) -> String {
        let text = |event: &AgentEvent| match event {
            AgentEvent::TextDelta { text } => Some(text.clone()),
            _ => None,
        };
        self.seen.iter().filter_map(text).collect()
    }

    fn steered(&self) -> usize {
        let steered = |event: &&AgentEvent| matches!(event, AgentEvent::Steered { .. });
        self.seen.iter().filter(steered).count()
    }
}

fn answers(card: &[UserInputQuestion], labels: &[&str]) -> Vec<UserInputAnswer> {
    card.iter()
        .zip(labels)
        .map(|(question, label)| UserInputAnswer {
            question_id: question.id.clone(),
            labels: vec![(*label).to_owned()],
            attachments: Vec::new(),
        })
        .collect()
}

const REPLY: &str = "> Which color?\n\nRed\n\n> Which name?\n\nAda";

/// The everyday case: Codex asks, says something more (or nothing) and ends
/// its turn. The run waits; a clicked and a typed answer start Codex's next
/// turn, in the same reply for the person.
#[tokio::test]
async fn a_question_is_a_card_also_after_codex_ended_its_turn() {
    for scenario in ["ends", "empty"] {
        let mut chat = Chat::start(scenario).await;
        let (card, reply) = chat.card().await;
        let shown: Vec<_> = card
            .iter()
            .map(|question| (question.question.as_str(), question.options.join("/")))
            .collect();
        assert_eq!(
            shown,
            [
                ("Which color?", "Red/Blue".into()),
                ("Which name?", "".into())
            ]
        );
        chat.quiet().await;
        assert_eq!(chat.sent(), Vec::<String>::new(), "{scenario}");

        reply.send(answers(&card, &["Red", "Ada"])).unwrap();
        assert_eq!(chat.end().await, DoneStatus::Completed);
        assert_eq!(chat.sent(), [format!("turn/start: {REPLY}")], "{scenario}");
        let text = chat.text();
        assert!(!text.contains("Which color?"), "stands on the card: {text}");
        assert!(text.contains("Hello.") && text.contains("Heard it."));
        assert_eq!(chat.steered(), 0, "the answer is no message of its own");
        assert!(chat.cards.try_recv().is_err(), "asked once");
    }
}

#[tokio::test]
async fn an_answer_joins_the_turn_codex_still_works_in() {
    let mut chat = Chat::start("works").await;
    let (card, reply) = chat.card().await;
    reply.send(answers(&card, &["Red", "Ada"])).unwrap();
    assert_eq!(chat.end().await, DoneStatus::Completed);
    assert_eq!(chat.sent(), [format!("turn/steer: {REPLY}")]);
    assert_eq!(chat.steered(), 0);
}

/// The answer arrives exactly as Codex's turn ends, and Codex refuses it.
#[tokio::test]
async fn an_answer_refused_at_the_turns_end_starts_the_next_one_once() {
    let mut chat = Chat::start("raced").await;
    let (card, reply) = chat.card().await;
    reply.send(answers(&card, &["Red", "Ada"])).unwrap();
    assert_eq!(chat.end().await, DoneStatus::Completed);
    assert_eq!(
        chat.sent(),
        [
            format!("turn/steer: {REPLY}"),
            format!("turn/start: {REPLY}")
        ]
    );
}

/// Every time a sleeping Codex wakes it costs a model request. While it only
/// waits for the answer its turn ends, and nothing is sent before the answer.
#[tokio::test]
async fn codex_does_not_sleep_through_an_open_question() {
    let mut chat = Chat::start("sleeps").await;
    let (card, reply) = chat.card().await;
    chat.quiet().await;
    assert_eq!(chat.sent(), ["interrupt"]);
    reply.send(answers(&card, &["Red", "Ada"])).unwrap();
    assert_eq!(chat.end().await, DoneStatus::Completed);
    assert_eq!(
        chat.sent(),
        ["interrupt".to_owned(), format!("turn/start: {REPLY}")]
    );
}

#[tokio::test]
async fn a_turn_with_other_work_is_not_ended_for_a_question() {
    for scenario in ["command", "tool", "agent"] {
        let mut chat = Chat::start(scenario).await;
        let (card, reply) = chat.card().await;
        chat.quiet().await;
        assert_eq!(chat.sent(), Vec::<String>::new(), "{scenario}");
        reply.send(answers(&card, &["Red", "Ada"])).unwrap();
        assert_eq!(chat.end().await, DoneStatus::Completed);
        assert_eq!(chat.sent(), [format!("turn/steer: {REPLY}")], "{scenario}");
    }
}

#[tokio::test]
async fn a_stop_closes_the_card_and_ends_the_turn_once() {
    for scenario in ["ends", "sleeps", "works"] {
        let mut chat = Chat::start(scenario).await;
        let (_, mut reply) = chat.card().await;
        chat.quiet().await;
        chat.turn.stop_turn();
        assert_eq!(chat.end().await, DoneStatus::Interrupted, "{scenario}");
        chat.turn.settle_stop();
        tokio::time::timeout(WAIT, reply.closed()).await.unwrap();
        tokio::time::sleep(QUIET).await;
        assert!(chat.events.try_recv().is_err(), "{scenario}: one end");
        assert!(!chat.sent().iter().any(|sent| sent.starts_with("turn/")));
    }
}

/// Closed without an answer: no model request for that alone, which could ask
/// the same again. Codex hears of it with the next message.
#[tokio::test]
async fn a_dismissed_question_ends_the_turn_and_the_next_message_says_so() {
    for (scenario, codex) in [
        ("ends", "its turn is over"),
        ("ends", "a message closed it"),
        ("twice", "its turn is over"),
        ("sleeps", "its turn was ended"),
        ("sleeps", "its turn is being ended"),
        ("lingers", "works on and ends its turn later"),
    ] {
        let mut chat = Chat::start(scenario).await;
        let (questions, reply) = chat.card().await;
        match codex {
            "its turn is being ended" => chat.interrupted().await,
            "works on and ends its turn later" => {}
            _ => chat.quiet().await,
        }
        let before = chat.sent();
        let closed = match codex {
            "a message closed it" => UserInputAnswer::unanswered(&questions),
            _ => Vec::new(),
        };
        reply.send(closed).unwrap();
        assert_eq!(chat.end().await, DoneStatus::Completed, "{codex}");
        tokio::time::sleep(QUIET).await;
        assert_eq!(chat.sent(), before, "{codex}");
        assert!(chat.cards.try_recv().is_err(), "the one behind it too");

        chat.write("Something else", None).await;
        assert_eq!(chat.end().await, DoneStatus::Completed);
        let sent = chat.sent().split_off(before.len());
        let [next] = &sent[..] else {
            panic!("{sent:?}")
        };
        let note = "turn/start: > Which color?\n\nNobody has answered";
        assert!(next.starts_with(note), "{codex}: {next}");
        assert!(next.ends_with("\n\nSomething else"), "{next}");
    }
}

/// A person writes instead of answering: the card closes and the message goes
/// on at once, also when it changes the model.
#[tokio::test]
async fn a_message_closes_the_card_and_goes_on_at_once() {
    for scenario in ["ends", "empty", "sleeps", "works", "twice"] {
        let mut chat = Chat::start(scenario).await;
        let (_, mut reply) = chat.card().await;
        if scenario == "sleeps" {
            chat.interrupted().await;
        } else {
            chat.quiet().await;
        }
        let model = (scenario == "empty").then(|| request("Something else".into()));
        chat.write("Something else", model).await;
        tokio::time::timeout(WAIT, reply.closed()).await.unwrap();
        while !chat.text().contains("Heard it.") {
            chat.end().await;
        }
        let sent = chat.sent();
        let method = if scenario == "works" {
            "steer"
        } else {
            "start"
        };
        assert_eq!(
            sent.last().unwrap(),
            &format!("turn/{method}: Something else"),
            "{scenario}: {sent:?}"
        );
        let inputs = sent.iter().filter(|sent| *sent != "interrupt").count();
        assert_eq!((inputs, chat.steered()), (1, 1), "{scenario}: {sent:?}");
        assert!(chat.cards.try_recv().is_err(), "{scenario}");
    }
}

#[tokio::test]
async fn a_second_question_comes_after_the_first_and_both_answers_go_together() {
    let mut chat = Chat::start("twice").await;
    let (first, reply) = chat.card().await;
    chat.quiet().await;
    assert!(chat.cards.try_recv().is_err(), "one at a time");
    reply.send(answers(&first, &["Red", "Ada"])).unwrap();
    let (second, reply) = chat.card().await;
    chat.quiet().await;
    assert_eq!(chat.sent(), Vec::<String>::new());
    reply.send(answers(&second, &["Grace"])).unwrap();
    assert_eq!(chat.end().await, DoneStatus::Completed);
    assert_eq!(
        chat.sent(),
        [format!("turn/start: {REPLY}\n\n> Which name?\n\nGrace")]
    );
}

/// The tool of 0.166.0, which waits, is answered as before.
#[tokio::test]
async fn a_question_codex_waits_for_is_answered_in_place() {
    let mut chat = Chat::start("plain").await;
    let (card, reply) = chat.card().await;
    chat.quiet().await;
    reply.send(answers(&card, &["Red"])).unwrap();
    assert_eq!(chat.end().await, DoneStatus::Completed);
    assert_eq!(
        chat.sent(),
        [r#"{"answers":{"color":{"answers":["Red"]}}}"#]
    );
    assert_eq!(chat.steered(), 0);
}

/// Codex reads an answer as text in both ways it asks: by a request it waits
/// on, and by its own question tool.
#[tokio::test]
async fn files_reach_codex_with_the_answer() {
    for scenario in ["plain", "ends"] {
        let mut chat = Chat::start(scenario).await;
        let (card, reply) = chat.card().await;
        assert!(card.iter().all(|question| question.takes_files));
        let labels = ["Red", "Ada"];
        let mut given = answers(&card, &labels[..card.len()]);
        given[0].attachments = vec!["/up/sketch.png".into()];
        reply
            .send(zuse_protocol::answer_files::for_agent(&card, &given))
            .unwrap();
        assert_eq!(chat.end().await, DoneStatus::Completed);
        let sent = chat.sent().join("\n");
        assert!(
            sent.contains("Red") && sent.contains("- /up/sketch.png"),
            "{sent}"
        );
    }
}
