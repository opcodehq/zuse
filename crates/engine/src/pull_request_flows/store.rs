//! What survives a restart: the queue, restacks under way, and which commit of
//! the pull request below each stacked one was last built on.
use super::{EngineError, other};
use serde::{Deserialize, Serialize};
use std::path::Path;
use zuse_protocol::pull_request_flows::{MergeQueueEntry, MergeQueueState, Restack};

/// Finished queue entries kept per repository.
const KEEP_FINISHED: usize = 10;
const KEEP_RESTACKS: usize = 20;
const KEEP_LINKS: usize = 2_000;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct Queued {
    pub view: MergeQueueEntry,
    /// Tells this entry from an earlier one for the same pull request.
    pub id: String,
    pub chat_id: Option<String>,
    /// The queued pull request below it, until that one merges, and the
    /// branch the stack merges into.
    pub parent: Option<u64>,
    pub trunk: String,
    /// The one below merged, and when: this one now belongs on `trunk`.
    pub landed: Option<(u64, i64)>,
    /// The commit it was last seen at, and since when.
    pub head: String,
    pub head_since: i64,
    /// Checks have reported on it, so a new commit without any isn't ready yet.
    pub had_checks: bool,
    /// The commit an update was requested for.
    pub updating: Option<String>,
    /// The commit a merge was requested for, and when.
    pub merging: Option<(String, i64)>,
    /// GitHub's queue had it; missing from there this many times since.
    pub entered: bool,
    pub missing: u32,
}

impl Queued {
    pub fn active(&self) -> bool {
        !self.view.state.finished()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct Restacking {
    pub view: Restack,
    pub url: String,
    pub chat_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct Link {
    pub repository: String,
    pub child: u64,
    pub parent: u64,
    /// The newest commit of the parent the child contains.
    pub sha: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct State {
    pub queue: Vec<Queued>,
    pub restacks: Vec<Restacking>,
    pub links: Vec<Link>,
}

impl State {
    pub fn link(&self, repository: &str, child: u64) -> Option<&Link> {
        self.links
            .iter()
            .find(|link| link.child == child && link.repository.eq_ignore_ascii_case(repository))
    }

    pub fn set_link(&mut self, repository: &str, child: u64, parent: Option<(u64, &str)>) {
        // Reading a stack repeats what is known; that must not look like a change.
        if self
            .link(repository, child)
            .map(|l| (l.parent, l.sha.as_str()))
            == parent
        {
            return;
        }
        self.links.retain(|link| {
            !(link.child == child && link.repository.eq_ignore_ascii_case(repository))
        });
        if let Some((parent, sha)) = parent {
            self.links.push(Link {
                repository: repository.to_owned(),
                child,
                parent,
                sha: sha.to_owned(),
            });
        }
        let excess = self.links.len().saturating_sub(KEEP_LINKS);
        self.links.drain(..excess);
    }

    pub fn active(&self, repository: &str) -> impl Iterator<Item = &Queued> {
        self.queue
            .iter()
            .filter(move |e| e.active() && e.view.repository.eq_ignore_ascii_case(repository))
    }

    /// Record that a pull request merged, and put the ones above on the trunk.
    pub fn landed(&mut self, id: &str) {
        let now = crate::now_ms();
        let Some(entry) = self.queue.iter_mut().find(|e| e.id == id) else {
            return;
        };
        entry.view.state = MergeQueueState::Merged;
        entry.view.reason = None;
        entry.view.updated_at = now;
        let (repository, number) = (entry.view.repository.clone(), entry.view.number);
        for above in &mut self.queue {
            if above.parent == Some(number)
                && above.active()
                && above.view.repository.eq_ignore_ascii_case(&repository)
            {
                above.parent = None;
                above.landed = Some((number, now));
            }
        }
    }

    /// Everything stacked on a pull request that left the queue leaves with it.
    pub fn cascade(&mut self) {
        loop {
            let stranded = self.queue.iter().position(|entry| {
                entry.active()
                    && entry.view.state != MergeQueueState::Merging
                    && entry.parent.is_some_and(|parent| {
                        !self
                            .active(&entry.view.repository)
                            .any(|below| below.view.number == parent)
                    })
            });
            let Some(ix) = stranded else { return };
            let entry = &mut self.queue[ix];
            entry.view.state = MergeQueueState::Removed;
            entry.view.reason = Some(format!(
                "#{} below it left the queue without merging.",
                entry.parent.unwrap_or_default()
            ));
            entry.view.updated_at = crate::now_ms();
        }
    }

    fn tidy(&mut self) {
        let mut kept: std::collections::HashMap<String, usize> = Default::default();
        let mut finished: Vec<(i64, String, String)> = self
            .queue
            .iter()
            .filter(|e| !e.active())
            .map(|e| {
                (
                    e.view.updated_at,
                    e.view.repository.to_ascii_lowercase(),
                    e.id.clone(),
                )
            })
            .collect();
        finished.sort_by(|a, b| b.0.cmp(&a.0));
        let old: Vec<String> = finished
            .into_iter()
            .filter_map(|(_, repository, id)| {
                let count = kept.entry(repository).or_default();
                *count += 1;
                (*count > KEEP_FINISHED).then_some(id)
            })
            .collect();
        self.queue.retain(|e| !old.contains(&e.id));
        let excess = self.restacks.len().saturating_sub(KEEP_RESTACKS);
        self.restacks.drain(..excess);
    }
}

pub(super) struct Store {
    db: rusqlite::Connection,
    pub state: State,
}

impl Store {
    pub fn open(path: &Path) -> Result<Self, EngineError> {
        let db = rusqlite::Connection::open(path).map_err(other)?;
        db.busy_timeout(std::time::Duration::from_secs(5))
            .map_err(other)?;
        db.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL; CREATE TABLE IF NOT EXISTS pull_request_flows (id INTEGER PRIMARY KEY CHECK(id=1), state TEXT NOT NULL);").map_err(other)?;
        let state = match db.query_row(
            "SELECT state FROM pull_request_flows WHERE id=1",
            [],
            |row| row.get::<_, String>(0),
        ) {
            Ok(json) => serde_json::from_str(&json).map_err(other)?,
            Err(rusqlite::Error::QueryReturnedNoRows) => State::default(),
            Err(error) => return Err(other(error)),
        };
        Ok(Self { db, state })
    }

    /// Save, then adopt `next`. Returns whether anything changed.
    pub fn commit(&mut self, mut next: State) -> Result<bool, EngineError> {
        next.cascade();
        next.tidy();
        if next == self.state {
            return Ok(false);
        }
        let json = serde_json::to_string(&next).map_err(other)?;
        self.db.execute("INSERT INTO pull_request_flows(id,state) VALUES(1,?1) ON CONFLICT(id) DO UPDATE SET state=excluded.state", [json]).map_err(other)?;
        self.state = next;
        Ok(true)
    }
}
