//! A computer command behaves like any other tool call: `run_on_computer`
//! returns once the owner has decided and the command has finished (or was
//! denied, stopped, or its outcome became unknown), so the agent continues in
//! the same turn with the output.
use std::future::Future;
use std::time::Duration;

use serde_json::{Value, json};
use zuse_protocol::computer_tasks::{
    DEFAULT_TIMEOUT_SECS, MAX_WAIT_MS, UNKNOWN_AFTER_SECS, settled,
};

/// How often a waiting call reads the request's state when the cloud can't
/// hold a read open until it changes; also the least time between reads.
pub(crate) const POLL: Duration = Duration::from_millis(1500);
/// Failed reads in a row before the call returns the request ID to resume with.
const READ_ATTEMPTS: u32 = 3;
/// How long the owner has to decide before the call returns still waiting.
pub(crate) const APPROVAL_WAIT: Duration = Duration::from_secs(600);

/// What the agent is told when no computer can take the command.
pub(crate) const NOT_CONNECTED: &str = "The user's computer isn't connected to this chat. Ask the user to turn on \"Use this computer from cloud chats\" in Settings → Cloud computer → Your computers on the computer they want to use, then send their next message from it.";

/// [`NOT_CONNECTED`], naming the person in a shared workspace chat (the
/// member who sent the message being answered): their computers are the
/// only ones it can use.
pub(crate) fn not_connected(owner: Option<&str>) -> String {
    match owner.map(str::trim).filter(|name| !name.is_empty()) {
        Some(name) => format!(
            "{name}'s computer isn't connected to this chat. Commands here run only on the computers of the person who sent the message, so ask {name} to turn on \"Use this computer from cloud chats\" in Settings → Cloud computer → Your computers on the computer they want to use, then send their next message from it."
        ),
        None => NOT_CONNECTED.to_owned(),
    }
}

/// What the agent is told when the sender may no longer run commands here.
pub(crate) const SENDER_CANNOT_RUN: &str = "The person who sent this message can't run commands on their computers in this chat any more (they need edit access to it). Tell them; don't retry.";

/// The name of the person whose computers `computers` (a `computers` list)
/// are, in a shared workspace chat.
pub(crate) fn owner_of(computers: &Value) -> Option<String> {
    computers
        .as_array()?
        .iter()
        .find_map(|c| c["owner"].as_str())
        .map(str::to_owned)
}

/// The longest a call waits for `timeout_seconds` (owner decision, then run).
pub(crate) fn budget(timeout_seconds: Option<u64>) -> Duration {
    let run = timeout_seconds.unwrap_or(u64::from(DEFAULT_TIMEOUT_SECS));
    APPROVAL_WAIT + Duration::from_secs(run + UNKNOWN_AFTER_SECS)
}

/// The agent-facing outcome of one request row.
fn outcome(row: &Value, waited: bool) -> Value {
    let state = row["state"].as_str().unwrap_or("unknown");
    let note = match state {
        "finished" => None,
        "denied" => Some("The user denied this command. Don't run it again unless they ask."),
        "cancelled" => Some("The user stopped this command."),
        "unknown" => Some(
            "The computer stopped reporting; the command may or may not have run. Never resubmit it.",
        ),
        "pending" if waited => Some(
            "Still waiting for the user's approval. Call computer_task_results with this request_id to keep waiting; don't resubmit it.",
        ),
        _ if waited => Some(
            "Still running. Call computer_task_results with this request_id to keep waiting; don't resubmit it.",
        ),
        _ => None,
    };
    let mut out = json!({
        "requestId": row["id"],
        "deviceId": row["deviceId"],
        "computer": row["computer"],
        "command": row["command"],
        "state": state,
        "status": row["result"]["status"],
        "output": row["result"]["output"],
    });
    // In a shared chat: whose computer it is ("Bruno's MacBook").
    if let Some(owner) = row["ownerName"].as_str() {
        out["owner"] = json!(owner);
    }
    if let Some(note) = note {
        out["note"] = json!(note);
    }
    out
}

/// Wait for request `id` to settle, for at most `budget`. `results(hold)`
/// reads this chat's requests; with `Some(hold)` the cloud answers once the
/// request settles or after `hold`, so the outcome returns as soon as it
/// exists. When such a read fails (a cloud from before held reads) the wait
/// falls back to plain reads every `poll`. Returns its outcome, or its latest
/// state (with a note to keep waiting) when the budget runs out.
pub(crate) async fn wait<F, Fut>(
    id: &str,
    mut results: F,
    poll: Duration,
    budget: Duration,
) -> anyhow::Result<Value>
where
    F: FnMut(Option<Duration>) -> Fut,
    Fut: Future<Output = anyhow::Result<Value>>,
{
    let deadline = tokio::time::Instant::now() + budget;
    let mut last = None;
    let mut failures = 0;
    let mut hold = true;
    loop {
        let started = tokio::time::Instant::now();
        let held = hold.then(|| {
            deadline
                .saturating_duration_since(started)
                .min(Duration::from_millis(u64::from(MAX_WAIT_MS)))
        });
        let rows = match results(held).await {
            Ok(rows) => {
                failures = 0;
                rows
            }
            // The request was accepted: never lose its ID to a failed read.
            Err(error) => {
                failures += 1;
                hold = false;
                if failures >= READ_ATTEMPTS || tokio::time::Instant::now() + poll > deadline {
                    let mut out = match &last {
                        Some(row) => outcome(row, false),
                        None => json!({"requestId":id,"state":"unknown"}),
                    };
                    out["note"] = json!(format!(
                        "Couldn't read this request's result ({error:#}). Call computer_task_results with this request_id to keep waiting; never resubmit it."
                    ));
                    return Ok(out);
                }
                tokio::time::sleep(poll).await;
                continue;
            }
        };
        let row = rows
            .as_array()
            .and_then(|rows| rows.iter().find(|row| row["id"].as_str() == Some(id)))
            .cloned();
        match row {
            Some(row) if settled(row["state"].as_str().unwrap_or("unknown")) => {
                return Ok(outcome(&row, false));
            }
            Some(row) => last = Some(row),
            // Not listed (yet, or no longer among the recent ones).
            None => {}
        }
        // A held read already waited; one that answered early only reads
        // again after `poll`.
        let next = started + poll;
        if next.max(tokio::time::Instant::now()) > deadline {
            return Ok(match last {
                Some(row) => outcome(&row, true),
                None => json!({"requestId":id,"state":"unknown",
                    "note":"This request is no longer listed. Never resubmit it."}),
            });
        }
        tokio::time::sleep_until(next).await;
    }
}

/// Turn "nothing can take it" refusals into the hint the agent relays.
pub(crate) fn explain(error: anyhow::Error) -> anyhow::Error {
    let text = format!("{error:#}");
    if [
        "no_primary_computer",
        "computer_offline",
        "computer_not_found",
    ]
    .iter()
    .any(|code| text.contains(code))
    {
        anyhow::anyhow!("{NOT_CONNECTED} ({text})")
    } else if text.contains("computer_sender_cannot_run") {
        anyhow::anyhow!("{SENDER_CANNOT_RUN} ({text})")
    } else {
        error
    }
}

/// [`explain`]ed `error`, naming `owner` when nothing could take it.
pub(crate) fn explain_for(error: anyhow::Error, owner: Option<&str>) -> anyhow::Error {
    let text = format!("{error:#}");
    match (owner, text.strip_prefix(NOT_CONNECTED)) {
        (Some(_), Some(rest)) => anyhow::anyhow!("{}{rest}", not_connected(owner)),
        _ => error,
    }
}


#[cfg(test)]
mod workspace_tests {
    use super::*;

    /// In a shared workspace chat the agent says whose computer it was or
    /// would need; a personal chat reads as before.
    #[test]
    fn shared_chats_name_the_person_whose_computer_it_is() {
        let row = json!({"id":"req","deviceId":"bruno-mac","computer":"MacBook","command":"ls",
            "state":"finished","ownerName":"Bruno","result":{"status":"exit status: 0","output":""}});
        let out = outcome(&row, false);
        assert_eq!(
            (&out["owner"], &out["deviceId"]),
            (&json!("Bruno"), &json!("bruno-mac"))
        );
        let mut personal = row.clone();
        personal["ownerName"] = Value::Null;
        assert!(outcome(&personal, false).get("owner").is_none());

        assert_eq!(not_connected(None), NOT_CONNECTED);
        assert!(not_connected(Some("Bruno")).starts_with("Bruno's computer isn't connected"));
        assert!(not_connected(Some("Bruno")).contains("ask Bruno"));
        let computers = json!([{"deviceId":"bruno-mac","name":"MacBook","owner":"Bruno"}]);
        assert_eq!(owner_of(&computers).as_deref(), Some("Bruno"));
        assert_eq!(owner_of(&json!([{"deviceId":"mac"}])), None);

        let refused = explain(anyhow::anyhow!("no_primary_computer"));
        let named = format!("{:#}", explain_for(refused, Some("Bruno")));
        assert!(named.starts_with("Bruno's computer"), "{named}");
        assert!(named.ends_with("(no_primary_computer)"), "{named}");
        let other = explain_for(anyhow::anyhow!("computer_request_settled"), Some("Bruno"));
        assert_eq!(format!("{other:#}"), "computer_request_settled");
        assert!(
            format!(
                "{:#}",
                explain(anyhow::anyhow!("computer_sender_cannot_run"))
            )
            .starts_with(SENDER_CANNOT_RUN)
        );
    }
}
