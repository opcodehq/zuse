//! What survives a restart: the queue, restacks under way, and which commit of
//! the pull request below each stacked one was last built on.
use super::{EngineError, other};
use serde::{Deserialize, Serialize};
use std::path::Path;
use zuse_protocol::pull_request_flows::{MergeQueueEntry, MergeQueueState, Restack, RestackState};

/// Finished queue entries kept per repository, and for how long: a merged one
/// while its stack's progress is on screen, a removed one while its reason is news.
const KEEP_FINISHED: usize = 10;
const KEEP_MERGED_MS: i64 = 60 * 60_000;
const KEEP_REMOVED_MS: i64 = 24 * 60 * 60_000;
const KEEP_REWRITES: usize = 200;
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
    /// It is on `trunk` without the commits of the one that landed.
    #[serde(default)]
    pub placed: bool,
    /// Which merge queue it uses there is known too.
    #[serde(default)]
    pub service_known: bool,
    /// The commit it was last seen at, and since when.
    pub head: String,
    pub head_since: i64,
    /// Checks have reported on it, so a new commit without any isn't ready yet.
    pub had_checks: bool,
    /// The commit an update was requested for.
    pub updating: Option<String>,
    /// The commit a merge was requested for, and when.
    pub merging: Option<(String, i64)>,
    /// Merge requests that came to nothing.
    #[serde(default)]
    pub unconfirmed: u32,
    /// Since when GitHub hasn't said what its checks are doing, or whether it
    /// conflicts.
    #[serde(default)]
    pub unknown_since: Option<i64>,
    /// GitHub's queue had it; missing from there this many times since.
    pub entered: bool,
    pub missing: u32,
}

impl Queued {
    pub fn active(&self) -> bool {
        !self.view.state.finished()
    }

    pub fn finish(&mut self, state: MergeQueueState, reason: Option<String>) {
        self.view.state = state;
        self.view.reason = reason;
        self.view.updated_at = crate::now_ms();
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct Restacking {
    pub view: Restack,
    pub url: String,
    pub chat_id: Option<String>,
    /// The commit its branch has to contain, when it conflicted on its way
    /// into the trunk.
    #[serde(default)]
    pub onto: Option<String>,
}

impl Restacking {
    /// A chat has the conflict.
    pub fn handed_over(&self) -> bool {
        self.view.state == RestackState::Conflict && self.view.chat_id.is_some()
    }

    pub fn has(&self, url: &str) -> bool {
        self.view.items.iter().any(|item| item.url == url)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct Link {
    pub repository: String,
    pub child: u64,
    pub parent: u64,
    /// The newest commit of the parent the child contains.
    pub sha: String,
}

/// A branch rewritten on GitHub whose local copy may still be at `was`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct Rewrite {
    pub repository: String,
    pub branch: String,
    pub was: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct State {
    pub queue: Vec<Queued>,
    pub restacks: Vec<Restacking>,
    pub links: Vec<Link>,
    pub rewrites: Vec<Rewrite>,
    /// Taken out while GitHub's queue may still have been getting them, and when.
    pub leaving: Vec<(String, i64)>,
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

    /// Note that `branch` is about to be rewritten from `was`.
    pub fn rewriting(&mut self, repository: &str, branch: &str, was: &str) {
        let rewrite = Rewrite {
            repository: repository.to_ascii_lowercase(),
            branch: branch.to_owned(),
            was: was.to_owned(),
        };
        if !self.rewrites.contains(&rewrite) {
            self.rewrites.push(rewrite);
        }
        let excess = self.rewrites.len().saturating_sub(KEEP_REWRITES);
        self.rewrites.drain(..excess);
    }

    /// The commits `branch` was at before rewrites its local copy didn't follow.
    pub fn rewritten(&self, repository: &str, branch: &str) -> Vec<String> {
        self.rewrites
            .iter()
            .filter(|r| r.branch == branch && r.repository.eq_ignore_ascii_case(repository))
            .map(|r| r.was.clone())
            .collect()
    }

    pub fn followed(&mut self, repository: &str, branch: &str) {
        self.rewrites
            .retain(|r| !(r.branch == branch && r.repository.eq_ignore_ascii_case(repository)));
    }

    /// Finished entries leave by themselves.
    pub fn expire(&mut self, now: i64) {
        self.queue.retain(|e| {
            let keep = match e.view.state {
                MergeQueueState::Merged => KEEP_MERGED_MS,
                MergeQueueState::Removed => KEEP_REMOVED_MS,
                _ => return true,
            };
            now - e.view.updated_at < keep
        });
    }

    pub fn active(&self, repository: &str) -> impl Iterator<Item = &Queued> {
        self.queue
            .iter()
            .filter(move |e| e.active() && e.view.repository.eq_ignore_ascii_case(repository))
    }

    /// Queue `entry` in place of what earlier attempts left behind.
    pub fn enter(&mut self, entry: Queued) {
        let url = &entry.view.url;
        self.forget_restacks(url);
        self.leaving.retain(|(left, _)| left != url);
        self.queue.retain(|q| q.view.url != *url);
        self.queue.push(entry);
    }

    /// Record that a pull request merged, and put the ones above on the trunk.
    pub fn landed(&mut self, id: &str) {
        let now = crate::now_ms();
        let Some(entry) = self.queue.iter_mut().find(|e| e.id == id) else {
            return;
        };
        entry.finish(MergeQueueState::Merged, None);
        let (repository, number) = (entry.view.repository.clone(), entry.view.number);
        for above in &mut self.queue {
            if above.parent == Some(number)
                && above.active()
                && above.view.repository.eq_ignore_ascii_case(&repository)
            {
                above.parent = None;
                above.landed = Some((number, now));
                above.placed = false;
                above.service_known = false;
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
            let reason = format!(
                "#{} below it didn't merge into {}",
                entry.parent.unwrap_or_default(),
                entry.trunk
            );
            entry.finish(MergeQueueState::Removed, Some(reason));
        }
    }

    /// Forget an entry, and with it those waiting for it to merge: whoever
    /// takes one out knows why the ones above went.
    pub fn take_out(&mut self, id: &str) {
        let mut gone = vec![id.to_owned()];
        while let Some(id) = gone.pop() {
            let Some(ix) = self.queue.iter().position(|e| e.id == id) else {
                continue;
            };
            let taken = self.queue.remove(ix);
            if !taken.active() {
                continue;
            }
            let above = self
                .active(&taken.view.repository)
                .filter(|e| e.parent == Some(taken.view.number));
            gone.extend(above.map(|e| e.id.clone()).collect::<Vec<_>>());
        }
    }

    /// Why a pull request left the queue is about the commit it was at.
    pub fn moved_on(&mut self, url: &str, head: &str) {
        if self
            .queue
            .iter()
            .any(|e| e.view.url == url && e.head != head)
        {
            self.forget_removed(url);
        }
    }

    /// Forget why a pull request left the queue, and why the rest of its
    /// stack did.
    fn forget_removed(&mut self, url: &str) {
        let removed = |e: &Queued| e.view.state == MergeQueueState::Removed;
        let Some(ix) = self
            .queue
            .iter()
            .position(|e| removed(e) && e.view.url == url)
        else {
            return;
        };
        let group = self.queue.remove(ix).view.stack;
        self.queue
            .retain(|e| !removed(e) || group.is_none() || e.view.stack != group);
    }

    /// Forget how earlier restacks of `url` ended.
    pub fn forget_restacks(&mut self, url: &str) {
        self.restacks
            .retain(|r| r.view.state == RestackState::Running || r.handed_over() || !r.has(url));
    }

    /// Someone read why the last merge or restack of `url` stopped.
    pub fn clear(&mut self, url: &str) {
        self.forget_removed(url);
        self.forget_restacks(url);
    }

    pub fn restacking(&self, repository: &str) -> bool {
        self.restacks.iter().any(|r| {
            r.view.state == RestackState::Running
                && r.view.repository.eq_ignore_ascii_case(repository)
        })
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
        // One still under way has to be there to continue after a restart.
        let mut excess = self.restacks.len().saturating_sub(KEEP_RESTACKS);
        self.restacks.retain(|r| {
            let old = excess > 0 && r.view.state != RestackState::Running && !r.handed_over();
            excess -= usize::from(old);
            !old
        });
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
