//! Questions Codex asks without waiting for the answer.
//!
//! `request_user_input_async` returns at once. Its questions arrive as an
//! `agentMessage` item, and Codex reads the next user input as the reply.
//! Until then it works on, sleeps, or ends its turn. For a person it is a
//! question like any other, so the run waits for the answer in every case.

use std::collections::{HashSet, VecDeque};
use std::sync::Arc;

use serde_json::Value;
use tokio::task::JoinSet;
use zuse_protocol::{UserInputAnswer, UserInputQuestion};

use super::normalize::{Phase, item_type};
use super::{RequestInputFn, new_message_id};

/// What Codex is told of a question that was closed without an answer. The
/// message that closed it may be another person's.
const UNANSWERED: &str = "Nobody has answered this question yet, and another message may come first. Do not assume an answer, and do nothing irreversible because of it. Ask again if you still need to know.";

pub(super) struct Questions {
    request_input: Arc<RequestInputFn>,
    /// The card a person sees. One at a time: every answer sets the chat to
    /// "working", which would hide that a second one waits.
    card: JoinSet<(Vec<UserInputQuestion>, Vec<UserInputAnswer>)>,
    next: VecDeque<Vec<UserInputQuestion>>,
    /// Answers Codex does not have yet.
    replies: Vec<String>,
    /// Questions closed without an answer. Codex hears of them with the next
    /// input: a turn for them alone could ask the same again.
    unanswered: Vec<String>,
    /// Items of Codex's turn that have not completed, but for `sleep`.
    items: HashSet<String>,
    /// Codex's turn is being ended because it only sleeps.
    pub(super) parked: bool,
    /// A person wrote a message instead of an answer during Codex's turn.
    passed_over: bool,
}

impl Questions {
    pub(super) fn new(request_input: Arc<RequestInputFn>) -> Self {
        Self {
            request_input,
            card: JoinSet::new(),
            next: VecDeque::new(),
            replies: Vec::new(),
            unanswered: Vec::new(),
            items: HashSet::new(),
            parked: false,
            passed_over: false,
        }
    }

    pub(super) fn ask(&mut self, questions: Vec<UserInputQuestion>) {
        if self.is_open() {
            self.next.push_back(questions);
            return;
        }
        let answer = (self.request_input)(questions.clone());
        self.card
            .spawn(async move { (questions, answer.await.unwrap_or_default()) });
    }

    /// A card waits for its answer.
    pub(super) fn is_open(&self) -> bool {
        !self.card.is_empty()
    }

    /// The run goes on: a card is open, or Codex has not got an answer yet.
    pub(super) fn hold_the_run(&self) -> bool {
        self.is_open() || !self.replies.is_empty()
    }

    /// Resolves with the answer to the open card, and shows the next one. A
    /// card closed without an answer closes those behind it too.
    pub(super) async fn answered(&mut self) {
        let Some(Ok((questions, answers))) = self.card.join_next().await else {
            return;
        };
        let said = |answer: &UserInputAnswer| answer.labels.iter().any(|l| !l.trim().is_empty());
        if answers.iter().any(said) {
            self.replies.push(reply(&questions, &answers));
            if let Some(next) = self.next.pop_front() {
                self.ask(next);
            }
        } else {
            let closed = std::iter::once(questions).chain(self.next.drain(..));
            self.unanswered
                .extend(closed.map(|questions| reply(&questions, &[])));
        }
    }

    /// What Codex is to be told, once no card is open.
    pub(super) fn reply(&self) -> Option<String> {
        (!self.is_open() && !self.replies.is_empty()).then(|| {
            [&self.unanswered[..], &self.replies[..]]
                .concat()
                .join("\n\n")
        })
    }

    pub(super) fn delivered(&mut self) {
        self.replies.clear();
        self.unanswered.clear();
    }

    /// A message for Codex, after what it does not know yet.
    pub(super) fn along_with(&mut self, message: String) -> String {
        self.unanswered.push(message);
        std::mem::take(&mut self.unanswered).join("\n\n")
    }

    /// A person wrote a message instead of an answer: the cards close, and
    /// Codex goes on from the message. Dropping the receiver tells the engine.
    pub(super) fn pass_over(&mut self) {
        self.card = JoinSet::new();
        self.next.clear();
        self.passed_over = true;
    }

    /// The turn that asked was stopped or failed: its cards close, and what
    /// Codex does not know yet is dropped.
    pub(super) fn close(&mut self) {
        self.pass_over();
        self.delivered();
        self.turn_ended();
    }

    pub(super) fn turn_ended(&mut self) {
        self.items.clear();
        self.parked = false;
        self.passed_over = false;
    }

    /// Note an item of Codex's turn. True when Codex starts to sleep with no
    /// other item at work while a card is open or was just closed without an
    /// answer, or while the message written instead of one waits (`queued`)
    /// for this turn's end: it only waits, and every time it wakes costs a
    /// model request.
    pub(super) fn only_sleeps(&mut self, phase: Phase, item: &Value, queued: bool) -> bool {
        let id = item.get("id").and_then(Value::as_str).unwrap_or_default();
        if item_type(item) == "sleep" {
            return phase == Phase::Started
                && (self.is_open() || !self.unanswered.is_empty() || (self.passed_over && queued))
                && self.items.is_empty();
        }
        if phase == Phase::Started {
            self.items.insert(id.to_owned());
        } else {
            self.items.remove(id);
        }
        false
    }
}

/// The questions of an `agentMessage` item, if it is one that asks.
pub(super) fn asked(item: &Value) -> Option<Vec<UserInputQuestion>> {
    let questions: Vec<_> = item
        .get("questions")?
        .as_array()?
        .iter()
        .map(|question| UserInputQuestion {
            approval_prompt: None,
            approval: None,
            id: new_message_id(),
            header: "Codex question".into(),
            question: question
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            options: question
                .get("options")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|option| option.as_str().map(str::to_owned))
                .collect(),
            prefill: None,
            multiline: false,
            multi_select: false,
        })
        .collect();
    (!questions.is_empty()).then_some(questions)
}

/// The answers as Codex writes them itself where it sends plain text.
fn reply(questions: &[UserInputQuestion], answers: &[UserInputAnswer]) -> String {
    let answer = |question: &UserInputQuestion| {
        let labels = answers
            .iter()
            .filter(|answer| answer.question_id == question.id)
            .flat_map(|answer| &answer.labels)
            .filter(|label| !label.trim().is_empty())
            .cloned()
            .collect::<Vec<_>>();
        if labels.is_empty() {
            UNANSWERED.to_owned()
        } else {
            labels.join(", ")
        }
    };
    questions
        .iter()
        .map(|question| {
            let title = question.question.replace(['\n', '\r'], " ");
            format!("> {title}\n\n{}", answer(question))
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}
