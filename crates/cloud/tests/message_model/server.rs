//! The only file that names the server's functions. Everything else speaks
//! the contract of `crates/protocol/src/messages.rs` (Submit, Act, Receipt,
//! Refusal, Records) and reaches the server through its three message
//! routes: `message_submit`, `message_act`, `message_records`.
use super::*;
use zuse_protocol::messages::{
    Act, Intent, MAX_READ, MessageRecord, ReadQuery, Receipt, Records, Refusal, Submit,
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

fn reply<T>(
    result: Result<T, ApiError>,
    message: &str,
    receipt: impl Fn(T) -> Option<Receipt>,
) -> Reply {
    match result {
        Ok(answer) => match receipt(answer) {
            Some(receipt) => Reply::Receipt(receipt),
            None => Reply::None("answered without a receipt".into()),
        },
        // The server's own table says which errors are refusals.
        Err(error) => match messages::refusal::refusal_of(&error, Some(message)) {
            Some(refusal) => Reply::Refused(refusal),
            None => Reply::None(error.code.into()),
        },
    }
}

/// The request shape of an app that names its queued message by a queue id
/// other than the message id.
pub(super) const OWN_QUEUE_ID: u32 = 9;

/// A request of a released app that is not a message: it pauses the queue,
/// or takes, renews or finishes an edit of a waiting message.
pub(super) async fn old_app(
    control: &RuntimeControl,
    ids: &db::Ids,
    command: &str,
    action: Value,
    now: i64,
) -> Result<Value, String> {
    let action: wire::Action =
        serde_json::from_value(action).map_err(|error| format!("harness: {error}"))?;
    let request = wire::Request {
        command_id: command.into(),
        session_id: ids.session.clone(),
        wake: wire::WakePolicy::PreserveSleep,
        action,
    };
    control
        .task_command_submit(&ids.workspace, &ids.access(), request, now)
        .await
        .map_err(|error| error.code.to_owned())
}

/// Whether the conversation's queue reads as paused.
pub(super) async fn paused(control: &RuntimeControl, ids: &db::Ids) -> Result<bool, String> {
    let query = ReadQuery {
        since: None,
        ids: None,
        limit: None,
    };
    Ok(page(control, ids, &query).await?.paused.is_some())
}

/// A message goes in. `shape` 0 is the message route. Any other is the
/// request a released app sends for the same message (its own command id):
/// the plan's dedupe is the message id alone, so it must not matter.
pub(super) async fn submit(
    control: &RuntimeControl,
    ids: &db::Ids,
    submit: &Submit,
    shape: u32,
    now: i64,
) -> Reply {
    let id = submit.message_id.clone();
    if shape == 0 {
        return reply(
            control
                .message_submit(
                    &ids.workspace,
                    &ids.access(),
                    &ids.session,
                    submit.clone(),
                    now,
                )
                .await,
            &id,
            Some,
        );
    }
    let request = wire::Request {
        command_id: format!("submit:{shape}:{id}"),
        session_id: ids.session.clone(),
        wake: wire::WakePolicy::PreserveSleep,
        action: wire::Action::Queue {
            // Older apps gave a queued message a queue id of its own.
            queue_id: if shape == OWN_QUEUE_ID {
                format!("q:{id}")
            } else {
                id.clone()
            },
            message_id: id.clone(),
            input: submit.content.clone().into_input(submit.settings.clone()),
            hold_for_turn_end: submit.intent == Intent::Queue,
            join_turn: submit.intent == Intent::JoinTurn,
        },
    };
    reply(
        control
            .task_command_submit(&ids.workspace, &ids.access(), request, now)
            .await,
        &id,
        |acceptance| serde_json::from_value(acceptance["message"].clone()).ok(),
    )
}

/// A message an agent sends into the conversation: a worker thread's report
/// to its Intern (`report=true`), or an agent of another conversation. It
/// enters where every message does, with its origin.
pub(super) async fn agent(
    control: &RuntimeControl,
    ids: &db::Ids,
    message: &str,
    text: &str,
    report: bool,
    now: i64,
) -> Reply {
    let content = zuse_protocol::messages::Content {
        text: text.into(),
        ..Default::default()
    };
    let request = wire::Request {
        command_id: format!("agent:{message}"),
        session_id: ids.session.clone(),
        wake: wire::WakePolicy::PreserveSleep,
        action: wire::Action::Queue {
            queue_id: message.into(),
            message_id: message.into(),
            input: content.into_input(None),
            hold_for_turn_end: true,
            join_turn: false,
        },
    };
    let origin = if report {
        messages::Origin::Report
    } else {
        messages::Origin::Thread
    };
    reply(
        control
            .task_command_submit_with(&ids.workspace, &ids.access(), request, origin, now)
            .await,
        message,
        |acceptance| serde_json::from_value(acceptance["message"].clone()).ok(),
    )
}

/// One act on a message, through the act route. An act has no identity of
/// its own: a resend is the same bytes.
pub(super) async fn act(
    control: &RuntimeControl,
    ids: &db::Ids,
    message: &str,
    act: &Act,
    now: i64,
) -> Reply {
    reply(
        control
            .message_act(
                &ids.workspace,
                &ids.access(),
                &ids.session,
                message,
                act,
                now,
            )
            .await,
        message,
        Some,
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

async fn page(
    control: &RuntimeControl,
    ids: &db::Ids,
    query: &ReadQuery,
) -> Result<Records, String> {
    control
        .message_records(&ids.workspace, &ids.access(), &ids.session, query)
        .await
        .map_err(|error| error.code.to_owned())
}

/// The contract's records read: plain, the changes `since` a revision (read
/// on while the server says there is more), or the records of `wanted` ids.
pub(super) async fn read(
    control: &RuntimeControl,
    ids: &db::Ids,
    since: Option<i64>,
    wanted: &[String],
) -> Result<Vec<MessageRecord>, String> {
    let mut records = vec![];
    if wanted.is_empty() {
        let mut since = since;
        // A read that says `more` and moves nowhere would never end.
        for _ in 0..64 {
            let page = page(
                control,
                ids,
                &ReadQuery {
                    since,
                    ids: None,
                    limit: None,
                },
            )
            .await?;
            records.extend(page.records);
            if !page.more {
                return Ok(records);
            }
            if since.is_none() || since >= Some(page.revision) {
                return Err(format!(
                    "the read since {since:?} says there is more and names revision {}",
                    page.revision
                ));
            }
            since = Some(page.revision);
        }
        return Err("the read never ends".into());
    }
    for named in wanted.chunks(MAX_READ) {
        let query = ReadQuery {
            since,
            ids: Some(named.join(",")),
            limit: None,
        };
        records.extend(page(control, ids, &query).await?.records);
    }
    Ok(records)
}

/// Every record a reader can reach for these ids, however old: the plain
/// read, then the ids it did not answer by name.
pub(super) async fn records(
    control: &RuntimeControl,
    ids: &db::Ids,
    wanted: &[String],
) -> Result<Vec<MessageRecord>, String> {
    let mut records = read(control, ids, None, &[]).await?;
    let rest: Vec<String> = wanted
        .iter()
        .filter(|id| !records.iter().any(|record| &record.message_id == *id))
        .cloned()
        .collect();
    if !rest.is_empty() {
        records.extend(read(control, ids, None, &rest).await?);
    }
    Ok(records)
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
/// The longest a computer may stay awake with nothing happening, and then
/// some: past it the server puts the computer to sleep.
pub(super) fn quiet_limit(control: &RuntimeControl) -> i64 {
    control.max_quiet_awake_ms()
        + crate::runtime::lifecycle::backstop::BACKSTOP_GRACE_MS
        + 600_000
}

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
/// (`lifecycle/worker.rs`).
pub(super) async fn pause_completed(
    control: &RuntimeControl,
    ids: &db::Ids,
    pause: &str,
    now: i64,
) -> String {
    let mut tx = control.pool.begin().await.unwrap();
    sqlx::query("SELECT 1 FROM api_cloud_workspaces WHERE workspace_id=$1 FOR UPDATE")
        .bind(&ids.workspace)
        .execute(&mut *tx)
        .await
        .unwrap();
    let woke = control
        .wake_when_paused_tx(&mut tx, &ids.workspace, pause, now)
        .await;
    tx.commit().await.unwrap();
    match woke {
        Ok(woke) => format!("woke={woke}"),
        Err(error) => format!("error={}", error.code),
    }
}

/// The status a completed pause leaves (the worker's own words).
pub(super) const PAUSED_STATUS: &str = super::super::lifecycle::PAUSED_STATUS_SQL;

/// What the lifecycle worker does with a resume that could not start the
/// computer (`settle_failed_resume`): it hands the computer to a pause, which
/// keeps the failure as its status.
pub(super) async fn resume_failed(
    control: &RuntimeControl,
    ids: &db::Ids,
    resume: &str,
    code: &str,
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
    let generation: i64 = sqlx::query_scalar(
        "SELECT generation FROM zuse_rust_lifecycle_operations WHERE operation_id=$1",
    )
    .bind(resume)
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    let settled = super::super::lifecycle::settle_to_sleep(
        &mut tx,
        &row,
        generation,
        Some(resume),
        &format!("resume-failed:{resume}"),
        code,
        now,
    )
    .await;
    tx.commit().await.unwrap();
    match settled {
        Ok(sleeping) => format!("sleeping={sleeping}"),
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

/// One report of the computer about a turn.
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
        // A turn that runs names itself: a message can join it by that name.
        turn_id: (!matches!(
            report.state,
            wire::ExecutionState::Queued | wire::ExecutionState::Starting
        ))
        .then(|| format!("turn-of-{}", report.command)),
        error_code: report.code.map(str::to_owned),
        acted: report.acted,
    };
    control
        .task_command_progress(&ids.workspace, &ids.credential, &progress, now)
        .await
        .map_err(|error| error.code.to_owned())
}

/// The computer tells the server of a turn it started itself, before its
/// first report about it.
pub(super) async fn self_started(
    control: &RuntimeControl,
    ids: &db::Ids,
    turn: &computer::Turn,
    now: i64,
) -> Result<Value, String> {
    let told = messages::SelfStarted {
        command_id: turn.command.clone(),
        session_id: ids.session.clone(),
        message_id: turn.seen_as.clone(),
        automation_id: "nightly".into(),
        text: turn.text.clone(),
        fingerprint: turn.fingerprint.clone(),
        storage_incarnation_id: ids.disk.clone(),
    };
    control
        .self_started_turn(&ids.workspace, &ids.credential, &told, now)
        .await
        .map_err(|error| error.code.to_owned())
}

/// The computer of a runtime from before that says only that a turn it
/// started itself is running.
pub(super) async fn activity(control: &RuntimeControl, ids: &db::Ids, now: i64) -> String {
    match control
        .runtime_activity(&ids.workspace, &ids.credential, now)
        .await
    {
        Ok(()) => "taken".into(),
        Err(error) => format!("error={}", error.code),
    }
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
