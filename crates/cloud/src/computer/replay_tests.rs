//! Replays what the older code did, from its own rows: at each recorded
//! change the controller reads them and decides.
//!
//! `replay/*.json` were recorded from the older workers themselves, before
//! they were removed; nothing in them is written by hand.
use super::{
    legacy::{Doing, Rows, meaning},
    takeover::{Hand, decide, remembered},
    *,
};
use serde_json::Value;

/// The idle time the server uses, with the time it lets writes gather.
const IDLE: Millis = 10 * 60_000 + 15_000;

/// Applies a JSON merge patch (RFC 7396).
fn merge(rows: &mut Value, patch: &Value) {
    let Value::Object(patch) = patch else {
        *rows = patch.clone();
        return;
    };
    if !rows.is_object() {
        *rows = Value::Object(Default::default());
    }
    let fields = rows.as_object_mut().unwrap();
    for (key, value) in patch {
        if value.is_null() {
            fields.remove(key);
        } else {
            merge(fields.entry(key.clone()).or_insert(Value::Null), value);
        }
    }
}

/// One look at the computer: the operation it was in, what is decided, and
/// what is done with that operation.
#[derive(Clone, Debug, PartialEq)]
struct Look {
    doing: Doing,
    would: Doing,
    hand: Hand,
    /// The same without a memory: it takes the computer over right here.
    joining: Hand,
}
fn replay(text: &str) -> Vec<Look> {
    let recording: Value = serde_json::from_str(text).unwrap();
    let start = recording["start"].as_i64().unwrap();
    let mut json = recording["rows"].clone();
    let mut looks = vec![];
    let mut memory = (Presence::Asleep, Observed::default());
    let steps = recording["steps"].as_array().unwrap();
    for step_at in 0..=steps.len() {
        let mut now = start;
        if step_at > 0 {
            let step = &steps[step_at - 1];
            merge(&mut json, &step["change"]);
            now += step["at"].as_i64().unwrap();
        }
        let rows = Rows {
            workspace: json["workspace"].clone(),
            operation: json["operation"].clone(),
            jobs: json["jobs"].clone(),
            commands: json["commands"].clone(),
            launch_at: json["launchAt"].as_i64(),
            swapping: json["swapping"].as_str().map(str::to_owned),
        };
        // What is decided without a memory.
        let mut reading = rows.read(IDLE, now);
        let alone = step(&reading.record.desired, &reading.record.observed, now);
        let would = meaning(&alone);
        let mut first = reading.clone();
        let nothing = Observed::default();
        remembered(&mut first, Presence::Asleep, &nothing, now);
        let (_, joining) = decide(&mut first, 1, now);
        // In its place it remembers its last turn.
        remembered(&mut reading, memory.0, &memory.1, now);
        let (_, hand) = decide(&mut reading, 1, now);
        memory = (reading.record.desired.presence, reading.record.observed);
        let look = Look {
            doing: reading.doing,
            would,
            hand,
            joining,
        };
        if looks.last() != Some(&look) {
            looks.push(look);
        }
    }
    looks
}
fn word(doing: Doing) -> String {
    format!("{doing:?}").to_lowercase()
}
fn show(looks: &[Look]) -> Vec<String> {
    looks
        .iter()
        .map(|l| {
            let (doing, would) = (word(l.doing), word(l.would));
            format!("{doing} | {would} | {:?}", l.hand)
        })
        .collect()
}
macro_rules! replays {
    ($($name:ident: $file:literal => [$($look:literal),* $(,)?],)*) => {
        const RECORDINGS: &[(&str, &str)] = &[$(($file, include_str!(concat!("replay/", $file, ".json")))),*];
        $(
        #[test]
        fn $name() {
            let looks = replay(include_str!(concat!("replay/", $file, ".json")));
            let expected: Vec<&str> = vec![$($look),*];
            assert_eq!(show(&looks), expected, "{:#?}", show(&looks));
            let last = looks.last().unwrap();
            assert_eq!((last.doing, last.hand), (Doing::Nothing, Hand::Rest));
        }
    )*};
}
// Each line is `operation | decision | hand`, once per change of
// it. The sources are in `crates/cloud/src/runtime/`.
replays! {
    // Sleep: lifecycle/idle.rs:98 `idle_sleep_once`, :225
    // `admit_credit_or_idle_sleep`, lifecycle/worker.rs:301 `lifecycle_step`.
    // Wake: lifecycle/task_wake.rs:14 `task_command_wake_tx`, :102
    // `start_task_wake_tx`; acknowledged at lifecycle.rs:634.
    a_sleep_and_a_wake: "sleep-and-wake" => [
        "nothing | nothing | Rest",
        "nothing | sleeping | Sleep(None)",
        "sleeping | sleeping | Continue",
        "nothing | nothing | Rest",
        "waking | waking | Continue",
        "starting | starting | Continue",
        "nothing | nothing | Rest",
    ],
    // lifecycle/task_wake.rs:175 `wake_after_pause_tx`.
    a_message_during_a_sleep: "message-during-sleep" => [
        "nothing | nothing | Rest",
        "sleeping | sleeping | Continue",
        "sleeping | nothing | Continue",
        "sleeping | starting | Continue",
        "waking | waking | Continue",
        "starting | starting | Continue",
        "nothing | nothing | Rest",
    ],
    // update_attempts.rs:122 `begin_update_swap`, runtime_updates.rs:621
    // `runtime_update_attest`. The new version is recorded as installed while
    // its swap is still to be confirmed.
    an_update: "update" => [
        "nothing | nothing | Rest",
        "updating | updating | Rest",
        "updating | nothing | Rest",
        "nothing | nothing | Rest",
    ],
    // The update as above; then launch_repair.rs:145 `launch` puts the previous
    // version back, runtime_updates.rs:448 `record_launch_rollback`.
    a_failed_update_and_its_restore: "failed-update" => [
        "nothing | nothing | Rest",
        "updating | updating | Rest",
        "updating | nothing | Rest",
        "nothing | nothing | Rest",
        "nothing | sleeping | Sleep(None)",
        "sleeping | sleeping | Continue",
        "nothing | nothing | Rest",
        "waking | waking | Continue",
        "starting | starting | Continue",
        "nothing | nothing | Rest",
    ],
    // lifecycle/worker.rs:301 `lifecycle_step`, launching again.
    a_start_that_is_confirmed_late: "unconfirmed-start" => [
        "nothing | nothing | Rest",
        "nothing | sleeping | Sleep(None)",
        "sleeping | sleeping | Continue",
        "nothing | nothing | Rest",
        "waking | waking | Continue",
        "waking | waiting | Continue",
        "starting | starting | Continue",
        "nothing | nothing | Rest",
    ],
    // lifecycle.rs:968 `settle_failed_resume`, :1065 `settle_to_sleep`.
    a_start_that_never_succeeds: "never-starts" => [
        "nothing | nothing | Rest",
        "nothing | sleeping | Sleep(None)",
        "sleeping | sleeping | Continue",
        "nothing | nothing | Rest",
        "waking | waking | Continue",
        "waking | waiting | Continue",
        "sleeping | waiting | Continue",
        "sleeping | sleeping | Continue",
        "nothing | nothing | Rest",
    ],
    // repair.rs:187 `start_runtime_repair_tx`, repair/worker.rs:335
    // `repair_step`. A repair a person asked for is not in what is wanted,
    // only its stop is.
    a_repair: "repair" => [
        "nothing | nothing | Rest",
        "repairing | nothing | Continue",
        "repairing | starting | Continue",
        "repairing | nothing | Continue",
        "nothing | nothing | Rest",
    ],
    // recreation.rs:278 `recreate_computer`, recreation/worker.rs:51
    // `recreation_step`, restore.rs:58 `queue_restore_tx`, :309
    // `restore_step`.
    a_rebuild: "rebuild" => [
        "nothing | nothing | Rest",
        "rebuilding | rebuilding | Continue",
        "rebuilding | creating | Continue",
        "rebuilding | rebuilding | Continue",
        "nothing | nothing | Rest",
    ],
    // lifecycle.rs:348 `lifecycle_action_authorized`, recovery.rs:861
    // `recovery_admit_due`, :270 `begin_recovery`, recovery/stages.rs:532
    // `recovery_capture`, recovery/retirement.rs:81 `recovery_retirement`.
    an_archive: "archive" => [
        "nothing | nothing | Rest",
        "sleeping | sleeping | Continue",
        "nothing | nothing | Rest",
        "nothing | archiving | Capture",
        "archiving | archiving | Continue",
        "nothing | nothing | Rest",
    ],
    // deletion.rs:110 `delete_workspace`, :315 `delete_claimed`,
    // deletion/provider_stage.rs:5 `delete_locked`.
    a_delete: "delete" => [
        "nothing | nothing | Rest",
        "removing | removing | Continue",
        "nothing | nothing | Rest",
    ],
}

/// The controller may take a computer over at any moment. Without a memory it
/// does what it does with one: also just after the older code gave up on a
/// start, which it does not try again until somebody asks.
#[test]
fn taking_over_in_the_middle_changes_nothing() {
    for (name, text) in RECORDINGS {
        for look in replay(text) {
            assert_eq!(look.joining, look.hand, "{name}: {}", word(look.doing));
        }
    }
}
