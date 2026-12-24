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
use zuse_protocol::messages::{Act, MessageState, Verb};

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
    if world.expired && gaps::open(Gap::FileExpiry) {
        return Ok(());
    }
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
    if *attempt > 1
        && !world.computer.old
        && !turn.cut_off
        && world.model.acted(message, attempt - 1)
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
        && let Some(acted) = world.model.last_acted(message)
        && known.retries_asked == 0
        && !world
            .last
            .messages
            .get(message)
            .is_some_and(|seen| seen.origin.as_deref() == Some("report"))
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
    // I5 is checked where the order is decided: when a waiting message is
    // sent to the computer (`Model::observe`).
    // I7: no turn needs a file that is gone.
    if let Some(file) = &known.file
        && (world.last.files.get(file).map(String::as_str) != Some("ready")
            || !world.objects.holds(file))
        && !(world.expired && gaps::open(Gap::FileExpiry))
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

/// The contract's rules for the answer to one act, checked as it is given.
/// `before` and `after` are the stored facts around the step that handled it.
pub(super) fn act_answered(
    world: &World<'_>,
    before: &Snapshot,
    after: &Snapshot,
    message: &str,
    act: &Act,
    reply: &server::Reply,
) -> Result<(), String> {
    use zuse_protocol::messages::RefusalReason;
    let was = before.messages.get(message);
    let cancel = act.verb == Verb::Cancel;
    // The server has seen an id it holds a record or a tombstone for.
    let tombstone = world
        .model
        .known
        .get(message)
        .is_some_and(|known| known.cancelled);
    let unknown = was.is_none() && !tombstone;
    let started = was.is_some_and(|seen| {
        matches!(
            seen.state,
            S::Started | S::Finished | S::Failed | S::Interrupted
        )
    });
    // The server gave this attempt to a computer: from then on it is the
    // computer's, and the server cannot know that it will not start.
    let handed = was.is_some_and(|seen| seen.leased);
    match reply {
        server::Reply::None(_) => Ok(()),
        server::Reply::Receipt(receipt) => {
            if receipt.message_id != message {
                return Err(format!(
                    "acts: {:?} of {message} was answered with the receipt of {}",
                    act.verb, receipt.message_id
                ));
            }
            // The receipt is the message as it is now, also for a repeat.
            // Today a repeat is answered with what the first one was told.
            if let Some(now) = after.messages.get(message)
                && !gaps::open(Gap::ActsRepeatable)
                && (i64::from(receipt.attempt) != now.attempt
                    || !shown(now.state).contains(&receipt.state))
            {
                return Err(format!(
                    "acts: {:?} of {message} was answered {:?} attempt {}; the record is {:?} attempt {}",
                    act.verb, receipt.state, receipt.attempt, now.state, now.attempt
                ));
            }
            if cancel && !gaps::open(Gap::CancelReceipt) {
                let cancelled = receipt.state == MessageState::Cancelled;
                if !started && !handed && !cancelled {
                    return Err(format!(
                        "cancel: no computer had {message} and its cancel was answered {:?}",
                        receipt.state
                    ));
                }
                if started && cancelled {
                    return Err(format!(
                        "cancel: {message} had started ({:?}) and its cancel was answered cancelled: the record stands",
                        was.map(|seen| seen.state)
                    ));
                }
            }
            if !cancel && unknown && !gaps::open(Gap::ActsRepeatable) {
                return Err(format!(
                    "acts: {:?} of {message}, an id the server never saw, was answered with a receipt; it is refused as message-changed",
                    act.verb
                ));
            }
            Ok(())
        }
        server::Reply::Refused(refusal) => {
            if cancel {
                if gaps::open(Gap::CancelReceipt) {
                    return Ok(());
                }
                return Err(format!(
                    "cancel: the cancel of {message} was refused ({}); a cancel is always answered with a receipt",
                    refusal.code
                ));
            }
            if gaps::open(Gap::ActsRepeatable) {
                return Ok(());
            }
            let stale = matches!(act.verb, Verb::Edit { .. } | Verb::Move { .. })
                && act.revision != was.and_then(|seen| seen.row["record_revision"].as_i64());
            let changed = refusal.reason == RefusalReason::MessageChanged;
            if changed && !(unknown || stale) {
                return Err(format!(
                    "acts: {:?} of {message} ({:?}) was refused as message-changed; an act that already applied or no longer applies answers the current receipt",
                    act.verb,
                    was.map(|seen| seen.state)
                ));
            }
            if unknown && !changed {
                return Err(format!(
                    "acts: {:?} of {message}, an id the server never saw, was refused as {:?} ({}); it is message-changed",
                    act.verb, refusal.reason, refusal.code
                ));
            }
            Ok(())
        }
    }
}

/// The ids no read answers (I9, without the allowance of an open gap).
pub(super) async fn unreachable(world: &World<'_>) -> Result<Vec<String>, String> {
    let wanted: Vec<String> = world.last.messages.keys().cloned().collect();
    let records = server::records(&world.servers[0], &world.db.ids, &wanted)
        .await
        .map_err(|code| format!("I9: the records read failed: {code}"))?;
    Ok(wanted
        .into_iter()
        .filter(|id| !records.iter().any(|record| &record.message_id == id))
        .collect())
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
        } else if known.by.is_some()
            // An id cancelled before its message arrived says nothing.
            && !(seen.row["state"] == "deleted" && seen.row["ciphertext"] == "")
        {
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
    // A computer whose every lease is refused takes nothing any more: what
    // waits for it is not looked at until that is fixed.
    if world.lease_refused.as_deref() == Some("cloud_task_dispatch_execution_fenced") {
        if gaps::open(Gap::LeaseWedge) {
            return Ok(());
        }
        return Err(
            "liveness: at rest the computer's lease is refused (cloud_task_dispatch_execution_fenced): nothing reaches it"
                .into(),
        );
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
                    && !matches!(seen.origin.as_deref(), Some("chat" | "self-started"))
                    && !gaps::open(Gap::RetryRule)
                    && world
                        .model
                        .must_retry_itself(id, seen.attempt, lost, seen.ran)
                    && world.model.plan
                {
                    return Err(format!(
                        "liveness: {id} was lost (code {lost:?}, ran={}) before it started, has retries left, and was not run again",
                        seen.ran
                    ));
                }
            }
            // A turn that asked a person and was never answered waits for
            // them. An answer the server took reaches it, or it ends.
            S::Started
                if seen.asks
                    && seen
                        .command
                        .as_ref()
                        .is_some_and(|command| !world.taken.contains(command))
                    && !world.model.plan => {}
            // Taken while the computer was up, which then slept: without a
            // plan nothing starts it for the answer.
            S::Started
                if seen.asks
                    && !world.model.plan
                    && lifecycle::machine(&snapshot.workspace) == Machine::Asleep => {}
            S::Started if seen.asks => {
                let command = seen.command.clone().unwrap_or_default();
                return Err(if world.taken.contains(&command) {
                    format!(
                        "answer: the server took the answer to the question of {id} and its turn still waits at rest"
                    )
                } else {
                    format!(
                        "answer: the question of {id} still waits at rest and its answer was refused with a plan present: {:?}",
                        world.refused.get(&command)
                    )
                });
            }
            S::Delivered | S::Started
                if gaps::open(Gap::BusyAsleep)
                    && !world.model.plan
                    && lifecycle::machine(&snapshot.workspace) == Machine::Asleep => {}
            S::Delivered | S::Started => {
                return Err(format!(
                    "liveness: {id} is {:?} at rest: the conversation reads busy and nothing runs",
                    seen.state
                ));
            }
            // Until a file is kept for as long as its message waits, a
            // message whose file was deleted holds the line.
            S::Sealed | S::Waiting if world.expired && gaps::open(Gap::FileExpiry) => {}
            S::Sealed | S::Waiting => {
                let asleep = lifecycle::machine(&snapshot.workspace) != Machine::Up;
                let behind = seen.state == S::Waiting && first_waiting.as_ref() != Some(id);
                let wakes = seen.row["wake_attempts"].as_i64().unwrap_or(0);
                let wake_spent = if gaps::open(Gap::WakeRule)
                    || (seen.state == S::Sealed && gaps::open(Gap::SealedWake))
                {
                    wakes >= 1
                } else {
                    wakes >= 3
                };
                // A message of an agent of another conversation starts no
                // computer: on a sleeping one it waits for a message that does.
                let silent = !model::may_wake(seen.origin.as_deref());
                let justified = !world.model.plan || behind || (asleep && (wake_spent || silent));
                if !justified {
                    return Err(format!(
                        "liveness: {id} is stuck {:?} with reason {:?}: there is a plan, nothing is ahead of it, the computer is {:?} and was started {} time(s) for it",
                        seen.state,
                        seen.held,
                        lifecycle::machine(&snapshot.workspace),
                        wakes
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
        if record.origin != seen.origin {
            return Err(format!(
                "records: {id} reads origin {:?} and is stored with {:?}",
                record.origin, seen.origin
            ));
        }
        if record.intent == zuse_protocol::messages::Intent::JoinTurn {
            return Err(format!(
                "records: {id} reads intent join-turn; a record says where it was placed, run or queue"
            ));
        }
        if record.can_retry && seen.origin.as_deref() == Some("self-started") {
            return Err(format!(
                "records: {id}, a turn the computer started itself, offers Retry"
            ));
        }
        if record.attempt as i64 != seen.attempt {
            return Err(format!(
                "records: {id} reads attempt {} and is stored as attempt {}",
                record.attempt, seen.attempt
            ));
        }
        if seen.state == S::Interrupted
            && seen.notice
            && !record.can_retry
            && seen.origin.as_deref() != Some("self-started")
        {
            let files = world.model.known[id]
                .file
                .as_ref()
                .is_none_or(|file| snapshot.files.get(file).map(String::as_str) == Some("ready"));
            if files {
                return Err(format!("liveness: {id} is interrupted and offers no Retry"));
            }
        }
    }
    // What a cancel leaves is read by the contract's rules: a tombstone only
    // in a read that names it, a cancelled record in a read of changes.
    if !gaps::open(Gap::CancelReceipt) && !gaps::open(Gap::RecordsRead) {
        let plain = server::read(control, ids, None, &[]).await?;
        let changes = server::read(control, ids, Some(0), &[]).await?;
        for (id, known) in &world.model.known {
            let has = |records: &[zuse_protocol::messages::MessageRecord]| {
                records.iter().any(|record| &record.message_id == id)
            };
            if known.tombstone {
                if has(&plain) || has(&changes) {
                    return Err(format!(
                        "cancel: the tombstone of {id} is in a read that does not name it"
                    ));
                }
                let named = server::read(control, ids, None, std::slice::from_ref(id)).await?;
                if !named.iter().any(|record| {
                    &record.message_id == id && record.state == MessageState::Cancelled
                }) {
                    return Err(format!(
                        "cancel: the tombstone of {id} is not in a read that names it"
                    ));
                }
            } else if known.cancelled
                && snapshot
                    .messages
                    .get(id)
                    .is_some_and(|seen| seen.state == S::Cancelled)
                && !has(&changes)
            {
                return Err(format!(
                    "cancel: the cancelled record of {id} is not in a read of changes"
                ));
            }
        }
    }
    // I7, second half: the files of a message that finished are released.
    // Those of a cancelled or dismissed message are kept until their age:
    // the next message that names them may still need them.
    for (id, known) in &world.model.known {
        let (Some(file), Some(seen)) = (&known.file, snapshot.messages.get(id)) else {
            continue;
        };
        if done_with_files(seen)
            && seen.state == S::Finished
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
