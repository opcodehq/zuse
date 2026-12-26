//! SILENT-15: a turn whose model finishes without a word ends normally when
//! work was done or nobody waits for an answer, and fails when someone does.
use async_trait::async_trait;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, VecDeque},
    sync::{Arc, Mutex, MutexGuard},
};
use tokio::sync::Notify;
use zuse_harness::*;

fn lock<T>(value: &Mutex<T>) -> MutexGuard<'_, T> {
    value.lock().unwrap()
}
type Reply = Result<ModelOutput, Error>;
fn reply(text: &str, calls: Vec<Call>) -> Reply {
    let mut content = vec![];
    if !text.is_empty() {
        content.push(json!({"type":"text","text":text}));
    }
    content.extend(
        calls.iter().map(
            |c| json!({"type":"tool-call","toolCallId":c.id,"toolName":c.name,"input":c.input}),
        ),
    );
    let message = Message {
        role: Role::Assistant,
        content: Value::Array(content).into(),
        metadata: Default::default(),
    };
    Ok(ModelOutput {
        messages: if text.is_empty() && calls.is_empty() {
            vec![]
        } else {
            vec![message]
        },
        calls,
        text: text.into(),
        usage: Usage {
            input_tokens: 20,
            ..Default::default()
        },
    })
}
fn silent() -> Reply {
    reply("", vec![])
}
fn says(text: &str) -> Reply {
    reply(text, vec![])
}
fn works(id: &str) -> Reply {
    reply("", vec![call(id, "work", json!({}))])
}
fn call(id: &str, name: &str, input: Value) -> Call {
    Call {
        id: id.into(),
        name: name.into(),
        input,
    }
}
#[derive(Default)]
struct Scripted {
    store: Mutex<Option<Checkpoint>>,
    root: Mutex<VecDeque<Reply>>,
    child: Mutex<VecDeque<Reply>>,
    events: Mutex<Vec<Event>>,
    requests: Mutex<Vec<(String, Messages)>>,
    /// Joins the root's turn right after its first response.
    joins: Mutex<Option<Mail>>,
    /// The root's request with this number waits here.
    hold: Mutex<Option<usize>>,
    held: Notify,
}
#[async_trait]
impl Host for Scripted {
    fn tools(&self) -> Tools {
        BTreeMap::from([(
            "work".into(),
            ToolDefinition {
                description: "Work".into(),
                parameters: json!({"type":"object"}),
                category: ToolCategory::Edit,
            },
        )])
    }
    fn awaits_answer(&self, message: &str) -> bool {
        !message.starts_with("Report:")
    }
    fn notifications(&self, agent: &str) -> Vec<Mail> {
        if agent != "root" || lock(&self.requests).is_empty() {
            return vec![];
        }
        lock(&self.joins).take().into_iter().collect()
    }
    async fn load(&self) -> Result<Option<Checkpoint>, Error> {
        Ok(lock(&self.store).clone())
    }
    async fn save(&self, state: &Checkpoint) -> Result<(), Error> {
        state.validate()?;
        *lock(&self.store) = Some(state.clone());
        Ok(())
    }
    async fn instructions(&self) -> Result<String, Error> {
        Ok(String::new())
    }
    async fn model(&self, input: ModelInput) -> Result<ModelOutput, Error> {
        let number = {
            let mut requests = lock(&self.requests);
            requests.push((input.agent_id.clone(), input.messages.to_vec()));
            requests.len()
        };
        if *lock(&self.hold) == Some(number) {
            self.held.notify_one();
            std::future::pending::<()>().await;
        }
        let script = if input.agent_id == "root" {
            &self.root
        } else {
            &self.child
        };
        lock(script).pop_front().expect("one request too many")
    }
    async fn execute(&self, _: &str, _: Value, _: ToolContext) -> Result<ToolOutput, Error> {
        Ok("done".to_owned().into())
    }
    fn notify(&self, event: Event) {
        lock(&self.events).push(event);
    }
}
impl Scripted {
    fn new(root: Vec<Reply>) -> Arc<Self> {
        Arc::new(Self {
            root: Mutex::new(root.into()),
            ..Default::default()
        })
    }
    async fn open(self: &Arc<Self>) -> Engine {
        Engine::open("root", Options::new("model"), self.clone())
            .await
            .unwrap()
    }
    /// The turn's end as the host hears it: its result, or why it failed.
    async fn turn(&self, engine: &Engine, message: &str) -> Result<String, String> {
        engine.send(message.into(), vec![]).await.unwrap();
        self.ended()
    }
    fn ended(&self) -> Result<String, String> {
        let events = lock(&self.events);
        events
            .iter()
            .rev()
            .find_map(|event| match event {
                Event::Completed { agent_id, summary } if agent_id == "root" => {
                    Some(Ok(summary.clone()))
                }
                Event::Paused { agent_id, reason } if agent_id == "root" => {
                    Some(Err(reason.clone()))
                }
                _ => None,
            })
            .expect("the turn ended")
    }
    /// What the root's requests end with: the last message's role and text.
    fn last_words(&self) -> Vec<(Role, String)> {
        let requests = lock(&self.requests);
        requests
            .iter()
            .filter(|(agent, _)| agent == "root")
            .map(|(_, messages)| messages.last().unwrap())
            .map(|message| (message.role, message.plain()))
            .collect()
    }
    fn questions(&self) -> usize {
        let asked = |(role, text): &(Role, String)| *role == Role::User && is_question(text);
        self.last_words().iter().filter(|last| asked(last)).count()
    }
    fn asked(&self) -> usize {
        lock(&self.requests).len()
    }
    fn counted(&self) -> usize {
        let events = lock(&self.events);
        events
            .iter()
            .filter(|event| matches!(event, Event::Usage { usage, .. } if usage.input_tokens == 20))
            .count()
    }
    /// Nothing saved, and nothing but the very request that asks, has the
    /// question; no saved answer is without content.
    fn leaves_no_trace(&self) {
        let saved = lock(&self.store);
        for message in saved
            .iter()
            .flat_map(|s| &s.agents)
            .flat_map(|a| &a.history)
        {
            assert!(!is_question(&message.plain()), "{message:?}");
            assert!(
                message.role != Role::Assistant
                    || message.has_tool_calls()
                    || !message.plain().trim().is_empty(),
                "{message:?}"
            );
        }
        for (_, messages) in lock(&self.requests).iter() {
            let (_, before) = messages.split_last().unwrap();
            assert!(!before.iter().any(|m| is_question(&m.plain())));
        }
    }
}
fn is_question(text: &str) -> bool {
    text.starts_with("Your last response was empty.")
}
const EMPTY: &str = "Model request failed (empty_model_response).";

/// The real case: threads are started, two reports come in, and only the
/// second one is worth a word.
#[tokio::test]
async fn finished_work_and_reports_need_no_words() {
    let start = vec![call("a", "work", json!({})), call("b", "work", json!({}))];
    let f = Scripted::new(vec![
        reply("", start),
        silent(),
        silent(),
        silent(),
        silent(),
        says("Both are done."),
    ]);
    let e = f.open().await;
    let person = "Start two threads. Tell me only when both are done.";
    assert_eq!(f.turn(&e, person).await, Ok(String::new()));
    assert_eq!(f.turn(&e, "Report: ALPHA").await, Ok(String::new()));
    let last = f.turn(&e, "Report: BETA").await;
    assert_eq!(last.as_deref(), Ok("Both are done."));
    assert_eq!((f.asked(), f.questions(), f.counted()), (6, 2, 6));
    f.leaves_no_trace();
}

#[tokio::test]
async fn a_message_without_any_answer_fails_and_the_next_one_goes_on() {
    let f = Scripted::new(vec![silent(), silent(), silent(), says("Here.")]);
    let e = f.open().await;
    assert_eq!(f.turn(&e, "What is it?").await, Err(EMPTY.into()));
    assert_eq!(f.questions(), 1);
    // Work before the message is no answer to it, and neither is a report.
    assert_eq!(f.turn(&e, "Well?").await.as_deref(), Ok("Here."));
    f.leaves_no_trace();
    let f = Scripted::new(vec![works("a"), says("Done."), silent(), silent()]);
    let e = f.open().await;
    f.turn(&e, "Do it").await.unwrap();
    assert_eq!(f.turn(&e, "What did you do?").await, Err(EMPTY.into()));
    let f = Scripted::new(vec![silent(), silent()]);
    let e = f.open().await;
    let report = "Report: ALPHA".to_owned();
    e.enqueue("report".into(), "root", report, vec![], false)
        .await
        .unwrap();
    assert_eq!(f.turn(&e, "What is it?").await, Err(EMPTY.into()));
}

/// The second response may go on. The turn is asked again at its next empty
/// end, three times at most.
#[tokio::test]
async fn a_model_that_goes_on_is_asked_again_but_never_forever() {
    let mut script = vec![];
    for id in ["a", "b", "c", "d"] {
        script.extend([works(id), silent()]);
    }
    let f = Scripted::new(script);
    let e = f.open().await;
    assert_eq!(f.turn(&e, "Work").await, Ok(String::new()));
    assert_eq!((f.asked(), f.questions(), f.counted()), (8, 3, 8));
    f.leaves_no_trace();
    let f = Scripted::new(vec![silent(), says("Here.")]);
    let e = f.open().await;
    assert_eq!(f.turn(&e, "What?").await.as_deref(), Ok("Here."));
}

/// Words that came along with the last call are the turn's result.
#[tokio::test]
async fn words_written_on_the_way_are_the_result() {
    let answer = reply("Ready", vec![call("ack", "work", json!({}))]);
    let f = Scripted::new(vec![
        says("Old"),
        answer,
        silent(),
        silent(),
        silent(),
        silent(),
    ]);
    let e = f.open().await;
    f.turn(&e, "Hello").await.unwrap();
    assert_eq!(f.turn(&e, "Ready?").await.as_deref(), Ok("Ready"));
    // They are never the result of the turn after it.
    assert_eq!(f.turn(&e, "Report: ALPHA").await, Ok(String::new()));
}

#[tokio::test]
async fn the_second_request_fails_with_its_own_reason() {
    for (code, status) in [
        ("stream_incomplete", None),
        ("inference_credits_exhausted", Some(402)),
        ("invalid_api_key", Some(401)),
    ] {
        let failed = Err(Error::Model {
            code: code.into(),
            status,
        });
        let f = Scripted::new(vec![works("a"), silent(), failed]);
        let e = f.open().await;
        let reason = format!("Model request failed ({code}).");
        assert_eq!(f.turn(&e, "Work").await, Err(reason));
        f.leaves_no_trace();
    }
}

#[tokio::test]
async fn a_stop_while_it_is_asked_again_ends_the_turn_as_stopped() {
    let f = Scripted::new(vec![works("a"), silent()]);
    *lock(&f.hold) = Some(3);
    let e = f.open().await;
    let turn = {
        let e = e.clone();
        tokio::spawn(async move { e.send("Work".into(), vec![]).await })
    };
    f.held.notified().await;
    e.stop_turn().await.unwrap();
    turn.await.unwrap().unwrap();
    assert_eq!(f.ended(), Err("Interrupted".into()));
    let status = e.snapshot().await.agent("root").unwrap().status;
    assert_eq!(status, Status::Interrupted);
    f.leaves_no_trace();
}

/// A message that arrives between the two requests is read in place of the
/// question, and is a message of its own.
#[tokio::test]
async fn a_message_that_joins_in_between_is_heard() {
    for answered in [true, false] {
        let end = if answered { says("Blue.") } else { silent() };
        let f = Scripted::new(vec![silent(), end, silent()]);
        *lock(&f.joins) = Some(Mail {
            id: "joins".into(),
            text: "Make it blue".into(),
            images: vec![],
        });
        let e = f.open().await;
        let turn = f.turn(&e, "Report: ALPHA").await;
        assert_eq!(f.last_words()[1].1, "Make it blue");
        if answered {
            assert_eq!(turn.as_deref(), Ok("Blue."));
            assert_eq!(f.questions(), 0);
        } else {
            assert_eq!(turn, Err(EMPTY.into()));
            assert_eq!(f.questions(), 1);
        }
        f.leaves_no_trace();
    }
}

/// What a child did without a word reaches its parent in words, and one that
/// did nothing is a failure its parent reads.
#[tokio::test]
async fn a_silent_child_tells_its_parent_what_happened() {
    for (child, told) in [
        (vec![works("a"), silent(), silent()], "wrote no result"),
        (vec![silent(), silent()], EMPTY),
    ] {
        let spawn = call("spawn", "spawn_agent", json!({"message":"Change the file"}));
        // Silent at once, while the child works, and after its result.
        let f = Scripted::new(vec![reply("", vec![spawn]), silent(), silent(), silent()]);
        *lock(&f.child) = child.into();
        let e = f.open().await;
        assert_eq!(f.turn(&e, "Go").await, Ok(String::new()));
        let words = f.last_words();
        let (_, result) = words
            .iter()
            .find(|(role, text)| *role == Role::User && text.starts_with("Child "))
            .unwrap_or_else(|| panic!("the parent never hears of it: {words:?}"));
        assert!(result.contains(told), "{result}");
        f.leaves_no_trace();
    }
}

#[tokio::test]
async fn a_background_event_needs_no_answer() {
    let f = Scripted::new(vec![works("a"), says("Started."), silent(), silent()]);
    let e = f.open().await;
    f.turn(&e, "Start it").await.unwrap();
    e.notify_process("event".into(), "root", "exited 0".into())
        .await
        .unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        while f.asked() < 4 || e.background_count() > 0 {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(f.ended(), Ok(String::new()));
}

/// What a Stop called off waits for no answer any more; a new message does.
#[tokio::test]
async fn a_stopped_message_is_not_missing_its_answer() {
    let host = Scripted::new(vec![
        silent(),
        silent(),
        says("The thread found it."),
        silent(),
        silent(),
    ]);
    *lock(&host.hold) = Some(1);
    let engine = host.open().await;
    let turn = {
        let engine = engine.clone();
        tokio::spawn(async move { engine.send("count".into(), vec![]).await })
    };
    host.held.notified().await;
    engine.interrupt(None).await.unwrap();
    engine.call_off().await.unwrap();
    turn.await.unwrap().unwrap();
    let report = host.turn(&engine, "Report: a thread is done");
    assert_eq!(report.await, Ok(String::new()));
    // A thread that was already running reports later, and is heard.
    let report = host.turn(&engine, "Report: found it");
    assert_eq!(report.await, Ok("The thread found it.".into()));
    {
        let requests = lock(&host.requests);
        let (_, heard) = requests.last().unwrap();
        let [.., note, first, second] = &heard[..] else {
            panic!("{heard:?}");
        };
        assert!(note.is_called_off());
        assert!(first.plain().starts_with("Report:"));
        assert_eq!(second.plain(), "Report: found it");
    }
    let question = host.turn(&engine, "And the capital?");
    assert_eq!(question.await, Err(EMPTY.into()));
}

/// INVARIANT ZAP-87: what a person sends while the agent works comes with a
/// note that says so, right in front of it. A report has none, and neither has
/// a message that finds no work under way. That models then answer is measured
/// with a real one.
#[tokio::test]
async fn a_message_sent_during_the_work_says_so() {
    const NOTE: &str = "sent while you were working";
    for (first, text, noted) in [
        (works("a"), "And blue?", true),
        (works("a"), "Report: ALPHA", false),
        (silent(), "And blue?", false),
    ] {
        let f = Scripted::new(vec![first, says("Blue, and done.")]);
        *lock(&f.joins) = Some(Mail {
            id: "joins".into(),
            text: text.into(),
            images: vec![],
        });
        let e = f.open().await;
        f.turn(&e, "Work").await.unwrap();
        let requests = lock(&f.requests);
        let (_, messages) = requests.last().unwrap();
        let said = messages.iter().map(Message::plain).collect::<Vec<_>>();
        let at = said.iter().position(|said| said == text).unwrap();
        assert_eq!(said[at - 1].contains(NOTE), noted, "{said:?}");
        let notes = said.iter().filter(|said| said.contains(NOTE)).count();
        assert_eq!(notes, usize::from(noted), "{said:?}");
        assert!(!format!("{:?}", lock(&f.events)).contains(NOTE));
    }
}
