//! Shadow mode: sequences of rows as the older code writes them, and what
//! the controller would have done at each one.
use super::{
    legacy::{Doing, Rows, Verdict, compare},
    store_tests::Fixture,
    *,
};
use serde_json::{Value, json};

const NOW: Millis = 1_766_400_000_000;
const MINUTE: Millis = 60_000;
const IDLE: Millis = 10 * MINUTE;
const RELEASE: &str = "0101010101010101010101010101010101010101010101010101010101010101";
const NEWER: &str = "0202020202020202020202020202020202020202020202020202020202020202";

/// A computer that works, with a message a minute ago.
fn serving() -> Rows {
    Rows {
        workspace: json!({
            "workspace_id": "one", "account_id": "somebody", "revision": 7,
            "state": "ready", "desired_state": "ready", "status_code": "ready",
            "runtime_state": "online", "provider_sandbox_id": "machine-1",
            "managed_release_id": "base-1", "last_activity_at": NOW - MINUTE, "created_at": NOW - 600 * MINUTE,
            "request_config": {
                "runtimeGeneration": 3,
                "runtimeCredentialExpiresAtMs": NOW + 10 * MINUTE,
                "runtimeRelease": {"sha256": RELEASE},
                "rustStorageEnrollment": {"capabilities": []},
                "rustMemorySleepVersion": 1
            }
        }),
        jobs: json!([]),
        ..Rows::default()
    }
}
fn set(rows: &mut Rows, fields: Value) {
    for (field, value) in fields.as_object().unwrap() {
        rows.workspace[field] = value.clone();
    }
}
fn configure(rows: &mut Rows, field: &str, value: Value) {
    rows.workspace["request_config"][field] = value;
}
fn operation(rows: &mut Rows, id: &str, command: &str, action: &str, phase: &str, at: Millis) {
    rows.operation = json!({"operation_id": id, "command_id": command, "action": action, "phase": phase, "created_at": at});
}
fn beside(rows: &Rows, now: Millis) -> (Doing, Doing, Verdict, Because) {
    let reading = rows.read(IDLE, now);
    let decision = step(&reading.record.desired, &reading.record.observed, now);
    let (would, verdict) = compare(&reading, &decision);
    (reading.doing, would, verdict, decision.because)
}
#[track_caller]
fn agrees(rows: &Rows, now: Millis, doing: Doing) {
    let (legacy, would, verdict, because) = beside(rows, now);
    assert_eq!(
        (legacy, would, verdict),
        (doing, doing, Verdict::Same),
        "{because:?}"
    );
}

#[test]
fn an_idle_sleep_and_the_wake_after_it_are_decided_the_same_way() {
    let mut rows = serving();
    agrees(&rows, NOW, Doing::Nothing);
    // Its idle time comes; the older code calls that a pause.
    let idle = NOW - MINUTE + IDLE;
    operation(&mut rows, "p", "idle:3:0", "pause", "quiescing", idle);
    set(
        &mut rows,
        json!({"state": "pausing", "desired_state": "paused", "status_code": "pause-quiescing"}),
    );
    agrees(&rows, idle, Doing::Sleeping);
    // Before that time the same pause is a difference.
    assert_eq!(beside(&rows, idle - MINUTE).2, Verdict::Different);
    configure(
        &mut rows,
        "rustMemoryParked",
        json!({"version": 1, "operationId": "p"}),
    );
    set(&mut rows, json!({"runtime_state": "offline"}));
    for phase in ["quiesced", "pausing"] {
        rows.operation["phase"] = json!(phase);
        agrees(&rows, idle + 1, Doing::Sleeping);
    }
    rows.operation["phase"] = json!("paused");
    set(
        &mut rows,
        json!({"state": "paused", "status_code": "paused"}),
    );
    agrees(&rows, idle + MINUTE, Doing::Nothing);

    // A message.
    let sent = idle + 60 * MINUTE;
    operation(&mut rows, "r", "message", "resume", "waking", sent);
    set(
        &mut rows,
        json!({"state": "provisioning", "desired_state": "ready", "last_activity_at": sent}),
    );
    rows.commands = json!({"queuedAt": sent, "lastAt": sent});
    agrees(&rows, sent, Doing::Waking);
    rows.operation["phase"] = json!("launching");
    agrees(&rows, sent + 2_000, Doing::Starting);
    rows.operation["phase"] = json!("ready");
    rows.workspace["request_config"]
        .as_object_mut()
        .unwrap()
        .remove("rustMemoryParked");
    configure(
        &mut rows,
        "runtimeCredentialExpiresAtMs",
        json!(sent + 30 * MINUTE),
    );
    set(
        &mut rows,
        json!({"state": "ready", "runtime_state": "online", "status_code": "ready"}),
    );
    agrees(&rows, sent + 4_000, Doing::Nothing);
}

#[test]
fn a_pause_by_hand_an_archive_and_a_delete_are_somebodys_wish() {
    for (desired, action) in [("paused", "pause"), ("archived", "archive")] {
        let mut rows = serving();
        operation(&mut rows, "p", "by-hand", action, "quiescing", NOW);
        set(
            &mut rows,
            json!({"state": "pausing", "desired_state": desired}),
        );
        // At once, however recent the last message is.
        agrees(&rows, NOW, Doing::Sleeping);
    }
    let mut rows = serving();
    set(
        &mut rows,
        json!({"state": "deleting", "desired_state": "deleted"}),
    );
    agrees(&rows, NOW, Doing::Removing);
    set(
        &mut rows,
        json!({"state": "deleted", "provider_sandbox_id": null}),
    );
    agrees(&rows, NOW, Doing::Nothing);
}

#[test]
fn a_swap_during_a_turn_is_a_difference_and_a_quiet_one_is_not() {
    let mut rows = serving();
    rows.swapping = Some(NEWER.into());
    agrees(&rows, NOW, Doing::Updating);
    rows.commands =
        json!({"workingFrom": NOW - 1_000, "workingAt": NOW - 1_000, "lastAt": NOW - 1_000});
    let (legacy, would, verdict, _) = beside(&rows, NOW);
    assert_eq!(
        (legacy, would, verdict),
        (Doing::Updating, Doing::Nothing, Verdict::Different)
    );
}

#[test]
fn a_message_during_a_sleep_and_a_start_that_never_ends_are_expected_to_differ() {
    let mut rows = serving();
    operation(&mut rows, "p", "idle:3:0", "pause", "pausing", NOW - 1_000);
    set(
        &mut rows,
        json!({"state": "pausing", "desired_state": "paused", "runtime_state": "offline"}),
    );
    configure(
        &mut rows,
        "rustWakeAfterPause",
        json!({"pauseOperationId": "p"}),
    );
    rows.commands = json!({"queuedAt": NOW, "lastAt": NOW});
    assert_eq!(beside(&rows, NOW).2, Verdict::Expected);

    let mut rows = serving();
    operation(&mut rows, "r", "message", "resume", "launching", NOW);
    set(
        &mut rows,
        json!({"state": "provisioning", "runtime_state": "offline"}),
    );
    rows.jobs = json!([{"kind": "workspace-lifecycle", "state": "pending", "attempts": 4,
        "error": "cloud_retained_provider_failed", "createdAt": NOW, "updatedAt": NOW + MINUTE}]);
    agrees(&rows, NOW + 2 * MINUTE, Doing::Starting);
    rows.jobs[0]["updatedAt"] = json!(NOW + 11 * MINUTE);
    let (_, would, verdict, _) = beside(&rows, NOW + 12 * MINUTE);
    assert_eq!((would, verdict), (Doing::Sleeping, Verdict::Expected));
}

#[test]
fn a_rebuild_is_one_thing_through_all_its_phases() {
    let mut rows = serving();
    configure(
        &mut rows,
        "rustRecreation",
        json!({"operationId": "x", "phase": "quiescing", "targetReleaseId": "base-2"}),
    );
    set(
        &mut rows,
        json!({"state": "pausing", "desired_state": "paused"}),
    );
    agrees(&rows, NOW, Doing::Rebuilding);
    set(
        &mut rows,
        json!({"state": "paused", "runtime_state": "offline"}),
    );
    rows.workspace["request_config"]["rustRecreation"]["phase"] = json!("capturing");
    agrees(&rows, NOW + 120 * MINUTE, Doing::Rebuilding);
    assert_eq!(rows.read(IDLE, NOW).reference, "x");
}

/// 2026-11-24 and 2026-12-21: an update that works at first, and a wake after
/// it that fails. Only a version that cannot start is replaced.
#[test]
fn a_failed_update_is_restored_for_the_same_reasons_only() {
    let mut rows = serving();
    // The swap, and the new version serving.
    rows.swapping = Some(NEWER.into());
    agrees(&rows, NOW, Doing::Updating);
    rows.swapping = None;
    configure(
        &mut rows,
        "runtimeRelease",
        json!({"sha256": NEWER, "previousSha256": RELEASE}),
    );
    agrees(&rows, NOW + 1_000, Doing::Nothing);

    // It slept; a message wakes it, and its start fails.
    let sent = NOW + 60 * MINUTE;
    operation(&mut rows, "r", "message", "resume", "launching", sent);
    set(
        &mut rows,
        json!({"state": "provisioning", "runtime_state": "offline", "last_activity_at": sent}),
    );
    rows.commands = json!({"queuedAt": sent, "lastAt": sent});
    let step_after = |rows: &mut Rows, code: &str| {
        rows.jobs = json!([{"kind": "workspace-lifecycle", "state": "pending", "attempts": 1,
            "error": code, "createdAt": sent, "updatedAt": sent + 1_000}]);
        let now = sent + 10_000;
        agrees(rows, now, Doing::Starting);
        let reading = rows.read(IDLE, now);
        step(&reading.record.desired, &reading.record.observed, now).step
    };
    let restore = Some(Step::Restore {
        to: Sha256::try_from(RELEASE.to_owned()).unwrap(),
    });
    for code in ["launcher_harness_release_refused", "launcher_exit_126"] {
        assert_eq!(step_after(&mut rows, code), restore, "{code}");
    }
    for code in [
        "runtime_supervisor_resume_unconfirmed",
        "launcher_exit_137",
        "cloud_retained_provider_failed",
        "a_code_from_the_future",
    ] {
        assert!(
            matches!(step_after(&mut rows, code), Some(Step::Start { .. })),
            "{code}"
        );
    }
    // The previous version is back and serves: nothing is left to do.
    configure(&mut rows, "runtimeRelease", json!({"sha256": RELEASE}));
    configure(
        &mut rows,
        "runtimeCredentialExpiresAtMs",
        json!(sent + 30 * MINUTE),
    );
    rows.operation["phase"] = json!("ready");
    rows.jobs = json!([]);
    set(
        &mut rows,
        json!({"state": "ready", "runtime_state": "online"}),
    );
    agrees(&rows, sent + MINUTE, Doing::Nothing);
}

/// Whatever the rows say, reading them neither panics nor invents work.
/// Giving up on a wake is no reason not to archive; giving up on the archive
/// is final until somebody asks again.
#[test]
fn an_archive_given_up_on_is_not_tried_for_ever() {
    use super::takeover::{Hand, decide, remembered};
    use zuse_protocol::computer_control::Cause;
    let mut rows = serving();
    set(
        &mut rows,
        json!({"state": "archived", "desired_state": "archived", "runtime_state": "offline", "machine_delete_due_at": NOW - 1}),
    );
    let gave_up = Observed {
        failure: Some(super::record::Failure {
            cause: Cause::ProviderUnavailable,
            count: 5,
            first_at: NOW - 60 * MINUTE,
            at: NOW - 30 * MINUTE,
            repaired: false,
            given_up: true,
        }),
        ..Observed::default()
    };
    let hand = |wanted, before: &Observed| {
        let mut reading = rows.read(IDLE, NOW);
        remembered(&mut reading, wanted, before, NOW);
        let (_, hand) = decide(&mut reading, 1, NOW);
        (hand, reading.record.desired.presence)
    };
    assert_eq!(
        hand(Presence::Asleep, &gave_up),
        (Hand::Capture, Presence::Archived)
    );
    assert_eq!(
        hand(Presence::Archived, &gave_up),
        (Hand::Rest, Presence::Archived)
    );
    // The turn that gives up does not make the next one see a new wish.
    let mut last_try = gave_up;
    last_try.failure.as_mut().unwrap().given_up = false;
    assert_eq!(hand(Presence::Archived, &last_try).1, Presence::Archived);
}

#[test]
fn any_row_can_be_read() {
    for state in [
        "queued",
        "provisioning",
        "setup",
        "ready",
        "pausing",
        "paused",
        "archiving",
        "archived",
        "deleting",
        "deleted",
        "failed",
        "a-new-state",
    ] {
        for desired in ["ready", "paused", "archived", "deleted", "?"] {
            for phase in [
                "quiescing",
                "pausing",
                "paused",
                "waking",
                "launching",
                "ready",
                "?",
            ] {
                for action in ["pause", "resume", "archive"] {
                    let mut rows = serving();
                    operation(&mut rows, "o", "c", action, phase, NOW);
                    set(&mut rows, json!({"state": state, "desired_state": desired}));
                    beside(&rows, NOW);
                }
            }
        }
    }
    let empty = Rows::default().read(IDLE, NOW);
    assert_eq!(
        empty.record.observed.machine.unwrap().value,
        Machine::Absent
    );
}

#[test]
fn the_switch_only_takes_away_and_never_guesses() {
    assert_eq!(Switch::parse(None).unwrap(), Switch::On);
    assert_eq!(Switch::parse(Some("shadow")).unwrap(), Switch::Shadow);
    assert_eq!(Switch::parse(Some("off")).unwrap(), Switch::Off);
    assert!(Switch::parse(Some("false")).is_err());
}

#[tokio::test]
#[ignore = "requires isolated localhost PostgreSQL"]
async fn the_narrowest_scope_and_the_switch_choose_the_mode() {
    let f = Fixture::with_older_tables().await;
    for (id, account) in [
        ("a", "somebody"),
        ("b", "team"),
        ("c", "team"),
        ("d", "else"),
    ] {
        f.workspace(id, account).await;
    }
    let controller = Controller::new(f.pool.clone());
    let modes = async || -> Vec<(String, String)> {
        sqlx::query_as("SELECT workspace_id,mode FROM zuse_rust_computers ORDER BY workspace_id")
            .fetch_all(&f.pool)
            .await
            .unwrap()
    };
    controller.apply_rollout(Switch::On, NOW).await.unwrap();
    assert!(modes().await.is_empty(), "nobody asked");
    let set = async |scope: Scope, mode| controller.set_mode(&scope, mode, NOW).await.unwrap();
    set(Scope::Account("team".into()), Some(Mode::Shadow)).await;
    set(Scope::Workspace("c".into()), Some(Mode::Legacy)).await;
    assert_eq!(controller.apply_rollout(Switch::On, NOW).await.unwrap(), 1);
    assert_eq!(modes().await, [("b".into(), "shadow".into())]);
    set(Scope::All, Some(Mode::Shadow)).await;
    set(Scope::Workspace("c".into()), None).await;
    assert_eq!(controller.apply_rollout(Switch::On, NOW).await.unwrap(), 3);
    assert_eq!(controller.apply_rollout(Switch::On, NOW).await.unwrap(), 0);
    controller.apply_rollout(Switch::Off, NOW).await.unwrap();
    assert!(modes().await.iter().all(|(_, mode)| mode == "legacy"));
    assert_eq!(controller.shadow_once(NOW + 1).await.unwrap(), None);
    f.close().await;
}

#[tokio::test]
#[ignore = "requires isolated localhost PostgreSQL"]
async fn differences_are_stored_once_per_operation_and_nothing_else_is_written() {
    let f = Fixture::with_older_tables().await;
    f.workspace("one", "somebody").await;
    let controller = Controller::new(f.pool.clone()).with_idle(IDLE);
    controller
        .set_mode(&Scope::All, Some(Mode::Shadow), NOW)
        .await
        .unwrap();
    controller.apply_rollout(Switch::On, NOW).await.unwrap();
    let before = f.older_rows().await;
    let first = controller.shadow_once(NOW).await.unwrap().unwrap();
    assert_eq!(first.decision.because, Because::Met);
    // Not due again until its idle time, or until its workspace changes.
    assert_eq!(controller.shadow_once(NOW + 1_000).await.unwrap(), None);
    assert_eq!(f.older_rows().await, before);

    // The older code pauses it for being idle, a minute after a message.
    f.run(&format!("INSERT INTO zuse_rust_lifecycle_operations(operation_id,workspace_id,command_id,generation,source_machine_id,storage_incarnation_id,action,phase,created_at,updated_at) VALUES('p','one','idle:3:0',3,'machine-1','disk','pause','quiescing',{NOW},{NOW}); UPDATE api_cloud_workspaces SET state='pausing',desired_state='paused',revision=revision+1,request_config=request_config||'{{\"rustLifecycleOperation\":{{\"id\":\"p\",\"action\":\"pause\",\"phase\":\"quiescing\"}}}}'")).await.unwrap();
    let before = f.older_rows().await;
    for look in 1..=3 {
        let now = NOW + look * 10_000;
        controller.apply_rollout(Switch::On, now).await.unwrap();
        f.run(&format!("UPDATE zuse_rust_computers SET due_at={now}"))
            .await
            .unwrap();
        assert!(controller.shadow_once(now).await.unwrap().is_some());
    }
    assert_eq!(
        f.older_rows().await,
        before,
        "shadow wrote to the older tables"
    );
    let report = controller.report(NOW).await.unwrap();
    assert_eq!(
        (report.operations, report.agreed, report.computers),
        (2, 1, 1)
    );
    let [difference] = &report.differences[..] else {
        panic!("{report:?}")
    };
    assert_eq!(
        (
            difference.legacy.as_str(),
            difference.controller.as_str(),
            difference.operations,
            difference.longest_ms,
            difference.example_reference.as_str()
        ),
        ("sleeping", "nothing", 1, 20_000, "p")
    );
    controller
        .forget_old(NOW + 40 * 24 * 60 * MINUTE)
        .await
        .unwrap();
    assert_eq!(controller.report(0).await.unwrap().operations, 0);
    f.close().await;
}
