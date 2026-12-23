//! The only file that names the server's functions. Everything else speaks
//! the contract of `crates/protocol/src/messages.rs` (Submit, Act, Receipt,
//! Refusal, Records), so when the server branch lands its three routes this
//! file changes and the model does not.
//!
//! Until then a Submit goes in as the request released apps send, through the
//! same entry the HTTP route calls (`task_command_submit`, which takes the
//! workspace lock and calls `accept_tx`).
use super::*;
use std::collections::BTreeMap;
use zuse_protocol::messages::{
    Act, Intent, MessageRecord, Receipt, Refusal, RefusalReason, Submit, Verb,
};

/// What came back for a Submit or an Act.
#[derive(Clone, Debug)]
pub(super) enum Reply {
    Receipt(Receipt),
    /// Final: nothing was taken.
    Refused(Refusal),
    /// Not an answer (5xx, no receipt): send the same bytes again.
    None(String),
}

/// Today's codes as the contract's reasons, for the ones a run can meet.
fn reason(code: &str) -> RefusalReason {
    match code {
        "workspace_plan_required"
        | "cloud_entitlement_required"
        | "cloud_billing_hold"
        | "cloud_billing_period_missing"
        | "cloud_usage_hold"
        | "cloud_usage_plan_required" => RefusalReason::PlanOrCreditsNeeded,
        "launch_asset_released" | "launch_asset_missing" | "launch_asset_not_ready" => {
            RefusalReason::FileMissing
        }
        "cloud_task_queue_not_found"
        | "cloud_task_queue_already_claimed"
        | "cloud_task_queue_changed"
        | "cloud_task_message_not_retryable" => RefusalReason::MessageChanged,
        "cloud_workspace_unavailable" | "cloud_task_session_not_registered" => {
            RefusalReason::ConversationUnavailable
        }
        _ => RefusalReason::Other,
    }
}

fn reply(result: Result<Value, ApiError>) -> Reply {
    match result {
        Ok(acceptance) => match serde_json::from_value::<Receipt>(acceptance["message"].clone()) {
            Ok(receipt) => Reply::Receipt(receipt),
            Err(_) => Reply::None("answered without a receipt".into()),
        },
        Err(error) if error.status.is_client_error() => Reply::Refused(Refusal {
            reason: reason(error.code),
            code: error.code.into(),
            reference: None,
        }),
        Err(error) => Reply::None(error.code.into()),
    }
}

/// A message goes in. `shape` is what an older or another client would vary
/// while meaning the same message (today: the transport's command id); the
/// plan's dedupe is the message id alone, so it must not matter.
pub(super) async fn submit(
    control: &RuntimeControl,
    ids: &db::Ids,
    submit: &Submit,
    shape: u32,
    now: i64,
) -> Reply {
    let request = wire::Request {
        command_id: format!("submit:{shape}:{}", submit.message_id),
        session_id: ids.session.clone(),
        wake: wire::WakePolicy::PreserveSleep,
        action: wire::Action::Queue {
            queue_id: submit.message_id.clone(),
            message_id: submit.message_id.clone(),
            input: submit.content.clone().into_input(submit.settings.clone()),
            hold_for_turn_end: submit.intent == Intent::Queue,
            join_turn: submit.intent == Intent::JoinTurn,
        },
    };
    reply(
        control
            .task_command_submit(&ids.workspace, &ids.access(), request, now)
            .await,
    )
}

/// One act on a message. `key` is the act's own identity: a resend of the
/// same act carries the same key.
pub(super) async fn act(
    control: &RuntimeControl,
    ids: &db::Ids,
    message: &str,
    act: &Act,
    key: &str,
    now: i64,
    sent: &mut BTreeMap<String, wire::Request>,
) -> Reply {
    if let Some(request) = sent.get(key) {
        return reply(
            control
                .task_command_submit(&ids.workspace, &ids.access(), request.clone(), now)
                .await,
        );
    }
    let action = match &act.verb {
        Verb::Cancel => {
            // Today's request names the waiting row's revision.
            let revision: Option<i64> = sqlx::query_scalar("SELECT revision::bigint FROM zuse_rust_task_command_queue WHERE workspace_id=$1 AND session_id=$2 AND message_id=$3")
                .bind(&ids.workspace).bind(&ids.session).bind(message).fetch_optional(&control.pool).await.unwrap();
            wire::Action::Delete {
                queue_id: message.into(),
                revision: act.revision.or(revision).unwrap_or(1),
                lease_id: None,
            }
        }
        Verb::Retry => wire::Action::Retry {
            message_id: message.into(),
        },
        Verb::Dismiss => wire::Action::Dismiss {
            message_id: message.into(),
        },
        // Today's requests for a waiting message name the row's revision.
        Verb::Edit { content } => {
            // An edit replaces what the message says and nothing else: it
            // keeps the settings it was sent with.
            let stored: Option<(Value, Value)> = sqlx::query_as("SELECT to_jsonb(w),to_jsonb(q) FROM zuse_rust_task_command_queue q JOIN api_cloud_workspaces w USING(workspace_id) WHERE q.workspace_id=$1 AND q.session_id=$2 AND q.message_id=$3")
                .bind(&ids.workspace).bind(&ids.session).bind(message).fetch_optional(&control.pool).await.unwrap();
            let settings = stored
                .and_then(|(workspace, row)| stored_input(control, ids, &workspace, &row))
                .and_then(|input| input.run_selection);
            wire::Action::Edit {
                queue_id: message.into(),
                revision: act.revision.unwrap_or(0),
                input: (**content).clone().into_input(settings),
                lease_id: None,
            }
        }
        Verb::Move { to_index } => wire::Action::Move {
            queue_id: message.into(),
            revision: act.revision.unwrap_or(0),
            to_index: *to_index,
        },
        other => return Reply::None(format!("the model does not send {other:?}")),
    };
    let request = wire::Request {
        command_id: key.into(),
        session_id: ids.session.clone(),
        wake: wire::WakePolicy::PreserveSleep,
        action,
    };
    sent.insert(key.into(), request.clone());
    reply(
        control
            .task_command_submit(&ids.workspace, &ids.access(), request, now)
            .await,
    )
}

/// A person answers the question a turn waits on. An answer may start a
/// sleeping computer. Returns the server's acceptance, or its code.
pub(super) async fn answer(
    control: &RuntimeControl,
    ids: &db::Ids,
    key: &str,
    request: &str,
    now: i64,
) -> Result<Value, String> {
    let request = wire::Request {
        command_id: key.into(),
        session_id: ids.session.clone(),
        wake: wire::WakePolicy::ExplicitResume,
        action: wire::Action::Submit {
            message_id: format!("answer:{key}"),
            payload: zuse_protocol::session_commands::SessionCommandPayload::RespondInput {
                request_id: request.into(),
                answers: vec![],
            },
            attachments: vec![],
            based_on: None,
        },
    };
    control
        .task_command_submit(&ids.workspace, &ids.access(), request, now)
        .await
        .map_err(|error| error.code.to_owned())
}

/// What a leased command is: `run` for a turn, else the control's name, and
/// the request an answer answers.
pub(super) fn kind(opened: &Value) -> (String, Option<String>) {
    (
        opened["payload"]["kind"]
            .as_str()
            .unwrap_or("unknown")
            .to_owned(),
        opened["payload"]["requestId"].as_str().map(str::to_owned),
    )
}

/// How a command stands in the computer's mailbox.
pub(super) async fn command_state(
    control: &RuntimeControl,
    ids: &db::Ids,
    command: &str,
) -> Option<String> {
    sqlx::query_scalar(
        "SELECT state FROM zuse_rust_mailbox_commands WHERE workspace_id=$1 AND command_id=$2",
    )
    .bind(&ids.workspace)
    .bind(command)
    .fetch_optional(&control.pool)
    .await
    .unwrap()
}

/// The contract's records read. `since` and `ids` are the plan's; today only
/// the plain read exists.
pub(super) async fn read(
    control: &RuntimeControl,
    ids: &db::Ids,
    since: Option<i64>,
    wanted: &[String],
) -> Result<Vec<MessageRecord>, String> {
    if since.is_none() && wanted.is_empty() {
        return records(control, ids, &[]).await;
    }
    Err("the records read with `since` and `ids` is not built".into())
}

/// Every record a reader can reach for these ids, however old. Today one
/// read: the history's `messages`. With the records read: `since` paging,
/// then `ids` for the rest.
pub(super) async fn records(
    control: &RuntimeControl,
    ids: &db::Ids,
    _wanted: &[String],
) -> Result<Vec<MessageRecord>, String> {
    let page = control
        .task_history(&ids.access(), &ids.workspace, &ids.session, None)
        .await
        .map_err(|error| error.code.to_owned())?;
    serde_json::from_value(page["messages"].clone()).map_err(|error| error.to_string())
}

/// The revision of the conversation's settings, and what they are.
pub(super) async fn settings(control: &RuntimeControl, ids: &db::Ids) -> Value {
    match control
        .conversation_settings(&ids.workspace, &ids.access(), &ids.session)
        .await
    {
        Ok(view) => json!({"revision":view.revision,"settings":view.settings}),
        Err(error) => json!({"error":error.code}),
    }
}

/// One step of the worker that sends waiting messages.
pub(super) async fn drain(control: &RuntimeControl, ids: &db::Ids, now: i64) -> String {
    match control.work_task_drain_for(&ids.workspace, now).await {
        Ok(worked) => format!("worked={worked}"),
        Err(error) => format!("error={}", error.code),
    }
}

/// One step of the worker that ends turns that stopped reporting.
pub(super) async fn liveness(control: &RuntimeControl, now: i64) -> String {
    match control.stall_silent_turns_once(now).await {
        Ok(ended) => format!("ended={ended}"),
        Err(error) => format!("error={}", error.code),
    }
}

/// One step of the worker that sleeps a computer nothing else will.
pub(super) async fn backstop(control: &RuntimeControl, now: i64) -> String {
    match control.backstop_sleep_once(now).await {
        Ok(slept) => format!("slept={slept}"),
        Err(error) => format!("error={}", error.code),
    }
}

/// One step of the worker that releases files nobody needs any more.
pub(super) async fn sweep(control: &RuntimeControl, now: i64) -> String {
    match control.sweep_asset_releases_once(now).await {
        Ok(worked) => format!("worked={worked}"),
        Err(error) => format!("error={}", error.code),
    }
}

/// The hook the lifecycle worker calls when a pause completed
/// (`lifecycle/worker.rs`, under the same condition).
pub(super) async fn pause_completed(
    control: &RuntimeControl,
    ids: &db::Ids,
    pause: &str,
    now: i64,
) -> String {
    let mut tx = control.pool.begin().await.unwrap();
    let row: Value = sqlx::query_scalar(
        "SELECT to_jsonb(w) FROM api_cloud_workspaces w WHERE workspace_id=$1 FOR UPDATE",
    )
    .bind(&ids.workspace)
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    if row["request_config"]["rustWakeAfterPause"]["pauseOperationId"] != pause {
        return "no wake was asked for".into();
    }
    let woke = control
        .wake_after_pause_tx(&mut tx, &ids.workspace, pause, now)
        .await;
    tx.commit().await.unwrap();
    match woke {
        Ok(woke) => format!("woke={woke}"),
        Err(error) => format!("error={}", error.code),
    }
}

/// Upload one file the server holds (chunk, then commit). Both halves can be
/// repeated; `commit=false` stops after the chunk, as a client killed mid
/// upload does.
pub(super) async fn upload(
    control: &RuntimeControl,
    ids: &db::Ids,
    name: &str,
    commit: bool,
    now: i64,
) -> Result<Option<zuse_protocol::cloud_assets::Asset>, String> {
    use base64::Engine as _;
    let bytes = format!("bytes of {name}").into_bytes();
    let b64 = base64::engine::general_purpose::URL_SAFE_NO_PAD;
    let key = format!("workspace:{}", ids.workspace);
    control
        .workspace_asset_chunk(
            &ids.workspace,
            &ids.access(),
            zuse_protocol::cloud_assets::Chunk {
                idempotency_key: key.clone(),
                upload_id: name.into(),
                seq: 0,
                bytes: b64.encode(&bytes),
            },
            now,
        )
        .await
        .map_err(|error| error.code.to_owned())?;
    if !commit {
        return Ok(None);
    }
    let committed = control
        .workspace_asset_commit(
            &ids.workspace,
            &ids.access(),
            zuse_protocol::cloud_assets::Commit {
                idempotency_key: key,
                upload_id: name.into(),
                mime_type: "text/plain".into(),
                original_name: format!("{name}.txt"),
                size_bytes: bytes.len(),
                sha256: b64.encode(Sha256::digest(&bytes)),
            },
            now,
        )
        .await
        .map_err(|error| error.code.to_owned())?;
    serde_json::from_value(committed["asset"].clone())
        .map(Some)
        .map_err(|error| error.to_string())
}

// ------------------------------------------------------------- the computer

pub(super) fn lease_request(ids: &db::Ids) -> zuse_protocol::cloud_commands::LeaseRequest {
    zuse_protocol::cloud_commands::LeaseRequest {
        complete_swap_token: None,
        control_only: false,
        max_items: None,
        storage_incarnation_id: ids.disk.clone(),
        wait_ms: Some(0),
        after_revision: None,
        settings_after: None,
    }
}

pub(super) async fn lease(
    control: &RuntimeControl,
    ids: &db::Ids,
    now: i64,
) -> Result<Vec<zuse_protocol::cloud_commands::RuntimeLease>, String> {
    control
        .command_lease(&ids.workspace, &ids.credential, &lease_request(ids), now)
        .await
        // Leases that ran out unanswered are named again, to be answered.
        .map(|page| page.leases.into_iter().chain(page.expired).collect())
        .map_err(|error| error.code.to_owned())
}

/// What the computer reads of a leased command, as plain JSON.
pub(super) async fn open(
    control: &RuntimeControl,
    ids: &db::Ids,
    lease: &zuse_protocol::cloud_commands::RuntimeLease,
) -> Value {
    let wrapped: String = sqlx::query_scalar(
        "SELECT wrapped_transcript_key FROM api_cloud_workspaces WHERE workspace_id=$1",
    )
    .bind(&ids.workspace)
    .fetch_one(&control.pool)
    .await
    .unwrap();
    let key = control
        .master
        .open_transcript_key(&ids.owner, &ids.workspace, &wrapped)
        .unwrap();
    let key = zuse_cloud_runtime::mailbox::CommandKey::parse(&key).unwrap();
    serde_json::from_slice(&key.decrypt(&lease.command).unwrap()).unwrap()
}

pub(super) async fn ack(
    control: &RuntimeControl,
    ids: &db::Ids,
    command: &str,
    token: &str,
    fingerprint: &str,
    now: i64,
) -> Result<(), String> {
    control
        .command_ack(
            &ids.workspace,
            &ids.credential,
            &zuse_protocol::cloud_commands::RuntimeAcknowledgment {
                command_id: command.into(),
                lease_token: token.into(),
                fingerprint: fingerprint.into(),
                state: zuse_protocol::cloud_commands::AcknowledgmentState::Applied,
                category: None,
                result_iv: None,
                result_ciphertext: None,
            },
            now,
        )
        .await
        .map(|_| ())
        .map_err(|error| error.code.to_owned())
}

/// One report of the computer about a turn. `acted` is the plan's additive
/// field; the code under test has no place for it yet, so it is not sent.
pub(super) async fn report(
    control: &RuntimeControl,
    ids: &db::Ids,
    report: &computer::Report,
    fingerprint: &str,
    now: i64,
) -> Result<Value, String> {
    let progress = wire::Progress {
        command_id: report.command.clone(),
        fingerprint: fingerprint.into(),
        storage_incarnation_id: ids.disk.clone(),
        revision: report.revision,
        state: report.state,
        turn_id: None,
        error_code: report.code.map(str::to_owned),
        acted: report.acted,
    };
    control
        .task_command_progress(&ids.workspace, &ids.credential, &progress, now)
        .await
        .map_err(|error| error.code.to_owned())
}

/// The stored content and settings of a message, opened the way the server
/// opens it to send it.
pub(super) fn stored_input(
    control: &RuntimeControl,
    ids: &db::Ids,
    workspace: &Value,
    row: &Value,
) -> Option<wire::Input> {
    control.open_queue_input(workspace, &ids.session, row).ok()
}
