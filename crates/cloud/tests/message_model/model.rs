//! The reference model: what the records should be, as SIMPLE-PLAN.md says
//! it, independent of the server's own derivation.
//!
//! It knows what was sent (every outbox row), what each actor did (it sees
//! every step) and the plan's rules. After each step it reads the database
//! and checks the change against those rules: only legal transitions, only
//! for a reason the step gives, retries only by the retry rule. It never
//! reads the server's `state_of`.
use super::*;
use gaps::Gap;
use std::collections::{BTreeMap, BTreeSet};

/// A message's state, derived here from its two stored rows. `Waiting` and
/// `Sealed` together are the plan's accepted/held: the difference is whether
/// an attempt is sealed for the computer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum S {
    Waiting,
    Sealed,
    Delivered,
    Started,
    Finished,
    Failed,
    Cancelled,
    Interrupted,
}

impl S {
    /// A turn of this message may still run without anyone asking.
    pub(super) fn open(self) -> bool {
        matches!(self, S::Waiting | S::Sealed | S::Delivered | S::Started)
    }
    /// An attempt occupies the conversation.
    pub(super) fn attempt_open(self) -> bool {
        matches!(self, S::Sealed | S::Delivered | S::Started)
    }
}

/// Codes of an attempt whose computer was lost (plan 2, rule 1).
pub(super) const LOST: [&str; 3] = [
    "runtime-process-lost",
    "runtime-execution-replaced",
    "runtime_lost",
];

pub(super) fn derive(row: &Value, attempt: Option<&Value>) -> S {
    match row["state"].as_str() {
        Some("deleted") => S::Cancelled,
        Some("queued" | "carried") => S::Waiting,
        _ => match attempt.and_then(|attempt| attempt["state"].as_str()) {
            Some("queued") if attempt.is_some_and(|a| a["delivered_at"].is_null()) => S::Sealed,
            Some("queued" | "starting") => S::Delivered,
            Some("running" | "waiting-input") => S::Started,
            Some("completed") => S::Finished,
            Some("failed") => S::Failed,
            Some("cancelled") => S::Cancelled,
            Some("outcome-unknown") => S::Interrupted,
            _ => S::Sealed,
        },
    }
}

/// One message as the database has it.
#[derive(Clone, Debug)]
pub(super) struct Seen {
    pub state: S,
    pub attempt: i64,
    pub held: Option<String>,
    pub origin: Option<String>,
    pub command: Option<String>,
    pub code: Option<String>,
    pub retry_cause: Option<String>,
    pub notice: bool,
    /// Its current attempt reported that it runs.
    pub ran: bool,
    pub position: i64,
    /// The server gave its current attempt to a computer.
    pub leased: bool,
    /// Its current attempt waits for a person's answer.
    pub asks: bool,
    pub row: Value,
}

/// Everything the checks read, in one consistent look after a step.
pub(super) struct Snapshot {
    pub workspace: Value,
    pub messages: BTreeMap<String, Seen>,
    /// Ids with more than one row, and attempts no message owns.
    pub doubled: Vec<String>,
    pub strays: Vec<String>,
    pub wakes: i64,
    /// File id to its stored state.
    pub files: BTreeMap<String, String>,
    pub settings: Value,
    /// A person paused the queue.
    pub paused: bool,
}

impl Snapshot {
    pub(super) async fn load(db: &db::Db) -> Self {
        let ids = &db.ids;
        let mut tx = db.pool.begin().await.unwrap();
        sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
            .execute(&mut *tx)
            .await
            .unwrap();
        let rows: Vec<(Value, Option<Value>, Option<bool>)> = sqlx::query_as("SELECT to_jsonb(q),to_jsonb(e),(SELECT c.ever_leased FROM zuse_rust_mailbox_commands c WHERE c.workspace_id=q.workspace_id AND c.command_id=q.claimed_command_id) FROM zuse_rust_task_command_queue q LEFT JOIN zuse_rust_task_command_execution e ON e.workspace_id=q.workspace_id AND e.command_id=q.claimed_command_id WHERE q.workspace_id=$1 ORDER BY q.created_at,q.message_id")
            .bind(&ids.workspace).fetch_all(&mut *tx).await.unwrap();
        let strays: Vec<String> = sqlx::query_scalar("SELECT e.command_id FROM zuse_rust_task_command_execution e WHERE e.workspace_id=$1 AND e.message_id IS NOT NULL AND NOT EXISTS(SELECT 1 FROM zuse_rust_task_command_queue q WHERE q.workspace_id=e.workspace_id AND q.session_id=e.session_id AND (q.message_id=e.message_id OR q.claimed_command_id=e.command_id)) ORDER BY 1")
            .bind(&ids.workspace).fetch_all(&mut *tx).await.unwrap();
        let files: Vec<(String, String)> = sqlx::query_as(
            "SELECT asset_id,state FROM zuse_rust_launch_assets WHERE workspace_id=$1",
        )
        .bind(&ids.workspace)
        .fetch_all(&mut *tx)
        .await
        .unwrap();
        let workspace: Value = sqlx::query_scalar(
            "SELECT to_jsonb(w) FROM api_cloud_workspaces w WHERE workspace_id=$1",
        )
        .bind(&ids.workspace)
        .fetch_one(&mut *tx)
        .await
        .unwrap();
        let wakes: i64 = sqlx::query_scalar("SELECT count(*) FROM zuse_rust_lifecycle_operations WHERE workspace_id=$1 AND action='resume'")
            .bind(&ids.workspace).fetch_one(&mut *tx).await.unwrap();
        let settings: Option<Value> = sqlx::query_scalar("SELECT jsonb_build_object('revision',settings_revision,'by',settings_actor_id,'metadata',md5(metadata_ciphertext)) FROM zuse_rust_task_command_sessions WHERE workspace_id=$1 AND session_id=$2")
            .bind(&ids.workspace).bind(&ids.session).fetch_optional(&mut *tx).await.unwrap();
        let paused: Option<bool> = sqlx::query_scalar("SELECT queue_paused FROM zuse_rust_task_command_sessions WHERE workspace_id=$1 AND session_id=$2")
            .bind(&ids.workspace).bind(&ids.session).fetch_optional(&mut *tx).await.unwrap();
        tx.commit().await.unwrap();
        let mut messages = BTreeMap::new();
        let mut doubled = vec![];
        for (row, attempt, leased) in rows {
            let id = row["message_id"].as_str().unwrap_or_default().to_owned();
            let text = |value: &Value| value.as_str().map(str::to_owned);
            let seen = Seen {
                state: derive(&row, attempt.as_ref()),
                attempt: row["attempt"].as_i64().unwrap_or(1),
                held: text(&row["held_reason"]),
                origin: text(&row["origin"]),
                command: text(&row["claimed_command_id"]),
                code: attempt.as_ref().and_then(|a| text(&a["error_code"])),
                retry_cause: text(&row["retry_cause"]),
                notice: attempt.as_ref().is_some_and(|a| a["notice_open"] == true),
                ran: attempt.as_ref().is_some_and(|a| !a["started_at"].is_null()),
                position: row["position"].as_i64().unwrap_or(0),
                leased: leased == Some(true),
                asks: attempt
                    .as_ref()
                    .is_some_and(|a| a["state"] == "waiting-input"),
                row,
            };
            if messages.insert(id.clone(), seen).is_some() {
                doubled.push(id);
            }
        }
        Self {
            workspace,
            messages,
            doubled,
            strays,
            paused: paused.unwrap_or(false),
            wakes,
            files: files.into_iter().collect(),
            settings: settings.unwrap_or(Value::Null),
        }
    }

    /// A turn of the conversation has not ended.
    pub(super) fn busy(&self) -> bool {
        self.messages.values().any(|seen| seen.state.attempt_open())
    }
}

/// What the model knows about one message: what was sent, and what happened
/// to it that the database cannot be trusted to say.
#[derive(Clone, Debug, Default)]
pub(super) struct Known {
    /// The client that sent it. `None`: the launch.
    pub by: Option<usize>,
    pub text: String,
    /// Its server-held file, once uploaded.
    pub file: Option<String>,
    /// Plan mode as sent. `None`: the launch's own settings.
    pub plan: Option<bool>,
    /// A submit for it was answered with a receipt.
    pub accepted: bool,
    /// A receipt said cancelled.
    pub cancelled: bool,
    /// Its cancel came before the server saw the message: a tombstone.
    pub tombstone: bool,
    /// A person moved it in the line.
    pub moved: bool,
    /// Receipts of a person's Retry.
    pub retries_asked: i64,
    /// `(attempt, command)` of every turn the computer started for it.
    pub starts: Vec<(i64, String)>,
    /// Attempts whose turn made a tool call or output.
    pub acted: BTreeSet<i64>,
    /// Attempts the server was told acted: a report that says so was taken,
    /// or one of a running turn from a computer that does not say.
    pub told: BTreeSet<i64>,
    /// The computer ran a turn of it to its end.
    pub finished: bool,
    /// Computer starts the server made while it was waiting.
    pub wakes: u32,
}

/// What a step did, as far as the checks need it.
#[derive(Default)]
pub(super) struct Did {
    /// A submit for this message was handled, and how it was answered.
    pub submit: Option<(String, &'static str)>,
    /// A person's Retry for this message was answered with a receipt.
    pub retry: Option<String>,
    /// A person's Dismiss was answered.
    pub dismiss: Option<String>,
    /// A cancel of this id was answered with a receipt.
    pub cancel: Option<String>,
    /// A move of this message was taken, or may have been.
    pub moved: Option<String>,
    /// The computer told the server of this turn it started itself.
    pub own: Option<String>,
}

#[derive(Default)]
pub(super) struct Model {
    pub known: BTreeMap<String, Known>,
    /// Message ids in the order their accepts committed.
    pub order: Vec<String>,
    /// `(message, attempt)` of each command the computer was given.
    pub attempt_of: BTreeMap<String, (String, i64)>,
    pub plan: bool,
    /// Answers the server took that no computer has been given yet: an
    /// answer may start a sleeping computer, as a message may.
    pub answers_owed: u32,
    /// A person edited or moved a waiting message in this run.
    pub rearranged: bool,
    /// The computer's runtime is from before `acted`.
    pub old: bool,
}

/// The plan's origin table: whose message may start a sleeping computer. An
/// agent of another conversation (`thread`) never does.
pub(super) fn may_wake(origin: Option<&str>) -> bool {
    matches!(
        origin,
        Some("app" | "chat" | "launch" | "own-thread" | "report" | "automation" | "pull-request")
    )
}

fn legal(from: S, to: S) -> bool {
    use S::*;
    from == to
        || matches!(
            (from, to),
            (Waiting, Sealed | Cancelled | Failed)
                | (
                    Sealed,
                    Delivered | Started | Cancelled | Failed | Interrupted
                )
                | (
                    Delivered,
                    Sealed | Started | Finished | Failed | Cancelled | Interrupted
                )
                | (Started, Finished | Failed | Cancelled | Interrupted)
        )
}

impl Model {
    /// Whether `attempt` of `id` acted. The plan's I4 means what the turn
    /// did; its retry rule reads what the server was told. A runtime that
    /// knows `acted` says that it acts before it does, so there the two are
    /// one. A runtime from before `acted` cannot, so nothing it took runs
    /// again by itself.
    fn as_told(&self) -> bool {
        gaps::open(Gap::ActedUnreported)
    }
    pub(super) fn acted(&self, id: &str, attempt: i64) -> bool {
        self.known.get(id).is_some_and(|known| {
            if self.as_told() {
                known.told.contains(&attempt)
            } else {
                known.acted.contains(&attempt)
            }
        })
    }
    /// The last attempt of `id` that acted, by the same reading.
    pub(super) fn last_acted(&self, id: &str) -> Option<i64> {
        let known = self.known.get(id)?;
        if self.as_told() {
            known.told.iter().max().copied()
        } else {
            known.acted.iter().max().copied()
        }
    }

    pub(super) fn automatic_retries(&self, id: &str, attempt: i64) -> i64 {
        attempt - 1 - self.known.get(id).map_or(0, |known| known.retries_asked)
    }

    /// The plan's retry rule for an attempt that was lost with `cause`. A
    /// worker's `report` to its Intern is the one exception: nobody can be
    /// asked about it, so it runs again also after it started, on any runtime.
    pub(super) fn may_retry_itself(
        &self,
        id: &str,
        attempt: i64,
        cause: Option<&str>,
        ran: bool,
        report: bool,
    ) -> bool {
        // Amended: only an attempt that never started on the computer.
        // Whatever it said of `acted` cannot make a started turn run again.
        let lost = cause.is_some_and(|cause| LOST.contains(&cause));
        let never_started = gaps::open(Gap::RetryRule) || !ran;
        let runs_again = if report {
            lost || !ran
        } else {
            lost && never_started && !self.old
        };
        runs_again && self.automatic_retries(id, attempt) < 3
    }

    /// The same rule read as a duty: a turn the plan says runs again by
    /// itself. Never relaxed by an open gap.
    pub(super) fn must_retry_itself(
        &self,
        id: &str,
        attempt: i64,
        cause: Option<&str>,
        ran: bool,
    ) -> bool {
        // A turn that said it acts and was lost before it did is not run
        // again either: the server cannot know that it did nothing.
        let acted = self
            .known
            .get(id)
            .is_some_and(|known| known.acted.contains(&attempt) || known.told.contains(&attempt));
        cause.is_some_and(|cause| LOST.contains(&cause))
            && !self.old
            && !ran
            && !acted
            && self.automatic_retries(id, attempt) < 3
    }

    /// Check one step's change of the database against the plan. Returns the
    /// server events it amounts to (LOGS-PLAN names), or the violated rule.
    pub(super) fn observe(
        &mut self,
        before: &Snapshot,
        after: &Snapshot,
        did: &Did,
    ) -> Result<Vec<String>, String> {
        let mut events = vec![];
        if let Some(id) = after.doubled.first() {
            return Err(format!("I1: two records for message {id}"));
        }
        if let Some(command) = after.strays.first() {
            return Err(format!(
                "I1/I10: attempt {command} names a message that has no record"
            ));
        }
        for id in before.messages.keys() {
            if !after.messages.contains_key(id) {
                return Err(format!("I1: the record of {id} is gone"));
            }
        }
        for (id, now) in &after.messages {
            let submitted = did.submit.as_ref().filter(|(message, _)| message == id);
            // The tombstone of a cancel that came before its message.
            if !before.messages.contains_key(id)
                && did.cancel.as_deref() == Some(id.as_str())
                && now.state == S::Cancelled
            {
                let known = self.known.entry(id.clone()).or_default();
                known.cancelled = true;
                known.tombstone = true;
                events.push(format!(
                    "cancelled message={id} attempt={} code=tombstone",
                    now.attempt
                ));
                continue;
            }
            let Some(known) = self.known.get_mut(id) else {
                return Err(format!(
                    "I10: a record for {id}, which nobody sent through accept"
                ));
            };
            let Some(was) = before.messages.get(id) else {
                if did.own.as_deref() == Some(id.as_str()) {
                    // The one record that does not come through accept.
                    if now.origin.as_deref() != Some("self-started")
                        || now.state != S::Delivered
                        || now.attempt != 1
                    {
                        return Err(format!(
                            "I10: the turn {id} the computer started itself is recorded as {:?}, attempt {}, origin {:?}",
                            now.state, now.attempt, now.origin
                        ));
                    }
                    if !self.order.contains(id) {
                        self.order.push(id.clone());
                    }
                    events.push(format!("self_started message={id} attempt=1"));
                    continue;
                }
                match submitted {
                    Some((_, "receipt")) => {}
                    Some((_, "refused")) => {
                        return Err(format!("I2: {id} was refused and has a record"));
                    }
                    // Committed, then failed to answer: the sender resends.
                    Some(_) => known.accepted = true,
                    None => {
                        return Err(format!(
                            "I10: a record for {id} appeared in a step that accepted nothing"
                        ));
                    }
                }
                if !self.order.contains(id) {
                    self.order.push(id.clone());
                }
                events.push(format!(
                    "{} message={id} attempt={} code={}",
                    if now.held.is_some() {
                        "held"
                    } else {
                        "accepted"
                    },
                    now.attempt,
                    now.held.as_deref().unwrap_or("-")
                ));
                continue;
            };
            if now.attempt < was.attempt || now.attempt > was.attempt + 1 {
                return Err(format!(
                    "I4: attempt of {id} went from {} to {}",
                    was.attempt, now.attempt
                ));
            }
            if was.state == S::Finished && (now.state != S::Finished || now.attempt != was.attempt)
            {
                return Err(format!(
                    "I4: {id} had finished and is now {:?}, attempt {}",
                    now.state, now.attempt
                ));
            }
            if was.state == S::Cancelled
                && now.state != S::Cancelled
                && !gaps::open(Gap::CancelReceipt)
            {
                return Err(format!(
                    "I3/cancel: {id} was cancelled and is now {:?}: a cancelled id never runs",
                    now.state
                ));
            }
            if now.attempt == was.attempt + 1 && now.origin.as_deref() == Some("self-started") {
                return Err(format!(
                    "I4: {id}, a turn the computer started itself, runs again as attempt {}: only its computer starts it again",
                    now.attempt
                ));
            }
            if now.attempt == was.attempt + 1 {
                let person = did.retry.as_deref() == Some(id.as_str());
                let revived = was.state == S::Cancelled;
                if !matches!(now.state, S::Waiting | S::Sealed) {
                    return Err(format!(
                        "I4: {id} began attempt {} as {:?}",
                        now.attempt, now.state
                    ));
                }
                if person {
                    self.known.get_mut(id).unwrap().retries_asked += 1;
                } else if !revived {
                    let cause = now.retry_cause.as_deref();
                    if !matches!(
                        was.state,
                        S::Sealed | S::Delivered | S::Started | S::Interrupted | S::Failed
                    ) || !self.may_retry_itself(
                        id,
                        was.attempt,
                        cause,
                        was.ran,
                        now.origin.as_deref() == Some("report"),
                    ) {
                        let known = &self.known[id];
                        return Err(format!(
                            "I4: {id} runs again by itself as attempt {} (was {:?}, cause {:?}, ran={}, acted={}, automatic retries before={}); the rule allows it only for an attempt lost before it started on the computer, three times",
                            now.attempt,
                            was.state,
                            cause,
                            was.ran,
                            known.acted.contains(&was.attempt),
                            self.automatic_retries(id, was.attempt),
                        ));
                    }
                }
                events.push(format!(
                    "retried message={id} attempt={} code={}",
                    now.attempt,
                    now.retry_cause.as_deref().unwrap_or("-")
                ));
                continue;
            }
            if !legal(was.state, now.state)
                && !(was.state == S::Cancelled && gaps::open(Gap::CancelReceipt))
            {
                return Err(format!(
                    "I10: {id} went from {:?} to {:?}, which is no transition of the plan",
                    was.state, now.state
                ));
            }
            if was.state != now.state {
                let name = match now.state {
                    S::Waiting => "held",
                    S::Sealed => "released",
                    S::Delivered => "delivered",
                    S::Started => "started",
                    S::Finished => "finished",
                    S::Failed => "failed",
                    S::Cancelled => "cancelled",
                    S::Interrupted => "interrupted",
                };
                events.push(format!(
                    "{name} message={id} attempt={} code={}",
                    now.attempt,
                    now.code.as_deref().or(now.held.as_deref()).unwrap_or("-")
                ));
            } else if was.notice && !now.notice {
                events.push(format!("dismissed message={id} attempt={}", now.attempt));
            }
        }
        // I5: the order of the waiting messages changes only by a person's
        // move of one of them, and a new message goes to the end. One a
        // person types while the queue is paused ends the pause and goes
        // ahead: it is what they want now.
        let waiting = |snapshot: &Snapshot| -> Vec<(String, i64)> {
            snapshot
                .messages
                .iter()
                .filter(|(_, seen)| seen.state == S::Waiting)
                .map(|(id, seen)| (id.clone(), seen.position))
                .collect()
        };
        let (was, now) = (waiting(before), waiting(after));
        let place = |list: &[(String, i64)], id: &String| {
            list.iter()
                .find(|(other, _)| other == id)
                .map(|(_, at)| *at)
        };
        for (a, at_a) in &now {
            for (b, at_b) in &now {
                if a >= b {
                    continue;
                }
                // A message that runs again is placed by another rule.
                let again = |id: &String| after.messages[id].attempt > 1;
                if again(a) || again(b) {
                    continue;
                }
                if let (Some(was_a), Some(was_b)) = (place(&was, a), place(&was, b)) {
                    let moved = did.moved.as_ref().is_some_and(|id| id == a || id == b);
                    if (was_a < was_b) != (at_a < at_b) && !moved {
                        return Err(format!(
                            "I5: {a} and {b} both wait and changed places with no move of either"
                        ));
                    }
                }
            }
        }
        for (id, seen) in &after.messages {
            if before.messages.contains_key(id) || seen.state != S::Waiting {
                continue;
            }
            let typed = matches!(seen.origin.as_deref(), None | Some("app" | "launch"));
            if before.paused && !after.paused && typed {
                continue;
            }
            if let Some((ahead, _)) = was.iter().find(|(_, at)| *at >= seen.position) {
                return Err(format!(
                    "I5: {id} was accepted ahead of {ahead}, which already waited"
                ));
            }
        }
        // I5, where the order is decided: a waiting message is sent to the
        // computer only when nothing ahead of it in the line still waits. A
        // message that runs again by itself is ahead of every first
        // attempt, in accept order among its like, unless a person moved
        // the other one; first attempts go by their place in the line.
        for (id, seen) in &after.messages {
            let Some(left) = before.messages.get(id) else {
                continue;
            };
            if left.state != S::Waiting || !seen.state.attempt_open() {
                continue;
            }
            let accepted = |id: &String| self.order.iter().position(|other| other == id);
            for (other, waits) in &before.messages {
                if other == id
                    || waits.state != S::Waiting
                    || after.messages[other].state != S::Waiting
                {
                    continue;
                }
                let known = &self.known[other];
                let asked = known.retries_asked > 0;
                let revived = known.cancelled && gaps::open(Gap::CancelReceipt);
                let ahead = match (waits.attempt > 1, left.attempt > 1) {
                    // Among those that run again: accept order, unless a
                    // person moved one of them.
                    (true, true) => {
                        accepted(other) < accepted(id)
                            && !self.known[id].moved
                            && !known.moved
                            && !gaps::open(Gap::RetryOrder)
                    }
                    (true, false) => {
                        // A person who moved either of them chose the order.
                        !self.known[id].moved
                            && !known.moved
                            && !(self.rearranged && gaps::open(Gap::RetryKeepsPlace))
                    }
                    (false, true) => false,
                    (false, false) => waits.position < left.position,
                };
                if ahead && !asked && !revived {
                    return Err(format!(
                        "I5: {id} (attempt {}, place {}) is sent to the computer while {other} (attempt {}, place {}), ahead of it in the line, still waits",
                        left.attempt, left.position, waits.attempt, waits.position
                    ));
                }
            }
        }
        // I8: a conversation's settings change only inside an accept.
        if before.settings != after.settings
            && !before.settings.is_null()
            && !matches!(did.submit, Some((_, "receipt" | "none")))
        {
            return Err(format!(
                "I8: the conversation's settings changed outside an accept: {} -> {}",
                before.settings, after.settings
            ));
        }
        // I6: the server starts a computer only for a message that may.
        if after.wakes > before.wakes {
            let waiting: Vec<&String> = after
                .messages
                .iter()
                .filter(|(_, seen)| {
                    matches!(seen.state, S::Waiting | S::Sealed | S::Delivered)
                        && may_wake(seen.origin.as_deref())
                })
                .map(|(id, _)| id)
                .collect();
            if waiting.is_empty() && self.answers_owed > 0 {
                events.push(format!("wake_started wakes={} for an answer", after.wakes));
                return Ok(events);
            }
            if waiting.is_empty() {
                return Err(
                    "I6: the server started the computer and no unstarted message of a person waits"
                        .into(),
                );
            }
            if !self.plan {
                return Err("I6: the server started the computer without a plan".into());
            }
            // Each start uses one wake of every message it was for. Which
            // those are is the server's count on the row; a start that no
            // waiting message is counted for is a start for none.
            let used = |snapshot: &Snapshot, id: &String| {
                snapshot
                    .messages
                    .get(id)
                    .and_then(|seen| seen.row["wake_attempts"].as_i64())
                    .unwrap_or(0)
            };
            let counted: Vec<&String> = waiting
                .into_iter()
                .filter(|id| used(after, id) > used(before, id))
                .collect();
            if counted.is_empty() && self.answers_owed > 0 {
                events.push(format!("wake_started wakes={} for an answer", after.wakes));
                return Ok(events);
            }
            if counted.is_empty() {
                return Err(
                    "I6: the server started the computer and counted the wake for no unstarted message"
                        .into(),
                );
            }
            for id in counted {
                let wakes = used(after, id);
                self.known.get_mut(id).unwrap().wakes = wakes as u32;
                if wakes > 3 && !gaps::open(Gap::WakeRule) {
                    return Err(format!(
                        "I6: the computer was started {wakes} times for {id}; the rule stops at 3"
                    ));
                }
            }
            events.push(format!("wake_started wakes={}", after.wakes));
        }
        for (file, state) in &after.files {
            if before.files.get(file).is_some_and(|was| was == "ready") && state != "ready" {
                events.push(format!("files_released file={file} code={state}"));
            }
        }
        Ok(events)
    }
}
