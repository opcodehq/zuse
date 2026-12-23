//! Many hours of one computer under the controller, over the rows alone:
//! what is wanted must end, however often it is read again.
use super::{
    legacy::Rows,
    record::Observed,
    takeover::{Hand, decide, remembered},
    *,
};
use serde_json::{Value, json};

const NOW: Millis = 1_766_400_000_000;
const MINUTE: Millis = 60_000;
const HOUR: Millis = 60 * MINUTE;
const IDLE: Millis = 10 * MINUTE;

struct Life {
    rows: Rows,
    known: Observed,
    wanted: Presence,
    now: Millis,
    epoch: i64,
    /// Its runtime still renews its credential.
    runtime_lives: bool,
    /// A turn that reports progress every minute, begun then.
    turn: Option<Millis>,
    did: Vec<(Millis, Hand)>,
}
impl Life {
    /// Serves; its last message is a minute old.
    fn new() -> Self {
        Self {
            rows: Rows {
                workspace: json!({
                    "workspace_id": "one", "state": "ready", "desired_state": "ready",
                    "runtime_state": "online", "provider_sandbox_id": "machine-1",
                    "last_activity_at": NOW - MINUTE, "created_at": NOW - 600 * MINUTE,
                    "request_config": {"runtimeGeneration": 3, "rustComputerController": true}
                }),
                jobs: json!([]),
                ..Rows::default()
            },
            known: Observed::default(),
            wanted: Presence::Awake,
            now: NOW,
            epoch: 0,
            runtime_lives: true,
            turn: None,
            did: vec![],
        }
    }
    fn set(&mut self, fields: Value) {
        for (field, value) in fields.as_object().unwrap() {
            self.rows.workspace[field] = value.clone();
        }
    }
    fn operation(&mut self, command: &str, action: &str, phase: &str) {
        self.rows.operation = json!({"operation_id": format!("o{}", self.epoch), "command_id": command,
            "action": action, "phase": phase, "created_at": self.now, "updated_at": self.now});
    }
    fn awake(&self) -> bool {
        self.rows.workspace["state"] == "ready"
    }
    /// One minute: the rows as the runtime and the hands leave them.
    fn minute(&mut self) {
        self.now += MINUTE;
        self.epoch += 1;
        let now = self.now;
        if self.awake() && self.runtime_lives {
            self.rows.workspace["request_config"]["runtimeCredentialExpiresAtMs"] =
                json!(now + 15 * MINUTE);
            if let Some(started) = self.turn {
                self.rows.commands["workingFrom"] = json!(started);
                self.rows.commands["workingAt"] = json!(now);
                self.set(json!({"last_activity_at": now}));
            }
        }
        let mut reading = self.rows.read(IDLE, now);
        remembered(&mut reading, self.wanted, &self.known, now);
        let (_, hand) = decide(&mut reading, self.epoch, now);
        self.known = reading.record.observed;
        self.wanted = reading.record.desired.presence;
        if hand != Hand::Rest {
            self.did.push((now, hand));
        }
        match hand {
            Hand::Sleep(_) => {
                self.operation(&format!("backstop:3:{now}"), "pause", "paused");
                self.set(json!({"state": "paused", "desired_state": "paused", "runtime_state": "offline"}));
            }
            Hand::Wake => {
                self.operation(&format!("controller:{}", self.epoch), "resume", "ready");
                self.set(
                    json!({"state": "ready", "desired_state": "ready", "runtime_state": "online"}),
                );
                self.rows.workspace["request_config"]["runtimeCredentialExpiresAtMs"] =
                    json!(now + 15 * MINUTE);
            }
            // The machine starts a new runtime.
            Hand::Repair => self.runtime_lives = true,
            _ => {}
        }
    }
    fn run(&mut self, time: Millis) -> usize {
        let mut awake = 0;
        for _ in 0..time / MINUTE {
            self.minute();
            awake += usize::from(self.awake());
        }
        awake
    }
    fn count(&self, hand: impl Fn(&Hand) -> bool) -> usize {
        self.did.iter().filter(|(_, did)| hand(did)).count()
    }
}

/// B1: a message or a first launch that no runtime ever takes.
#[test]
fn what_is_never_taken_wakes_a_computer_no_second_time() {
    for launch in [false, true] {
        let mut life = Life::new();
        if launch {
            life.rows.launch_at = Some(NOW);
        } else {
            life.rows.commands = json!({"queuedAt": NOW, "askedAt": NOW, "lastAt": NOW});
        }
        let awake = life.run(48 * HOUR);
        assert!(awake <= 90, "awake for {awake} minutes: {:?}", life.did);
        assert_eq!(life.count(|hand| *hand == Hand::Wake), 0, "{:?}", life.did);
        assert!(!life.awake());

        // A new message is a new wish, beside the old one; it ends as well.
        let sent = life.now;
        life.rows.commands = json!({"queuedAt": NOW, "askedAt": sent, "lastAt": sent});
        let awake = life.run(48 * HOUR);
        assert!((1..=90).contains(&awake), "awake for {awake} minutes");
        assert_eq!(life.count(|hand| *hand == Hand::Wake), 1, "{:?}", life.did);
        assert!(!life.awake());
    }
}

/// The older code put it to sleep with such a message, before the takeover.
#[test]
fn a_computer_the_older_code_slept_stays_asleep_after_a_takeover() {
    let mut life = Life::new();
    life.rows.commands = json!({"queuedAt": NOW, "askedAt": NOW, "lastAt": NOW});
    life.now += 2 * HOUR;
    life.operation("backstop:3:1", "pause", "paused");
    life.set(json!({"state": "paused", "desired_state": "paused", "runtime_state": "offline"}));
    life.run(24 * HOUR);
    assert_eq!(life.did, []);
}

/// But a message that came during that sleep still wakes it.
#[test]
fn a_message_during_the_sleep_still_wakes_the_computer() {
    let mut life = Life::new();
    life.operation("idle:3:1", "pause", "paused");
    life.set(json!({"state": "paused", "desired_state": "paused", "runtime_state": "offline"}));
    let sent = life.now + 1;
    life.rows.commands = json!({"queuedAt": sent, "askedAt": sent, "lastAt": sent});
    life.run(MINUTE);
    assert_eq!(life.count(|hand| *hand == Hand::Wake), 1);
}

/// B3: the runtime's process is gone and the row still says "online".
#[test]
fn a_dead_runtime_is_started_again_for_a_waiting_message() {
    let mut life = Life::new();
    life.run(MINUTE);
    life.runtime_lives = false;
    let expires = life.now + 15 * MINUTE;
    life.now += 14 * MINUTE;
    life.rows.commands = json!({"queuedAt": life.now, "askedAt": life.now, "lastAt": life.now});
    life.run(10 * MINUTE);
    let started = life.did.iter().find(|(_, hand)| *hand == Hand::Repair);
    let at = started.expect("never started again").0;
    assert!(at - expires <= 5 * MINUTE, "{} ms", at - expires);
    assert_eq!(life.did.len(), 1, "{:?}", life.did);
}
/// Without anybody waiting it only sleeps.
#[test]
fn a_dead_runtime_that_nobody_waits_for_lets_its_computer_sleep() {
    let mut life = Life::new();
    life.run(MINUTE);
    life.runtime_lives = false;
    let awake = life.run(HOUR);
    assert!(awake <= 25, "{awake}");
    assert_eq!(life.count(|hand| *hand == Hand::Repair), 0);
}
/// After an outage of ours every credential is old. A runtime that comes back
/// within three minutes of our own first look is not touched.
#[test]
fn an_outage_of_ours_does_not_look_like_a_dead_runtime() {
    let mut life = Life::new();
    life.turn = Some(NOW);
    life.run(5 * MINUTE);
    life.runtime_lives = false;
    // Nobody looks for two hours; then the server is back.
    life.now += 2 * HOUR;
    let sent = life.now;
    life.rows.commands["queuedAt"] = json!(sent);
    life.rows.commands["askedAt"] = json!(sent);
    life.run(2 * MINUTE);
    life.runtime_lives = true;
    life.run(5 * MINUTE);
    assert_eq!(life.did, []);
}

/// B6: a tool that hangs and reports progress for ever.
#[test]
fn a_turn_that_never_ends_holds_its_computer_for_eight_hours() {
    let mut life = Life::new();
    life.turn = Some(NOW);
    let awake = life.run(24 * HOUR);
    assert!(
        (8 * 60 - 1..=8 * 60 + 15).contains(&awake),
        "{awake} minutes"
    );
    assert_eq!(life.did.len(), 1, "{:?}", life.did);
}
/// A question that was answered the next day starts its turn's time anew.
#[test]
fn a_turn_that_waited_for_an_answer_overnight_gets_its_time() {
    let mut life = Life::new();
    life.turn = Some(NOW - 20 * HOUR);
    life.operation("answer", "resume", "ready");
    assert_eq!(life.run(3 * HOUR), 180);
}

/// C: a repair that ran out of time put it to sleep; nobody asked for that.
#[test]
fn a_message_after_a_timed_out_repair_wakes_the_computer() {
    let mut life = Life::new();
    life.operation("repair-timeout:x", "pause", "paused");
    life.set(json!({"state": "paused", "desired_state": "paused", "runtime_state": "offline"}));
    let sent = life.now + 1;
    life.rows.commands = json!({"queuedAt": sent, "askedAt": sent, "lastAt": sent});
    life.run(MINUTE);
    assert_eq!(life.count(|hand| *hand == Hand::Wake), 1);
}
