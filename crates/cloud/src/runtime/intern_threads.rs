//! An Intern's worker threads run on their own cloud computers. When one
//! finishes a turn, the server posts a short report into the Intern's
//! coordinator chat, attributed to the worker. Posting it is an ordinary
//! message from another conversation (`Origin::Report`, `messages/wake.rs`).
//! The Intern then reads the worker's reply from the worker's conversation,
//! so the report of a completed turn is posted once that reply is there. When
//! the worker's computer is lost first, the one report says that the turn
//! failed (`runtime_lost`).
//!
//! [`ThreadLink`] is the server's one view of a thread: every route that
//! wakes, messages, archives or reports a thread resolves it here.
use super::task_commands::leftovers::NEVER_SENT;
use super::*;
use zuse_protocol::cloud_orchestration::InternThread;
use zuse_protocol::cloud_task_commands as wire;
use zuse_protocol::failure_class::FailureClass;
use zuse_protocol::presentation::intern_message::{InternSender, from_sender};

/// Progress reporting must keep working on a server whose database predates
/// Intern threads.
const THREADS_SCHEMA: &str = "SELECT to_regclass('zuse_rust_zapper_thread_reports') IS NOT NULL";
/// When the next report is to be posted (see `super::due`).
pub(super) const DUE_SOURCE: &str =
    "SELECT 'intern_reports', min(due_at)::bigint FROM zuse_rust_zapper_thread_reports";
/// Retries of a report that could not be posted yet, before it is dropped.
const MAX_ATTEMPTS: i32 = 20;
/// Execution row `e` is a message its thread's Intern sent and a person sent
/// on into the running turn. It ends with that turn.
const JOINED: &str = "(e.message_id IS NOT NULL AND EXISTS(SELECT 1 FROM zuse_rust_task_command_queue q JOIN zuse_rust_mailbox_commands c ON c.workspace_id=q.workspace_id AND c.command_id=q.claimed_command_id WHERE q.workspace_id=e.workspace_id AND q.session_id=e.session_id AND q.claimed_command_id=e.command_id AND q.origin='own-thread' AND c.lane='task-control:'||e.session_id))";
/// Whether the Intern hears of execution row `e`. Of each that ran a turn of
/// its own: those are on the conversation's execution lane (a run, a queued
/// message once sent, the launch prompt). A message that was stopped while it
/// waited has no command (`$4`), and its turn is over like any other's.
/// Answers to a question, steers and stops ride the control lane: they
/// complete when delivered while the turn goes on, so they never report a
/// finished turn. The Intern's own message is the exception once it is over
/// ([`JOINED`]): the Intern counts on hearing of each it sent.
static TURN_COMMAND: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
    format!(
        "(e.fingerprint=$4 OR EXISTS(SELECT 1 FROM zuse_rust_mailbox_commands c WHERE c.workspace_id=e.workspace_id AND c.command_id=e.command_id AND c.lane='task-execution:'||e.session_id) OR (e.state<>'waiting-input' AND {JOINED}))"
    )
});
/// Why a message of an Intern ended that its thread never began: a person
/// removed it, or the thread was archived. (Or its computer was deleted,
/// `transitions::DELETED`.)
pub(in crate::runtime) const REMOVED: &str = "removed-before-sent";
const ARCHIVED: &str = "archived-before-sent";

/// A report that waits for another message's turn is looked at when that turn
/// ends or waits for a person (`queue_intern_reports_tx`), which may be weeks
/// away on a computer that sleeps. This is how rarely it is looked at besides.
const UNTIL_TOLD: i64 = 3_600_000;

/// The turn a report is about, as it reads now.
struct Turn {
    command: String,
    state: String,
    error: Option<String>,
    ended: Option<i64>,
}

/// Whether the turn of execution row `e` started, or may have: of one that
/// its computer took and lost or went silent on, a runtime up to 0.29.4 can't
/// say that it did not (`acted` NULL).
const BEGAN: &str = "(e.started_at IS NOT NULL OR (e.acted IS NULL AND e.runtime_generation IS NOT NULL AND (e.state='outcome-unknown' OR e.error_code IS NOT DISTINCT FROM 'stalled')))";

/// Queues the report of each of thread `$1`'s attempts `$3` (NULL: of all)
/// whose turn is over or waits for input, as the attempt reads now. One that
/// waited and then ended reports both; the same end reports once, whoever saw
/// it first. An attempt that runs again has let go of its message
/// (`transitions::retry_tx`) and reports nothing: its next one does.
fn queue_reports() -> String {
    format!(
        "INSERT INTO zuse_rust_zapper_thread_reports(child_workspace,command_id,state,error_code,created_at,due_at) SELECT e.workspace_id,e.command_id||':'||e.state,e.state,e.error_code,e.updated_at,$2 FROM zuse_rust_task_command_execution e WHERE e.workspace_id=$1 AND ($3::text[] IS NULL OR e.command_id=ANY($3)) AND EXISTS(SELECT 1 FROM zuse_rust_zapper_threads WHERE child_workspace=$1) AND e.state IN ('completed','cancelled','failed','outcome-unknown','waiting-input') AND (e.message_id IS NOT NULL OR e.state NOT IN ('failed','outcome-unknown')) AND {} ON CONFLICT DO NOTHING",
        *TURN_COMMAND
    )
}

/// These messages of thread `child` (by queue id) ended while they waited:
/// queues the report of each that its Intern sent. They have no attempt, so
/// nothing else tells of them, and the Intern would count on them for good.
/// Runs in the transaction that ended them.
pub(in crate::runtime) async fn never_begun_tx(
    tx: &mut Transaction<'_, Postgres>,
    child: &str,
    queued: &[String],
    code: &str,
    now: i64,
) -> Result<(), ApiError> {
    if queued.is_empty() || !crate::db::schema::present_in(&mut **tx, THREADS_SCHEMA).await? {
        return Ok(());
    }
    sqlx::query("INSERT INTO zuse_rust_zapper_thread_reports(child_workspace,command_id,state,error_code,created_at,due_at) SELECT DISTINCT q.workspace_id,q.queue_id||':cancelled','cancelled',$3,$4::bigint,$4::bigint FROM zuse_rust_task_command_queue q JOIN zuse_rust_zapper_threads t ON t.child_workspace=q.workspace_id WHERE q.workspace_id=$1 AND q.queue_id=ANY($2) AND q.state='deleted' AND q.origin=$5 ON CONFLICT DO NOTHING")
        .bind(child)
        .bind(queued)
        .bind(code)
        .bind(now)
        .bind(super::messages::Origin::OwnThread.as_str())
        .execute(&mut **tx)
        .await?;
    Ok(())
}

/// The computer `child` is archived. When it runs an Intern's thread, what the
/// Intern sent and the thread has not begun ends here: the Intern hears that
/// it was not done, and may give the work to another thread.
pub(in crate::runtime) async fn archived_tx(
    tx: &mut Transaction<'_, Postgres>,
    child: &str,
    now: i64,
) -> Result<(), ApiError> {
    if !crate::db::schema::present_in(&mut **tx, THREADS_SCHEMA).await? {
        return Ok(());
    }
    let thread: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM zuse_rust_zapper_threads WHERE child_workspace=$1)",
    )
    .bind(child)
    .fetch_one(&mut **tx)
    .await?;
    if !thread {
        return Ok(());
    }
    let waited = super::messages::transitions::withdraw_tx(&mut **tx, child, None, now).await?;
    never_begun_tx(tx, child, &waited, ARCHIVED, now).await
}

/// An Intern's worker thread: its own computer (`child`) and the coordinator
/// conversation on the Intern's computer (`parent`) that hears back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ThreadLink {
    pub child: String,
    pub parent: String,
    pub coordinator_chat: String,
    pub intern_id: String,
    pub worker_chat: String,
    pub name: String,
    pub initial_delivery: String,
}

/// What a report says in words. The Intern decides from it whether to send the
/// thread on, hand the work out again or leave it. `began`: the turn started,
/// or may have ([`BEGAN`]).
fn what_happened(state: &str, error: Option<&str>, began: bool, archived: bool) -> &'static str {
    let lost = FailureClass::from_error_code(error) == Some(FailureClass::RuntimeLost);
    match state {
        "waiting-input" => "The thread is waiting for an answer on its own computer.",
        "completed" => "The thread finished a turn on its own computer.",
        "cancelled" if error == Some("computer-deleted") => {
            "The thread was deleted with its computer. There is no result."
        }
        "cancelled" if error == Some(REMOVED) => {
            "A person removed this message before the thread began it, so nothing was done with it."
        }
        "cancelled" if error == Some(ARCHIVED) => {
            "The thread was archived before it began this message, so nothing was done with it."
        }
        "cancelled" if error != Some("command-expired") => {
            "The thread's turn was stopped. It does not go on by itself."
        }
        _ if archived => {
            "The thread was archived before its turn ended. Part of the work may be done, and the turn does not go on by itself."
        }
        _ if !began => {
            "The thread never started on this message, so nothing was done. Send it again, or give the work to another thread."
        }
        _ if lost => {
            "The thread's computer was lost during the turn. Part of the work may be done, and the turn does not go on by itself. Look at the thread, then send it a message to go on, or give the work to another thread."
        }
        _ if error == Some(FailureClass::Stalled.as_str()) => {
            "The thread stopped showing progress, so its turn was ended. Part of the work may be done, and the turn does not go on by itself. Look at the thread, then send it a message to go on, or give the work to another thread."
        }
        _ => "The thread's turn failed. It does not go on by itself.",
    }
}

impl RuntimeControl {
    pub(crate) async fn validate_intern_thread(
        &self,
        parent: &str,
        link: &InternThread,
    ) -> Result<(), ApiError> {
        let valid = |s: &str| !s.is_empty() && s.len() <= 512 && !s.chars().any(char::is_control);
        if !valid(&link.intern_id)
            || !valid(&link.coordinator_chat_id)
            || !valid(&link.worker_chat_id)
            || !valid(&link.name)
            || link.name.len() > 256
        {
            return Err(ApiError::bad_request("zapper_thread_invalid"));
        }
        let registered: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM zuse_rust_task_command_sessions WHERE workspace_id=$1 AND session_id=$2 AND state='active')")
            .bind(parent)
            .bind(&link.coordinator_chat_id)
            .fetch_one(&self.pool)
            .await?;
        if !registered {
            return Err(ApiError::bad_request("zapper_thread_coordinator_unknown"));
        }
        Ok(())
    }

    /// Remember that `child` works for an Intern on `parent`. The coordinator
    /// chat must be a conversation registered on that computer.
    pub(crate) async fn link_intern_thread(
        &self,
        parent: &str,
        child: &str,
        link: &InternThread,
        initial_delivery: &str,
        now: i64,
    ) -> Result<(), ApiError> {
        self.validate_intern_thread(parent, link).await?;
        let mut tx = self.pool.begin().await?;
        // Progress takes the same computer lock. Whichever wins, either the
        // live progress path or the backfill below records every ended turn.
        locked_workspace(&mut tx, child).await?;
        sqlx::query("INSERT INTO zuse_rust_zapper_threads(child_workspace,parent_workspace,coordinator_chat,zapper_id,worker_chat,name,initial_delivery,created_at) VALUES($1,$2,$3,$4,$5,$6,$7,$8) ON CONFLICT(child_workspace) DO NOTHING")
            .bind(child)
            .bind(parent)
            .bind(&link.coordinator_chat_id)
            .bind(&link.intern_id)
            .bind(&link.worker_chat_id)
            .bind(&link.name)
            .bind(initial_delivery)
            .bind(now)
            .execute(&mut *tx)
            .await?;
        if crate::db::schema::present_in(
            &mut *tx,
            "SELECT to_regclass('zuse_rust_task_command_execution') IS NOT NULL",
        )
        .await?
        {
            sqlx::query(&queue_reports())
                .bind(child)
                .bind(now)
                .bind(None::<Vec<String>>)
                .bind(NEVER_SENT)
                .execute(&mut *tx)
                .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    /// The thread `child` runs for an Intern, if it runs one.
    pub(crate) async fn intern_thread_link(
        &self,
        child: &str,
    ) -> Result<Option<ThreadLink>, ApiError> {
        if !crate::db::schema::present_in(&mut *self.pool.acquire().await?, THREADS_SCHEMA).await? {
            return Ok(None);
        }
        let row: Option<(String, String, String, String, String, String, String)> = sqlx::query_as("SELECT child_workspace,parent_workspace,coordinator_chat,zapper_id,worker_chat,name,initial_delivery FROM zuse_rust_zapper_threads WHERE child_workspace=$1")
            .bind(child)
            .fetch_optional(&self.pool)
            .await?;
        Ok(row.map(
            |(child, parent, coordinator_chat, intern_id, worker_chat, name, initial_delivery)| {
                ThreadLink {
                    child,
                    parent,
                    coordinator_chat,
                    intern_id,
                    worker_chat,
                    name,
                    initial_delivery,
                }
            },
        ))
    }

    /// The thread `child` runs for an Intern on computer `parent`: only that
    /// Intern's computer may wake, message without choosing an agent, or
    /// archive it.
    pub(crate) async fn intern_thread_of(
        &self,
        parent: &str,
        child: &str,
    ) -> Result<Option<ThreadLink>, ApiError> {
        Ok(self
            .intern_thread_link(child)
            .await?
            .filter(|link| link.parent == parent))
    }

    /// These attempts of `child` ended, or wait for input: queue what its
    /// Intern hears, when it works for one. Only a command that ran a turn
    /// reports: answering the thread's question is not the end of its turn.
    /// Runs in the transaction that wrote their state; for an end that is
    /// [`Self::ended_tx`], whoever ended them. A report of the thread that
    /// waits for one of them is looked at again now.
    pub(in crate::runtime) async fn queue_intern_reports_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        child: &str,
        commands: &[String],
        now: i64,
    ) -> Result<(), ApiError> {
        if commands.is_empty() || !crate::db::schema::present_in(tx, THREADS_SCHEMA).await? {
            return Ok(());
        }
        sqlx::query(&queue_reports())
            .bind(child)
            .bind(now)
            .bind(commands)
            .bind(NEVER_SENT)
            .execute(&mut **tx)
            .await?;
        sqlx::query("UPDATE zuse_rust_zapper_thread_reports SET due_at=$2 WHERE child_workspace=$1 AND attempts=0")
            .bind(child)
            .bind(now)
            .execute(&mut **tx)
            .await?;
        Ok(())
    }

    /// How the turn of `command` ended. Runtimes up to 0.29.4 end a message as
    /// stopped when another one joins its turn: then it is the turn of the one
    /// that joined, which may not be over. `None`: the computer has not said
    /// yet whether one joined.
    async fn turn_of(&self, child: &str, command: &str) -> Result<Option<Turn>, ApiError> {
        let mut command = command.to_owned();
        let mut before = vec![];
        loop {
            let row: Option<(String, Option<String>, String, i64, Option<i64>)> = sqlx::query_as("SELECT state,error_code,session_id,COALESCE(started_at,created_at),finished_at FROM zuse_rust_task_command_execution WHERE workspace_id=$1 AND command_id=$2")
                .bind(child).bind(&command).fetch_optional(&self.pool).await?;
            // Gone with its computer: the report's own word stands.
            let Some((state, error, session, began, ended)) = row else {
                let (state, error, ended) = ("cancelled".into(), None, None);
                return Ok(Some(Turn {
                    command,
                    state,
                    error,
                    ended,
                }));
            };
            if state == "cancelled"
                && error.as_deref() == Some("turn-interrupted")
                && !crate::intern_chat::stopped_by_person(&self.pool, child, &session, began)
                    .await?
                && let Some(joined) =
                    super::messages::legacy::another_joined(&self.pool, child, &command).await?
                && !before.contains(&joined.command)
            {
                if !joined.started {
                    return Ok(None);
                }
                before.push(std::mem::replace(&mut command, joined.command));
                continue;
            }
            return Ok(Some(Turn {
                command,
                state,
                error,
                ended,
            }));
        }
    }

    /// Whether the reply of turn `turn` is among the newest `limit` messages
    /// stored for the conversation `session` of `child`, and finished.
    async fn thread_reply_stored(
        &self,
        child: &str,
        session: &str,
        turn: &str,
        limit: i64,
    ) -> Result<bool, ApiError> {
        let newest: Vec<(String, i64, String)> = sqlx::query_as("SELECT w.account_id,m.message_sequence,m.ciphertext FROM zuse_rust_task_history_messages m JOIN api_cloud_workspaces w USING(workspace_id) WHERE m.workspace_id=$1 AND m.session_id=$2 ORDER BY m.message_sequence DESC LIMIT $3")
            .bind(child)
            .bind(session)
            .bind(limit)
            .fetch_all(&self.pool)
            .await?;
        for (owner, sequence, ciphertext) in newest {
            // An entry that can't be read is not a reply the Intern can read.
            let Some(entry) = self
                .master
                .open_api(
                    &super::task_history::history_context(&owner, child, session, Some(sequence)),
                    &ciphertext,
                )
                .ok()
                .and_then(|plain| serde_json::from_slice::<Value>(&plain).ok())
            else {
                continue;
            };
            if entry["id"] == turn && entry["role"] == "assistant" {
                return Ok(entry["status"] != "streaming");
            }
        }
        Ok(false)
    }

    pub(super) async fn intern_reports_stored(&self) -> Result<bool, ApiError> {
        Ok(crate::db::schema::present(&self.pool, THREADS_SCHEMA).await?)
    }

    /// Post one due report into its coordinator chat. Returns whether one was
    /// handled, so a sweep can run until none is due.
    pub async fn deliver_intern_reports_once(&self, now: i64) -> Result<bool, ApiError> {
        if !crate::db::schema::present_in(&mut *self.pool.acquire().await?, THREADS_SCHEMA).await? {
            return Ok(false);
        }
        let due: Option<(String, String, String, Option<String>, i32, i64, i64)> = sqlx::query_as("SELECT child_workspace,command_id,state,error_code,attempts,created_at,due_at FROM zuse_rust_zapper_thread_reports WHERE due_at<=$1 ORDER BY due_at LIMIT 1")
            .bind(now)
            .fetch_optional(&self.pool)
            .await?;
        let Some((child, command, state, error, attempts, created, was_due)) = due else {
            return Ok(false);
        };
        let done = || async {
            sqlx::query("DELETE FROM zuse_rust_zapper_thread_reports WHERE child_workspace=$1 AND command_id=$2")
                .bind(&child)
                .bind(&command)
                .execute(&self.pool)
                .await
        };
        let Some(ThreadLink {
            parent,
            coordinator_chat: coordinator,
            intern_id: intern,
            worker_chat: worker,
            name,
            initial_delivery,
            ..
        }) = self.intern_thread_link(&child).await?
        else {
            done().await?;
            return Ok(true);
        };
        let row: Option<Value> = crate::db::chat_row::optional(
            &self.pool,
            &parent,
            None,
            crate::db::chat_row::Lock::None,
        )
        .await?;
        let Some(row) = row else {
            done().await?;
            return Ok(true);
        };
        // Looked at again after a tenth of the time it has waited, at most
        // `most`. Not when the turn it waits for ended while this looked.
        let later = |most: i64| {
            let (child, command) = (&child, &command);
            async move {
                sqlx::query("UPDATE zuse_rust_zapper_thread_reports SET due_at=$3 WHERE child_workspace=$1 AND command_id=$2 AND due_at=$4")
                .bind(child)
                .bind(command)
                .bind(now + ((now - created) / 10).clamp(1_000, most))
                .bind(was_due)
                .execute(&self.pool)
                .await
            }
        };
        let sent = command
            .rsplit_once(':')
            .map_or(command.as_str(), |(turn, _)| turn);
        // Another message may have joined the turn, which goes on. Then the
        // Intern hears how that ends, and before that when it waits for input.
        let (mut turn, mut state, mut error, mut ended) = (sent.to_owned(), state, error, created);
        let mut over = true;
        if state == "cancelled" && error.as_deref() == Some("turn-interrupted") {
            match self.turn_of(&child, sent).await? {
                Some(now_of) if now_of.command == sent => {}
                Some(now_of) if now_of.ended.is_some() || now_of.state == "waiting-input" => {
                    over = now_of.ended.is_some();
                    ended = now_of.ended.unwrap_or(now);
                    (turn, state, error) = (now_of.command, now_of.state, now_of.error);
                }
                _ => {
                    later(UNTIL_TOLD).await?;
                    return Ok(true);
                }
            }
        }
        let turn = turn.as_str();
        // The execution turn id is the assistant message id, not the command
        // id. Keep it in the report so delayed delivery cannot read a later turn.
        // A message the agent took just as the turn ended names no reply: its
        // is that turn's.
        let ran: Option<(Option<String>, String, Option<String>, bool, bool)> = sqlx::query_as(&format!("SELECT COALESCE(e.turn_id,CASE WHEN {JOINED} THEN (SELECT o.turn_id FROM zuse_rust_task_command_execution o WHERE o.workspace_id=e.workspace_id AND o.session_id=e.session_id AND o.turn_id IS NOT NULL AND o.started_at<=e.finished_at ORDER BY o.started_at DESC LIMIT 1) END),e.session_id,e.storage_incarnation_id,{BEGAN},w.desired_state='archived' FROM zuse_rust_task_command_execution e JOIN api_cloud_workspaces w USING(workspace_id) WHERE e.workspace_id=$1 AND e.command_id=$2"))
            .bind(&child).bind(turn).fetch_optional(&self.pool).await?;
        let (began, archived) = ran
            .as_ref()
            .map_or((true, false), |(.., began, archived)| (*began, *archived));
        // A deleted computer's conversation can't be read.
        let reply = ran
            .filter(|_| error.as_deref() != Some(super::messages::transitions::DELETED))
            .and_then(|(reply, session, disk, ..)| Some((reply?, session, disk)));
        // The worker says that its turn ended before it stores what the turn
        // wrote. Posted in between, the report starts a coordinator turn that
        // finds no reply. So it waits, however slow the worker is, until the
        // reply is there or the worker's computer can't store it any more.
        let mut lost = false;
        if let Some((reply, session, disk)) = &reply
            && state == "completed"
        {
            let worker: Value = crate::db::chat_row::optional(
                &self.pool,
                &child,
                None,
                crate::db::chat_row::Lock::None,
            )
            .await?
            .unwrap_or_default();
            // Asked before the reply is looked for: one stored just before
            // the computer stopped is found.
            lost = self.heard_the_last_of(&worker, disk.as_deref(), ended, now);
            // A new reply is among the newest messages. The last look is at
            // all of them: the conversation may have long gone past the turn.
            let newest = if lost { i64::MAX } else { 64 };
            if self
                .thread_reply_stored(&child, session, reply, newest)
                .await?
            {
                lost = false;
            } else if !lost {
                later(10_000).await?;
                return Ok(true);
            }
        }
        // An Intern told "completed" would look for a reply that never comes,
        // and start the work again.
        let (state, error, reply) = if lost {
            (
                "failed".to_owned(),
                Some(FailureClass::RuntimeLost.as_str().to_owned()),
                None,
            )
        } else {
            (state, error, reply)
        };
        // Stopped before it started: to the Intern a Stop is a Stop.
        let state = if error.as_deref() == Some(FailureClass::Stopped.as_str()) {
            "cancelled".to_owned()
        } else {
            state
        };
        let reply = reply.map(|(reply, ..)| reply);
        let delivery: Option<String> = sqlx::query_scalar("SELECT a.command_id FROM zuse_rust_task_command_actions a JOIN zuse_rust_task_command_queue q ON q.workspace_id=a.workspace_id AND q.session_id=a.session_id AND q.queue_id=a.acceptance->>'id' WHERE q.workspace_id=$1 AND (q.claimed_command_id=$2 OR q.queue_id=$2 AND q.state='deleted') ORDER BY a.created_at LIMIT 1")
            .bind(&child).bind(sent).fetch_optional(&self.pool).await?;
        let delivery = delivery
            .as_deref()
            .or_else(|| (sent == launch_command_id(&child)).then_some(initial_delivery.as_str()))
            .unwrap_or_default();
        let body = format!(
            "Status: {state}{}\nTurn: {turn}\nDelivery: {delivery}\nReply: {}\n{}",
            error
                .as_deref()
                .map(|e| format!(" ({e})"))
                .unwrap_or_default(),
            reply.as_deref().unwrap_or_default(),
            if lost {
                "The thread's computer was lost before it stored the turn's reply. There is no result."
            } else {
                what_happened(&state, error.as_deref(), began, archived)
            }
        );
        let text = from_sender(
            &InternSender {
                intern_id: intern,
                chat_id: worker,
                name,
                avatar: None,
                person: None,
                activity: true,
            },
            &body,
        );
        // Told before the turn is over, it is a report of its own.
        let told = if over {
            command.clone()
        } else {
            format!("{turn}:{state}")
        };
        let id = format!("zapper-report-{}", hash(&format!("{child}\n{told}")));
        let message = super::messages::NewMessage {
            session: coordinator,
            command: id.clone(),
            id: format!("{id}-message"),
            input: wire::Input::text(text),
            origin: super::messages::Origin::Report,
        };
        let result = match Self::computer_access(&row) {
            Ok(access) => match self.accept_message(&parent, &access, message, now).await {
                Ok(_) => {
                    queue_worker_replies(
                        &self.pool,
                        &self.master,
                        &child,
                        &told,
                        &format!("{id}-message"),
                        now,
                    )
                    .await
                }
                Err(error) => Err(error),
            },
            Err(error) => Err(error),
        };
        match result {
            Ok(()) if over => {
                done().await?;
            }
            // Posting it again changes nothing.
            Ok(()) => {
                later(UNTIL_TOLD).await?;
            }
            // The coordinator chat or its access is gone: it can never land.
            Err(error)
                if matches!(error.status.as_u16(), 400 | 403 | 404)
                    || attempts + 1 >= MAX_ATTEMPTS =>
            {
                tracing::warn!(code = error.code, "Intern thread report dropped");
                done().await?;
            }
            Err(error) => {
                tracing::debug!(code = error.code, "Intern thread report deferred");
                let backoff = 1000i64 << attempts.clamp(0, 16);
                sqlx::query("UPDATE zuse_rust_zapper_thread_reports SET attempts=attempts+1,due_at=$3 WHERE child_workspace=$1 AND command_id=$2")
                    .bind(&child)
                    .bind(&command)
                    .bind(now + backoff.min(10 * 60 * 1000))
                    .execute(&self.pool)
                    .await?;
            }
        }
        Ok(true)
    }
}

/// The coordinator turn that spawned a worker thread, resolved once from
/// runtime-owned tables before fanning out to external chat adapters.
pub(crate) struct WorkerReportOrigin {
    pub child_workspace: String,
    pub parent_workspace: String,
    pub coordinator_chat: String,
    pub intern_id: String,
    pub origin_message: String,
    pub thread_created_at: i64,
    pub report_id: String,
    pub reply_message: String,
    pub now: i64,
}

/// Resolve the originating coordinator message for `child` from runtime tables,
/// then notify every external chat adapter (Slack, Discord) across the sink seam.
pub(crate) async fn queue_worker_replies(
    pool: &sqlx::PgPool,
    master: &crate::crypto::MasterKey,
    child: &str,
    report: &str,
    reply_message: &str,
    now: i64,
) -> Result<(), ApiError> {
    use sqlx::Row;
    let Some(row) = sqlx::query(
        "SELECT t.parent_workspace,t.coordinator_chat,t.zapper_id,t.created_at,e.message_id AS origin_message \
         FROM zuse_rust_zapper_threads t \
         JOIN LATERAL ( \
             SELECT message_id FROM zuse_rust_task_command_execution \
             WHERE workspace_id=t.parent_workspace AND session_id=t.coordinator_chat \
               AND message_id IS NOT NULL AND created_at<=t.created_at \
             ORDER BY created_at DESC LIMIT 1 \
         ) e ON true \
         WHERE t.child_workspace=$1",
    )
    .bind(child)
    .fetch_optional(pool)
    .await?
    else {
        return Ok(());
    };
    let origin = WorkerReportOrigin {
        child_workspace: child.to_owned(),
        parent_workspace: row.get("parent_workspace"),
        coordinator_chat: row.get("coordinator_chat"),
        intern_id: row.get("zapper_id"),
        origin_message: row.get("origin_message"),
        thread_created_at: row.get("created_at"),
        report_id: report.to_owned(),
        reply_message: reply_message.to_owned(),
        now,
    };
    crate::slack::queue_worker_reply(pool, master, &origin).await?;
    crate::discord::queue_worker_reply(pool, master, &origin).await?;
    Ok(())
}
