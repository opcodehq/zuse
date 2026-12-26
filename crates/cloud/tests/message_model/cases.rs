//! Named fixed cases beside the seeds: one script each, checked after every
//! step like any run and brought to rest at the end.
use super::*;
use client::{Packet, RowState};
use computer::Phase;
use lifecycle::Machine;
use model::S;
use server::Reply;
use world::{Step, World};
use zuse_protocol::messages::{Intent, MessageState, RefusalReason};

/// Run a case on its own schema; print the trace when it fails.
macro_rules! case {
    ($name:ident, old = $old:expr, |$world:ident| $body:block) => {
        #[tokio::test]
        #[ignore = "requires explicit isolated localhost PostgreSQL"]
        async fn $name() {
            if asked_seed().is_some() {
                return;
            }
            let db = db::Db::open(stringify!($name)).await;
            let mut world = World::new(&db, 0, $old).await;
            let outcome: Result<(), String> = async {
                let $world = &mut world;
                $body
                $world.settle().await?;
                invariants::at_rest($world).await
            }
            .await;
            let report = match &outcome {
                Ok(()) => None,
                Err(violation) => Some(format!("{}{}", world.report(violation), world.facts().await)),
            };
            db.close().await;
            match (gaps::pending(stringify!($name)), report) {
                (None, None) => {}
                (None, Some(report)) => panic!("{report}"),
                (Some((finding, words)), Some(report)) if report.contains(words) => {
                    let said = report
                        .lines()
                        .find(|line| line.contains(words))
                        .unwrap_or_default();
                    println!(
                        "PENDING {}: still fails as reported in {finding}: {said}",
                        stringify!($name)
                    );
                }
                (Some((finding, words)), Some(report)) => panic!(
                    "{} is pending for {finding} and fails another way (its failure does not say {words:?}):\n{report}",
                    stringify!($name)
                ),
                (Some((finding, _)), None) => panic!(
                    "{} passes now: {finding} is fixed. Remove its line from gaps::PENDING.",
                    stringify!($name)
                ),
            }
        }
    };
}

fn expect(_world: &World<'_>, holds: bool, what: &str) -> Result<(), String> {
    if holds {
        Ok(())
    } else {
        Err(format!("case: expected {what}"))
    }
}

fn state(world: &World<'_>, id: &str) -> Option<S> {
    world.last.messages.get(id).map(|seen| seen.state)
}
fn attempt(world: &World<'_>, id: &str) -> i64 {
    world.last.messages.get(id).map_or(0, |seen| seen.attempt)
}
fn command(world: &World<'_>, id: &str) -> Result<String, String> {
    world
        .last
        .messages
        .get(id)
        .and_then(|seen| seen.command.clone())
        .ok_or_else(|| format!("case: {id} has no sealed attempt"))
}

/// A client writes a message and it reaches the server once.
async fn send(world: &mut World<'_>, client: usize, file: bool) -> Result<String, String> {
    world
        .step(Step::Compose {
            client,
            file,
            plan: false,
            queue: true,
        })
        .await?;
    let id = world.clients[client].outbox.last().unwrap().id.clone();
    if file {
        world
            .step(Step::Upload {
                client,
                commit: true,
            })
            .await?;
    }
    world.step(Step::Send { client }).await?;
    let packet = world.requests.len() - 1;
    world
        .step(Step::Handle {
            packet,
            server: 0,
            answer: true,
        })
        .await?;
    let reply = world.replies.len() - 1;
    world.step(Step::Hear(reply)).await?;
    Ok(id)
}

async fn reports(world: &mut World<'_>) -> Result<(), String> {
    for _ in 0..world.computer.outbox.len() {
        world.step(Step::Report { heard: true }).await?;
    }
    Ok(())
}

/// The server sends `id` and the computer brings its turn to `phase`.
async fn bring(world: &mut World<'_>, id: &str, phase: Phase) -> Result<String, String> {
    world.step(Step::Drain(0)).await?;
    world.step(Step::Lease).await?;
    let command = command(world, id)?;
    expect(
        world,
        world.computer.journal.contains_key(&command),
        &format!("{id} to be leased as {command}"),
    )?;
    for next in [
        Phase::Admitted,
        Phase::Starting,
        Phase::Running,
        Phase::Acted,
        Phase::Ended,
    ] {
        let at = world.computer.journal[&command].phase;
        if at >= phase {
            break;
        }
        if next <= at {
            continue;
        }
        match next {
            Phase::Admitted => {
                world.step(Step::Admit(command.clone())).await?;
                world.step(Step::Ack(command.clone())).await?;
            }
            Phase::Starting => world.step(Step::Begin(command.clone())).await?,
            Phase::Running => {
                world.step(Step::Run(command.clone())).await?;
                if !world.computer.old {
                    // It launches once the server took its start.
                    reports(world).await?;
                    world.step(Step::Launch(command.clone())).await?;
                }
            }
            Phase::Acted => {
                if !world.computer.old {
                    // It says that it acts, and acts once the server knows.
                    world.step(Step::Intend(command.clone())).await?;
                    reports(world).await?;
                }
                world.step(Step::Act(command.clone())).await?
            }
            _ => {
                world
                    .step(Step::End {
                        command: command.clone(),
                        failed: false,
                    })
                    .await?
            }
        }
        reports(world).await?;
    }
    Ok(command)
}

/// The runtime process is killed and comes back on the same disk.
async fn kill_and_restart(world: &mut World<'_>) -> Result<(), String> {
    world.step(Step::Kill).await?;
    world.step(Step::Restart).await?;
    // The next lease is where the server learns of the new generation.
    world.step(Step::Lease).await?;
    reports(world).await?;
    world.step(Step::Lease).await
}

async fn launch_done(world: &mut World<'_>) -> Result<(), String> {
    let launch = world.db.ids.launch_message();
    bring(world, &launch, Phase::Ended).await.map(|_| ())
}

case!(
    one_message_is_accepted_run_and_finished,
    old = false,
    |world| {
        launch_done(world).await?;
        let id = send(world, 0, false).await?;
        bring(world, &id, Phase::Ended).await?;
        expect(
            world,
            state(world, &id) == Some(S::Finished),
            "the message to finish",
        )?;
    }
);

// Flow 18: the turn acted, then its runtime was killed. M1 ends at Retry and
// keeps its file, M2 runs and finishes, the conversation is idle.
case!(flow_18_runtime_killed_mid_turn, old = false, |world| {
    launch_done(world).await?;
    let m1 = send(world, 0, true).await?;
    bring(world, &m1, Phase::Acted).await?;
    let m2 = send(world, 1, false).await?;
    expect(
        world,
        state(world, &m2) == Some(S::Waiting),
        "M2 to wait behind the running turn",
    )?;
    kill_and_restart(world).await?;
    expect(
        world,
        state(world, &m1) == Some(S::Interrupted),
        "M1 interrupted, not run again: its turn had acted",
    )?;
    expect(world, attempt(world, &m1) == 1, "M1 still on attempt 1")?;
    expect(
        world,
        world.last.messages[&m1].notice,
        "M1 to show its notice (Retry)",
    )?;
    bring(world, &m2, Phase::Ended).await?;
    expect(
        world,
        state(world, &m2) == Some(S::Finished),
        "M2 to finish",
    )?;
    expect(world, !world.last.busy(), "the conversation to be idle")?;
    let file = world.model.known[&m1].file.clone().unwrap();
    expect(
        world,
        world.objects.holds(&file),
        "M1's file to be kept for Retry",
    )?;
    // Step 5: a person's Retry runs it again as a continuation.
    world
        .step(Step::Retry {
            client: 0,
            id: m1.clone(),
        })
        .await?;
    let packet = world.requests.len() - 1;
    world
        .step(Step::Handle {
            packet,
            server: 0,
            answer: true,
        })
        .await?;
    expect(world, attempt(world, &m1) == 2, "Retry to make attempt 2")?;
    let command = bring(world, &m1, Phase::Ended).await?;
    expect(
        world,
        world.computer.journal[&command].cut_off,
        "attempt 2 to be sent as a continuation (cutOff)",
    )?;
});

/// The computer dies and does not come back: the server gives up on it and
/// puts it to sleep.
async fn lose(world: &mut World<'_>) -> Result<(), String> {
    world.step(Step::Kill).await?;
    world.step(Step::Tick(db::CREDENTIAL_MS + 181_000)).await?;
    world.step(Step::Backstop(0)).await?;
    if machine(world) == Machine::Pausing {
        world.step(Step::PauseDone).await?;
    }
    Ok(())
}

/// The server starts the sleeping computer for what waits, and it comes up.
async fn woken(world: &mut World<'_>) -> Result<(), String> {
    for _ in 0..3 {
        world.step(Step::Drain(0)).await?;
        if machine(world) == Machine::Waking {
            world.step(Step::WakeDone { ok: true }).await?;
        }
    }
    Ok(())
}

// Flow 18b: the computer is lost before M1's turn started on it. M1 runs
// again by itself, once, ahead of M2. (Plan amendment: only an attempt that
// never started runs again by itself.)
case!(flow_18b_killed_before_it_acted, old = false, |world| {
    launch_done(world).await?;
    let m1 = send(world, 0, false).await?;
    bring(world, &m1, Phase::Starting).await?;
    let m2 = send(world, 1, false).await?;
    lose(world).await?;
    expect(
        world,
        attempt(world, &m1) == 2,
        &format!(
            "M1 to run again by itself (attempt 2): its turn never started; it is {:?}, attempt {}",
            state(world, &m1),
            attempt(world, &m1)
        ),
    )?;
    woken(world).await?;
    expect(
        world,
        state(world, &m2) == Some(S::Waiting),
        "M2 to keep waiting behind M1",
    )?;
    bring(world, &m1, Phase::Ended).await?;
    expect(
        world,
        state(world, &m1) == Some(S::Finished) && attempt(world, &m1) == 2,
        "M1 to finish as attempt 2",
    )?;
    bring(world, &m2, Phase::Ended).await?;
    expect(
        world,
        state(world, &m2) == Some(S::Finished),
        "M2 to finish",
    )?;
});

// The turn started, made no tool call, and its runtime was killed. A started
// turn is never run again by itself: M1 shows Retry, the conversation is
// idle, M2 runs.
case!(flow_18c_killed_after_it_started, old = false, |world| {
    launch_done(world).await?;
    let m1 = send(world, 0, false).await?;
    bring(world, &m1, Phase::Running).await?;
    let m2 = send(world, 1, false).await?;
    kill_and_restart(world).await?;
    expect(
        world,
        state(world, &m1) == Some(S::Interrupted) && attempt(world, &m1) == 1,
        &format!(
            "M1 to end interrupted on attempt 1; it is {:?}, attempt {}",
            state(world, &m1),
            attempt(world, &m1)
        ),
    )?;
    expect(world, world.last.messages[&m1].notice, "M1 to show Retry")?;
    bring(world, &m2, Phase::Ended).await?;
    expect(
        world,
        state(world, &m2) == Some(S::Finished),
        "M2 to finish",
    )?;
    expect(world, !world.last.busy(), "the conversation to be idle")?;
});

// Flow 18 on a runtime without `acted`: absent means acted, so M1 ends at
// Retry whether or not it had made a tool call.
case!(flow_18_old_runtime, old = true, |world| {
    launch_done(world).await?;
    let m1 = send(world, 0, false).await?;
    bring(world, &m1, Phase::Running).await?;
    let m2 = send(world, 1, false).await?;
    kill_and_restart(world).await?;
    expect(
        world,
        state(world, &m1) == Some(S::Interrupted),
        "M1 interrupted: an old runtime never says it did nothing",
    )?;
    expect(world, attempt(world, &m1) == 1, "M1 still on attempt 1")?;
    bring(world, &m2, Phase::Ended).await?;
    expect(
        world,
        state(world, &m2) == Some(S::Finished),
        "M2 to finish",
    )?;
    expect(world, !world.last.busy(), "the conversation to be idle")?;
});

/// The newest request reaches server 0 and its answer reaches the client.
async fn deliver(world: &mut World<'_>) -> Result<Reply, String> {
    let packet = world.requests.len() - 1;
    world
        .step(Step::Handle {
            packet,
            server: 0,
            answer: true,
        })
        .await?;
    let reply = world.replies.last().unwrap().reply.clone();
    world.step(Step::Hear(world.replies.len() - 1)).await?;
    Ok(reply)
}

/// The client asks to cancel `id` and hears the answer.
async fn cancel(world: &mut World<'_>, client: usize, id: &str) -> Result<Reply, String> {
    world
        .step(Step::Cancel {
            client,
            id: id.into(),
        })
        .await?;
    world.step(Step::Send { client }).await?;
    deliver(world).await
}

/// An act pressed on any id: 0 retry, 1 dismiss, 2 move to the front, 3 edit.
async fn press(world: &mut World<'_>, client: usize, id: &str, verb: u8) -> Result<Reply, String> {
    world
        .step(Step::Press {
            client,
            id: id.into(),
            verb,
        })
        .await?;
    deliver(world).await
}

fn receipt(reply: &Reply) -> Option<MessageState> {
    match reply {
        Reply::Receipt(receipt) => Some(receipt.state),
        _ => None,
    }
}

fn said(reply: &Reply) -> String {
    match reply {
        Reply::Receipt(receipt) => format!("a receipt, {:?}", receipt.state),
        Reply::Refused(refusal) => format!("a refusal, {:?} ({})", refusal.reason, refusal.code),
        Reply::None(why) => format!("no answer ({why})"),
    }
}

fn machine(world: &World<'_>) -> Machine {
    lifecycle::machine(&world.last.workspace)
}

/// The bytes the client froze for `id`.
fn frozen(world: &World<'_>, client: usize, id: &str) -> zuse_protocol::messages::Submit {
    world.clients[client]
        .outbox
        .iter()
        .find(|row| row.id == id)
        .and_then(|row| row.frozen.clone())
        .expect("a frozen request")
}

// ------------------------------------------------- one case per known bug

// Double send: the request is duplicated on the way, one server commits and
// dies before it answers, the client sends the same bytes again. One record,
// one turn.
case!(bug_double_send, old = false, |world| {
    launch_done(world).await?;
    world
        .step(Step::Compose {
            client: 0,
            file: false,
            plan: false,
            queue: true,
        })
        .await?;
    let id = world.clients[0].outbox.last().unwrap().id.clone();
    world.step(Step::Send { client: 0 }).await?;
    world.step(Step::DuplicateRequest(0)).await?;
    world
        .step(Step::Handle {
            packet: 0,
            server: 0,
            answer: false,
        })
        .await?;
    world
        .step(Step::Handle {
            packet: 0,
            server: 1,
            answer: true,
        })
        .await?;
    world.step(Step::Send { client: 0 }).await?;
    world
        .step(Step::Handle {
            packet: 0,
            server: 0,
            answer: true,
        })
        .await?;
    while !world.replies.is_empty() {
        world.step(Step::Hear(0)).await?;
    }
    expect(
        world,
        world.clients[0].outbox[0].state == RowState::Sent,
        "the row to be sent",
    )?;
    bring(world, &id, Phase::Ended).await?;
    expect(
        world,
        state(world, &id) == Some(S::Finished),
        "the message to finish",
    )?;
    expect(
        world,
        world.model.known[&id].starts.len() == 1,
        "one turn for a message sent three times",
    )?;
});

// The app dies while a file uploads. The row was saved first: after a
// restart the upload is done again and the message goes out once.
case!(bug_crash_mid_upload, old = false, |world| {
    launch_done(world).await?;
    world
        .step(Step::Compose {
            client: 0,
            file: true,
            plan: false,
            queue: true,
        })
        .await?;
    let id = world.clients[0].outbox.last().unwrap().id.clone();
    world
        .step(Step::Upload {
            client: 0,
            commit: false,
        })
        .await?;
    world.step(Step::ClientCrash(0)).await?;
    world.step(Step::ClientStart(0)).await?;
    expect(
        world,
        world.clients[0].head().is_some_and(|row| row.id == id),
        "the message to be in the outbox after the crash",
    )?;
    world
        .step(Step::Upload {
            client: 0,
            commit: true,
        })
        .await?;
    world.step(Step::Send { client: 0 }).await?;
    let reply = deliver(world).await?;
    expect(
        world,
        receipt(&reply).is_some(),
        &format!(
            "a receipt for the message; it was answered {}",
            said(&reply)
        ),
    )?;
    bring(world, &id, Phase::Ended).await?;
    expect(
        world,
        state(world, &id) == Some(S::Finished),
        "the message to finish",
    )?;
});

// The person goes to another workspace while a message is on its way. It is
// sent from the outbox all the same, and one that comes back (cancelled) is
// a draft only once its composer is open again: nothing is lost in between.
case!(bug_workspace_switch_mid_send, old = false, |world| {
    launch_done(world).await?;
    world
        .step(Step::Compose {
            client: 0,
            file: true,
            plan: false,
            queue: true,
        })
        .await?;
    let m1 = world.clients[0].outbox.last().unwrap().id.clone();
    world.step(Step::Switch(0)).await?;
    world
        .step(Step::Upload {
            client: 0,
            commit: true,
        })
        .await?;
    world.step(Step::Send { client: 0 }).await?;
    deliver(world).await?;
    expect(
        world,
        state(world, &m1).is_some(),
        "the message to be sent while its composer is closed",
    )?;
    world
        .step(Step::Compose {
            client: 0,
            file: false,
            plan: false,
            queue: true,
        })
        .await?;
    let m2 = world.clients[0].outbox.last().unwrap().id.clone();
    world.step(Step::Send { client: 0 }).await?;
    deliver(world).await?;
    let reply = cancel(world, 0, &m2).await?;
    expect(
        world,
        receipt(&reply) == Some(MessageState::Cancelled),
        &format!(
            "the waiting message to be cancelled; the answer was {}",
            said(&reply)
        ),
    )?;
    world.step(Step::Acknowledge(0)).await?;
    expect(
        world,
        world.clients[0].outbox[1].state == RowState::Cancelled,
        "the cancelled message to stay in the outbox while its composer is closed",
    )?;
    world.step(Step::Switch(0)).await?;
    world.step(Step::Acknowledge(0)).await?;
    expect(
        world,
        world.clients[0].outbox[1].state == RowState::Draft,
        "the cancelled message to be a draft once the person is back",
    )?;
    bring(world, &m1, Phase::Ended).await?;
});

// A failed message shows Retry and keeps its file; the next message runs
// past it; Retry runs it again with the file. Nothing is wedged.
case!(bug_retry_needing_files, old = false, |world| {
    launch_done(world).await?;
    let m1 = send(world, 0, true).await?;
    let command = bring(world, &m1, Phase::Running).await?;
    world
        .step(Step::End {
            command,
            failed: true,
        })
        .await?;
    reports(world).await?;
    expect(
        world,
        state(world, &m1) == Some(S::Failed) && world.last.messages[&m1].notice,
        "M1 failed and showing Retry",
    )?;
    world.step(Step::Sweep(0)).await?;
    let file = world.model.known[&m1].file.clone().unwrap();
    expect(
        world,
        world.objects.holds(&file),
        "M1's file to be kept while Retry shows",
    )?;
    let m2 = send(world, 1, false).await?;
    bring(world, &m2, Phase::Ended).await?;
    expect(
        world,
        state(world, &m2) == Some(S::Finished),
        "M2 to run past the failed message",
    )?;
    world
        .step(Step::Retry {
            client: 0,
            id: m1.clone(),
        })
        .await?;
    let reply = deliver(world).await?;
    expect(
        world,
        receipt(&reply).is_some() && attempt(world, &m1) == 2,
        &format!("Retry to make attempt 2; the answer was {}", said(&reply)),
    )?;
    bring(world, &m1, Phase::Ended).await?;
    expect(
        world,
        state(world, &m1) == Some(S::Finished),
        "M1 to finish on its second attempt, with its file",
    )?;
});

// A new Intern's first message on a computer that went to sleep before it
// ran: the server starts the computer for it.
case!(bug_new_intern_left_asleep, old = false, |world| {
    world.step(Step::Sleep).await?;
    world.step(Step::Drain(0)).await?;
    expect(
        world,
        machine(world) == Machine::Waking,
        &format!(
            "the server to start the sleeping computer for the first message; the computer is {:?}",
            machine(world)
        ),
    )?;
    world.step(Step::WakeDone { ok: true }).await?;
    launch_done(world).await?;
    let launch = world.db.ids.launch_message();
    expect(
        world,
        state(world, &launch) == Some(S::Finished),
        "the first message to finish",
    )?;
});

// The runtime is killed mid-turn and never comes back. The turn ends, the
// conversation is idle, and the next message starts the computer and runs.
case!(bug_killed_runtime_leaves_chat_busy, old = false, |world| {
    launch_done(world).await?;
    let m1 = send(world, 0, false).await?;
    bring(world, &m1, Phase::Running).await?;
    let m2 = send(world, 1, false).await?;
    world.step(Step::Kill).await?;
    world.step(Step::Tick(db::CREDENTIAL_MS + 181_000)).await?;
    world.step(Step::Backstop(0)).await?;
    if machine(world) == Machine::Pausing {
        world.step(Step::PauseDone).await?;
    }
    expect(
        world,
        !world.last.messages[&m1].state.attempt_open(),
        &format!(
            "the turn of the dead runtime to end, so that the conversation does not read busy; M1 is {:?}",
            state(world, &m1)
        ),
    )?;
    // It had started: it is not run again by itself and shows Retry. The
    // next message starts the computer and runs.
    expect(
        world,
        attempt(world, &m1) == 1 && world.last.messages[&m1].notice,
        &format!(
            "M1 to stay on attempt 1 and show Retry; it is {:?}, attempt {}",
            state(world, &m1),
            attempt(world, &m1)
        ),
    )?;
    woken(world).await?;
    bring(world, &m2, Phase::Ended).await?;
    expect(
        world,
        state(world, &m2) == Some(S::Finished),
        "M2 to finish",
    )?;
    expect(world, !world.last.busy(), "the conversation to be idle")?;
});

// A turn waits for an answer; its computer is archived while asleep and
// restored on a new disk. The turn ends, nothing is held for review, the
// next message runs, and a late answer to the lost question blocks nothing.
case!(
    waiting_input_turn_on_a_replaced_computer_ends_and_blocks_nothing,
    old = false,
    |world| {
        launch_done(world).await?;
        let m1 = send(world, 0, false).await?;
        let command = bring(world, &m1, Phase::Running).await?;
        world.step(Step::Ask(command.clone())).await?;
        reports(world).await?;
        world.step(Step::Sleep).await?;
        world.step(Step::Replace).await?;
        world.step(Step::Lease).await?;
        world.step(Step::Lease).await?;
        expect(
            world,
            state(world, &m1) == Some(S::Interrupted) && attempt(world, &m1) == 1,
            &format!(
                "the waiting turn to end interrupted with its computer, not to run again by itself; M1 is {:?}, attempt {}",
                state(world, &m1),
                attempt(world, &m1)
            ),
        )?;
        let m2 = send(world, 1, false).await?;
        expect(
            world,
            world.last.messages[&m2].held.is_none(),
            &format!(
                "the next message not to be held; it is held for {:?}",
                world.last.messages[&m2].held
            ),
        )?;
        bring(world, &m2, Phase::Ended).await?;
        expect(
            world,
            state(world, &m2) == Some(S::Finished),
            "the next message to finish",
        )?;
        world.step(Step::Answer(command)).await?;
        let m3 = send(world, 0, false).await?;
        bring(world, &m3, Phase::Ended).await?;
        expect(
            world,
            state(world, &m3) == Some(S::Finished),
            "a message after the late answer to finish",
        )?;
    }
);

// The agent asks, the computer goes to sleep, the person answers. The answer
// is kept, starts the computer, reaches the waiting turn exactly once under
// the new runtime generation, and the turn finishes as its first attempt.
case!(
    answer_given_while_the_computer_sleeps_reaches_the_turn_once,
    old = false,
    |world| {
        launch_done(world).await?;
        let m1 = send(world, 0, false).await?;
        let command = bring(world, &m1, Phase::Running).await?;
        world.step(Step::Ask(command.clone())).await?;
        reports(world).await?;
        world.step(Step::Sleep).await?;
        world.step(Step::Answer(command.clone())).await?;
        let (key, taken) = world
            .answers
            .iter()
            .next()
            .map(|(k, v)| (k.clone(), v.clone()))
            .unwrap();
        expect(
            world,
            taken.is_ok(),
            &format!(
                "the answer to be accepted while the computer sleeps; the server said {taken:?}"
            ),
        )?;
        world.step(Step::Drain(0)).await?;
        expect(
            world,
            machine(world) == Machine::Waking,
            &format!(
                "the answer to start the sleeping computer; the computer is {:?}",
                machine(world)
            ),
        )?;
        world.step(Step::WakeDone { ok: true }).await?;
        world.step(Step::Lease).await?;
        reports(world).await?;
        world.step(Step::Lease).await?;
        let times = world
            .computer
            .controls
            .iter()
            .filter(|c| **c == key)
            .count();
        expect(
            world,
            times == 1,
            &format!(
                "the answer to reach the computer exactly once after it woke; it reached it {times} time(s) and stands as {:?}",
                server::command_state(&world.servers[0], &world.db.ids, &key).await
            ),
        )?;
        expect(
            world,
            world.computer.journal[&command].asking.is_none()
                && world.computer.journal[&command].phase == Phase::Acted,
            "the waiting turn to run on with its answer",
        )?;
        reports(world).await?;
        world
            .step(Step::End {
                command: command.clone(),
                failed: false,
            })
            .await?;
        reports(world).await?;
        expect(
            world,
            state(world, &m1) == Some(S::Finished) && attempt(world, &m1) == 1,
            &format!(
                "the turn to finish as its first attempt; M1 is {:?}, attempt {}",
                state(world, &m1),
                attempt(world, &m1)
            ),
        )?;
        world.step(Step::Lease).await?;
        world.step(Step::Lease).await?;
        let times = world
            .computer
            .controls
            .iter()
            .filter(|c| **c == key)
            .count();
        expect(world, times == 1, "the answer never to be handed out again")?;
    }
);

// ------------------------------------- 200 entries, and a file past its age

// I9: with 200 finished messages every record is still reachable.
case!(history_of_200_entries_is_readable, old = false, |world| {
    launch_done(world).await?;
    for n in 0..200usize {
        let id = send(world, n % 2, false).await?;
        bring(world, &id, Phase::Ended).await?;
    }
    let missing = invariants::unreachable(world).await?;
    expect(
        world,
        missing.is_empty(),
        &format!(
            "every one of the 201 records through the read; {} are not reachable, the first is {:?}",
            missing.len(),
            missing.first()
        ),
    )?;
});

// I7: a message that shows Retry keeps its file, however long it shows.
case!(
    file_is_kept_while_its_message_shows_retry,
    old = false,
    |world| {
        launch_done(world).await?;
        let m1 = send(world, 0, true).await?;
        let command = bring(world, &m1, Phase::Running).await?;
        world
            .step(Step::End {
                command,
                failed: true,
            })
            .await?;
        reports(world).await?;
        world.step(Step::Expire).await?;
        world.step(Step::Sweep(0)).await?;
        world.step(Step::Sweep(0)).await?;
        let file = world.model.known[&m1].file.clone().unwrap();
        expect(
            world,
            world.objects.holds(&file)
                && world.last.files.get(&file).map(String::as_str) == Some("ready"),
            &format!(
                "the file of a message that shows Retry to be kept past seven days; it is {:?}",
                world.last.files.get(&file)
            ),
        )?;
        world
            .step(Step::Retry {
                client: 0,
                id: m1.clone(),
            })
            .await?;
        deliver(world).await?;
        bring(world, &m1, Phase::Ended).await?;
        expect(
            world,
            state(world, &m1) == Some(S::Finished),
            "M1 to finish on Retry, with its file",
        )?;
    }
);

// I7: a message that waits keeps its file, and the line behind it moves.
case!(file_is_kept_while_its_message_waits, old = false, |world| {
    launch_done(world).await?;
    let m0 = send(world, 0, false).await?;
    bring(world, &m0, Phase::Running).await?;
    let m1 = send(world, 1, true).await?;
    let m2 = send(world, 0, false).await?;
    world.step(Step::Expire).await?;
    world.step(Step::Sweep(0)).await?;
    world.step(Step::Sweep(0)).await?;
    let file = world.model.known[&m1].file.clone().unwrap();
    expect(
        world,
        world.objects.holds(&file),
        &format!(
            "the file of a message that waits to be kept past seven days; it is {:?}",
            world.last.files.get(&file)
        ),
    )?;
    bring(world, &m0, Phase::Ended).await?;
    bring(world, &m1, Phase::Ended).await?;
    bring(world, &m2, Phase::Ended).await?;
    expect(
        world,
        state(world, &m2) == Some(S::Finished),
        "the message behind it to finish",
    )?;
});

// An upload nobody sent is deleted after seven days, and a message that
// then names it is refused as file-missing: it comes back as a draft.
case!(
    unsent_upload_expires_and_its_message_is_refused,
    old = false,
    |world| {
        launch_done(world).await?;
        world
            .step(Step::Compose {
                client: 0,
                file: true,
                plan: false,
                queue: true,
            })
            .await?;
        let id = world.clients[0].outbox.last().unwrap().id.clone();
        world
            .step(Step::Upload {
                client: 0,
                commit: true,
            })
            .await?;
        let file = world.model.known[&id].file.clone().unwrap();
        world.step(Step::Expire).await?;
        world.step(Step::Sweep(0)).await?;
        world.step(Step::Sweep(0)).await?;
        expect(
            world,
            !world.objects.holds(&file),
            "an upload no message names to be deleted after seven days",
        )?;
        world.step(Step::Send { client: 0 }).await?;
        let reply = deliver(world).await?;
        expect(
            world,
            matches!(&reply, Reply::Refused(refusal) if refusal.reason == RefusalReason::FileMissing),
            &format!(
                "the message naming the deleted file to be refused as file-missing; the answer was {}",
                said(&reply)
            ),
        )?;
    }
);

// --------------------------------- the open gaps, one failing case for each

// Finding 2. A turn that a runtime from before `acted` took is lost with it:
// the agent may have been asked, so it does not run again by itself. A
// person's Retry is its next attempt.
case!(
    gap_turn_an_old_runtime_took_is_not_run_again_by_itself,
    old = true,
    |world| {
        launch_done(world).await?;
        let m1 = send(world, 0, false).await?;
        bring(world, &m1, Phase::Starting).await?;
        kill_and_restart(world).await?;
        expect(
            world,
            state(world, &m1) == Some(S::Interrupted) && attempt(world, &m1) == 1,
            &format!(
                "M1 to end interrupted on attempt 1; it is {:?}, attempt {}",
                state(world, &m1),
                attempt(world, &m1)
            ),
        )?;
        press(world, 0, &m1, 0).await?;
        bring(world, &m1, Phase::Ended).await?;
    }
);

// Finding 3. A cancelled id never runs: a late copy of its submit, however a
// sender words it, is answered cancelled.
case!(gap_cancelled_id_never_runs_again, old = false, |world| {
    launch_done(world).await?;
    let m0 = send(world, 0, false).await?;
    bring(world, &m0, Phase::Running).await?;
    let m1 = send(world, 1, false).await?;
    let reply = cancel(world, 1, &m1).await?;
    expect(
        world,
        receipt(&reply) == Some(MessageState::Cancelled),
        &format!(
            "the waiting message to be cancelled; the answer was {}",
            said(&reply)
        ),
    )?;
    let submit = frozen(world, 1, &m1);
    world.requests.push(Packet::Submit {
        client: 1,
        submit,
        shape: 1,
    });
    let reply = deliver(world).await?;
    expect(
        world,
        receipt(&reply) == Some(MessageState::Cancelled) && state(world, &m1) == Some(S::Cancelled),
        &format!(
            "the late copy of a cancelled id to be answered cancelled; the answer was {} and the record is {:?}",
            said(&reply),
            state(world, &m1)
        ),
    )?;
    bring(world, &m0, Phase::Ended).await?;
});

// Finding 4. A cancel that arrives before its message is answered cancelled
// and remembered: the late submit is answered cancelled too, and the
// tombstone is in no read unless the read names it.
case!(
    gap_cancel_of_an_unknown_id_leaves_a_tombstone,
    old = false,
    |world| {
        launch_done(world).await?;
        world
            .step(Step::Compose {
                client: 0,
                file: false,
                plan: false,
                queue: true,
            })
            .await?;
        let id = world.clients[0].outbox.last().unwrap().id.clone();
        let submit = frozen(world, 0, &id);
        let reply = cancel(world, 0, &id).await?;
        expect(
            world,
            receipt(&reply) == Some(MessageState::Cancelled),
            &format!(
                "the cancel of an id the server never saw to be answered cancelled; the answer was {}",
                said(&reply)
            ),
        )?;
        world.requests.push(Packet::Submit {
            client: 0,
            submit,
            shape: 0,
        });
        let reply = deliver(world).await?;
        expect(
            world,
            receipt(&reply) == Some(MessageState::Cancelled),
            &format!(
                "the late submit to be answered cancelled; the answer was {}",
                said(&reply)
            ),
        )?;
        let plain = server::read(&world.servers[0], &world.db.ids, None, &[]).await?;
        expect(
            world,
            !plain.iter().any(|record| record.message_id == id),
            "the tombstone to be in no read that does not name it",
        )?;
        let named = server::read(&world.servers[0], &world.db.ids, None, &[id.clone()])
            .await
            .map_err(|why| {
                format!("case: expected the tombstone in a read that names it: {why}")
            })?;
        expect(
            world,
            named
                .iter()
                .any(|record| record.message_id == id && record.state == MessageState::Cancelled),
            "the tombstone in a read that names it",
        )?;
    }
);

// Finding 4. The cancel of a message that has started is answered with its
// receipt, and the record stands.
case!(
    gap_cancel_of_a_started_message_answers_its_receipt,
    old = false,
    |world| {
        launch_done(world).await?;
        let m1 = send(world, 0, false).await?;
        bring(world, &m1, Phase::Running).await?;
        let reply = cancel(world, 0, &m1).await?;
        expect(
            world,
            receipt(&reply) == Some(MessageState::Started),
            &format!(
                "the cancel of a started message to be answered with its receipt (started); the answer was {}",
                said(&reply)
            ),
        )?;
        bring(world, &m1, Phase::Ended).await?;
        expect(
            world,
            state(world, &m1) == Some(S::Finished),
            "the started message to finish",
        )?;
    }
);

// A message for a sleeping computer starts it at most three times; then it is
// held for `computer-needs-attention`.
case!(
    gap_wake_is_tried_three_times_then_asks_for_attention,
    old = false,
    |world| {
        launch_done(world).await?;
        world.step(Step::Sleep).await?;
        let m1 = send(world, 0, false).await?;
        for wake in 1..=3 {
            world.step(Step::Drain(0)).await?;
            expect(
                world,
                machine(world) == Machine::Waking && world.last.wakes == wake,
                &format!(
                    "wake {wake} for M1; the computer is {:?} after {} wake(s)",
                    machine(world),
                    world.last.wakes
                ),
            )?;
            // The provider could not start it: the computer is put back to
            // sleep, and time passes.
            world.step(Step::WakeDone { ok: false }).await?;
            world.step(Step::PauseDone).await?;
            world.step(Step::Tick(1_260_000)).await?;
        }
        world.step(Step::Drain(0)).await?;
        expect(
            world,
            machine(world) == Machine::Asleep
                && world.last.wakes == 3
                && world.last.messages[&m1].held.as_deref() == Some("computer-needs-attention"),
            &format!(
                "no fourth wake and M1 held for computer-needs-attention; {} wake(s), held for {:?}",
                world.last.wakes, world.last.messages[&m1].held
            ),
        )?;
    }
);

// The id alone identifies a message: a repeat with other bytes is answered
// with the stored receipt and changes nothing.
case!(
    gap_same_id_with_other_bytes_answers_the_stored_receipt,
    old = false,
    |world| {
        launch_done(world).await?;
        let m1 = send(world, 0, false).await?;
        let mut submit = frozen(world, 0, &m1);
        submit.content.text.push_str(" (other bytes)");
        world.requests.push(Packet::Submit {
            client: 0,
            submit,
            shape: 0,
        });
        let reply = deliver(world).await?;
        expect(
            world,
            receipt(&reply).is_some(),
            &format!(
                "a repeat of the id with other bytes to be answered with the stored receipt; the answer was {}",
                said(&reply)
            ),
        )?;
        bring(world, &m1, Phase::Ended).await?;
    }
);

// Flow 18b with an edit: the running turn is lost before it acted and waits
// to run again; a person edits a message behind it. It still goes first.
case!(
    gap_message_that_runs_again_keeps_its_place_after_an_edit,
    old = false,
    |world| {
        launch_done(world).await?;
        let m1 = send(world, 0, false).await?;
        bring(world, &m1, Phase::Starting).await?;
        let m2 = send(world, 1, false).await?;
        let m3 = send(world, 0, false).await?;
        lose(world).await?;
        expect(
            world,
            attempt(world, &m1) == 2,
            "M1 to run again by itself: its turn had not started",
        )?;
        let reply = press(world, 0, &m3, 3).await?;
        expect(
            world,
            receipt(&reply).is_some(),
            &format!(
                "the edit of a waiting message to be taken; the answer was {}",
                said(&reply)
            ),
        )?;
        woken(world).await?;
        expect(
            world,
            state(world, &m1) != Some(S::Waiting)
                && state(world, &m2) == Some(S::Waiting)
                && state(world, &m3) == Some(S::Waiting),
            &format!(
                "the message that runs again to be sent first after an edit; M1 is {:?}, M2 {:?}, M3 {:?}",
                state(world, &m1),
                state(world, &m2),
                state(world, &m3)
            ),
        )?;
        bring(world, &m1, Phase::Ended).await?;
    }
);

// The same with a move of a message behind it: the one that was not moved
// does not pass the message that runs again.
case!(
    gap_message_that_runs_again_keeps_its_place_after_a_move,
    old = false,
    |world| {
        launch_done(world).await?;
        let m1 = send(world, 0, false).await?;
        bring(world, &m1, Phase::Starting).await?;
        let m2 = send(world, 1, false).await?;
        let m3 = send(world, 0, false).await?;
        lose(world).await?;
        expect(
            world,
            attempt(world, &m1) == 2,
            "M1 to run again by itself: its turn had not started",
        )?;
        world
            .step(Step::Move {
                client: 0,
                id: m3.clone(),
                to: 1,
            })
            .await?;
        let reply = deliver(world).await?;
        expect(
            world,
            receipt(&reply).is_some(),
            &format!(
                "the move of a waiting message to be taken; the answer was {}",
                said(&reply)
            ),
        )?;
        woken(world).await?;
        expect(
            world,
            state(world, &m1) != Some(S::Waiting) && state(world, &m2) == Some(S::Waiting),
            &format!(
                "the message that runs again to be sent first after a move; M1 is {:?}, M2 {:?}, M3 {:?}",
                state(world, &m1),
                state(world, &m2),
                state(world, &m3)
            ),
        )?;
        bring(world, &m1, Phase::Ended).await?;
    }
);

// Every act can be repeated: one that no longer applies answers the current
// receipt; only an id the server never saw is refused, as message-changed.
case!(
    gap_an_act_that_no_longer_applies_answers_the_current_receipt,
    old = false,
    |world| {
        launch_done(world).await?;
        let m1 = send(world, 0, false).await?;
        bring(world, &m1, Phase::Ended).await?;
        for (verb, name) in [(0, "Retry"), (1, "Dismiss"), (2, "Move"), (3, "Edit")] {
            let reply = press(world, 0, &m1, verb).await?;
            expect(
                world,
                receipt(&reply) == Some(MessageState::Finished),
                &format!(
                    "{name} of a finished message to be answered with its receipt; the answer was {}",
                    said(&reply)
                ),
            )?;
        }
        let reply = press(world, 0, "never-sent", 0).await?;
        expect(
            world,
            matches!(&reply, Reply::Refused(refusal) if refusal.reason == RefusalReason::MessageChanged),
            &format!(
                "Retry of an id the server never saw to be refused as message-changed; the answer was {}",
                said(&reply)
            ),
        )?;
    }
);

// ------------------------------------------- senders that are not a person

// A worker thread's report to its Intern starts the Intern's sleeping
// computer, as a person's message does.
case!(
    report_of_a_worker_thread_wakes_its_interns_computer,
    old = false,
    |world| {
        launch_done(world).await?;
        world.step(Step::Sleep).await?;
        world.step(Step::Agent { report: true }).await?;
        world.step(Step::Drain(0)).await?;
        expect(
            world,
            machine(world) == Machine::Waking && world.last.wakes == 1,
            &format!(
                "the report to start the sleeping computer once; it is {:?} after {} wake(s)",
                machine(world),
                world.last.wakes
            ),
        )?;
    }
);

// A message from an agent of another conversation never starts a computer.
// It waits, and runs when a person's message has started it.
case!(
    message_of_another_conversations_agent_never_wakes_the_computer,
    old = false,
    |world| {
        launch_done(world).await?;
        world.step(Step::Sleep).await?;
        world.step(Step::Agent { report: false }).await?;
        for _ in 0..2 {
            world.step(Step::Drain(0)).await?;
            world.step(Step::Tick(301_000)).await?;
        }
        let agent = world
            .last
            .messages
            .keys()
            .find(|id| id.starts_with("agent-"))
            .cloned();
        expect(
            world,
            agent.is_some() && machine(world) == Machine::Asleep && world.last.wakes == 0,
            &format!(
                "the agent's message to be kept and the computer to stay asleep; record {agent:?}, computer {:?}, {} wake(s)",
                machine(world),
                world.last.wakes
            ),
        )?;
        let agent = agent.unwrap();
        let m1 = send(world, 0, false).await?;
        world.step(Step::Drain(0)).await?;
        expect(
            world,
            machine(world) == Machine::Waking && world.last.wakes == 1,
            "a person's message to start the computer",
        )?;
        world.step(Step::WakeDone { ok: true }).await?;
        bring(world, &agent, Phase::Ended).await?;
        bring(world, &m1, Phase::Ended).await?;
        expect(
            world,
            state(world, &agent) == Some(S::Finished) && state(world, &m1) == Some(S::Finished),
            "both messages to run, in the order they were accepted",
        )?;
    }
);

// ------------------------------------------------------------ the file rule

// A cancel does not release the files of its message: they stay for the
// draft it becomes, and the next message that names them runs with them.
case!(
    file_of_a_cancelled_message_follows_the_next_message_that_names_it,
    old = false,
    |world| {
        launch_done(world).await?;
        let m0 = send(world, 0, false).await?;
        bring(world, &m0, Phase::Running).await?;
        let m1 = send(world, 1, true).await?;
        let file = world.model.known[&m1].file.clone().unwrap();
        let reply = cancel(world, 1, &m1).await?;
        expect(
            world,
            receipt(&reply) == Some(MessageState::Cancelled),
            &format!(
                "the waiting message to be cancelled; the answer was {}",
                said(&reply)
            ),
        )?;
        world.step(Step::Sweep(0)).await?;
        world.step(Step::Sweep(0)).await?;
        expect(
            world,
            world.objects.holds(&file)
                && world.last.files.get(&file).map(String::as_str) == Some("ready"),
            &format!(
                "the file of a cancelled message to be kept for its draft; it is {:?}",
                world.last.files.get(&file)
            ),
        )?;
        // The draft is sent again: a new message that names the same file.
        let mut again = frozen(world, 1, &m1);
        again.message_id = format!("{m1}-again");
        let m2 = again.message_id.clone();
        let mut known = world.model.known[&m1].clone();
        known = model::Known {
            by: None,
            text: known.text.clone(),
            file: known.file.take(),
            plan: known.plan,
            ..Default::default()
        };
        world.model.known.insert(m2.clone(), known);
        world.requests.push(Packet::Submit {
            client: 1,
            submit: again,
            shape: 0,
        });
        let reply = deliver(world).await?;
        expect(
            world,
            receipt(&reply).is_some(),
            &format!(
                "the draft sent again with its file to be accepted; the answer was {}",
                said(&reply)
            ),
        )?;
        bring(world, &m0, Phase::Ended).await?;
        bring(world, &m2, Phase::Ended).await?;
        expect(
            world,
            state(world, &m2) == Some(S::Finished),
            "the message that names the kept file to run with it",
        )?;
    }
);

// ------------------------------------------------------- the computer's lease

// The computer is killed with a command it took and had not acknowledged. It
// starts again, keeps the command and reports that it starts it before it
// asks the server for more. The server must go on answering its lease:
// otherwise no message and no answer reaches that computer again.
case!(
    command_reported_before_it_is_handed_out_again_does_not_stop_the_lease,
    old = false,
    |world| {
        let launch = world.db.ids.launch_command();
        world.step(Step::Drain(0)).await?;
        world.step(Step::Lease).await?;
        world.step(Step::Tick(301_000)).await?;
        world.step(Step::Admit(launch.clone())).await?;
        // Its lease ran out unanswered and is handed out again.
        world.step(Step::Lease).await?;
        world.step(Step::Kill).await?;
        world.step(Step::Tick(332_000)).await?;
        world.step(Step::Restart).await?;
        reports(world).await?;
        world.step(Step::Lease).await?;
        expect(
            world,
            world.lease_refused.is_none(),
            &format!(
                "the lease to be answered after the computer reported the command it kept; it was refused: {:?}",
                world.lease_refused
            ),
        )?;
        let m1 = send(world, 0, false).await?;
        let first = world.db.ids.launch_message();
        bring(world, &first, Phase::Ended).await?;
        bring(world, &m1, Phase::Ended).await?;
        expect(
            world,
            state(world, &m1) == Some(S::Finished),
            "the next message to run",
        )?;
    }
);

// ------------------------------------------------------------------ steering

// ZUSE-316. A person sends a message into a running turn (`join-turn`) with
// other settings than the turn runs with. It joins that turn: it is never
// put in the line or held because its settings differ. The settings it
// carries are the conversation's from then on: the next turn runs with them.
case!(
    steer_with_other_settings_joins_the_running_turn,
    old = false,
    |world| {
        launch_done(world).await?;
        let m1 = send(world, 0, false).await?;
        bring(world, &m1, Phase::Running).await?;
        // The steer: plan mode on, where the running turn has it off.
        world
            .step(Step::Compose {
                client: 1,
                file: false,
                plan: true,
                queue: false,
            })
            .await?;
        let steer = world.clients[1].outbox.last().unwrap().id.clone();
        let row = world.clients[1].row(&steer);
        row.intent = Intent::JoinTurn;
        row.frozen.as_mut().unwrap().intent = Intent::JoinTurn;
        // What it carries becomes the conversation's, not its own: it joins
        // a turn that keeps the settings it runs with.
        world.model.known.get_mut(&steer).unwrap().plan = None;
        world.step(Step::Send { client: 1 }).await?;
        let reply = deliver(world).await?;
        let stands = world.last.messages.get(&steer);
        expect(
            world,
            receipt(&reply).is_some()
                && stands.is_some_and(|seen| seen.state != S::Waiting && seen.held.is_none()),
            &format!(
                "the steer to join the running turn, not to wait in the line; the answer was {}, the record is {:?} held for {:?}",
                said(&reply),
                stands.map(|seen| seen.state),
                stands.and_then(|seen| seen.held.clone())
            ),
        )?;
        world.step(Step::Lease).await?;
        let joined = command(world, &steer)?;
        world.step(Step::Ack(joined)).await?;
        reports(world).await?;
        // One turn, both messages in it: neither is over because the other
        // joined, and both end when it ends, as it ended (MSG-30).
        let both = |world: &World| [&m1, &steer].map(|message| state(world, message));
        let stand = both(world);
        expect(
            world,
            stand == [Some(S::Started), Some(S::Started)],
            &format!("both messages to be in the turn that runs; they are {stand:?}"),
        )?;
        bring(world, &m1, Phase::Ended).await?;
        let stand = both(world);
        expect(
            world,
            stand == [Some(S::Finished), Some(S::Finished)],
            &format!("both messages to end with their turn; they are {stand:?}"),
        )?;
        // The next message names no settings: it runs on the conversation's.
        world
            .step(Step::Compose {
                client: 0,
                file: false,
                plan: true,
                queue: true,
            })
            .await?;
        let next = world.clients[0].outbox.last().unwrap().id.clone();
        world.clients[0]
            .row(&next)
            .frozen
            .as_mut()
            .unwrap()
            .settings = None;
        world.model.known.get_mut(&next).unwrap().plan = None;
        world.step(Step::Send { client: 0 }).await?;
        deliver(world).await?;
        let command = bring(world, &next, Phase::Running).await?;
        expect(
            world,
            world.computer.journal[&command].plan == json!(true),
            &format!(
                "the next turn to run with the settings the steer carried (plan mode on); it runs with plan mode {}",
                world.computer.journal[&command].plan
            ),
        )?;
        bring(world, &next, Phase::Ended).await?;
    }
);

// The computer starts a turn itself (a project automation). The server keeps
// its record once it is told, told again it is the same turn, it is never
// handed back to the computer, a person's message keeps its turn behind it,
// and when the computer dies under it nobody runs it again.
case!(
    turn_the_computer_started_itself_is_recorded_once_and_never_sent_back,
    old = false,
    |world| {
        launch_done(world).await?;
        world.step(Step::OwnStart).await?;
        let own = "own-1".to_owned();
        expect(
            world,
            state(world, &own).is_none(),
            "no record of the turn before the server is told of it",
        )?;
        world.step(Step::OwnTell("own:1".into())).await?;
        expect(
            world,
            state(world, &own) == Some(S::Delivered),
            &format!(
                "the turn's record, delivered and not yet running; it is {:?}",
                state(world, &own)
            ),
        )?;
        world.step(Step::OwnTell("own:1".into())).await?;
        reports(world).await?;
        world.step(Step::Run("own:1".into())).await?;
        reports(world).await?;
        world.step(Step::Launch("own:1".into())).await?;
        expect(
            world,
            state(world, &own) == Some(S::Started),
            &format!(
                "the turn to read as running; it is {:?}",
                state(world, &own)
            ),
        )?;
        let m1 = send(world, 0, false).await?;
        world.step(Step::Lease).await?;
        expect(
            world,
            !world.computer.journal.values().any(|turn| {
                !turn.own && turn.phase >= Phase::Starting && turn.phase < Phase::Ended
            }),
            "no other turn to start while the computer's own turn runs",
        )?;
        kill_and_restart(world).await?;
        reports(world).await?;
        world.step(Step::Drain(0)).await?;
        expect(
            world,
            state(world, &own) == Some(S::Interrupted) && attempt(world, &own) == 1,
            &format!(
                "the lost turn to end as interrupted, attempt 1; it is {:?}, attempt {}",
                state(world, &own),
                attempt(world, &own)
            ),
        )?;
        bring(world, &m1, Phase::Ended).await?;
        expect(
            world,
            state(world, &m1) == Some(S::Finished),
            "the person's message to run once the turn is over",
        )?;
        expect(
            world,
            attempt(world, &own) == 1,
            "the computer's own turn never to be run again by the server",
        )?;
    }
);

// A message waits for a sleeping computer. The resume finds the computer
// archived and restores it onto a new disk: the message runs there, once.
case!(
    computer_restored_while_it_wakes_runs_the_waiting_message,
    old = false,
    |world| {
        launch_done(world).await?;
        world.step(Step::Sleep).await?;
        let m1 = send(world, 0, false).await?;
        world.step(Step::Drain(0)).await?;
        expect(
            world,
            machine(world) == Machine::Waking,
            &format!(
                "the server to start the sleeping computer for M1; the computer is {:?}",
                machine(world)
            ),
        )?;
        world.step(Step::WakeRestored).await?;
        bring(world, &m1, Phase::Ended).await?;
        expect(
            world,
            state(world, &m1) == Some(S::Finished) && attempt(world, &m1) == 1,
            &format!(
                "M1 to finish as attempt 1 on the restored computer; it is {:?}, attempt {}",
                state(world, &m1),
                attempt(world, &m1)
            ),
        )?;
    }
);

// A message for the running turn that carries a file. Until every runtime
// can stage a steer's files it is accepted and runs as the next turn: not
// joined, not refused.
case!(
    steer_with_a_file_runs_as_the_next_turn,
    old = false,
    |world| {
        launch_done(world).await?;
        let m1 = send(world, 0, false).await?;
        bring(world, &m1, Phase::Running).await?;
        world
            .step(Step::Compose {
                client: 1,
                file: true,
                plan: false,
                queue: false,
            })
            .await?;
        let steer = world.clients[1].outbox.last().unwrap().id.clone();
        world
            .step(Step::Upload {
                client: 1,
                commit: true,
            })
            .await?;
        let row = world.clients[1].row(&steer);
        row.intent = Intent::JoinTurn;
        row.frozen.as_mut().unwrap().intent = Intent::JoinTurn;
        world.step(Step::Send { client: 1 }).await?;
        let reply = deliver(world).await?;
        expect(
            world,
            receipt(&reply) == Some(MessageState::Held) && state(world, &steer) == Some(S::Waiting),
            &format!(
                "the steer with a file to be accepted and held until the turn ends; the answer was {}, the record is {:?}",
                said(&reply),
                state(world, &steer)
            ),
        )?;
        bring(world, &m1, Phase::Ended).await?;
        bring(world, &steer, Phase::Ended).await?;
        expect(
            world,
            state(world, &steer) == Some(S::Finished),
            "the steer with a file to run as the next turn and finish",
        )?;
    }
);

/// A released app's request that is no message, and the server's answer.
async fn old_app(
    world: &mut World<'_>,
    command: &str,
    action: Value,
) -> Result<Result<Value, String>, String> {
    world
        .step(Step::OldApp {
            command: command.into(),
            action,
        })
        .await?;
    Ok(world.old_app.clone().unwrap())
}

async fn reads_paused(world: &World<'_>) -> Result<bool, String> {
    server::paused(&world.servers[0], &world.db.ids).await
}

// A person pauses the queue (a released app's request). The read says so,
// nothing that waits is sent when the turn ends, and the next message a
// person sends ends the pause and goes first, as after a Stop. What waited
// follows.
case!(
    paused_queue_sends_nothing_until_a_person_sends,
    old = false,
    |world| {
        launch_done(world).await?;
        let m1 = send(world, 0, false).await?;
        bring(world, &m1, Phase::Running).await?;
        let m2 = send(world, 1, false).await?;
        expect(
            world,
            !reads_paused(world).await?,
            "a queue that is not paused to read so",
        )?;
        let said = old_app(
            world,
            "pause-1",
            json!({"type":"pause-queue","paused":true}),
        )
        .await?;
        expect(
            world,
            said.is_ok() && reads_paused(world).await?,
            &format!("the pause to be taken and the read to say paused; the answer was {said:?}"),
        )?;
        bring(world, &m1, Phase::Ended).await?;
        world.step(Step::Drain(0)).await?;
        world.step(Step::Lease).await?;
        expect(
            world,
            state(world, &m2) == Some(S::Waiting),
            &format!(
                "M2 to wait while the queue is paused; it is {:?}",
                state(world, &m2)
            ),
        )?;
        let m3 = send(world, 0, false).await?;
        expect(
            world,
            !reads_paused(world).await?,
            "a message a person sends to end the pause",
        )?;
        bring(world, &m3, Phase::Ended).await?;
        bring(world, &m2, Phase::Ended).await?;
        expect(
            world,
            state(world, &m2) == Some(S::Finished) && state(world, &m3) == Some(S::Finished),
            "M3, then M2, to run once the pause ended",
        )?;
    }
);

// A released app holds a waiting message open for editing. A person on a
// new app edits it: that act wins at once, and the released app's finish is
// refused by the lease it no longer has.
case!(
    act_of_a_new_app_ends_a_released_apps_edit,
    old = false,
    |world| {
        launch_done(world).await?;
        let m1 = send(world, 0, false).await?;
        bring(world, &m1, Phase::Running).await?;
        let m2 = send(world, 1, false).await?;
        let revision = world.last.messages[&m2].row["revision"].clone();
        let begun = old_app(
            world,
            "begin-edit-1",
            json!({"type":"begin-edit","queueId":m2,"revision":revision,
                "editorDeviceId":"old-device","editorInstanceId":"old-instance"}),
        )
        .await?;
        let lease = begun
            .as_ref()
            .ok()
            .and_then(|answer| {
                answer
                    .to_string()
                    .split("\"leaseId\":\"")
                    .nth(1)
                    .map(str::to_owned)
            })
            .and_then(|rest| rest.split('"').next().map(str::to_owned));
        expect(
            world,
            lease.is_some() && world.last.messages[&m2].row["edit_lease_hash"].is_string(),
            &format!("the released app to hold the edit; the answer was {begun:?}"),
        )?;
        let reply = press(world, 0, &m2, 3).await?;
        expect(
            world,
            receipt(&reply).is_some() && world.last.messages[&m2].row["edit_lease_hash"].is_null(),
            &format!(
                "the new app's edit to be taken and to end the released app's edit; the answer was {}",
                said(&reply)
            ),
        )?;
        let edited = world.model.known[&m2].text.clone();
        expect(
            world,
            edited.contains("(edit"),
            &format!("M2 to carry the new app's text; the model has {edited:?}"),
        )?;
        let revision = world.last.messages[&m2].row["revision"].clone();
        let finish = old_app(
            world,
            "finish-edit-1",
            json!({"type":"edit","queueId":m2,"revision":revision,"leaseId":lease,
                "input":{"text":"the released app's text"}}),
        )
        .await?;
        expect(
            world,
            finish.is_err(),
            &format!("the released app's finish to be refused; the answer was {finish:?}"),
        )?;
        bring(world, &m1, Phase::Ended).await?;
        let command = bring(world, &m2, Phase::Ended).await?;
        expect(
            world,
            world.computer.journal[&command].text == edited,
            &format!(
                "M2 to run with the new app's text; it ran with {:?}",
                world.computer.journal[&command].text
            ),
        )?;
    }
);

// An older app queued a message under a queue id of its own. An act that
// names the queue id reaches that message.
case!(act_names_a_message_by_its_queue_id, old = false, |world| {
    launch_done(world).await?;
    let m1 = send(world, 0, false).await?;
    bring(world, &m1, Phase::Running).await?;
    let m2 = send(world, 1, false).await?;
    world
        .step(Step::Compose {
            client: 0,
            file: false,
            plan: false,
            queue: true,
        })
        .await?;
    let m3 = world.clients[0].outbox.last().unwrap().id.clone();
    world.step(Step::Send { client: 0 }).await?;
    if let Some(Packet::Submit { shape, .. }) = world.requests.last_mut() {
        *shape = server::OWN_QUEUE_ID;
    }
    deliver(world).await?;
    let queue = format!("q:{m3}");
    expect(
        world,
        state(world, &m3) == Some(S::Waiting)
            && world.last.messages[&m3].row["queue_id"] == queue.as_str(),
        &format!(
            "M3 to wait under its own queue id; it is {:?}, queue id {}",
            state(world, &m3),
            world
                .last
                .messages
                .get(&m3)
                .map_or(Value::Null, |seen| seen.row["queue_id"].clone())
        ),
    )?;
    // Move it to the head of the line, naming it by its queue id.
    world
        .step(Step::Press {
            client: 0,
            id: m3.clone(),
            verb: 2,
        })
        .await?;
    if let Some(Packet::Act { message, .. }) = world.requests.last_mut() {
        *message = queue.clone();
    }
    let reply = deliver(world).await?;
    expect(
        world,
        receipt(&reply).is_some()
            && world.last.messages[&m3].position < world.last.messages[&m2].position,
        &format!(
            "the move that names the queue id to be taken; the answer was {}, M3 is at {}, M2 at {}",
            said(&reply),
            world.last.messages[&m3].position,
            world.last.messages[&m2].position
        ),
    )?;
    bring(world, &m1, Phase::Ended).await?;
    bring(world, &m3, Phase::Ended).await?;
    bring(world, &m2, Phase::Ended).await?;
});

// The computer says that M1's turn starts and is lost before the server took
// that report: the agent was never launched. M1 runs again by itself, once.
case!(
    start_report_lost_before_the_server_took_it_means_the_turn_has_not_launched,
    old = false,
    |world| {
        launch_done(world).await?;
        let m1 = send(world, 0, false).await?;
        let first = bring(world, &m1, Phase::Starting).await?;
        world.step(Step::Run(first.clone())).await?;
        expect(
            world,
            !world.computer.journal[&first].launched && world.model.known[&m1].starts.is_empty(),
            "no agent to be launched before the server took the turn's start",
        )?;
        lose(world).await?;
        expect(
            world,
            attempt(world, &m1) == 2,
            &format!(
                "M1 to run again by itself: its start never reached the server; it is {:?}, attempt {}",
                state(world, &m1),
                attempt(world, &m1)
            ),
        )?;
        woken(world).await?;
        bring(world, &m1, Phase::Ended).await?;
        expect(
            world,
            state(world, &m1) == Some(S::Finished)
                && attempt(world, &m1) == 2
                && world.model.known[&m1].starts.len() == 1,
            &format!(
                "M1 to finish as attempt 2, launched once; it is {:?}, attempt {}, launched {} times",
                state(world, &m1),
                attempt(world, &m1),
                world.model.known[&m1].starts.len()
            ),
        )?;
    }
);

// The server took the turn's start and the runtime restarts before it
// launched the agent. A started attempt is never run again by itself: M1
// ends with Retry, the agent was never launched, M2 runs.
case!(
    restart_between_the_start_taken_and_the_launch_ends_with_retry,
    old = false,
    |world| {
        launch_done(world).await?;
        let m1 = send(world, 0, false).await?;
        let first = bring(world, &m1, Phase::Starting).await?;
        world.step(Step::Run(first.clone())).await?;
        reports(world).await?;
        let m2 = send(world, 1, false).await?;
        kill_and_restart(world).await?;
        reports(world).await?;
        world.step(Step::Launch(first.clone())).await?;
        expect(
            world,
            matches!(state(world, &m1), Some(S::Failed | S::Interrupted))
                && attempt(world, &m1) == 1
                && world.last.messages[&m1].notice,
            &format!(
                "M1 to end with Retry on attempt 1; it is {:?}, attempt {}, notice {}",
                state(world, &m1),
                attempt(world, &m1),
                world.last.messages[&m1].notice
            ),
        )?;
        expect(
            world,
            world.model.known[&m1].starts.is_empty(),
            "the agent of M1 never to be launched",
        )?;
        bring(world, &m2, Phase::Ended).await?;
        expect(
            world,
            state(world, &m2) == Some(S::Finished),
            "M2 to finish",
        )?;
        expect(world, !world.last.busy(), "the conversation to be idle")?;
    }
);

// A computer that is there takes a command and never answers for it: no
// receipt, no report. The conversation is not busy for ever: once the
// computer has been quiet for the longest it may be, the server puts it to
// sleep, the attempt ends with it, and M1, never started, runs again by
// itself, exactly once.
case!(
    taken_and_never_answered_runs_again_after_the_forced_sleep,
    old = false,
    |world| {
        launch_done(world).await?;
        let m1 = send(world, 0, false).await?;
        world.step(Step::Drain(0)).await?;
        world.step(Step::Lease).await?;
        let first = command(world, &m1)?;
        expect(
            world,
            world
                .computer
                .journal
                .get(&first)
                .is_some_and(|turn| turn.phase == Phase::Leased),
            "the computer to have taken M1 and said nothing",
        )?;
        world.step(Step::Quiet).await?;
        expect(
            world,
            attempt(world, &m1) == 1 && world.last.messages[&m1].state.attempt_open(),
            "nothing to end while the computer is only quiet",
        )?;
        world.step(Step::Backstop(0)).await?;
        expect(
            world,
            machine(world) == Machine::Pausing,
            &format!(
                "the server to put the quiet computer to sleep; it is {:?}",
                machine(world)
            ),
        )?;
        world.step(Step::PauseDone).await?;
        expect(
            world,
            attempt(world, &m1) == 2 && !world.last.messages[&m1].notice,
            &format!(
                "M1 to run again by itself (attempt 2, no Retry shown); it is {:?}, attempt {}",
                state(world, &m1),
                attempt(world, &m1)
            ),
        )?;
        woken(world).await?;
        bring(world, &m1, Phase::Ended).await?;
        expect(
            world,
            state(world, &m1) == Some(S::Finished)
                && attempt(world, &m1) == 2
                && world.model.known[&m1].starts.len() == 1,
            &format!(
                "M1 to finish as attempt 2, started once; it is {:?}, attempt {}, started {} times",
                state(world, &m1),
                attempt(world, &m1),
                world.model.known[&m1].starts.len()
            ),
        )?;
    }
);
