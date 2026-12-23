//! Whole operations under the controller, and who may act on a computer.
use super::{
    recording::{Lab, Story},
    *,
};
use zuse_protocol::cloud_lifecycle::Action;

/// The controller takes every operation to the same end as the older code,
/// with the same calls to the machine, while the other workers try to take
/// part after each of its turns (see `Lab::work`).
async fn told(story: Story) {
    let lab = Lab::new().await;
    story.tell(&lab).await;
    let mut calls = lab.hw.calls();
    if story == Story::NeverStarts {
        calls.dedup();
    }
    assert_eq!(calls, story.calls(), "{:#}", lab.w.why().await);
    lab.close().await;
}
macro_rules! told {
    ($($name:ident: $story:ident,)*) => {$(
        #[tokio::test]
        #[ignore = "requires isolated localhost PostgreSQL"]
        async fn $name() {
            told(Story::$story).await;
        }
    )*};
}
told! {
    a_sleep_and_a_wake_end_as_they_did: SleepAndWake,
    a_message_during_a_sleep_ends_as_it_did: MessageDuringSleep,
    an_update_ends_as_it_did: Update,
    a_failed_update_ends_as_it_did: FailedUpdate,
    an_unconfirmed_start_ends_as_it_did: UnconfirmedStart,
    a_computer_that_never_starts_ends_as_it_did: NeverStarts,
    a_repair_ends_as_it_did: Repair,
    a_rebuild_ends_as_it_did: Rebuild,
    an_archive_ends_as_it_did: Archive,
    a_delete_ends_as_it_did: Delete,
}

const UNMARKED: &str =
    "UPDATE api_cloud_workspaces SET request_config=request_config-'rustComputerController'";
/// The workspace has no marker: the other workers are not kept away, so the
/// controller has to keep away itself.
#[tokio::test]
#[ignore = "requires isolated localhost PostgreSQL"]
async fn a_record_alone_does_not_let_the_controller_act() {
    let lab = Lab::new().await;
    lab.sleep().await;
    lab.w.run(UNMARKED).await;
    lab.message("again").await;
    let before = lab.everything().await;
    for _ in 0..3 {
        lab.controller_turn().await;
    }
    assert_eq!(lab.everything().await, before, "two act on this computer");
    lab.close().await;
}

/// The same in the middle of a rebuild, whose steps are not jobs.
#[tokio::test]
#[ignore = "requires isolated localhost PostgreSQL"]
async fn a_record_alone_does_not_let_the_controller_go_on_with_a_rebuild() {
    let lab = Lab::new().await;
    lab.recreate().await;
    lab.until("told to stop", |row| {
        row["request_config"]["rustLifecycleOperation"]["phase"] == "quiescing"
    })
    .await;
    lab.guest_says(true).await;
    lab.until("asleep", |row| row["state"] == "paused").await;
    lab.w.run(UNMARKED).await;
    let before = lab.everything().await;
    for _ in 0..4 {
        lab.controller_turn().await;
    }
    // The marker went away after the turn was decided on.
    let id: String = sqlx::query_scalar("SELECT operation_id FROM zuse_rust_computer_recreations")
        .fetch_one(&lab.w.pool)
        .await
        .unwrap();
    let late = lab.w.runtime.recreation_step(&id, clock(), true).await;
    late.unwrap();
    assert_eq!(lab.everything().await, before, "two act on this computer");
    lab.close().await;
}

/// The same for a backup, which begins without an operation.
#[tokio::test]
#[ignore = "requires isolated localhost PostgreSQL"]
async fn a_record_alone_does_not_let_the_controller_begin_a_backup() {
    let lab = Lab::new().await;
    lab.sleep().await;
    lab.w
        .runtime
        .lifecycle_action("ws-bob", &bob(), Action::Archive, None, clock())
        .await
        .unwrap();
    lab.pass(25 * HOUR).await;
    lab.w.run(UNMARKED).await;
    let before = lab.everything().await;
    for _ in 0..4 {
        lab.controller_turn().await;
    }
    let late = lab
        .w
        .runtime
        .begin_recovery_by("ws-bob", clock(), true)
        .await;
    assert!(late.unwrap().is_none());
    assert_eq!(lab.everything().await, before, "two act on this computer");
    lab.close().await;
}

/// A backup that stopped for a person: the machine is kept, nothing is asked
/// of it again and again, and it does not cost anything meanwhile.
#[tokio::test]
#[ignore = "requires isolated localhost PostgreSQL"]
async fn a_backup_that_stopped_is_left_for_a_person() {
    let lab = Lab::new().await;
    lab.sleep().await;
    lab.w
        .runtime
        .lifecycle_action("ws-bob", &bob(), Action::Archive, None, clock())
        .await
        .unwrap();
    lab.pass(25 * HOUR).await;
    lab.until("being backed up", |_| lab.hw.times("capture") == 1)
        .await;
    lab.w.run("UPDATE zuse_rust_jobs SET state='failed',last_error_code='archive-capture-failed',lease_token=NULL,lease_expires_at=NULL WHERE kind='workspace-recovery'").await;
    lab.hw.sleep("machine-bob").await.unwrap();
    let before = lab.hw.calls();
    let mut turns = 0;
    lab.w.run("UPDATE zuse_rust_computers SET due_at=0").await;
    while turns < 20
        && lab
            .w
            .runtime
            .controller_once(&lab.w.controller, &lab.hw, clock)
            .await
            .unwrap()
    {
        turns += 1;
    }
    assert_eq!(lab.hw.calls(), before);
    assert!(lab.hw.state("machine-bob").is_some(), "its files are gone");
    assert!(
        turns < 20,
        "it looks without a pause: {:#}",
        lab.w.why().await
    );
    lab.close().await;
}
