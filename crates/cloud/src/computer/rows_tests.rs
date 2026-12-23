//! What the controller decides from rows.
use super::{legacy::Rows, *};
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

/// 2026-11-24 and 2026-12-21: an update that works at first, and a wake after
/// it that fails. Only a version that cannot start is replaced.
#[test]
fn a_failed_update_is_restored_for_the_same_reasons_only() {
    let mut rows = serving();
    configure(
        &mut rows,
        "runtimeRelease",
        json!({"sha256": NEWER, "previousSha256": RELEASE}),
    );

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
}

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
                    let read = rows.read(IDLE, NOW).record;
                    step(&read.desired, &read.observed, NOW);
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
