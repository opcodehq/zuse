//! The engine's driver of the sender suite
//! (`crates/protocol/fixtures/messages/sender-suite/README.md`): every
//! scenario runs against the real outbox and the fake server, on one clock
//! that never waits.
use super::*;
use serde_json::json;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use zuse_protocol::messages::{Content, Intent, Submit as Message, answer_of};
use zuse_protocol::messages_fake::Fake;

/// The outbox's server: the fake, asked directly, and a switch for the
/// network. A scripted delay is this clock's time, as every wait here is.
struct Wire {
    fake: Fake,
    offline: AtomicBool,
}
impl Wire {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            fake: Fake::new(),
            offline: AtomicBool::new(false),
        })
    }
    fn messages(to: &Conversation) -> String {
        format!(
            "/v1/cloud/workspaces/{}/conversations/{}/messages",
            to.workspace_id, to.session_id
        )
    }
    /// One request: its status and body, `(0, [])` without a reply.
    async fn exchange(&self, method: &str, target: &str, body: &[u8]) -> (u16, Vec<u8>) {
        if self.offline.load(Ordering::SeqCst) {
            return (0, Vec::new());
        }
        let outcome = self.fake.request(method, target, body);
        tokio::time::sleep(Duration::from_millis(outcome.delay_ms)).await;
        let Some((status, reply)) = &outcome.reply else {
            return (0, Vec::new());
        };
        self.fake.written(&outcome);
        (*status, reply.clone().into_bytes())
    }
    /// A call of the fake's own routes, which no network fault touches.
    fn fake(&self, method: &str, path: &str, body: Value) -> Value {
        let outcome = self.fake.request(method, path, body.to_string().as_bytes());
        let (status, reply) = outcome.reply.expect("the fake answers its own routes");
        assert!((200..300).contains(&status), "{path}: {status}");
        serde_json::from_str(&reply).unwrap_or(Value::Null)
    }
    fn log(&self) -> Value {
        self.fake("GET", "/__fake/log", Value::Null)
    }
}
#[async_trait]
impl Server for Wire {
    async fn submit(&self, to: &Conversation, body: &str) -> Answer {
        let (status, reply) = self
            .exchange("POST", &Self::messages(to), body.as_bytes())
            .await;
        answer_of(status, &reply)
    }
    async fn act(&self, to: &Conversation, message: &str, body: &str) -> Answer {
        let target = format!("{}/{message}/act", Self::messages(to));
        let (status, reply) = self.exchange("POST", &target, body.as_bytes()).await;
        answer_of(status, &reply)
    }
    async fn stop(&self, to: &Conversation, _: &str) -> bool {
        // The suite's server has no turns.
        let target = format!("/v1/cloud/workspaces/{}/task-commands", to.workspace_id);
        self.exchange("POST", &target, b"{}").await.0 != 0
    }
    async fn read(&self, to: &Conversation, query: &ReadQuery) -> Option<Result<Records, Refusal>> {
        let mut target = Self::messages(to);
        let pairs = [
            query.since.map(|since| format!("since={since}")),
            query.ids.as_ref().map(|ids| format!("ids={ids}")),
        ];
        let pairs: Vec<String> = pairs.into_iter().flatten().collect();
        if !pairs.is_empty() {
            target = format!("{target}?{}", pairs.join("&"));
        }
        let (status, reply) = self.exchange("GET", &target, &[]).await;
        match answer_of(status, &reply) {
            Answer::Refused(refusal) => Some(Err(refusal)),
            _ if status == 200 => serde_json::from_slice(&reply).ok().map(Ok),
            _ => None,
        }
    }
    async fn upload(
        &self,
        _: &Conversation,
        _: &str,
        _: &str,
        file: &LocalFile,
        _: &std::sync::atomic::AtomicU64,
    ) -> Result<Placed, UploadFailed> {
        let bytes = std::fs::read(&file.path)
            .map_err(|_| UploadFailed::Refused(zuse_protocol::methods::outbox::FILE_UNREADABLE))?;
        let target = format!("/uploads/{}", file.name);
        let (status, reply) = self.exchange("PUT", &target, &bytes).await;
        match serde_json::from_slice(&reply) {
            Ok(asset) if status == 200 => Ok(Placed::Held(asset)),
            _ => Err(UploadFailed::NoAnswer(format!("status {status}"))),
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Scenario {
    name: String,
    #[serde(default)]
    kill_at_each_step: bool,
    timing: ScenarioTiming,
    #[serde(default)]
    server: Value,
    client: Vec<Value>,
    expect: Expect,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ScenarioTiming {
    attempt_ms: u64,
    backoff_ms: Vec<u64>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Expect {
    accepted: Vec<String>,
    #[serde(default)]
    cancelled_unseen: Vec<String>,
    #[serde(default)]
    states: BTreeMap<String, String>,
    client: BTreeMap<String, String>,
    #[serde(default)]
    uploads: BTreeMap<String, u64>,
    #[serde(default)]
    uploads_at_most: BTreeMap<String, u64>,
    #[serde(default)]
    requests_at_least: BTreeMap<String, usize>,
    #[serde(default)]
    requests_exactly: BTreeMap<String, usize>,
}

/// A message the person sent in this run.
struct Sent {
    label: String,
    to: Conversation,
    id: String,
    text: String,
    files: Vec<String>,
}
/// What a composer saved of a message that came back.
struct Draft {
    text: String,
    /// Its files as this device kept them; `None` for a record the person
    /// cancelled, whose files the server had.
    files: Option<Vec<Vec<u8>>>,
}
/// The client: the outbox, what the person sent, and their drafts.
struct Client {
    wire: Arc<Wire>,
    timing: Timing,
    dir: tempfile::TempDir,
    submit: Option<Submit>,
    sent: Vec<Sent>,
    drafts: BTreeMap<String, Draft>,
    /// A composer's watch per conversation, kept open as an open chat does.
    watches: Vec<AbortOnDropHandle<()>>,
}
impl Client {
    fn start(&mut self) {
        let store = Arc::new(DocsStore::open(self.dir.path().join("store")).unwrap());
        let disk = Disk {
            store: Some(store),
            files: Some(self.dir.path().join("outbox")),
        };
        let submit = Submit::new(self.wire.clone(), disk, self.timing.clone());
        let mut seen = Vec::new();
        for sent in &self.sent {
            if !seen.contains(&sent.to) {
                seen.push(sent.to.clone());
                self.watches.push(Self::open(&submit, &sent.to));
            }
        }
        self.submit = Some(submit);
    }
    fn open(submit: &Submit, to: &Conversation) -> AbortOnDropHandle<()> {
        let mut watch = submit.watch(to);
        AbortOnDropHandle::new(tokio::spawn(async move {
            while watch.next().await.is_some() {}
        }))
    }
    /// Without any shutdown code: everything it was doing just stops.
    async fn kill(&mut self) {
        self.watches.clear();
        if let Some(submit) = self.submit.take() {
            let inner = Arc::downgrade(&submit.0);
            drop(submit);
            while inner.strong_count() > 0 {
                tokio::task::yield_now().await;
            }
        }
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    fn outbox(&self) -> &Submit {
        self.submit.as_ref().expect("the client runs")
    }
    fn sent(&self, label: &str) -> &Sent {
        let sent = self.sent.iter().find(|sent| sent.label == label);
        sent.unwrap_or_else(|| panic!("no message {label}"))
    }
    async fn rows(&self, to: &Conversation) -> Vec<Row> {
        self.outbox().watch(to).next().await.unwrap().sending
    }
    async fn row(&self, sent: &Sent) -> Option<Row> {
        let rows = self.rows(&sent.to).await;
        rows.into_iter()
            .find(|row| row.submit.message_id == sent.id)
    }
    /// What an open composer does with a row that came back: save its text
    /// and files as the draft, then say so.
    async fn save_drafts(&mut self) {
        for index in 0..self.sent.len() {
            let Some(row) = self.row(&self.sent[index]).await else {
                continue;
            };
            if row.state == RowState::Sending {
                continue;
            }
            let files = row.files.iter().map(|file| std::fs::read(&file.path));
            let draft = Draft {
                text: row.submit.content.text.clone(),
                files: Some(files.collect::<Result<_, _>>().expect("a draft's files")),
            };
            self.drafts.insert(self.sent[index].label.clone(), draft);
            let ack = Ack {
                conversation: row.conversation.clone(),
                message_id: row.submit.message_id.clone(),
            };
            assert!(self.outbox().ack(&ack));
        }
    }
    async fn settle(&mut self) {
        let settled = tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                self.save_drafts().await;
                let mut sending = false;
                for sent in &self.sent {
                    sending |= self.row(sent).await.is_some();
                }
                if !sending {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        });
        settled
            .await
            .expect("every message became a record or a draft");
    }

    async fn step(&mut self, step: &Value) {
        let text = |key: &str| step[key].as_str().map(str::to_owned);
        match step["step"].as_str().unwrap() {
            "send" => {
                let to = Conversation {
                    account_id: "user_1".into(),
                    organization_id: None,
                    workspace_id: text("workspace").unwrap_or_else(|| "ws-1".into()),
                    session_id: text("session").unwrap_or_else(|| "session-1".into()),
                };
                let id = uuid::Uuid::new_v4().to_string();
                let mut files = Vec::new();
                for file in step["files"].as_array().into_iter().flatten() {
                    let name = file["name"].as_str().unwrap();
                    let path = self.dir.path().join(format!("{id}-{name}"));
                    let bytes = vec![7u8; file["bytes"].as_u64().unwrap() as usize];
                    std::fs::write(&path, bytes).unwrap();
                    files.push(LocalFile {
                        name: name.to_owned(),
                        mime_type: "application/octet-stream".into(),
                        path: path.to_string_lossy().into_owned(),
                        upload_id: None,
                    });
                }
                let intent = step.get("intent").cloned().unwrap_or(json!("run"));
                let send = Send {
                    conversation: to.clone(),
                    submit: Message {
                        message_id: id.clone(),
                        content: Content::text(text("text").unwrap()),
                        settings: None,
                        intent: serde_json::from_value::<Intent>(intent).unwrap(),
                    },
                    files: files.clone(),
                };
                if !self.sent.iter().any(|sent| sent.to == to) {
                    self.watches.push(Self::open(self.outbox(), &to));
                }
                self.outbox().send(send).await.unwrap();
                // The row has its own copies from here on.
                for file in &files {
                    std::fs::remove_file(&file.path).unwrap();
                }
                self.sent.push(Sent {
                    label: text("label").unwrap(),
                    to,
                    id,
                    text: text("text").unwrap(),
                    files: files.into_iter().map(|file| file.name).collect(),
                });
            }
            "act" => {
                let sent = self.sent(&text("label").unwrap());
                let (to, id) = (sent.to.clone(), sent.id.clone());
                let verb = text("verb").unwrap();
                // Remove: a cancel that keeps nothing.
                let discard = step["discard"] == true;
                if verb == "cancel" && self.outbox().cancel(&to, &id, discard) {
                    return;
                }
                let mut act = json!({ "verb": verb });
                if let Some(text) = text("text") {
                    act["content"] = json!({ "text": text });
                }
                if !step["toIndex"].is_null() {
                    act["toIndex"] = step["toIndex"].clone();
                }
                if matches!(verb.as_str(), "edit" | "move") {
                    let query = ReadQuery {
                        ids: Some(id.clone()),
                        ..ReadQuery::default()
                    };
                    let read = self.wire.read(&to, &query).await.expect("an answer");
                    let read = read.expect("its record");
                    let stale = i64::from(step["stale"] == true);
                    act["revision"] = json!(read.records[0].revision - stale);
                }
                // An act is the person's one click, repeated until answered.
                let body = act.to_string();
                let answer = loop {
                    match self.wire.act(&to, &id, &body).await {
                        Answer::None => tokio::time::sleep(Duration::from_millis(20)).await,
                        answer => break answer,
                    }
                };
                // A waiting message the person removed: the composer takes
                // its text back from the record.
                if let Answer::Receipt(receipt) = answer
                    && verb == "cancel"
                    && !discard
                    && receipt.state == MessageState::Cancelled
                {
                    let (label, text) = (sent.label.clone(), sent.text.clone());
                    self.drafts.insert(label, Draft { text, files: None });
                }
            }
            "send-draft" => {
                let of = self.sent(&text("of").unwrap());
                let (to, of_id, names) = (of.to.clone(), of.id.clone(), of.files.clone());
                let draft = self.drafts.get(&of.label).expect("the draft it became");
                let id = uuid::Uuid::new_v4().to_string();
                let mut content = Content::text(text("text").unwrap());
                let mut files = Vec::new();
                match &draft.files {
                    // This device's own copies came back with the row.
                    Some(kept) => {
                        for (name, bytes) in names.iter().zip(kept) {
                            let path = self.dir.path().join(format!("{id}-{name}"));
                            std::fs::write(&path, bytes).unwrap();
                            files.push(LocalFile {
                                name: name.clone(),
                                mime_type: "application/octet-stream".into(),
                                path: path.to_string_lossy().into_owned(),
                                upload_id: None,
                            });
                        }
                    }
                    // The server holds them: the cancelled record names them,
                    // and the new message names them again.
                    None => {
                        let query = ReadQuery {
                            ids: Some(of_id),
                            ..ReadQuery::default()
                        };
                        let read = loop {
                            match self.wire.read(&to, &query).await {
                                Some(read) => break read.expect("its record"),
                                None => tokio::time::sleep(Duration::from_millis(20)).await,
                            }
                        };
                        content.attachments = read.records[0].input.attachments.clone();
                    }
                }
                let send = Send {
                    conversation: to.clone(),
                    submit: Message {
                        message_id: id.clone(),
                        content,
                        settings: None,
                        intent: Intent::Run,
                    },
                    files,
                };
                self.outbox().send(send).await.unwrap();
                self.sent.push(Sent {
                    label: text("label").unwrap(),
                    to,
                    id,
                    text: text("text").unwrap(),
                    files: names,
                });
            }
            "kill" => self.kill().await,
            "restart" => self.start(),
            "offline" => self.wire.offline.store(true, Ordering::SeqCst),
            "online" => self.wire.offline.store(false, Ordering::SeqCst),
            // Lanes run whichever computer is open: nothing to tell the outbox.
            "open-workspace" => {}
            "settle" => self.settle().await,
            "wait-requests" => {
                let (route, count) = (text("route").unwrap(), step["count"].as_u64().unwrap());
                let seen = tokio::time::timeout(Duration::from_secs(10), async {
                    while (requests(&self.wire.log(), &route) as u64) < count {
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    }
                });
                seen.await
                    .unwrap_or_else(|_| panic!("{count} {route} requests"));
            }
            "advance" => {
                let sent = self.sent(&text("label").unwrap());
                let advance = json!({"workspace":sent.to.workspace_id,"session":sent.to.session_id,
                    "messageId":sent.id,"state":step["state"]});
                self.wire.fake("POST", "/__fake/advance", advance);
            }
            "script" => {
                let script = json!({ "rules": step["server"] });
                self.wire.fake("POST", "/__fake/script", script);
            }
            other => panic!("unknown step {other}"),
        }
    }

    /// `None` when everything is as expected, else what is not (yet).
    async fn unmet(&mut self, expect: &Expect) -> Option<String> {
        self.save_drafts().await;
        let log = self.wire.log();
        let label = |id: &Value| {
            let sent = self.sent.iter().find(|sent| id == sent.id.as_str());
            sent.map(|sent| sent.label.clone()).unwrap_or_default()
        };
        let accepted = log["accepted"].as_array().unwrap();
        let order: Vec<String> = accepted.iter().map(|m| label(&m["messageId"])).collect();
        // The server's accept order is a promise within a conversation (I5):
        // two conversations are sent to at the same time.
        let within = |labels: &[String], to: &Conversation| -> Vec<String> {
            let of = |label: &&String| self.sent.iter().any(|s| s.label == **label && s.to == *to);
            labels.iter().filter(of).cloned().collect()
        };
        let mut sorted = (order.clone(), expect.accepted.clone());
        sorted.0.sort();
        sorted.1.sort();
        let ordered = |sent: &Sent| within(&order, &sent.to) == within(&expect.accepted, &sent.to);
        if sorted.0 != sorted.1 || !self.sent.iter().all(ordered) {
            return Some(format!("accepted {order:?}"));
        }
        let unseen = log["cancelledUnseen"].as_array().unwrap();
        let unseen: Vec<String> = unseen.iter().map(label).collect();
        if unseen != expect.cancelled_unseen {
            return Some(format!("cancelled unseen {unseen:?}"));
        }
        for (name, state) in &expect.states {
            let id = &self.sent(name).id;
            let found = accepted.iter().find(|m| m["messageId"] == id.as_str());
            if found.map(|m| &m["state"]) != Some(&json!(state)) {
                return Some(format!("{name} is {found:?} on the server"));
            }
        }
        for (name, end) in &expect.client {
            let sent = self.sent(name);
            let row = self.row(sent).await;
            let draft = self.drafts.get(name);
            let watched = self.outbox().watch(&sent.to).next().await.unwrap();
            // A cancelled record is no message any more: its text is a draft.
            let recorded = watched
                .records
                .iter()
                .any(|r| r.message_id == sent.id && r.state != MessageState::Cancelled);
            let is = match (&row, draft, recorded) {
                (None, None, true) => "record",
                (None, Some(draft), false)
                    if draft.text == sent.text
                        && draft
                            .files
                            .as_ref()
                            .is_none_or(|files| files.len() == sent.files.len()) =>
                {
                    "draft"
                }
                (None, None, false) => "discarded",
                (Some(row), None, false) if row.state == RowState::Sending => "sending",
                _ => "neither",
            };
            if is != end {
                let state = row.map(|row| row.state);
                return Some(format!(
                    "{name} is {is}, not {end}: row {state:?}, draft {}, recorded {recorded}",
                    draft.is_some()
                ));
            }
        }
        for (name, count) in &expect.uploads {
            if log["uploads"][name].as_u64().unwrap_or(0) != *count {
                return Some(format!("uploads {}", log["uploads"]));
            }
        }
        for (name, count) in &expect.uploads_at_most {
            if log["uploads"][name].as_u64().unwrap_or(0) > *count {
                return Some(format!("uploads {}", log["uploads"]));
            }
        }
        for (route, count) in &expect.requests_at_least {
            if requests(&log, route) < *count {
                return Some(format!("{} {route} requests", requests(&log, route)));
            }
        }
        for (route, count) in &expect.requests_exactly {
            if requests(&log, route) != *count {
                return Some(format!("{} {route} requests", requests(&log, route)));
            }
        }
        (log["violations"] != json!([])).then(|| format!("violations {}", log["violations"]))
    }
}
fn requests(log: &Value, route: &str) -> usize {
    let requests = log["requests"].as_array().unwrap();
    requests.iter().filter(|r| r["route"] == route).count()
}

/// Run `scenario` once; `kill_after` also kills and restarts the client
/// after that step.
async fn run(scenario: &Scenario, kill_after: Option<usize>) {
    let wire = Wire::new();
    let script = json!({ "rules": scenario.server });
    wire.fake("POST", "/__fake/script", script);
    let millis = |ms: &u64| Duration::from_millis(*ms);
    let mut client = Client {
        wire,
        timing: Timing {
            attempt: millis(&scenario.timing.attempt_ms),
            backoff: scenario.timing.backoff_ms.iter().map(millis).collect(),
            offline: millis(scenario.timing.backoff_ms.last().unwrap()),
        },
        dir: tempfile::tempdir().unwrap(),
        submit: None,
        sent: Vec::new(),
        drafts: BTreeMap::new(),
        watches: Vec::new(),
    };
    client.start();
    let name = match kill_after {
        Some(step) => format!("{} (killed after step {})", scenario.name, step + 1),
        None => scenario.name.clone(),
    };
    for (index, step) in scenario.client.iter().enumerate() {
        if client.submit.is_none() && step["step"] != "restart" {
            // A scenario's own kill is followed by its own restart.
            panic!("{name}: step {index} with no client");
        }
        client.step(step).await;
        if kill_after == Some(index) && client.submit.is_some() {
            client.kill().await;
            client.start();
        }
    }
    let started = tokio::time::Instant::now();
    loop {
        let Some(unmet) = client.unmet(&scenario.expect).await else {
            break;
        };
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "{name}: {unmet}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    client.kill().await;
}

#[tokio::test(start_paused = true)]
async fn the_outbox_passes_every_sender_suite_scenario() {
    let directory = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../protocol/fixtures/messages/sender-suite"
    );
    let mut scenarios: Vec<Scenario> = std::fs::read_dir(directory)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| {
            path.extension()
                .is_some_and(|extension| extension == "json")
        })
        .map(|path| {
            let text = std::fs::read_to_string(&path).unwrap();
            serde_json::from_str(&text)
                .unwrap_or_else(|error| panic!("{}: {error}", path.display()))
        })
        .collect();
    scenarios.sort_by(|a, b| a.name.cmp(&b.name));
    assert!(scenarios.len() >= 26, "{} scenarios", scenarios.len());
    let mut runs = 0;
    for scenario in &scenarios {
        run(scenario, None).await;
        runs += 1;
        if scenario.kill_at_each_step {
            for step in 0..scenario.client.len() {
                run(scenario, Some(step)).await;
                runs += 1;
            }
        }
    }
    println!("{} scenarios, {runs} runs", scenarios.len());
}
