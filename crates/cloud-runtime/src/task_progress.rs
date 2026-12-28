//! A durable factual progress outbox; never a command replay mechanism.
use crate::Authority;
use crate::mailbox::Start;
use anyhow::{Result, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{
        Arc, LazyLock, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::sync::{Notify, broadcast, watch};
use tokio_util::sync::CancellationToken;
use zuse_engine::{
    EngineCore, JournaledEvent,
    execution_progress::{Fact, State},
};
use zuse_message_trace::{Event, Ids};
use zuse_protocol::{
    AgentEvent,
    cloud::CloudRuntimeBootstrap,
    cloud_commands::CloudSessionCommand,
    cloud_task_commands::{ExecutionState, Progress},
    session_commands::SessionCommandPayload,
};
static PROCESS: LazyLock<String> = LazyLock::new(|| uuid::Uuid::new_v4().to_string());
/// What a turn this computer started itself is kept under, where a command
/// the server sealed has its fingerprint: nobody sealed it, and the engine's
/// mailbox does not know it.
const SELF_STARTED: &str = "self-started";
/// How the engine names the turn an automation starts, and its command
/// (`crates/engine/src/automations/mod.rs`): each ends in the run's id.
const AUTOMATION_MESSAGE: &str = "automation-message:";
const AUTOMATION_COMMAND: &str = "automation-command:";
pub struct Publisher {
    database: PathBuf,
    workspace: String,
    generation: i64,
    disk: String,
    changed: Notify,
    fatal: AtomicBool,
    /// Reads turn liveness for heartbeats. Weak: the engine's observer
    /// already holds this publisher.
    core: std::sync::Weak<EngineCore>,
    /// The last background-work report said work was live, so the next one
    /// must report its end even when there is nothing left to report.
    background_live: AtomicBool,
    /// Commands a crashed process left that no agent got: they run once the
    /// server confirms it still wants them ([`Self::confirm_carried`]).
    unconfirmed: std::sync::Mutex<Vec<(String, String, String)>>,
    /// One listener per conversation on its agent's events, opened once: each
    /// turn's listeners start from it at no cost.
    events: Mutex<HashMap<String, broadcast::Receiver<JournaledEvent>>>,
    /// By command: what its running turn's agent has done since the last
    /// report, until the turn acts or ends ([`Self::watch`]).
    unacted: Mutex<HashMap<String, broadcast::Receiver<JournaledEvent>>>,
    /// Commands whose launch waits for the server to take their start
    /// ([`Self::started`]).
    unlaunched: std::sync::Mutex<std::collections::BTreeSet<String>>,
}
impl Publisher {
    /// Open after a cold start: see [`Self::open_with`].
    pub fn open(
        database: &Path,
        boot: &CloudRuntimeBootstrap,
        core: &Arc<EngineCore>,
    ) -> Result<Arc<Self>> {
        Self::open_with(database, boot, core, Start::Cold)
    }
    /// Open the outbox for a process that began with `start`, settling the
    /// commands an earlier process left unfinished.
    pub fn open_with(
        database: &Path,
        boot: &CloudRuntimeBootstrap,
        core: &Arc<EngineCore>,
        start: Start,
    ) -> Result<Arc<Self>> {
        ensure!(
            boot.extra.get("commandAdmissionVersion") == Some(&json!(2)),
            "task_progress_protocol_required"
        );
        let disk = boot
            .runtime_storage
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("task_progress_storage_required"))?
            .storage_incarnation_id
            .clone();
        let out = Arc::new(Self {
            database: database.into(),
            workspace: boot.workspace_id.clone(),
            generation: boot.runtime_generation,
            disk,
            changed: Notify::new(),
            fatal: AtomicBool::new(false),
            unlaunched: Default::default(),
            core: Arc::downgrade(core),
            background_live: AtomicBool::new(false),
            unconfirmed: std::sync::Mutex::default(),
            events: Mutex::default(),
            unacted: Mutex::default(),
        });
        // No turn on a cloud computer runs unwatched: one whose agent goes
        // quiet with nothing in flight ends as `stalled` (a long tool call is
        // in flight and keeps it alive). Agents with their own window keep it.
        if let Some(window) = turn_stall_window() {
            let _ = core.chat_runtime.set_turn_stall_fallback(window);
        }
        let mut db = out.connect()?;
        db.execute_batch("CREATE TABLE IF NOT EXISTS zuse_task_execution_progress(command_id TEXT PRIMARY KEY,workspace_id TEXT NOT NULL,session_id TEXT NOT NULL,message_id TEXT,fingerprint TEXT NOT NULL,generation INTEGER NOT NULL,disk TEXT NOT NULL,process_nonce TEXT NOT NULL,state TEXT NOT NULL,revision INTEGER NOT NULL,assistant_id TEXT);CREATE UNIQUE INDEX IF NOT EXISTS zuse_task_execution_mid ON zuse_task_execution_progress(workspace_id,session_id,message_id) WHERE message_id IS NOT NULL;CREATE TABLE IF NOT EXISTS zuse_task_execution_outbox(ordinal INTEGER PRIMARY KEY AUTOINCREMENT,command_id TEXT NOT NULL,revision INTEGER NOT NULL,body TEXT NOT NULL,UNIQUE(command_id,revision));")?;
        // A question carried onto another generation or disk belongs to a turn
        // the server has already closed. Resuming it could only break the
        // fence in `record`, which stops the runtime, so it ends here with its
        // card. A replaced computer normally ends it in its own last shutdown
        // (`lifecycle::hold`); this covers a disk copied without one.
        let replaced: Vec<(String, String)> = {
            let mut rows = db.prepare("SELECT session_id,message_id FROM zuse_task_execution_progress WHERE workspace_id=?1 AND (generation<>?2 OR disk<>?3) AND message_id IS NOT NULL")?;
            rows.query_map(params![out.workspace, out.generation, out.disk], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })?
            .collect::<rusqlite::Result<_>>()?
        };
        for (session, message) in &replaced {
            match core.chat_runtime.end_carried_question(session, message) {
                Ok(true) => tracing::info!(%session, "question from a replaced computer dropped"),
                Ok(false) => {}
                Err(error) => {
                    tracing::warn!(%session, %error, "question from a replaced computer left open");
                }
            }
        }
        // Commands of this computer from before it was started again, that have
        // no end or an unsent report: this generation settles and reports them.
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS zuse_task_execution_adopted(command_id TEXT PRIMARY KEY);",
        )?;
        // Whether a command's turn has acted (see `Progress::acted`). Its own
        // table, so a runtime from before it still reads and writes this
        // store; a command without a row was registered by one, and what its
        // turn did is not known.
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS zuse_task_execution_acted(command_id TEXT PRIMARY KEY,acted INTEGER NOT NULL);",
        )?;
        // Turns this computer started itself that the server has not been
        // told of yet ([`Self::announce`]).
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS zuse_task_execution_self_started(command_id TEXT PRIMARY KEY);",
        )?;
        if start == Start::Redeliver {
            let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            tx.execute("INSERT OR IGNORE INTO zuse_task_execution_adopted SELECT command_id FROM zuse_task_execution_progress p WHERE workspace_id=?1 AND generation<?2 AND disk=?3 AND (state IN ('queued','starting','running','waiting-input') OR EXISTS(SELECT 1 FROM zuse_task_execution_outbox o WHERE o.command_id=p.command_id))",params![out.workspace,out.generation,out.disk])?;
            tx.execute("UPDATE zuse_task_execution_progress SET generation=?2 WHERE workspace_id=?1 AND generation<?2 AND disk=?3 AND command_id IN (SELECT command_id FROM zuse_task_execution_adopted)",params![out.workspace,out.generation,out.disk])?;
            tx.commit()?;
        }
        // An admission ACK is not proof of execution. A cold process may have
        // died with an admitted local queue entry, so retire that entry before
        // recording uncertainty; opening the preparation gate must never replay it.
        let lost: Vec<(String, String, String, Option<String>, String)> = {
            let mut rows = db.prepare("SELECT command_id,session_id,fingerprint,message_id,state FROM zuse_task_execution_progress WHERE workspace_id=?1 AND generation=?2 AND disk=?3 AND process_nonce<>?4 AND state IN ('starting','running','waiting-input')")?;
            let collected = rows
                .query_map(
                    params![out.workspace, out.generation, out.disk, PROCESS.as_str()],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
                )?
                .collect::<rusqlite::Result<_>>()?;
            collected
        };
        // A turn waiting for the answer to a question the runtime update
        // carried is not lost: it still waits, and its answer resumes it
        // under the same message. This process owns it now.
        let (carried, stale): (Vec<_>, Vec<_>) =
            lost.into_iter()
                .partition(|(_, session, _, message, state)| {
                    state == "waiting-input"
                        && message.as_ref().is_some_and(|message| {
                            core.chat_runtime.carries_question_of(session, message)
                        })
                });
        for (command, ..) in &carried {
            db.execute(
                "UPDATE zuse_task_execution_progress SET process_nonce=?2 WHERE command_id=?1",
                params![command, PROCESS.as_str()],
            )?;
        }
        let stale: Vec<(String, String, String)> = stale
            .into_iter()
            .map(|(command, session, fingerprint, ..)| (command, session, fingerprint))
            .collect();
        // After a planned update swap the previous process closed execution
        // before it stopped, so a command it admitted that no drain claimed
        // never reached an agent. It is carried, and runs once here, instead
        // of ending "outcome unknown" with no reply (ZUSE-303). A claimed
        // command keeps the quarantine: its agent may have started it. The
        // claim is durable, so after a crash the same rule holds.
        let (carried, stale): (Vec<_>, Vec<_>) = if start.carries() {
            let mut carried = Vec::new();
            let mut lost = Vec::new();
            for row in stale {
                if row.2 != SELF_STARTED && unstarted(&db, core, &row)? {
                    carried.push(row);
                } else {
                    lost.push(row);
                }
            }
            (carried, lost)
        } else {
            (Vec::new(), stale)
        };
        for (command, session, _) in &carried {
            db.execute(
                "UPDATE zuse_task_execution_progress SET process_nonce=?2 WHERE command_id=?1",
                params![command, PROCESS.as_str()],
            )?;
            // Open its conversation so the first drain after preparation runs it.
            core.chat_runtime.reopen(session)?;
            tracing::info!(%command, "Message admitted before a restart is carried");
        }
        if start == Start::Redeliver {
            *out.unconfirmed.lock().unwrap() = carried;
        }
        for (command, session, fingerprint) in &stale {
            // A turn started here is the engine's own to settle.
            if fingerprint != SELF_STARTED && core.workspace.chat(session)?.is_some() {
                core.chat_runtime
                    .quarantine(session, command, fingerprint)?;
            }
        }
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        for (command, _, _) in stale {
            out.append_tx(
                &tx,
                &command,
                ExecutionState::OutcomeUnknown,
                None,
                Some("runtime-process-lost"),
            )?;
        }
        tx.commit()?;
        let sink = out.clone();
        core.chat_runtime
            .set_execution_observer(Arc::new(move |fact| {
                sink.record(fact).map_err(|_| {
                    sink.fatal.store(true, Ordering::Release);
                    sink.changed.notify_one();
                    zuse_engine::EngineError::Other("runtime_execution_progress_unavailable".into())
                })
            }))?;
        Ok(out)
    }
    /// Ask the server, before any turn may start, whether it still wants what a
    /// crashed process left unstarted. It may have ended one while this
    /// computer was away, and offered it to the person again. One it does not
    /// confirm in time is reported lost instead of run.
    ///
    /// It also hears first what the crashed process lost, before this one asks
    /// for more: it sends that again, in its place before what came after.
    pub async fn confirm_carried(
        &self,
        authority: &Authority,
        updates: &watch::Receiver<CloudRuntimeBootstrap>,
        cancel: &CancellationToken,
    ) -> Result<()> {
        let carried = std::mem::take(&mut *self.unconfirmed.lock().unwrap());
        if carried.is_empty() && self.next()?.is_none() {
            return Ok(());
        }
        let mut db = self.connect()?;
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        for (command, ..) in &carried {
            // Starting, or one whose start the server took before the crash.
            let state: String = tx.query_row(
                "SELECT state FROM zuse_task_execution_progress WHERE command_id=?1",
                [command],
                |r| r.get(0),
            )?;
            let state = match state.as_str() {
                "running" => ExecutionState::Running,
                _ => ExecutionState::Starting,
            };
            self.append_report_tx(&tx, command, state, None, None, true)?;
        }
        tx.commit()?;
        let asked = async {
            let boot = updates.borrow().clone();
            crate::preparation::wait_startup_binding(&boot, updates.clone(), cancel).await?;
            loop {
                let boot = updates.borrow().clone();
                match self.flush(authority, &boot).await {
                    Ok(()) => return Ok(()),
                    Err(error) if crate::supervisor::retryable(&error) || renewal_fence(&error) => {
                        tokio::time::sleep(Duration::from_secs(1)).await
                    }
                    Err(error) => return Err(error),
                }
            }
        };
        let answered = match tokio::time::timeout(CONFIRM_CARRIED, asked).await {
            Ok(Ok(())) => true,
            Ok(Err(error)) => {
                tracing::warn!(%error, "The server did not confirm the messages left before a restart");
                false
            }
            Err(_) => false,
        };
        for row in &carried {
            let state: String = self.connect()?.query_row(
                "SELECT state FROM zuse_task_execution_progress WHERE command_id=?1",
                [&row.0],
                |r| r.get(0),
            )?;
            if !answered || !matches!(state.as_str(), "starting" | "running") {
                tracing::warn!(command = %row.0, state, answered, "Message left before a restart does not run");
                self.give_up(row)?;
            }
        }
        Ok(())
    }
    /// This command must never run here. A no-op on one that already ended.
    fn give_up(&self, (command, session, fingerprint): &(String, String, String)) -> Result<()> {
        if let Some(core) = self.core.upgrade()
            && fingerprint != SELF_STARTED
            && core.workspace.chat(session)?.is_some()
        {
            core.chat_runtime
                .quarantine(session, command, fingerprint)?;
        }
        let mut db = self.connect()?;
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        self.append_tx(
            &tx,
            command,
            ExecutionState::OutcomeUnknown,
            None,
            Some("runtime-process-lost"),
        )?;
        tx.commit()?;
        self.changed.notify_one();
        Ok(())
    }
    /// The server no longer takes reports for a command from before this
    /// computer was started again (one it gave up then, as a server without
    /// redelivery does). Drop them: they would hold up every later report.
    fn disowned(&self, report: &Progress, error: &anyhow::Error) -> Result<bool> {
        if error
            .downcast_ref::<crate::authority::Failure>()
            .is_none_or(|failure| failure.code != "cloud_task_progress_runtime_fenced")
        {
            return Ok(false);
        }
        let mut db = self.connect()?;
        let row: Option<(String, String, String)> = db.query_row("SELECT p.command_id,p.session_id,p.fingerprint FROM zuse_task_execution_progress p JOIN zuse_task_execution_adopted a USING(command_id) WHERE p.command_id=?1",[&report.command_id],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional()?;
        let Some(row) = row else {
            return Ok(false);
        };
        self.give_up(&row)?;
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        tx.execute(
            "DELETE FROM zuse_task_execution_outbox WHERE command_id=?1",
            [&row.0],
        )?;
        tx.commit()?;
        tracing::warn!(command = %row.0, "Reports dropped: the server gave this message up");
        Ok(true)
    }
    fn connect(&self) -> Result<Connection> {
        ensure!(self.database.is_file(), "task_progress_storage_missing");
        let db = Connection::open_with_flags(
            &self.database,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE,
        )?;
        db.busy_timeout(Duration::from_secs(5))?;
        db.pragma_update(None, "synchronous", "FULL")?;
        Ok(db)
    }
    pub fn register(&self, payload: &CloudSessionCommand, fingerprint: &str) -> Result<()> {
        let binding = payload
            .runtime_binding
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("task_progress_binding_required"))?;
        ensure!(binding.version == 2, "task_progress_protocol_required");
        let message = match &payload.payload {
            SessionCommandPayload::Run { message_id, .. } => Some(message_id.as_str()),
            SessionCommandPayload::Steer { message_id, .. } => Some(
                message_id
                    .as_deref()
                    .ok_or_else(|| anyhow::anyhow!("task_progress_message_required"))?,
            ),
            _ => None,
        };
        let mut db = self.connect()?;
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let prior:Option<(String,String,Option<String>,String,i64,String)>=tx.query_row("SELECT workspace_id,session_id,message_id,fingerprint,generation,disk FROM zuse_task_execution_progress WHERE command_id=?1",[&payload.command_id],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?))).optional()?;
        if let Some(prior) = prior {
            ensure!(
                prior
                    == (
                        self.workspace.clone(),
                        payload.session_id.clone(),
                        message.map(str::to_owned),
                        fingerprint.into(),
                        self.generation,
                        self.disk.clone()
                    ),
                "task_progress_identity_conflict"
            );
            return Ok(());
        }
        // The next attempt at a message: the one before lets go of its id. The
        // server sends another only when that one is over, so one that never
        // started here ends too, although nobody said so.
        if let Some(message) = message {
            let args = params![self.workspace, payload.session_id, message];
            tx.execute("DELETE FROM zuse_task_execution_outbox WHERE command_id IN (SELECT command_id FROM zuse_task_execution_progress WHERE workspace_id=?1 AND session_id=?2 AND message_id=?3 AND state IN ('queued','starting'))",args)?;
            tx.execute("UPDATE zuse_task_execution_progress SET message_id=NULL,state=CASE WHEN state IN ('queued','starting') THEN 'outcome-unknown' ELSE state END WHERE workspace_id=?1 AND session_id=?2 AND message_id=?3 AND state IN ('queued','starting','completed','failed','cancelled','outcome-unknown')",args)?;
        }
        tx.execute("INSERT INTO zuse_task_execution_progress VALUES(?1,?2,?3,?4,?5,?6,?7,?8,'queued',0,NULL)",params![payload.command_id,self.workspace,payload.session_id,message,fingerprint,self.generation,self.disk,PROCESS.as_str()])?;
        tx.execute(
            "INSERT INTO zuse_task_execution_acted VALUES(?1,0)",
            [&payload.command_id],
        )?;
        self.append_tx(
            &tx,
            &payload.command_id,
            ExecutionState::Starting,
            None,
            None,
        )?;
        tx.commit()?;
        self.changed.notify_one();
        if message.is_some() {
            // Opened here, off the turn's own path.
            let _ = self.listen(&payload.session_id);
        }
        Ok(())
    }
    /// Tell the server that the turn of `command` starts, and come back only
    /// once the server has taken it: the agent is launched after this, never
    /// before. A start the server never got is then a turn that never
    /// launched, so the server may run its message again; one it got is
    /// never run again by itself. While the server cannot be reached the
    /// turn waits. `false`: the server says the attempt is over (cancelled,
    /// given up, sent elsewhere), and it must not launch. A fence is an
    /// error, and no launch either.
    pub async fn started(
        &self,
        command: &str,
        authority: &Authority,
        updates: &watch::Receiver<CloudRuntimeBootstrap>,
    ) -> Result<bool> {
        {
            let mut db = self.connect()?;
            let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            self.append_tx(&tx, command, ExecutionState::Running, None, None)?;
            tx.commit()?;
        }
        self.unlaunched.lock().unwrap().insert(command.into());
        let taken = self.start_taken(command, authority, updates).await;
        self.unlaunched.lock().unwrap().remove(command);
        taken
    }
    /// Whether `command`'s admission ended while it still waited for the
    /// server to take its start (its lease ran out): it never launched. It is
    /// over here, and a start report not yet sent is withdrawn, so the server
    /// takes no start for a turn that will not launch.
    pub fn never_launched(&self, command: &str) -> Result<bool> {
        if !self.unlaunched.lock().unwrap().remove(command) {
            return Ok(false);
        }
        let mut db = self.connect()?;
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        tx.execute(
            "DELETE FROM zuse_task_execution_outbox WHERE command_id=?1",
            [command],
        )?;
        tx.execute(
            "UPDATE zuse_task_execution_progress SET state='outcome-unknown' WHERE command_id=?1",
            [command],
        )?;
        tx.commit()?;
        Ok(true)
    }
    /// A Stop reached `payload` before its conversation's queue had it: its
    /// turn is over, stopped by a person, and nothing of it ran.
    pub fn stopped_unsent(&self, payload: &CloudSessionCommand, fingerprint: &str) -> Result<()> {
        self.register(payload, fingerprint)?;
        self.unlaunched.lock().unwrap().remove(&payload.command_id);
        let (state, code) = execution_report(State::Cancelled);
        let mut db = self.connect()?;
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        self.append_tx(&tx, &payload.command_id, state, None, code)?;
        tx.commit()?;
        self.changed.notify_one();
        Ok(())
    }
    async fn start_taken(
        &self,
        command: &str,
        authority: &Authority,
        updates: &watch::Receiver<CloudRuntimeBootstrap>,
    ) -> Result<bool> {
        loop {
            ensure!(
                !self.fatal.load(Ordering::Acquire),
                "runtime_execution_progress_unavailable"
            );
            let boot = updates.borrow().clone();
            ensure!(
                boot.workspace_id == self.workspace && boot.runtime_generation == self.generation,
                "task_progress_runtime_fenced"
            );
            match self.flush(authority, &boot).await {
                Ok(()) => break,
                Err(error) if crate::supervisor::retryable(&error) || renewal_fence(&error) => {
                    tokio::time::sleep(Duration::from_secs(1)).await
                }
                Err(error) => return Err(error),
            }
        }
        let state: String = self.connect()?.query_row(
            "SELECT state FROM zuse_task_execution_progress WHERE command_id=?1",
            [command],
            |r| r.get(0),
        )?;
        Ok(state == "running")
    }
    fn record(self: &Arc<Self>, fact: &Fact) -> Result<()> {
        let mut db = self.connect()?;
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let command: Option<String> = if let Some(command) = &fact.command_id {
            tx.query_row("SELECT command_id FROM zuse_task_execution_progress WHERE command_id=?1 AND workspace_id=?2 AND session_id=?3 AND generation=?4 AND disk=?5",params![command,self.workspace,fact.chat_id,self.generation,self.disk],|r|r.get(0)).optional()?
        } else {
            tx.query_row("SELECT command_id FROM zuse_task_execution_progress WHERE workspace_id=?1 AND session_id=?2 AND message_id=?3 AND generation=?4 AND disk=?5",params![self.workspace,fact.chat_id,fact.message_id,self.generation,self.disk],|r|r.get(0)).optional()?
        };
        let command = match command {
            Some(command) => command,
            None => {
                // A turn this computer started itself was never admitted by
                // the server. A server command seen under another generation
                // or disk is a fence violation, not an internal turn.
                let known: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM zuse_task_execution_progress WHERE workspace_id=?1 AND session_id=?2 AND (command_id=?3 OR message_id=?4))",params![self.workspace,fact.chat_id,fact.command_id,fact.message_id],|r|r.get(0))?;
                ensure!(!known, "task_progress_unregistered_execution");
                // An Intern's own turn has nothing to report. An automation's
                // is kept from its first fact on, like a command the server
                // sealed: the server is told of it before its first report.
                let Some(run) = fact.message_id.strip_prefix(AUTOMATION_MESSAGE) else {
                    return Ok(());
                };
                let command = format!("{AUTOMATION_COMMAND}{run}");
                tx.execute("INSERT INTO zuse_task_execution_progress VALUES(?1,?2,?3,?4,?5,?6,?7,?8,'queued',0,NULL)",params![command,self.workspace,fact.chat_id,fact.message_id,SELF_STARTED,self.generation,self.disk,PROCESS.as_str()])?;
                tx.execute(
                    "INSERT INTO zuse_task_execution_acted VALUES(?1,0)",
                    [&command],
                )?;
                tx.execute(
                    "INSERT INTO zuse_task_execution_self_started VALUES(?1)",
                    [&command],
                )?;
                self.append_tx(&tx, &command, ExecutionState::Starting, None, None)?;
                command
            }
        };
        let (state, code) = execution_report(fact.state);
        // What the agent did since the last report belongs in this one: a
        // turn that acts and ends in one breath still ends as acted.
        let acted = self.acted_since(&command, state.terminal()) && acted_tx(&tx, &command)?;
        if acted {
            trace_tx(&tx, &command, Event::Acted, None);
        }
        self.append_report_tx(
            &tx,
            &command,
            state,
            fact.assistant_message_id.as_deref(),
            code,
            acted,
        )?;
        if !state.terminal() {
            self.watch_tx(&tx, &command, &fact.chat_id)?;
        }
        tx.commit()?;
        self.changed.notify_one();
        Ok(())
    }
    /// A new listener on the conversation's agent events from now on. `None`:
    /// they cannot be read.
    fn listen(&self, chat: &str) -> Option<broadcast::Receiver<JournaledEvent>> {
        let mut events = self.events.lock().unwrap();
        if let Some(open) = events.get(chat) {
            return Some(open.resubscribe());
        }
        let (_, open) = self
            .core
            .upgrade()?
            .sessions
            .subscribe(chat, u64::MAX)
            .ok()?;
        let listener = open.resubscribe();
        events.insert(chat.to_owned(), open);
        Some(listener)
    }
    /// Start watching a running turn for the first thing its agent does.
    /// Called from the turn's own fact, before the agent's next event is
    /// handled, so nothing it does is missed. A no-op on a turn that has
    /// acted, is watched, or whose record an earlier runtime left unknown.
    fn watch_tx(
        self: &Arc<Self>,
        tx: &rusqlite::Transaction<'_>,
        command: &str,
        chat: &str,
    ) -> Result<()> {
        let unacted: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM zuse_task_execution_acted WHERE command_id=?1 AND acted=0)",
            [command],
            |r| r.get(0),
        )?;
        let mut watched = self.unacted.lock().unwrap();
        if !unacted || watched.contains_key(command) {
            return Ok(());
        }
        let Some(mut events) = self.listen(chat) else {
            // Unwatched, so unknown, which the server reads as acted.
            tx.execute(
                "DELETE FROM zuse_task_execution_acted WHERE command_id=?1",
                [command],
            )?;
            return Ok(());
        };
        watched.insert(command.to_owned(), events.resubscribe());
        drop(watched);
        // Tell the server at once, not at the turn's next state: it must know
        // before this computer can be lost.
        let (publisher, command) = (Arc::downgrade(self), command.to_owned());
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return Ok(());
        };
        runtime.spawn(async move {
            loop {
                let (acted, ended) = match events.recv().await {
                    Ok(event) => (
                        acts(&event.event),
                        matches!(event.event, AgentEvent::Done { .. }),
                    ),
                    Err(broadcast::error::RecvError::Lagged(_)) => (true, false),
                    Err(broadcast::error::RecvError::Closed) => return,
                };
                let Some(publisher) = publisher.upgrade() else {
                    return;
                };
                if !publisher.unacted.lock().unwrap().contains_key(&command) {
                    return;
                }
                if acted && publisher.acted(&command).is_err() {
                    publisher.fatal.store(true, Ordering::Release);
                    publisher.changed.notify_one();
                }
                if ended {
                    publisher.unacted.lock().unwrap().remove(&command);
                }
                if acted || ended {
                    return;
                }
            }
        });
        Ok(())
    }
    /// Whether the watched turn of `command` acted since it was last asked.
    /// The watch ends when it did, or when the turn is `over`.
    fn acted_since(&self, command: &str, over: bool) -> bool {
        let mut watched = self.unacted.lock().unwrap();
        let Some(events) = watched.get_mut(command) else {
            return false;
        };
        let mut acted = false;
        loop {
            match events.try_recv() {
                Ok(event) => acted |= acts(&event.event),
                Err(broadcast::error::TryRecvError::Lagged(_)) => acted = true,
                Err(_) => break,
            }
        }
        if acted || over {
            watched.remove(command);
        }
        acted
    }
    /// The turn of `command` did its first thing: keep that, and report it
    /// under the next revision with the state unchanged.
    fn acted(&self, command: &str) -> Result<()> {
        self.unacted.lock().unwrap().remove(command);
        let mut db = self.connect()?;
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let (state, assistant): (String, Option<String>) = tx.query_row(
            "SELECT state,assistant_id FROM zuse_task_execution_progress WHERE command_id=?1",
            [command],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let state: ExecutionState = serde_json::from_value(json!(state))?;
        if state.terminal() || !acted_tx(&tx, command)? {
            return Ok(());
        }
        self.append_report_tx(&tx, command, state, assistant.as_deref(), None, true)?;
        trace_tx(&tx, command, Event::Acted, None);
        tx.commit()?;
        self.changed.notify_one();
        Ok(())
    }
    fn append_tx(
        &self,
        tx: &rusqlite::Transaction<'_>,
        command: &str,
        state: ExecutionState,
        assistant: Option<&str>,
        code: Option<&str>,
    ) -> Result<()> {
        self.append_report_tx(tx, command, state, assistant, code, false)
    }
    fn append_report_tx(
        &self,
        tx: &rusqlite::Transaction<'_>,
        command: &str,
        state: ExecutionState,
        assistant: Option<&str>,
        code: Option<&str>,
        heartbeat: bool,
    ) -> Result<()> {
        let (prior,revision,fingerprint,prior_assistant):(String,i64,String,Option<String>)=tx.query_row("SELECT state,revision,fingerprint,assistant_id FROM zuse_task_execution_progress WHERE command_id=?1",[command],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?)))?;
        if matches!(
            prior.as_str(),
            "completed" | "failed" | "cancelled" | "outcome-unknown"
        ) {
            return Ok(());
        }
        let encoded = serde_json::to_value(state)?;
        let state_str = encoded
            .as_str()
            .ok_or_else(|| anyhow::anyhow!("task_progress_state_invalid"))?;
        // A heartbeat repeats the current state with the next revision: the
        // server reads it as proof the turn is still alive. So does the
        // report that the turn has acted.
        if !heartbeat && prior == state_str && prior_assistant.as_deref() == assistant {
            return Ok(());
        }
        let revision = revision
            .checked_add(1)
            .ok_or_else(|| anyhow::anyhow!("task_progress_revision_exhausted"))?;
        let report = Progress {
            command_id: command.into(),
            // The local queue issuer retains organization actor metadata for
            // quarantine, while the server authenticates its original HMAC.
            fingerprint: fingerprint
                .split_once(":actor-v1:")
                .map_or(fingerprint.as_str(), |(base, _)| base)
                .to_owned(),
            storage_incarnation_id: self.disk.clone(),
            revision,
            state,
            turn_id: assistant.map(str::to_owned),
            error_code: code.map(str::to_owned),
            acted: tx
                .query_row(
                    "SELECT acted FROM zuse_task_execution_acted WHERE command_id=?1",
                    [command],
                    |r| r.get(0),
                )
                .optional()?,
        };
        tx.execute(
            "INSERT INTO zuse_task_execution_outbox(command_id,revision,body) VALUES(?1,?2,?3)",
            params![command, revision, serde_json::to_string(&report)?],
        )?;
        tx.execute("UPDATE zuse_task_execution_progress SET state=?2,revision=?3,assistant_id=?4 WHERE command_id=?1",params![command,state_str,revision,assistant])?;
        if prior != state_str
            && let Some(event) = event_of(state)
        {
            trace_tx(tx, command, event, code);
        }
        Ok(())
    }
    /// Queue a heartbeat for every live turn that still shows progress: an
    /// agent event or the run's liveness tick (which keeps ticking through a
    /// long tool call) within the last heartbeat interval, or, for a turn
    /// not started yet, a computer still preparing. A turn whose run is gone
    /// or wedged gets none, so the server ends it as `stalled` after its
    /// liveness window. Nothing is queued while a report is still unsent.
    fn heartbeat(&self, now: i64) -> Result<usize> {
        let Some(core) = self.core.upgrade() else {
            return Ok(0);
        };
        let mut db = self.connect()?;
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let live: Vec<(String, String, String, Option<String>)> = {
            let mut rows = tx.prepare("SELECT p.command_id,p.session_id,p.state,p.assistant_id FROM zuse_task_execution_progress p WHERE p.workspace_id=?1 AND p.generation=?2 AND p.disk=?3 AND p.state IN ('starting','running','waiting-input') AND NOT EXISTS(SELECT 1 FROM zuse_task_execution_outbox o WHERE o.command_id=p.command_id)")?;
            let collected = rows
                .query_map(params![self.workspace, self.generation, self.disk], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
                })?
                .collect::<rusqlite::Result<_>>()?;
            collected
        };
        let preparing = !core.chat_runtime.preparation_ready();
        let mut sent = 0;
        for (command, session, state, assistant) in live {
            let alive = core
                .chat_runtime
                .run_alive_at(&session)
                .is_some_and(|at| now.saturating_sub(at) <= HEARTBEAT_FRESH_MS);
            // One whose start the server took and whose agent is not
            // launched yet (no reply of its own) still waits to start.
            let phase = match (state.as_str(), &assistant) {
                ("running", None) => "starting",
                (state, _) => state,
            };
            if !heartbeat_due(phase, alive, preparing) {
                continue;
            }
            let state: ExecutionState = serde_json::from_value(json!(state))?;
            self.append_report_tx(&tx, &command, state, assistant.as_deref(), None, true)?;
            sent += 1;
        }
        tx.commit()?;
        if sent > 0 {
            self.changed.notify_one();
        }
        Ok(sent)
    }
    /// A live run is working a turn. A run parked between turns or waiting
    /// for the user's answer does no work and must not keep the computer
    /// awake (2026-12-16: an unanswered Intern question beat for 15 hours).
    fn any_working_run(&self, now: i64) -> bool {
        self.core
            .upgrade()
            .and_then(|core| core.chat_runtime.latest_working_run_alive_at())
            .is_some_and(|at| now.saturating_sub(at) <= HEARTBEAT_FRESH_MS)
    }
    /// What the server is told of the turn this computer started itself as
    /// `command`: which automation asked what, in which conversation. `None`
    /// when the conversation no longer says.
    fn self_started(&self, command: &str) -> Result<Option<Value>> {
        let (session, message): (String, Option<String>) = self.connect()?.query_row(
            "SELECT session_id,message_id FROM zuse_task_execution_progress WHERE command_id=?1",
            [command],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let Some(core) = self.core.upgrade() else {
            return Ok(None);
        };
        let Ok(commands) = core
            .chat_runtime
            .reopen(&session)
            .and_then(|chat| Ok(chat.doc().read_commands()?))
        else {
            return Ok(None);
        };
        Ok(commands.into_iter().find_map(|entry| {
            let automation = entry.issued_by.strip_prefix("automation:")?;
            match &entry.payload {
                SessionCommandPayload::Run {
                    message_id,
                    request,
                } if Some(message_id) == message.as_ref() => Some(json!({
                    "commandId":command,"sessionId":session,"messageId":message_id,
                    "automationId":automation,"text":request.prompt,
                    "fingerprint":SELF_STARTED,"storageIncarnationId":self.disk,
                })),
                _ => None,
            }
        }))
    }
    /// Before the first report about a turn this computer started itself,
    /// tell the server of it: it has no record of the turn until then. True
    /// when the server has its record and reports may follow; false when the
    /// turn was dropped and there is nothing to report. An error the caller
    /// retries leaves everything as it was.
    async fn announce(
        &self,
        authority: &Authority,
        boot: &CloudRuntimeBootstrap,
        command: &str,
    ) -> Result<bool> {
        let pending: bool = self.connect()?.query_row(
            "SELECT EXISTS(SELECT 1 FROM zuse_task_execution_self_started WHERE command_id=?1)",
            [command],
            |r| r.get(0),
        )?;
        if !pending {
            return Ok(true);
        }
        let told = match self.self_started(command)? {
            Some(turn) => authority
                .post(
                    &self.workspace,
                    &["runtime", "commands", "self-started"],
                    &boot.runtime_credential,
                    &turn,
                )
                .await
                .map(|_| ()),
            None => Err(anyhow::anyhow!("self_started_turn_unreadable")),
        };
        let kept = match told {
            Ok(()) => true,
            Err(error) if crate::supervisor::retryable(&error) || renewal_fence(&error) => {
                return Err(error);
            }
            // A server that keeps no such record, or a turn nobody can read:
            // as before there was one, nothing is reported about it. Its row
            // stays, ended, so its later facts are known and say nothing.
            Err(error) => {
                tracing::warn!(%command, %error, "Turn started here is not reported");
                false
            }
        };
        let mut db = self.connect()?;
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        tx.execute(
            "DELETE FROM zuse_task_execution_self_started WHERE command_id=?1",
            [command],
        )?;
        if !kept {
            tx.execute(
                "DELETE FROM zuse_task_execution_outbox WHERE command_id=?1",
                [command],
            )?;
            tx.execute(
                "UPDATE zuse_task_execution_progress SET state='cancelled' WHERE command_id=?1",
                [command],
            )?;
            self.unacted.lock().unwrap().remove(command);
        }
        tx.commit()?;
        Ok(kept)
    }
    fn next(&self) -> Result<Option<Progress>> {
        let db = self.connect()?;
        let raw:Option<String>=db.query_row("SELECT o.body FROM zuse_task_execution_outbox o JOIN zuse_task_execution_progress p USING(command_id) WHERE p.workspace_id=?1 AND p.generation=?2 AND p.disk=?3 ORDER BY o.ordinal LIMIT 1",params![self.workspace,self.generation,self.disk],|r|r.get(0)).optional()?;
        raw.map(|raw| serde_json::from_str(&raw).map_err(Into::into))
            .transpose()
    }
    fn acknowledged(&self, report: &Progress, response: &Value) -> Result<()> {
        ensure!(
            response["commandId"] == report.command_id,
            "task_progress_response_invalid"
        );
        let revision = response["revision"]
            .as_i64()
            .ok_or_else(|| anyhow::anyhow!("task_progress_response_invalid"))?;
        ensure!(
            revision == report.revision || response["superseded"] == true,
            "task_progress_response_invalid"
        );
        let mut db = self.connect()?;
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if response["superseded"] == true && response["terminal"] == true {
            let state: ExecutionState = serde_json::from_value(response["state"].clone())?;
            ensure!(state.terminal(), "task_progress_response_invalid");
            tx.execute(
                "DELETE FROM zuse_task_execution_outbox WHERE command_id=?1",
                [&report.command_id],
            )?;
            tx.execute(
                "UPDATE zuse_task_execution_progress SET state=?2 WHERE command_id=?1",
                params![report.command_id, response["state"].as_str()],
            )?;
        } else {
            tx.execute("DELETE FROM zuse_task_execution_outbox WHERE command_id=?1 AND revision=?2 AND body=?3",params![report.command_id,report.revision,serde_json::to_string(report)?])?;
        }
        tx.commit()?;
        Ok(())
    }
    pub async fn run(
        &self,
        authority: Authority,
        updates: watch::Receiver<CloudRuntimeBootstrap>,
        cancel: CancellationToken,
    ) -> Result<()> {
        let mut beat = tokio::time::interval(Duration::from_millis(
            zuse_protocol::cloud_task_commands::TURN_HEARTBEAT_MS as u64,
        ));
        beat.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        beat.tick().await;
        loop {
            ensure!(
                !self.fatal.load(Ordering::Acquire),
                "runtime_execution_progress_unavailable"
            );
            if cancel.is_cancelled() {
                return Ok(());
            }
            let changed = self.changed.notified();
            let Some(report) = self.next()? else {
                tokio::select! {
                    _=cancel.cancelled()=>return Ok(()),
                    _=changed=>{}
                    _=beat.tick()=>{
                        let now = crate::now_ms();
                        if let Err(error) = self.heartbeat(now) {
                            tracing::warn!(error = %error, "Turn heartbeat skipped");
                        }
                        let boot = updates.borrow().clone();
                        self.report_background_work(&authority, &boot).await;
                        // Turns this computer started itself (Interns,
                        // automations) have no server command to beat; keep
                        // the computer awake while any turn is working.
                        if self.any_working_run(now) {
                            if let Err(error) = authority
                                .post(&self.workspace, &["runtime", "activity"], &boot.runtime_credential, &json!({}))
                                .await
                            {
                                tracing::warn!(error = %error, "Runtime activity beat skipped");
                            }
                        }
                    }
                };
                continue;
            };
            let boot = updates.borrow().clone();
            ensure!(
                boot.workspace_id == self.workspace && boot.runtime_generation == self.generation,
                "task_progress_runtime_fenced"
            );
            match self.announce(&authority, &boot, &report.command_id).await {
                Ok(true) => {}
                Ok(false) => continue,
                Err(error) if crate::supervisor::retryable(&error) || renewal_fence(&error) => {
                    tokio::select! {_=cancel.cancelled()=>return Ok(()),_=tokio::time::sleep(Duration::from_secs(1))=>{}}
                    continue;
                }
                Err(error) => return Err(error),
            }
            let result = authority
                .post(
                    &self.workspace,
                    &["runtime", "commands", "progress"],
                    &boot.runtime_credential,
                    &serde_json::to_value(&report)?,
                )
                .await;
            match result {
                Ok(response) => self.acknowledged(&report, &response)?,
                Err(error) if self.disowned(&report, &error)? => {}
                // A fence while the runtime renews its credential (a report
                // already carrying the previous one) is retried with the
                // credential it holds now, like the mailbox's requests. Ending
                // here ended the whole runtime and lost the turn it reports.
                Err(error) if crate::supervisor::retryable(&error) || renewal_fence(&error) => {
                    tokio::select! {_=cancel.cancelled()=>return Ok(()),_=tokio::time::sleep(Duration::from_secs(1))=>{}}
                }
                Err(error) => return Err(error),
            }
        }
    }
    /// Tell the server about the agent's background work, so the computer
    /// stays awake for it with no turn running (it used to sleep under
    /// running background agents). Lossy by design: a missed report is
    /// repeated on the next beat, and a computer that stops reporting stops
    /// being held awake once its last progress ages past the server's bound.
    async fn report_background_work(&self, authority: &Authority, boot: &CloudRuntimeBootstrap) {
        let Some(core) = self.core.upgrade() else {
            return;
        };
        let work = core.chat_runtime.background_work();
        let was_live = self.background_live.load(Ordering::Acquire);
        let Some(report) = background_report(work, was_live, crate::now_ms(), &self.disk) else {
            return;
        };
        if boot.workspace_id != self.workspace || boot.runtime_generation != self.generation {
            return;
        }
        let body = match serde_json::to_value(&report) {
            Ok(body) => body,
            Err(_) => return,
        };
        match authority
            .post(
                &self.workspace,
                &zuse_protocol::cloud_task_commands::BACKGROUND_WORK_PATH,
                &boot.runtime_credential,
                &body,
            )
            .await
        {
            Ok(_) => self
                .background_live
                .store(report.tasks > 0, Ordering::Release),
            Err(error) => {
                tracing::warn!(error = %error, "Background work report not sent; retrying next beat")
            }
        }
    }
    pub async fn flush(&self, authority: &Authority, boot: &CloudRuntimeBootstrap) -> Result<()> {
        // Run before a memory sleep with the credential just checked; a
        // fence here still stops the sleep rather than parking unreported.
        while let Some(report) = self.next()? {
            if !self.announce(authority, boot, &report.command_id).await? {
                continue;
            }
            let response = authority
                .post(
                    &self.workspace,
                    &["runtime", "commands", "progress"],
                    &boot.runtime_credential,
                    &serde_json::to_value(&report)?,
                )
                .await;
            match response {
                Ok(response) => self.acknowledged(&report, &response)?,
                Err(error) if self.disowned(&report, &error)? => {}
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }
}

/// How long the first turn after a crash may wait for the server's word on
/// messages left unstarted.
const CONFIRM_CARRIED: Duration = Duration::from_secs(30);
/// A run's liveness tick is every 15 s; a proof older than this means its
/// task stopped (or never started) and the turn gets no heartbeat.
const HEARTBEAT_FRESH_MS: i64 = zuse_protocol::cloud_task_commands::TURN_HEARTBEAT_MS;
/// Default quiet window after which the engine ends a turn with nothing in
/// flight as stalled. `ZUSE_CLOUD_TURN_STALL_MS` overrides it; 0 disables.
const TURN_STALL_DEFAULT_MS: u64 = 20 * 60 * 1000;
fn turn_stall_window() -> Option<Duration> {
    match std::env::var("ZUSE_CLOUD_TURN_STALL_MS")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
    {
        Some(0) => None,
        Some(ms) => Some(Duration::from_millis(ms)),
        None => Some(Duration::from_millis(TURN_STALL_DEFAULT_MS)),
    }
}
/// The background-work report due on a beat: one while work is live, and
/// one more (`tasks: 0`) after the last report said it was. `None` when
/// there is nothing to say.
fn background_report(
    work: Option<zuse_engine::BackgroundWork>,
    was_live: bool,
    now: i64,
    disk: &str,
) -> Option<zuse_protocol::cloud_task_commands::BackgroundWork> {
    let (tasks, quiet_ms) = match work {
        Some(work) if work.tasks > 0 => (
            u32::try_from(work.tasks).unwrap_or(u32::MAX),
            now.saturating_sub(work.progress_at).max(0),
        ),
        _ if was_live => (0, 0),
        _ => return None,
    };
    Some(zuse_protocol::cloud_task_commands::BackgroundWork {
        storage_incarnation_id: disk.to_owned(),
        tasks,
        quiet_ms,
    })
}
/// Whether a turn in `state` earns a heartbeat. A started turn needs its run
/// to be alive; one still waiting to start is alive while its computer is
/// preparing or the conversation's run (an earlier turn) is.
/// A turn waiting for the user's answer gets no heartbeat: it does no work,
/// and each heartbeat is a command write that holds idle sleep off.
fn heartbeat_due(state: &str, run_alive: bool, preparing: bool) -> bool {
    match state {
        "starting" => run_alive || preparing,
        "running" => run_alive,
        _ => false,
    }
}
/// Keep that the turn of `command` has acted. `false`: it already had, or an
/// earlier runtime left what it did unknown.
fn acted_tx(tx: &rusqlite::Transaction<'_>, command: &str) -> Result<bool> {
    Ok(tx.execute(
        "UPDATE zuse_task_execution_acted SET acted=1 WHERE command_id=?1 AND acted=0",
        [command],
    )? == 1)
}
/// Whether an agent event is the turn doing something: a tool call or any
/// output. Bookkeeping around the turn is not. An event this list does not
/// know counts, so a lost turn is never retried by mistake.
fn acts(event: &AgentEvent) -> bool {
    !matches!(
        event,
        AgentEvent::SessionStarted { .. }
            | AgentEvent::RequestUsage { .. }
            | AgentEvent::ContextUsage { .. }
            | AgentEvent::PromptCache { .. }
            | AgentEvent::Usage { .. }
            | AgentEvent::AvailableCommands { .. }
            | AgentEvent::McpServers { .. }
            | AgentEvent::ThreadGoal { .. }
            | AgentEvent::Notice { .. }
            | AgentEvent::PromptSuggestion { .. }
            | AgentEvent::UsageLimit { .. }
            | AgentEvent::Error { .. }
            | AgentEvent::InputResolved { .. }
            | AgentEvent::DeliveryAcknowledged { .. }
            | AgentEvent::SteerBoundary { .. }
            | AgentEvent::Steered { .. }
            | AgentEvent::Done { .. }
    )
}
/// The state and error code a turn fact reports. A failed or unknown turn
/// carries its fixed failure class, never the provider's text.
/// The event of a message's life that an attempt reaching `state` is. The
/// server stores the same one from the report (`Progress`).
fn event_of(state: ExecutionState) -> Option<Event> {
    match state {
        ExecutionState::Queued => None,
        ExecutionState::Starting => Some(Event::Claimed),
        ExecutionState::Running => Some(Event::Started),
        ExecutionState::WaitingInput => Some(Event::WaitingInput),
        ExecutionState::Completed => Some(Event::Finished),
        ExecutionState::Cancelled => Some(Event::Cancelled),
        ExecutionState::Failed | ExecutionState::OutcomeUnknown => Some(Event::Failed),
    }
}
/// Log one event of the message `command` is an attempt at, with the field
/// names every hop uses (`zuse_message_trace::line`). The server's lines say
/// which attempt a command is; the command id joins the two. A command that is
/// no message's logs nothing, and nothing here can fail a report.
fn trace_tx(tx: &rusqlite::Transaction<'_>, command: &str, event: Event, code: Option<&str>) {
    if let Some((workspace, session, message)) = traced_tx(tx, command) {
        let ids = Ids::new(&workspace, &session, &message).command(command);
        zuse_message_trace::line::emit(event, ids, code, None);
    }
}
/// The message a command's log lines are about. `None`: it carries none.
fn traced_tx(tx: &rusqlite::Transaction<'_>, command: &str) -> Option<(String, String, String)> {
    let (workspace, session, message) = tx
        .query_row(
            "SELECT workspace_id,session_id,message_id FROM zuse_task_execution_progress WHERE command_id=?1",
            [command],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, Option<String>>(2)?)),
        )
        .ok()?;
    Some((workspace, session, message?))
}
fn execution_report(state: State) -> (ExecutionState, Option<&'static str>) {
    match state {
        State::Running => (ExecutionState::Running, None),
        State::WaitingInput => (ExecutionState::WaitingInput, None),
        State::Completed => (ExecutionState::Completed, None),
        State::Cancelled => (ExecutionState::Cancelled, Some("turn-interrupted")),
        State::Failed(class) => (ExecutionState::Failed, Some(class.as_str())),
        State::OutcomeUnknown(class) => (ExecutionState::OutcomeUnknown, Some(class.as_str())),
    }
}
/// The authority refused the credential a report carried. Right after the
/// runtime renews (a memory-sleep wake renews at once) a report already on
/// its way still carries the previous credential; the next attempt reads the
/// current one. A runtime that is truly fenced ends its cycle through the
/// gateway and the generation check above.
fn renewal_fence(error: &anyhow::Error) -> bool {
    error
        .downcast_ref::<crate::authority::Failure>()
        .is_some_and(|failure| {
            matches!(
                failure.code,
                "workspace_runtime_fenced"
                    | "runtime_authority_fenced"
                    | "cloud_task_progress_runtime_fenced"
            )
        })
}

/// Whether a command the previous process admitted is carried into this one: nothing claimed it, and its admission either stands
/// (queued here, acknowledged applied) or is replayed by the mailbox (its
/// receipt has no acknowledgment yet).
fn unstarted(
    db: &Connection,
    core: &EngineCore,
    (command, session, fingerprint): &(String, String, String),
) -> Result<bool> {
    if core.workspace.chat(session)?.is_none()
        || !core.chat_runtime.unclaimed(session, command, fingerprint)?
    {
        return Ok(false);
    }
    let receipt: Option<Option<String>> = match db
        .query_row(
            "SELECT acknowledgment FROM zuse_cloud_command_receipts WHERE command_id=?1",
            [command],
            |row| row.get(0),
        )
        .optional()
    {
        Ok(receipt) => receipt,
        // No receipt table: nothing was ever delivered through the mailbox.
        Err(_) => None,
    };
    Ok(match receipt {
        Some(None) => true,
        Some(Some(ack)) => {
            serde_json::from_str::<Value>(&ack)
                .ok()
                .and_then(|ack| ack.get("state").and_then(Value::as_str).map(str::to_owned))
                .as_deref()
                == Some("applied")
                && core.chat_runtime.admitted(session, command, fingerprint)?
        }
        None => false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use zuse_engine::{EngineProfile, HarnessRegistry};
    use zuse_protocol::{AgentEvent, DoneStatus, HarnessId, methods};
    use zuse_rpc::RpcService;
    fn boot() -> CloudRuntimeBootstrap {
        serde_json::from_value(json!({"workspaceId":"task","zuseAccountId":"owner","chatId":"session","initialSessionId":"session","runtimeCredential":"synthetic","runtimeGeneration":1,"gatewayEpoch":1,"runtimeCredentialExpiresAt":9007199254740000i64,"gatewayUrl":"wss://fixture.invalid","gatewayProtocol":"fixture","sealedTranscriptKey":"synthetic","runtimeStorage":{"format":"zuse-rust-engine-v1","storageIncarnationId":"disk"},"commandAdmissionVersion":2})).unwrap()
    }
    /// Asks one question, then waits for its answer; later turns complete.
    struct Asking(std::sync::atomic::AtomicUsize);
    #[async_trait::async_trait]
    impl zuse_providers::Harness for Asking {
        fn id(&self) -> HarnessId {
            HarnessId::Mock
        }
        fn display_name(&self) -> &str {
            "Asking"
        }
        fn supports_steering(&self) -> bool {
            false
        }
        fn steering_mode(&self) -> zuse_protocol::SteeringMode {
            zuse_protocol::SteeringMode::TurnBoundary
        }
        fn reasoning_levels(&self) -> &[zuse_protocol::ReasoningLevel] {
            &[zuse_protocol::ReasoningLevel::Medium]
        }
        async fn models(&self) -> Result<Vec<zuse_protocol::Model>, zuse_providers::HarnessError> {
            Ok(Vec::new())
        }
        async fn run(
            &self,
            request: zuse_protocol::RunRequest,
            controls: zuse_providers::RunControls,
        ) -> Result<
            futures::stream::BoxStream<'static, Result<AgentEvent, zuse_providers::HarnessError>>,
            zuse_providers::HarnessError,
        > {
            use futures::StreamExt as _;
            let first = self.0.fetch_add(1, Ordering::AcqRel) == 0;
            let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
            let _ = tx.send(Ok(AgentEvent::SessionStarted {
                harness: HarnessId::Mock,
                model: "mock-1".into(),
                tools: vec![],
                cwd: request.cwd,
                session_id: "asking".into(),
                assistant_message_id: uuid::Uuid::new_v4().to_string(),
            }));
            // The engine asks for the next event once it has read the start;
            // a real agent asks nothing before that.
            let started = Arc::new(Notify::new());
            let read = started.clone();
            tokio::spawn(async move {
                started.notified().await;
                if first {
                    let question = serde_json::from_value(json!([{"id":"q1","header":"Start","question":"Where?","options":["here"]}])).unwrap();
                    let _ = (controls.request_input)(question).await;
                    std::future::pending::<()>().await;
                }
                let _ = tx.send(Ok(AgentEvent::Done {
                    status: DoneStatus::Completed,
                    result: None,
                    error: None,
                    session_id: None,
                }));
            });
            Ok(futures::stream::unfold((rx, 0), move |(mut rx, seen)| {
                let read = read.clone();
                async move {
                    if seen == 1 {
                        read.notify_one();
                    }
                    rx.recv().await.map(|event| (event, (rx, seen + 1)))
                }
            })
            .boxed())
        }
    }
    fn payload(root: &Path) -> CloudSessionCommand {
        serde_json::from_value(json!({"commandId":"command","sessionId":"session","runtimeBinding":{"version":2,"policyRevision":1,"cwdRelative":"."},"payload":{"kind":"run","messageId":"message","request":{"prompt":"execute once","cwd":root,"harness":"mock","model":"fixture","sandbox":"workspace-write"}}})).unwrap()
    }
    async fn setup(root: &Path) -> Arc<EngineCore> {
        setup_with(
            root,
            Arc::new(zuse_providers::mock::MockHarness {
                script: vec![
                    AgentEvent::TextDelta {
                        text: "one response".into(),
                    },
                    done(),
                ],
            }),
        )
        .await
    }
    fn done() -> AgentEvent {
        AgentEvent::Done {
            status: DoneStatus::Completed,
            result: None,
            error: None,
            session_id: None,
        }
    }
    async fn setup_with(root: &Path, harness: Arc<dyn zuse_providers::Harness>) -> Arc<EngineCore> {
        let registry = Arc::new(HarnessRegistry::new());
        registry.register(harness);
        let core = Arc::new(
            EngineCore::assemble_with_profile(
                EngineProfile::legacy_personal(root, "owner")
                    .with_durable_command_commits()
                    .with_managed_recovery()
                    .with_preparation_pending(),
                registry,
                HarnessId::Mock,
                None,
            )
            .unwrap(),
        );
        core.rpc_service().handle(methods::MUTATE,json!({"op":"createChat","chatId":"session","deviceId":core.device_id,"cwd":root,"config":{"harness":"mock","model":"fixture","sandbox":"workspace-write"}})).await.unwrap();
        core
    }
    /// `command` ran on generation 1 and its turn waits on a question.
    async fn asked(root: &Path, agent: Arc<Asking>) -> (Arc<EngineCore>, Arc<Publisher>) {
        let core = setup_with(root, agent).await;
        core.workspace.rename_chat("session", "Titled").unwrap();
        let progress = Publisher::open(&progress_database(root), &boot(), &core).unwrap();
        core.chat_runtime
            .complete_preparation(core.chat_runtime.preparation_epoch())
            .unwrap();
        let payload = payload(root);
        progress.register(&payload, "hmac-sha256:fixture").unwrap();
        admit(&core, "command", payload.payload).await;
        reached(&progress, "waiting-input").await;
        tokio::time::timeout(Duration::from_secs(20), async {
            while open_card(&core).is_none() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("the card shows");
        (core, progress)
    }
    fn progress_database(root: &Path) -> PathBuf {
        EngineProfile::legacy_personal(root, "owner")
            .store_root()
            .join("docs.sqlite3")
    }
    async fn admit(core: &EngineCore, id: &str, payload: SessionCommandPayload) {
        let entry:zuse_doc::SessionCommandEntry=serde_json::from_value(json!({"id":id,"payload":payload,"issuedBy":"cloud-mailbox:hmac-sha256:fixture","issuedAt":crate::now_ms(),"expiresAt":9007199254740000i64,"status":"pending"})).unwrap();
        core.chat_runtime
            .admit("session", entry, None)
            .await
            .unwrap();
        core.chat_runtime.drain("session").await.unwrap();
    }
    async fn reached(progress: &Publisher, state: &str) {
        tokio::time::timeout(Duration::from_secs(20), async {
            while progress_state(progress) != state {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("never {state}: {}", progress_state(progress)));
    }
    fn open_card(core: &EngineCore) -> Option<String> {
        let handle = core.chat_runtime.reopen("session").unwrap();
        handle
            .doc()
            .read_entries()
            .unwrap()
            .iter()
            .flat_map(|entry| &entry.parts)
            .find_map(|part| match part {
                zuse_doc::MessagePart::Input {
                    request_id,
                    resolved: false,
                    ..
                } => Some(request_id.clone()),
                _ => None,
            })
    }
    fn directive(action: &str, full_shutdown: bool) -> zuse_protocol::cloud_lifecycle::Directive {
        serde_json::from_value(json!({"operationId":"operation","action":action,"phase":"quiescing","generation":1,"storageIncarnationId":"disk","sourceMachineId":"machine","fullShutdown":full_shutdown})).unwrap()
    }
    /// INVARIANT ZAP-52 (review of 2026-12-23): recreating or updating the
    /// computer, or archiving the chat, moves it to a new generation, which
    /// the server never lets an old turn cross. A question open then, or kept
    /// from an earlier sleep, ends as cancelled while its own generation can
    /// still report it. An ordinary sleep keeps it.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_question_ends_before_its_computer_is_replaced() {
        let mut wrong = Vec::new();
        for (action, full, slept, kept) in [
            ("pause", false, false, true),
            ("pause", true, false, false),
            ("pause", true, true, false),
            ("archive", false, false, false),
        ] {
            let case = format!("{action} full={full} slept={slept}");
            let dir = tempfile::tempdir().unwrap();
            let agent = Arc::new(Asking(Default::default()));
            let (mut core, mut progress) = asked(dir.path(), agent.clone()).await;
            if slept {
                core.shutdown().await;
                drop(core);
                drop(progress);
                core = setup_with(dir.path(), agent.clone()).await;
                progress = Publisher::open(&progress_database(dir.path()), &boot(), &core).unwrap();
                assert!(open_card(&core).is_some(), "{case}: kept by the sleep");
            }
            let mut boot = boot();
            boot.runtime_generation = 1;
            let held = crate::lifecycle::hold(&core, &boot, directive(action, full)).unwrap();
            core.shutdown().await;
            let expected = if kept { "waiting-input" } else { "cancelled" };
            let state = progress_state(&progress);
            if state != expected || open_card(&core).is_some() != kept {
                wrong.push(format!("{case}: {state}"));
            }
            drop(held);
        }
        assert!(wrong.is_empty(), "{wrong:?}");
    }
    /// INVARIANT ZAP-58: a question whose computer died under it closes at the
    /// next start, since the server ends its turn as lost. It used to stay on
    /// screen, refuse every answer and stay open. An answer already on its way
    /// is refused with the reason in the chat, and starts nothing. A computer
    /// that slept on purpose keeps the question, and its answer resumes it.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_question_closes_when_its_computer_died_and_stays_when_it_slept() {
        for died in [true, false] {
            let dir = tempfile::tempdir().unwrap();
            let agent = Arc::new(Asking(Default::default()));
            let (core, progress) = asked(dir.path(), agent.clone()).await;
            let card = open_card(&core).unwrap();
            // The disk as a killed process leaves it: no shutdown ran.
            let copy = tempfile::tempdir().unwrap();
            let root = if died {
                let handle = core.chat_runtime.reopen("session").unwrap();
                core.chat_runtime.flush(&handle).unwrap();
                core.workspace.flush_checked().unwrap();
                let copied = std::process::Command::new("cp")
                    .arg("-a")
                    .arg(dir.path().join("."))
                    .arg(copy.path())
                    .status()
                    .unwrap();
                assert!(copied.success());
                copy.path()
            } else {
                dir.path()
            };
            let held = (!died).then(|| {
                let mut boot = boot();
                boot.runtime_generation = 1;
                crate::lifecycle::hold(&core, &boot, directive("pause", false)).unwrap()
            });
            core.shutdown().await;
            drop((held, core, progress));
            rusqlite::Connection::open(progress_database(root))
                .unwrap()
                .execute(
                    "UPDATE zuse_task_execution_progress SET process_nonce='gone-process'",
                    [],
                )
                .unwrap();

            let core = setup_with(root, agent.clone()).await;
            core.chat_runtime.require_canonical_commands();
            let progress = Publisher::open(&progress_database(root), &boot(), &core).unwrap();
            core.chat_runtime
                .complete_preparation(core.chat_runtime.preparation_epoch())
                .unwrap();
            assert_eq!(open_card(&core).is_none(), died, "died={died}: the card");
            assert_eq!(
                progress_state(&progress),
                if died {
                    "outcome-unknown"
                } else {
                    "waiting-input"
                }
            );
            admit(
                &core,
                "answer",
                serde_json::from_value(json!({"kind":"respondInput","requestId":card,"answers":[{"questionId":"q1","labels":["here"]}]})).unwrap(),
            )
            .await;
            if died {
                tokio::time::sleep(Duration::from_millis(300)).await;
            } else {
                reached(&progress, "completed").await;
            }
            assert_eq!(
                agent.0.load(Ordering::Acquire),
                if died { 1 } else { 2 },
                "died={died}: the answer resumes only a question that was kept"
            );
            assert_eq!(open_card(&core), None);
            let handle = core.chat_runtime.reopen("session").unwrap();
            let told = handle
                .doc()
                .read_entries()
                .unwrap()
                .iter()
                .flat_map(|entry| &entry.parts)
                .any(|part| {
                    matches!(part, zuse_doc::MessagePart::Error { message, .. }
                        if message.starts_with("Your answer was not used"))
                });
            assert_eq!(told, died, "died={died}: why the answer was refused");
            core.shutdown().await;
        }
    }
    /// The same question on a copied disk that never got that shutdown: the
    /// new generation drops it with its card. Its answer is refused and the
    /// next message runs; the runtime never stops over it.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_question_from_an_older_generation_is_dropped_and_never_fatal() {
        let dir = tempfile::tempdir().unwrap();
        let agent = Arc::new(Asking(Default::default()));
        let (core, progress) = asked(dir.path(), agent.clone()).await;
        let card = open_card(&core).unwrap();
        core.shutdown().await;
        drop(core);
        drop(progress);
        let core = setup_with(dir.path(), agent.clone()).await;
        assert_eq!(open_card(&core).as_deref(), Some(card.as_str()));
        let mut replaced = boot();
        replaced.runtime_generation = 2;
        let progress = Publisher::open(&progress_database(dir.path()), &replaced, &core).unwrap();
        core.chat_runtime
            .complete_preparation(core.chat_runtime.preparation_epoch())
            .unwrap();
        admit(
            &core,
            "answer",
            serde_json::from_value(json!({"kind":"respondInput","requestId":card,"answers":[{"questionId":"q1","labels":["here"]}]})).unwrap(),
        )
        .await;
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(!progress.fatal.load(Ordering::Acquire), "never fatal");
        assert_eq!(agent.0.load(Ordering::Acquire), 1, "nothing resumed");
        assert_eq!(open_card(&core), None);
        assert_eq!(core.chat_runtime.carried_question_message("session"), None);
        let mut next = serde_json::to_value(payload(dir.path())).unwrap();
        next["commandId"] = json!("next");
        next["payload"]["messageId"] = json!("next-message");
        let next: CloudSessionCommand = serde_json::from_value(next).unwrap();
        progress.register(&next, "hmac-sha256:fixture").unwrap();
        admit(&core, "next", next.payload).await;
        tokio::time::timeout(Duration::from_secs(20), async {
            loop {
                let state: String = progress
                    .connect()
                    .unwrap()
                    .query_row(
                        "SELECT state FROM zuse_task_execution_progress WHERE command_id='next'",
                        [],
                        |r| r.get(0),
                    )
                    .unwrap();
                if state == "completed" {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("the next message runs");
        core.shutdown().await;
    }
    #[tokio::test]
    async fn turns_the_server_never_admitted_report_nothing_but_stale_generations_fail() {
        let dir = tempfile::tempdir().unwrap();
        let core = setup(dir.path()).await;
        let database = EngineProfile::legacy_personal(dir.path(), "owner")
            .store_root()
            .join("docs.sqlite3");
        let progress = Publisher::open(&database, &boot(), &core).unwrap();
        let internal = zuse_engine::execution_progress::Fact {
            chat_id: "session".into(),
            message_id: "intern-delivery".into(),
            command_id: Some("intern-delivery".into()),
            assistant_message_id: None,
            state: zuse_engine::execution_progress::State::Running,
            at: 1,
        };
        progress.record(&internal).unwrap();
        assert!(progress.next().unwrap().is_none());
        progress
            .register(&payload(dir.path()), "hmac-sha256:fixture")
            .unwrap();
        // The registered command now belongs to an older generation.
        rusqlite::Connection::open(&database)
            .unwrap()
            .execute(
                "UPDATE zuse_task_execution_progress SET generation=generation-1 WHERE command_id='command'",
                [],
            )
            .unwrap();
        let registered = zuse_engine::execution_progress::Fact {
            command_id: Some("command".into()),
            message_id: "message".into(),
            ..internal
        };
        assert!(progress.record(&registered).is_err());
        core.shutdown().await;
    }
    /// What the engine's automations leave in a conversation for the turn
    /// they start: the command, issued by the automation.
    fn automation_turn(core: &EngineCore, root: &Path) {
        let payload = json!({"kind":"run","messageId":"automation-message:run","request":{"prompt":"Sweep the inbox","cwd":root,"harness":"mock","model":"fixture","sandbox":"workspace-write"}});
        core.chat_runtime
            .reopen("session")
            .unwrap()
            .doc()
            .queue_command(&zuse_doc::SessionCommandEntry {
                id: "automation-command:run".into(),
                payload: serde_json::from_value(payload).unwrap(),
                issued_by: "automation:nightly".into(),
                issued_at: 1,
                based_on: None,
                expires_at: None,
                status: zuse_doc::SessionCommandStatus::Applied,
                resolution: None,
            })
            .unwrap();
    }
    fn automation_fact(state: State) -> Fact {
        Fact {
            chat_id: "session".into(),
            message_id: "automation-message:run".into(),
            command_id: None,
            assistant_message_id: None,
            state,
            at: 1,
        }
    }
    type Told = Arc<std::sync::Mutex<Vec<(&'static str, Value)>>>;
    /// A server that takes reports, and answers what it is told of a turn
    /// started here with `known`.
    async fn server_told(
        known: axum::http::StatusCode,
    ) -> (Authority, Told, tokio::task::JoinHandle<()>) {
        let told: Told = Arc::default();
        let (reports, turns) = (told.clone(), told.clone());
        let app = axum::Router::new()
            .route(
                "/v1/cloud/workspaces/task/runtime/commands/progress",
                axum::routing::post(move |axum::Json(body): axum::Json<Value>| {
                    reports.lock().unwrap().push(("progress", body.clone()));
                    async move {
                        axum::Json(
                            json!({"commandId":body["commandId"],"revision":body["revision"]}),
                        )
                    }
                }),
            )
            .route(
                "/v1/cloud/workspaces/task/runtime/commands/self-started",
                axum::routing::post(move |axum::Json(body): axum::Json<Value>| {
                    turns.lock().unwrap().push(("self-started", body));
                    async move { (known, axum::Json(json!({"error":"not_found"}))) }
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let authority =
            Authority::new(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
        let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        (authority, told, task)
    }
    /// A turn an automation started on this computer was never sealed by the
    /// server. The server is told of it once, with what it was asked, before
    /// the first report about it; its reports then go like any turn's. Any
    /// other turn started here stays nobody's record.
    #[tokio::test]
    async fn a_turn_an_automation_started_here_is_told_before_its_reports() {
        let dir = tempfile::tempdir().unwrap();
        let core = setup(dir.path()).await;
        let database = EngineProfile::legacy_personal(dir.path(), "owner")
            .store_root()
            .join("docs.sqlite3");
        let progress = Publisher::open(&database, &boot(), &core).unwrap();
        automation_turn(&core, dir.path());
        for state in [State::Running, State::Running, State::Completed] {
            progress.record(&automation_fact(state)).unwrap();
        }
        progress
            .record(&Fact {
                message_id: "intern-delivery".into(),
                command_id: Some("intern-delivery".into()),
                ..automation_fact(State::Running)
            })
            .unwrap();
        let (authority, told, task) = server_told(axum::http::StatusCode::OK).await;
        progress.flush(&authority, &boot()).await.unwrap();
        task.abort();
        let told = told.lock().unwrap().clone();
        assert_eq!(
            told.iter().map(|(kind, _)| *kind).collect::<Vec<_>>(),
            ["self-started", "progress", "progress", "progress"]
        );
        assert_eq!(
            told[0].1,
            json!({"commandId":"automation-command:run","sessionId":"session","messageId":"automation-message:run",
                "automationId":"nightly","text":"Sweep the inbox","fingerprint":"self-started","storageIncarnationId":"disk"})
        );
        for ((_, report), state) in told[1..].iter().zip(["starting", "running", "completed"]) {
            assert_eq!(
                (
                    &report["commandId"],
                    &report["fingerprint"],
                    &report["state"]
                ),
                (
                    &json!("automation-command:run"),
                    &json!("self-started"),
                    &json!(state)
                )
            );
        }
        core.shutdown().await;
    }
    /// A server that keeps no such record (one from before it did) is asked
    /// once: nothing more is sent about the turn, and nothing waits behind it.
    #[tokio::test]
    async fn a_server_that_keeps_no_record_of_such_a_turn_hears_no_more_of_it() {
        let dir = tempfile::tempdir().unwrap();
        let core = setup(dir.path()).await;
        let database = EngineProfile::legacy_personal(dir.path(), "owner")
            .store_root()
            .join("docs.sqlite3");
        let progress = Publisher::open(&database, &boot(), &core).unwrap();
        automation_turn(&core, dir.path());
        progress.record(&automation_fact(State::Running)).unwrap();
        progress
            .register(&payload(dir.path()), "hmac-sha256:fixture")
            .unwrap();
        let (authority, told, task) = server_told(axum::http::StatusCode::NOT_FOUND).await;
        progress.flush(&authority, &boot()).await.unwrap();
        progress.record(&automation_fact(State::Completed)).unwrap();
        progress.flush(&authority, &boot()).await.unwrap();
        task.abort();
        let told = told.lock().unwrap().clone();
        assert_eq!(
            told.iter()
                .map(|(kind, body)| (*kind, body["commandId"].as_str().unwrap()))
                .collect::<Vec<_>>(),
            [
                ("self-started", "automation-command:run"),
                ("progress", "command")
            ]
        );
        core.shutdown().await;
    }
    #[tokio::test]
    async fn lost_authority_response_retries_only_the_same_progress_receipt() {
        use axum::{Json, Router, extract::State, http::StatusCode, routing::post};
        type Seen = Arc<std::sync::Mutex<Vec<Value>>>;
        async fn report(
            State(seen): State<Seen>,
            Json(body): Json<Value>,
        ) -> (StatusCode, Json<Value>) {
            let mut seen = seen.lock().unwrap();
            seen.push(body.clone());
            if seen.len() == 1 {
                (
                    StatusCode::SERVICE_UNAVAILABLE,
                    Json(json!({"error":{"code":"temporary_failure"}})),
                )
            } else {
                (
                    StatusCode::OK,
                    Json(json!({"commandId":body["commandId"],"revision":body["revision"]})),
                )
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let core = setup(dir.path()).await;
        let database = EngineProfile::legacy_personal(dir.path(), "owner")
            .store_root()
            .join("docs.sqlite3");
        let progress = Publisher::open(&database, &boot(), &core).unwrap();
        progress
            .register(&payload(dir.path()), "hmac-sha256:fixture")
            .unwrap();
        let seen: Seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let app = Router::new()
            .route(
                "/v1/cloud/workspaces/task/runtime/commands/progress",
                post(report),
            )
            .with_state(seen.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let authority =
            Authority::new(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        assert!(progress.flush(&authority, &boot()).await.is_err());
        assert!(progress.next().unwrap().is_some());
        progress.flush(&authority, &boot()).await.unwrap();
        assert!(progress.next().unwrap().is_none());
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 2);
        assert_eq!(seen[0], seen[1]);
        drop(seen);
        assert!(
            core.sessions.watch_sessions().borrow().is_empty(),
            "report retry must never dispatch a model"
        );
        server.abort();
        core.shutdown().await;
    }
    #[tokio::test]
    async fn cold_admission_is_quarantined_before_preparation_gate_can_open() {
        let dir = tempfile::tempdir().unwrap();
        let core = setup(dir.path()).await;
        let database = EngineProfile::legacy_personal(dir.path(), "owner")
            .store_root()
            .join("docs.sqlite3");
        let progress = Publisher::open(&database, &boot(), &core).unwrap();
        let payload = payload(dir.path());
        progress.register(&payload, "hmac-sha256:fixture").unwrap();
        let entry:zuse_doc::SessionCommandEntry=serde_json::from_value(json!({"id":"command","payload":payload.payload,"issuedBy":"cloud-mailbox:hmac-sha256:fixture","issuedAt":crate::now_ms(),"expiresAt":9007199254740000i64,"status":"pending"})).unwrap();
        core.chat_runtime
            .admit("session", entry, None)
            .await
            .unwrap();
        // A fixture nonce stands for a prior process; the real persisted queue
        // and Engine are reopened, with preparation still closed throughout.
        progress
            .connect()
            .unwrap()
            .execute(
                "UPDATE zuse_task_execution_progress SET process_nonce='retired-process'",
                [],
            )
            .unwrap();
        core.shutdown().await;
        drop(core);
        drop(progress);
        let reopened = setup(dir.path()).await;
        let progress = Publisher::open(&database, &boot(), &reopened).unwrap();
        let state: String = progress
            .connect()
            .unwrap()
            .query_row("SELECT state FROM zuse_task_execution_progress", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(state, "outcome-unknown");
        reopened
            .chat_runtime
            .complete_preparation(reopened.chat_runtime.preparation_epoch())
            .unwrap();
        let handle = reopened.chat_runtime.reopen("session").unwrap();
        reopened.chat_runtime.drain("session").await.unwrap();
        assert!(reopened.sessions.watch_sessions().borrow().is_empty());
        // It never ran, and it is still the person's message: the chat shows
        // it once, with no reply.
        let entries = handle.doc().read_entries().unwrap();
        assert_eq!(
            entries
                .iter()
                .map(|entry| (entry.id.as_str(), entry.role.clone()))
                .collect::<Vec<_>>(),
            [("message", zuse_doc::MessageRole::User)]
        );
        assert!(
            handle
                .doc()
                .read_commands()
                .unwrap()
                .iter()
                .all(|row| row.status != zuse_doc::SessionCommandStatus::Pending)
        );
        assert!(
            matches!(
                progress.next().unwrap().unwrap().state,
                ExecutionState::Starting
            ),
            "older immutable report remains ordered before uncertainty"
        );
        reopened.shutdown().await;
    }
    /// An agent that says its turn started, then gives each next event only
    /// when the test lets it.
    struct Paced {
        script: Vec<AgentEvent>,
        go: Arc<tokio::sync::Semaphore>,
    }
    #[async_trait::async_trait]
    impl zuse_providers::Harness for Paced {
        fn id(&self) -> HarnessId {
            HarnessId::Mock
        }
        fn display_name(&self) -> &str {
            "Paced fixture"
        }
        fn supports_steering(&self) -> bool {
            false
        }
        fn steering_mode(&self) -> zuse_protocol::SteeringMode {
            zuse_protocol::SteeringMode::TurnBoundary
        }
        fn reasoning_levels(&self) -> &[zuse_protocol::ReasoningLevel] {
            &[]
        }
        async fn models(
            &self,
        ) -> std::result::Result<Vec<zuse_protocol::Model>, zuse_providers::HarnessError> {
            Ok(Vec::new())
        }
        async fn run(
            &self,
            _request: zuse_protocol::RunRequest,
            _controls: zuse_providers::RunControls,
        ) -> std::result::Result<
            futures::stream::BoxStream<
                'static,
                std::result::Result<AgentEvent, zuse_providers::HarnessError>,
            >,
            zuse_providers::HarnessError,
        > {
            use futures::StreamExt;
            let started = AgentEvent::SessionStarted {
                harness: HarnessId::Mock,
                model: "fixture".into(),
                tools: Vec::new(),
                cwd: "/tmp".into(),
                session_id: "paced".into(),
                assistant_message_id: "assistant".into(),
            };
            let go = self.go.clone();
            let rest = futures::stream::iter(self.script.clone()).then(move |event| {
                let go = go.clone();
                async move {
                    go.acquire().await.unwrap().forget();
                    Ok(event)
                }
            });
            Ok(Box::pin(
                futures::stream::once(async move { Ok(started) }).chain(rest),
            ))
        }
    }
    fn tool_call() -> AgentEvent {
        AgentEvent::ToolCall {
            id: "tool".into(),
            call: zuse_protocol::ToolCall::Exec {
                command: "true".into(),
            },
        }
    }
    fn text() -> AgentEvent {
        AgentEvent::TextDelta {
            text: "a reply".into(),
        }
    }
    /// The server's one message, admitted and drained into a paced agent.
    /// `go` lets the agent's next events through.
    async fn paced_turn(
        root: &Path,
        script: Vec<AgentEvent>,
        go: usize,
    ) -> (Arc<EngineCore>, Arc<Publisher>, Arc<tokio::sync::Semaphore>) {
        let gate = Arc::new(tokio::sync::Semaphore::new(go));
        let core = setup_with(
            root,
            Arc::new(Paced {
                script,
                go: gate.clone(),
            }),
        )
        .await;
        let database = EngineProfile::legacy_personal(root, "owner")
            .store_root()
            .join("docs.sqlite3");
        let progress = Publisher::open(&database, &boot(), &core).unwrap();
        let payload = payload(root);
        progress.register(&payload, "hmac-sha256:fixture").unwrap();
        let entry:zuse_doc::SessionCommandEntry=serde_json::from_value(json!({"id":"command","payload":payload.payload,"issuedBy":"cloud-mailbox:hmac-sha256:fixture","issuedAt":crate::now_ms(),"expiresAt":9007199254740000i64,"status":"pending"})).unwrap();
        core.chat_runtime
            .admit("session", entry, None)
            .await
            .unwrap();
        core.chat_runtime
            .complete_preparation(core.chat_runtime.preparation_epoch())
            .unwrap();
        core.chat_runtime.drain("session").await.unwrap();
        (core, progress, gate)
    }
    /// Every unsent report, oldest first: its revision, state and `acted`.
    fn reports(progress: &Publisher) -> Vec<(i64, String, Option<bool>)> {
        let db = progress.connect().unwrap();
        let mut rows = db
            .prepare("SELECT body FROM zuse_task_execution_outbox ORDER BY ordinal")
            .unwrap();
        let all = rows
            .query_map([], |row| row.get::<_, String>(0))
            .unwrap()
            .map(|body| {
                let report: Progress = serde_json::from_str(&body.unwrap()).unwrap();
                let state = serde_json::to_value(report.state).unwrap();
                (
                    report.revision,
                    state.as_str().unwrap().to_owned(),
                    report.acted,
                )
            })
            .collect();
        all
    }
    async fn until(what: &str, mut met: impl FnMut() -> bool) {
        for _ in 0..2000 {
            if met() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("timed out waiting until {what}");
    }
    fn report(revision: i64, state: &str, acted: bool) -> (i64, String, Option<bool>) {
        (revision, state.into(), Some(acted))
    }
    /// A turn's reports say it has not acted until its agent calls a tool or
    /// says something, and a turn that ends without either still says so.
    #[tokio::test]
    async fn a_turn_has_not_acted_before_its_agent_does_anything() {
        let dir = tempfile::tempdir().unwrap();
        let (core, progress, gate) = paced_turn(dir.path(), vec![done()], 0).await;
        until("the turn runs", || progress_state(&progress) == "running").await;
        assert_eq!(
            reports(&progress),
            [report(1, "starting", false), report(2, "running", false)]
        );
        gate.add_permits(1);
        until("the turn ends", || progress_state(&progress) == "completed").await;
        assert_eq!(
            reports(&progress).last(),
            Some(&report(3, "completed", false))
        );
        core.shutdown().await;
    }
    /// The first tool call, or the first output, reports
    /// acted at once under the next revision, with no change of state. It is
    /// reported once, and every later report keeps it.
    #[tokio::test]
    async fn the_first_tool_call_and_the_first_output_each_report_acted_once() {
        for first in [tool_call(), text()] {
            let dir = tempfile::tempdir().unwrap();
            let (core, progress, gate) =
                paced_turn(dir.path(), vec![first, text(), tool_call(), done()], 0).await;
            until("the turn runs", || progress_state(&progress) == "running").await;
            assert_eq!(reports(&progress).len(), 2);
            gate.add_permits(1);
            until("acted is reported", || reports(&progress).len() == 3).await;
            assert_eq!(reports(&progress)[2], report(3, "running", true));
            gate.add_permits(3);
            until("the turn ends", || progress_state(&progress) == "completed").await;
            assert_eq!(
                reports(&progress),
                [
                    report(1, "starting", false),
                    report(2, "running", false),
                    report(3, "running", true),
                    report(4, "completed", true)
                ]
            );
            core.shutdown().await;
        }
    }
    /// A turn whose agent acts and ends in one breath still
    /// ends as acted.
    #[tokio::test]
    async fn a_turn_that_ends_at_once_still_reports_that_it_acted() {
        let dir = tempfile::tempdir().unwrap();
        let (core, progress, _gate) = paced_turn(dir.path(), vec![text(), done()], 2).await;
        until("the turn ends", || progress_state(&progress) == "completed").await;
        let all = reports(&progress);
        assert_eq!(
            all.last().map(|last| (last.1.as_str(), last.2)),
            Some(("completed", Some(true)))
        );
        assert_eq!(
            all.windows(2).filter(|pair| pair[0].2 != pair[1].2).count(),
            1,
            "it flips once and never goes back: {all:?}"
        );
        core.shutdown().await;
    }
    /// What a turn did is on disk, so the report a started
    /// again runtime makes for the turn it lost still says it acted. The
    /// message's next attempt is a new command and starts as not acted.
    #[tokio::test]
    async fn acted_survives_a_restart_of_the_runtime() {
        let dir = tempfile::tempdir().unwrap();
        let (core, progress, gate) = paced_turn(dir.path(), vec![tool_call(), done()], 0).await;
        until("the turn runs", || progress_state(&progress) == "running").await;
        gate.add_permits(1);
        until("acted is reported", || reports(&progress).len() == 3).await;
        gate.add_permits(1);
        until("the turn ends", || progress_state(&progress) == "completed").await;
        core.shutdown().await;
        // The fixture stands for a process killed while the turn ran: its
        // reports were sent, its row never ended.
        let database = progress.database.clone();
        progress
            .connect()
            .unwrap()
            .execute_batch("DELETE FROM zuse_task_execution_outbox;UPDATE zuse_task_execution_progress SET state='running',revision=3,process_nonce='killed-process'")
            .unwrap();
        drop(core);
        drop(progress);
        let reopened = setup(dir.path()).await;
        let progress = Publisher::open(&database, &boot(), &reopened).unwrap();
        assert_eq!(reports(&progress), [report(4, "outcome-unknown", true)]);
        let mut again = payload(dir.path());
        again.command_id = "message:2".into();
        progress.register(&again, "hmac-sha256:again").unwrap();
        assert_eq!(
            reports(&progress).last(),
            Some(&report(1, "starting", false))
        );
        reopened.shutdown().await;
    }
    /// A Stop dropped a message before its agent read it, the server ended it,
    /// and a person asked for it again. This computer still had the first
    /// attempt as one to start (2026-12-24: it refused the second).
    #[tokio::test]
    async fn the_next_attempt_takes_a_message_over_from_one_that_never_started() {
        let dir = tempfile::tempdir().unwrap();
        let core = setup(dir.path()).await;
        let database = EngineProfile::legacy_personal(dir.path(), "owner")
            .store_root()
            .join("docs.sqlite3");
        let progress = Publisher::open(&database, &boot(), &core).unwrap();
        let first = payload(dir.path());
        progress.register(&first, "hmac-sha256:fixture").unwrap();
        let mut again = payload(dir.path());
        again.command_id = "message:2".into();
        progress.register(&again, "hmac-sha256:again").unwrap();
        // Only the second one is still to start, and says so.
        assert_eq!(reports(&progress), [report(1, "starting", false)]);
        let still: Vec<(String, String)> = progress
            .connect()
            .unwrap()
            .prepare("SELECT command_id,state FROM zuse_task_execution_progress WHERE message_id IS NOT NULL")
            .unwrap()
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert_eq!(still, [("message:2".to_owned(), "starting".to_owned())]);
        core.shutdown().await;
    }
    /// A command an earlier runtime registered has no record of what its turn
    /// did. Its reports say nothing, which the server reads as acted.
    #[tokio::test]
    async fn a_command_from_before_acted_was_kept_reports_nothing_about_it() {
        let dir = tempfile::tempdir().unwrap();
        let core = setup(dir.path()).await;
        let database = EngineProfile::legacy_personal(dir.path(), "owner")
            .store_root()
            .join("docs.sqlite3");
        let progress = Publisher::open(&database, &boot(), &core).unwrap();
        progress
            .register(&payload(dir.path()), "hmac-sha256:fixture")
            .unwrap();
        progress
            .connect()
            .unwrap()
            .execute_batch(
                "DELETE FROM zuse_task_execution_outbox;DELETE FROM zuse_task_execution_acted",
            )
            .unwrap();
        progress
            .record(&zuse_engine::execution_progress::Fact {
                chat_id: "session".into(),
                message_id: "message".into(),
                command_id: Some("command".into()),
                assistant_message_id: None,
                state: zuse_engine::execution_progress::State::Running,
                at: 1,
            })
            .unwrap();
        assert_eq!(reports(&progress), [(2, "running".to_owned(), None)]);
        core.shutdown().await;
    }
    /// The previous process registered and admitted `command`, then an
    /// update swap replaced it. `ack`: the receipt its mailbox saved (`None`:
    /// still admitting). `claimed`: a drain marked it processed (the swap
    /// fell between drain and turn start).
    async fn restarted_after_admission(
        dir: &Path,
        ack: Option<&str>,
        claimed: bool,
        boot: &CloudRuntimeBootstrap,
        start: Start,
    ) -> (Arc<EngineCore>, Arc<Publisher>) {
        let core = setup(dir).await;
        let database = EngineProfile::legacy_personal(dir, "owner")
            .store_root()
            .join("docs.sqlite3");
        let progress = Publisher::open(&database, &self::boot(), &core).unwrap();
        let payload = payload(dir);
        progress.register(&payload, "hmac-sha256:fixture").unwrap();
        let entry:zuse_doc::SessionCommandEntry=serde_json::from_value(json!({"id":"command","payload":payload.payload,"issuedBy":"cloud-mailbox:hmac-sha256:fixture","issuedAt":crate::now_ms(),"expiresAt":9007199254740000i64,"status":"pending"})).unwrap();
        core.chat_runtime
            .admit("session", entry, None)
            .await
            .unwrap();
        let db = progress.connect().unwrap();
        db.execute_batch("CREATE TABLE IF NOT EXISTS zuse_cloud_command_receipts (command_id TEXT PRIMARY KEY, workspace_id TEXT NOT NULL,session_id TEXT NOT NULL,storage_incarnation_id TEXT NOT NULL,fingerprint TEXT NOT NULL,envelope TEXT NOT NULL,lease_json TEXT NOT NULL,acknowledgment TEXT,delivered INTEGER NOT NULL DEFAULT 0);").unwrap();
        db.execute(
            "INSERT INTO zuse_cloud_command_receipts(command_id,workspace_id,session_id,storage_incarnation_id,fingerprint,envelope,lease_json,acknowledgment,delivered) VALUES('command','task','session','disk','fixture','{}','{}',?1,1)",
            [ack.map(|state| json!({"commandId":"command","leaseToken":"lease","fingerprint":"fixture","state":state}).to_string())],
        )
        .unwrap();
        db.execute(
            "UPDATE zuse_task_execution_progress SET process_nonce='swapped-out-process'",
            [],
        )
        .unwrap();
        drop(db);
        core.shutdown().await;
        drop(core);
        drop(progress);
        if claimed {
            // Only now: while it lived, that process would settle a claim it
            // is not running.
            Connection::open(&database)
                .unwrap()
                .execute(
                    "INSERT INTO processed_commands(command_id,processed_at) VALUES('command',1)",
                    [],
                )
                .unwrap();
        }
        let reopened = setup(dir).await;
        let progress = Publisher::open_with(&database, boot, &reopened, start).unwrap();
        (reopened, progress)
    }
    async fn swapped_after_admission(
        dir: &Path,
        ack: Option<&str>,
        claimed: bool,
    ) -> (Arc<EngineCore>, Arc<Publisher>) {
        restarted_after_admission(dir, ack, claimed, &boot(), Start::AfterUpdateSwap).await
    }
    fn progress_state(progress: &Publisher) -> String {
        progress
            .connect()
            .unwrap()
            .query_row("SELECT state FROM zuse_task_execution_progress", [], |r| {
                r.get(0)
            })
            .unwrap()
    }
    /// The next generation of the same computer, from a server that keeps what
    /// it had.
    fn next_boot() -> CloudRuntimeBootstrap {
        let mut next = boot();
        next.runtime_generation = 2;
        next.extra.insert(
            zuse_protocol::cloud_task_commands::REDELIVER_FIELD.into(),
            json!(true),
        );
        next
    }
    type Answer = fn(&Value) -> (axum::http::StatusCode, Value);
    /// A server that answers every report with `answer`.
    async fn server(
        answer: Answer,
    ) -> (
        Authority,
        Arc<std::sync::Mutex<Vec<Value>>>,
        tokio::task::JoinHandle<()>,
    ) {
        let seen: Arc<std::sync::Mutex<Vec<Value>>> = Arc::default();
        let kept = seen.clone();
        let app = axum::Router::new().route(
            "/v1/cloud/workspaces/task/runtime/commands/progress",
            axum::routing::post(move |axum::Json(body): axum::Json<Value>| {
                let kept = kept.clone();
                async move {
                    kept.lock().unwrap().push(body.clone());
                    let (status, body) = answer(&body);
                    (status, axum::Json(body))
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let authority =
            Authority::new(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
        let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        (authority, seen, task)
    }
    async fn confirmed_then_drained(core: &Arc<EngineCore>, progress: &Publisher, answer: Answer) {
        let (authority, _, task) = server(answer).await;
        let (_boot, updates) = watch::channel(next_boot());
        progress
            .confirm_carried(&authority, &updates, &CancellationToken::new())
            .await
            .unwrap();
        task.abort();
        core.chat_runtime
            .complete_preparation(core.chat_runtime.preparation_epoch())
            .unwrap();
        core.chat_runtime.drain("session").await.unwrap();
        for _ in 0..200 {
            if !matches!(progress_state(progress).as_str(), "starting" | "running") {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }
    fn accepted(body: &Value) -> (axum::http::StatusCode, Value) {
        (
            axum::http::StatusCode::OK,
            json!({"commandId":body["commandId"],"revision":body["revision"]}),
        )
    }
    /// INVARIANT MSG-9: a computer that crashed with a message no agent got
    /// runs it once after it starts again, when the server kept it.
    #[tokio::test]
    async fn a_crash_before_the_claim_runs_the_message_once_when_the_server_kept_it() {
        for ack in [Some("applied"), None] {
            let dir = tempfile::tempdir().unwrap();
            let (core, progress) =
                restarted_after_admission(dir.path(), ack, false, &next_boot(), Start::Redeliver)
                    .await;
            assert_eq!(progress_state(&progress), "starting", "{ack:?}");
            confirmed_then_drained(&core, &progress, accepted).await;
            assert_eq!(progress_state(&progress), "completed", "{ack:?}");
            core.shutdown().await;
        }
    }
    /// INVARIANT MSG-57: after a crash the server hears what was lost before
    /// the computer asks it for more, or it would hand out first what was sent
    /// after that. A server that takes no report holds nothing up.
    #[tokio::test]
    async fn a_crash_is_told_before_the_computer_asks_for_more() {
        let refused: Answer = |_| {
            (
                axum::http::StatusCode::CONFLICT,
                json!({"error":"cloud_task_progress_runtime_fenced"}),
            )
        };
        let unavailable: Answer = |_| {
            (
                axum::http::StatusCode::SERVICE_UNAVAILABLE,
                json!({"error":"unavailable"}),
            )
        };
        for (answer, told) in [
            (accepted as Answer, true),
            (refused, false),
            (unavailable, false),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let applied = Some("applied");
            let (core, progress) =
                restarted_after_admission(dir.path(), applied, true, &boot(), Start::Redeliver)
                    .await;
            assert_eq!(progress_state(&progress), "outcome-unknown");
            let (authority, seen, task) = server(answer).await;
            let (_boot, updates) = watch::channel(boot());
            // It gives up after half a minute, which need not pass here.
            tokio::time::pause();
            let from = tokio::time::Instant::now();
            progress
                .confirm_carried(&authority, &updates, &CancellationToken::new())
                .await
                .unwrap();
            assert!(from.elapsed() <= CONFIRM_CARRIED + Duration::from_secs(1));
            tokio::time::resume();
            let seen = seen.lock().unwrap().clone();
            let last = seen.last().expect("the server was asked");
            if told {
                assert_eq!(last["state"], "outcome-unknown");
                assert_eq!(last["errorCode"], "runtime-process-lost");
            }
            assert_eq!(progress.next().unwrap().is_none(), told);
            task.abort();
            core.shutdown().await;
        }
    }
    /// INVARIANT MSG-10: the server ended it while the computer was away and
    /// may have offered it again, so it must not run here too. The same when
    /// the server takes no report for it any more.
    #[tokio::test]
    async fn a_message_the_server_gave_up_never_runs_after_a_crash() {
        let ended: Answer = |body| {
            (
                axum::http::StatusCode::OK,
                json!({"commandId":body["commandId"],"revision":1,"state":"outcome-unknown","terminal":true,"superseded":true}),
            )
        };
        let fenced: Answer = |_| {
            (
                axum::http::StatusCode::CONFLICT,
                json!({"error":"cloud_task_progress_runtime_fenced"}),
            )
        };
        for answer in [ended, fenced] {
            let dir = tempfile::tempdir().unwrap();
            let (core, progress) = restarted_after_admission(
                dir.path(),
                Some("applied"),
                false,
                &next_boot(),
                Start::Redeliver,
            )
            .await;
            confirmed_then_drained(&core, &progress, answer).await;
            assert_eq!(progress_state(&progress), "outcome-unknown");
            let doc = core.chat_runtime.reopen("session").unwrap();
            // It never ran, and it is still the person's message.
            let entries = doc.doc().read_entries().unwrap();
            assert_eq!(entries.len(), 1, "the message, and no reply");
            assert_eq!(entries[0].role, zuse_doc::MessageRole::User);
            assert!(
                progress.next().unwrap().is_none(),
                "nothing holds up the reports after it"
            );
            core.shutdown().await;
        }
    }
    /// INVARIANT MSG-12: a claimed message may have run. It is reported
    /// interrupted under the new generation, never run again by itself. Its
    /// next attempt takes over the message id.
    #[tokio::test]
    async fn a_crash_after_the_claim_reports_the_message_interrupted() {
        let dir = tempfile::tempdir().unwrap();
        let (core, progress) = restarted_after_admission(
            dir.path(),
            Some("applied"),
            true,
            &next_boot(),
            Start::Redeliver,
        )
        .await;
        assert_eq!(progress_state(&progress), "outcome-unknown");
        let (authority, seen, task) = server(accepted).await;
        progress.flush(&authority, &next_boot()).await.unwrap();
        task.abort();
        let last = seen.lock().unwrap().last().cloned().unwrap();
        assert_eq!(last["state"], "outcome-unknown");
        assert_eq!(last["errorCode"], "runtime-process-lost");
        let mut again = payload(dir.path());
        again.command_id = "message:2".into();
        progress.register(&again, "hmac-sha256:again").unwrap();
        core.shutdown().await;
    }
    /// INVARIANT UPD-20 (ZUSE-303, 2026-12-22: an image message sent seconds
    /// before an in-place update never ran and got no reply): the swap lands
    /// between admission and drain. The command never reached an agent, so
    /// the next process carries it and runs it exactly once; it is not
    /// retired as "outcome unknown".
    #[tokio::test]
    async fn a_command_admitted_before_an_update_swap_runs_once_after_it() {
        let dir = tempfile::tempdir().unwrap();
        let (reopened, progress) =
            swapped_after_admission(dir.path(), Some("applied"), false).await;
        assert_eq!(progress_state(&progress), "starting", "carried, not lost");
        reopened
            .chat_runtime
            .complete_preparation(reopened.chat_runtime.preparation_epoch())
            .unwrap();
        let handle = reopened.chat_runtime.reopen("session").unwrap();
        reopened.chat_runtime.drain("session").await.unwrap();
        tokio::time::timeout(Duration::from_secs(20), async {
            while progress_state(&progress) != "completed" {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("the carried command runs to completion");
        // A second drain (the boot kick) never runs it again.
        reopened.chat_runtime.drain("session").await.unwrap();
        let entries = handle.doc().read_entries().unwrap();
        let replies = entries
            .iter()
            .filter(|entry| entry.role == zuse_doc::MessageRole::Assistant)
            .count();
        let prompts = entries
            .iter()
            .filter(|entry| entry.role == zuse_doc::MessageRole::User)
            .count();
        assert_eq!((prompts, replies), (1, 1), "exactly one turn ran");
        let mut reports = Vec::new();
        while let Some(report) = progress.next().unwrap() {
            reports.push(serde_json::to_value(report.state).unwrap());
            progress
                .acknowledged(
                    &report,
                    &json!({"commandId":report.command_id,"revision":report.revision}),
                )
                .unwrap();
        }
        assert!(
            !reports.contains(&json!("outcome-unknown")),
            "never reported lost: {reports:?}"
        );
        assert_eq!(reports.last(), Some(&json!("completed")), "{reports:?}");
        reopened.shutdown().await;
    }
    /// The execution row is never failed by a planned swap (ZUSE-303,
    /// 2026-12-22 gate 51019633513: an image message's row ended
    /// `failed`/`unknown` seconds before the swap committed). A drain that
    /// meets the closed swap boundary leaves the command unclaimed and
    /// reports nothing; the successor runs it once and reports it completed.
    #[tokio::test]
    async fn a_drain_at_the_swap_boundary_never_fails_the_command() {
        let dir = tempfile::tempdir().unwrap();
        let core = setup(dir.path()).await;
        let database = EngineProfile::legacy_personal(dir.path(), "owner")
            .store_root()
            .join("docs.sqlite3");
        let progress = Publisher::open(&database, &boot(), &core).unwrap();
        core.chat_runtime
            .complete_preparation(core.chat_runtime.preparation_epoch())
            .unwrap();
        let handle = core.chat_runtime.reopen("session").unwrap();
        // The swap takes its boundary while the computer is idle.
        let parked = core
            .chat_runtime
            .try_park_for_update()
            .expect("an idle computer parks");
        // The command lands behind the boundary (admitted just before it).
        let payload = payload(dir.path());
        progress.register(&payload, "hmac-sha256:fixture").unwrap();
        let entry:zuse_doc::SessionCommandEntry=serde_json::from_value(json!({"id":"command","payload":payload.payload,"issuedBy":"cloud-mailbox:hmac-sha256:fixture","issuedAt":crate::now_ms(),"expiresAt":9007199254740000i64,"status":"pending"})).unwrap();
        handle.doc().queue_command(&entry).unwrap();
        core.chat_runtime.drain("session").await.unwrap();
        assert_eq!(progress_state(&progress), "starting", "not failed");
        assert!(
            handle
                .doc()
                .read_commands()
                .unwrap()
                .iter()
                .any(|row| row.id == "command"
                    && row.status == zuse_doc::SessionCommandStatus::Pending),
            "left unclaimed for the next process"
        );
        assert!(
            core.chat_runtime
                .unclaimed("session", "command", "hmac-sha256:fixture")
                .unwrap()
        );
        drop(parked);
        progress
            .connect()
            .unwrap()
            .execute(
                "UPDATE zuse_task_execution_progress SET process_nonce='swapped-out-process'",
                [],
            )
            .unwrap();
        let db = progress.connect().unwrap();
        db.execute_batch("CREATE TABLE IF NOT EXISTS zuse_cloud_command_receipts (command_id TEXT PRIMARY KEY, workspace_id TEXT NOT NULL,session_id TEXT NOT NULL,storage_incarnation_id TEXT NOT NULL,fingerprint TEXT NOT NULL,envelope TEXT NOT NULL,lease_json TEXT NOT NULL,acknowledgment TEXT,delivered INTEGER NOT NULL DEFAULT 0);").unwrap();
        db.execute(
            "INSERT INTO zuse_cloud_command_receipts(command_id,workspace_id,session_id,storage_incarnation_id,fingerprint,envelope,lease_json,acknowledgment,delivered) VALUES('command','task','session','disk','fixture','{}','{}',?1,1)",
            [json!({"commandId":"command","leaseToken":"lease","fingerprint":"fixture","state":"applied"}).to_string()],
        )
        .unwrap();
        drop(db);
        drop(handle);
        core.shutdown().await;
        drop(core);
        drop(progress);
        let reopened = setup(dir.path()).await;
        let progress =
            Publisher::open_with(&database, &boot(), &reopened, Start::AfterUpdateSwap).unwrap();
        reopened
            .chat_runtime
            .complete_preparation(reopened.chat_runtime.preparation_epoch())
            .unwrap();
        reopened.chat_runtime.reopen("session").unwrap();
        reopened.chat_runtime.drain("session").await.unwrap();
        tokio::time::timeout(Duration::from_secs(20), async {
            while progress_state(&progress) != "completed" {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("the successor runs it to completion");
        let mut reports = Vec::new();
        while let Some(report) = progress.next().unwrap() {
            reports.push(serde_json::to_value(report.state).unwrap());
            progress
                .acknowledged(
                    &report,
                    &json!({"commandId":report.command_id,"revision":report.revision}),
                )
                .unwrap();
        }
        assert!(
            !reports.contains(&json!("failed")) && !reports.contains(&json!("outcome-unknown")),
            "{reports:?}"
        );
        reopened.shutdown().await;
    }
    /// The swap lands while the previous process was still admitting the
    /// command (its receipt has no acknowledgment): the row is carried for
    /// the mailbox, which replays the admission after the swap.
    #[tokio::test]
    async fn a_command_still_admitting_at_an_update_swap_is_carried_for_its_replay() {
        let dir = tempfile::tempdir().unwrap();
        let (reopened, progress) = swapped_after_admission(dir.path(), None, false).await;
        assert_eq!(progress_state(&progress), "starting");
        reopened.shutdown().await;
    }
    /// The swap lands between drain and turn start: the command was claimed,
    /// so its agent may have started. It stays quarantined (at most once).
    #[tokio::test]
    async fn a_command_claimed_before_an_update_swap_stays_quarantined() {
        let dir = tempfile::tempdir().unwrap();
        let (reopened, progress) = swapped_after_admission(dir.path(), Some("applied"), true).await;
        assert_eq!(progress_state(&progress), "outcome-unknown");
        reopened.shutdown().await;
    }
    /// An admission the server was told failed is not run behind its back.
    #[tokio::test]
    async fn a_command_acknowledged_outcome_unknown_is_not_carried() {
        let dir = tempfile::tempdir().unwrap();
        let (reopened, progress) =
            swapped_after_admission(dir.path(), Some("outcome-unknown"), false).await;
        assert_eq!(progress_state(&progress), "outcome-unknown");
        reopened.shutdown().await;
    }
    #[tokio::test]
    async fn expired_and_superseded_commands_have_factual_terminal_reports_without_model_calls() {
        let dir = tempfile::tempdir().unwrap();
        let core = setup(dir.path()).await;
        let database = EngineProfile::legacy_personal(dir.path(), "owner")
            .store_root()
            .join("docs.sqlite3");
        let progress = Publisher::open(&database, &boot(), &core).unwrap();
        let handle = core.chat_runtime.reopen("session").unwrap();
        let now = crate::now_ms();
        for (id, issued, expiry) in [
            ("expired", now, 0),
            ("old-stop", now, now + 60000),
            ("new-stop", now + 1, now + 60000),
        ] {
            let payload:CloudSessionCommand=serde_json::from_value(json!({"commandId":id,"sessionId":"session","runtimeBinding":{"version":2,"policyRevision":1,"cwdRelative":"."},"payload":{"kind":"interrupt"}})).unwrap();
            progress.register(&payload, "hmac-sha256:fixture").unwrap();
            let entry:zuse_doc::SessionCommandEntry=serde_json::from_value(json!({"id":id,"payload":payload.payload,"issuedBy":"cloud-mailbox:hmac-sha256:fixture","issuedAt":issued,"expiresAt":expiry,"status":"pending"})).unwrap();
            handle.doc().queue_command(&entry).unwrap();
        }
        core.chat_runtime.drain("session").await.unwrap();
        let db = progress.connect().unwrap();
        for (id, expected) in [
            ("expired", "cancelled"),
            ("old-stop", "cancelled"),
            ("new-stop", "completed"),
        ] {
            let actual: String = db
                .query_row(
                    "SELECT state FROM zuse_task_execution_progress WHERE command_id=?1",
                    [id],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(actual, expected);
        }
        assert!(core.sessions.watch_sessions().borrow().is_empty());
        core.shutdown().await;
    }
    #[tokio::test]
    async fn durable_stop_tombstone_prevents_delayed_run_after_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let original = setup(dir.path()).await;
        original.chat_runtime.require_canonical_commands();
        original
            .chat_runtime
            .bind_interrupt("session", "stop", Some(("command", "message")))
            .unwrap();
        assert!(
            original
                .chat_runtime
                .bind_interrupt("session", "stop", Some(("other-command", "other-message")))
                .is_err()
        );
        assert!(
            original
                .chat_runtime
                .bind_interrupt("other-session", "stop", Some(("command", "message")))
                .is_err()
        );
        original.shutdown().await;
        drop(original);
        let core = setup(dir.path()).await;
        core.chat_runtime.require_canonical_commands();
        let database = EngineProfile::legacy_personal(dir.path(), "owner")
            .store_root()
            .join("docs.sqlite3");
        let progress = Publisher::open(&database, &boot(), &core).unwrap();
        let payload = payload(dir.path());
        progress.register(&payload, "hmac-sha256:fixture").unwrap();
        let entry:zuse_doc::SessionCommandEntry=serde_json::from_value(json!({"id":"command","payload":payload.payload,"issuedBy":"cloud-mailbox:hmac-sha256:fixture","issuedAt":crate::now_ms(),"expiresAt":9007199254740000i64,"status":"pending"})).unwrap();
        core.chat_runtime
            .admit("session", entry, None)
            .await
            .unwrap();
        core.chat_runtime
            .complete_preparation(core.chat_runtime.preparation_epoch())
            .unwrap();
        let handle = core.chat_runtime.reopen("session").unwrap();
        core.chat_runtime.drain("session").await.unwrap();
        let state: String = progress
            .connect()
            .unwrap()
            .query_row(
                "SELECT state FROM zuse_task_execution_progress WHERE command_id='command'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(state, "cancelled");
        // It stays in the chat as the person wrote it; no agent got it.
        let entries = handle.doc().read_entries().unwrap();
        let kept: Vec<_> = entries.iter().map(|entry| entry.id.as_str()).collect();
        assert_eq!(kept, ["message"]);
        assert!(core.sessions.watch_sessions().borrow().is_empty());
        core.shutdown().await;
    }
    #[test]
    fn background_work_is_reported_while_live_and_once_when_it_ends() {
        let live = zuse_engine::BackgroundWork {
            tasks: 6,
            progress_at: 1_000,
        };
        // Live work with no turn: reported with how long it has been quiet.
        let report = background_report(Some(live), false, 61_000, "disk").unwrap();
        assert_eq!((report.tasks, report.quiet_ms), (6, 60_000));
        assert_eq!(report.storage_incarnation_id, "disk");
        // A progress stamp from a skewed clock is never a negative quiet.
        let ahead = background_report(Some(live), true, 500, "disk").unwrap();
        assert_eq!(ahead.quiet_ms, 0);
        // The work ended: one report says so, then nothing more.
        let ended = background_report(None, true, 61_000, "disk").unwrap();
        assert_eq!((ended.tasks, ended.quiet_ms), (0, 0));
        assert!(background_report(None, false, 61_000, "disk").is_none());
    }
    /// REGRESSION (2026-12-02 audit, #528): turns stayed "running" for 4.9 h
    /// and 17.8 h after their agent was gone, and each held its computer
    /// awake as a live turn. A heartbeat is a command write that holds idle
    /// sleep off and resets the server's liveness deadline, so a started
    /// turn earns one only while its run proves it is alive.
    #[test]
    fn a_started_turn_whose_run_is_gone_gets_no_heartbeat() {
        for preparing in [false, true] {
            assert!(
                !heartbeat_due("running", false, preparing),
                "a running turn with no live run kept its computer awake (preparing={preparing})"
            );
            assert!(heartbeat_due("running", true, preparing));
        }
        // Not started yet: alive while the computer prepares or an earlier
        // turn's run is alive, and silent once neither is.
        assert!(heartbeat_due("starting", false, true));
        assert!(heartbeat_due("starting", true, false));
        assert!(!heartbeat_due("starting", false, false));
        // Finished turns never beat, whatever the run is doing.
        for state in ["completed", "failed", "cancelled", "outcome-unknown"] {
            assert!(!heartbeat_due(state, true, true), "{state} kept beating");
        }
    }
}

#[cfg(test)]
mod executor_tests;

#[cfg(test)]
mod trace_tests {
    use super::*;

    /// Each state an attempt reports is one event of its message, by the
    /// name the server stores for the same report; an end the agent did not
    /// choose is a failure, and waiting for its lease is no event.
    #[test]
    fn each_reported_state_is_one_event_of_the_message() {
        use ExecutionState::*;
        let names = |state| event_of(state).map(Event::as_str);
        assert_eq!(names(Queued), None);
        assert_eq!(names(Starting), Some("claimed"));
        assert_eq!(names(Running), Some("started"));
        assert_eq!(names(WaitingInput), Some("waiting_input"));
        assert_eq!(names(Completed), Some("finished"));
        assert_eq!(names(Cancelled), Some("cancelled"));
        assert_eq!(names(Failed), Some("failed"));
        assert_eq!(names(OutcomeUnknown), Some("failed"));
    }

    /// A line is about a message: a command that is none's logs nothing, and
    /// reading its ids never fails the report.
    #[test]
    fn a_line_needs_no_row_and_no_message() {
        let mut db = Connection::open_in_memory().unwrap();
        let tx = db.transaction().unwrap();
        trace_tx(&tx, "nobody", Event::Started, None);
        tx.execute_batch("CREATE TABLE zuse_task_execution_progress(command_id TEXT PRIMARY KEY,workspace_id TEXT,session_id TEXT,message_id TEXT);INSERT INTO zuse_task_execution_progress VALUES('control','w','s',NULL),('run','w','s','m');").unwrap();
        trace_tx(&tx, "control", Event::Started, None);
        trace_tx(&tx, "run", Event::Failed, Some("stalled"));
        assert_eq!(traced_tx(&tx, "control"), None);
        let run = Some(("w".into(), "s".into(), "m".into()));
        assert_eq!(traced_tx(&tx, "run"), run);
    }
}
