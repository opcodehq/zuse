//! Reviews being written, one row for each pull request. Everything is saved
//! before it is acted on, so a restart finds what was under way.
use super::{anchor::Anchor, github::Pending, other};
use crate::EngineError;
use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};
use std::path::Path;
use zuse_protocol::pull_request_review::{
    DraftLines, DraftPlace, ReviewDraft, ReviewProblem, ReviewSending, ReviewVerdict, SentReview,
};

/// Reviews without anything unsent that are remembered, newest first.
const KEEP_FINISHED: usize = 200;
/// Comments that are gone, so that a late retry doesn't write them again.
const KEEP_GONE: usize = 200;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct Draft {
    pub id: String,
    pub body: String,
    pub place: Place,
    #[serde(default)]
    pub misplaced: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(super) enum Place {
    Lines {
        anchor: Anchor,
        /// The commits whose changes the lines are of.
        head: String,
        base: String,
    },
    Reply {
        thread: String,
    },
}

impl Draft {
    pub fn view(&self) -> ReviewDraft {
        ReviewDraft {
            id: self.id.clone(),
            body: self.body.clone(),
            place: match &self.place {
                Place::Lines { anchor, head, base } => DraftPlace::Lines(DraftLines {
                    path: anchor.path.clone(),
                    side: anchor.side,
                    start_line: anchor.start,
                    line: anchor.line,
                    code: anchor.code.join("\n"),
                    head_ref_oid: head.clone(),
                    base_ref_oid: base.clone(),
                }),
                Place::Reply { thread } => DraftPlace::Reply {
                    thread_id: thread.clone(),
                },
            },
            misplaced: self.misplaced,
        }
    }
}

/// An attempt to send. Its comments can't change until it has ended.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct Sending {
    /// Tells this attempt from any other, also one of an engine that is still
    /// closing while the next one has started.
    #[serde(default)]
    pub attempt: String,
    pub view: ReviewSending,
    pub summary: String,
    /// The review on GitHub that holds the comments until it is submitted.
    pub review: Option<String>,
    /// GitHub was asked to publish it.
    pub submitted: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Saved {
    pub revision: i64,
    pub summary: String,
    pub drafts: Vec<Draft>,
    pub sending: Option<Sending>,
    /// An unsent review of ours still on GitHub, to be deleted there.
    pub leftover: Option<String>,
    pub problem: Option<ReviewProblem>,
    pub sent: Option<SentReview>,
    /// The revision `sent` was sent from: a second press names it again.
    pub sent_revision: i64,
    pub gone: Vec<String>,
}

impl Saved {
    /// Note a change to the comments or the summary.
    pub fn touch(&mut self) {
        // The clock, so a row that was dropped and started again isn't
        // mistaken for its predecessor.
        self.revision = crate::now_ms().max(self.revision + 1);
        self.problem = None;
    }

    pub fn remove(&mut self, id: &str) {
        self.drafts.retain(|draft| draft.id != id);
        self.gone.push(id.to_owned());
        let excess = self.gone.len().saturating_sub(KEEP_GONE);
        self.gone.drain(..excess);
    }

    pub fn is_sending(&self, id: &str) -> bool {
        self.sending
            .as_ref()
            .is_some_and(|sending| sending.view.drafts.iter().any(|draft| draft == id))
    }

    pub fn sending_review(&self) -> bool {
        self.sending
            .as_ref()
            .is_some_and(|sending| sending.view.verdict.is_some())
    }

    /// This attempt, while it hasn't ended.
    pub fn attempt(&mut self, attempt: &str) -> Option<&mut Sending> {
        self.sending
            .as_mut()
            .filter(|sending| sending.attempt == attempt)
    }

    /// End this attempt. Does nothing when it was ended by someone else.
    fn end(&mut self, attempt: &str) -> Option<Sending> {
        self.sending.take_if(|sending| sending.attempt == attempt)
    }

    /// GitHub has published what this attempt was sending.
    pub fn delivered(&mut self, attempt: &str, url: String) {
        let Some(sending) = self.end(attempt) else {
            return;
        };
        self.sent_revision = self.revision;
        for id in &sending.view.drafts {
            self.remove(id);
        }
        if sending.view.verdict.is_some() {
            self.summary.clear();
        }
        self.touch();
        self.sent = Some(SentReview {
            verdict: sending.view.verdict,
            comments: sending.view.drafts.len() as u32,
            url,
            at: crate::now_ms(),
        });
    }

    /// This attempt published nothing: everything is a draft again.
    pub fn returned(&mut self, attempt: &str, problem: ReviewProblem) {
        if let Some(sending) = self.end(attempt) {
            self.leftover = sending.review.or(self.leftover.take());
            self.problem = Some(problem);
        }
    }

    /// Nobody can say yet whether this attempt arrived.
    pub fn unconfirmed(&mut self, attempt: &str, problem: ReviewProblem) {
        if self.attempt(attempt).is_some() {
            self.problem = Some(problem);
        }
    }

    /// Whether a person started this review on GitHub. One that Zuse left
    /// behind is either remembered or empty.
    pub fn is_foreign(&self, pending: &Pending) -> bool {
        !pending.empty() && self.leftover.as_ref() != Some(&pending.id)
    }

    fn unsent(&self) -> bool {
        !self.drafts.is_empty()
            || !self.summary.trim().is_empty()
            || self.sending.is_some()
            || self.leftover.is_some()
    }

    /// Start an attempt, and return what tells it from the others.
    pub fn begin(&mut self, verdict: Option<ReviewVerdict>, drafts: Vec<String>) -> String {
        let attempt = uuid::Uuid::new_v4().to_string();
        self.problem = None;
        self.sending = Some(Sending {
            attempt: attempt.clone(),
            view: ReviewSending { verdict, drafts },
            summary: verdict.map(|_| self.summary.clone()).unwrap_or_default(),
            review: None,
            submitted: false,
        });
        attempt
    }
}

pub(super) struct Store {
    db: rusqlite::Connection,
}

impl Store {
    pub fn open(path: &Path) -> Result<Self, EngineError> {
        let db = rusqlite::Connection::open(path).map_err(other)?;
        db.busy_timeout(std::time::Duration::from_secs(5))
            .map_err(other)?;
        db.execute_batch(
            "PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL; CREATE TABLE IF NOT EXISTS pull_request_reviews (url TEXT PRIMARY KEY, state TEXT NOT NULL, unsent INTEGER NOT NULL, updated_at INTEGER NOT NULL);",
        )
        .map_err(other)?;
        Ok(Self { db })
    }

    pub fn load(&self, key: &str) -> Result<Saved, EngineError> {
        let json: Option<String> = self
            .db
            .query_row(
                "SELECT state FROM pull_request_reviews WHERE url=?1",
                [key],
                |row| row.get(0),
            )
            .optional()
            .map_err(other)?;
        match json {
            Some(json) => serde_json::from_str(&json).map_err(other),
            None => Ok(Saved::default()),
        }
    }

    pub fn save(&self, key: &str, saved: &Saved) -> Result<(), EngineError> {
        let json = serde_json::to_string(saved).map_err(other)?;
        self.db
            .execute(
                "INSERT INTO pull_request_reviews(url,state,unsent,updated_at) VALUES(?1,?2,?3,?4) ON CONFLICT(url) DO UPDATE SET state=excluded.state, unsent=excluded.unsent, updated_at=excluded.updated_at",
                rusqlite::params![key, json, saved.unsent(), crate::now_ms()],
            )
            .map_err(other)?;
        self.db
            .execute(
                "DELETE FROM pull_request_reviews WHERE unsent=0 AND url NOT IN (SELECT url FROM pull_request_reviews WHERE unsent=0 ORDER BY updated_at DESC LIMIT ?1)",
                [KEEP_FINISHED as i64],
            )
            .map_err(other)?;
        Ok(())
    }
}
