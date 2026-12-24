//! The computer: one runtime process that leases commands, runs their turns
//! and reports. Its journal and unsent reports are on its disk and survive a
//! kill; the process does not.
//!
//! It follows `crates/cloud-runtime/src/{mailbox,task_progress}.rs`: a
//! restarted new runtime reports each turn it had started as lost and asks
//! about each it had only admitted before running it; an old runtime knows
//! nothing of that and the server ends what it had.
use super::*;
use std::collections::{BTreeMap, VecDeque};
use wire::ExecutionState as E;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Phase {
    /// Leased; the process has not durably taken it yet.
    Leased,
    /// Durably taken, and the server is told so (or will be).
    Admitted,
    /// It told the server it starts.
    Starting,
    Running,
    /// Its first tool call or output happened.
    Acted,
    Ended,
}

/// One leased command, as the computer read it.
#[derive(Clone, Debug)]
pub(super) struct Turn {
    pub command: String,
    pub order: i64,
    pub fingerprint: String,
    pub token: String,
    /// The message id the computer was given for it.
    pub seen_as: String,
    pub text: String,
    /// What it runs with: sandbox and plan mode, as sent.
    pub sandbox: Value,
    pub plan: Value,
    pub cut_off: bool,
    pub phase: Phase,
    pub acked: bool,
    pub revision: i64,
    /// The question its turn waits on, by the request's id.
    pub asking: Option<String>,
    /// It wrote down that it is about to act and reports so. It acts only
    /// once the server took that report: what it did is never unknown there.
    pub intends: bool,
    /// The computer started it itself (a project automation): the server
    /// sent no command for it.
    pub own: bool,
    /// The server has its record. Always so for a turn the server sent; for
    /// one the computer started, once the server took what it was told.
    pub told: bool,
    /// Its agent was launched. A runtime that waits for the server to take
    /// the turn's start says `running` first and launches after the answer.
    pub launched: bool,
    /// The command whose turn this message joined. It is in that turn: it
    /// runs and ends with it, and does nothing by itself.
    pub joined: Option<String>,
}

#[derive(Clone)]
pub(super) struct Report {
    pub command: String,
    pub revision: i64,
    pub state: E,
    pub code: Option<&'static str>,
    /// The plan's additive field. `None` on an old runtime.
    pub acted: Option<bool>,
}

pub(super) struct Computer {
    /// A runtime without `acted` and without the message lifecycle.
    pub old: bool,
    pub alive: bool,
    pub generation: i64,
    pub journal: BTreeMap<String, Turn>,
    pub outbox: VecDeque<Report>,
    /// Every command that is not a turn (an answer, a Stop), once per time
    /// it was handed to this computer.
    pub controls: Vec<String>,
    /// A turn the computer started itself (a project automation) runs. The
    /// server gave it no command for it.
    pub own: bool,
}

impl Computer {
    pub(super) fn new(old: bool) -> Self {
        Self {
            old,
            alive: true,
            generation: 1,
            journal: BTreeMap::new(),
            outbox: VecDeque::new(),
            controls: vec![],
            own: false,
        }
    }

    /// A lease arrived. One the journal already has is the same command.
    pub(super) fn take(
        &mut self,
        lease: &zuse_protocol::cloud_commands::RuntimeLease,
        opened: &Value,
    ) {
        let command = lease.command.command_id.clone();
        if let Some(turn) = self.journal.get_mut(&command) {
            // Handed out again, after a restart or because its lease ran out
            // unanswered: the newest lease answers it.
            turn.token = lease.lease_token.clone();
            turn.acked = false;
            return;
        }
        let request = &opened["payload"]["request"];
        self.journal.insert(
            command.clone(),
            Turn {
                command,
                order: lease.workspace_sequence,
                fingerprint: lease.command.fingerprint.clone(),
                token: lease.lease_token.clone(),
                seen_as: opened["payload"]["messageId"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned(),
                // A message that joins a running turn carries only its text.
                text: request["prompt"]
                    .as_str()
                    .or(opened["payload"]["prompt"].as_str())
                    .unwrap_or_default()
                    .to_owned(),
                sandbox: request["sandbox"].clone(),
                // Plan mode off is sent by leaving the field out.
                plan: Value::Bool(request["plan"] == true),
                cut_off: opened["runtimeBinding"]["cutOff"] == true,
                phase: Phase::Leased,
                acked: false,
                revision: 0,
                asking: None,
                intends: false,
                own: false,
                told: true,
                launched: false,
                joined: None,
            },
        );
    }

    /// A project automation starts a turn here. It runs at once: nobody
    /// sent it. The server is told of it before the first report about it.
    /// Returns its command.
    pub(super) fn start_own(&mut self, number: u32, message: &str, text: &str) -> String {
        let command = format!("own:{number}");
        self.journal.insert(
            command.clone(),
            Turn {
                command: command.clone(),
                order: i64::MAX - 1_000 + i64::from(number),
                fingerprint: "self-started".into(),
                token: String::new(),
                seen_as: message.into(),
                text: text.into(),
                sandbox: Value::Null,
                plan: Value::Bool(false),
                cut_off: false,
                phase: Phase::Admitted,
                acked: true,
                revision: 0,
                asking: None,
                intends: false,
                own: true,
                told: false,
                launched: false,
                joined: None,
            },
        );
        self.advance(&command, Phase::Starting, None);
        command
    }

    /// A leased message joins the turn that runs: it is taken and handed to
    /// that turn. The turn goes on, now for both.
    pub(super) fn join(&mut self, command: &str) {
        let turn = self
            .journal
            .values()
            .find(|turn| {
                turn.joined.is_none() && turn.phase >= Phase::Running && turn.phase < Phase::Ended
            })
            .map(|turn| turn.command.clone());
        self.advance(command, Phase::Admitted, None);
        self.advance(command, Phase::Starting, None);
        self.advance(command, Phase::Running, None);
        let joined = self.journal.get_mut(command).unwrap();
        joined.launched = true;
        joined.joined = turn;
    }

    /// Turns in `phase`, oldest lease first.
    pub(super) fn in_phase(&self, phase: Phase) -> Vec<String> {
        let mut turns: Vec<&Turn> = self
            .journal
            .values()
            .filter(|turn| turn.phase == phase && turn.joined.is_none())
            .collect();
        turns.sort_by_key(|turn| turn.order);
        turns.iter().map(|turn| turn.command.clone()).collect()
    }

    /// Whether a turn occupies the conversation on the computer.
    pub(super) fn busy(&self) -> bool {
        self.own
            || self
                .journal
                .values()
                .any(|turn| matches!(turn.phase, Phase::Starting | Phase::Running | Phase::Acted))
    }

    /// Whether anything keeps the computer from going to sleep: a turn that
    /// works, or a command it has and has not begun. A turn that waits for a
    /// person's answer does not.
    pub(super) fn working(&self) -> bool {
        self.own
            || self
                .journal
                .values()
                .any(|turn| turn.phase < Phase::Ended && turn.asking.is_none())
    }

    /// Before its first tool call or output a turn says that it acts. A
    /// runtime from before `acted` says nothing.
    pub(super) fn intend(&mut self, command: &str) {
        self.append(command, E::Running, None, Some(true));
        self.journal.get_mut(command).unwrap().intends = true;
    }

    fn append(&mut self, command: &str, state: E, code: Option<&'static str>, acted: Option<bool>) {
        let turn = self.journal.get_mut(command).expect("a journaled turn");
        turn.revision += 1;
        let acted = if self.old { None } else { acted };
        self.outbox.push_back(Report {
            command: command.into(),
            revision: turn.revision,
            state,
            code,
            acted,
        });
    }

    /// Move a turn on by one phase and write the report that says so.
    pub(super) fn advance(&mut self, command: &str, to: Phase, code: Option<&'static str>) {
        let from = self.journal[command].phase;
        match to {
            Phase::Admitted => {}
            // A runtime that knows `acted` says so on every report.
            Phase::Starting => self.append(command, E::Starting, None, Some(false)),
            Phase::Running => self.append(command, E::Running, None, Some(false)),
            // It said so before (`intend`), where the server can read it.
            Phase::Acted => {}
            Phase::Ended => {
                let state = if code.is_some() {
                    E::Failed
                } else {
                    E::Completed
                };
                let acted = from >= Phase::Acted || self.journal[command].intends;
                self.append(command, state, code, Some(acted));
            }
            Phase::Leased => unreachable!("a turn is never leased twice in its journal"),
        }
        self.journal.get_mut(command).unwrap().phase = to;
        if to == Phase::Ended {
            // The messages that joined the turn end with it, the same way.
            let joined: Vec<String> = self
                .journal
                .values()
                .filter(|turn| turn.joined.as_deref() == Some(command) && turn.phase < Phase::Ended)
                .map(|turn| turn.command.clone())
                .collect();
            for joined in joined {
                self.advance(&joined, Phase::Ended, code);
            }
        }
    }

    /// The running turn asks the person a question and waits. A question is
    /// output: the turn has acted. Returns the request's id.
    pub(super) fn ask(&mut self, command: &str) -> String {
        let request = format!("ask:{command}");
        self.append(command, E::WaitingInput, None, Some(true));
        let turn = self.journal.get_mut(command).unwrap();
        turn.phase = Phase::Acted;
        turn.asking = Some(request.clone());
        request
    }

    /// The answer to `request` arrived: its turn runs on. Returns the turn.
    pub(super) fn answered(&mut self, request: &str) -> Option<String> {
        let command = self
            .journal
            .values()
            .find(|turn| turn.asking.as_deref() == Some(request) && turn.phase == Phase::Acted)?
            .command
            .clone();
        self.journal.get_mut(&command).unwrap().asking = None;
        self.append(&command, E::Running, None, Some(true));
        Some(command)
    }

    /// The computer comes back on another disk (archived, then restored):
    /// nothing of what it had is there.
    pub(super) fn replace(&mut self, generation: i64) {
        self.alive = true;
        self.generation = generation;
        self.journal.clear();
        self.outbox.clear();
        self.own = false;
    }

    pub(super) fn kill(&mut self) {
        self.alive = false;
        // A turn of its own dies with the process: nobody asked for it.
        self.own = false;
    }

    /// The process starts again on the same disk, as generation `generation`.
    /// Returns what it did with each turn it had, for the trace.
    pub(super) fn restart(&mut self, generation: i64) -> Vec<String> {
        self.alive = true;
        self.generation = generation;
        let mut said = vec![];
        let commands: Vec<String> = self.journal.keys().cloned().collect();
        for command in commands {
            let phase = self.journal[&command].phase;
            match phase {
                // Never durably taken: the server hands it out again.
                Phase::Leased => {
                    self.journal.remove(&command);
                    said.push(format!("{command}: forgotten, never taken"));
                }
                // A turn that waits for an answer is carried by a runtime
                // that keeps its messages: it still waits.
                Phase::Acted if !self.old && self.journal[&command].asking.is_some() => {
                    said.push(format!("{command}: carried, still asking"));
                }
                // It had said that it starts and had not launched: it asks
                // again, and launches only if the server still wants it.
                Phase::Running
                    if !self.old
                        && !self.journal[&command].launched
                        && !self.journal[&command].own =>
                {
                    self.append(&command, E::Running, None, Some(false));
                    said.push(format!("{command}: not launched, asking the server again"));
                }
                Phase::Running | Phase::Acted => self.lost(&command, &mut said),
                // A turn of its own that had not run yet died with the
                // process too: nobody will hand it out again.
                Phase::Admitted | Phase::Starting if self.journal[&command].own => {
                    self.lost(&command, &mut said)
                }
                Phase::Admitted | Phase::Starting if self.old => {
                    // It gave up what it had; the server ends it by the
                    // generation, and takes no report for it.
                    self.journal.get_mut(&command).unwrap().phase = Phase::Ended;
                    said.push(format!("{command}: given up (old runtime)"));
                }
                Phase::Admitted | Phase::Starting => {
                    // Ask the server before it may start.
                    self.append(&command, E::Starting, None, Some(false));
                    self.journal.get_mut(&command).unwrap().phase = Phase::Starting;
                    said.push(format!("{command}: carried, asking the server"));
                }
                Phase::Ended => {}
            }
        }
        if self.old {
            // Its unsent reports named the old generation.
            self.outbox.clear();
        }
        said
    }

    /// The process died under a turn that had begun: all it can say is that
    /// the outcome is unknown.
    fn lost(&mut self, command: &str, said: &mut Vec<String>) {
        let turn = &self.journal[command];
        // One that meant to act may have.
        let acted = turn.phase == Phase::Acted || turn.intends;
        self.append(
            command,
            E::OutcomeUnknown,
            Some("runtime-process-lost"),
            Some(acted),
        );
        self.journal.get_mut(command).unwrap().phase = Phase::Ended;
        said.push(format!("{command}: lost while it ran"));
    }

    /// The server answered the head report.
    pub(super) fn reported(&mut self, answer: &Result<Value, String>) -> String {
        let Some(report) = self.outbox.front().cloned() else {
            return "nothing to report".into();
        };
        match answer {
            Ok(value) if value["superseded"] == true => {
                // The server ended it meanwhile: it must not run here.
                self.outbox.retain(|other| other.command != report.command);
                if let Some(turn) = self.journal.get_mut(&report.command) {
                    turn.phase = Phase::Ended;
                }
                format!("superseded as {}", value["state"])
            }
            Ok(_) => {
                self.outbox.pop_front();
                "taken".into()
            }
            Err(code) if code == "cloud_task_progress_runtime_fenced" => {
                // Disowned: drop every report for it, never run it.
                self.outbox.retain(|other| other.command != report.command);
                if let Some(turn) = self.journal.get_mut(&report.command) {
                    turn.phase = Phase::Ended;
                }
                "disowned".into()
            }
            Err(code) => format!("kept ({code})"),
        }
    }
}
