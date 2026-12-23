//! Replays what the older code did, from its own rows: at each recorded
//! change the controller reads them, decides, and is compared.
//!
//! `replay/*.json` are recorded from the older workers themselves
//! (`runtime/controller/tests/recording.rs`, which also says how to record
//! them again); nothing in them is written by hand.
use super::{
    legacy::{Doing, Rows, Verdict, compare},
    takeover::{Hand, decide, remembered},
    *,
};
use serde_json::Value;

/// The idle time the server uses, with the time it lets writes gather.
const IDLE: Millis = 10 * 60_000 + 15_000;

/// Applies a JSON merge patch (RFC 7396).
pub(crate) fn merge(rows: &mut Value, patch: &Value) {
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

/// One look at the computer: what the older code was doing, what the
/// controller would do, and what it would do with the older code's operation.
#[derive(Clone, Debug, PartialEq)]
struct Look {
    doing: Doing,
    would: Doing,
    verdict: Verdict,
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
        // Beside the older code it remembers nothing, as in shadow mode.
        let mut reading = rows.read(IDLE, now);
        let alone = step(&reading.record.desired, &reading.record.observed, now);
        let (would, verdict) = compare(&reading, &alone);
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
            verdict,
            hand,
            joining,
        };
        if looks.last() != Some(&look) {
            looks.push(look);
        }
    }
    looks
}
fn show(looks: &[Look]) -> Vec<String> {
    looks
        .iter()
        .map(|l| {
            let (doing, would) = (l.doing.word(), l.would.word());
            format!("{doing} | {would} | {} | {:?}", l.verdict.word(), l.hand)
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
replays! {
    a_sleep_and_a_wake: "sleep-and-wake" => [
        "nothing | nothing | same | Rest",
        "nothing | sleeping | different | Sleep(None)",
        "sleeping | sleeping | same | Continue",
        "nothing | nothing | same | Rest",
        "waking | waking | same | Continue",
        "starting | starting | same | Continue",
        "nothing | nothing | same | Rest",
    ],
    a_message_during_a_sleep: "message-during-sleep" => [
        "nothing | nothing | same | Rest",
        "sleeping | sleeping | same | Continue",
        "sleeping | nothing | expected | Continue",
        "sleeping | starting | expected | Continue",
        "waking | waking | same | Continue",
        "starting | starting | same | Continue",
        "nothing | nothing | same | Rest",
    ],
    an_update: "update" => [
        "nothing | nothing | same | Rest",
        "updating | updating | same | Rest",
        "updating | nothing | different | Rest",
        "nothing | nothing | same | Rest",
    ],
    a_failed_update_and_its_restore: "failed-update" => [
        "nothing | nothing | same | Rest",
        "updating | updating | same | Rest",
        "updating | nothing | different | Rest",
        "nothing | nothing | same | Rest",
        "nothing | sleeping | different | Sleep(None)",
        "sleeping | sleeping | same | Continue",
        "nothing | nothing | same | Rest",
        "waking | waking | same | Continue",
        "starting | starting | same | Continue",
        "nothing | nothing | same | Rest",
    ],
    a_start_that_is_confirmed_late: "unconfirmed-start" => [
        "nothing | nothing | same | Rest",
        "nothing | sleeping | different | Sleep(None)",
        "sleeping | sleeping | same | Continue",
        "nothing | nothing | same | Rest",
        "waking | waking | same | Continue",
        "waking | waiting | same | Continue",
        "starting | starting | same | Continue",
        "nothing | nothing | same | Rest",
    ],
    a_start_that_never_succeeds: "never-starts" => [
        "nothing | nothing | same | Rest",
        "nothing | sleeping | different | Sleep(None)",
        "sleeping | sleeping | same | Continue",
        "nothing | nothing | same | Rest",
        "waking | waking | same | Continue",
        "waking | waiting | same | Continue",
        "sleeping | starting | different | Continue",
        "nothing | waking | different | Rest",
    ],
    a_repair: "repair" => [
        "nothing | nothing | same | Rest",
        "repairing | nothing | different | Continue",
        "repairing | starting | same | Continue",
        "repairing | nothing | different | Continue",
        "nothing | nothing | same | Rest",
    ],
    a_rebuild: "rebuild" => [
        "nothing | nothing | same | Rest",
        "rebuilding | rebuilding | same | Continue",
        "rebuilding | creating | different | Continue",
        "rebuilding | rebuilding | same | Continue",
        "nothing | nothing | same | Rest",
    ],
    an_archive: "archive" => [
        "nothing | nothing | same | Rest",
        "sleeping | sleeping | same | Continue",
        "nothing | nothing | same | Rest",
        "nothing | archiving | different | Capture",
        "archiving | nothing | different | Continue",
        "archiving | archiving | same | Continue",
        "nothing | nothing | same | Rest",
    ],
    a_delete: "delete" => [
        "nothing | nothing | same | Rest",
        "removing | removing | same | Continue",
        "nothing | nothing | same | Rest",
    ],
}

/// The controller may take a computer over at any moment. Without a memory it
/// does what it does with one, but for these.
#[test]
fn taking_over_in_the_middle_changes_nothing() {
    let mut others = vec![];
    for (name, text) in RECORDINGS {
        for look in replay(text) {
            if look.joining != look.hand {
                others.push(format!(
                    "{name}: {} | {:?} | {:?}",
                    look.doing.word(),
                    look.hand,
                    look.joining
                ));
            }
        }
    }
    let known: [&str; 0] = [];
    assert_eq!(others, known, "{others:#?}");
}
