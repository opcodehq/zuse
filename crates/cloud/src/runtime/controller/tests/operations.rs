//! Whole operations under the controller, and who may act on a computer.
use super::{
    recording::{Lab, Story, Who},
    *,
};
use zuse_protocol::cloud_lifecycle::Action;

/// The controller takes every operation to the same end as the older code,
/// with the same calls to the machine, while the older workers try to take
/// part after each of its turns (see `Lab::work`).
async fn told(story: Story) {
    let lab = Lab::new(Who::Controller, true).await;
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

/// The kill switch in the middle of each operation: from then on only the
/// older code acts, and it finishes what the controller began.
#[tokio::test]
#[ignore = "requires isolated localhost PostgreSQL"]
async fn the_older_code_finishes_a_rebuild_after_the_kill_switch() {
    let lab = Lab::new(Who::Controller, true).await;
    lab.recreate().await;
    lab.work().await;
    let off = lab
        .w
        .controller
        .throw_switch(Switch::Off, clock, std::time::Duration::ZERO)
        .await;
    assert_eq!(off.unwrap(), (vec![], 1));
    *lab.who.lock().unwrap() = Who::Legacy;
    lab.finish_rebuild().await;
    assert_eq!(lab.hw.calls(), Story::Rebuild.calls());
    lab.close().await;
}
#[tokio::test]
#[ignore = "requires isolated localhost PostgreSQL"]
async fn the_controller_finishes_a_rebuild_the_older_code_began() {
    let lab = Lab::new(Who::Legacy, true).await;
    lab.recreate().await;
    lab.work().await;
    lab.w.mode(Mode::Controller).await;
    *lab.who.lock().unwrap() = Who::Controller;
    lab.finish_rebuild().await;
    assert_eq!(lab.hw.calls(), Story::Rebuild.calls());
    lab.close().await;
}

/// A supervisor that does not announce the contract: whatever the rollout
/// asks for, the older code drives the computer through a whole life.
#[tokio::test]
#[ignore = "requires isolated localhost PostgreSQL"]
async fn a_computer_with_an_older_supervisor_is_driven_by_the_older_code() {
    let lab = Lab::new(Who::Legacy, false).await;
    lab.w.mode(Mode::Controller).await;
    assert!(lab.w.row().await["request_config"][MARKER].is_null());
    Story::FailedUpdate.tell(&lab).await;
    assert_eq!(lab.hw.calls(), Story::FailedUpdate.calls());
    lab.close().await;
}

/// It announced the contract, and what serves now does not: an older runtime
/// came back with a rebuild. The next look at the rollout gives it back.
#[tokio::test]
#[ignore = "requires isolated localhost PostgreSQL"]
async fn a_computer_whose_supervisor_became_older_goes_back() {
    let lab = Lab::new(Who::Controller, true).await;
    lab.sleep().await;
    // Until the new machine's runtime has said what it is, nothing changes.
    for prepared in [
        "request_config-'rustStorageEnrollment'",
        "jsonb_set(request_config,'{rustStorageEnrollment}','{\"phase\":\"prepared\"}')",
    ] {
        lab.w
            .run("CREATE TABLE kept AS SELECT request_config FROM api_cloud_workspaces")
            .await;
        lab.w
            .run(&format!(
                "UPDATE api_cloud_workspaces SET request_config={prepared}"
            ))
            .await;
        let moved = lab.w.controller.apply_rollout(clock()).await;
        assert_eq!(moved.unwrap().moved, 0, "{prepared}");
        lab.w.run("UPDATE api_cloud_workspaces SET request_config=(SELECT request_config FROM kept); DROP TABLE kept").await;
    }
    lab.w.run("UPDATE api_cloud_workspaces SET request_config=jsonb_set(request_config,'{rustStorageEnrollment,capabilities}',(request_config#>'{rustStorageEnrollment,capabilities}')-'rust-computer-controller-v1')").await;
    let moved = lab.w.controller.apply_rollout(clock()).await;
    assert_eq!(moved.unwrap().moved, 1);
    assert!(lab.w.row().await["request_config"][MARKER].is_null());
    *lab.who.lock().unwrap() = Who::Legacy;
    lab.message("again").await;
    lab.wake().await;
    lab.close().await;
}

/// The record says `controller`, and the workspace has no marker: the older
/// code is not kept away, so the controller has to keep away itself.
#[tokio::test]
#[ignore = "requires isolated localhost PostgreSQL"]
async fn a_record_alone_does_not_let_the_controller_act() {
    let lab = Lab::new(Who::Legacy, false).await;
    lab.sleep().await;
    lab.w.mode(Mode::Controller).await;
    lab.w
        .run("UPDATE zuse_rust_computers SET mode='controller'")
        .await;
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
    let lab = Lab::new(Who::Legacy, false).await;
    lab.recreate().await;
    lab.until("told to stop", |row| {
        row["request_config"]["rustLifecycleOperation"]["phase"] == "quiescing"
    })
    .await;
    lab.guest_says(true).await;
    lab.until("asleep", |row| row["state"] == "paused").await;
    lab.w.mode(Mode::Controller).await;
    lab.w
        .run("UPDATE zuse_rust_computers SET mode='controller'")
        .await;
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
    let lab = Lab::new(Who::Legacy, false).await;
    lab.sleep().await;
    lab.w
        .runtime
        .lifecycle_action("ws-bob", &bob(), Action::Archive, None, clock())
        .await
        .unwrap();
    lab.pass(25 * HOUR).await;
    lab.w.mode(Mode::Controller).await;
    lab.w
        .run("UPDATE zuse_rust_computers SET mode='controller'")
        .await;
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

/// The older code tried a start until it gave up. Taken over then, the
/// computer stays asleep: the tries were made. A new message is a new wish.
#[tokio::test]
#[ignore = "requires isolated localhost PostgreSQL"]
async fn what_the_older_code_gave_up_on_stays_given_up() {
    let lab = Lab::new(Who::Legacy, true).await;
    Story::NeverStarts.tell(&lab).await;
    let calls = lab.hw.calls();
    lab.w.mode(Mode::Controller).await;
    *lab.who.lock().unwrap() = Who::Controller;
    lab.rest().await;
    assert_eq!(lab.hw.calls(), calls, "tried again by itself");
    *lab.hw.broken.lock().unwrap() = None;
    lab.message("once more").await;
    lab.wake().await;
    lab.close().await;
}

/// A backup that stopped for a person: the machine is kept, nothing is asked
/// of it again and again, and it does not cost anything meanwhile.
#[tokio::test]
#[ignore = "requires isolated localhost PostgreSQL"]
async fn a_backup_that_stopped_is_left_for_a_person() {
    let lab = Lab::new(Who::Controller, true).await;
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
