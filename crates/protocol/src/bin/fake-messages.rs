//! A fake of the three message routes, for the sender suite
//! (`fixtures/messages/sender-suite/README.md`). It keeps messages the way
//! the contract says a server does and misbehaves only as scripted.
//!
//! ```text
//! fake-messages [--port N]        prints "listening http://127.0.0.1:<port>"
//! POST /__fake/script  {"rules":[Rule]}   replace the script
//! POST /__fake/advance {"workspace","session","messageId","state"}
//! POST /__fake/reset
//! GET  /__fake/log                        what was asked, accepted, uploaded
//! PUT  /uploads/{name}                    stands in for a file upload
//! ```
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use zuse_protocol::cloud_assets::Asset;
use zuse_protocol::cloud_task_commands::RunSelection;
use zuse_protocol::messages::{
    Act, Content, MAX_READ, MessageRecord, MessageState, RECENT_FINISHED, Receipt, Records,
    Refusal, RefusalReason, SettingsView, Submit, Verb,
};

// ---------------------------------------------------------------- script

/// Which requests a rule is about. Every field that is set must match.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct On {
    /// `submit`, `act`, `read` or `upload`.
    pub route: String,
    /// The text of the message the request names.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// An act's verb.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verb: Option<String>,
    /// An upload's file name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "do", rename_all = "kebab-case")]
pub enum Fault {
    /// Take the request, then close the connection without a reply.
    ApplyThenDrop,
    /// Close the connection without taking the request.
    Drop,
    /// Take the request twice, as if the network sent it twice. One reply.
    Duplicate,
    /// Take the request and reply after `ms`.
    Delay { ms: u64 },
    /// Do not take it; reply this status with a body that is no refusal.
    Status { status: u16 },
    /// Do not take it; reply 404 with no body, as a server without the
    /// route does.
    #[serde(rename = "bare-404")]
    Bare404,
    /// Do not take it; reply 200 with a body that is not JSON.
    Garbage,
    /// Do not take it; reply a refusal.
    Refuse { reason: String },
    /// Take a submit as held for this reason.
    Hold { reason: String },
}
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Rule {
    pub on: On,
    /// Which of the requests matching `on` (1 is the first). Without it:
    /// all of them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub nth: Vec<usize>,
    #[serde(flatten)]
    pub fault: Fault,
}

// ---------------------------------------------------------------- state

struct Stored {
    workspace: String,
    session: String,
    record: MessageRecord,
    /// The bytes of the first submit that named it.
    first_bytes: Option<String>,
    /// Remembered as cancelled before any submit arrived.
    unseen: bool,
    intent: String,
}
#[derive(Default)]
struct State {
    rules: Vec<Rule>,
    matched: Vec<usize>,
    messages: Vec<Stored>,
    revisions: BTreeMap<String, i64>,
    settings: BTreeMap<(String, String), SettingsView>,
    /// Per conversation: the message whose submit has no delivered answer.
    unanswered: BTreeMap<(String, String), String>,
    requests: Vec<Value>,
    uploads: BTreeMap<String, u64>,
    violations: Vec<String>,
    clock: i64,
}
enum Reply {
    Json(u16, Value),
    Raw(u16, &'static str),
    /// Close without answering.
    Nothing,
}
struct Outcome {
    reply: Reply,
    delay_ms: u64,
    /// The conversation and message a delivered reply answers.
    answers: Option<((String, String), String)>,
}

fn refusal(reason: RefusalReason, code: &str) -> Reply {
    Reply::Json(
        409,
        json!(Refusal {
            reason,
            code: code.into(),
            reference: None,
            missing: vec![],
        }),
    )
}

impl State {
    fn bump(&mut self, workspace: &str) -> i64 {
        let revision = self.revisions.entry(workspace.to_owned()).or_default();
        *revision += 1;
        *revision
    }
    fn tick(&mut self) -> i64 {
        self.clock += 1;
        self.clock
    }
    fn find(&mut self, workspace: &str, session: &str, message: &str) -> Option<&mut Stored> {
        self.messages.iter_mut().find(|stored| {
            stored.workspace == workspace
                && stored.session == session
                && stored.record.message_id == message
        })
    }
    fn receipt(stored: &Stored) -> Reply {
        Reply::Json(
            200,
            json!(Receipt {
                message_id: stored.record.message_id.clone(),
                state: stored.record.state,
                held_reason: stored.record.held_reason.clone(),
                attempt: stored.record.attempt,
                revision: stored.record.revision,
                reference: None,
            }),
        )
    }
    fn fault_for(&mut self, route: &str, text: Option<&str>, verb: Option<&str>) -> Option<Fault> {
        self.matched.resize(self.rules.len(), 0);
        let mut found = None;
        for (index, rule) in self.rules.iter().enumerate() {
            let on = &rule.on;
            let matches = on.route == route
                && on.text.as_deref().is_none_or(|want| Some(want) == text)
                && on.verb.as_deref().is_none_or(|want| Some(want) == verb)
                && on.name.as_deref().is_none_or(|want| Some(want) == text);
            if !matches {
                continue;
            }
            self.matched[index] += 1;
            if found.is_none() && (rule.nth.is_empty() || rule.nth.contains(&self.matched[index])) {
                found = Some(rule.fault.clone());
            }
        }
        found
    }

    fn new_record(&mut self, workspace: &str, session: &str, id: &str) -> MessageRecord {
        let revision = self.bump(workspace);
        let at = self.tick();
        MessageRecord {
            message_id: id.to_owned(),
            session_id: session.to_owned(),
            state: MessageState::Accepted,
            held_reason: None,
            outcome_code: None,
            waiting_for_person: false,
            attempt: 1,
            retry_cause: None,
            notice_open: false,
            can_retry: false,
            revision,
            position: Some(at),
            queue_id: Some(id.to_owned()),
            turn_id: None,
            accepted_at: at,
            delivered_at: None,
            started_at: None,
            finished_at: None,
            input: Content::default().into_input(None),
        }
    }

    fn apply_submit(
        &mut self,
        workspace: &str,
        session: &str,
        submit: &Submit,
        bytes: &str,
        hold: Option<&str>,
    ) -> Reply {
        if let Some(stored) = self.find(workspace, session, &submit.message_id) {
            // Dedupe is the id alone: the stored receipt, whatever the bytes.
            let differs = stored
                .first_bytes
                .as_deref()
                .is_some_and(|first| first != bytes);
            let reply = Self::receipt(stored);
            if differs {
                self.violations.push(format!(
                    "bytes: {} was sent again with different bytes",
                    submit.message_id
                ));
            }
            return reply;
        }
        let mut record = self.new_record(workspace, session, &submit.message_id);
        record.input = submit.content.clone().into_input(submit.settings.clone());
        if let Some(reason) = hold {
            record.state = MessageState::Held;
            record.held_reason = Some(reason.to_owned());
        }
        if let Some(settings) = &submit.settings {
            self.settings.insert(
                (workspace.to_owned(), session.to_owned()),
                SettingsView {
                    session_id: session.to_owned(),
                    settings: Some(settings.clone()),
                    revision: record.revision,
                    changed_by: Some("sender".into()),
                    changed_at: Some(record.accepted_at),
                    fixed: vec![],
                },
            );
        }
        let stored = Stored {
            workspace: workspace.to_owned(),
            session: session.to_owned(),
            record,
            first_bytes: Some(bytes.to_owned()),
            unseen: false,
            intent: json!(submit.intent).as_str().unwrap_or("run").to_owned(),
        };
        let reply = Self::receipt(&stored);
        self.messages.push(stored);
        reply
    }

    fn apply_act(&mut self, workspace: &str, session: &str, id: &str, act: &Act) -> Reply {
        if self.find(workspace, session, id).is_none() {
            if act.verb != Verb::Cancel {
                return refusal(RefusalReason::MessageChanged, "cloud_task_queue_not_found");
            }
            let mut record = self.new_record(workspace, session, id);
            record.state = MessageState::Cancelled;
            record.position = None;
            let stored = Stored {
                workspace: workspace.to_owned(),
                session: session.to_owned(),
                record,
                first_bytes: None,
                unseen: true,
                intent: String::new(),
            };
            let reply = Self::receipt(&stored);
            self.messages.push(stored);
            return reply;
        }
        let revision = self.revisions.get(workspace).copied().unwrap_or(0) + 1;
        let stored = self.find(workspace, session, id).expect("found above");
        let record = &mut stored.record;
        let waiting = matches!(record.state, MessageState::Accepted | MessageState::Held)
            && record.position.is_some();
        let ended = matches!(
            record.state,
            MessageState::Failed | MessageState::Interrupted
        );
        let changed = match &act.verb {
            Verb::Cancel => {
                let before_start = matches!(
                    record.state,
                    MessageState::Accepted | MessageState::Held | MessageState::Delivered
                );
                if before_start {
                    record.state = MessageState::Cancelled;
                    record.held_reason = None;
                    record.position = None;
                }
                before_start
            }
            Verb::Retry if ended => {
                record.retry_cause = record.outcome_code.take();
                record.state = MessageState::Accepted;
                record.attempt += 1;
                record.notice_open = false;
                record.can_retry = false;
                true
            }
            Verb::Dismiss if ended && record.notice_open => {
                record.notice_open = false;
                record.can_retry = false;
                true
            }
            Verb::Edit { content } if waiting => {
                if act.revision != Some(record.revision) {
                    if Content::of(&record.input) == **content {
                        return Self::receipt(stored);
                    }
                    return refusal(RefusalReason::MessageChanged, "cloud_task_queue_changed");
                }
                let settings = record.input.run_selection.take();
                record.input = (**content).clone().into_input(settings);
                true
            }
            Verb::Move { .. } if waiting => {
                if act.revision != Some(record.revision) {
                    return refusal(RefusalReason::MessageChanged, "cloud_task_queue_changed");
                }
                true
            }
            Verb::SendNow | Verb::JoinTurn if waiting => {
                record.state = MessageState::Accepted;
                record.held_reason = None;
                true
            }
            _ => false,
        };
        if changed {
            record.revision = revision;
        }
        let reply = Self::receipt(stored);
        if changed {
            self.bump(workspace);
        }
        reply
    }

    fn read(&self, workspace: &str, session: &str, query: &BTreeMap<String, String>) -> Reply {
        let since = query
            .get("since")
            .and_then(|since| since.parse::<i64>().ok());
        let ids: Option<Vec<&str>> = query.get("ids").map(|ids| ids.split(',').collect());
        let limit = query
            .get("limit")
            .and_then(|limit| limit.parse::<usize>().ok())
            .unwrap_or(MAX_READ)
            .clamp(1, MAX_READ);
        fn finished(record: &MessageRecord) -> bool {
            matches!(
                record.state,
                MessageState::Finished | MessageState::Cancelled
            ) || (matches!(
                record.state,
                MessageState::Failed | MessageState::Interrupted
            ) && !record.notice_open)
        }
        let mut records: Vec<&MessageRecord> = self
            .messages
            .iter()
            .filter(|stored| stored.workspace == workspace && stored.session == session)
            // An id cancelled before its message arrived was never anybody's
            // record: only a read that names it sees it.
            .filter(|stored| !stored.unseen || ids.is_some())
            .map(|stored| &stored.record)
            .filter(|record| {
                ids.as_ref()
                    .is_none_or(|ids| ids.contains(&record.message_id.as_str()))
            })
            .filter(|record| since.is_none_or(|since| record.revision > since))
            .collect();
        let now = self.revisions.get(workspace).copied().unwrap_or(0);
        let (mut revision, mut more) = (now, false);
        if since.is_some() {
            records.sort_by_key(|record| record.revision);
            if records.len() > limit {
                records.truncate(limit);
                more = true;
                revision = records.last().map_or(now, |record| record.revision);
            }
        } else if ids.is_none() {
            let old = records.iter().filter(|record| finished(record)).count();
            let mut skip = old.saturating_sub(RECENT_FINISHED);
            records.retain(|record| {
                let dropped = finished(record) && skip > 0;
                if dropped {
                    skip -= 1;
                }
                !dropped
            });
        }
        let settings = self
            .settings
            .get(&(workspace.to_owned(), session.to_owned()))
            .cloned()
            .unwrap_or(SettingsView {
                session_id: session.to_owned(),
                settings: None,
                revision: 0,
                changed_by: None,
                changed_at: None,
                fixed: vec![],
            });
        Reply::Json(
            200,
            json!(Records {
                records: records.into_iter().cloned().collect(),
                revision,
                more,
                settings,
            }),
        )
    }

    fn advance(&mut self, body: &Value) -> Reply {
        let text = |key: &str| body[key].as_str().unwrap_or_default().to_owned();
        let (workspace, session, id) = (text("workspace"), text("session"), text("messageId"));
        let Ok(state) = serde_json::from_value::<MessageState>(body["state"].clone()) else {
            return Reply::Json(400, json!({"error":"state"}));
        };
        let revision = self.bump(&workspace);
        let at = self.tick();
        let Some(stored) = self.find(&workspace, &session, &id) else {
            return Reply::Json(404, json!({"error":"no such message"}));
        };
        let record = &mut stored.record;
        record.state = state;
        record.held_reason = body["heldReason"].as_str().map(str::to_owned);
        record.revision = revision;
        match state {
            MessageState::Delivered => record.delivered_at = Some(at),
            MessageState::Started => record.started_at = Some(at),
            MessageState::Finished | MessageState::Cancelled => record.finished_at = Some(at),
            MessageState::Failed | MessageState::Interrupted => {
                record.finished_at = Some(at);
                record.outcome_code = Some("runtime_lost".into());
                record.notice_open = true;
                record.can_retry = true;
            }
            _ => {}
        }
        if !matches!(state, MessageState::Accepted | MessageState::Held) {
            record.position = None;
        }
        Reply::Json(200, json!({"revision": revision}))
    }

    fn log(&self) -> Value {
        let accepted: Vec<Value> = self
            .messages
            .iter()
            .filter(|stored| !stored.unseen)
            .map(|stored| {
                json!({
                    "workspace": stored.workspace,
                    "session": stored.session,
                    "messageId": stored.record.message_id,
                    "text": stored.record.input.text,
                    "attachments": stored.record.input.attachments.iter().map(|asset: &Asset| asset.original_name.clone()).collect::<Vec<_>>(),
                    "settings": stored.record.input.run_selection.as_ref().map(|settings: &RunSelection| json!(settings)),
                    "intent": stored.intent,
                    "state": stored.record.state,
                    "attempt": stored.record.attempt,
                })
            })
            .collect();
        let cancelled_unseen: Vec<&str> = self
            .messages
            .iter()
            .filter(|stored| stored.unseen)
            .map(|stored| stored.record.message_id.as_str())
            .collect();
        json!({
            "accepted": accepted,
            "cancelledUnseen": cancelled_unseen,
            "requests": self.requests,
            "uploads": self.uploads,
            "violations": self.violations,
        })
    }

    fn handle(&mut self, method: &str, target: &str, body: &[u8]) -> Outcome {
        let (path, query) = target.split_once('?').unwrap_or((target, ""));
        let query: BTreeMap<String, String> = query
            .split('&')
            .filter_map(|pair| pair.split_once('='))
            .map(|(key, value)| (key.to_owned(), value.replace("%2C", ",")))
            .collect();
        let parts: Vec<&str> = path.trim_matches('/').split('/').collect();
        let plain = |reply| Outcome {
            reply,
            delay_ms: 0,
            answers: None,
        };
        let parsed = || serde_json::from_slice::<Value>(body).unwrap_or(Value::Null);
        match (method, parts.as_slice()) {
            ("POST", ["__fake", "script"]) => {
                #[derive(Deserialize)]
                struct Script {
                    rules: Vec<Rule>,
                }
                match serde_json::from_slice::<Script>(body) {
                    Ok(script) => {
                        self.rules = script.rules;
                        self.matched.clear();
                        plain(Reply::Json(200, json!({"rules": self.rules.len()})))
                    }
                    Err(error) => plain(Reply::Json(400, json!({"error": error.to_string()}))),
                }
            }
            ("POST", ["__fake", "reset"]) => {
                *self = State::default();
                plain(Reply::Json(200, json!({})))
            }
            ("POST", ["__fake", "advance"]) => {
                let reply = self.advance(&parsed());
                plain(reply)
            }
            ("GET", ["__fake", "log"]) => plain(Reply::Json(200, self.log())),
            ("PUT" | "POST", ["uploads", name]) => {
                let fault = self.fault_for("upload", Some(*name), None);
                self.requests
                    .push(json!({"route":"upload","name":name,"bytes":body.len()}));
                let taken = !matches!(
                    fault,
                    Some(
                        Fault::Drop
                            | Fault::Status { .. }
                            | Fault::Bare404
                            | Fault::Garbage
                            | Fault::Refuse { .. }
                    )
                );
                let reply = if taken {
                    let count = self.uploads.entry((*name).to_owned()).or_default();
                    *count += 1;
                    Reply::Json(
                        200,
                        json!(Asset {
                            asset_id: format!("asset-{name}"),
                            mime_type: zuse_protocol::cloud_assets::mime_for_name(name).to_owned(),
                            original_name: (*name).to_owned(),
                            size_bytes: body.len(),
                            sha256: String::new(),
                        }),
                    )
                } else {
                    Reply::Nothing
                };
                self.finish(fault, reply, None)
            }
            (
                "POST",
                [
                    "v1",
                    "cloud",
                    "workspaces",
                    workspace,
                    "conversations",
                    session,
                    "messages",
                ],
            ) => {
                let bytes = String::from_utf8_lossy(body).into_owned();
                let Ok(submit) = serde_json::from_slice::<Submit>(body) else {
                    self.requests
                        .push(json!({"route":"submit","unreadable":bytes}));
                    return plain(refusal(RefusalReason::Invalid, "cloud_task_input_invalid"));
                };
                let conversation = ((*workspace).to_owned(), (*session).to_owned());
                if let Some(waiting) = self.unanswered.get(&conversation)
                    && *waiting != submit.message_id
                {
                    self.violations.push(format!(
                        "order: {} was sent before {waiting} had an answer",
                        submit.message_id
                    ));
                }
                self.unanswered
                    .insert(conversation.clone(), submit.message_id.clone());
                let fault = self.fault_for("submit", Some(&submit.content.text), None);
                self.requests.push(json!({"route":"submit","workspace":workspace,"session":session,"messageId":submit.message_id,"body":bytes,"fault":fault}));
                let hold = match &fault {
                    Some(Fault::Hold { reason }) => Some(reason.as_str()),
                    _ => None,
                };
                let takes = Self::takes(&fault);
                let mut reply = Reply::Nothing;
                for _ in 0..takes {
                    reply = self.apply_submit(workspace, session, &submit, &bytes, hold);
                }
                self.finish(fault, reply, Some((conversation, submit.message_id)))
            }
            (
                "POST",
                [
                    "v1",
                    "cloud",
                    "workspaces",
                    workspace,
                    "conversations",
                    session,
                    "messages",
                    id,
                    "act",
                ],
            ) => {
                let Ok(act) = serde_json::from_slice::<Act>(body) else {
                    return plain(refusal(RefusalReason::Invalid, "cloud_task_input_invalid"));
                };
                let verb = json!(act.verb)["verb"].as_str().unwrap_or("").to_owned();
                let text = self
                    .find(workspace, session, id)
                    .map(|stored| stored.record.input.text.clone());
                let fault = self.fault_for("act", text.as_deref(), Some(&verb));
                self.requests.push(json!({"route":"act","workspace":workspace,"session":session,"messageId":id,"verb":verb,"fault":fault}));
                let mut reply = Reply::Nothing;
                for _ in 0..Self::takes(&fault) {
                    reply = self.apply_act(workspace, session, id, &act);
                }
                let conversation = ((*workspace).to_owned(), (*session).to_owned());
                self.finish(fault, reply, Some((conversation, (*id).to_owned())))
            }
            (
                "GET",
                [
                    "v1",
                    "cloud",
                    "workspaces",
                    workspace,
                    "conversations",
                    session,
                    "messages",
                ],
            ) => {
                let fault = self.fault_for("read", None, None);
                self.requests
                    .push(json!({"route":"read","workspace":workspace,"session":session,"query":query,"fault":fault}));
                let reply = self.read(workspace, session, &query);
                self.finish(fault, reply, None)
            }
            _ => plain(Reply::Raw(404, "")),
        }
    }
    /// How many times a request under this fault is taken.
    fn takes(fault: &Option<Fault>) -> usize {
        match fault {
            None
            | Some(Fault::ApplyThenDrop)
            | Some(Fault::Delay { .. })
            | Some(Fault::Hold { .. }) => 1,
            Some(Fault::Duplicate) => 2,
            Some(_) => 0,
        }
    }
    fn finish(
        &mut self,
        fault: Option<Fault>,
        taken: Reply,
        answers: Option<((String, String), String)>,
    ) -> Outcome {
        let (reply, delay_ms, answered) = match fault {
            None | Some(Fault::Duplicate | Fault::Hold { .. }) => (taken, 0, true),
            Some(Fault::Delay { ms }) => (taken, ms, true),
            Some(Fault::ApplyThenDrop | Fault::Drop) => (Reply::Nothing, 0, false),
            Some(Fault::Status { status }) => (
                Reply::Json(status, json!({"error":"unavailable"})),
                0,
                false,
            ),
            Some(Fault::Bare404) => (Reply::Raw(404, ""), 0, false),
            Some(Fault::Garbage) => (Reply::Raw(200, "<html>gateway</html>"), 0, false),
            Some(Fault::Refuse { reason }) => {
                let reason = serde_json::from_value(json!(reason)).unwrap_or(RefusalReason::Other);
                (refusal(reason, "fake_refusal"), 0, true)
            }
        };
        Outcome {
            reply,
            delay_ms,
            answers: answers.filter(|_| answered),
        }
    }
}

// ---------------------------------------------------------------- http

fn serve(stream: TcpStream, state: &Mutex<State>) -> std::io::Result<()> {
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut line = String::new();
    reader.read_line(&mut line)?;
    let mut request = line.split_whitespace();
    let (Some(method), Some(target)) = (request.next(), request.next()) else {
        return Ok(());
    };
    let (method, target) = (method.to_owned(), target.to_owned());
    let mut length = 0usize;
    loop {
        let mut header = String::new();
        if reader.read_line(&mut header)? == 0 || header.trim().is_empty() {
            break;
        }
        if let Some((name, value)) = header.split_once(':')
            && name.eq_ignore_ascii_case("content-length")
        {
            length = value.trim().parse().unwrap_or(0);
        }
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body)?;
    let mut stream = stream;
    const CORS: &str = "Access-Control-Allow-Origin: *\r\nAccess-Control-Allow-Headers: *\r\nAccess-Control-Allow-Methods: GET, POST, PUT, OPTIONS\r\n";
    if method == "OPTIONS" {
        return stream.write_all(
            format!(
                "HTTP/1.1 204 No Content\r\n{CORS}Content-Length: 0\r\nConnection: close\r\n\r\n"
            )
            .as_bytes(),
        );
    }
    let outcome = state
        .lock()
        .expect("fake state")
        .handle(&method, &target, &body);
    if outcome.delay_ms > 0 {
        std::thread::sleep(std::time::Duration::from_millis(outcome.delay_ms));
    }
    let (status, kind, body) = match outcome.reply {
        Reply::Nothing => return stream.shutdown(std::net::Shutdown::Both),
        Reply::Json(status, body) => (status, "application/json", body.to_string()),
        Reply::Raw(status, body) => (status, "text/html", body.to_owned()),
    };
    stream.write_all(
        format!(
            "HTTP/1.1 {status} Fake\r\n{CORS}Content-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .as_bytes(),
    )?;
    stream.flush()?;
    // Only a reply that was written is an answer the sender could have read.
    if let Some((conversation, message)) = outcome.answers {
        let mut state = state.lock().expect("fake state");
        if state.unanswered.get(&conversation) == Some(&message) {
            state.unanswered.remove(&conversation);
        }
    }
    Ok(())
}

fn listen(port: u16) -> std::io::Result<(u16, std::thread::JoinHandle<()>)> {
    let listener = TcpListener::bind(("127.0.0.1", port))?;
    let port = listener.local_addr()?.port();
    let state = Arc::new(Mutex::new(State::default()));
    let accept = std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let state = state.clone();
            std::thread::spawn(move || {
                let _ = serve(stream, &state);
            });
        }
    });
    Ok((port, accept))
}

fn main() -> std::io::Result<()> {
    let mut args = std::env::args().skip(1);
    let mut port = 0;
    while let Some(arg) = args.next() {
        if arg == "--port" {
            port = args.next().and_then(|port| port.parse().ok()).unwrap_or(0);
        }
    }
    let (port, accept) = listen(port)?;
    println!("listening http://127.0.0.1:{port}");
    std::io::stdout().flush()?;
    let _ = accept.join();
    Ok(())
}

// ---------------------------------------------------------------- scenarios

/// One sender-suite scenario file. Drivers read the same shape.
#[cfg(test)]
#[allow(dead_code)]
mod scenario {
    use super::Rule;
    use serde::Deserialize;
    use std::collections::BTreeMap;

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    pub struct Scenario {
        pub name: String,
        pub about: String,
        pub invariants: Vec<String>,
        #[serde(default)]
        pub kill_at_each_step: bool,
        pub timing: Timing,
        #[serde(default)]
        pub server: Vec<Rule>,
        pub client: Vec<Step>,
        pub expect: Expect,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    pub struct Timing {
        pub attempt_ms: u64,
        pub backoff_ms: Vec<u64>,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    pub struct File {
        pub name: String,
        pub bytes: usize,
    }
    #[derive(Deserialize)]
    #[serde(
        tag = "step",
        rename_all = "kebab-case",
        rename_all_fields = "camelCase",
        deny_unknown_fields
    )]
    pub enum Step {
        Send {
            label: String,
            text: String,
            #[serde(default)]
            workspace: Option<String>,
            #[serde(default)]
            session: Option<String>,
            #[serde(default)]
            files: Vec<File>,
            #[serde(default)]
            intent: Option<String>,
        },
        Act {
            label: String,
            verb: String,
            #[serde(default)]
            text: Option<String>,
            #[serde(default)]
            to_index: Option<usize>,
            #[serde(default)]
            stale: bool,
            #[serde(default)]
            discard: bool,
        },
        SendDraft {
            label: String,
            of: String,
            text: String,
        },
        Kill,
        Restart,
        Offline,
        Online,
        OpenWorkspace {
            workspace: String,
        },
        Settle,
        WaitRequests {
            route: String,
            count: usize,
        },
        Advance {
            label: String,
            state: String,
        },
        Script {
            server: Vec<Rule>,
        },
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    pub struct Expect {
        pub accepted: Vec<String>,
        #[serde(default)]
        pub cancelled_unseen: Vec<String>,
        #[serde(default)]
        pub states: BTreeMap<String, String>,
        pub client: BTreeMap<String, String>,
        #[serde(default)]
        pub uploads: BTreeMap<String, u64>,
        #[serde(default)]
        pub uploads_at_most: BTreeMap<String, u64>,
        #[serde(default)]
        pub requests_at_least: BTreeMap<String, usize>,
        #[serde(default)]
        pub requests_exactly: BTreeMap<String, usize>,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(port: u16, method: &str, path: &str, body: &str) -> Option<(u16, Value)> {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        write!(
            stream,
            "{method} {path} HTTP/1.1\r\nHost: fake\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
        let mut reply = String::new();
        stream.read_to_string(&mut reply).ok()?;
        let (head, body) = reply.split_once("\r\n\r\n")?;
        let status = head.split_whitespace().nth(1)?.parse().ok()?;
        Some((status, serde_json::from_str(body).unwrap_or(Value::Null)))
    }
    const BASE: &str = "/v1/cloud/workspaces/ws-1/conversations/s-1/messages";
    fn submit(id: &str, text: &str) -> String {
        json!({"messageId":id,"content":{"text":text},"intent":"run"}).to_string()
    }
    fn script(port: u16, rules: Value) {
        let reply = call(
            port,
            "POST",
            "/__fake/script",
            &json!({"rules":rules}).to_string(),
        );
        assert_eq!(reply.unwrap().0, 200);
    }
    fn log(port: u16) -> Value {
        call(port, "GET", "/__fake/log", "").unwrap().1
    }

    #[test]
    fn a_repeat_is_the_same_message_whatever_was_lost_or_sent_twice() {
        let (port, _) = listen(0).unwrap();
        script(
            port,
            json!([
                {"on":{"route":"submit","text":"One"},"nth":[1],"do":"apply-then-drop"},
                {"on":{"route":"submit","text":"One"},"nth":[2],"do":"status","status":503},
                {"on":{"route":"submit","text":"One"},"nth":[3],"do":"bare-404"},
                {"on":{"route":"submit","text":"One"},"nth":[4],"do":"duplicate"},
                {"on":{"route":"submit","text":"Two"},"nth":[1],"do":"drop"},
                {"on":{"route":"submit","text":"Three"},"do":"refuse","reason":"file-missing"}
            ]),
        );
        let one = submit("m1", "One");
        assert_eq!(call(port, "POST", BASE, &one), None);
        assert_eq!(call(port, "POST", BASE, &one).unwrap().0, 503);
        let bare = call(port, "POST", BASE, &one).unwrap();
        assert_eq!(bare, (404, Value::Null));
        let (status, receipt) = call(port, "POST", BASE, &one).unwrap();
        assert_eq!((status, &receipt["state"]), (200, &json!("accepted")));
        assert_eq!(call(port, "POST", BASE, &one).unwrap().1, receipt);
        assert_eq!(call(port, "POST", BASE, &submit("m2", "Two")), None);
        // Another conversation is not held up by this one's unanswered message.
        let other = BASE.replace("s-1", "s-2");
        let (status, refused) = call(port, "POST", &other, &submit("m3", "Three")).unwrap();
        assert_eq!((status, &refused["reason"]), (409, &json!("file-missing")));
        let log = log(port);
        assert_eq!(log["accepted"].as_array().unwrap().len(), 1);
        assert_eq!(log["accepted"][0]["messageId"], "m1");
        // m2 was sent only after m1's receipt, so the order held.
        assert_eq!(log["violations"], json!([]));
        assert_eq!(log["requests"].as_array().unwrap().len(), 7);
    }

    #[test]
    fn it_notices_a_sender_that_breaks_order_or_changes_its_bytes() {
        let (port, _) = listen(0).unwrap();
        script(
            port,
            json!([{"on":{"route":"submit","text":"One"},"nth":[1],"do":"apply-then-drop"}]),
        );
        assert_eq!(call(port, "POST", BASE, &submit("m1", "One")), None);
        call(port, "POST", BASE, &submit("m2", "Two")).unwrap();
        let other = json!({"messageId":"m1","content":{"text":"One"},"intent":"queue"});
        let (_, receipt) = call(port, "POST", BASE, &other.to_string()).unwrap();
        assert_eq!(receipt["state"], "accepted");
        let violations = log(port)["violations"].clone();
        assert_eq!(violations.as_array().unwrap().len(), 2, "{violations}");
        assert!(violations[0].as_str().unwrap().starts_with("order: m2"));
        assert!(violations[1].as_str().unwrap().starts_with("bytes: m1"));
    }

    #[test]
    fn a_cancel_is_always_a_receipt_and_a_cancelled_id_never_runs() {
        let (port, _) = listen(0).unwrap();
        let act = |id: &str, body: Value| {
            call(port, "POST", &format!("{BASE}/{id}/act"), &body.to_string()).unwrap()
        };
        // Before its submit arrived.
        let (status, early) = act("m1", json!({"verb":"cancel"}));
        assert_eq!((status, &early["state"]), (200, &json!("cancelled")));
        let late = call(port, "POST", BASE, &submit("m1", "One")).unwrap().1;
        assert_eq!(late["state"], "cancelled");
        // Waiting.
        call(port, "POST", BASE, &submit("m2", "Two")).unwrap();
        assert_eq!(act("m2", json!({"verb":"cancel"})).1["state"], "cancelled");
        assert_eq!(act("m2", json!({"verb":"cancel"})).1["state"], "cancelled");
        // Started: the record stands.
        call(port, "POST", BASE, &submit("m3", "Three")).unwrap();
        let advance =
            json!({"workspace":"ws-1","session":"s-1","messageId":"m3","state":"started"});
        call(port, "POST", "/__fake/advance", &advance.to_string()).unwrap();
        assert_eq!(act("m3", json!({"verb":"cancel"})).1["state"], "started");
        // Other acts on a message nobody has are refused, for good.
        let (status, refused) = act("m9", json!({"verb":"retry"}));
        assert_eq!(
            (status, &refused["reason"]),
            (409, &json!("message-changed"))
        );
        let log = log(port);
        assert_eq!(log["cancelledUnseen"], json!(["m1"]));
        let states: Vec<&str> = log["accepted"]
            .as_array()
            .unwrap()
            .iter()
            .map(|message| message["state"].as_str().unwrap())
            .collect();
        assert_eq!(states, ["cancelled", "started"]);
    }

    #[test]
    fn a_read_since_a_revision_is_what_changed_in_pages() {
        let (port, _) = listen(0).unwrap();
        for index in 0..5 {
            let id = format!("m{index}");
            call(port, "POST", BASE, &submit(&id, &id)).unwrap();
        }
        let first = call(port, "GET", BASE, "").unwrap().1;
        assert_eq!(first["records"].as_array().unwrap().len(), 5);
        assert_eq!(
            (&first["revision"], &first["more"]),
            (&json!(5), &json!(false))
        );
        let page = call(port, "GET", &format!("{BASE}?since=1&limit=2"), "")
            .unwrap()
            .1;
        assert_eq!(page["more"], true);
        assert_eq!(page["revision"], 3);
        let rest = call(port, "GET", &format!("{BASE}?since=3"), "").unwrap().1;
        assert_eq!(rest["records"].as_array().unwrap().len(), 2);
        assert_eq!(rest["more"], false);
        let named = call(port, "GET", &format!("{BASE}?ids=m0,m4"), "")
            .unwrap()
            .1;
        assert_eq!(named["records"].as_array().unwrap().len(), 2);
        // An edit with the revision the person saw, and again after it took.
        let edit = json!({"verb":"edit","content":{"text":"Changed"},"revision":5});
        let path = format!("{BASE}/m4/act");
        let (_, taken) = call(port, "POST", &path, &edit.to_string()).unwrap();
        assert_eq!(taken["revision"], 6);
        let (status, again) = call(port, "POST", &path, &edit.to_string()).unwrap();
        assert_eq!((status, &again["revision"]), (200, &json!(6)));
        let stale = json!({"verb":"edit","content":{"text":"Other"},"revision":5});
        let (status, refused) = call(port, "POST", &path, &stale.to_string()).unwrap();
        assert_eq!(
            (status, &refused["reason"]),
            (409, &json!("message-changed"))
        );
    }

    #[test]
    fn every_scenario_reads_and_names_what_it_proves() {
        let directory = format!(
            "{}/fixtures/messages/sender-suite",
            env!("CARGO_MANIFEST_DIR")
        );
        let mut seen = 0;
        for entry in std::fs::read_dir(directory).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            let text = std::fs::read_to_string(&path).unwrap();
            let read: scenario::Scenario = serde_json::from_str(&text)
                .unwrap_or_else(|error| panic!("{}: {error}", path.display()));
            assert_eq!(
                Some(read.name.as_str()),
                path.file_stem().and_then(|stem| stem.to_str())
            );
            assert!(!read.about.is_empty() && !read.invariants.is_empty());
            assert!(read.timing.attempt_ms > 0 && !read.timing.backoff_ms.is_empty());
            let labels: Vec<&str> = read
                .client
                .iter()
                .filter_map(|step| match step {
                    scenario::Step::Send { label, .. }
                    | scenario::Step::SendDraft { label, .. } => Some(label.as_str()),
                    _ => None,
                })
                .collect();
            for label in read
                .expect
                .accepted
                .iter()
                .chain(&read.expect.cancelled_unseen)
                .chain(read.expect.client.keys())
                .chain(read.expect.states.keys())
            {
                assert!(labels.contains(&label.as_str()), "{}: {label}", read.name);
            }
            // I2: a record or a draft, never both, never neither.
            for (label, end) in &read.expect.client {
                assert!(
                    matches!(end.as_str(), "record" | "draft" | "discarded" | "sending"),
                    "{}: {end}",
                    read.name
                );
                let cancelled =
                    read.expect.states.get(label).map(String::as_str) == Some("cancelled");
                let stands = read.expect.accepted.contains(label) && !cancelled;
                match end.as_str() {
                    "record" => assert!(stands, "{}: {label}", read.name),
                    "draft" | "discarded" => assert!(!stands, "{}: {label}", read.name),
                    _ => {}
                }
            }
            assert_eq!(read.expect.client.len(), labels.len(), "{}", read.name);
            seen += 1;
        }
        assert!(seen >= 15, "{seen} scenarios");
    }
}
