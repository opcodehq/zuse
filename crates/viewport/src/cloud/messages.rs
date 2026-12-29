//! A cloud conversation's messages, over the three message calls
//! ([`zuse_protocol::messages`]).
//!
//! ```text
//! Send     saved in the draft journal with its bytes ─▶ SubmitMessage, the
//!          same bytes until a receipt (it is a record now) or a refusal (it
//!          is a draft again); a view loaded again goes on from the journal
//! Take     a message with no answer yet: a cancel goes in its place, and a
//! back     receipt that says cancelled returns the draft once
//! Queue    ActOnMessage with the revision on screen: edit, move,
//!          join-turn, cancel; retry and dismiss for one that ended badly
//! Read     ReadMessages since the last revision ─▶ the queue list (what the
//!          server placed to wait), the messages the transcript does not
//!          hold yet, the activity line, whether the queue is paused, and
//!          why a message about to run is held when that needs a person;
//!          a refused read is said until one succeeds
//! ```
//!
//! Any reply that is neither a receipt nor a refusal is no answer: the same
//! call goes again. One message of a conversation is in flight at a time.
use super::*;
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use zuse_message_trace::code::{self, Class};
use zuse_protocol::cloud_assets::Asset;
use zuse_protocol::cloud_task_commands::RunSelection;
use zuse_protocol::failure_class::FailureClass;
use zuse_protocol::messages::{
    self as wire, Act, Content, Intent, MessageRecord, MessageState, Receipt, Records, Refusal,
    RefusalReason, Verb, held,
};
use zuse_protocol::presentation::QueueAction;

/// The clock of everything here: resend delays, attempt timeouts, the poll.
pub(crate) const TICK: std::time::Duration = std::time::Duration::from_millis(500);
/// An attempt without a reply is given up after 20 s and sent again.
const ATTEMPT_TICKS: u32 = 40;
/// While a record is on its way the records are read: 2 s after anything
/// changed, then less often, up to every 15 s.
const POLL_TICKS: u32 = 4;
const POLL_MAX_TICKS: u32 = 30;
use zuse_protocol::cloud_assets::REF_PREFIX as ASSET_PREFIX;

/// Ticks before the next attempt: 0.5 s, doubling to 5 s.
fn backoff(tries: u32) -> u32 {
    match tries {
        0 | 1 => 1,
        2 => 2,
        3 => 4,
        4 => 8,
        _ => 10,
    }
}

/// One call whose bytes never change between attempts.
struct Call {
    method: &'static str,
    params: Value,
    request: Option<u64>,
    age: u32,
    wait: u32,
    tries: u32,
}
impl Call {
    fn new(method: &'static str, params: Value) -> Self {
        Self {
            method,
            params,
            request: None,
            age: 0,
            wait: 0,
            tries: 0,
        }
    }
    fn no_answer(&mut self) {
        self.request = None;
        self.age = 0;
        self.tries += 1;
        self.wait = backoff(self.tries);
    }
}
/// The person took the message back before it had an answer.
struct Cancel {
    call: Call,
    /// Removed: no draft is kept of it.
    discard: bool,
}
/// A message between its saved row and the server's answer.
struct Sending {
    call: Call,
    session: String,
    draft: Draft,
    submit: wire::Submit,
    at: i64,
    /// Something of it left this device, or may have before a reload: from
    /// then on only the server can say whether it runs.
    attempted: bool,
    cancel: Option<Cancel>,
}
impl Sending {
    /// The call that goes on: the cancel, once the person took it back.
    fn live(&mut self) -> &mut Call {
        match &mut self.cancel {
            Some(cancel) => &mut cancel.call,
            None => &mut self.call,
        }
    }
    fn has(&self, request: u64) -> bool {
        let cancel = self.cancel.as_ref().and_then(|cancel| cancel.call.request);
        self.call.request == Some(request) || cancel == Some(request)
    }
}
fn cancel_params(session: &str, message: &str) -> Value {
    json!({"sessionId":session,"messageId":message,"act":Act { verb: Verb::Cancel, revision: None }})
}
/// What an answered act still has to do here.
#[derive(PartialEq)]
enum Then {
    Nothing,
    /// It saved the queued message open in the composer.
    CloseEdit,
    /// It took back a message about to run: cancelled, this is its draft.
    ReturnDraft(Box<Draft>),
}
struct Acting {
    call: Call,
    session: String,
    then: Then,
}
#[derive(Default)]
pub(crate) struct State {
    sending: Vec<Sending>,
    acting: Vec<Acting>,
    /// The conversation the records are of.
    session: Option<String>,
    records: Vec<MessageRecord>,
    revision: Option<i64>,
    /// What the conversation runs with, as the last read said.
    settings: Option<RunSelection>,
    /// The messages that ran on those instead of what they named.
    settings_kept: std::collections::HashSet<String>,
    /// What such a message sent from here named, until a read says what the
    /// conversation kept: the picker then shows that.
    not_adopted: Option<RunSelection>,
    read: Option<u64>,
    read_age: u32,
    /// Something changed while a read was in flight, or it said `more`.
    read_again: bool,
    /// The last read had no answer.
    read_failed: bool,
    /// The server refused the last answered read: what to say about it.
    read_refused: Option<String>,
    poll: u32,
    /// Ticks between two polls; grows while nothing changes.
    poll_every: u32,
    /// Messages shown from here because the transcript does not hold them.
    overlay: std::collections::HashSet<String>,
    ticker: Option<Task<()>>,
}

pub(crate) fn is_message_call(method: &str) -> bool {
    matches!(
        method,
        methods::SUBMIT_MESSAGE | methods::ACT_ON_MESSAGE | methods::READ_MESSAGES
    )
}

fn now_ms() -> i64 {
    web_time::SystemTime::now()
        .duration_since(web_time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as i64)
        .unwrap_or_default()
}

/// A running agent reads new text mid-turn; files and changed settings wait
/// for the next turn. An Intern is always steered: whatever the message
/// carries joins the running turn, and changed settings apply from the next.
pub(crate) fn intent(busy: bool, files: bool, changed: bool, intern: bool) -> Intent {
    if !busy {
        Intent::Run
    } else if !intern && (files || changed) {
        Intent::Queue
    } else {
        Intent::JoinTurn
    }
}

fn asset_ref(asset: &Asset) -> Option<String> {
    let bytes = serde_json::to_vec(asset).ok()?;
    (bytes.len() <= 3072).then(|| {
        format!(
            "{ASSET_PREFIX}{}/{}",
            URL_SAFE_NO_PAD.encode(bytes),
            asset.original_name.replace(['/', '\\'], "_")
        )
    })
}
fn asset_of(path: &str) -> Option<Asset> {
    let encoded = path.strip_prefix(ASSET_PREFIX)?.split('/').next()?;
    serde_json::from_slice(&URL_SAFE_NO_PAD.decode(encoded).ok()?).ok()
}
/// What the composer holds, as the contract's content: a file the server
/// holds by its asset, a file on the computer by its path there.
pub(crate) fn content(text: &str, attachments: &[Value]) -> Result<Content, &'static str> {
    let mut content = Content::text(text);
    for file in attachments {
        let path = file["path"].as_str().unwrap_or_default();
        if path.starts_with(ASSET_PREFIX) {
            content.attachments.push(
                asset_of(path).ok_or("A file of this message is unreadable. Attach it again.")?,
            );
        } else if path.starts_with('/') {
            content.computer_files.push(path.to_owned());
        } else {
            return Err("Upload this attachment to the selected cloud computer first.");
        }
    }
    Ok(content)
}
/// The files of a record, as the composer and the queue list name them.
fn file_paths(record: &MessageRecord) -> Vec<String> {
    record
        .input
        .attachments
        .iter()
        .filter_map(asset_ref)
        .chain(record.input.computer_files.iter().cloned())
        .collect()
}
fn on_its_way(record: &MessageRecord) -> bool {
    matches!(
        record.state,
        MessageState::Accepted
            | MessageState::Held
            | MessageState::Delivered
            | MessageState::Started
    )
}
/// It failed or was interrupted, and somebody is still asked about it or
/// only its record has what the person wrote.
fn ended_badly(record: &MessageRecord) -> bool {
    matches!(
        record.state,
        MessageState::Failed | MessageState::Interrupted
    ) && !record.settled()
        && !record.internal()
}
/// Why it ended, in the desktop's words. Retry is only named where the
/// server takes one.
fn ended_words(record: &MessageRecord) -> (&'static str, &'static str) {
    let class = record
        .outcome_code
        .as_ref()
        .and_then(|code| serde_json::from_value::<FailureClass>(json!(code)).ok());
    let (ran, retry) = (record.started_at.is_some(), record.can_retry);
    match class.and_then(|class| class.wording()) {
        Some(known) if retry || !known.next.contains("Retry") => (known.title, known.next),
        Some(known) => (known.title, "Send it as a new message."),
        None if ran && retry => (
            "The turn failed",
            "It started and then stopped. Retry to run it again.",
        ),
        None if ran => (
            "The turn failed",
            "It started and then stopped. Send it as a new message.",
        ),
        None if retry => (
            "Message didn't go through",
            "The computer couldn't run it. Retry to send it again.",
        ),
        None if record.state == MessageState::Interrupted => (
            "Couldn't confirm this message",
            "It may have run. Check its reply.",
        ),
        None => (
            "Message didn't go through",
            "The computer couldn't run it. Send it as a new message.",
        ),
    }
}
/// What is said under a message that ended and that only its record holds.
pub(crate) struct Unrun {
    pub(crate) title: &'static str,
    /// What to do, the server's word and the message's reference.
    pub(crate) next: String,
    pub(crate) can_retry: bool,
    pub(crate) can_dismiss: bool,
}
/// Whether the agent's turn for `message` has ended in the transcript: the
/// newest assistant entry after it is complete or aborted.
fn turn_ended(messages: &[SessionMessageEntry], message: &str) -> bool {
    use zuse_model::{MessageRole, MessageStatus};
    let Some(start) = messages.iter().position(|entry| entry.id == message) else {
        return false;
    };
    messages[start + 1..]
        .iter()
        .rev()
        .find(|entry| entry.role == MessageRole::Assistant)
        .is_some_and(|entry| {
            matches!(
                entry.status,
                Some(MessageStatus::Complete | MessageStatus::Aborted)
            )
        })
}
/// Placed to wait for the running turn or an earlier message: a row of the
/// queue list. A held message the server placed to run is about to run, also
/// while it waits for its computer, and is never a queue row.
fn queued(record: &MessageRecord) -> bool {
    record.state == MessageState::Held && record.intent == Intent::Queue
}
/// The queue in the order it is sent, as the server counts it: also what
/// nobody wrote ([`MessageRecord::internal`]), which is never listed.
fn waiting(records: &[MessageRecord]) -> Vec<&MessageRecord> {
    let mut waiting: Vec<_> = records.iter().filter(|record| queued(record)).collect();
    waiting.sort_by_key(|record| (record.position.unwrap_or(i64::MAX), record.accepted_at));
    waiting
}
/// Whether a held message goes on without anybody doing anything about it:
/// the reasons the shared code table classes as waiting, and the two the
/// queue itself shows. Every other reason, also a word this app has never
/// heard of, is said to the person.
pub(crate) fn clears_by_itself(reason: Option<&str>) -> bool {
    reason.is_none_or(|reason| {
        matches!(reason, held::BEING_EDITED | held::PAUSED_BY_PERSON)
            || code::lookup(reason).is_some_and(|listed| listed.class == Class::Waiting)
    })
}
/// The message the activity line is about: the newest one that runs, else
/// the newest the computer is about to get, else the newest held for
/// something that clears by itself.
fn current<'a>(
    records: &'a [MessageRecord],
    messages: &[SessionMessageEntry],
) -> Option<&'a MessageRecord> {
    use MessageState::{Accepted, Delivered, Held, Started};
    let eligible = |record: &&MessageRecord| {
        let id = record.message_id.as_str();
        !queued(record)
            && !turn_ended(messages, id)
            && (record.state == Started
                || !crate::cloud::preparation::response_started(messages, id))
            && (record.state != Held || clears_by_itself(record.held_reason.as_deref()))
    };
    let newest = |states: &[MessageState]| {
        records
            .iter()
            .filter(eligible)
            .filter(|record| states.contains(&record.state))
            .max_by_key(|record| record.accepted_at)
    };
    newest(&[Delivered, Started])
        .or_else(|| newest(&[Accepted]))
        .or_else(|| newest(&[Held]))
}
/// What the records say the agent does about the newest message, and whether
/// that is work in progress.
///
/// ```text
/// delivered         Starting agent turn…   (busy)
/// started           Agent working…         (busy)
/// started, waiting  Agent needs your input
/// accepted          Waiting for agent…     (busy)
/// held, to run      Waiting for agent…     (busy), never what its computer
///                   does; nothing when a person is needed: the notice says why
/// held, to wait     nothing: it is a row of the queue list
/// any ended state   nothing: one that ended badly has its own row
/// ```
pub(crate) fn activity(
    records: &[MessageRecord],
    messages: &[SessionMessageEntry],
) -> Option<(&'static str, bool)> {
    use MessageState::{Delivered, Started};
    let record = current(records, messages)?;
    Some(match record.state {
        Delivered => ("Starting agent turn…", true),
        Started if record.waiting_for_person => ("Agent needs your input", false),
        Started => ("Agent working…", true),
        _ => ("Waiting for agent…", true),
    })
}
/// What a queue row says about why it waits, when that is not simply the
/// turn before it: the shared table's words and the server's word.
pub(crate) fn held_label(reason: &str) -> Option<String> {
    if reason == held::BEING_EDITED
        || (clears_by_itself(Some(reason)) && reason != held::PAUSED_BY_PERSON)
    {
        return None;
    }
    let text = code::lookup(reason).map_or("Waiting.", |listed| listed.text);
    Some(if code::valid(reason) {
        format!("{text} ({reason})")
    } else {
        text.to_owned()
    })
}
/// A message about to run that is held for something that does not clear by
/// itself: why, with the server's word and the reference a person can read
/// out. Shown as a notice, never only as a thinking line.
pub(crate) fn held_notice(records: &[MessageRecord]) -> Option<String> {
    let held = records.iter().filter(|record| {
        record.state == MessageState::Held
            && !queued(record)
            && !clears_by_itself(record.held_reason.as_deref())
    });
    let record = held.max_by_key(|record| record.accepted_at)?;
    let (reason, id) = (record.held_reason.as_deref()?, record.message_id.as_str());
    const UNKNOWN: &str = "Your message is waiting, and this app does not know what for";
    Some(match code::lookup(reason) {
        Some(_) => code::user_text(reason, id),
        None if code::valid(reason) => {
            format!(
                "{UNKNOWN}{}",
                zuse_message_trace::reference::suffix(reason, id)
            )
        }
        None => format!("{UNKNOWN}. Reference: {}", zuse_message_trace::ref_of(id)),
    })
}
/// Why the server did not take a message or an act, with its own code.
pub(crate) fn refusal_text(refusal: &Refusal, act: bool) -> String {
    let why = match refusal.reason {
        RefusalReason::Invalid => "It is not valid, or the queue is full.",
        RefusalReason::NotAllowed => "You are not allowed to do this in this conversation.",
        RefusalReason::ConversationUnavailable => {
            "This conversation is no longer available on this computer."
        }
        RefusalReason::ModelNotOffered => "This model is not offered. Choose another model.",
        RefusalReason::AgentNotConnected => "The agent of this model is not connected.",
        RefusalReason::FileMissing => "A file is no longer available. Attach it again.",
        RefusalReason::PlanOrCreditsNeeded => "This workspace needs a plan or credits.",
        RefusalReason::MessageChanged => "The message changed since you saw it.",
        RefusalReason::Other => "The server refused it.",
    };
    if act {
        format!("Not done. {why} ({})", refusal.code)
    } else {
        format!(
            "Not sent. {why} Your draft is back in the composer. ({})",
            refusal.code
        )
    }
}
/// Why a conversation cannot be read: the shared table's words and its code.
/// The server's own code is for the log, and a read, about no message, has
/// no reference.
fn read_refusal_text(refusal: &Refusal) -> String {
    let reason = serde_json::to_value(refusal.reason).unwrap_or_default();
    let reason = reason.as_str().unwrap_or("other");
    let text = code::lookup(reason).map_or("This chat could not be read.", |listed| listed.text);
    format!("{text} ({reason})")
}

impl WorkspaceView {
    /// The drafts of messages still on their way: the journal keeps them.
    pub(crate) fn cloud_sending_drafts(&self) -> impl Iterator<Item = &Draft> {
        self.cloud.messages.sending.iter().map(|row| &row.draft)
    }
    pub(crate) fn cloud_sending(&self, session: &str) -> bool {
        self.cloud
            .messages
            .sending
            .iter()
            .any(|row| row.session == session)
    }
    pub(crate) fn cloud_acting(&self, session: &str) -> bool {
        self.cloud
            .messages
            .acting
            .iter()
            .any(|row| row.session == session)
    }
    /// The open conversation's records have been read at least once.
    pub(crate) fn cloud_records_read(&self) -> bool {
        let messages = &self.cloud.messages;
        messages.session == self.cloud_session()
            && (messages.revision.is_some() || messages.read.is_some())
    }
    fn cloud_session(&self) -> Option<String> {
        self.selected
            .as_ref()
            .and_then(|chat| chat["id"].as_str())
            .map(str::to_owned)
    }
    fn cloud_records_of_selection(&self) -> &[MessageRecord] {
        if self.cloud.messages.session.is_some()
            && self.cloud.messages.session == self.cloud_session()
        {
            &self.cloud.messages.records
        } else {
            &[]
        }
    }
    /// What the records say the agent does about the newest message.
    pub(crate) fn cloud_activity(&self) -> Option<(&'static str, bool)> {
        activity(self.cloud_records_of_selection(), &self.messages)
    }
    /// A turn of this conversation runs, or waits for the person. A held
    /// message is never a running turn.
    pub(crate) fn cloud_turn_running(&self) -> bool {
        current(self.cloud_records_of_selection(), &self.messages)
            .is_some_and(|record| record.state != MessageState::Held)
    }
    /// A message of this conversation has no response on screen yet.
    pub(crate) fn cloud_awaiting_response(&self) -> bool {
        let Some(session) = self.cloud_session() else {
            return false;
        };
        self.cloud_sending(&session)
            || self.cloud_records_of_selection().iter().any(|record| {
                let held = record.state == MessageState::Held;
                !queued(record)
                    && on_its_way(record)
                    && (!held || clears_by_itself(record.held_reason.as_deref()))
                    && !crate::cloud::preparation::response_started(
                        &self.messages,
                        &record.message_id,
                    )
            })
    }
    /// The message of the transcript that ended badly and still says so: its
    /// id, what is said, what to do, and whether the server takes a retry.
    /// One the transcript does not hold says so where it stands
    /// ([`Self::cloud_unrun`]).
    pub(crate) fn cloud_ended_badly(&self) -> Option<(String, (&'static str, &'static str), bool)> {
        self.cloud_records_of_selection()
            .iter()
            .filter(|record| ended_badly(record) && record.notice_open)
            .filter(|record| !self.cloud.messages.overlay.contains(&record.message_id))
            .max_by_key(|record| record.accepted_at)
            .map(|record| {
                let stopped = FailureClass::Stopped.as_str();
                let said = match record.state {
                    // The agent never read it: none of its work was done.
                    _ if record.outcome_code.as_deref() == Some(stopped) => ended_words(record),
                    MessageState::Interrupted => (
                        "Your message was interrupted",
                        "It may have done some of its work. Retry continues it.",
                    ),
                    _ => ("Your message failed", "Retry runs it again."),
                };
                (record.message_id.clone(), said, record.can_retry)
            })
    }
    /// Why `message` ended, when the transcript has no row of it.
    pub(crate) fn cloud_unrun(&self, message: &str) -> Option<Unrun> {
        if !self.cloud.messages.overlay.contains(message) {
            return None;
        }
        let mut records = self.cloud_records_of_selection().iter();
        let record = records.find(|record| record.message_id == message && ended_badly(record))?;
        let (title, next) = ended_words(record);
        let state = match record.state {
            MessageState::Failed => "failed",
            _ => "interrupted",
        };
        let code = record.outcome_code.as_deref().unwrap_or(state);
        let tail = zuse_message_trace::reference::suffix(code, message);
        Some(Unrun {
            title,
            next: format!("{next}{tail}"),
            can_retry: record.can_retry,
            can_dismiss: record.notice_open,
        })
    }
    /// Why a message about to run is held, when that needs a person.
    pub(crate) fn cloud_held_notice(&self) -> Option<String> {
        held_notice(self.cloud_records_of_selection())
    }
    /// What is said under `message` when it ran on the conversation's own
    /// settings, not on those it named.
    pub(crate) fn cloud_settings_kept(&self, message: &str) -> Option<&'static str> {
        let messages = &self.cloud.messages;
        (messages.session == self.cloud_session() && messages.settings_kept.contains(message))
            .then_some(code::SETTINGS_KEPT.text)
    }
    /// Why the server does not let the open conversation be read.
    pub(crate) fn cloud_read_refused(&self) -> Option<String> {
        let messages = &self.cloud.messages;
        messages
            .read_refused
            .clone()
            .filter(|_| messages.session == self.cloud_session())
    }
    /// What a queued message says, for the composer that edits it.
    pub(crate) fn cloud_queued_content(&self, message: &str) -> Option<(String, Vec<Value>)> {
        let record = self
            .cloud_records_of_selection()
            .iter()
            .find(|record| record.message_id == message)?;
        let files = file_paths(record)
            .into_iter()
            .map(|path| {
                let name = asset_of(&path)
                    .map(|asset| asset.original_name)
                    .unwrap_or_else(|| path.rsplit(['/', '\\']).next().unwrap_or(&path).to_owned());
                json!({"path":path,"name":name})
            })
            .collect();
        Some((record.input.text.clone(), files))
    }

    // ------------------------------------------------------------ send

    /// Send what the composer holds to the open cloud conversation.
    pub(crate) fn submit_cloud_message(&mut self, cx: &mut Context<Self>) {
        if !self.cloud_server_commands() {
            self.error = Some(super::commands::READ_ONLY.into());
            cx.notify();
            return;
        }
        if self.uploading > 0 {
            return;
        }
        if self.queue_edit.is_some() {
            self.commit_queue_edit(cx);
            return;
        }
        let text = self.input.read(cx).value(cx);
        if text.trim().is_empty() && self.attachments.is_empty() {
            return;
        }
        let key = self.draft_key();
        if self.send_cloud_message(text, self.attachments.clone(), cx) {
            self.drafts.remove(&key);
            self.input
                .update(cx, |input, cx| input.set_value(String::new(), cx));
            self.attachments.clear();
            // The journal now holds the row alone, not a second copy as the
            // composer's draft.
            self.persist_drafts(cx);
        }
        cx.notify();
    }
    /// Save one message for the open cloud conversation and start sending
    /// it. `false`: nothing was saved, and `error` says why.
    pub(crate) fn send_cloud_message(
        &mut self,
        text: String,
        attachments: Vec<Value>,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(session) = self
            .cloud_session()
            .filter(|_| self.cloud_server_commands())
        else {
            return false;
        };
        let Some(selection) = self.selected_cloud_run_selection() else {
            self.error=Some("Choose an available agent and model, and wait for its settings to finish saving. Your draft is preserved.".into());
            return false;
        };
        let content = match content(&text, &attachments) {
            Ok(content) => content,
            Err(error) => {
                self.error = Some(error.into());
                return false;
            }
        };
        let files = !content.attachments.is_empty() || !content.computer_files.is_empty();
        let busy = self.is_working() || self.cloud_turn_running();
        let intent = intent(
            busy,
            files,
            busy && self.cloud_settings_changed(&selection),
            self.selected_intern().is_some(),
        );
        let message = uuid::Uuid::new_v4().to_string();
        let submit = wire::Submit {
            message_id: message.clone(),
            content,
            settings: Some(selection),
            intent,
        };
        let params = json!({"sessionId":session,"submit":submit});
        let draft = Draft {
            text,
            attachments,
            key: self.draft_key(),
            chat_id: Some(session.clone()),
            message_id: Some(message),
            host_id: self.draft_host(),
            not_sent: false,
            submit: Some(params.clone()),
        };
        // The row is saved, with its bytes, before anything is sent.
        self.persist_outgoing_draft(draft.clone(), cx);
        self.cloud.messages.sending.push(Sending {
            call: Call::new(methods::SUBMIT_MESSAGE, params),
            session,
            draft,
            submit,
            at: now_ms(),
            attempted: false,
            cancel: None,
        });
        self.error = None;
        if let Some(session) = self.cloud_session() {
            self.open_cloud_records(&session);
        }
        self.show_cloud_records();
        self.pump_cloud_messages(cx);
        true
    }
    /// A journal row a view before this one was sending: this view goes on
    /// with the same bytes. `Err`: the row is a draft, and is given back.
    pub(crate) fn resume_cloud_message(&mut self, mut draft: Draft) -> Result<(), Draft> {
        let saved = draft.submit.take().filter(|_| self.cloud.guest);
        let parsed = saved.as_ref().and_then(|saved| {
            let session = saved["sessionId"].as_str()?.to_owned();
            let submit = serde_json::from_value::<wire::Submit>(saved["submit"].clone()).ok()?;
            Some((session, submit))
        });
        let (Some(mut params), Some((session, submit))) = (saved, parsed) else {
            return Err(draft);
        };
        let sending = &mut self.cloud.messages.sending;
        if !sending
            .iter()
            .any(|row| row.submit.message_id == submit.message_id)
        {
            draft.submit = Some(params.clone());
            // Taken back before the reload: the cancel goes on, not the message.
            let taken_back = params
                .as_object_mut()
                .and_then(|saved| saved.remove("cancel"));
            let cancel = taken_back.map(|kept| Cancel {
                call: Call::new(
                    methods::ACT_ON_MESSAGE,
                    cancel_params(&session, &submit.message_id),
                ),
                discard: kept == "discard",
            });
            sending.push(Sending {
                call: Call::new(methods::SUBMIT_MESSAGE, params),
                session,
                draft,
                submit,
                at: now_ms(),
                attempted: true,
                cancel,
            });
        }
        Ok(())
    }
    /// Take back a message that has no answer yet. One that never left this
    /// device is a draft again at once; for any other only the server can
    /// say, so a cancel goes in its place until that has an answer.
    /// `discard`: the person removed it, and no draft is kept.
    pub(crate) fn cancel_cloud_sending(
        &mut self,
        message: &str,
        discard: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        let sending = &mut self.cloud.messages.sending;
        let Some(index) = sending
            .iter()
            .position(|row| row.submit.message_id == message)
        else {
            return false;
        };
        let row = &mut sending[index];
        if row.cancel.is_some() {
            return true;
        }
        if row.attempted {
            row.cancel = Some(Cancel {
                call: Call::new(
                    methods::ACT_ON_MESSAGE,
                    cancel_params(&row.session, message),
                ),
                discard,
            });
            // Saved with the row: a view loaded now goes on with the cancel.
            if let Some(saved) = &mut row.draft.submit {
                saved["cancel"] = json!(if discard { "discard" } else { "draft" });
            }
            self.show_cloud_records();
            self.pump_cloud_messages(cx);
        } else {
            let row = sending.remove(index);
            self.cloud_message_returned(row, discard, None, cx);
        }
        self.persist_drafts(cx);
        cx.notify();
        true
    }
    /// The newest message of the open conversation that Stop takes back: one
    /// that is not a turn yet, still being sent (`true`) or about to run.
    fn cloud_take_back_target(&self) -> Option<(String, bool)> {
        if !self.cloud_server_commands() || self.is_working() {
            return None;
        }
        let session = self.cloud_session()?;
        let sending = self.cloud.messages.sending.iter().rev();
        let sending = sending
            .filter(|row| row.session == session && row.cancel.is_none())
            .find(|row| row.submit.intent != Intent::Queue)
            .map(|row| (row.submit.message_id.clone(), true));
        sending.or_else(|| {
            let waiting = self.cloud_records_of_selection().iter().filter(|record| {
                matches!(record.state, MessageState::Accepted | MessageState::Held)
                    && !queued(record)
                    && !record.internal()
            });
            let record = waiting.max_by_key(|record| record.accepted_at)?;
            (!self.cloud_acting(&session)).then(|| (record.message_id.clone(), false))
        })
    }
    pub(crate) fn cloud_can_take_back(&self) -> bool {
        self.cloud_take_back_target().is_some()
    }
    /// Stop, while no turn runs: `true` when there was a message to take
    /// back. Its text is a draft again once the server says it is cancelled.
    pub(crate) fn take_back_cloud_message(&mut self, cx: &mut Context<Self>) -> bool {
        let Some((message, sending)) = self.cloud_take_back_target() else {
            return false;
        };
        if sending {
            return self.cancel_cloud_sending(&message, false, cx);
        }
        let Some((text, attachments)) = self.cloud_queued_content(&message) else {
            return false;
        };
        let draft = Draft {
            text,
            attachments,
            key: self.draft_key(),
            chat_id: self.cloud_session(),
            host_id: self.draft_host(),
            not_sent: true,
            ..Default::default()
        };
        let then = Then::ReturnDraft(Box::new(draft));
        self.cloud_act(&message, Verb::Cancel, None, then, cx);
        true
    }
    /// A message that was being sent is no record and will not be one: its
    /// text and files are a draft again, unless the person removed it.
    fn cloud_message_returned(
        &mut self,
        row: Sending,
        discard: bool,
        why: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let cancel = row.cancel.and_then(|cancel| cancel.call.request);
        for request in [row.call.request, cancel].into_iter().flatten() {
            if self.pending.contains_key(&request) {
                self.cancel(request);
            }
        }
        if why.is_some() {
            self.error = why;
        }
        self.show_cloud_records();
        if !discard {
            let mut draft = row.draft;
            draft.message_id = None;
            draft.submit = None;
            draft.not_sent = true;
            self.restore_failed_draft(draft, cx);
        }
    }
    /// Whether a message with `selection` cannot join the running turn: the
    /// agent does not read mid-turn, or the turn runs with other settings.
    fn cloud_settings_changed(&self, selection: &RunSelection) -> bool {
        let steers = self.composer_provider().is_some_and(|provider| {
            provider["supportsSteering"] == true && provider["steeringMode"] == "step-boundary"
        });
        let running = self
            .cloud
            .messages
            .settings
            .clone()
            .filter(|_| self.cloud.messages.session == self.cloud_session())
            .or_else(|| {
                let config = &self.selected.as_ref()?["config"];
                serde_json::from_value(json!({"harness":config["harness"],"model":config["model"],"reasoning":config["reasoning"],"modelOptions":config["modelOptions"].as_object().cloned().unwrap_or_default(),"sandbox":config["sandbox"]})).ok()
            });
        !steers || running.is_none_or(|running| !selection.steers_into(&running, None))
    }

    // ------------------------------------------------------------ acts

    fn cloud_act(
        &mut self,
        message: &str,
        verb: Verb,
        revision: Option<i64>,
        then: Then,
        cx: &mut Context<Self>,
    ) {
        let Some(session) = self.cloud_session() else {
            return;
        };
        let params = json!({"sessionId":session,"messageId":message,"act":Act { verb, revision }});
        self.cloud.messages.acting.push(Acting {
            call: Call::new(methods::ACT_ON_MESSAGE, params),
            session,
            then,
        });
        self.pump_cloud_messages(cx);
        cx.notify();
    }
    /// A queue row's action, as an act that names the revision on screen.
    pub(crate) fn cloud_queue_action(
        &mut self,
        action: QueueAction,
        row: &Value,
        position: Option<usize>,
        cx: &mut Context<Self>,
    ) {
        let Some(message) = row["id"].as_str().map(str::to_owned) else {
            return;
        };
        if row["sending"] == true {
            // No answer yet, so nothing to move or send now: Remove takes
            // it back for good.
            if action == QueueAction::Remove {
                self.cancel_cloud_sending(&message, true, cx);
            }
            return;
        }
        let verb = match action {
            QueueAction::Move => {
                let Some(position) = position else {
                    return;
                };
                // The server's place of the row that is listed there.
                let shown = &self.queue[position]["id"];
                let line = waiting(self.cloud_records_of_selection());
                let place = line.iter().position(|it| *shown == *it.message_id);
                Verb::Move {
                    to_index: place.unwrap_or(position),
                }
            }
            // Remove: a cancel whose draft is not kept.
            QueueAction::Remove => Verb::Cancel,
            QueueAction::Steer => Verb::JoinTurn,
        };
        self.cloud_act(&message, verb, row["revision"].as_i64(), Then::Nothing, cx);
    }
    /// Save the queued message open in the composer: an edit guarded by the
    /// revision the person saw, or a cancel when nothing is left of it.
    pub(crate) fn cloud_save_queue_edit(
        &mut self,
        message: &str,
        revision: Option<i64>,
        cx: &mut Context<Self>,
    ) -> bool {
        let text = self.input.read(cx).value(cx);
        let verb = if text.trim().is_empty() && self.attachments.is_empty() {
            Verb::Cancel
        } else {
            match content(&text, &self.attachments) {
                Ok(content) => Verb::Edit {
                    content: Box::new(content),
                },
                Err(error) => {
                    self.error = Some(error.into());
                    cx.notify();
                    return false;
                }
            }
        };
        self.cloud_act(message, verb, revision, Then::CloseEdit, cx);
        true
    }
    /// Run a message that failed or was interrupted again, under its own id.
    pub(crate) fn retry_cloud_message(&mut self, message: &str, cx: &mut Context<Self>) {
        if self.cloud_server_commands() {
            self.cloud_act(message, Verb::Retry, None, Then::Nothing, cx);
        }
    }
    /// Stop showing a message that failed or was interrupted.
    pub(crate) fn dismiss_cloud_message(&mut self, message: &str, cx: &mut Context<Self>) {
        if self.cloud_server_commands() {
            self.cloud_act(message, Verb::Dismiss, None, Then::Nothing, cx);
        }
    }

    // ------------------------------------------------------------ read

    /// The computer's status as the outer view sees it. When its state
    /// changed (it woke, went to sleep, is ready), the records moved on.
    pub(crate) fn set_cloud_guest_status(&mut self, status: Value, cx: &mut Context<Self>) {
        let changed = self.cloud.guest_status["state"] != status["state"];
        self.cloud.guest_status = status;
        if changed {
            self.read_cloud_messages(cx);
            self.pump_cloud_messages(cx);
        }
    }

    /// Read the open conversation's records: everything on the first read,
    /// then what changed since the last revision.
    pub(crate) fn read_cloud_messages(&mut self, cx: &mut Context<Self>) {
        self.cloud.messages.poll_every = POLL_TICKS;
        self.request_cloud_records(cx);
    }
    fn request_cloud_records(&mut self, cx: &mut Context<Self>) {
        if !self.cloud_conversation() {
            return;
        }
        let Some(session) = self.cloud_session() else {
            return;
        };
        self.open_cloud_records(&session);
        if self.cloud.messages.read.is_some() {
            self.cloud.messages.read_again = true;
            return;
        }
        let mut params = json!({"sessionId":session});
        if let Some(since) = self.cloud.messages.revision {
            params["since"] = json!(since);
        }
        let id = self.call(methods::READ_MESSAGES, params);
        let messages = &mut self.cloud.messages;
        messages.read = Some(id);
        messages.read_age = 0;
        messages.read_again = false;
        messages.poll = messages.poll_every.max(POLL_TICKS);
        self.ensure_cloud_ticker(cx);
    }
    /// The records kept are those of `session`: another conversation's go.
    fn open_cloud_records(&mut self, session: &str) {
        if self.cloud.messages.session.as_deref() == Some(session) {
            return;
        }
        if let Some(id) = self.cloud.messages.read.take() {
            self.cancel(id);
        }
        self.clear_cloud_record_overlay();
        let messages = &mut self.cloud.messages;
        messages.session = Some(session.to_owned());
        messages.records.clear();
        messages.revision = None;
        messages.settings = None;
        messages.settings_kept.clear();
        messages.not_adopted = None;
        messages.read_again = false;
        messages.read_failed = false;
        messages.read_refused = None;
    }
    /// The server does not let this conversation be read. That is an answer:
    /// it is said until a read succeeds, never shown as an empty chat.
    fn cloud_read_was_refused(&mut self, refusal: &Refusal, cx: &mut Context<Self>) {
        let messages = &mut self.cloud.messages;
        tracing::warn!(session = messages.session, code = %refusal.code, "the server refused to read a conversation");
        messages.read_failed = false;
        messages.read_refused = Some(read_refusal_text(refusal));
        if std::mem::take(&mut messages.read_again) {
            self.request_cloud_records(cx);
        }
    }
    fn receive_cloud_records(&mut self, value: &Value, cx: &mut Context<Self>) {
        let Ok(read) = serde_json::from_value::<Records>(value.clone()) else {
            self.cloud.messages.read_failed = true;
            return;
        };
        let messages = &mut self.cloud.messages;
        messages.read_failed = false;
        messages.read_refused = None;
        if messages.revision.is_none() {
            messages.records.clear();
        }
        if !read.records.is_empty() {
            // Something moved: look again soon.
            messages.poll_every = POLL_TICKS;
            messages.poll = POLL_TICKS;
        }
        for record in read.records {
            if Some(record.session_id.as_str()) != messages.session.as_deref() {
                continue;
            }
            if record.settings_kept.is_some() {
                messages.settings_kept.insert(record.message_id.clone());
            }
            messages
                .records
                .retain(|known| known.message_id != record.message_id);
            messages.records.push(record);
        }
        // Only what is on its way, waits or still says how it ended is shown,
        // and what only its record holds.
        messages
            .records
            .retain(|record| on_its_way(record) || ended_badly(record));
        messages.revision = Some(read.revision);
        if read.settings.settings.is_some() {
            messages.settings = read.settings.settings;
        }
        messages.read_again |= read.more;
        if self.cloud.messages.session == self.cloud_session() {
            // Every read says whether the conversation's queue is paused.
            self.queue_paused = read.paused.is_some();
        }
        self.show_kept_settings(cx);
        self.show_cloud_records();
        if let Some(session) = self.cloud.messages.session.clone() {
            self.queue_unconfirmed.remove(&session);
        }
        if std::mem::take(&mut self.cloud.messages.read_again) {
            self.request_cloud_records(cx);
        }
    }
    /// A message sent from here ran on the conversation's own model: the
    /// picker shows that one, unless the person has picked again since. The
    /// computer's copy of the choice is saved with it, as for any pick.
    fn show_kept_settings(&mut self, cx: &mut Context<Self>) {
        let session = self.cloud_session();
        let messages = &mut self.cloud.messages;
        if messages.session != session || messages.settings.is_none() {
            return;
        }
        let (Some(named), Some(own)) = (messages.not_adopted.take(), messages.settings.clone())
        else {
            return;
        };
        let harness = json!(named.harness);
        let shown = self.current_model_config().is_some_and(|shown| {
            json!(shown.provider) == harness
                && shown.model.as_deref() == Some(named.model.as_str())
                && shown.reasoning == named.reasoning
                && shown.model_options == named.model_options
        });
        let harness = json!(own.harness);
        let provider = self
            .composer_providers()
            .iter()
            .position(|provider| provider["id"] == harness);
        if let (true, Some(provider)) = (shown, provider) {
            self.provider_index = provider;
            self.model = Some(own.model);
            self.reasoning = own.reasoning;
            self.model_options = own.model_options;
            self.model_choices_changed(cx);
            self.configure_reasoning_slider(cx);
        }
    }
    /// Remove the messages shown from the records: the transcript's own
    /// indices hold only what the computer wrote.
    pub(crate) fn clear_cloud_record_overlay(&mut self) {
        let shown = std::mem::take(&mut self.cloud.messages.overlay);
        self.messages.retain(|message| !shown.contains(&message.id));
    }
    /// The queue list and the messages the transcript does not hold yet,
    /// from the records and from what is still being sent.
    pub(crate) fn show_cloud_records(&mut self) {
        self.clear_cloud_record_overlay();
        let Some(session) = self.cloud_session() else {
            return;
        };
        if self.cloud.messages.session.as_deref() == Some(session.as_str()) {
            let waiting = waiting(&self.cloud.messages.records);
            // The first in line says why they all wait, listed or not.
            let first = waiting.first().and_then(|it| it.held_reason.as_deref());
            let listed = waiting.iter().filter(|record| !record.internal());
            self.queue = listed
                .enumerate()
                .map(|(place, record)| {
                    let mut row = json!({"id":record.message_id,"text":record.input.text,"revision":record.revision,"attachments":file_paths(record)});
                    let own = record.held_reason.as_deref();
                    if let Some(reason) = if place == 0 { first } else { own } {
                        // An act wins over the edit an older app holds it
                        // for, so no gate blocks a row here.
                        row["heldReason"] = json!(reason);
                    }
                    row
                })
                .collect();
            // Sent to wait and still without an answer: its row is here
            // already, to be taken back.
            for row in &self.cloud.messages.sending {
                if row.session == session && row.submit.intent == Intent::Queue {
                    let files = row.draft.attachments.iter();
                    let files = files
                        .filter_map(|file| file["path"].as_str())
                        .collect::<Vec<_>>();
                    self.queue.push(json!({"id":row.submit.message_id,"text":row.submit.content.text,"attachments":files,
                        "sending":true,"takenBack":row.cancel.is_some()}));
                }
            }
        }
        let mut seen: std::collections::HashSet<String> =
            self.messages.iter().map(|m| m.id.clone()).collect();
        let entry =
            |id: &str, text: &str, files: &[String], at: i64, device: &str| SessionMessageEntry {
                id: id.into(),
                role: zuse_model::MessageRole::User,
                parts: vec![zuse_model::MessagePart::Text {
                    id: format!("record:{id}"),
                    text: zuse_protocol::message_attachments::with_attachments(text, files),
                }],
                created_at: at,
                device_id: device.into(),
                status: None,
                continuation_of: None,
                duration_ms: None,
            };
        let device = self.device_id.clone().unwrap_or_default();
        // A message sent before the first loaded entry belongs to the earlier
        // ones, and is shown with them.
        let earlier = self.transcript_state.has_more || self.cloud.older_before.is_some();
        let first = self.messages.first().filter(|_| earlier);
        let first = first.map(|entry| entry.created_at);
        let (mut shown, mut ended) = (Vec::new(), Vec::new());
        for record in self.cloud_records_of_selection() {
            if queued(record) || !seen.insert(record.message_id.clone()) {
                continue;
            }
            let rows = if ended_badly(record) {
                if first.is_some_and(|first| record.accepted_at < first) {
                    continue;
                }
                &mut ended
            } else {
                &mut shown
            };
            rows.push(entry(
                &record.message_id,
                &record.input.text,
                &file_paths(record),
                record.accepted_at,
                &device,
            ));
        }
        for row in &self.cloud.messages.sending {
            if row.session != session
                || row.submit.intent == Intent::Queue
                || !seen.insert(row.submit.message_id.clone())
            {
                continue;
            }
            let files = row
                .draft
                .attachments
                .iter()
                .filter_map(|file| file["path"].as_str().map(str::to_owned))
                .collect::<Vec<_>>();
            shown.push(entry(
                &row.submit.message_id,
                &row.submit.content.text,
                &files,
                row.at,
                &device,
            ));
        }
        for rows in [&mut shown, &mut ended] {
            rows.sort_by(|a, b| {
                a.created_at
                    .cmp(&b.created_at)
                    .then_with(|| a.id.cmp(&b.id))
            });
        }
        let ids = shown.iter().chain(&ended).map(|entry| entry.id.clone());
        self.cloud.messages.overlay = ids.collect();
        // One that ended stands after everything that was there when it was
        // sent; what is on its way comes last.
        for entry in ended {
            let before = |known: &SessionMessageEntry| known.created_at <= entry.created_at;
            let at = self
                .messages
                .iter()
                .rposition(before)
                .map_or(0, |at| at + 1);
            self.messages.insert(at, entry);
        }
        self.messages.extend(shown);
    }

    // ------------------------------------------------------------ the loop

    fn cloud_messages_busy(&self) -> bool {
        let messages = &self.cloud.messages;
        !messages.sending.is_empty()
            || !messages.acting.is_empty()
            || messages.read.is_some()
            || messages.read_failed
            || messages.records.iter().any(on_its_way)
    }
    fn ensure_cloud_ticker(&mut self, cx: &mut Context<Self>) {
        if self.cloud.messages.ticker.is_some() || !self.cloud_messages_busy() {
            return;
        }
        self.cloud.messages.ticker = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(TICK).await;
                match this.update(cx, |this, cx| this.cloud_messages_tick(cx)) {
                    Ok(true) => {}
                    _ => break,
                }
            }
        }));
    }
    fn cloud_messages_tick(&mut self, cx: &mut Context<Self>) -> bool {
        let mut silent = Vec::new();
        let messages = &mut self.cloud.messages;
        let sending = messages.sending.iter_mut().flat_map(|row| {
            let cancel = row.cancel.as_mut().map(|cancel| &mut cancel.call);
            std::iter::once(&mut row.call).chain(cancel)
        });
        for call in sending.chain(messages.acting.iter_mut().map(|row| &mut row.call)) {
            if let Some(request) = call.request {
                call.age += 1;
                if call.age >= ATTEMPT_TICKS {
                    silent.push(request);
                    call.no_answer();
                }
            } else {
                call.wait = call.wait.saturating_sub(1);
            }
        }
        if let Some(request) = messages.read {
            messages.read_age += 1;
            if messages.read_age >= ATTEMPT_TICKS {
                silent.push(request);
                messages.read = None;
                messages.read_failed = true;
            }
        }
        for request in silent {
            self.cancel(request);
        }
        self.pump_cloud_messages(cx);
        let messages = &mut self.cloud.messages;
        if messages.read.is_none()
            && (messages.read_failed || messages.records.iter().any(on_its_way))
        {
            messages.poll = messages.poll.saturating_sub(1);
            if messages.poll == 0 {
                messages.poll_every =
                    (messages.poll_every.max(POLL_TICKS) * 3 / 2).min(POLL_MAX_TICKS);
                self.request_cloud_records(cx);
            }
        }
        let busy = self.cloud_messages_busy();
        if !busy {
            self.cloud.messages.ticker = None;
        }
        busy
    }
    /// Send what is due: the first unanswered message of each conversation,
    /// or its cancel (the next one waits for the answer), and every act.
    pub(crate) fn pump_cloud_messages(&mut self, cx: &mut Context<Self>) {
        if !self.cloud_server_commands() {
            self.ensure_cloud_ticker(cx);
            return;
        }
        let mut conversations = std::collections::HashSet::new();
        for index in 0..self.cloud.messages.sending.len() {
            let row = &mut self.cloud.messages.sending[index];
            if !conversations.insert(row.session.clone()) {
                continue;
            }
            let call = row.live();
            if call.request.is_some() || call.wait > 0 {
                continue;
            }
            let (method, params) = (call.method, call.params.clone());
            let id = self.call(method, params);
            let row = &mut self.cloud.messages.sending[index];
            row.live().request = Some(id);
            row.attempted = true;
        }
        for index in 0..self.cloud.messages.acting.len() {
            let call = &self.cloud.messages.acting[index].call;
            if call.request.is_some() || call.wait > 0 {
                continue;
            }
            let id = self.call(call.method, call.params.clone());
            self.cloud.messages.acting[index].call.request = Some(id);
        }
        self.ensure_cloud_ticker(cx);
    }
    /// The reply to one of the three message calls.
    pub(crate) fn receive_cloud_messages(
        &mut self,
        id: u64,
        frame: &Value,
        cx: &mut Context<Self>,
    ) -> bool {
        let messages = &self.cloud.messages;
        let read = messages.read == Some(id);
        let send = messages.sending.iter().position(|row| row.has(id));
        let act = messages
            .acting
            .iter()
            .position(|row| row.call.request == Some(id));
        if !read && send.is_none() && act.is_none() {
            return false;
        }
        if frame.get("ok").is_none() && frame.get("err").is_none() && frame["done"] != true {
            return true;
        }
        self.pending.remove(&id);
        let receipt = serde_json::from_value::<Receipt>(frame["ok"]["receipt"].clone()).ok();
        let refusal = serde_json::from_value::<Refusal>(frame["ok"]["refusal"].clone()).ok();
        if read {
            self.cloud.messages.read = None;
            match (&refusal, frame.get("ok")) {
                (Some(refusal), _) => self.cloud_read_was_refused(refusal, cx),
                (None, Some(value)) => self.receive_cloud_records(value, cx),
                (None, None) => self.cloud.messages.read_failed = true,
            }
        } else if let Some(index) = send {
            let row = &mut self.cloud.messages.sending[index];
            let taken_back = row.cancel.as_ref().map(|cancel| cancel.discard);
            let late = taken_back.is_some() && row.call.request == Some(id);
            let cancelled = receipt
                .as_ref()
                .is_some_and(|receipt| receipt.state == MessageState::Cancelled);
            if (receipt.is_none() && refusal.is_none()) || (late && !cancelled && refusal.is_none())
            {
                // No answer: the same bytes go again. A message taken back
                // that the server took all the same waits for what the
                // server says to its cancel.
                let call = if late { &mut row.call } else { row.live() };
                call.no_answer();
            } else {
                let row = self.cloud.messages.sending.remove(index);
                match receipt.filter(|_| !cancelled) {
                    Some(receipt) => {
                        if taken_back.is_some() {
                            self.error = Some(
                                "This message had already started, so it was not taken back."
                                    .into(),
                            );
                        }
                        self.cloud_message_accepted(&row, &receipt)
                    }
                    // A refusal, or a receipt that says cancelled: the only
                    // two ways a sent message is a draft again.
                    None => {
                        let why = match &refusal {
                            Some(refusal) => Some(refusal_text(refusal, false)),
                            None if taken_back.is_some() => None,
                            None => Some("This message was cancelled before it ran. Your draft is back in the composer.".into()),
                        };
                        let discard = cancelled && taken_back == Some(true);
                        self.cloud_message_returned(row, discard, why, cx);
                    }
                }
                self.persist_drafts(cx);
                self.read_cloud_messages(cx);
            }
        } else if let Some(index) = act {
            if receipt.is_none() && refusal.is_none() {
                self.cloud.messages.acting[index].call.no_answer();
            } else {
                let row = self.cloud.messages.acting.remove(index);
                if let Some(refusal) = &refusal {
                    self.error = Some(refusal_text(refusal, true));
                }
                let cancelled =
                    receipt.is_some_and(|receipt| receipt.state == MessageState::Cancelled);
                match row.then {
                    // Leaving the editor reads the queue as it is now.
                    Then::CloseEdit if self.queue_edit.is_some() => {
                        self.cloud_queue_edit_answered(refusal.is_none(), cx)
                    }
                    then => {
                        if let (Then::ReturnDraft(draft), true) = (then, cancelled) {
                            self.restore_failed_draft(*draft, cx);
                            self.persist_drafts(cx);
                        }
                        self.read_cloud_messages(cx);
                    }
                }
            }
        }
        self.pump_cloud_messages(cx);
        cx.notify();
        true
    }
    /// The server has the message. Until the next read shows its record, it
    /// is shown from its receipt and the bytes that were sent.
    fn cloud_message_accepted(&mut self, row: &Sending, receipt: &Receipt) {
        if self.cloud_session().as_deref() == Some(row.session.as_str()) {
            self.open_cloud_records(&row.session);
            if receipt.settings_kept.is_some() {
                let messages = &mut self.cloud.messages;
                messages.settings_kept.insert(receipt.message_id.clone());
                messages.not_adopted = row.submit.settings.clone();
            }
        }
        // Where the server placed it, as far as a receipt says: the read
        // that follows says it for good.
        let waits = receipt.state == MessageState::Held
            && (row.submit.intent == Intent::Queue
                || matches!(
                    receipt.held_reason.as_deref(),
                    Some(held::TURN_RUNNING | held::EARLIER_MESSAGE)
                ));
        let intent = if waits { Intent::Queue } else { Intent::Run };
        if self.cloud.messages.session.as_deref() == Some(row.session.as_str())
            && !self
                .cloud
                .messages
                .records
                .iter()
                .any(|record| record.message_id == receipt.message_id)
            && let Ok(record) = serde_json::from_value::<MessageRecord>(json!({
                "messageId":receipt.message_id,"sessionId":row.session,"state":receipt.state,
                "heldReason":receipt.held_reason,"attempt":receipt.attempt,"revision":receipt.revision,
                "acceptedAt":row.at,"intent":intent,
                "input":row.submit.content.clone().into_input(row.submit.settings.clone()),
            }))
        {
            self.cloud.messages.records.push(record);
        }
        self.show_cloud_records();
    }
}

#[cfg(test)]
mod tests;
