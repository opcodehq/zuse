//! One run: the actors, the one scheduler that picks whose step is next, the
//! fake clock, and the checks after every step.
//!
//! Nothing here runs concurrently and nothing sleeps. A step is one actor
//! doing one thing (one request handled, one report sent, one process
//! killed); the seed alone decides the order, so a failing seed replays.
use super::*;
use client::{Answer, Client, Packet, RowState};
use computer::{Computer, Phase};
use lifecycle::Machine;
use model::{Did, Known, Model, S, Snapshot};
use server::Reply;
use std::collections::BTreeMap;
use zuse_protocol::messages::{Act, Intent, Verb};

#[derive(Clone, Debug)]
pub(super) enum Step {
    Compose {
        client: usize,
        file: bool,
        plan: bool,
        queue: bool,
    },
    Upload {
        client: usize,
        commit: bool,
    },
    Send {
        client: usize,
    },
    Cancel {
        client: usize,
        id: String,
    },
    Retry {
        client: usize,
        id: String,
    },
    Dismiss {
        client: usize,
        id: String,
    },
    ClientCrash(usize),
    ClientStart(usize),
    /// The person goes to another workspace, or comes back.
    Switch(usize),
    Acknowledge(usize),
    /// A server takes a request. `answer=false`: it crashed after its commit.
    Handle {
        packet: usize,
        server: usize,
        answer: bool,
    },
    DropRequest(usize),
    DuplicateRequest(usize),
    /// A copy of a request under the same id with other bytes.
    OtherBytes(usize),
    /// A copy of a request as another client version words it.
    OtherShape(usize),
    Hear(usize),
    DropReply(usize),
    DuplicateReply(usize),
    Drain(usize),
    Liveness(usize),
    Backstop(usize),
    Sweep(usize),
    Lease,
    Admit(String),
    Ack(String),
    Begin(String),
    Run(String),
    /// The agent is launched: the server took the turn's start.
    Launch(String),
    /// The turn says that it is about to act (a runtime that knows `acted`).
    Intend(String),
    Act(String),
    End {
        command: String,
        failed: bool,
    },
    /// Send the oldest unsent report. `heard=false`: the answer was lost.
    Report {
        heard: bool,
    },
    Kill,
    Restart,
    Sleep,
    PauseDone,
    WakeDone {
        ok: bool,
    },
    Tick(i64),
    PlanLost,
    PlanBack,
    /// A person changes what a waiting message says.
    Edit {
        client: usize,
        id: String,
    },
    /// A person moves a waiting message among the waiting.
    Move {
        client: usize,
        id: String,
        to: usize,
    },
    /// An act on a message: pressed on a stale view (the message has moved
    /// on) or on an id the server never saw.
    Press {
        client: usize,
        id: String,
        verb: u8,
    },
    /// Uploads older than the server keeps an unsent file for.
    Expire,
    /// The running turn asks the person a question.
    Ask(String),
    /// The person answers the question that turn waits on.
    Answer(String),
    /// The sleeping computer is archived and restored: a new disk.
    Replace,
    /// The computer starts a turn of its own (a project automation), says
    /// that it runs, ends it.
    OwnStart,
    OwnBeat,
    OwnEnd,
    /// The computer tells the server of a turn it started itself: before
    /// its first report about it, and (a duplicate) again later.
    OwnTell(String),
    /// A resume in flight finds the computer archived and restores it: it
    /// comes up on a new disk.
    WakeRestored,
    /// Nothing happens for the longest a computer may stay awake: its
    /// runtime is there and says nothing of what it took.
    Quiet,
    /// A request of a released app that is no message: pause, or an edit
    /// lease.
    OldApp {
        command: String,
        /// The request's action, as that app words it.
        action: Value,
    },
    /// An agent sends a message into the conversation: a worker thread's
    /// report to its Intern, or an agent of another conversation.
    Agent {
        report: bool,
    },
    /// The next server call that makes this durable write dies after its
    /// commit, before it answers: `lease`, `ack`, `report` or `release`.
    Fault(&'static str),
}

pub(super) struct World<'a> {
    pub db: &'a db::Db,
    pub seed: u64,
    pub rng: rng::Rng,
    pub clock: i64,
    pub objects: Arc<objects::Store>,
    pub servers: Vec<Arc<RuntimeControl>>,
    pub clients: Vec<Client>,
    pub computer: Computer,
    pub requests: Vec<Packet>,
    pub replies: Vec<Answer>,
    pub model: Model,
    pub last: Snapshot,
    pub trace: Vec<String>,
    pub steps: usize,
    /// Messages each client may still write.
    pub budget: usize,
    sleeps: u32,
    /// The write after which a server dies next (the server's fault hook).
    fault: db::Armed,
    /// Faults armed so far.
    faults: u32,
    /// Messages agents sent so far, and how many they may send.
    agents: u32,
    agent_budget: u32,
    /// Questions turns asked so far, by command.
    asked: std::collections::BTreeSet<String>,
    /// Commands whose answer the server took.
    pub taken: std::collections::BTreeSet<String>,
    /// Commands whose answer the server refused, and how.
    pub refused: BTreeMap<String, Vec<String>>,
    /// Times the computer was archived and restored.
    replaces: u32,
    /// How the computer's last lease was refused, if it was.
    pub lease_refused: Option<String>,
    /// Turns the computer started itself.
    owns: u32,
    /// Times it told the server again of one the server already has.
    retold: u32,
    /// Times the computer sat silent past the quiet limit.
    quiets: u32,
    /// Acts pressed so far: each has its own identity.
    pressed: u32,
    /// The clock passed the age at which today's server deletes a file.
    pub expired: bool,
    /// The disk the computer runs on, once it was replaced.
    disk: Option<String>,
    /// What the last step answered an act with, to be checked against the
    /// stored facts around it.
    answered: Option<(String, Act, Reply)>,
    /// The server's answer to each answer a person gave, by its command.
    pub answers: BTreeMap<String, Result<Value, String>>,
    /// The server's answer to the last request of a released app.
    pub old_app: Option<Result<Value, String>>,
}

impl<'a> World<'a> {
    /// A fresh computer with its launch message accepted and nothing run.
    pub(super) async fn new(db: &'a db::Db, seed: u64, old_runtime: bool) -> World<'a> {
        db.reset().await;
        let objects = Arc::new(objects::Store::default());
        let fault = db::Armed::default();
        let servers = vec![
            db.server(objects.clone(), fault.clone()),
            db.server(objects.clone(), fault.clone()),
        ];
        db.computer(&servers[0], old_runtime).await;
        let mut model = Model {
            plan: true,
            old: old_runtime,
            ..Model::default()
        };
        let launch = db.ids.launch_message();
        model.known.insert(
            launch.clone(),
            Known {
                text: db::LAUNCH_TEXT.into(),
                accepted: true,
                ..Known::default()
            },
        );
        model.order.push(launch.clone());
        model
            .attempt_of
            .insert(db.ids.launch_command(), (launch, 1));
        let last = Snapshot::load(db).await;
        World {
            db,
            seed,
            rng: rng::Rng::new(seed),
            clock: db::T0,
            objects,
            servers,
            clients: vec![Client::new(0), Client::new(1)],
            computer: Computer::new(old_runtime),
            requests: vec![],
            replies: vec![],
            model,
            last,
            trace: vec![],
            steps: 0,
            budget: 3,
            sleeps: 0,
            fault,
            faults: 0,
            agents: 0,
            agent_budget: 2,
            asked: Default::default(),
            taken: Default::default(),
            refused: BTreeMap::new(),
            replaces: 0,
            lease_refused: None,
            owns: 0,
            retold: 0,
            quiets: 0,
            pressed: 0,
            expired: false,
            disk: None,
            answered: None,
            answers: BTreeMap::new(),
            old_app: None,
        }
    }

    fn ids(&self) -> &db::Ids {
        &self.db.ids
    }
    fn machine(&self) -> Machine {
        lifecycle::machine(&self.last.workspace)
    }

    /// Nothing keeps the computer awake: no turn works, on it or by the
    /// server's books, and it has said all it had to say. A turn that waits
    /// for a person's answer does not keep it awake.
    fn idle(&self) -> bool {
        !self.computer.working()
            && self.computer.outbox.is_empty()
            // An answer the server took is on its way to the computer.
            && self.model.answers_owed == 0
            && self
                .last
                .messages
                .values()
                .all(|seen| !seen.state.attempt_open() || seen.asks)
    }

    /// The turn at the head of the computer's reports that the server has no
    /// record of yet: one the computer started itself.
    fn untold(&self) -> Option<String> {
        let head = self.computer.outbox.front()?;
        let turn = self.computer.journal.get(&head.command)?;
        (turn.own && !turn.told).then(|| turn.command.clone())
    }

    /// Questions a person may answer now: asked, not taken yet, tried at
    /// most once.
    fn open_questions(&self) -> Vec<String> {
        self.asked
            .iter()
            .filter(|command| {
                !self.taken.contains(*command) && self.refused.get(*command).map_or(0, Vec::len) < 2
            })
            .cloned()
            .collect()
    }

    /// `count` messages run to their end before anything else happens: a
    /// long history (I9). A worker thread's reports, so no client is needed.
    pub(super) async fn history(&mut self, count: u32) -> Result<(), String> {
        self.say(
            "scheduler",
            format!("history: {count} finished messages first"),
        );
        for n in 0..=count {
            // The launch first, then one message at a time.
            if n > 0 {
                self.agent_budget = self.agents + 1;
                self.step(Step::Agent { report: true }).await?;
            }
            self.step(Step::Drain(0)).await?;
            self.step(Step::Lease).await?;
            let Some(command) = self.computer.in_phase(Phase::Leased).first().cloned() else {
                return Err(format!(
                    "history: message {n} was not given to the computer"
                ));
            };
            self.step(Step::Admit(command.clone())).await?;
            self.step(Step::Ack(command.clone())).await?;
            self.step(Step::Begin(command.clone())).await?;
            self.step(Step::Report { heard: true }).await?;
            self.step(Step::Run(command.clone())).await?;
            self.step(Step::Report { heard: true }).await?;
            self.step(Step::End {
                command,
                failed: false,
            })
            .await?;
            self.step(Step::Report { heard: true }).await?;
        }
        self.agent_budget = self.agents + 2;
        Ok(())
    }

    /// Every step some actor could take now, with how often to pick it.
    pub(super) fn enabled(&self) -> Vec<(u32, Step)> {
        let mut steps: Vec<(u32, Step)> = vec![];
        let machine = self.machine();
        for client in &self.clients {
            let c = client.name;
            if !client.up {
                steps.push((6, Step::ClientStart(c)));
                continue;
            }
            if client.outbox.len() < self.budget {
                steps.push((
                    5,
                    Step::Compose {
                        client: c,
                        file: false,
                        plan: false,
                        queue: false,
                    },
                ));
            }
            if let Some(row) = client.head() {
                if row.frozen.is_none() {
                    steps.push((
                        8,
                        Step::Upload {
                            client: c,
                            commit: true,
                        },
                    ));
                    steps.push((
                        1,
                        Step::Upload {
                            client: c,
                            commit: false,
                        },
                    ));
                }
            }
            if client.next_packet().is_some() {
                steps.push((8, Step::Send { client: c }));
            }
            for row in &client.outbox {
                let seen = self.last.messages.get(&row.id);
                let unanswered = row.state == RowState::Sending && row.frozen.is_some();
                let waiting = row.state == RowState::Sent
                    && seen.is_some_and(|seen| matches!(seen.state, S::Waiting | S::Sealed));
                if !row.cancelling && (unanswered || waiting) {
                    steps.push((
                        1,
                        Step::Cancel {
                            client: c,
                            id: row.id.clone(),
                        },
                    ));
                }
            }
            for (id, seen) in &self.last.messages {
                // A turn the computer started itself offers no Retry.
                if matches!(seen.state, S::Failed | S::Interrupted)
                    && seen.notice
                    && seen.origin.as_deref() != Some("self-started")
                {
                    steps.push((
                        3,
                        Step::Retry {
                            client: c,
                            id: id.clone(),
                        },
                    ));
                    steps.push((
                        1,
                        Step::Dismiss {
                            client: c,
                            id: id.clone(),
                        },
                    ));
                }
            }
            if self.pressed < 12 {
                for row in &client.outbox {
                    let seen = self.last.messages.get(&row.id);
                    if row.state == RowState::Sent
                        && !row.cancelling
                        && row.file.is_none()
                        && seen.is_some_and(|seen| seen.state == S::Waiting)
                    {
                        steps.push((
                            1,
                            Step::Edit {
                                client: c,
                                id: row.id.clone(),
                            },
                        ));
                        steps.push((
                            1,
                            Step::Move {
                                client: c,
                                id: row.id.clone(),
                                to: 0,
                            },
                        ));
                    }
                }
                steps.push((
                    1,
                    Step::Press {
                        client: c,
                        id: String::new(),
                        verb: 0,
                    },
                ));
            }
            steps.push((1, Step::ClientCrash(c)));
            steps.push((1, Step::Switch(c)));
            if client.open
                && client
                    .outbox
                    .iter()
                    .any(|row| matches!(row.state, RowState::Refused(_) | RowState::Cancelled))
            {
                steps.push((6, Step::Acknowledge(c)));
            }
        }
        for packet in 0..self.requests.len() {
            for server in 0..self.servers.len() {
                steps.push((
                    6,
                    Step::Handle {
                        packet,
                        server,
                        answer: true,
                    },
                ));
                steps.push((
                    1,
                    Step::Handle {
                        packet,
                        server,
                        answer: false,
                    },
                ));
            }
            steps.push((1, Step::DropRequest(packet)));
            steps.push((1, Step::DuplicateRequest(packet)));
            if matches!(self.requests[packet], Packet::Submit { .. }) {
                steps.push((1, Step::OtherBytes(packet)));
                steps.push((1, Step::OtherShape(packet)));
            }
        }
        for reply in 0..self.replies.len() {
            steps.push((10, Step::Hear(reply)));
            steps.push((1, Step::DropReply(reply)));
            steps.push((1, Step::DuplicateReply(reply)));
        }
        for server in 0..self.servers.len() {
            steps.push((6, Step::Drain(server)));
            steps.push((1, Step::Liveness(server)));
            steps.push((1, Step::Sweep(server)));
            if !self.computer.alive && machine == Machine::Up {
                steps.push((3, Step::Backstop(server)));
            } else if machine == Machine::Up {
                // A computer that is there can be quiet for too long too.
                steps.push((1, Step::Backstop(server)));
            }
        }
        if self.computer.alive && machine == Machine::Up {
            steps.push((8, Step::Lease));
            for command in self.computer.in_phase(Phase::Leased) {
                steps.push((8, Step::Admit(command)));
            }
            for turn in self.computer.journal.values() {
                if turn.phase >= Phase::Admitted && !turn.acked {
                    steps.push((6, Step::Ack(turn.command.clone())));
                }
            }
            if !self.computer.busy() {
                if let Some(command) = self.computer.in_phase(Phase::Admitted).first() {
                    steps.push((8, Step::Begin(command.clone())));
                }
            }
            for command in self.computer.in_phase(Phase::Starting) {
                // It starts only once the server took what it said so far.
                if !self.computer.outbox.iter().any(|r| r.command == command) {
                    steps.push((8, Step::Run(command)));
                }
            }
            for command in self.computer.in_phase(Phase::Running) {
                let turn = &self.computer.journal[&command];
                if !turn.launched {
                    // It launches only once the server took its start.
                    if !self.computer.outbox.iter().any(|r| r.command == command) {
                        steps.push((8, Step::Launch(command)));
                    }
                    continue;
                }
                if self.computer.old {
                    steps.push((5, Step::Act(command.clone())));
                } else if !turn.intends {
                    steps.push((5, Step::Intend(command.clone())));
                } else if !self.computer.outbox.iter().any(|r| r.command == command) {
                    // It acts only once the server took that it does.
                    steps.push((6, Step::Act(command.clone())));
                }
                steps.push((
                    2,
                    Step::End {
                        command: command.clone(),
                        failed: false,
                    },
                ));
                steps.push((
                    1,
                    Step::End {
                        command,
                        failed: true,
                    },
                ));
            }
            for command in self.computer.in_phase(Phase::Acted) {
                if self.computer.journal[&command].asking.is_some() {
                    // It waits for its answer.
                    continue;
                }
                if self.asked.len() < 2 && !self.asked.contains(&command) {
                    steps.push((2, Step::Ask(command.clone())));
                }
                steps.push((
                    6,
                    Step::End {
                        command: command.clone(),
                        failed: false,
                    },
                ));
                steps.push((
                    1,
                    Step::End {
                        command,
                        failed: true,
                    },
                ));
            }
            match self.untold() {
                // The server hears of the turn before any report about it.
                Some(command) => steps.push((10, Step::OwnTell(command))),
                None if !self.computer.outbox.is_empty() => {
                    steps.push((10, Step::Report { heard: true }));
                    steps.push((1, Step::Report { heard: false }));
                }
                None => {}
            }
            if self.retold < 2 {
                for turn in self.computer.journal.values() {
                    if turn.own && turn.told {
                        steps.push((1, Step::OwnTell(turn.command.clone())));
                    }
                }
            }
            steps.push((2, Step::Kill));
            if self.idle() && self.sleeps < 3 {
                steps.push((2, Step::Sleep));
            }
            if self.computer.own {
                steps.push((2, Step::OwnBeat));
                steps.push((4, Step::OwnEnd));
            } else if !self.computer.busy() && self.owns < 2 {
                steps.push((1, Step::OwnStart));
            }
        }
        if !self.computer.alive && machine == Machine::Up {
            steps.push((4, Step::Restart));
        }
        if machine == Machine::Pausing {
            steps.push((8, Step::PauseDone));
        }
        if machine == Machine::Waking {
            steps.push((8, Step::WakeDone { ok: true }));
            steps.push((2, Step::WakeDone { ok: false }));
            if self.replaces < 2 {
                steps.push((1, Step::WakeRestored));
            }
        }
        if self.computer.alive && machine == Machine::Up && self.quiets < 1 {
            steps.push((1, Step::Quiet));
        }
        steps.push((3, Step::Tick(1_000)));
        steps.push((3, Step::Tick(31_000)));
        steps.push((2, Step::Tick(301_000)));
        steps.push((1, Step::Tick(1_260_000)));
        for command in self.open_questions() {
            steps.push((3, Step::Answer(command)));
        }
        if machine == Machine::Asleep && self.replaces < 1 {
            steps.push((1, Step::Replace));
        }
        if self.agents < self.agent_budget {
            steps.push((1, Step::Agent { report: true }));
            steps.push((1, Step::Agent { report: false }));
        }
        if self.faults < 6 && self.fault.lock().unwrap().is_none() {
            for write in ["lease", "ack", "report", "release"] {
                steps.push((1, Step::Fault(write)));
            }
        }
        if !self.expired && self.last.files.values().any(|state| state == "ready") {
            steps.push((1, Step::Expire));
        }
        steps.push((
            1,
            if self.model.plan {
                Step::PlanLost
            } else {
                Step::PlanBack
            },
        ));
        steps
    }

    /// Let the seed pick the next step, and fill in what it leaves open.
    pub(super) fn choose(&mut self) -> Step {
        let steps = self.enabled();
        let total: u32 = steps.iter().map(|(weight, _)| weight).sum();
        let mut at = self.rng.below(total as usize) as u32;
        let mut picked = steps[0].1.clone();
        for (weight, step) in steps {
            if at < weight {
                picked = step;
                break;
            }
            at -= weight;
        }
        if let Step::Compose { client, .. } = picked {
            picked = Step::Compose {
                client,
                file: self.rng.percent(25),
                plan: self.rng.percent(40),
                queue: self.rng.percent(50),
            };
        }
        if let Step::Move { client, id, .. } = &picked {
            let (client, id) = (*client, id.clone());
            picked = Step::Move {
                client,
                id,
                to: self.rng.below(3),
            };
        }
        if let Step::Press { client, .. } = &picked {
            let client = *client;
            // Half the time an id the server never saw, else any message.
            let ids: Vec<String> = self
                .last
                .messages
                .iter()
                .filter(|(_, seen)| seen.origin.as_deref() != Some("self-started"))
                .map(|(id, _)| id.clone())
                .collect();
            let id = if self.rng.percent(50) || ids.is_empty() {
                format!("never-sent-{}", self.pressed)
            } else {
                ids[self.rng.below(ids.len())].clone()
            };
            picked = Step::Press {
                client,
                id,
                verb: self.rng.below(4) as u8,
            };
        }
        picked
    }

    fn say(&mut self, component: &str, text: String) {
        self.trace.push(format!(
            "#{:<4} t=+{:<8} {component:<9} {text}",
            self.steps,
            self.clock - db::T0
        ));
    }

    /// Take one step, then check everything that must hold after any step.
    pub(super) async fn step(&mut self, step: Step) -> Result<(), String> {
        self.steps += 1;
        let did = self.act(step).await?;
        let after = Snapshot::load(self.db).await;
        let events = self.model.observe(&self.last, &after, &did)?;
        for event in events {
            self.say("server", event);
        }
        if let Some(known) = did
            .moved
            .as_ref()
            .and_then(|id| self.model.known.get_mut(id))
        {
            known.moved = true;
        }
        if let Some((_, act, reply)) = &self.answered
            && matches!(act.verb, Verb::Edit { .. } | Verb::Move { .. })
            && !matches!(reply, Reply::Refused(_))
        {
            self.model.rearranged = true;
        }
        if let Some((message, act, reply)) = self.answered.take() {
            invariants::act_answered(self, &self.last, &after, &message, &act, &reply)?;
            self.applied(&after, &message, &act, &reply)?;
        }
        invariants::files_kept(self, &after)?;
        self.last = after;
        Ok(())
    }

    /// What an edit or a move that was answered with a receipt did to the
    /// stored message, followed by the model.
    fn applied(
        &mut self,
        after: &Snapshot,
        message: &str,
        act: &Act,
        reply: &Reply,
    ) -> Result<(), String> {
        let Some(seen) = after.messages.get(message) else {
            return Ok(());
        };
        // An act that was not answered may have been taken all the same; a
        // refused one changed nothing.
        let refused = matches!(reply, Reply::Refused(_));
        let waited = self.last.messages.get(message).map(|was| was.state) == Some(S::Waiting);
        match &act.verb {
            Verb::Edit { content } => {
                let stored =
                    server::stored_input(&self.servers[0], self.ids(), &after.workspace, &seen.row)
                        .map(|input| input.text);
                let known = self.model.known.get_mut(message).unwrap();
                if stored.as_deref() == Some(known.text.as_str()) || seen.state == S::Cancelled {
                    // Unchanged, or the edit was applied before (a repeat).
                } else if stored.as_deref() == Some(content.text.as_str()) {
                    if refused {
                        return Err(format!("acts: a refused edit changed {message}"));
                    }
                    if !waited {
                        return Err(format!(
                            "acts: an edit changed {message}, which was {:?}: only a waiting message is edited",
                            self.last.messages.get(message).map(|was| was.state)
                        ));
                    }
                    known.text = content.text.clone();
                } else {
                    return Err(format!(
                        "acts: after an edit {message} says {stored:?}: neither what it said ({:?}) nor the edit ({:?})",
                        known.text, content.text
                    ));
                }
            }
            Verb::Move { to_index } => {
                // Whether the order changed is checked with every step
                // (`Model::observe`); here, that a move put it where asked.
                let order = |snapshot: &Snapshot| {
                    let mut waiting: Vec<(i64, String)> = snapshot
                        .messages
                        .iter()
                        .filter(|(id, seen)| {
                            seen.state == S::Waiting
                                && self.last.messages.get(*id).map(|was| was.state)
                                    == Some(S::Waiting)
                                && after.messages.get(*id).map(|now| now.state) == Some(S::Waiting)
                        })
                        .map(|(id, seen)| (seen.position, id.clone()))
                        .collect();
                    waiting.sort();
                    waiting.into_iter().map(|(_, id)| id).collect::<Vec<_>>()
                };
                let (was, now) = (order(&self.last), order(after));
                if was == now {
                    return Ok(());
                }
                let place = now.iter().position(|id| id == message);
                if place != Some((*to_index).min(now.len().saturating_sub(1))) {
                    return Err(format!(
                        "acts: {message} was moved to place {to_index} among {was:?}; the stored order is {now:?}"
                    ));
                }
            }
            _ => {}
        }
        Ok(())
    }

    async fn act(&mut self, step: Step) -> Result<Did, String> {
        let mut did = Did::default();
        let now = self.clock;
        let mut ids = self.ids().clone();
        if let Some(disk) = &self.disk {
            ids.disk = disk.clone();
        }
        match step {
            Step::Compose {
                client,
                file,
                plan,
                queue,
            } => {
                let intent = if queue { Intent::Queue } else { Intent::Run };
                let id = self.clients[client].compose(file, plan, intent);
                self.model.known.insert(
                    id.clone(),
                    Known {
                        by: Some(client),
                        text: format!("text of {id}"),
                        plan: Some(plan),
                        ..Known::default()
                    },
                );
                self.say(
                    &format!("client-{client}"),
                    format!("outbox_saved message={id} file={file} plan={plan} intent={intent:?}"),
                );
            }
            Step::Upload { client, commit } => {
                let Some(row) = self.clients[client].head().cloned() else {
                    return Ok(did);
                };
                let name = row.file.clone().unwrap_or_default();
                self.say(
                    &format!("client-{client}"),
                    format!("upload_started message={} commit={commit}", row.id),
                );
                match server::upload(&self.servers[0], &ids, &name, commit, now).await {
                    Ok(Some(asset)) => {
                        self.model.known.get_mut(&row.id).unwrap().file =
                            Some(asset.asset_id.clone());
                        self.clients[client].row(&row.id).freeze(vec![asset]);
                        self.clients[client].chunked = None;
                        self.say(
                            &format!("client-{client}"),
                            format!("upload_finished message={}", row.id),
                        );
                    }
                    Ok(None) => self.clients[client].chunked = Some(name),
                    Err(code) => {
                        self.say(
                            &format!("client-{client}"),
                            format!("upload_failed message={} code={code}", row.id),
                        );
                        if code == "launch_asset_released" {
                            // Final: the server no longer takes this upload
                            // (it sat unfinished past its age). The message
                            // was refused before it was sent: a draft again.
                            let unsent = self.clients[client].row(&row.id);
                            unsent.state = client::RowState::Refused(code);
                            unsent.draft_cause = Some("refusal");
                            self.clients[client].chunked = None;
                        }
                    }
                }
            }
            Step::Send { client } => {
                if let Some(packet) = self.clients[client].next_packet() {
                    self.say(
                        &format!("client-{client}"),
                        format!("submit_sent {}", packet.label()),
                    );
                    self.requests.push(packet);
                }
            }
            Step::Cancel { client, id } => {
                self.clients[client].row(&id).cancelling = true;
                self.say(
                    &format!("client-{client}"),
                    format!("cancel_asked message={id}"),
                );
            }
            Step::Retry { client, id } => {
                let attempt = self.last.messages.get(&id).map_or(1, |seen| seen.attempt);
                self.requests.push(Packet::Act {
                    client,
                    message: id.clone(),
                    act: Act {
                        verb: Verb::Retry,
                        revision: None,
                    },
                    key: format!("retry:{id}:{attempt}"),
                });
                self.say(
                    &format!("client-{client}"),
                    format!("retry_asked message={id} attempt={attempt}"),
                );
            }
            Step::Dismiss { client, id } => {
                let attempt = self.last.messages.get(&id).map_or(1, |seen| seen.attempt);
                self.requests.push(Packet::Act {
                    client,
                    message: id.clone(),
                    act: Act {
                        verb: Verb::Dismiss,
                        revision: None,
                    },
                    key: format!("dismiss:{id}:{attempt}"),
                });
                self.say(
                    &format!("client-{client}"),
                    format!("dismiss_asked message={id}"),
                );
            }
            Step::ClientCrash(client) => {
                self.clients[client].crash();
                self.say(&format!("client-{client}"), "crashed".into());
            }
            Step::ClientStart(client) => {
                self.clients[client].up = true;
                self.say(&format!("client-{client}"), "started".into());
            }
            Step::Switch(client) => {
                self.clients[client].open = !self.clients[client].open;
                let open = self.clients[client].open;
                self.say(
                    &format!("client-{client}"),
                    format!("workspace_switched composer_open={open}"),
                );
            }
            Step::Acknowledge(client) => {
                let saved = self.clients[client].acknowledge();
                self.say(
                    &format!("client-{client}"),
                    format!("drafts_saved {saved:?}"),
                );
            }
            Step::Handle {
                packet,
                server,
                answer,
            } => {
                let packet = self.requests.remove(packet);
                let control = self.servers[server].clone();
                // A server that dies after its commit: the hook fails the
                // call right after the write, so nothing it does after a
                // commit (in memory) happens either.
                let before = self.fault.lock().unwrap().take();
                if !answer {
                    *self.fault.lock().unwrap() = Some(match &packet {
                        Packet::Submit { .. } => "accept",
                        Packet::Act { .. } => "act",
                    });
                }
                let mut reply = match &packet {
                    Packet::Submit { submit, shape, .. } => {
                        server::submit(&control, &ids, submit, *shape, now).await
                    }
                    Packet::Act { message, act, .. } => {
                        server::act(&control, &ids, message, act, now).await
                    }
                };
                let died = !answer && self.fault.lock().unwrap().is_none();
                *self.fault.lock().unwrap() = before;
                // An act may name a message by the queue id an older app
                // gave it: the books are kept under the message's id.
                let sent = packet;
                let mut packet = sent.clone();
                if let Packet::Act { message, .. } = &mut packet
                    && !self.last.messages.contains_key(message.as_str())
                    && let Some((id, _)) = self
                        .last
                        .messages
                        .iter()
                        .find(|(_, seen)| seen.row["queue_id"] == message.as_str())
                {
                    *message = id.clone();
                }
                if died {
                    // It had its answer when it died. What that was is read
                    // back for the model's books; no client hears it.
                    let message = match &packet {
                        Packet::Submit { submit, .. } => submit.message_id.clone(),
                        Packet::Act { message, .. } => message.clone(),
                    };
                    let named = server::read(&control, &ids, None, std::slice::from_ref(&message))
                        .await
                        .map_err(|code| format!("fault: the read of {message} failed: {code}"))?;
                    let Some(record) = named.into_iter().find(|r| r.message_id == message) else {
                        return Err(format!(
                            "fault: the server answered {message} and died; no read names it"
                        ));
                    };
                    reply = Reply::Receipt(zuse_protocol::messages::Receipt {
                        message_id: message,
                        state: record.state,
                        held_reason: record.held_reason,
                        attempt: record.attempt,
                        revision: record.revision,
                        reference: None,
                        settings_kept: record.settings_kept,
                    });
                }
                let heard = match &reply {
                    Reply::Receipt(_) => "receipt",
                    Reply::Refused(_) => "refused",
                    Reply::None(_) => "none",
                };
                match (&packet, &reply) {
                    (Packet::Submit { submit, .. }, _) => {
                        did.submit = Some((submit.message_id.clone(), heard));
                        if let Reply::Receipt(receipt) = &reply {
                            let known = self.model.known.get_mut(&submit.message_id).unwrap();
                            if !known.accepted {
                                // The bytes that arrived first are the message.
                                known.text = submit.content.text.clone();
                            }
                            known.accepted = true;
                            known.cancelled |=
                                receipt.state == zuse_protocol::messages::MessageState::Cancelled;
                        }
                    }
                    (Packet::Act { message, act, .. }, Reply::None(_))
                        if matches!(act.verb, Verb::Move { .. }) =>
                    {
                        did.moved = Some(message.clone());
                    }
                    (Packet::Act { message, act, .. }, Reply::Receipt(receipt)) => {
                        match &act.verb {
                            Verb::Move { .. } => did.moved = Some(message.clone()),
                            Verb::Retry => did.retry = Some(message.clone()),
                            Verb::Dismiss => did.dismiss = Some(message.clone()),
                            Verb::Cancel => {
                                did.cancel = Some(message.clone());
                                if receipt.state == zuse_protocol::messages::MessageState::Cancelled
                                {
                                    if let Some(known) = self.model.known.get_mut(message) {
                                        known.cancelled = true;
                                    }
                                }
                            }
                            _ => {}
                        }
                    }
                    _ => {}
                }
                if let Packet::Act { message, act, .. } = &packet {
                    self.answered = Some((message.clone(), act.clone(), reply.clone()));
                }
                let text = match &reply {
                    Reply::Receipt(receipt) => format!(
                        "receipt state={:?} held={:?} attempt={}",
                        receipt.state, receipt.held_reason, receipt.attempt
                    ),
                    Reply::Refused(refusal) => {
                        format!("refused reason={:?} code={}", refusal.reason, refusal.code)
                    }
                    Reply::None(why) => format!("no answer ({why})"),
                };
                self.say(
                    &format!("api-{server}"),
                    format!("handled {} -> {text}", sent.label()),
                );
                if answer {
                    self.replies.push(Answer { to: sent, reply });
                } else {
                    // The process died after its commit: the reply is lost and
                    // a new process has none of the old one's memory.
                    self.servers[server] = self.db.server(self.objects.clone(), self.fault.clone());
                    self.say(
                        &format!("api-{server}"),
                        format!("crashed after its commit (fault hook fired: {died}); restarted"),
                    );
                }
            }
            Step::DropRequest(packet) => {
                let packet = self.requests.remove(packet);
                self.say("network", format!("request_dropped {}", packet.label()));
            }
            Step::DuplicateRequest(packet) => {
                let copy = self.requests[packet].clone();
                self.say("network", format!("request_duplicated {}", copy.label()));
                self.requests.push(copy);
            }
            Step::OtherBytes(packet) => {
                let mut copy = self.requests[packet].clone();
                if let Packet::Submit { submit, .. } = &mut copy {
                    submit.content.text.push_str(" (other bytes)");
                }
                self.say("network", format!("request_other_bytes {}", copy.label()));
                self.requests.push(copy);
            }
            Step::OtherShape(packet) => {
                let mut copy = self.requests[packet].clone();
                if let Packet::Submit { shape, .. } = &mut copy {
                    *shape += 1;
                }
                self.say("network", format!("request_other_shape {}", copy.label()));
                self.requests.push(copy);
            }
            Step::Hear(reply) => {
                let answer = self.replies.remove(reply);
                let client = answer.to.client();
                if self.clients[client].up {
                    let made = self.clients[client].hear(&answer);
                    self.say(
                        &format!("client-{client}"),
                        format!("heard {} -> {made}", answer.to.label()),
                    );
                } else {
                    self.say(
                        "network",
                        format!("reply_dropped {} (client down)", answer.to.label()),
                    );
                }
            }
            Step::DropReply(reply) => {
                let answer = self.replies.remove(reply);
                self.say("network", format!("reply_dropped {}", answer.to.label()));
            }
            Step::DuplicateReply(reply) => {
                let copy = self.replies[reply].clone();
                self.say("network", format!("reply_duplicated {}", copy.to.label()));
                self.replies.push(copy);
            }
            Step::Agent { report } => {
                self.agents += 1;
                let origin = if report { "report" } else { "thread" };
                let id = format!("agent-{origin}-{}", self.agents);
                let text = format!("text of {id}");
                // Not a fault of this step: an armed one is for the computer's
                // calls and the file worker.
                let armed = self.fault.lock().unwrap().take();
                let reply = server::agent(&self.servers[0], &ids, &id, &text, report, now).await;
                *self.fault.lock().unwrap() = armed;
                let heard = match &reply {
                    Reply::Receipt(_) => "receipt",
                    Reply::Refused(_) => "refused",
                    Reply::None(_) => "none",
                };
                if !matches!(reply, Reply::Refused(_)) {
                    self.model.known.insert(
                        id.clone(),
                        Known {
                            text,
                            accepted: matches!(reply, Reply::Receipt(_)),
                            ..Known::default()
                        },
                    );
                }
                did.submit = Some((id.clone(), heard));
                self.say(
                    "agent",
                    format!("sent message={id} origin={origin} -> {heard} {reply:?}"),
                );
            }
            Step::Fault(write) => {
                *self.fault.lock().unwrap() = Some(write);
                self.faults += 1;
                self.say(
                    "fault",
                    format!("the next server that writes `{write}` dies before it answers"),
                );
            }
            Step::Drain(server) => {
                let said = server::drain(&self.servers[server], &ids, now).await;
                self.say(&format!("worker-{server}"), format!("drain {said}"));
            }
            Step::Liveness(server) => {
                let said = server::liveness(&self.servers[server], now).await;
                self.say(&format!("worker-{server}"), format!("liveness {said}"));
            }
            Step::Backstop(server) => {
                let said = server::backstop(&self.servers[server], now).await;
                self.say(&format!("worker-{server}"), format!("forced_sleep {said}"));
            }
            Step::Sweep(server) => {
                let said = server::sweep(&self.servers[server], now).await;
                self.say(&format!("worker-{server}"), format!("file_sweep {said}"));
            }
            Step::Lease => match server::lease(&self.servers[0], &ids, now).await {
                Ok(leases) => {
                    self.lease_refused = None;
                    for lease in &leases {
                        let opened = server::open(&self.servers[0], &ids, lease).await;
                        let command = lease.command.command_id.clone();
                        let (kind, request) = server::kind(&opened);
                        if kind == "steer" && self.computer.journal.contains_key(&command) {
                            self.computer.take(lease, &opened);
                            self.say("runtime", format!("handed_again command={command}"));
                            continue;
                        }
                        if kind == "steer" {
                            // A message for the running turn: the computer
                            // hands it to that turn and says it is done.
                            self.computer.take(lease, &opened);
                            let owner: Option<(String, i32)> = sqlx::query_as("SELECT message_id,attempt FROM zuse_rust_task_command_queue WHERE workspace_id=$1 AND claimed_command_id=$2")
                                .bind(&ids.workspace).bind(&command).fetch_optional(&self.db.pool).await.unwrap();
                            let Some((message, attempt)) = owner else {
                                return Err(format!(
                                    "I1/I10: the computer was given the steer {command}, which is no message's current attempt"
                                ));
                            };
                            let turn = &self.computer.journal[&command];
                            if turn.text != self.model.known[&message].text {
                                return Err(format!(
                                    "I8/I1: {message} joins the turn with the text {:?}; it was sent as {:?}",
                                    turn.text, self.model.known[&message].text
                                ));
                            }
                            self.model
                                .attempt_of
                                .insert(command.clone(), (message.clone(), attempt as i64));
                            self.computer.join(&command);
                            self.say(
                                "runtime",
                                format!("joined_turn message={message} attempt={attempt} command={command}"),
                            );
                            continue;
                        }
                        if kind != "run" {
                            // Not a turn: an answer or another control. The
                            // computer takes it and says so at once.
                            self.computer.controls.push(command.clone());
                            self.model.answers_owed = self.model.answers_owed.saturating_sub(1);
                            let acked = server::ack(
                                &self.servers[1],
                                &ids,
                                &command,
                                &lease.lease_token,
                                &lease.command.fingerprint,
                                now,
                            )
                            .await;
                            let resumed = request
                                .as_deref()
                                .and_then(|request| self.computer.answered(request));
                            self.say(
                                "runtime",
                                format!(
                                    "control_delivered command={command} kind={kind} ack={acked:?} resumed={resumed:?}"
                                ),
                            );
                            continue;
                        }
                        if self
                            .computer
                            .journal
                            .get(&command)
                            .is_some_and(|turn| turn.own)
                        {
                            return Err(format!(
                                "I1: the server sent the computer {command}, a turn the computer started itself: it would run twice"
                            ));
                        }
                        if self.computer.journal.contains_key(&command) {
                            // A lease that ran out unanswered is named again
                            // for the computer to answer, whatever became of
                            // its turn since.
                            self.computer.take(lease, &opened);
                            self.say("runtime", format!("handed_again command={command}"));
                            continue;
                        }
                        self.computer.take(lease, &opened);
                        let owner: Option<(String, i32)> = sqlx::query_as("SELECT message_id,attempt FROM zuse_rust_task_command_queue WHERE workspace_id=$1 AND claimed_command_id=$2")
                            .bind(&ids.workspace).bind(&command).fetch_optional(&self.db.pool).await.unwrap();
                        let Some((message, attempt)) = owner else {
                            return Err(format!(
                                "I1/I10: the computer was given {command}, which is no message's current attempt"
                            ));
                        };
                        self.model
                            .attempt_of
                            .insert(command.clone(), (message.clone(), attempt as i64));
                        self.say(
                            "runtime",
                            format!(
                                "claimed message={message} attempt={attempt} command={command}"
                            ),
                        );
                        invariants::as_sent(self, &command)?;
                    }
                    if leases.is_empty() {
                        self.say("runtime", "lease: nothing".into());
                    }
                }
                Err(code) => {
                    self.say("runtime", format!("lease refused code={code}"));
                    self.lease_refused = Some(code);
                }
            },
            Step::Admit(command) => {
                self.computer.advance(&command, Phase::Admitted, None);
                self.say("runtime", format!("admitted command={command}"));
            }
            Step::Ack(command) => {
                let turn = self.computer.journal[&command].clone();
                match server::ack(
                    &self.servers[1],
                    &ids,
                    &command,
                    &turn.token,
                    &turn.fingerprint,
                    now,
                )
                .await
                {
                    Ok(()) => {
                        self.computer.journal.get_mut(&command).unwrap().acked = true;
                        self.say(
                            "runtime",
                            format!("delivery_acknowledged command={command}"),
                        );
                    }
                    Err(code) => {
                        // A lease from before a restart is answered by the next one.
                        self.say(
                            "runtime",
                            format!("delivery_ack refused command={command} code={code}"),
                        );
                        if code != "cloud_command_lease_fenced"
                            && code != "cloud_mailbox_lease_fenced"
                            && code != "fault_after_write"
                        {
                            self.computer.journal.get_mut(&command).unwrap().acked = true;
                        }
                    }
                }
            }
            Step::Begin(command) => {
                self.computer.advance(&command, Phase::Starting, None);
                self.say("runtime", format!("starting command={command}"));
            }
            Step::Run(command) if !self.computer.old => {
                // It says that the turn starts, and launches after the answer.
                self.computer.advance(&command, Phase::Running, None);
                self.say("runtime", format!("start_announced command={command}"));
            }
            Step::Launch(command) => {
                let turn = &self.computer.journal[&command];
                if turn.phase != Phase::Running
                    || turn.launched
                    || self.computer.outbox.iter().any(|r| r.command == command)
                {
                    // The server said the attempt is over, or has not answered.
                    return Ok(did);
                }
                invariants::may_start(self, &command)?;
                self.computer.journal.get_mut(&command).unwrap().launched = true;
                let (message, attempt) = self.model.attempt_of[&command].clone();
                self.model
                    .known
                    .get_mut(&message)
                    .unwrap()
                    .starts
                    .push((attempt, command.clone()));
                self.say(
                    "runtime",
                    format!("started message={message} attempt={attempt} command={command}"),
                );
            }
            Step::Run(command) => {
                invariants::may_start(self, &command)?;
                self.computer.advance(&command, Phase::Running, None);
                self.computer.journal.get_mut(&command).unwrap().launched = true;
                let (message, attempt) = self.model.attempt_of[&command].clone();
                self.model
                    .known
                    .get_mut(&message)
                    .unwrap()
                    .starts
                    .push((attempt, command.clone()));
                if self.computer.old {
                    // An old runtime never says whether it acted: a turn it
                    // began counts as having acted.
                    self.model
                        .known
                        .get_mut(&message)
                        .unwrap()
                        .acted
                        .insert(attempt);
                }
                self.say(
                    "runtime",
                    format!("started message={message} attempt={attempt} command={command}"),
                );
            }
            Step::Intend(command) => {
                self.computer.intend(&command);
                self.say("runtime", format!("acting_announced command={command}"));
            }
            Step::OwnStart if !self.computer.old => {
                self.owns += 1;
                let message = format!("own-{}", self.owns);
                let text = format!("automation run {}", self.owns);
                let command = self.computer.start_own(self.owns, &message, &text);
                self.model.known.insert(
                    message.clone(),
                    Known {
                        text,
                        ..Known::default()
                    },
                );
                self.model
                    .attempt_of
                    .insert(command.clone(), (message.clone(), 1));
                self.say(
                    "runtime",
                    format!("own_turn_started message={message} command={command}"),
                );
            }
            Step::OwnTell(command) => {
                let Some(turn) = self.computer.journal.get(&command).cloned() else {
                    return Ok(did);
                };
                let message = turn.seen_as.clone();
                did.own = Some(message.clone());
                let said = server::self_started(&self.servers[1], &ids, &turn, now).await;
                match &said {
                    Ok(answer) if turn.told && answer["recorded"] != false => {
                        return Err(format!(
                            "I1: the server was told again of {message}, a turn it has, and recorded it again: {answer}"
                        ));
                    }
                    Ok(_) if turn.told => self.retold += 1,
                    Ok(_) => {
                        self.computer.journal.get_mut(&command).unwrap().told = true;
                        self.model.known.get_mut(&message).unwrap().accepted = true;
                    }
                    Err(code) if turn.told => {
                        self.retold += 1;
                        let _ = code;
                    }
                    Err(code) if code == "fault_after_write" => {}
                    Err(_) => {
                        // Refused for good: nothing is reported about it.
                        self.computer.outbox.retain(|r| r.command != command);
                        self.computer.journal.get_mut(&command).unwrap().phase = Phase::Ended;
                    }
                }
                self.say(
                    "runtime",
                    format!(
                        "own_turn_told message={message} command={command} again={} -> {}",
                        turn.told,
                        match &said {
                            Ok(answer) => answer.to_string(),
                            Err(code) => format!("error {code}"),
                        }
                    ),
                );
            }
            Step::OldApp { command, action } => {
                let said = server::old_app(&self.servers[0], &ids, &command, action, now).await;
                self.say(
                    "api-0",
                    format!(
                        "handled old app request {command} -> {}",
                        match &said {
                            Ok(answer) => answer.to_string(),
                            Err(code) => format!("refused code={code}"),
                        }
                    ),
                );
                self.old_app = Some(said);
            }
            Step::WakeRestored => {
                if lifecycle::waking(self.db).await.is_none() {
                    return Ok(did);
                }
                self.replaces += 1;
                let disk = format!("{}:restored-{}", self.db.ids.disk, self.replaces);
                if let Some(generation) =
                    lifecycle::wake_done(self.db, true, Some(&disk), self.computer.old, now).await
                {
                    self.disk = Some(disk.clone());
                    self.computer.replace(generation);
                    self.say(
                        "lifecycle",
                        format!(
                            "wake succeeded generation={generation}; restored from the archive: disk={disk}"
                        ),
                    );
                }
            }
            Step::OwnStart => {
                self.owns += 1;
                self.computer.own = true;
                let said = server::activity(&self.servers[1], &ids, now).await;
                self.say("runtime", format!("own_turn_started activity={said}"));
            }
            Step::OwnBeat => {
                let said = server::activity(&self.servers[1], &ids, now).await;
                self.say("runtime", format!("own_turn_runs activity={said}"));
            }
            Step::OwnEnd => {
                self.computer.own = false;
                self.say("runtime", "own_turn_finished".into());
            }
            Step::Act(command) => {
                let turn = &self.computer.journal[&command];
                if !self.computer.old
                    && (!turn.intends || self.computer.outbox.iter().any(|r| r.command == command))
                {
                    return Err(format!(
                        "harness: {command} acts before the server took that it does"
                    ));
                }
                self.computer.advance(&command, Phase::Acted, None);
                let (message, attempt) = self.model.attempt_of[&command].clone();
                self.model
                    .known
                    .get_mut(&message)
                    .unwrap()
                    .acted
                    .insert(attempt);
                self.say(
                    "runtime",
                    format!("acted message={message} attempt={attempt}"),
                );
            }
            Step::End { command, failed } => {
                self.computer
                    .advance(&command, Phase::Ended, failed.then_some("harness_crash"));
                let (message, attempt) = self.model.attempt_of[&command].clone();
                self.say(
                    "runtime",
                    format!(
                        "{} message={message} attempt={attempt}",
                        if failed { "failed" } else { "finished" }
                    ),
                );
            }
            Step::Report { heard } => {
                let Some(report) = self.computer.outbox.front().cloned() else {
                    return Ok(did);
                };
                if self.untold().is_some() {
                    // No report goes before the server has the turn's record.
                    return Ok(did);
                }
                let fingerprint = self.computer.journal[&report.command].fingerprint.clone();
                let answer =
                    server::report(&self.servers[1], &ids, &report, &fingerprint, now).await;
                let text = match &answer {
                    Ok(value) => value.to_string(),
                    Err(code) => format!("error {code}"),
                };
                // A server that died after the write was told all the same.
                let told = answer.as_ref().err().map(String::as_str) == Some("fault_after_write")
                    && sqlx::query_scalar::<_, String>("SELECT state FROM zuse_rust_task_command_execution WHERE workspace_id=$1 AND command_id=$2")
                        .bind(&ids.workspace).bind(&report.command).fetch_optional(&self.db.pool).await.unwrap().as_deref()
                        == Some("completed");
                if told
                    || answer
                        .as_ref()
                        .is_ok_and(|taken| taken["state"] == "completed")
                {
                    // The end of a turn counts once the server was told: a
                    // computer killed before that has lost it.
                    let (message, _) = self.model.attempt_of[&report.command].clone();
                    self.model.known.get_mut(&message).unwrap().finished = true;
                }
                let faulted =
                    answer.as_ref().err().map(String::as_str) == Some("fault_after_write");
                let taken = faulted
                    || answer
                        .as_ref()
                        .is_ok_and(|taken| taken["superseded"] != true);
                let says_acted = match report.acted {
                    Some(acted) => acted,
                    None => !matches!(
                        report.state,
                        wire::ExecutionState::Queued | wire::ExecutionState::Starting
                    ),
                };
                if taken && says_acted {
                    let (message, attempt) = self.model.attempt_of[&report.command].clone();
                    self.model
                        .known
                        .get_mut(&message)
                        .unwrap()
                        .told
                        .insert(attempt);
                }
                let made = if heard {
                    self.computer.reported(&answer)
                } else {
                    "answer lost: it reports again".into()
                };
                self.say(
                    "runtime",
                    format!(
                        "report command={} revision={} state={} acted={:?} -> {text} ({made})",
                        report.command,
                        report.revision,
                        serde_json::to_value(report.state).unwrap(),
                        report.acted
                    ),
                );
            }
            Step::Kill => {
                self.computer.kill();
                self.say("runtime", "killed".into());
            }
            Step::Restart => {
                let generation = self.computer.generation + 1;
                lifecycle::bootstrap(self.db, generation, self.computer.old).await;
                lifecycle::renew(self.db, now).await;
                let said = self.computer.restart(generation);
                self.say(
                    "runtime",
                    format!("runtime_restarted generation={generation} {said:?}"),
                );
            }
            Step::Sleep => {
                self.sleeps += 1;
                let op = format!("idle-sleep-{}", self.sleeps);
                lifecycle::sleep(self.db, &op, now).await;
                self.computer.kill();
                let hook = server::pause_completed(&self.servers[0], &ids, &op, now).await;
                self.say("lifecycle", format!("slept (idle); pause hook: {hook}"));
            }
            Step::PauseDone => {
                if let Some(op) = lifecycle::pause_done(self.db, now).await {
                    self.computer.kill();
                    let hook = server::pause_completed(&self.servers[0], &ids, &op, now).await;
                    self.say("lifecycle", format!("pause completed; pause hook: {hook}"));
                }
            }
            Step::WakeDone { ok } => {
                let resume = lifecycle::waking(self.db).await;
                match lifecycle::wake_done(self.db, ok, None, self.computer.old, now).await {
                    Some(generation) => {
                        let said = self.computer.restart(generation);
                        self.say(
                            "lifecycle",
                            format!("wake succeeded generation={generation}"),
                        );
                        self.say(
                            "runtime",
                            format!("runtime_restarted generation={generation} {said:?}"),
                        );
                    }
                    None => {
                        let settled = match resume {
                            Some(resume) if !ok => {
                                server::resume_failed(
                                    &self.servers[0],
                                    &ids,
                                    &resume,
                                    lifecycle::RESUME_FAILED,
                                    now,
                                )
                                .await
                            }
                            _ => "no resume in flight".into(),
                        };
                        self.say(
                            "lifecycle",
                            format!("wake_failed ok={ok}; settled {settled}"),
                        );
                    }
                }
            }
            Step::Quiet => {
                self.quiets += 1;
                let ms = server::quiet_limit(&self.servers[0]);
                self.clock += ms;
                if self.computer.alive && self.machine() == Machine::Up {
                    lifecycle::renew(self.db, self.clock).await;
                }
                self.say(
                    "clock",
                    format!("+{ms}ms: the computer is there and says nothing"),
                );
            }
            Step::Tick(ms) => {
                self.clock += ms;
                if self.computer.alive && self.machine() == Machine::Up {
                    lifecycle::renew(self.db, self.clock).await;
                }
                self.say("clock", format!("+{ms}ms"));
            }
            Step::Edit { client, id } => {
                self.pressed += 1;
                let revision = self
                    .last
                    .messages
                    .get(&id)
                    .and_then(|seen| seen.row["record_revision"].as_i64());
                let text = format!("text of {id} (edit {})", self.pressed);
                self.requests.push(Packet::Act {
                    client,
                    message: id.clone(),
                    act: Act {
                        verb: Verb::Edit {
                            content: Box::new(zuse_protocol::messages::Content {
                                text,
                                ..Default::default()
                            }),
                        },
                        revision,
                    },
                    key: format!("edit:{id}:{}", self.pressed),
                });
                self.say(
                    &format!("client-{client}"),
                    format!("edit_asked message={id} revision={revision:?}"),
                );
            }
            Step::Move { client, id, to } => {
                self.pressed += 1;
                let revision = self
                    .last
                    .messages
                    .get(&id)
                    .and_then(|seen| seen.row["record_revision"].as_i64());
                self.requests.push(Packet::Act {
                    client,
                    message: id.clone(),
                    act: Act {
                        verb: Verb::Move { to_index: to },
                        revision,
                    },
                    key: format!("move:{id}:{}", self.pressed),
                });
                self.say(
                    &format!("client-{client}"),
                    format!("move_asked message={id} to={to} revision={revision:?}"),
                );
            }
            Step::Press { client, id, verb } => {
                self.pressed += 1;
                let revision = self
                    .last
                    .messages
                    .get(&id)
                    .and_then(|seen| seen.row["record_revision"].as_i64());
                // An edit says nothing of files: only for a message without.
                let filed = self
                    .model
                    .known
                    .get(&id)
                    .is_some_and(|known| known.file.is_some());
                let (name, verb) = match verb {
                    0 => ("retry", Verb::Retry),
                    3 if filed => ("dismiss", Verb::Dismiss),
                    1 => ("dismiss", Verb::Dismiss),
                    2 => ("move", Verb::Move { to_index: 0 }),
                    _ => (
                        "edit",
                        Verb::Edit {
                            content: Box::new(zuse_protocol::messages::Content {
                                text: format!("text of {id} (edit {})", self.pressed),
                                ..Default::default()
                            }),
                        },
                    ),
                };
                self.requests.push(Packet::Act {
                    client,
                    message: id.clone(),
                    act: Act {
                        verb,
                        revision: revision.or(Some(1)),
                    },
                    key: format!("{name}:{id}:press{}", self.pressed),
                });
                self.say(
                    &format!("client-{client}"),
                    format!("{name}_pressed message={id}"),
                );
            }
            Step::Expire => {
                self.clock += crate::runtime::assets::UNDELIVERED_ASSET_TTL_MS + 1_000;
                self.expired = true;
                if self.computer.alive && self.machine() == Machine::Up {
                    lifecycle::renew(self.db, self.clock).await;
                }
                self.say("clock", "+7 days: unsent uploads are past their age".into());
            }
            Step::Ask(command) => {
                self.asked.insert(command.clone());
                let request = self.computer.ask(&command);
                let (message, attempt) = self.model.attempt_of[&command].clone();
                self.model
                    .known
                    .get_mut(&message)
                    .unwrap()
                    .acted
                    .insert(attempt);
                self.say(
                    "runtime",
                    format!("waiting_input message={message} attempt={attempt} request={request}"),
                );
            }
            Step::Answer(command) => {
                let key = format!("answer:{command}:{}", self.answers.len() + 1);
                let said =
                    server::answer(&self.servers[0], &ids, &key, &format!("ask:{command}"), now)
                        .await;
                match &said {
                    Ok(_) => {
                        self.model.answers_owed += 1;
                        self.taken.insert(command.clone());
                    }
                    Err(code) => self
                        .refused
                        .entry(command.clone())
                        .or_default()
                        .push(code.clone()),
                }
                self.say(
                    "api-0",
                    format!(
                        "handled answer {key} -> {}",
                        match &said {
                            Ok(_) => "accepted".to_owned(),
                            Err(code) => format!("refused code={code}"),
                        }
                    ),
                );
                self.answers.insert(key, said);
            }
            Step::Replace => {
                self.replaces += 1;
                let disk = format!("{}:restored-{}", self.db.ids.disk, self.replaces);
                let generation = lifecycle::replace(self.db, &disk, self.computer.old, now).await;
                self.disk = Some(disk.clone());
                self.computer.replace(generation);
                self.say(
                    "lifecycle",
                    format!("archived and restored: disk={disk} generation={generation}"),
                );
            }
            Step::PlanLost => {
                self.db.plan(false).await;
                self.model.plan = false;
                self.say("billing", "plan lost".into());
            }
            Step::PlanBack => {
                self.db.plan(true).await;
                self.model.plan = true;
                self.say("billing", "plan back".into());
            }
        }
        Ok(did)
    }

    /// No more faults and nothing new: every actor does its part, in a fixed
    /// order, until a whole round and every timer change nothing.
    pub(super) async fn settle(&mut self) -> Result<(), String> {
        self.say("scheduler", "settling: no more faults".into());
        *self.fault.lock().unwrap() = None;
        let mut quiet = 0;
        for _round in 0..400 {
            let before = self.fingerprint();
            for client in 0..self.clients.len() {
                if !self.clients[client].up {
                    self.step(Step::ClientStart(client)).await?;
                }
                if !self.clients[client].open {
                    self.step(Step::Switch(client)).await?;
                }
                self.step(Step::Acknowledge(client)).await?;
                if self.clients[client]
                    .head()
                    .is_some_and(|row| row.frozen.is_none())
                {
                    self.step(Step::Upload {
                        client,
                        commit: true,
                    })
                    .await?;
                }
                let waiting = self.requests.iter().any(|p| p.client() == client)
                    || self.replies.iter().any(|a| a.to.client() == client);
                if !waiting && self.clients[client].next_packet().is_some() {
                    self.step(Step::Send { client }).await?;
                }
            }
            while !self.requests.is_empty() {
                self.step(Step::Handle {
                    packet: 0,
                    server: 0,
                    answer: true,
                })
                .await?;
            }
            while !self.replies.is_empty() {
                self.step(Step::Hear(0)).await?;
            }
            for command in self.open_questions() {
                self.step(Step::Answer(command)).await?;
            }
            if self.computer.own {
                self.step(Step::OwnEnd).await?;
            }
            self.step(Step::Drain(0)).await?;
            match self.machine() {
                Machine::Pausing => self.step(Step::PauseDone).await?,
                Machine::Waking => self.step(Step::WakeDone { ok: true }).await?,
                Machine::Up if !self.computer.alive => self.step(Step::Restart).await?,
                _ => {}
            }
            if self.computer.alive && self.machine() == Machine::Up {
                self.step(Step::Lease).await?;
                for command in self.computer.in_phase(Phase::Leased) {
                    self.step(Step::Admit(command)).await?;
                }
                let unacked: Vec<String> = self
                    .computer
                    .journal
                    .values()
                    .filter(|turn| turn.phase >= Phase::Admitted && !turn.acked)
                    .map(|turn| turn.command.clone())
                    .collect();
                for command in unacked {
                    self.step(Step::Ack(command)).await?;
                }
                if let Some(command) = self.untold() {
                    self.step(Step::OwnTell(command)).await?;
                }
                for _ in 0..self.computer.outbox.len() {
                    self.step(Step::Report { heard: true }).await?;
                }
                if !self.computer.busy() {
                    if let Some(command) = self.computer.in_phase(Phase::Admitted).first().cloned()
                    {
                        self.step(Step::Begin(command)).await?;
                    }
                }
                for command in self.computer.in_phase(Phase::Starting) {
                    if !self.computer.outbox.iter().any(|r| r.command == command) {
                        self.step(Step::Run(command)).await?;
                    }
                }
                for _ in 0..self.computer.outbox.len() {
                    self.step(Step::Report { heard: true }).await?;
                }
                for command in self.computer.in_phase(Phase::Running) {
                    if !self.computer.journal[&command].launched {
                        self.step(Step::Launch(command)).await?;
                    }
                }
                for command in self.computer.in_phase(Phase::Running) {
                    let turn = &self.computer.journal[&command];
                    if !self.computer.old && turn.launched && !turn.intends {
                        self.step(Step::Intend(command)).await?;
                    }
                }
                for _ in 0..self.computer.outbox.len() {
                    self.step(Step::Report { heard: true }).await?;
                }
                for command in self.computer.in_phase(Phase::Running) {
                    if !self.computer.journal[&command].launched {
                        continue;
                    }
                    if self.computer.old
                        || (self.computer.journal[&command].intends
                            && !self.computer.outbox.iter().any(|r| r.command == command))
                    {
                        self.step(Step::Act(command)).await?;
                    }
                }
                for command in self.computer.in_phase(Phase::Acted) {
                    if self.computer.journal[&command].asking.is_some() {
                        continue;
                    }
                    self.step(Step::End {
                        command,
                        failed: false,
                    })
                    .await?;
                }
                for _ in 0..self.computer.outbox.len() {
                    self.step(Step::Report { heard: true }).await?;
                }
            }
            self.step(Step::Sweep(0)).await?;
            if self.fingerprint() != before {
                quiet = 0;
                continue;
            }
            // Nothing moved: let each timer of the plan pass once more.
            quiet += 1;
            match quiet {
                1 => self.step(Step::Tick(31_000)).await?,
                2 => self.step(Step::Tick(301_000)).await?,
                3 => self.step(Step::Tick(31_000)).await?,
                _ => {
                    self.say("scheduler", "quiescent".into());
                    return Ok(());
                }
            }
        }
        Err("liveness: the run never came to rest in 400 rounds".into())
    }

    /// Everything that changes while a run still moves, clock aside.
    fn fingerprint(&self) -> String {
        let messages: Vec<String> = self
            .last
            .messages
            .iter()
            .map(|(id, seen)| {
                format!(
                    "{id}:{:?}:{}:{:?}:{}",
                    seen.state, seen.attempt, seen.held, seen.notice
                )
            })
            .collect();
        let rows: Vec<String> = self
            .clients
            .iter()
            .flat_map(|client| {
                client
                    .outbox
                    .iter()
                    .map(|row| format!("{}:{:?}:{}", row.id, row.state, row.cancelling))
            })
            .collect();
        let turns: Vec<String> = self
            .computer
            .journal
            .values()
            .map(|turn| {
                format!(
                    "{}:{:?}:{}:{:?}:{}:{}:{}",
                    turn.command,
                    turn.phase,
                    turn.acked,
                    turn.asking,
                    turn.intends,
                    turn.told,
                    turn.launched
                )
            })
            .collect();
        format!(
            "{messages:?}|{rows:?}|{turns:?}|{}|{}|{:?}|{}|{}|{:?}|{}|{:?}|{}",
            self.taken.len(),
            self.computer.own,
            self.refused,
            self.model.answers_owed,
            self.computer.outbox.len(),
            self.machine(),
            self.computer.alive,
            self.last.files,
            self.last.wakes,
        )
    }

    /// What a failure prints: the seed, the rule, and the steps that led there.
    /// The stored rows a failure is read against, cut short.
    pub(super) async fn facts(&self) -> String {
        let mut out = String::from("--- stored at the failure ---\n");
        for (name, query) in [
            (
                "message",
                "SELECT (to_jsonb(t)-'input'-'payload')::text FROM zuse_rust_task_command_queue t WHERE workspace_id=$1 ORDER BY 1",
            ),
            (
                "attempt",
                "SELECT (to_jsonb(t)-'input'-'payload')::text FROM zuse_rust_task_command_execution t WHERE workspace_id=$1 ORDER BY 1",
            ),
            (
                "command",
                "SELECT (to_jsonb(t)-'envelope'-'result_ciphertext')::text FROM zuse_rust_mailbox_commands t WHERE workspace_id=$1 ORDER BY workspace_sequence",
            ),
            (
                "lifecycle",
                "SELECT (to_jsonb(t)-'payload')::text FROM zuse_rust_lifecycle_operations t WHERE workspace_id=$1 ORDER BY 1",
            ),
        ] {
            let rows: Vec<String> = sqlx::query_scalar(query)
                .bind(&self.db.ids.workspace)
                .fetch_all(&self.db.pool)
                .await
                .unwrap_or_else(|error| vec![format!("unreadable: {error}")]);
            for row in rows {
                let row: String = row.chars().take(900).collect();
                out.push_str(&format!("{name}: {row}\n"));
            }
        }
        out
    }

    pub(super) fn report(&self, violation: &str) -> String {
        let from = self.trace.len().saturating_sub(400);
        format!(
            "\n=== message model: seed {} failed at step {} ===\n{violation}\n\nreplay: ZUSE_MODEL_SEED={} (runtime: {})\n\n--- trace (last {} lines) ---\n{}\n",
            self.seed,
            self.steps,
            self.seed,
            if self.computer.old { "old" } else { "new" },
            self.trace.len() - from,
            self.trace[from..].join("\n"),
        )
    }
}
