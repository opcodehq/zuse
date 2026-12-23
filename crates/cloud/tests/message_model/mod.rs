//! Model test of the message path (SIMPLE-PLAN.md 5a).
//!
//! Real PostgreSQL and the server's real accept, transitions, retry, wake
//! and file release, driven one step at a time by a seeded scheduler over
//! two clients, two servers, one computer, a lifecycle stub and an object
//! store stub, on a fake clock. After every step the reference model checks
//! the database against the plan's invariants; at rest it checks the rest.
//!
//! ```text
//!  clients (outbox) ──requests──▶ servers ──▶ PostgreSQL ◀── computer
//!        ▲                │                        ▲             │
//!        └────replies─────┘       lifecycle stub ──┘   reports ──┘
//!                 one scheduler, one seed, one clock
//! ```
//!
//! Run: `cargo test -p zuse-cloud --lib message_model -- --ignored`.
//! Replay one seed: `ZUSE_MODEL_SEED=<n>` (same command). More seeds per
//! shard: `ZUSE_MODEL_SEEDS=<n>`.
//!
//! Written by the integrator, not by the authors of the code under test.
//! Where the code and the plan disagree the plan wins: see `gaps.rs`.
use super::*;
use zuse_protocol::cloud_task_commands as wire;

mod cases;
mod client;
mod computer;
mod db;
mod gaps;
mod invariants;
mod lifecycle;
mod model;
mod objects;
mod rng;
mod server;
mod world;

use world::World;

/// Random steps before a run settles.
const STEPS: usize = 140;
const SHARDS: u64 = 10;

fn asked_seed() -> Option<u64> {
    std::env::var("ZUSE_MODEL_SEED")
        .ok()
        .map(|seed| seed.parse().expect("ZUSE_MODEL_SEED is a number"))
}

/// Every fifth seed runs an old runtime: no `acted`, no message lifecycle.
fn old_runtime(seed: u64) -> bool {
    seed % 5 == 4
}

/// One seed of every shard's fifty starts from a history of 200 finished
/// messages (I9: every record stays reachable).
fn long_history(seed: u64) -> bool {
    (seed / SHARDS) % 50 == 37
}

/// One seed, start to rest. The error is the full report.
async fn run(db: &db::Db, seed: u64) -> Result<usize, String> {
    let mut world = World::new(db, seed, old_runtime(seed)).await;
    let outcome = async {
        if long_history(seed) {
            world.history(200).await?;
        }
        for _ in 0..STEPS {
            let step = world.choose();
            world.step(step).await?;
        }
        world.settle().await?;
        invariants::at_rest(&world).await
    }
    .await;
    match outcome {
        Ok(()) => Ok(world.steps),
        Err(violation) => Err(format!(
            "{}{}",
            world.report(&violation),
            world.facts().await
        )),
    }
}

async fn shard(index: u64) {
    if asked_seed().is_some() {
        return;
    }
    let per_shard: u64 = std::env::var("ZUSE_MODEL_SEEDS").ok().map_or(50, |count| {
        count.parse().expect("ZUSE_MODEL_SEEDS is a number")
    });
    let db = db::Db::open(&format!("shard{index}")).await;
    let mut failures = vec![];
    let mut steps = 0;
    for n in 0..per_shard {
        let seed = n * SHARDS + index;
        match run(&db, seed).await {
            Ok(taken) => steps += taken,
            Err(report) => failures.push((seed, report)),
        }
    }
    db.close().await;
    if let Some((_, report)) = failures.first() {
        let seeds: Vec<u64> = failures.iter().map(|(seed, _)| *seed).collect();
        panic!(
            "{report}\n{} of {per_shard} seeds of shard {index} failed: {seeds:?}",
            failures.len()
        );
    }
    println!("message model shard {index}: {per_shard} seeds, {steps} steps");
}

macro_rules! shards {
    ($($name:ident = $index:expr),*) => {$(
        #[tokio::test]
        #[ignore = "requires explicit isolated localhost PostgreSQL"]
        async fn $name() {
            shard($index).await;
        }
    )*};
}
shards!(
    seeds_0 = 0,
    seeds_1 = 1,
    seeds_2 = 2,
    seeds_3 = 3,
    seeds_4 = 4,
    seeds_5 = 5,
    seeds_6 = 6,
    seeds_7 = 7,
    seeds_8 = 8,
    seeds_9 = 9
);

/// `ZUSE_MODEL_SEED=<n>`: that seed alone, with its whole trace printed.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn replay() {
    let Some(seed) = asked_seed() else { return };
    let db = db::Db::open("replay").await;
    let mut world = World::new(&db, seed, old_runtime(seed)).await;
    let outcome = async {
        for _ in 0..STEPS {
            let step = world.choose();
            world.step(step).await?;
        }
        world.settle().await?;
        invariants::at_rest(&world).await
    }
    .await;
    println!(
        "{}",
        world.report(outcome.as_ref().err().map_or("passed", String::as_str))
    );
    db.close().await;
    assert!(outcome.is_ok(), "seed {seed} failed");
}

/// The same seed twice gives the same trace, line for line.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_seed_replays_exactly() {
    if asked_seed().is_some() {
        return;
    }
    let db = db::Db::open("determinism").await;
    for seed in [3, 4] {
        let mut traces = vec![];
        for _ in 0..2 {
            let mut world = World::new(&db, seed, old_runtime(seed)).await;
            let mut outcome = Ok(());
            for _ in 0..STEPS {
                let step = world.choose();
                outcome = world.step(step).await;
                if outcome.is_err() {
                    break;
                }
            }
            world.trace.push(format!("{outcome:?}"));
            traces.push(world.trace);
        }
        let differs = traces[0].iter().zip(&traces[1]).position(|(a, b)| a != b);
        if let Some(line) = differs {
            panic!(
                "seed {seed} did not replay; first difference at line {line}:\n  {}\n  {}",
                traces[0][line], traces[1][line]
            );
        }
        assert_eq!(traces[0].len(), traces[1].len(), "seed {seed}");
    }
    db.close().await;
}

/// The model signs off only on the plan. While `gaps::OPEN` lists a rule the
/// server has not built, this fails and says which.
#[test]
fn no_plan_gap_remains() {
    assert!(
        gaps::OPEN.is_empty(),
        "the model still follows the code instead of the plan for: {:?}",
        gaps::OPEN
    );
}
