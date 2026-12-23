//! The invariants of SIMPLE-PLAN.md section 1 that are not a transition
//! check (those are in `model.rs`): files (I7), what a turn runs with (I8),
//! when a turn may start (I4, I5), and everything that must hold once a run
//! has come to rest (I2, I3, I9, the record set, liveness).
use super::*;
use client::RowState;
use gaps::Gap;
use lifecycle::Machine;
use model::{S, Snapshot};
use world::World;
use zuse_protocol::messages::MessageState;

/// For files, a message is done with them when it finished, was cancelled,
/// or failed or was interrupted and someone dismissed it (plan 2, "Terminal
/// for files").
fn done_with_files(seen: &model::Seen) -> bool {
    match seen.state {
        S::Finished | S::Cancelled => true,
        S::Failed | S::Interrupted => !seen.notice,
        _ => false,
    }
}

/// I7, after every step: a file exists while a message that names it is not
/// terminal.
pub(super) fn files_kept(world: &World<'_>, after: &Snapshot) -> Result<(), String> {
    for (id, known) in &world.model.known {
        let (Some(file), Some(seen)) = (&known.file, after.messages.get(id)) else {
            continue;
        };
        if done_with_files(seen) {
            continue;
        }
        let state = after.files.get(file).map(String::as_str);
        if state != Some("ready") || !world.objects.holds(file) {
            return Err(format!(
                "I7: the file of {id} is {state:?} (object stored: {}) while the message is {:?}, attempt {}",
                world.objects.holds(file),
                seen.state,
                seen.attempt
            ));
        }
    }
    Ok(())
}

/// I8, at every lease: the computer is given the text and settings the
/// message was sent with, whatever was resent under its id since.
pub(super) fn as_sent(world: &World<'_>, command: &str) -> Result<(), String> {
    let turn = &world.computer.journal[command];
    let (message, attempt) = &world.model.attempt_of[command];
    let known = &world.model.known[message];
    // Until cancel leaves a tombstone, a cancelled id can be accepted again
    // with whatever bytes the late copy carried.
    let revived = known.cancelled && gaps::open(Gap::CancelReceipt);
    if turn.text != known.text && !revived {
        return Err(format!(
            "I8/I1: {message} runs with the text {:?}; it was sent as {:?}",
            turn.text, known.text
        ));
    }
    if let Some(plan) = known.plan
        && turn.plan != json!(plan)
    {
        return Err(format!(
            "I8: {message} was sent with plan mode {plan} and runs with {}",
            turn.plan
        ));
    }
    if *attempt > 1 && !world.computer.old && !turn.cut_off && known.acted.contains(&(attempt - 1))
    {
        return Err(format!(
            "retry: attempt {attempt} of {message} follows one that acted and is not sent as a continuation (cutOff)"
        ));
    }
    Ok(())
}

/// I4, I5 and I7 at the moment the computer starts a turn.
pub(super) fn may_start(world: &World<'_>, command: &str) -> Result<(), String> {
    let (message, attempt) = &world.model.attempt_of[command];
    let known = &world.model.known[message];
    if let Some((_, other)) = known.starts.iter().find(|(a, _)| a == attempt) {
        return Err(format!(
            "I4: attempt {attempt} of {message} starts a second time (as {command}, before as {other})"
        ));
    }
    if known.finished {
        return Err(format!("I4: {message} had finished and starts again"));
    }
    if known.cancelled && !gaps::open(Gap::CancelReceipt) {
        return Err(format!(
            "cancel: {message} was answered cancelled and starts"
        ));
    }
    if !gaps::open(Gap::RetryRule)
        && let Some(acted) = known.acted.iter().max()
        && known.retries_asked == 0
    {
        return Err(format!(
            "I4: {message} acted in attempt {acted} and starts attempt {attempt} with no person's Retry"
        ));
    }
    if world.model.automatic_retries(message, *attempt) > 3 {
        return Err(format!(
            "I4: {message} starts attempt {attempt}: more than 3 automatic retries"
        ));
    }
    // I5: nothing accepted before it still waits for its first turn.
    for earlier in &world.model.order {
        if earlier == message {
            break;
        }
        let Some(seen) = world.last.messages.get(earlier) else {
            continue;
        };
        let waits = matches!(seen.state, S::Waiting | S::Sealed | S::Delivered);
        let asked = world.model.known[earlier].retries_asked > 0;
        // Until cancel leaves a tombstone, a resend can bring a cancelled id
        // back, at the end of the line.
        let revived = world.model.known[earlier].cancelled && gaps::open(Gap::CancelReceipt);
        if waits && !asked && !revived {
            return Err(format!(
                "I5: {message} starts while {earlier}, accepted before it, is {:?} (attempt {})",
                seen.state, seen.attempt
            ));
        }
    }
    // I7: no turn needs a file that is gone.
    if let Some(file) = &known.file
        && (world.last.files.get(file).map(String::as_str) != Some("ready")
            || !world.objects.holds(file))
    {
        return Err(format!(
            "I7: attempt {attempt} of {message} starts and its file is {:?}",
            world.last.files.get(file)
        ));
    }
    Ok(())
}

fn shown(state: S) -> &'static [MessageState] {
    use MessageState::*;
    match state {
        S::Waiting | S::Sealed => &[Accepted, Held],
        S::Delivered => &[Delivered],
        S::Started => &[Started],
        S::Finished => &[Finished],
        S::Failed => &[Failed],
        S::Cancelled => &[Cancelled],
        S::Interrupted => &[Interrupted],
    }
}

/// Everything that must hold once nothing moves any more.
pub(super) async fn at_rest(world: &World<'_>) -> Result<(), String> {
    let snapshot = &world.last;
    let ids = &world.db.ids;
    let control = &world.servers[0];
    // I2, I3: every saved row is a server record or a draft, never both,
    // never neither; a draft came back only by a cancelled receipt or a refusal.
    for client in &world.clients {
        for row in &client.outbox {
            let record = snapshot
                .messages
                .get(&row.id)
                .filter(|seen| seen.state != S::Cancelled);
            let draft = row.state == RowState::Draft;
            match (record.is_some(), draft) {
                (true, false) | (false, true) => {}
                (true, true) => {
                    if !(gaps::open(Gap::IdOnlyDedupe) || gaps::open(Gap::CancelReceipt)) {
                        return Err(format!(
                            "I2: {} is a record ({:?}) and a draft ({})",
                            row.id,
                            record.unwrap().state,
                            row.draft_cause.unwrap_or("?")
                        ));
                    }
                }
                // Until every cancel is answered with a receipt, a client can
                // stop asking after a refusal and a late copy still cancels.
                (false, false)
                    if gaps::open(Gap::CancelReceipt)
                        && snapshot.messages.contains_key(&row.id) => {}
                (false, false) => {
                    return Err(format!(
                        "I2: {} is neither a record nor a draft (outbox row {:?}, record {:?})",
                        row.id,
                        row.state,
                        snapshot.messages.get(&row.id).map(|seen| seen.state)
                    ));
                }
            }
            if draft && !matches!(row.draft_cause, Some("refusal" | "receipt state=cancelled")) {
                return Err(format!(
                    "I3: {} became a draft by {:?}",
                    row.id, row.draft_cause
                ));
            }
        }
    }
    // The record set: exactly what was accepted, as it was sent.
    for (id, known) in &world.model.known {
        let seen = snapshot.messages.get(id);
        if known.accepted && seen.is_none() {
            return Err(format!("records: {id} had a receipt and has no record"));
        }
        let Some(seen) = seen else { continue };
        if let Some(input) = server::stored_input(control, ids, &snapshot.workspace, &seen.row) {
            let revived = known.cancelled && gaps::open(Gap::CancelReceipt);
            if input.text != known.text && seen.state != S::Cancelled && !revived {
                return Err(format!(
                    "records: {id} is stored as {:?}; it was sent as {:?}",
                    input.text, known.text
                ));
            }
            let plan = input.run_selection.as_ref().and_then(|s| s.plan);
            if known.plan.is_some() && plan != known.plan && seen.state != S::Cancelled {
                return Err(format!(
                    "I8: {id} was sent with plan mode {:?} and is stored with {plan:?}",
                    known.plan
                ));
            }
        } else if known.by.is_some() {
            return Err(format!(
                "records: the stored content of {id} cannot be opened"
            ));
        }
        if known.finished && seen.state != S::Finished {
            return Err(format!(
                "records: the computer finished {id} and its record is {:?}",
                seen.state
            ));
        }
        if seen.state == S::Finished && !known.finished {
            return Err(format!(
                "records: {id} reads finished and no turn of it ended"
            ));
        }
        if known.cancelled && seen.state != S::Cancelled && !gaps::open(Gap::CancelReceipt) {
            return Err(format!(
                "cancel: {id} was answered cancelled and its record is {:?}",
                seen.state
            ));
        }
    }
    // Liveness: terminal, or held with a reason that is true, or showing Retry.
    let first_waiting = snapshot
        .messages
        .iter()
        .filter(|(_, seen)| seen.state == S::Waiting)
        .min_by_key(|(id, seen)| (seen.position, (*id).clone()))
        .map(|(id, _)| id.clone());
    for (id, seen) in &snapshot.messages {
        let known = &world.model.known[id];
        match seen.state {
            S::Finished | S::Cancelled => {}
            S::Failed | S::Interrupted => {
                let lost = seen.code.as_deref();
                let files = known.file.as_ref().is_none_or(|file| {
                    snapshot.files.get(file).map(String::as_str) == Some("ready")
                });
                if seen.notice
                    && files
                    && seen.origin.as_deref() != Some("chat")
                    && !gaps::open(Gap::RetryRule)
                    && world
                        .model
                        .must_retry_itself(id, seen.attempt, lost, seen.ran)
                    && world.model.plan
                {
                    return Err(format!(
                        "liveness: {id} was lost (code {lost:?}, ran={}) before it acted, has retries left, and was not run again",
                        seen.ran
                    ));
                }
            }
            S::Delivered | S::Started => {
                return Err(format!(
                    "liveness: {id} is {:?} at rest: the conversation reads busy and nothing runs",
                    seen.state
                ));
            }
            S::Sealed | S::Waiting => {
                let asleep = lifecycle::machine(&snapshot.workspace) != Machine::Up;
                let behind = seen.state == S::Waiting && first_waiting.as_ref() != Some(id);
                let wake_spent = if gaps::open(Gap::WakeRule) {
                    known.wakes >= 1
                } else {
                    known.wakes >= 3
                };
                let justified = !world.model.plan || behind || (asleep && wake_spent);
                if !justified {
                    return Err(format!(
                        "liveness: {id} is stuck {:?} with reason {:?}: there is a plan, nothing is ahead of it, the computer is {:?} and was started {} time(s) for it",
                        seen.state,
                        seen.held,
                        lifecycle::machine(&snapshot.workspace),
                        known.wakes
                    ));
                }
                if seen.state == S::Waiting && !behind && seen.held.is_none() {
                    return Err(format!("liveness: {id} waits and states no reason"));
                }
            }
        }
    }
    // I9: every record is reachable through the read.
    let wanted: Vec<String> = snapshot.messages.keys().cloned().collect();
    let records = server::records(control, ids, &wanted)
        .await
        .map_err(|code| format!("I9: the records read failed: {code}"))?;
    let finished = snapshot
        .messages
        .values()
        .filter(|seen| !seen.state.open())
        .count();
    for (id, seen) in &snapshot.messages {
        let found: Vec<_> = records.iter().filter(|r| &r.message_id == id).collect();
        if found.len() > 1 {
            return Err(format!(
                "I1: the read answers {} records for {id}",
                found.len()
            ));
        }
        let Some(record) = found.first() else {
            let old_page = gaps::open(Gap::RecordsRead) && !seen.state.open() && finished > 64;
            if old_page || (seen.state == S::Cancelled && seen.row["cancelled_at"].is_null()) {
                continue;
            }
            return Err(format!(
                "I9: {id} ({:?}) is not reachable through the records read ({} records answered)",
                seen.state,
                records.len()
            ));
        };
        if !shown(seen.state).contains(&record.state) {
            return Err(format!(
                "records: {id} reads {:?} and its stored facts say {:?}",
                record.state, seen.state
            ));
        }
        if record.attempt as i64 != seen.attempt {
            return Err(format!(
                "records: {id} reads attempt {} and is stored as attempt {}",
                record.attempt, seen.attempt
            ));
        }
        if seen.state == S::Interrupted && seen.notice && !record.can_retry {
            let files = world.model.known[id]
                .file
                .as_ref()
                .is_none_or(|file| snapshot.files.get(file).map(String::as_str) == Some("ready"));
            if files {
                return Err(format!("liveness: {id} is interrupted and offers no Retry"));
            }
        }
    }
    // I7, second half: files of messages that are done are released.
    for (id, known) in &world.model.known {
        let (Some(file), Some(seen)) = (&known.file, snapshot.messages.get(id)) else {
            continue;
        };
        if done_with_files(seen)
            && seen.state != S::Cancelled
            && (snapshot.files.get(file).map(String::as_str) == Some("ready")
                || world.objects.holds(file))
        {
            return Err(format!(
                "I7: {id} is {:?} and done with its file, which is still {:?} (object stored: {})",
                seen.state,
                snapshot.files.get(file),
                world.objects.holds(file)
            ));
        }
    }
    Ok(())
}
