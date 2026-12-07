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
        "computer": row["computer"],
        "command": row["command"],
        "state": state,
        "status": row["result"]["status"],
        "output": row["result"]["output"],
    });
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
    } else {
        error
    }
}
