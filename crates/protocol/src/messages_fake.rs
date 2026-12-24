//! The fake of the three message routes that the sender suite runs against
//! (`fixtures/messages/sender-suite/README.md`), callable with no socket. It
//! keeps messages the way the contract says a server does and misbehaves only
//! as scripted. The `fake-messages` binary serves the same thing over HTTP.
use crate::cloud_assets::Asset;
use crate::cloud_task_commands::RunSelection;
use crate::messages::{
    Act, Content, MAX_READ, MessageRecord, MessageState, RECENT_FINISHED, Receipt, Records,
    Refusal, RefusalReason, SettingsView, Submit, Verb,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::Mutex;

/// One fake server. Every caller of [`Fake::request`] sees the same messages.
#[derive(Default)]
pub struct Fake(Mutex<State>);

/// What the fake does with one request.
pub struct Outcome {
    /// The status and body to answer with; `None` closes the connection
    /// without an answer.
    pub reply: Option<(u16, String)>,
    /// Whether the body is JSON.
    pub json: bool,
    /// How long to wait before answering.
    pub delay_ms: u64,
    /// The conversation and message a delivered reply answers.
    answers: Option<((String, String), String)>,
}

impl Fake {
    pub fn new() -> Self {
        Self::default()
    }
    /// Takes one request. The caller waits `delay_ms`, delivers `reply`, and
    /// then says so with [`Fake::written`].
    pub fn request(&self, method: &str, target: &str, body: &[u8]) -> Outcome {
        let taken = self
            .0
            .lock()
            .expect("fake state")
            .handle(method, target, body);
        let (reply, json) = match taken.reply {
            Reply::Nothing => (None, false),
            Reply::Json(status, body) => (Some((status, body.to_string())), true),
            Reply::Raw(status, body) => (Some((status, body.to_owned())), false),
        };
        Outcome {
            reply,
            json,
            delay_ms: taken.delay_ms,
            answers: taken.answers,
        }
    }
    /// The reply of `outcome` reached its sender: only a reply that was
    /// written is an answer the sender could have read.
    pub fn written(&self, outcome: &Outcome) {
        let Some((conversation, message)) = &outcome.answers else {
            return;
        };
        let mut state = self.0.lock().expect("fake state");
        if state.unanswered.get(conversation) == Some(message) {
            state.unanswered.remove(conversation);
        }
    }
}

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
    /// Take a submit into the running turn without adopting the settings it
    /// names, for this reason: its receipt and record say `settingsKept`,
    /// and the conversation's settings stay what they were.
    KeepSettings { reason: String },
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
struct Taken {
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
                settings_kept: stored.record.settings_kept.clone(),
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
            origin: Some(crate::messages::origin::APP.to_owned()),
            intent: Default::default(),
            settings_kept: None,
        }
    }

    fn apply_submit(
        &mut self,
        workspace: &str,
        session: &str,
        submit: &Submit,
        bytes: &str,
        hold: Option<&str>,
        kept: Option<&str>,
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
        let settings = submit.settings.clone().filter(|_| kept.is_none());
        record.input = submit.content.clone().into_input(settings.clone());
        record.settings_kept = kept.map(str::to_owned);
        if let Some(reason) = hold {
            record.state = MessageState::Held;
            record.held_reason = Some(reason.to_owned());
        }
        if let Some(settings) = &settings {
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
                paused: None,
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

    fn handle(&mut self, method: &str, target: &str, body: &[u8]) -> Taken {
        let (path, query) = target.split_once('?').unwrap_or((target, ""));
        let query: BTreeMap<String, String> = query
            .split('&')
            .filter_map(|pair| pair.split_once('='))
            .map(|(key, value)| (key.to_owned(), value.replace("%2C", ",")))
            .collect();
        let parts: Vec<&str> = path.trim_matches('/').split('/').collect();
        let plain = |reply| Taken {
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
                            mime_type: crate::cloud_assets::mime_for_name(name).to_owned(),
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
                let kept = match &fault {
                    Some(Fault::KeepSettings { reason }) => Some(reason.as_str()),
                    _ => None,
                };
                let takes = Self::takes(&fault);
                let mut reply = Reply::Nothing;
                for _ in 0..takes {
                    reply = self.apply_submit(workspace, session, &submit, &bytes, hold, kept);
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
            | Some(Fault::Hold { .. })
            | Some(Fault::KeepSettings { .. }) => 1,
            Some(Fault::Duplicate) => 2,
            Some(_) => 0,
        }
    }
    fn finish(
        &mut self,
        fault: Option<Fault>,
        taken: Reply,
        answers: Option<((String, String), String)>,
    ) -> Taken {
        let (reply, delay_ms, answered) = match fault {
            None | Some(Fault::Duplicate | Fault::Hold { .. } | Fault::KeepSettings { .. }) => {
                (taken, 0, true)
            }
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
        Taken {
            reply,
            delay_ms,
            answers: answers.filter(|_| answered),
        }
    }
}
