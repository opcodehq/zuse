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
                Place::Lines { anchor, .. } => DraftPlace::Lines(DraftLines {
                    path: anchor.path.clone(),
                    side: anchor.side,
                    start_line: anchor.start,
                    line: anchor.line,
                    code: anchor.code.join("\n"),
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

    /// GitHub has published what was being sent.
    pub fn delivered(&mut self, url: String) {
        let Some(sending) = self.sending.take() else {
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

    /// Nothing was published: everything is a draft again.
    pub fn returned(&mut self, problem: ReviewProblem) {
        if let Some(sending) = self.sending.take() {
            self.leftover = sending.review.or(self.leftover.take());
        }
        self.problem = Some(problem);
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

    pub fn begin(&mut self, verdict: Option<ReviewVerdict>, drafts: Vec<String>) {
        self.problem = None;
        self.sending = Some(Sending {
            view: ReviewSending { verdict, drafts },
            summary: verdict.map(|_| self.summary.clone()).unwrap_or_default(),
            review: None,
            submitted: false,
        });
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
