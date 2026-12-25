//! The reference outbox (SIMPLE-PLAN 3, "Transport retry"): a row is saved
//! first, its request is frozen once and sent as the same bytes until it has
//! a receipt or a refusal, strictly in order. A sent message turns back into
//! a draft only on a receipt that says cancelled or on a refusal, and only
//! when a composer for its chat is open to take it.
//!
//! Small on purpose: it is the specification the four real clients are
//! tested against in the sender suite, not a client.
use super::*;
use server::Reply;
use zuse_protocol::messages::{Act, Content, Intent, MessageState, Receipt, Submit, Verb};

#[derive(Clone, Debug, PartialEq)]
pub(super) enum RowState {
    Sending,
    /// Has a receipt: the server owns it now.
    Sent,
    Refused(String),
    Cancelled,
    /// Refused or cancelled, and a composer saved it as a draft.
    Draft,
}

/// One message as its sender keeps it. Everything here is on disk.
#[derive(Clone, Debug)]
pub(super) struct Row {
    pub id: String,
    pub text: String,
    /// A local file sent with it, by name.
    pub file: Option<String>,
    pub plan: bool,
    pub intent: Intent,
    /// The request, frozen once its file is uploaded. Never rebuilt.
    pub frozen: Option<Submit>,
    pub state: RowState,
    pub receipt: Option<Receipt>,
    /// The person asked to cancel it: the act is resent until answered.
    pub cancelling: bool,
    /// How the draft came back, for I3.
    pub draft_cause: Option<&'static str>,
}

pub(super) struct Client {
    pub name: usize,
    pub up: bool,
    /// A composer for this conversation is open here. Closed while the
    /// person is in another workspace.
    pub open: bool,
    pub outbox: Vec<Row>,
    minted: u32,
    /// Not on disk: an upload's first half went out.
    pub chunked: Option<String>,
}

/// What travels to the server.
#[derive(Clone, Debug)]
pub(super) enum Packet {
    Submit {
        client: usize,
        submit: Submit,
        /// 0 for the outbox's own bytes. Another value is the same message
        /// from a sender that words its request differently.
        shape: u32,
    },
    Act {
        client: usize,
        message: String,
        act: Act,
        key: String,
    },
}

impl Packet {
    pub(super) fn message(&self) -> &str {
        match self {
            Packet::Submit { submit, .. } => &submit.message_id,
            Packet::Act { message, .. } => message,
        }
    }
    pub(super) fn client(&self) -> usize {
        match self {
            Packet::Submit { client, .. } | Packet::Act { client, .. } => *client,
        }
    }
    pub(super) fn label(&self) -> String {
        match self {
            Packet::Submit { submit, shape, .. } => {
                let bytes = if submit.content.text.ends_with("(other bytes)") {
                    " bytes=other"
                } else {
                    ""
                };
                format!("submit {} shape={shape}{bytes}", submit.message_id)
            }
            Packet::Act { message, act, .. } => format!("act {:?} {message}", act.verb),
        }
    }
}

/// What travels back.
#[derive(Clone, Debug)]
pub(super) struct Answer {
    pub to: Packet,
    pub reply: Reply,
}

pub(super) fn selection(plan: bool) -> wire::RunSelection {
    serde_json::from_value(json!({"harness":"codex","model":"fixture","reasoning":null,"modelOptions":{},"sandbox":"workspace-write","plan":plan})).unwrap()
}

impl Client {
    pub(super) fn new(name: usize) -> Self {
        Self {
            name,
            up: true,
            open: true,
            outbox: vec![],
            minted: 0,
            chunked: None,
        }
    }

    /// The person writes a message and presses send: the row is saved before
    /// anything else happens.
    pub(super) fn compose(&mut self, file: bool, plan: bool, intent: Intent) -> String {
        self.minted += 1;
        let id = format!("c{}-m{}", self.name, self.minted);
        let mut row = Row {
            id: id.clone(),
            text: format!("text of {id}"),
            file: file.then(|| format!("file-{id}")),
            plan,
            intent,
            frozen: None,
            state: RowState::Sending,
            receipt: None,
            cancelling: false,
            draft_cause: None,
        };
        if row.file.is_none() {
            row.freeze(vec![]);
        }
        self.outbox.push(row);
        id
    }

    /// The process dies. Only what is not on disk is lost.
    pub(super) fn crash(&mut self) {
        self.up = false;
        self.chunked = None;
    }

    pub(super) fn row(&mut self, id: &str) -> &mut Row {
        self.outbox
            .iter_mut()
            .find(|row| row.id == id)
            .expect("an outbox row")
    }

    /// The one row this client may send for now: the oldest without an
    /// answer. Nothing behind it goes out first (I5).
    pub(super) fn head(&self) -> Option<&Row> {
        self.outbox
            .iter()
            .find(|row| row.state == RowState::Sending)
    }

    /// The request to send now: a cancel the person asked for, else the
    /// head row's frozen bytes.
    pub(super) fn next_packet(&self) -> Option<Packet> {
        if let Some(row) = self.outbox.iter().find(|row| row.cancelling) {
            return Some(Packet::Act {
                client: self.name,
                message: row.id.clone(),
                act: Act {
                    verb: Verb::Cancel,
                    revision: None,
                },
                key: format!("cancel:{}", row.id),
            });
        }
        Some(Packet::Submit {
            client: self.name,
            submit: self.head()?.frozen.clone()?,
            shape: 0,
        })
    }

    /// An answer arrived. Returns what the client made of it, for the trace.
    pub(super) fn hear(&mut self, answer: &Answer) -> String {
        let id = answer.to.message().to_owned();
        let Some(row) = self.outbox.iter_mut().find(|row| row.id == id) else {
            return "an answer about a message of another device".into();
        };
        let cancel = matches!(
            &answer.to,
            Packet::Act { act, .. } if act.verb == Verb::Cancel
        );
        let submit = matches!(&answer.to, Packet::Submit { .. });
        match &answer.reply {
            Reply::None(why) => format!("no answer ({why}): send again"),
            Reply::Receipt(receipt) if receipt.state == MessageState::Cancelled => {
                if matches!(row.state, RowState::Sending | RowState::Sent) {
                    row.state = RowState::Cancelled;
                    row.draft_cause = Some("receipt state=cancelled");
                }
                row.cancelling = false;
                row.receipt = Some(receipt.clone());
                "cancelled: it will be a draft again".into()
            }
            Reply::Receipt(receipt) => {
                if cancel {
                    // It had started: the record stands.
                    row.cancelling = false;
                    if row.state == RowState::Sending {
                        row.state = RowState::Sent;
                    }
                } else if submit && !row.cancelling && row.state == RowState::Sending {
                    row.state = RowState::Sent;
                }
                row.receipt = Some(receipt.clone());
                format!("receipt {:?}", receipt.state)
            }
            Reply::Refused(refusal) if submit => {
                if row.state == RowState::Sending && !row.cancelling {
                    row.state = RowState::Refused(refusal.code.clone());
                    row.draft_cause = Some("refusal");
                    format!("refused ({}): it will be a draft again", refusal.code)
                } else {
                    format!("refused ({}), already answered", refusal.code)
                }
            }
            Reply::Refused(refusal) => {
                // A refused act is final for the act, not for the message.
                if cancel {
                    row.cancelling = false;
                }
                format!("act refused ({})", refusal.code)
            }
        }
    }

    /// The open composer takes refused and cancelled rows as drafts.
    pub(super) fn acknowledge(&mut self) -> Vec<String> {
        let mut saved = vec![];
        if !self.open || !self.up {
            return saved;
        }
        for row in &mut self.outbox {
            if matches!(row.state, RowState::Refused(_) | RowState::Cancelled) {
                row.state = RowState::Draft;
                saved.push(row.id.clone());
            }
        }
        saved
    }
}

impl Row {
    /// Freeze the request: from here on the same bytes go out.
    pub(super) fn freeze(&mut self, attachments: Vec<zuse_protocol::cloud_assets::Asset>) {
        assert!(self.frozen.is_none(), "a request is frozen once");
        self.frozen = Some(Submit {
            message_id: self.id.clone(),
            content: Content {
                text: self.text.clone(),
                attachments,
                ..Content::default()
            },
            settings: Some(selection(self.plan)),
            intent: self.intent,
        });
    }
}
