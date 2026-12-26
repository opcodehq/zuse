//! A cloud chat whose engine the test plays: what the app asks of it lands in
//! a channel, in order, and the test answers.
use super::*;
use zuse_protocol::methods::outbox::Send;

/// What the engine answers once it saved message `params`: its row.
pub(crate) fn taken(params: &Value) -> Value {
    row(params, json!({"state":"sending"}))
}
/// The engine's row of message `params` (an `OutboxSend`) in `state`.
pub(crate) fn row(params: &Value, state: Value) -> Value {
    let mut row = params.clone();
    row["createdAt"] = json!(1);
    for (key, value) in state.as_object().expect("a state") {
        row[key] = value.clone();
    }
    row
}
/// A row the server refused with `code`.
pub(crate) fn refused(params: &Value, code: &str) -> Value {
    let refusal = json!({"reason":"invalid","code":code});
    row(params, json!({"state":"refused","refusal":refusal}))
}

pub(in crate::composer) struct Chat {
    pub(in crate::composer) composer: Entity<Composer>,
    pub(in crate::composer) state: Entity<AppState>,
    /// The engine the test plays, as cloud work holds it.
    pub(in crate::composer) controller: crate::state::Controller,
    requests: tokio::sync::mpsc::Receiver<String>,
    replies: tokio::sync::mpsc::Sender<String>,
    /// The read of what the engine says of the chat, which stays open.
    pub(in crate::composer) earlier: Value,
    streaming: bool,
    /// What the engine says of the chat: this device's rows, the server's
    /// records and settings. [`Self::say`] tells the app.
    pub(in crate::composer) rows: Vec<Value>,
    pub(in crate::composer) records: Vec<Value>,
    pub(in crate::composer) settings: Value,
    /// Whether the read says the queue is paused.
    pub(in crate::composer) paused: bool,
    /// The server's refusal of the read.
    pub(in crate::composer) refusal: Value,
    runtime: &'static tokio::runtime::Runtime,
    _entered: tokio::runtime::EnterGuard<'static>,
}

impl Chat {
    pub(in crate::composer) fn new(cx: &mut gpui::TestAppContext) -> Self {
        Self::with(
            json!({"agent":"codex","model":"gpt-6.1-sol","runtimeMode":"full-access"}),
            cx,
        )
    }
    pub(in crate::composer) fn with(config: Value, cx: &mut gpui::TestAppContext) -> Self {
        let (mut chat, engine) = Self::unbound(cx, |_, _| {});
        chat.composer.update(cx, |c, cx| {
            let target = crate::state::CloudTarget {
                controller: engine.into(),
                subject: "owner".into(),
                organization: None,
                workspace: "task".into(),
                initial_session: "session".into(),
            };
            c.set_cloud_task(target, config, cx);
        });
        let earlier = chat.next(cx).expect("the chat's messages are read");
        assert_eq!(earlier["method"], methods::OUTBOX_WATCH);
        chat.earlier = earlier;
        chat
    }
    /// Close the chat, as a workspace switch does, and open it again in a new
    /// composer. Returns the read of what is still unsent.
    pub(in crate::composer) fn reopen(&mut self, cx: &mut gpui::TestAppContext) -> Value {
        let target = self
            .composer
            .read_with(cx, |c, _| c.native_cloud_target().cloned().unwrap());
        // Closed first: another workspace's composer is in front meanwhile.
        self.composer = cx.new(|cx| {
            let elsewhere = cx.new(|_| crate::state::AppState::new());
            Composer::new(elsewhere, cx)
        });
        self.settle(cx);
        cx.update(|cx| {
            // The chat's own state went with its view.
            self.state.update(cx, |state, _| {
                let shown = state.pending_echoes().iter().map(|echo| echo.id.clone());
                for id in shown.collect::<Vec<_>>() {
                    state.remove_echo("session", &id);
                }
                state.set_unrun("session", Vec::new(), |_| false);
            });
            // Bound at once, as the app does: its drafts go by its computer.
            self.composer = cx.new(|cx| Composer::new(self.state.clone(), cx));
            self.composer.update(cx, |c, cx| {
                let config = json!({"agent":"codex","model":"gpt-6.1-sol",
                    "runtimeMode":"full-access"});
                c.set_cloud_task(target, config, cx);
            });
        });
        self.composer.update(cx, |c, cx| c.sync_draft_disk(cx));
        self.earlier = self.asked(methods::OUTBOX_WATCH, cx);
        self.streaming = false;
        self.earlier.clone()
    }
    /// The engine tells the app what it has of the chat now.
    pub(in crate::composer) fn say(&mut self, cx: &mut gpui::TestAppContext) {
        let mut said = json!({"sending": self.rows, "records": self.records});
        if !self.settings.is_null() {
            said["settings"] = self.settings.clone();
        }
        if self.paused {
            said["paused"] = json!({});
        }
        if !self.refusal.is_null() {
            said["refusal"] = self.refusal.clone();
        }
        let watch = self.earlier.clone();
        self.say_to(&watch, said, cx);
    }
    fn say_to(&mut self, watch: &Value, said: Value, cx: &mut gpui::TestAppContext) {
        if !std::mem::replace(&mut self.streaming, true) {
            self.stream(watch, said, cx);
            return;
        }
        let frame = json!({"id":watch["id"],"item":said});
        self.runtime
            .block_on(self.replies.send(format!("{frame}\n")))
            .unwrap();
        self.settle(cx);
    }
    /// The same chat on this computer's own engine.
    pub(in crate::composer) fn local(cx: &mut gpui::TestAppContext) -> Self {
        Self::on_an_engine(cx, |engine| engine)
    }
    /// The same chat on a cloud computer this app is connected to, as an
    /// Intern's is: its files go to the computer, its messages through this
    /// computer's engine. The test plays both.
    pub(in crate::composer) fn connected(cx: &mut gpui::TestAppContext) -> Self {
        Self::on_an_engine(cx, |engine| {
            let target = crate::state::CloudTarget {
                controller: engine.clone().into(),
                subject: "owner".into(),
                organization: None,
                workspace: "task".into(),
                initial_session: "session".into(),
            };
            engine.on_test_computer(target)
        })
    }
    fn on_an_engine(
        cx: &mut gpui::TestAppContext,
        on: impl FnOnce(crate::state::EngineHandle) -> crate::state::EngineHandle,
    ) -> Self {
        Self::unbound(cx, |state, engine| {
            let engine = on(engine);
            state.local_device_id = Some("here".into());
            state.chats = vec![
                serde_json::from_value(json!({
                    "id":"session","deviceId":"here","archived":false,"cwd":"/repo",
                    "createdAt":"2026-12-01T00:00:00Z",
                    "config":{"harness":"codex","model":"gpt-6.1-sol","reasoning":null,
                        "modelOptions":{},"sandbox":"danger-full-access"}
                }))
                .unwrap(),
            ];
            state.set_test_engine(engine);
            state.connection = crate::state::ConnectionStatus::Ready;
            state.confirm_configuration_for_test();
        })
        .0
    }
    fn unbound(
        cx: &mut gpui::TestAppContext,
        open: impl FnOnce(&mut AppState, crate::state::EngineHandle),
    ) -> (Self, crate::state::EngineHandle) {
        cx.update(|cx| cx.set_global(Theme::dark()));
        let runtime: &'static tokio::runtime::Runtime = Box::leak(Box::new(
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap(),
        ));
        let entered = runtime.enter();
        let (send, requests) = tokio::sync::mpsc::channel(64);
        let (replies, answers) = tokio::sync::mpsc::channel(64);
        let send = crate::composer::computers::answering_primary_claims(send, replies.clone());
        let engine =
            crate::state::EngineHandle::from_test_client(zuse_rpc::RpcClient::new(send, answers));
        let state = cx.new(|_| {
            let mut state = crate::state::AppState::new();
            state.apply_cloud_account(json!({"user":{"id":"owner"},"orgId":null}));
            // A cloud conversation's selected chat is its session.
            state.selected_chat = Some("session".into());
            open(&mut state, engine.clone());
            state
        });
        let composer = cx.new(|cx| Composer::new(state.clone(), cx));
        let chat = Self {
            composer,
            state,
            controller: engine.clone().into(),
            requests,
            replies,
            runtime,
            earlier: Value::Null,
            streaming: false,
            rows: Vec::new(),
            records: Vec::new(),
            settings: Value::Null,
            paused: false,
            refusal: Value::Null,
            _entered: entered,
        };
        (chat, engine)
    }
    pub(in crate::composer) fn settle(&self, cx: &mut gpui::TestAppContext) {
        for _ in 0..8 {
            cx.run_until_parked();
            self.runtime
                .block_on(async { tokio::task::yield_now().await });
        }
        cx.run_until_parked();
    }
    pub(in crate::composer) fn wait(&self, by: Duration, cx: &mut gpui::TestAppContext) {
        cx.executor().advance_clock(by);
        self.settle(cx);
    }
    /// The next thing asked of the engine, if any.
    pub(in crate::composer) fn next(&mut self, cx: &mut gpui::TestAppContext) -> Option<Value> {
        self.settle(cx);
        self.requests
            .try_recv()
            .ok()
            .map(|line| serde_json::from_str(line.trim()).expect("request frame"))
    }
    pub(in crate::composer) fn answer(
        &self,
        request: &Value,
        ok: Value,
        cx: &mut gpui::TestAppContext,
    ) {
        let frame = json!({"id":request["id"],"ok":ok});
        self.runtime
            .block_on(self.replies.send(format!("{frame}\n")))
            .unwrap();
        self.settle(cx);
    }
    /// The first item of the stream `request` opened.
    pub(in crate::composer) fn stream(
        &self,
        request: &Value,
        item: Value,
        cx: &mut gpui::TestAppContext,
    ) {
        for frame in [
            json!({"id":request["id"],"ok":{"stream":true}}),
            json!({"id":request["id"],"item":item}),
        ] {
            self.runtime
                .block_on(self.replies.send(format!("{frame}\n")))
                .unwrap();
        }
        self.settle(cx);
    }
    /// Type `text` and press Send (`queue`: a turn runs).
    pub(in crate::composer) fn send(&self, text: &str, queue: bool, cx: &mut gpui::TestAppContext) {
        self.composer.update(cx, |c, cx| {
            c.input.update(cx, |input, cx| input.set_text(text, cx));
            let steer = c.enter_steers(cx);
            assert!(c.send(text.into(), queue, steer, false, cx));
        });
    }
    /// Type `text` and press the queue chord while a turn runs.
    pub(in crate::composer) fn queue(&self, text: &str, cx: &mut gpui::TestAppContext) {
        self.composer.update(cx, |c, cx| {
            c.input.update(cx, |input, cx| input.set_text(text, cx));
            assert!(c.send(text.into(), true, false, false, cx));
        });
    }
    /// The next message handed to the engine: the request and what it carries.
    pub(in crate::composer) fn handed_over(
        &mut self,
        cx: &mut gpui::TestAppContext,
    ) -> (Value, Send) {
        let request = self.asked(methods::OUTBOX_SEND, cx);
        let message = serde_json::from_value(request["params"].clone()).expect("a message");
        (request, message)
    }
    /// Answer nothing until `method` is asked for.
    pub(in crate::composer) fn asked(
        &mut self,
        method: &str,
        cx: &mut gpui::TestAppContext,
    ) -> Value {
        std::iter::from_fn(|| self.next(cx))
            .find(|request| request["method"] == method)
            .unwrap_or_else(|| panic!("{method} was never asked for"))
    }
    pub(in crate::composer) fn error(
        &self,
        request: &Value,
        error: &str,
        cx: &mut gpui::TestAppContext,
    ) {
        let frame = json!({"id":request["id"],"err":error});
        self.runtime
            .block_on(self.replies.send(format!("{frame}\n")))
            .unwrap();
        self.settle(cx);
    }
    fn id(request: &Value) -> Value {
        request["params"]["submit"]["messageId"].clone()
    }
    fn unlist(&mut self, request: &Value) {
        let id = Self::id(request);
        self.rows.retain(|row| row["submit"]["messageId"] != id);
    }
    /// The engine saved the message `request` carries, and is sending it.
    pub(in crate::composer) fn saved(&mut self, request: &Value, cx: &mut gpui::TestAppContext) {
        self.answer(request, taken(&request["params"]), cx);
        self.rows.push(taken(&request["params"]));
        self.say(cx);
    }
    /// The server took it: its row is gone.
    pub(in crate::composer) fn take(&mut self, request: &Value, cx: &mut gpui::TestAppContext) {
        self.saved(request, cx);
        self.unlist(request);
        self.say(cx);
    }
    /// The server refused it with `code`: the engine keeps its row until the
    /// app says its draft has it.
    pub(in crate::composer) fn refuse(
        &mut self,
        request: &Value,
        code: &str,
        cx: &mut gpui::TestAppContext,
    ) {
        self.saved(request, cx);
        self.unlist(request);
        self.rows.push(refused(&request["params"], code));
        self.say(cx);
        let ack = self.asked(methods::OUTBOX_ACK, cx);
        assert_eq!(ack["params"]["messageId"], Self::id(request));
        self.answer(&ack, json!({}), cx);
        self.unlist(request);
        self.say(cx);
    }
    /// The messages in the chat that its transcript doesn't have yet.
    pub(in crate::composer) fn echoed(
        &self,
        cx: &mut gpui::TestAppContext,
    ) -> Vec<(String, String)> {
        self.state.read_with(cx, |state, _| {
            state
                .pending_echoes()
                .iter()
                .filter_map(|entry| match &entry.parts[..] {
                    [zuse_model::MessagePart::Text { text, .. }] => {
                        Some((entry.id.clone(), text.clone()))
                    }
                    _ => None,
                })
                .collect()
        })
    }
    pub(in crate::composer) fn queued(&self, cx: &mut gpui::TestAppContext) -> Vec<String> {
        self.state.read_with(cx, |state, _| {
            state.queue.iter().map(|row| row.text.clone()).collect()
        })
    }
    pub(in crate::composer) fn draft(&self, cx: &mut gpui::TestAppContext) -> String {
        self.composer
            .read_with(cx, |c, cx| c.input.read(cx).text().to_string())
    }
    pub(in crate::composer) fn failure(&self, cx: &mut gpui::TestAppContext) -> Option<String> {
        self.composer.read_with(cx, |c, _| {
            c.failure.as_ref().map(|failure| failure.to_string())
        })
    }
}
