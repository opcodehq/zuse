//! One owner for the chat lifecycle: admit a command, drain it, run the turn,
//! interrupt it, hold or resume the queue, gate on preparation, report turn
//! facts, flush, park and retire.
//!
//! The doc host drains commands and writes their outcomes; the sessions engine
//! runs turns. This module wires the two in one direction: the doc host owns
//! the sessions engine as its executor, and the sessions engine reaches the
//! doc host weakly, so a retired runtime frees without severing anything.
//! Embedders (the cloud guest, its mailbox) drive the lifecycle through this
//! interface instead of reaching into either half. Messages from outside a
//! chat (Slack, pull requests, Interns) come in through [`ChatRuntime::deliver`].
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use zuse_doc::SessionCommandEntry;

use crate::doc_host::{ChatDocHandle, DocHost};
use crate::execution::ExecutionDrain;
use crate::sessions::SessionsEngine;
use crate::{EngineError, execution_progress};

mod delivery;
pub use delivery::{Admission, Delivered, Delivery, Wake, key};

#[derive(Clone)]
pub struct ChatRuntime {
    docs: DocHost,
    runs: SessionsEngine,
    notes: Arc<delivery::Notes>,
}

/// Execution closed for a memory-preserving sleep (see [`ChatRuntime::park`]).
pub struct ParkedExecution {
    drain: ExecutionDrain,
    /// Chats whose waiting question an update boundary carried. Resuming
    /// without the update forgets the carry: the live turns keep waiting.
    carried: Vec<String>,
}

impl ChatRuntime {
    /// Wire the doc host and the sessions engine. Drains pending in docs that
    /// are already open start now. Context kept for next turns is saved
    /// under `store_root`, or only in memory without one.
    pub fn new(docs: DocHost, runs: SessionsEngine, store_root: Option<&Path>) -> Self {
        runs.set_doc_host(docs.downgrade());
        docs.set_sessions(runs.clone());
        let notes = Arc::new(delivery::Notes::open(store_root));
        let taken = notes.clone();
        runs.set_prompt_context(Arc::new(move |chat: &str| taken.take(chat)));
        Self { docs, runs, notes }
    }

    /// Admit an authenticated mailbox command to the chat's durable queue.
    /// The entry's `issued_by` must name the mailbox fingerprint; a retry of
    /// the same id keeps the first request.
    pub async fn admit(
        &self,
        chat: &str,
        entry: SessionCommandEntry,
        source: Option<&zuse_protocol::slack::MessageSource>,
    ) -> Result<(), EngineError> {
        self.docs.admit_mailbox_command(chat, entry, source).await
    }

    /// Whether this mailbox command is already in the chat's durable queue.
    pub fn admitted(
        &self,
        chat: &str,
        command: &str,
        fingerprint: &str,
    ) -> Result<bool, EngineError> {
        self.docs
            .mailbox_command_admitted(chat, command, fingerprint)
    }

    /// Whether a launch accepted before mailbox receipts existed already ran.
    pub fn launch_admitted(
        &self,
        chat: &str,
        command: &str,
        message: &str,
        prompt: &str,
    ) -> Result<bool, EngineError> {
        self.docs
            .legacy_launch_admitted(chat, command, message, prompt)
    }

    /// Whether this mailbox command never reached an agent: nothing claimed
    /// it, and it waits in the queue or never entered it. A runtime that
    /// replaced its predecessor in a planned update swap carries such a
    /// command instead of retiring it.
    pub fn unclaimed(
        &self,
        chat: &str,
        command: &str,
        fingerprint: &str,
    ) -> Result<bool, EngineError> {
        self.docs
            .mailbox_command_unclaimed(chat, command, fingerprint)
    }

    /// Retire a mailbox command whose outcome a lost process can no longer
    /// report. Live work keeps its own outcome.
    pub fn quarantine(
        &self,
        chat: &str,
        command: &str,
        fingerprint: &str,
    ) -> Result<(), EngineError> {
        self.docs
            .quarantine_mailbox_command(chat, command, fingerprint)
    }

    /// End a mailbox message a Stop reached while it was still being prepared.
    /// `false`, with nothing changed, unless it is certain that it never
    /// entered the chat's queue.
    pub fn stop_unsent(
        &self,
        chat: &str,
        command: &str,
        message: &str,
        prompt: &str,
        at: i64,
    ) -> Result<bool, EngineError> {
        self.docs
            .stop_unsent_command(chat, command, message, prompt, at)
    }

    /// Keep the place the server gave `command` among the computer's commands.
    /// It decides what a Stop ends, not when either one gets here. Before
    /// [`Self::bind_interrupt`] and [`Self::admit`].
    pub fn place(&self, chat: &str, command: &str, place: i64) -> Result<(), EngineError> {
        self.docs.place_cloud_command(chat, command, place)
    }

    /// Bind a cloud Stop to the one run it targets (`(command, message)`). One
    /// that names its own command is for whatever runs; `None` stops nothing.
    pub fn bind_interrupt(
        &self,
        chat: &str,
        command: &str,
        target: Option<(&str, &str)>,
    ) -> Result<(), EngineError> {
        self.docs.bind_cloud_interrupt(chat, command, target)
    }

    /// Execute only commands admitted through [`Self::admit`]; commands that
    /// arrive through the replicated document are rejected.
    pub fn require_canonical_commands(&self) {
        self.docs.require_canonical_cloud_commands();
    }

    /// Whether the user pressed Stop on this chat since it opened.
    pub fn stop_requested(&self, chat: &str) -> Result<bool, EngineError> {
        Ok(self.docs.open_local(chat)?.stop_requested())
    }

    /// Open a chat without connecting it, and keep its handle for a later
    /// [`Self::flush`].
    pub fn reopen(&self, chat: &str) -> Result<Arc<ChatDocHandle>, EngineError> {
        self.docs.open_local(chat)
    }

    /// Hold every open queue (shutdown, sleep): an ending turn promotes nothing.
    pub fn pause_all(&self) {
        self.docs.pause_all_queues();
    }

    /// Hold the chat's queue durably, across restarts, until a send resumes it.
    pub fn pause(&self, chat: &str) -> Result<Arc<ChatDocHandle>, EngineError> {
        self.docs.pause_chat_queue(chat)?;
        self.docs.open_local(chat)
    }

    /// Drain every open chat's commands and queue now.
    pub fn kick(&self) {
        self.docs.kick_drains();
    }

    /// Drain one chat's commands now and return once the pass ends.
    pub async fn drain(&self, chat: &str) -> Result<(), EngineError> {
        let handle = self.docs.open_local(chat)?;
        self.docs.drain_commands(&handle).await;
        Ok(())
    }

    /// Gate model turns until [`Self::complete_preparation`] with the returned
    /// epoch. Controls (Stop, answers) still run.
    pub fn require_preparation(&self) -> u64 {
        self.runs.require_preparation()
    }

    pub fn preparation_epoch(&self) -> u64 {
        self.runs.preparation_epoch()
    }

    /// Open the gate. Fails if a newer preparation started or it is already
    /// open. Held commands wait for the next [`Self::kick`].
    pub fn complete_preparation(&self, epoch: u64) -> Result<(), EngineError> {
        self.runs.complete_preparation(epoch)
    }

    pub fn preparation_ready(&self) -> bool {
        self.runs.agent_preparation_ready()
    }

    pub fn turn_in_flight(&self, chat: &str) -> bool {
        self.runs.turn_in_flight(chat)
    }

    /// The message whose turn waits, across a runtime update, for the
    /// answer to a question carried in this chat.
    pub fn carried_question_message(&self, chat: &str) -> Option<String> {
        self.runs.carried_question_message(chat)
    }

    /// Whether `message`'s turn waits for the answer to a carried question.
    pub fn carries_question_of(&self, chat: &str, message: &str) -> bool {
        self.runs.carries_question_of(chat, message)
    }

    /// End the question `message` carried in this chat without an answer: its
    /// card closes and its turn is reported cancelled. `false` if there is none.
    pub fn end_carried_question(&self, chat: &str, message: &str) -> Result<bool, EngineError> {
        self.runs
            .end_carried_question(chat, |kept| kept.is_of(message))
    }

    /// Call before the shutdown of a computer about to be replaced: it carries
    /// no question over (see [`SessionsEngine::end_questions_for_replacement`]).
    pub fn end_questions_for_replacement(&self) -> Result<(), EngineError> {
        self.runs.end_questions_for_replacement()
    }

    /// Any turn working or waiting on input, or a live voice session: state
    /// an in-place restart would lose. Not activity; see [`Self::any_working`].
    pub fn any_active(&self) -> bool {
        self.runs.any_active()
    }

    /// The computer is doing work: a turn is working (streaming, running
    /// tools) or a voice call is live. A turn waiting for the user's answer
    /// is not work. Idle sleep, update downloads and CLI installs all wait
    /// on this, and only this.
    pub fn any_working(&self) -> bool {
        self.runs.any_working()
    }

    /// A turn of one of `agents` is working (or their runtime holds live
    /// background work or undelivered steers). Another agent's turn, or any
    /// turn waiting for the user's answer, does not count.
    pub fn agents_working(&self, agents: &[zuse_protocol::HarnessId]) -> bool {
        self.runs.agents_working(agents)
    }

    /// The newest liveness tick of a working turn. `None` without one.
    pub fn latest_working_run_alive_at(&self) -> Option<i64> {
        self.runs.latest_working_run_alive_at()
    }

    /// The background work every live runtime holds beside its turns
    /// (background subagents, tasks and shells), with its last progress.
    /// `None` when there is none.
    pub fn background_work(&self) -> Option<crate::BackgroundWork> {
        self.runs.background_work()
    }

    /// When the chat's run last proved it is alive. `None` without a run.
    pub fn run_alive_at(&self, chat: &str) -> Option<i64> {
        self.runs.run_alive_at(chat)
    }

    /// The newest liveness tick of any running turn, server-admitted or not.
    pub fn latest_run_alive_at(&self) -> Option<i64> {
        self.runs.latest_run_alive_at()
    }

    /// Receive every command's execution facts. Set once.
    pub fn set_execution_observer(
        &self,
        observer: execution_progress::Observer,
    ) -> Result<(), EngineError> {
        self.runs.set_execution_observer(observer)
    }

    /// End a turn that stays silent this long with nothing in flight, for
    /// agents without a stall window of their own. Set once.
    pub fn set_turn_stall_fallback(&self, window: Duration) -> Result<(), EngineError> {
        self.runs.set_turn_stall_fallback(window)
    }

    /// Persist one held chat now. Works after [`Self::retire`].
    pub fn flush(&self, handle: &ChatDocHandle) -> Result<(), EngineError> {
        self.docs.flush_chat_checked(handle)
    }

    /// Close every execution entry point, settle live turns and persist every
    /// open chat. Processes, queues and workers stay; the caller must stop
    /// delivery first.
    pub async fn park(&self) -> Result<ParkedExecution, EngineError> {
        let drain = self.runs.execution_admission().close()?;
        let settle = async {
            // Stop already-live turns so admitted nested requests can settle.
            self.runs.settle_retained_turns().await?;
            drain.drained().await;
            // An admitted startup may have completed during the first drain.
            // With no remaining permits and admission closed, the final run set
            // is stable. Stop its turns without terminating persistent runtimes.
            self.runs.settle_retained_turns().await?;
            drain.drained().await;
            self.docs.flush_all_checked()?;
            if let Some(workspace) = self.docs.workspace() {
                workspace.flush_checked()?;
            }
            Ok::<(), EngineError>(())
        };
        tokio::time::timeout(Duration::from_secs(35), settle)
            .await
            .map_err(|_| EngineError::Other("runtime_execution_drain_timed_out".into()))??;
        Ok(ParkedExecution {
            drain,
            carried: Vec::new(),
        })
    }

    /// An update never settles or cancels an active turn. This non-waiting
    /// boundary closes execution atomically with pending execution permits.
    fn update_busy(&self) -> bool {
        self.runs.any_active() || self.runs.update_has_pending_work() || self.docs.has_queued_work()
    }
    pub fn try_park_idle(&self) -> Option<ParkedExecution> {
        // Do not briefly close admission in front of a runnable follow-up:
        // its turn-end drainer could otherwise lose admission and its wake.
        if self.update_busy() {
            return None;
        }
        let drain = self.runs.execution_admission().try_close_idle()?;
        if self.update_busy() || self.docs.flush_all_checked().is_err() {
            let _ = drain.reopen(self.runs.execution_admission());
            self.docs.kick_drains();
            return None;
        }
        Some(ParkedExecution {
            drain,
            carried: Vec::new(),
        })
    }

    /// An in-place runtime update would end live state the restarted runtime
    /// cannot bring back: a working turn, a live voice call, background work,
    /// undelivered steers, runnable queued work, or a turn waiting for an
    /// answer that cannot be carried (see
    /// [`SessionsEngine::waiting_turns_carriable`]). A turn that only waits
    /// for the user's answer to a question does not hold the update.
    pub fn update_would_interrupt(&self) -> bool {
        self.runs.any_working()
            || self.runs.update_has_pending_work()
            || self.docs.has_queued_work()
            || !self.runs.waiting_turns_carriable()
    }

    /// The boundary for an in-place runtime update. Like
    /// [`Self::try_park_idle`], except a turn waiting for the user's answer
    /// to a question is carried instead of holding the update: its question
    /// is saved, stays open in the transcript, and its answer, whenever it
    /// arrives, resumes the turn exactly once on the restarted runtime. An
    /// answer arriving during the swap waits in the mailbox, like any message.
    pub fn try_park_for_update(&self) -> Option<ParkedExecution> {
        if self.update_would_interrupt() {
            return None;
        }
        let drain = self.runs.execution_admission().try_close_idle()?;
        let reopen = |drain: ExecutionDrain| {
            let _ = drain.reopen(self.runs.execution_admission());
            self.docs.kick_drains();
        };
        if self.update_would_interrupt() || self.docs.flush_all_checked().is_err() {
            reopen(drain);
            return None;
        }
        match self.runs.carry_waiting_questions() {
            Ok(carried) => Some(ParkedExecution { drain, carried }),
            Err(error) => {
                tracing::warn!(%error, "runtime update could not carry a waiting question");
                reopen(drain);
                None
            }
        }
    }
    /// The boundary for adopting new CLI bundles of `agents`: none of their
    /// turns is working and no admitted operation could start one. Turns of
    /// other agents keep working and turns waiting for the user keep
    /// waiting; they run from their own bundle, which stays on disk while in
    /// use. Execution admission stays closed until the returned value is
    /// resumed.
    pub fn try_park_for_cli(&self, agents: &[zuse_protocol::HarnessId]) -> Option<ParkedExecution> {
        let busy = || self.runs.agents_working(agents) || self.docs.has_queued_work();
        if busy() {
            return None;
        }
        let drain = self.runs.execution_admission().try_close_idle()?;
        if busy() {
            let _ = drain.reopen(self.runs.execution_admission());
            self.docs.kick_drains();
            return None;
        }
        Some(ParkedExecution {
            drain,
            carried: Vec::new(),
        })
    }
    pub async fn idle_hint(&self) {
        let admission = self.runs.execution_admission();
        loop {
            let generation = admission.idle_generation();
            admission.idle_changed(generation).await;
            if !self.update_would_interrupt() {
                return;
            }
        }
    }
    pub fn retire_idle_for_cli_update(&self, agents: &[zuse_protocol::HarnessId]) {
        self.runs.retire_idle_for_cli_update(agents);
    }

    /// Reopen what [`Self::park`] closed and drain held work. Only after the
    /// authority renewed and the resume handshake passed.
    pub fn resume(&self, parked: ParkedExecution) -> Result<(), EngineError> {
        self.runs.drop_carried_questions(&parked.carried);
        parked.drain.reopen(self.runs.execution_admission())?;
        self.docs.kick_drains();
        Ok(())
    }

    /// Stop every live run (shutdown). Pause queues first.
    pub async fn stop_runs(&self) {
        self.runs.shutdown().await;
    }

    /// Retire the doc workers and persist every open chat (shutdown, last).
    pub async fn retire(&self) {
        self.docs.shutdown_workers().await;
        self.docs.flush_all();
    }
}
