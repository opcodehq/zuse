//! Named fixed cases beside the seeds: one script each, checked after every
//! step like any run and brought to rest at the end.
use super::*;
use computer::Phase;
use model::S;
use world::{Step, World};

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
            if let Some(report) = report {
                panic!("{report}");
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
        if world.computer.journal[&command].phase >= phase {
            break;
        }
        match next {
            Phase::Admitted => {
                world.step(Step::Admit(command.clone())).await?;
                world.step(Step::Ack(command.clone())).await?;
            }
            Phase::Starting => world.step(Step::Begin(command.clone())).await?,
            Phase::Running => world.step(Step::Run(command.clone())).await?,
            Phase::Acted => world.step(Step::Act(command.clone())).await?,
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

// Flow 18b: killed before the first tool call. M1 runs again by itself,
// ahead of M2, at most three times; then it shows Retry.
case!(flow_18b_killed_before_it_acted, old = false, |world| {
    launch_done(world).await?;
    let m1 = send(world, 0, false).await?;
    bring(world, &m1, Phase::Running).await?;
    let m2 = send(world, 1, false).await?;
    for retry in 1..=3 {
        kill_and_restart(world).await?;
        expect(
            world,
            attempt(world, &m1) == retry + 1,
            &format!("M1 to run again by itself (attempt {})", retry + 1),
        )?;
        expect(
            world,
            state(world, &m2) == Some(S::Waiting),
            "M2 to keep waiting behind M1",
        )?;
        bring(world, &m1, Phase::Running).await?;
    }
    kill_and_restart(world).await?;
    expect(world, attempt(world, &m1) == 4, "no fourth automatic retry")?;
    expect(
        world,
        state(world, &m1) == Some(S::Interrupted),
        "M1 to end interrupted",
    )?;
    expect(world, world.last.messages[&m1].notice, "M1 to show Retry")?;
    bring(world, &m2, Phase::Ended).await?;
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
