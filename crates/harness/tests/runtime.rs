use async_trait::async_trait;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, VecDeque},
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};
use tokio::sync::{Barrier, Notify};
use zuse_harness::*;

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap()
}
fn output(text: &str, calls: Vec<Call>) -> ModelOutput {
    let mut content = vec![json!({"type":"text","text":text})];
    content.extend(
        calls.iter().map(
            |c| json!({"type":"tool-call","toolCallId":c.id,"toolName":c.name,"input":c.input}),
        ),
    );
    ModelOutput {
        messages: vec![Message {
            role: Role::Assistant,
            content: Value::Array(content).into(),
            metadata: BTreeMap::new().into(),
        }],
        calls,
        text: text.into(),
        usage: Usage::default(),
    }
}
fn call(id: &str, name: &str, input: Value) -> Call {
    Call {
        id: id.into(),
        name: name.into(),
        input,
    }
}
struct Fixture {
    store: Mutex<Option<Checkpoint>>,
    responses: Mutex<VecDeque<ModelOutput>>,
    events: Mutex<Vec<Event>>,
    models: Mutex<Vec<(String, Option<String>)>>,
    /// What each request was for, and how many tools it had.
    purposes: Mutex<Vec<(RequestPurpose, usize)>>,
    requests: Mutex<Vec<(String, Messages)>>,
    executions: AtomicUsize,
    mode: AtomicUsize,
    barrier: Barrier,
    blocked: Notify,
    release: Notify,
}
impl Fixture {
    fn new(responses: Vec<ModelOutput>) -> Arc<Self> {
        Arc::new(Self {
            store: Mutex::new(None),
            responses: Mutex::new(responses.into()),
            events: Mutex::new(vec![]),
            models: Mutex::new(vec![]),
            purposes: Mutex::new(vec![]),
            requests: Mutex::new(vec![]),
            executions: AtomicUsize::new(0),
            mode: AtomicUsize::new(0),
            barrier: Barrier::new(2),
            blocked: Notify::new(),
            release: Notify::new(),
        })
    }
}
#[async_trait]
impl Host for Fixture {
    fn replay_safe(&self, name: &str) -> bool {
        name == "acknowledge"
    }
    fn tools(&self) -> Tools {
        BTreeMap::from([
            (
                "acknowledge".into(),
                ToolDefinition {
                    description: "Mark an event handled".into(),
                    parameters: json!({"type":"object"}),
                    category: ToolCategory::Delegate,
                },
            ),
            (
                "edit".into(),
                ToolDefinition {
                    description: "Edit fixture".into(),
                    parameters: json!({"type":"object"}),
                    category: ToolCategory::Edit,
                },
            ),
        ])
    }
    async fn load(&self) -> Result<Option<Checkpoint>, Error> {
        Ok(lock(&self.store).clone())
    }
    async fn save(&self, state: &Checkpoint) -> Result<(), Error> {
        if self.mode.load(Ordering::Relaxed) == 9 && !state.consumed_notifications.is_empty()
            || self.mode.load(Ordering::Relaxed) == 10 && state.model == "unsaved-model"
            || self.mode.load(Ordering::Relaxed) == 12 && state.notifications.contains("first")
            || self.mode.load(Ordering::Relaxed) == 13
        {
            return Err(Error::Storage);
        }
        state.validate()?;
        *lock(&self.store) = Some(state.clone());
        Ok(())
    }
    fn coordinator(&self) -> bool {
        self.mode.load(Ordering::Relaxed) == 15
    }
    async fn instructions(&self) -> Result<String, Error> {
        Ok("Preserve user requirements.".into())
    }
    async fn model(&self, input: ModelInput) -> Result<ModelOutput, Error> {
        lock(&self.models).push((input.model.clone(), input.reasoning.clone()));
        lock(&self.purposes).push((input.purpose, input.tools.len()));
        lock(&self.requests).push((input.agent_id.clone(), input.messages.to_vec()));
        if self.mode.load(Ordering::Relaxed) == 14 {
            (input.thinking)("Visible reasoning".into());
            (input.text)("Answer".into());
        }
        if self.mode.load(Ordering::Relaxed) == 4 && input.purpose == RequestPurpose::Summary {
            return Ok(output(
                "Preserve the original request and unfinished work.",
                vec![],
            ));
        }
        if self.mode.load(Ordering::Relaxed) == 2 && input.agent_id != "root" {
            self.barrier.wait().await;
            return Ok(output(&format!("{} finished", input.agent_id), vec![]));
        }
        if self.mode.load(Ordering::Relaxed) == 8 && input.agent_id != "root" {
            self.blocked.notify_one();
            self.release.notified().await;
            return Ok(output("child survived", vec![]));
        }
        if [3, 16].contains(&self.mode.load(Ordering::Relaxed)) {
            if self.mode.load(Ordering::Relaxed) == 16 {
                (input.text)("One, two, thr".into());
            }
            self.blocked.notify_one();
            self.release.notified().await;
        }
        Ok(lock(&self.responses)
            .pop_front()
            .expect("unexpected physical request"))
    }
    async fn execute(&self, _: &str, _: Value, _: ToolContext) -> Result<ToolOutput, Error> {
        self.executions.fetch_add(1, Ordering::Relaxed);
        if self.mode.load(Ordering::Relaxed) == 1 {
            self.blocked.notify_one();
            self.release.notified().await;
        }
        Ok("edited".to_owned().into())
    }
    fn notify(&self, event: Event) {
        lock(&self.events).push(event);
    }
}
async fn engine(f: Arc<Fixture>) -> Engine {
    Engine::open("root", Options::new("model"), f)
        .await
        .unwrap()
}

/// What the model is told about each call, in history order: the call, then
/// its result's text.
fn results(messages: &[Message]) -> Vec<(String, String)> {
    messages
        .iter()
        .filter(|message| message.role == Role::Tool)
        .flat_map(|message| message.content.as_array().unwrap().clone())
        .map(|part| {
            (
                part["toolCallId"].as_str().unwrap().to_owned(),
                part["output"]["value"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}
fn is_cut_off(result: &str) -> bool {
    result.contains("was cut off")
        && result.contains("may or may not have taken effect")
        && result.contains("Check before you repeat it")
}
fn started(call: &Call) -> Receipt {
    use sha2::{Digest, Sha256};
    let signed = serde_json::to_vec(&json!([call.name, call.input])).unwrap();
    Receipt {
        status: ReceiptStatus::Started,
        output: None,
        signature: Some(format!("{:x}", Sha256::digest(signed))),
    }
}
/// The state of a conversation whose last answer asked for `calls`.
async fn asked_for(calls: Vec<Call>) -> Checkpoint {
    let mut state = engine(Fixture::new(vec![])).await.snapshot().await;
    let root = state.agent_mut("root").unwrap();
    root.history.push(Message::text(Role::User, "work"));
    root.history.extend(output("on it", calls.clone()).messages);
    root.pending_calls = calls;
    root.status = Status::Interrupted;
    state
}

#[tokio::test]
async fn a_message_after_a_stop_runs_and_the_cut_off_call_never_does_again() {
    let f = Fixture::new(vec![output(
        "editing",
        vec![call("edit-1", "edit", json!({"path":"file"}))],
    )]);
    f.mode.store(1, Ordering::Relaxed);
    let stopped = engine(f.clone()).await;
    let running = {
        let e = stopped.clone();
        tokio::spawn(async move { e.send("work".into(), vec![]).await })
    };
    f.blocked.notified().await;
    stopped.interrupt(None).await.unwrap();
    running.await.unwrap().unwrap();
    f.mode.store(0, Ordering::Relaxed);
    let stuck = lock(&f.store).clone();
    for reopened in [false, true] {
        let e = if reopened {
            lock(&f.store).clone_from(&stuck);
            engine(f.clone()).await
        } else {
            stopped.clone()
        };
        for text in ["what happened?", "and now?"] {
            lock(&f.responses).push_back(output("answered", vec![]));
            e.send(text.into(), vec![]).await.unwrap();
            let state = e.snapshot().await;
            assert_eq!(state.agent("root").unwrap().status, Status::Completed);
            let (_, messages) = lock(&f.requests).last().unwrap().clone();
            let told = results(&messages);
            assert_eq!(told.len(), 1, "{told:?}");
            assert_eq!(told[0].0, "edit-1");
            assert!(is_cut_off(&told[0].1), "{told:?}");
            assert_eq!(messages.last().unwrap().content, text);
            let call = messages.iter().position(Message::has_tool_calls).unwrap();
            assert_eq!(messages[call + 1].role, Role::Tool);
        }
    }
    assert_eq!(f.executions.load(Ordering::Relaxed), 1);
}

#[tokio::test]
async fn every_call_behind_a_cut_off_one_is_answered_in_order_and_none_runs() {
    let calls = ["done", "cut", "waiting", "last"]
        .map(|id| call(id, "edit", json!({"path":id})))
        .to_vec();
    let mut state = asked_for(calls.clone()).await;
    let mut done = started(&calls[0]);
    done.status = ReceiptStatus::Completed;
    done.output = Some("already edited".to_owned().into());
    state.tools.insert("root:done".into(), done);
    state.tools.insert("root:cut".into(), started(&calls[1]));
    let f = Fixture::new(vec![output("answered", vec![])]);
    *lock(&f.store) = Some(state);
    engine(f.clone())
        .await
        .send("do something else".into(), vec![])
        .await
        .unwrap();
    let requests = lock(&f.requests);
    assert_eq!(requests.len(), 1);
    let told = results(&requests[0].1);
    assert_eq!(
        told.iter().map(|(id, _)| id.as_str()).collect::<Vec<_>>(),
        ["done", "cut", "waiting", "last"]
    );
    assert_eq!(told[0].1, "already edited");
    assert!(is_cut_off(&told[1].1), "{told:?}");
    for (_, result) in &told[2..] {
        assert!(result.contains("did not run"), "{told:?}");
    }
    assert_eq!(f.executions.load(Ordering::Relaxed), 0);
}

#[tokio::test]
async fn a_call_that_never_started_runs_when_nothing_before_it_was_cut_off() {
    let state = asked_for(vec![call("fresh", "edit", json!({"path":"file"}))]).await;
    let f = Fixture::new(vec![output("done", vec![])]);
    *lock(&f.store) = Some(state);
    engine(f.clone())
        .await
        .send("continue".into(), vec![])
        .await
        .unwrap();
    assert_eq!(f.executions.load(Ordering::Relaxed), 1);
    assert_eq!(
        results(&lock(&f.requests)[0].1),
        [("fresh".to_owned(), "edited".to_owned())]
    );
}

#[tokio::test]
async fn a_child_with_a_cut_off_call_goes_on_and_its_parent_answers() {
    let spawn = call("spawn", "spawn_agent", json!({"message":"edit the file"}));
    let mut state = asked_for(vec![spawn.clone()]).await;
    let root = state.agent_mut("root").unwrap();
    root.history.push(Message::tool(
        &spawn,
        &"{\"id\":\"child\"}".to_owned().into(),
    ));
    root.pending_calls.clear();
    let edit = call("child-edit", "edit", json!({"path":"file"}));
    let mut child = root.clone();
    child.id = "child".into();
    child.name = "child".into();
    child.parent_id = Some("root".into());
    child.parent_item_id = Some("spawn".into());
    child.depth = 1;
    child.history = vec![Message::text(Role::User, "edit the file")];
    child
        .history
        .extend(output("editing", vec![edit.clone()]).messages);
    child.pending_calls = vec![edit.clone()];
    state.agents.push(child);
    state
        .tools
        .insert("child:child-edit".into(), started(&edit));
    // The child's answer, the root's, and the root's with the child's result.
    let f = Fixture::new(vec![output("answered", vec![]); 3]);
    *lock(&f.store) = Some(state);
    let e = engine(f.clone()).await;
    e.send("go on".into(), vec![]).await.unwrap();
    let state = e.snapshot().await;
    for agent in ["child", "root"] {
        assert_eq!(state.agent(agent).unwrap().status, Status::Completed);
    }
    let requests = lock(&f.requests);
    let (_, messages) = requests.iter().find(|(agent, _)| agent == "child").unwrap();
    let told = results(messages);
    assert_eq!(told.len(), 1, "{told:?}");
    assert!(is_cut_off(&told[0].1), "{told:?}");
    assert_eq!(f.executions.load(Ordering::Relaxed), 0);
}

/// The answer after `wait_agent` is the last one: no message brings the same
/// report again, and no later list repeats it.
#[tokio::test]
async fn a_child_that_was_waited_for_reports_once() {
    let spawn = call("spawn", "spawn_agent", json!({"message":"look"}));
    let mut state = asked_for(vec![spawn.clone()]).await;
    let root = state.agent_mut("root").unwrap();
    root.history.push(Message::tool(
        &spawn,
        &"{\"id\":\"child\"}".to_owned().into(),
    ));
    root.pending_calls.clear();
    let mut child = root.clone();
    child.id = "child".into();
    child.name = "child".into();
    child.parent_id = Some("root".into());
    child.parent_item_id = Some("spawn".into());
    child.depth = 1;
    child.status = Status::Completed;
    child.summary = "Found it in main.rs".into();
    child.history = vec![Message::text(Role::User, "look")];
    state.agents.push(child);
    let f = Fixture::new(vec![
        output("", vec![call("wait", "wait_agent", json!({}))]),
        output("", vec![call("list", "list_agents", json!({}))]),
        output("It is in main.rs", vec![]),
        output("Nothing new", vec![]),
    ]);
    *lock(&f.store) = Some(state);
    let e = engine(f.clone()).await;
    e.send("go on".into(), vec![]).await.unwrap();
    assert_eq!(
        e.snapshot().await.agent("root").unwrap().summary,
        "It is in main.rs"
    );
    let requests = lock(&f.requests);
    assert_eq!(requests.len(), 3);
    let last = serde_json::to_string(&requests[2].1).unwrap();
    assert_eq!(last.matches("Found it in main.rs").count(), 1, "{last}");
}

#[tokio::test]
async fn interrupted_acknowledgement_repeats_only_with_the_same_signed_input() {
    let f = Fixture::new(vec![output(
        "handling",
        vec![call("ack", "acknowledge", json!({"id":"one"}))],
    )]);
    f.mode.store(1, Ordering::Relaxed);
    let e = engine(f.clone()).await;
    let running = {
        let e = e.clone();
        tokio::spawn(async move { e.send("work".into(), vec![]).await })
    };
    f.blocked.notified().await;
    e.interrupt(None).await.unwrap();
    running.await.unwrap().unwrap();
    let original = e.snapshot().await;
    f.mode.store(0, Ordering::Relaxed);
    for unsigned in [true, false] {
        let mut state = original.clone();
        if unsigned {
            state.tools.get_mut("root:ack").unwrap().signature = None;
        } else {
            state.agent_mut("root").unwrap().pending_calls[0].input = json!({"id":"two"});
        }
        *lock(&f.store) = Some(state);
        lock(&f.responses).push_back(output("answered", vec![]));
        let resumed = engine(f.clone()).await;
        resumed.send("continue".into(), vec![]).await.unwrap();
        assert_eq!(f.executions.load(Ordering::Relaxed), 1);
        assert_eq!(
            resumed.snapshot().await.agent("root").unwrap().status,
            Status::Completed
        );
        let told = results(&lock(&f.requests).last().unwrap().1);
        assert_eq!(told.len(), 1, "{told:?}");
        assert!(is_cut_off(&told[0].1), "{told:?}");
    }
    *lock(&f.store) = Some(original);
    lock(&f.responses).push_back(output("done", vec![]));
    let resumed = engine(f.clone()).await;
    resumed.send("continue".into(), vec![]).await.unwrap();
    assert_eq!(f.executions.load(Ordering::Relaxed), 2);
    let state = resumed.snapshot().await;
    assert!(state.agent("root").unwrap().pending_calls.is_empty());
    assert_eq!(state.agent("root").unwrap().status, Status::Completed);
}

#[tokio::test]
async fn committed_tool_receipt_recovers_without_a_second_side_effect() {
    let f = Fixture::new(vec![output("done", vec![])]);
    let e = engine(f.clone()).await;
    let mut checkpoint = e.snapshot().await;
    let c = call("saved", "edit", json!({}));
    checkpoint.agent_mut("root").unwrap().pending_calls = vec![c];
    checkpoint.tools.insert(
        "root:saved".into(),
        Receipt {
            status: ReceiptStatus::Completed,
            output: Some("already edited".to_owned().into()),
            signature: None,
        },
    );
    *lock(&f.store) = Some(checkpoint);
    let recovered = engine(f.clone()).await;
    recovered.send("resume".into(), vec![]).await.unwrap();
    assert_eq!(f.executions.load(Ordering::Relaxed), 0);
    let state = recovered.snapshot().await;
    assert!(state.agent("root").unwrap().pending_calls.is_empty());
    assert_eq!(state.agent("root").unwrap().status, Status::Completed);
    assert!(
        state
            .agent("root")
            .unwrap()
            .history
            .iter()
            .any(|m| m.role == Role::Tool)
    );
}

#[tokio::test]
async fn read_only_policy_blocks_edits_before_host_execution() {
    let f = Fixture::new(vec![
        output("try", vec![call("edit-1", "edit", json!({}))]),
        output("explained restriction", vec![]),
    ]);
    let e = engine(f.clone()).await;
    e.set_permission_mode(PermissionMode::Plan);
    e.send("inspect".into(), vec![]).await.unwrap();
    assert_eq!(f.executions.load(Ordering::Relaxed), 0);
    assert!(lock(&f.events).iter().any(|e|matches!(e,Event::ToolResult{output:ToolOutput::Text(text),..} if text.contains("read-only"))));
}

#[tokio::test]
async fn steering_is_durable_and_delivery_ids_are_deduplicated() {
    let f = Fixture::new(vec![output("initial", vec![]), output("steered", vec![])]);
    f.mode.store(3, Ordering::Relaxed);
    let e = engine(f.clone()).await;
    let work = {
        let e = e.clone();
        tokio::spawn(async move { e.send("start".into(), vec![]).await })
    };
    f.blocked.notified().await;
    e.enqueue(
        "delivery-1".into(),
        "root",
        "new constraint".into(),
        vec![],
        false,
    )
    .await
    .unwrap();
    e.enqueue(
        "delivery-1".into(),
        "root",
        "new constraint".into(),
        vec![],
        false,
    )
    .await
    .unwrap();
    assert!(!lock(&f.events).iter().any(|event| matches!(event, Event::MailConsumed { delivery_id, .. } if delivery_id == "delivery-1")));
    f.mode.store(0, Ordering::Relaxed);
    f.release.notify_one();
    work.await.unwrap().unwrap();
    let state = e.snapshot().await;
    assert_eq!(
        state
            .agent("root")
            .unwrap()
            .history
            .iter()
            .filter(|m| m.content == "new constraint")
            .count(),
        1
    );
    assert_eq!(state.agent("root").unwrap().summary, "steered");
    assert_eq!(
        state
            .consumed_notifications
            .get("delivery-1")
            .map(String::as_str),
        Some("root")
    );
    assert_eq!(lock(&f.events).iter().filter(|event| matches!(event, Event::MailConsumed { delivery_id, .. } if delivery_id == "delivery-1")).count(), 1);
    assert!(!e.acknowledge_consumed_delivery("unknown").await.unwrap());
    let event_count = lock(&f.events).len();
    f.mode.store(9, Ordering::Relaxed);
    assert!(e.acknowledge_consumed_delivery("delivery-1").await.is_err());
    assert_eq!(lock(&f.events).len(), event_count);
    f.mode.store(0, Ordering::Relaxed);
    // Losing the session acknowledgement across restart must not replay mail.
    let recovered = engine(f.clone()).await;
    assert!(
        recovered
            .acknowledge_consumed_delivery("delivery-1")
            .await
            .unwrap()
    );
    recovered
        .enqueue(
            "delivery-1".into(),
            "root",
            "must not replay".into(),
            vec![],
            false,
        )
        .await
        .unwrap();
    assert!(
        recovered
            .snapshot()
            .await
            .agent("root")
            .unwrap()
            .mailbox
            .is_empty()
    );
    assert_eq!(lock(&f.events).iter().filter(|event| matches!(event, Event::MailConsumed { delivery_id, .. } if delivery_id == "delivery-1")).count(), 3);
}

#[tokio::test]
async fn request_budget_is_shared_and_requires_explicit_continuation() {
    let f = Fixture::new(vec![
        output("tool", vec![call("edit-1", "edit", json!({}))]),
        output("finished", vec![]),
    ]);
    let mut options = Options::new("model");
    options.max_requests = 1;
    let e = Engine::open("root", options, f.clone()).await.unwrap();
    e.send("work".into(), vec![]).await.unwrap();
    assert_eq!(e.snapshot().await.requests, 1);
    assert_eq!(
        e.snapshot().await.agent("root").unwrap().status,
        Status::Interrupted
    );
    e.send("continue".into(), vec![]).await.unwrap();
    assert_eq!(
        e.snapshot().await.agent("root").unwrap().status,
        Status::Completed
    );
}

#[tokio::test]
async fn checkpoint_graph_corruption_is_rejected_without_resetting_history() {
    let f = Fixture::new(vec![]);
    let e = engine(f.clone()).await;
    let mut state = e.snapshot().await;
    state
        .agent_mut("root")
        .unwrap()
        .history
        .push(Message::text(Role::User, "Buffered checkpoint: λ\n".repeat(10_000)).into());
    let directory = tempfile::tempdir().unwrap();
    let store =
        zuse_harness::store::FileStore::new(directory.path().join("session/checkpoint.json"));
    store.save(&state).unwrap();
    assert_eq!(
        serde_json::to_vec(&store.load().unwrap().unwrap()).unwrap(),
        serde_json::to_vec(&state).unwrap(),
    );
    assert_eq!(
        std::fs::read_dir(store.path().parent().unwrap())
            .unwrap()
            .count(),
        1
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(store.path())
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
        assert_eq!(
            std::fs::metadata(store.path().parent().unwrap())
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o700
        );
    }
    let mut broken = state.clone();
    broken.agents.push(broken.agents[0].clone());
    assert!(matches!(store.save(&broken), Err(Error::InvalidCheckpoint)));
    assert_eq!(store.load().unwrap().unwrap().agents.len(), 1);
    std::fs::write(store.path(), "{corrupt").unwrap();
    assert!(matches!(store.load(), Err(Error::InvalidCheckpoint)));
    assert_eq!(std::fs::read_to_string(store.path()).unwrap(), "{corrupt");
}

#[tokio::test]
async fn compaction_preserves_original_task_and_full_history_with_a_durable_boundary() {
    let f = Fixture::new(vec![output("continued safely", vec![])]);
    let initial = engine(f.clone()).await;
    let mut state = initial.snapshot().await;
    state.agent_mut("root").unwrap().history.push(
        Message::text(
            Role::User,
            "Finish the complete request; retain pending work.",
        )
        .into(),
    );
    for _ in 0..20 {
        state
            .agent_mut("root")
            .unwrap()
            .history
            .push(Message::text(Role::User, "old context ".repeat(100)).into());
        state
            .agent_mut("root")
            .unwrap()
            .history
            .push(Message::text(Role::Assistant, "prior outcome ".repeat(100)).into());
    }
    let original_len = state.agent("root").unwrap().history.len();
    *lock(&f.store) = Some(state);
    f.mode.store(4, Ordering::Relaxed);
    let mut options = Options::new("model");
    options.window_tokens = 2000;
    let resumed = Engine::open("root", options, f.clone()).await.unwrap();
    resumed.send("Continue".into(), vec![]).await.unwrap();
    let state = resumed.snapshot().await;
    let root = state.agent("root").unwrap();
    assert!(root.history.len() > original_len);
    assert!(root.checkpoint.is_some());
    let rendered = zuse_harness::prompt::render(&root.history, root.checkpoint.as_ref(), root.trim);
    assert!(
        rendered
            .iter()
            .any(|m| m.content == "Finish the complete request; retain pending work.")
    );
    assert!(lock(&f.events).iter().any(|e|matches!(e,Event::Compaction{status,before,after:Some(after),..} if status=="completed" && after<before)));
    assert_eq!(state.requests, 2);
    assert_eq!(root.status, Status::Completed);
}

/// A root whose history nearly fills a 2,000 token window (it summarizes at
/// 1,800, and ahead of time from 1,350).
async fn nearly_full(f: &Arc<Fixture>) -> Engine {
    let initial = engine(f.clone()).await;
    let mut state = initial.snapshot().await;
    let history = &mut state.agent_mut("root").unwrap().history;
    history.push(Message::text(Role::User, "The original request.").into());
    while prompt::estimate_context(history, None, Trim::default()) < 1400 {
        history.push(Message::text(Role::User, "old context ".repeat(15)).into());
        history.push(Message::text(Role::Assistant, "prior outcome ".repeat(15)).into());
    }
    *lock(&f.store) = Some(state);
    let mut options = Options::new("model");
    options.window_tokens = 2000;
    Engine::open("root", options, f.clone()).await.unwrap()
}

#[tokio::test]
async fn summarizing_ahead_shrinks_the_context_before_the_next_turn_and_stays_quiet() {
    let f = Fixture::new(vec![output("answered", vec![])]);
    let e = nearly_full(&f).await;
    assert!(e.compaction_due().await.unwrap());
    f.mode.store(4, Ordering::Relaxed);
    e.compact_ahead(&tokio_util::sync::CancellationToken::new())
        .await
        .unwrap();
    assert!(!e.compaction_due().await.unwrap());
    assert!(
        !lock(&f.events)
            .iter()
            .any(|e| matches!(e, Event::Compaction { .. }))
    );
    let asked = lock(&f.models).len();
    e.send("Next question".into(), vec![]).await.unwrap();
    assert_eq!(lock(&f.models).len(), asked + 1, "the turn only answers");
    let state = e.snapshot().await;
    let root = state.agent("root").unwrap();
    let rendered = prompt::render(&root.history, root.checkpoint.as_ref(), root.trim);
    for kept in ["The original request.", "Next question"] {
        assert!(rendered.iter().any(|m| m.content == kept), "{kept}");
    }
}

/// A conversation of about this many tokens in a window of a million.
async fn long_chat(f: &Arc<Fixture>, tokens: u64) -> Engine {
    let initial = engine(f.clone()).await;
    let mut state = initial.snapshot().await;
    let history = &mut state.agent_mut("root").unwrap().history;
    history.push(Message::text(Role::User, "The original request.").into());
    while prompt::estimate_context(history, None, Trim::default()) < tokens {
        history.push(Message::text(Role::User, "old context ".repeat(300)).into());
        history.push(Message::text(Role::Assistant, "prior outcome ".repeat(300)).into());
    }
    *lock(&f.store) = Some(state);
    let mut options = Options::new("model");
    options.window_tokens = 1_000_000;
    Engine::open("root", options, f.clone()).await.unwrap()
}

#[tokio::test]
async fn asked_to_compact_a_long_chat_is_summarized_from_what_is_cached() {
    let f = Fixture::new(vec![output("before", vec![]), output("answered", vec![])]);
    let e = long_chat(&f, 150_000).await;
    e.send("One more question".into(), vec![]).await.unwrap();
    f.mode.store(4, Ordering::Relaxed);
    e.send("/compact".into(), vec![]).await.unwrap();
    let purposes = lock(&f.purposes).clone();
    assert_eq!(purposes.len(), 2, "no answer beside the summary");
    assert_eq!(purposes[1].0, RequestPurpose::Summary);
    assert_eq!(
        purposes[1].1, purposes[0].1,
        "other tools read it all again"
    );
    {
        // The summary begins exactly like the turn before it.
        let requests = lock(&f.requests);
        let (turn, summary) = (&requests[0].1, &requests[1].1);
        assert!(summary.len() > turn.len() / 2);
        assert_eq!(
            serde_json::to_value(&summary[..summary.len() - 1]).unwrap(),
            serde_json::to_value(&turn[..summary.len() - 1]).unwrap()
        );
    }
    let state = e.snapshot().await;
    let root = state.agent("root").unwrap();
    assert_eq!(root.status, Status::Completed);
    let rendered = prompt::render(&root.history, root.checkpoint.as_ref(), root.trim);
    assert!(prompt::estimate(&rendered) < 40_000);
    let has = |text: &str| rendered.iter().any(|m| m.content == text);
    assert!(has("The original request.") && !has("/compact"));
    assert!(lock(&f.events).iter().any(
        |e| matches!(e, Event::Compaction { status, before, after: Some(after), .. } if status == "completed" && after < before)
    ));
    // The chat goes on as usual.
    e.send("Next".into(), vec![]).await.unwrap();
    assert_eq!(lock(&f.purposes).last().unwrap().0, RequestPurpose::Agent);
}

#[tokio::test]
async fn asked_to_compact_a_short_chat_says_so_and_asks_no_model() {
    let f = Fixture::new(vec![]);
    let e = long_chat(&f, 2_000).await;
    e.send(" /compact ".into(), vec![]).await.unwrap();
    assert!(lock(&f.purposes).is_empty());
    assert!(
        lock(&f.events)
            .iter()
            .any(|e| matches!(e, Event::Text { text, .. } if text.contains("nothing to compact")))
    );
    let state = e.snapshot().await;
    assert_eq!(state.agent("root").unwrap().status, Status::Completed);
}

#[tokio::test]
async fn a_turn_that_starts_while_summarizing_ahead_is_not_held_up_or_lost() {
    let f = Fixture::new(vec![
        output("Summary of the older work.", vec![]),
        output("answered", vec![]),
    ]);
    let e = nearly_full(&f).await;
    f.mode.store(3, Ordering::Relaxed);
    let ahead = {
        let e = e.clone();
        tokio::spawn(async move {
            e.compact_ahead(&tokio_util::sync::CancellationToken::new())
                .await
        })
    };
    f.blocked.notified().await;
    let turn = {
        let e = e.clone();
        tokio::spawn(async move { e.send("Meanwhile".into(), vec![]).await })
    };
    // The turn reaches the model while the summary is still being written.
    f.blocked.notified().await;
    f.mode.store(0, Ordering::Relaxed);
    f.release.notify_waiters();
    ahead.await.unwrap().unwrap();
    turn.await.unwrap().unwrap();
    let state = e.snapshot().await;
    let root = state.agent("root").unwrap();
    assert!(root.checkpoint.is_some());
    let rendered = prompt::render(&root.history, root.checkpoint.as_ref(), root.trim);
    assert!(rendered.iter().any(|m| m.content == "Meanwhile"));
}

/// A finished chat of ten large tool results, last answered at `cached_until`.
async fn chat_with_large_outputs(
    f: &Arc<Fixture>,
    model: &str,
    cached_until: Option<u64>,
) -> Engine {
    let initial = engine(f.clone()).await;
    let mut state = initial.snapshot().await;
    for i in 0..10 {
        let call = call(&format!("c{i}"), "edit", json!({}));
        let large = ToolOutput::Text(format!("start {i} {}", "z".repeat(15_000)));
        state.tools.insert(
            format!("root:c{i}"),
            Receipt {
                status: ReceiptStatus::Completed,
                output: Some(large.clone().into()),
                signature: None,
            },
        );
        let history = &mut state.agent_mut("root").unwrap().history;
        history.push(Message::text(Role::User, format!("Question {i}")));
        history.extend(output("", vec![call.clone()]).messages);
        history.push(Message::tool(&call, &large));
        history.push(Message::text(Role::Assistant, format!("Answer {i}")));
    }
    state.agent_mut("root").unwrap().cached_until = cached_until;
    *lock(&f.store) = Some(state);
    let mut options = Options::new(model);
    options.window_tokens = 1_000_000;
    Engine::open("root", options, f.clone()).await.unwrap()
}
fn sent(f: &Fixture, request: usize) -> Vec<Value> {
    let messages = &lock(&f.requests)[request].1;
    messages
        .iter()
        .map(|m| serde_json::to_value(m).unwrap())
        .collect()
}

#[tokio::test]
async fn a_forgotten_chat_is_sent_without_its_older_outputs_and_cached_again() {
    let f = Fixture::new(vec![
        output(
            "",
            vec![call("r", "read_tool_output", json!({"call_id":"c0"}))],
        ),
        output("Found it.", vec![]),
        output("Fine.", vec![]),
    ]);
    let e = chat_with_large_outputs(&f, "model", Some(1)).await;
    e.send("What was the first one?".into(), vec![])
        .await
        .unwrap();
    let first = sent(&f, 0);
    let text = serde_json::to_string(&first).unwrap();
    assert!(text.len() < 80_000, "{}", text.len());
    for i in 0..10 {
        for kept in ["Question", "Answer", "start"] {
            assert!(text.contains(&format!("{kept} {i}")), "{kept} {i}");
        }
    }
    // The agent reads one again, whole, and every later request begins with
    // exactly what was sent before it.
    let second = sent(&f, 1);
    assert!(
        second
            .last()
            .unwrap()
            .to_string()
            .contains(&"z".repeat(14_000))
    );
    e.send("Thanks".into(), vec![]).await.unwrap();
    let third = sent(&f, 2);
    assert_eq!(second[..first.len()], first[..]);
    assert_eq!(third[..second.len()], second[..]);
    // The saved chat still has everything.
    let state = e.snapshot().await;
    let saved = serde_json::to_string(&state.agent("root").unwrap().history).unwrap();
    assert!(saved.len() > 150_000);
}

#[tokio::test]
async fn a_chat_the_provider_still_has_is_sent_as_it_was() {
    let f = Fixture::new(vec![output("Fine.", vec![])]);
    let e = chat_with_large_outputs(&f, "model", Some(u64::MAX)).await;
    e.send("Next".into(), vec![]).await.unwrap();
    assert!(serde_json::to_string(&sent(&f, 0)).unwrap().len() > 150_000);
}

/// The next model has read none of it, however the chat gets that model.
#[tokio::test]
async fn a_chat_with_another_model_is_sent_without_its_older_outputs() {
    let opened = Fixture::new(vec![output("Fine.", vec![])]);
    let e = chat_with_large_outputs(&opened, "another", Some(u64::MAX)).await;
    e.send("Next".into(), vec![]).await.unwrap();
    assert!(serde_json::to_string(&sent(&opened, 0)).unwrap().len() < 80_000);

    let switched = Fixture::new(vec![output("Fine.", vec![])]);
    let e = chat_with_large_outputs(&switched, "model", Some(u64::MAX)).await;
    let mut options = Options::new("another");
    options.window_tokens = 1_000_000;
    e.reconfigure(options).await.unwrap();
    e.send("Next".into(), vec![]).await.unwrap();
    assert!(serde_json::to_string(&sent(&switched, 0)).unwrap().len() < 80_000);
}

#[tokio::test]
async fn a_nearly_full_chat_of_large_outputs_needs_no_summary() {
    let f = Fixture::new(vec![output("Fine.", vec![])]);
    let e = chat_with_large_outputs(&f, "model", Some(u64::MAX)).await;
    let mut options = Options::new("model");
    options.window_tokens = 60_000;
    e.reconfigure(options).await.unwrap();
    assert!(e.compaction_due().await.unwrap());
    e.compact_ahead(&tokio_util::sync::CancellationToken::new())
        .await
        .unwrap();
    assert!(!e.compaction_due().await.unwrap());
    e.send("Next".into(), vec![]).await.unwrap();
    let purposes = lock(&f.purposes).clone();
    assert_eq!(purposes.len(), 1);
    assert_eq!(purposes[0].0, RequestPurpose::Agent);
}

#[tokio::test]
async fn failed_mail_commit_never_acknowledges_steering_and_recovery_delivers_it_once() {
    let f = Fixture::new(vec![output("initial", vec![]), output("recovered", vec![])]);
    f.mode.store(3, Ordering::Relaxed);
    let e = engine(f.clone()).await;
    let work = {
        let e = e.clone();
        tokio::spawn(async move { e.send("start".into(), vec![]).await })
    };
    f.blocked.notified().await;
    e.enqueue(
        "durable-steer".into(),
        "root",
        "keep this constraint".into(),
        vec![],
        false,
    )
    .await
    .unwrap();
    f.mode.store(9, Ordering::Relaxed);
    f.release.notify_one();
    work.await.unwrap().unwrap();
    assert!(
        !lock(&f.events)
            .iter()
            .any(|event| matches!(event, Event::MailConsumed { .. }))
    );
    assert_eq!(
        lock(&f.store)
            .as_ref()
            .unwrap()
            .agent("root")
            .unwrap()
            .mailbox
            .len(),
        1
    );
    e.close().await.unwrap();
    f.mode.store(0, Ordering::Relaxed);
    let recovered = engine(f.clone()).await;
    recovered.send(String::new(), vec![]).await.unwrap();
    let state = recovered.snapshot().await;
    assert_eq!(
        state
            .agent("root")
            .unwrap()
            .history
            .iter()
            .filter(|m| m.content == "keep this constraint")
            .count(),
        1
    );
    assert_eq!(lock(&f.events).iter().filter(|event| matches!(event, Event::MailConsumed { delivery_id, .. } if delivery_id == "durable-steer")).count(), 1);
    f.mode.store(10, Ordering::Relaxed);
    assert!(matches!(
        recovered.reconfigure(Options::new("unsaved-model")).await,
        Err(Error::Storage)
    ));
    assert_eq!(recovered.snapshot().await.model, "model");
    recovered.close().await.unwrap();
}

#[tokio::test]
async fn withdrawn_mail_can_be_sent_again_and_a_failed_withdrawal_keeps_its_order() {
    let f = Fixture::new(vec![
        output("continued", vec![]),
        output("answered", vec![]),
        output("answered again", vec![]),
    ]);
    let e = engine(f.clone()).await;
    for (id, text) in [("a", "first"), ("b", "second"), ("c", "third")] {
        e.enqueue(id.into(), "root", text.into(), vec![], false)
            .await
            .unwrap();
    }
    f.mode.store(13, Ordering::Relaxed);
    assert!(matches!(
        e.withdraw_deliveries(&["a".into(), "c".into()]).await,
        Err(Error::Storage)
    ));
    assert_eq!(
        e.snapshot()
            .await
            .agent("root")
            .unwrap()
            .mailbox
            .iter()
            .map(|mail| mail.id.as_str())
            .collect::<Vec<_>>(),
        ["a", "b", "c"]
    );
    f.mode.store(0, Ordering::Relaxed);
    e.withdraw_deliveries(&["a".into(), "c".into()])
        .await
        .unwrap();
    e.close().await.unwrap();
    let recovered = engine(f.clone()).await;
    let said = |state: &Checkpoint, text: &str| {
        let history = &state.agent("root").unwrap().history;
        history.iter().filter(|m| m.content == text).count()
    };
    recovered.send(String::new(), vec![]).await.unwrap();
    let state = recovered.snapshot().await;
    assert_eq!(said(&state, "second"), 1);
    assert_eq!(said(&state, "first") + said(&state, "third"), 0);

    // Taken back is not refused: a later attempt under the same id runs.
    let go_on = tokio_util::sync::CancellationToken::new();
    recovered
        .send_delivery_with_cancel("a".into(), "first".into(), vec![], &go_on)
        .await
        .unwrap();
    assert_eq!(said(&recovered.snapshot().await, "first"), 1);

    // What was read stays read, unless its attempt is over.
    let read = ["b".into()];
    assert!(
        recovered
            .withdraw_deliveries(&read)
            .await
            .unwrap()
            .is_empty()
    );
    recovered.forget_deliveries(&read).await.unwrap();
    recovered
        .send_delivery_with_cancel("b".into(), "second again".into(), vec![], &go_on)
        .await
        .unwrap();
    assert_eq!(said(&recovered.snapshot().await, "second again"), 1);
    recovered.close().await.unwrap();
}

#[tokio::test]
async fn identified_initial_send_keeps_pending_content_and_never_repeats_consumed_work() {
    let f = Fixture::new(vec![output("finished", vec![])]);
    let e = engine(f.clone()).await;
    e.enqueue(
        "initial".into(),
        "root",
        "Original pending prompt".into(),
        vec![],
        false,
    )
    .await
    .unwrap();
    let recovered = engine(f.clone()).await;
    assert_eq!(
        recovered
            .send_delivery_with_cancel(
                "initial".into(),
                "Changed retry".into(),
                vec![],
                &tokio_util::sync::CancellationToken::new()
            )
            .await
            .unwrap(),
        SendOutcome::Started
    );
    let models = lock(&f.models).len();
    let state = recovered.snapshot().await;
    assert_eq!(
        state
            .agent("root")
            .unwrap()
            .history
            .iter()
            .filter(|m| m.content == "Original pending prompt")
            .count(),
        1
    );
    assert!(
        !state
            .agent("root")
            .unwrap()
            .history
            .iter()
            .any(|m| m.content == "Changed retry")
    );
    assert_eq!(
        state
            .consumed_notifications
            .get("initial")
            .map(String::as_str),
        Some("root")
    );
    for current in [recovered.clone(), engine(f.clone()).await] {
        assert_eq!(
            current
                .send_delivery_with_cancel(
                    "initial".into(),
                    "Must not execute".into(),
                    vec![],
                    &tokio_util::sync::CancellationToken::new()
                )
                .await
                .unwrap(),
            SendOutcome::AlreadyConsumed
        );
        assert_eq!(lock(&f.models).len(), models);
        assert!(
            current
                .snapshot()
                .await
                .agent("root")
                .unwrap()
                .mailbox
                .is_empty()
        );
    }
}

#[tokio::test]
async fn initial_delivery_waits_for_durable_admission_and_cancellation_prevents_generation() {
    let f = Fixture::new(vec![output("finished", vec![])]);
    let e = engine(f.clone()).await;
    let cancel = tokio_util::sync::CancellationToken::new();
    cancel.cancel();
    assert!(matches!(
        e.send_delivery_with_cancel(
            "cancelled-before-admission".into(),
            "Not accepted".into(),
            vec![],
            &cancel
        )
        .await,
        Err(Error::Interrupted)
    ));
    assert!(lock(&f.models).is_empty());
    assert!(
        !e.snapshot()
            .await
            .notifications
            .contains("cancelled-before-admission")
    );
    f.mode.store(12, Ordering::Relaxed);
    assert!(matches!(
        e.send_delivery_with_cancel(
            "first".into(),
            "Original accepted text".into(),
            vec![],
            &tokio_util::sync::CancellationToken::new()
        )
        .await,
        Err(Error::Storage)
    ));
    assert!(lock(&f.models).is_empty());
    assert!(
        !lock(&f.store)
            .as_ref()
            .unwrap()
            .notifications
            .contains("first")
    );
    f.mode.store(0, Ordering::Relaxed);
    e.send_delivery_with_cancel(
        "first".into(),
        "Changed retry".into(),
        vec![],
        &tokio_util::sync::CancellationToken::new(),
    )
    .await
    .unwrap();
    let state = e.snapshot().await;
    assert_eq!(
        state
            .agent("root")
            .unwrap()
            .history
            .iter()
            .filter(|m| m.content == "Original accepted text")
            .count(),
        1
    );
    assert_eq!(lock(&f.models).len(), 1);
}

#[tokio::test]
async fn transition_journal_round_trips_without_rewriting_history_and_recovers_torn_tail() {
    use std::io::Write;
    use zuse_harness::journal::JournalStore;
    let runtime = engine(Fixture::new(vec![])).await;
    let mut state = runtime.snapshot().await;
    state
        .agent_mut("root")
        .unwrap()
        .history
        .push(Message::text(Role::User, "x".repeat(2 * 1024 * 1024)));
    let directory = tempfile::tempdir().unwrap();
    let store = JournalStore::new(directory.path());
    assert!(store.load().unwrap().is_none());
    store.save(&state).unwrap();
    let snapshot_bytes = std::fs::read(directory.path().join("snapshot.json")).unwrap();
    state.requests += 1;
    store.save(&state).unwrap();
    state
        .agent_mut("root")
        .unwrap()
        .history
        .push(Message::text(Role::Assistant, "new output"));
    store.save(&state).unwrap();
    assert_eq!(
        std::fs::read(directory.path().join("snapshot.json")).unwrap(),
        snapshot_bytes
    );
    let log = directory.path().join("transitions.log");
    let committed_length = std::fs::metadata(&log).unwrap().len();
    assert!(committed_length < 4096);
    let reopened = JournalStore::new(directory.path());
    assert_eq!(
        serde_json::to_value(reopened.load().unwrap().unwrap()).unwrap(),
        serde_json::to_value(&state).unwrap()
    );
    std::fs::OpenOptions::new()
        .append(true)
        .open(&log)
        .unwrap()
        .write_all(&[128, 0, 0])
        .unwrap();
    let recovered = JournalStore::new(directory.path()).load().unwrap().unwrap();
    assert_eq!(recovered.requests, state.requests);
    assert_eq!(std::fs::metadata(&log).unwrap().len(), committed_length);
    let mut corrupt = std::fs::read(&log).unwrap();
    corrupt[20] ^= 1;
    std::fs::write(&log, &corrupt).unwrap();
    assert!(matches!(
        JournalStore::new(directory.path()).load(),
        Err(Error::InvalidCheckpoint)
    ));
    assert_eq!(std::fs::read(&log).unwrap(), corrupt);
}

#[tokio::test]
async fn journal_migration_rotation_and_recovery_receipts_preserve_state() {
    use zuse_harness::{journal::JournalStore, store::FileStore};
    let runtime = engine(Fixture::new(vec![])).await;
    let mut state = runtime.snapshot().await;
    let directory = tempfile::tempdir().unwrap();
    let legacy = directory.path().join("checkpoint.json");
    FileStore::new(&legacy).save(&state).unwrap();
    let original = std::fs::read(&legacy).unwrap();
    let store = JournalStore::new(directory.path());
    assert!(store.load().unwrap().is_some());
    assert_eq!(
        std::fs::read(directory.path().join("checkpoint.v1.backup.json")).unwrap(),
        original
    );
    assert!(matches!(
        FileStore::new(&legacy).load(),
        Err(Error::InvalidCheckpoint)
    ));
    for _ in 0..1001 {
        state.requests += 1;
        store.save(&state).unwrap();
    }
    let snapshot: Value =
        serde_json::from_slice(&std::fs::read(directory.path().join("snapshot.json")).unwrap())
            .unwrap();
    assert_eq!(snapshot["sequence"], 1000);
    let pending = call("uncertain", "edit", json!({"path":"a"}));
    state.agent_mut("root").unwrap().pending_calls.push(pending);
    state.tools.insert(
        "root:uncertain".into(),
        Receipt {
            status: ReceiptStatus::Started,
            output: None,
            signature: Some("signed".into()),
        },
    );
    store.save(&state).unwrap();
    let mut recovered = JournalStore::new(directory.path()).load().unwrap().unwrap();
    assert!(matches!(
        recovered.tools["root:uncertain"].status,
        ReceiptStatus::Started
    ));
    recovered
        .resolve_unknown(
            "root",
            "uncertain",
            RecoveryDecision::RecordOutcome {
                output: "inspected".to_string().into(),
            },
        )
        .unwrap();
    store.save(&recovered).unwrap();
    assert_eq!(
        serde_json::to_value(JournalStore::new(directory.path()).load().unwrap().unwrap()).unwrap(),
        serde_json::to_value(recovered).unwrap()
    );
    assert!(!directory.path().join("checkpoint.v1.backup.json").exists());
    assert!(matches!(
        FileStore::new(&legacy).load(),
        Err(Error::InvalidCheckpoint)
    ));
}

/// The journal under `fixtures/cut-off-v0.29.4` was written by that release:
/// a turn stopped during a call, then a message it refused because of it.
#[tokio::test]
async fn a_conversation_a_released_version_left_stuck_goes_on_with_the_next_message() {
    use sha2::{Digest, Sha256};
    let profile = tempfile::tempdir().unwrap();
    let journal = profile
        .path()
        .join("harness")
        .join(format!("{:x}", Sha256::digest("root")));
    std::fs::create_dir_all(&journal).unwrap();
    let saved =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/cut-off-v0.29.4");
    for file in std::fs::read_dir(saved).unwrap() {
        let file = file.unwrap();
        std::fs::copy(file.path(), journal.join(file.file_name())).unwrap();
    }
    let f = Fixture::new(vec![output("answered", vec![])]);
    let e = Engine::open_native(profile.path(), "root", Options::new("model"), f.clone())
        .await
        .unwrap();
    e.send("third message".into(), vec![]).await.unwrap();
    assert_eq!(
        e.snapshot().await.agent("root").unwrap().status,
        Status::Completed
    );
    let requests = lock(&f.requests);
    let messages = &requests[0].1;
    let told = results(messages);
    assert_eq!(told.len(), 1, "{told:?}");
    assert!(is_cut_off(&told[0].1), "{told:?}");
    // The message that was refused reaches the model too, in its place.
    assert_eq!(messages[messages.len() - 2].content, "refused message");
    assert_eq!(messages[messages.len() - 1].content, "third message");
    assert_eq!(f.executions.load(Ordering::Relaxed), 0);
    drop(requests);
    e.close().await.unwrap();
}

/// SILENT-16. This only proves that the rule is sent, with every request and
/// always in the same place; that models follow it is seen in the real app.
#[tokio::test]
async fn every_conversation_is_told_to_deal_with_each_waiting_message() {
    const RULE: &str = "deal with every one of them, in order";
    // A new conversation, one an earlier version saved, and its reopening.
    for coordinator in [false, true] {
        for saved in [false, true] {
            let spawn = call("spawn", "spawn_agent", json!({"message":"look"}));
            let f = Fixture::new(vec![
                output("one", vec![]),
                output("two", vec![spawn]),
                output("three", vec![]),
                output("four", vec![]),
                output("five", vec![]),
            ]);
            f.mode
                .store(if coordinator { 15 } else { 0 }, Ordering::Relaxed);
            if saved {
                let mut state = engine(f.clone()).await.snapshot().await;
                let history = &mut state.agent_mut("root").unwrap().history;
                let old = history[0].plain();
                let (old, _) = old.split_once(" When several messages").unwrap();
                history[0] = Message::text(Role::System, old);
                *lock(&f.store) = Some(state);
            }
            let e = engine(f.clone()).await;
            e.send("first".into(), vec![]).await.unwrap();
            drop(e);
            let e = engine(f.clone()).await;
            e.send("second".into(), vec![]).await.unwrap();
            let requests = lock(&f.requests);
            assert!(requests.iter().any(|(agent, _)| agent != "root"));
            let standing = |messages: &Messages| {
                let system = messages.iter().filter(|m| m.role == Role::System);
                system.map(Message::plain).collect::<Vec<_>>()
            };
            let first = standing(&requests[0].1);
            assert_eq!(first.concat().matches(RULE).count(), 1, "{first:?}");
            assert_eq!(first[0].starts_with("You are a persistent"), coordinator);
            for (agent, messages) in requests.iter() {
                assert_eq!(standing(messages), first, "{agent}");
            }
        }
    }
}

/// Each message but the standing instructions, in a few words.
fn outline(messages: &[Message]) -> Vec<String> {
    messages
        .iter()
        .filter(|message| message.role != Role::System)
        .map(|message| match message.role {
            _ if message.is_called_off() => "STOPPED".into(),
            Role::Tool => {
                let result = message.content[0]["output"]["value"].as_str().unwrap();
                let cut_off = is_cut_off(result);
                if cut_off { "cut off" } else { result }.to_owned()
            }
            _ => message.plain(),
        })
        .collect()
}
async fn stopped_note() -> Message {
    let mut state = asked_for(vec![]).await;
    state.agent_mut("root").unwrap().history.pop();
    let f = Fixture::new(vec![]);
    *lock(&f.store) = Some(state);
    let e = engine(f).await;
    e.call_off().await.unwrap();
    let mut state = e.snapshot().await;
    state.agent_mut("root").unwrap().history.pop().unwrap()
}
async fn stop(engine: &Engine) {
    engine.interrupt(None).await.unwrap();
    engine.call_off().await.unwrap();
}

/// INVARIANT SILENT-17: wherever a person's Stop ends a turn, the conversation
/// says so behind everything the turn had, once, and the next message follows.
/// What was written of an answer is part of that: the person has read it.
/// That models obey the note is seen in the real app.
#[tokio::test]
async fn a_stopped_turn_is_called_off_for_the_next_message() {
    const BEFORE_ANY_TEXT: usize = 3;
    const IN_THE_TEXT: usize = 16;
    const DURING_A_CALL: usize = 1;
    for mode in [BEFORE_ANY_TEXT, IN_THE_TEXT, DURING_A_CALL] {
        let calls = ["one", "two"].map(|id| call(id, "edit", json!({"path":id})));
        let f = Fixture::new(match mode {
            DURING_A_CALL => vec![output("editing", calls.to_vec())],
            _ => vec![],
        });
        f.mode.store(mode, Ordering::Relaxed);
        let e = engine(f.clone()).await;
        let joined = e.enqueue("joined".into(), "root", "and this".into(), vec![], false);
        joined.await.unwrap();
        let turn = {
            let e = e.clone();
            tokio::spawn(async move { e.send("count".into(), vec![]).await })
        };
        f.blocked.notified().await;
        stop(&e).await;
        turn.await.unwrap().unwrap();
        stop(&e).await;
        e.close().await.unwrap();

        let mut expected = vec!["and this", "count"];
        if mode == DURING_A_CALL {
            expected.extend(["editing", "cut off"]);
            expected.push(
                "This call did not run: the call before it was cut off. Make it again if it is still needed.",
            );
        }
        if mode == IN_THE_TEXT {
            expected.push("One, two, thr");
        }
        expected.push("STOPPED");
        let saved = lock(&f.store).clone().unwrap();
        let history = saved.agent("root").unwrap().history.clone();
        assert_eq!(outline(&history), expected, "{mode}");
        // A summary keeps the first task word for word, so also its end.
        let summary = Compaction {
            covered: history.len(),
            summary: "short".into(),
        };
        assert_eq!(
            outline(&prompt::render(&history, Some(&summary), Trim::default())),
            ["and this", "STOPPED", "Durable context summary:\nshort"]
        );

        f.mode.store(0, Ordering::Relaxed);
        lock(&f.responses).push_back(output("answered", vec![]));
        let e = engine(f.clone()).await;
        e.send("only this".into(), vec![]).await.unwrap();
        expected.push("only this");
        let requests = lock(&f.requests);
        let [(_, first), (_, next)] = &requests[..] else {
            panic!("{} requests", requests.len());
        };
        assert_eq!(outline(next), expected, "{mode}");
        let bytes = |messages: &[Message]| serde_json::to_string(messages).unwrap();
        assert_eq!(bytes(&next[..first.len()]), bytes(first), "the cache holds");
        let told = format!("{:?}", lock(&f.events));
        assert!(!told.contains("not from the person"), "{told}");
    }
}

/// Only a person's Stop calls anything off, and only what was unfinished.
#[tokio::test]
async fn nothing_else_is_called_off() {
    let f = Fixture::new(vec![output("answered", vec![])]);
    let e = engine(f.clone()).await;
    stop(&e).await;
    let history = |f: &Fixture| {
        let saved = lock(&f.store).clone().unwrap();
        outline(&saved.agent("root").unwrap().history)
    };
    assert!(history(&f).is_empty(), "nothing was read");
    e.send("first".into(), vec![]).await.unwrap();
    stop(&e).await;
    assert_eq!(history(&f), ["first", "answered"]);

    // After a summary, a later Stop says nothing about a first task that ended.
    let finished = [
        Message::text(Role::User, "first"),
        output("answered", vec![]).messages.remove(0),
        Message::text(Role::User, "second"),
        stopped_note().await,
    ];
    let summary = Compaction {
        covered: finished.len(),
        summary: "short".into(),
    };
    assert_eq!(
        outline(&prompt::render(&finished, Some(&summary), Trim::default())),
        ["first", "Durable context summary:\nshort"]
    );

    // The computer goes away in the middle: the turn goes on, and says its
    // answer from the start.
    f.mode.store(16, Ordering::Relaxed);
    let turn = {
        let e = e.clone();
        tokio::spawn(async move { e.send("second".into(), vec![]).await })
    };
    f.blocked.notified().await;
    e.close().await.unwrap();
    turn.await.unwrap().unwrap();
    f.mode.store(0, Ordering::Relaxed);
    lock(&f.responses).push_back(output("answered too", vec![]));
    let e = engine(f.clone()).await;
    e.send(String::new(), vec![]).await.unwrap();
    assert_eq!(history(&f), ["first", "answered", "second", "answered too"]);
}

/// A Stop ends the turn's children with it. The next message does not start
/// them again, and the agent keeps what others had finished.
#[tokio::test]
async fn a_stop_calls_off_the_children_too() {
    let spawn = call("spawn", "spawn_agent", json!({"message":"look"}));
    let f = Fixture::new(vec![
        output("starting", vec![spawn]),
        output("wait", vec![]),
    ]);
    f.mode.store(8, Ordering::Relaxed);
    let e = engine(f.clone()).await;
    let turn = {
        let e = e.clone();
        tokio::spawn(async move { e.send("research".into(), vec![]).await })
    };
    f.blocked.notified().await;
    while e.snapshot().await.agent("root").unwrap().summary != "wait" {
        tokio::task::yield_now().await;
    }
    stop(&e).await;
    turn.await.unwrap().unwrap();
    let mut state = e.snapshot().await;
    e.close().await.unwrap();
    let child = state.agents.iter_mut().find(|a| a.parent_id.is_some());
    let child = child.unwrap();
    assert_eq!(child.status, Status::Idle);
    assert_eq!(outline(&child.history).last().unwrap(), "STOPPED");
    let root = outline(&state.agent("root").unwrap().history);
    assert_eq!(root[root.len() - 2..], ["wait", "STOPPED"]);

    f.mode.store(0, Ordering::Relaxed);
    let asked = lock(&f.requests).len();
    lock(&f.responses).push_back(output("answered", vec![]));
    let e = engine(f.clone()).await;
    e.send("something else".into(), vec![]).await.unwrap();
    assert_eq!(lock(&f.requests).len(), asked + 1, "a child ran again");
    let root = e.snapshot().await.agent("root").unwrap().status;
    assert_eq!(root, Status::Completed);

    // One had finished, and the root had not heard it yet.
    let child = state.agents.iter_mut().find(|a| a.parent_id.is_some());
    let child = child.unwrap();
    child.status = Status::Completed;
    child.summary = "found it".into();
    let root = state.agent_mut("root").unwrap();
    root.status = Status::Interrupted;
    root.history.truncate(root.history.len() - 2);
    *lock(&f.store) = Some(state);
    let e = engine(f.clone()).await;
    stop(&e).await;
    let root = outline(&e.snapshot().await.agent("root").unwrap().history);
    let [.., result, note] = &root[..] else {
        panic!("{root:?}");
    };
    assert!(result.ends_with("found it"), "{root:?}");
    assert_eq!(note, "STOPPED");
}
