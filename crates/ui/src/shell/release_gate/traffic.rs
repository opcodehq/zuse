//! Flow 27: what one person's use makes the database send the server (EGRESS-3
//! in internal-docs/reliability/database-egress.md). The hosted database bills
//! those bytes. The account is a year old: 200 archived chats of 30 KB each and
//! a chat of 5,000 model requests (`heavy-account.sql`), so anything read whole
//! breaks a budget at once.
use super::cloud_chat;
use super::owner_scenarios::{open_from_sidebar, sleep_from_menu};
use super::*;
use crate::state::CloudTarget;

const KB: u64 = 1024;
/// The first read of the account after a server start: its open chats, none of
/// the archived ones.
const FIRST_BUDGET: u64 = 1280 * KB;
/// The app open, nothing happening, for [`IDLE`], its computer still awake.
const IDLE_BUDGET: u64 = 60 * KB;
const IDLE: Duration = Duration::from_secs(60);
/// The same with the computer asleep: how an open app spends most of its time.
const ASLEEP_BUDGET: u64 = 20 * KB;
/// The app opened and one chat in it.
const OPEN_BUDGET: u64 = 150 * KB;
/// One message and its reply.
const MESSAGE_BUDGET: u64 = 250 * KB;
/// What a step sets off has ended by then: the lists it refreshes, the chat's
/// cost, the messages saved after the reply.
const SETTLE: Duration = Duration::from_secs(15);

pub(super) fn stays_small(gate: &mut Gate) -> Result<(), String> {
    // Not the chat's view: the app is opened again below, and it goes with the
    // first one.
    let target = {
        let chat = cloud_chat::start_cloud_chat(gate)?;
        gate.cx.update(|_, cx| chat.read(cx).target.clone())
    };
    let checked = measured(gate, &target);
    let deleted = cloud_chat::delete_computer(gate, &target.workspace);
    checked.and(deleted)
}

fn measured(gate: &mut Gate, target: &CloudTarget) -> Result<(), String> {
    gate.fault("heavy-account", &[&target.workspace])?;
    // The server reads the new chats once. What it holds is not sent again.
    gate.rest(SETTLE * 2);
    let first = gate.within("the first read of the account", FIRST_BUDGET);

    gate.rest(IDLE);
    let idle = gate.within("an idle minute", IDLE_BUDGET);

    gate.restart_app()?;
    let chat = open_from_sidebar(gate, &target.workspace, &target.initial_session)?;
    gate.rest(SETTLE);
    let open = gate.within("opening the app and a chat", OPEN_BUDGET);

    let word = format!("traffic{}", super::team_intern::nonce());
    gate.send(&format!(
        "Reply with this whole code as a single word: {word}"
    ))?;
    gate.wait(
        "the message gets its reply",
        Duration::from_secs(120),
        |gate| {
            gate.reply_to(Reply {
                to: &word,
                says: &word,
            })
        },
    )?;
    gate.rest(SETTLE);
    let message = gate.within("one message and its reply", MESSAGE_BUDGET);

    sleep_from_menu(gate, &chat)?;
    gate.rest(SETTLE * 2);
    gate.fault("database-sent", &[])?;
    gate.rest(IDLE);
    let asleep = gate.within("an idle minute with the computer asleep", ASLEEP_BUDGET);
    // Every reading is taken before the first one over its budget fails.
    first.and(idle).and(open).and(message).and(asleep)
}

impl Gate<'_> {
    fn rest(&mut self, time: Duration) {
        let until = Instant::now() + time;
        while Instant::now() < until {
            self.tick();
        }
    }

    /// What the database sent the server since the last reading.
    fn within(&mut self, step: &str, budget: u64) -> Result<(), String> {
        let printed = self.fault("database-sent", &[])?;
        let sent: Value = serde_json::from_str(&printed).unwrap_or_default();
        let bytes = sent["bytes"].as_u64().unwrap_or(u64::MAX);
        if bytes == 0 {
            return Err(self.failure("the stack counts what the database sends", &printed));
        }
        self.expect(
            &format!("{step} makes the database send at most {} KB", budget / KB),
            bytes <= budget,
            format!("{} KB; most of it for {}", bytes / KB, sent["most"]),
        )
    }
}
