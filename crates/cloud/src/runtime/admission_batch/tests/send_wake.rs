//! A send is never refused because of what the computer is doing. Every
//! foreground send asks to wake; whatever state the computer is in, the
//! message is admitted and waits for a runtime that can take it:
//!
//! ```text
//! setup (running)        ─▶ waits for setup to finish
//! setup (failed)         ─▶ waits; Retry stays offered
//! setup (network failed) ─▶ waits; setup restarts by itself
//! pausing                ─▶ waits; the computer wakes when the pause completes
//! resuming               ─▶ waits for the resume
//! paused, resume failed  ─▶ wakes again (the Resume button's rule)
//! restarting (Retry)     ─▶ waits for the restart
//! pause not settled      ─▶ queued; the wake is tried again
//! ```
//!
//! Before this, all but "resuming" answered 409
//! `cloud_lifecycle_transition_unavailable` (or "quiescence required" after a
//! failed resume) and the desktop showed the raw code.
use super::runtime_outdated::{admitted, computer, run};
use super::*;
use zuse_protocol::{cloud_lifecycle, cloud_task_commands as w};

/// A computer whose runtime enrolled its storage, in `state`/`desired`.
pub(super) async fn enrolled(owner: &PgPool, id: &str, state: &str, desired: &str, extra: Value) {
    let disk = format!("disk:{id}");
    let mut config = json!({
        "runtimeGeneration":1, "gatewayEpoch":1,
        "runtimeCredentialKeyThumbprint":"key", "runtimeSigningKeyThumbprint":"signing",
        "rustRuntimeStorage":{"storageIncarnationId":disk},
        "rustStorageEnrollment":{"phase":"committed","generation":1,"sourceSandboxId":format!("machine:{id}"),
            "storageIncarnationId":disk,"credentialKeyThumbprint":"key","signingKeyThumbprint":"signing",
            "capabilities":[cloud_lifecycle::CAPABILITY]},
    });
    for (key, value) in extra.as_object().unwrap() {
        config[key] = value.clone();
    }
    sqlx::query("UPDATE api_cloud_workspaces SET state=$2,desired_state=$3,provider_sandbox_id='machine:'||$1,runtime_state='offline',request_config=request_config||$4 WHERE workspace_id=$1")
        .bind(id).bind(state).bind(desired).bind(config).execute(owner).await.unwrap();
    sqlx::query(
        "UPDATE zuse_rust_task_command_execution SET state='completed' WHERE workspace_id=$1",
    )
    .bind(id)
    .execute(owner)
    .await
    .unwrap();
}

pub(super) async fn lifecycle_op(
    owner: &PgPool,
    id: &str,
    op: &str,
    action: &str,
    phase: &str,
    now: i64,
) {
    sqlx::query("INSERT INTO zuse_rust_lifecycle_operations(operation_id,workspace_id,command_id,generation,source_machine_id,storage_incarnation_id,action,phase,created_at,updated_at) VALUES($1,$2,$3,1,'machine:'||$2,$4,$5,$6,$7,$7)")
        .bind(op).bind(id).bind(format!("fixture:{op}")).bind(format!("disk:{id}")).bind(action).bind(phase).bind(now).execute(owner).await.unwrap();
}

pub(super) async fn row(pool: &PgPool, id: &str) -> Value {
    sqlx::query_scalar("SELECT to_jsonb(w) FROM api_cloud_workspaces w WHERE workspace_id=$1")
        .bind(id)
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn mailbox_state(pool: &PgPool, id: &str, cid: &str) -> Option<String> {
    sqlx::query_scalar(
        "SELECT state FROM zuse_rust_mailbox_commands WHERE workspace_id=$1 AND command_id=$2",
    )
    .bind(id)
    .bind(cid)
    .fetch_optional(pool)
    .await
    .unwrap()
}

pub(super) async fn wakes(pool: &PgPool, id: &str) -> Vec<(String, String)> {
    sqlx::query_as("SELECT action,phase FROM zuse_rust_lifecycle_operations WHERE workspace_id=$1 AND command_id LIKE 'task-wake:%' ORDER BY created_at")
        .bind(id)
        .fetch_all(pool)
        .await
        .unwrap()
}

/// Send one foreground message (the desktop always asks to wake).
async fn send(
    control: &std::sync::Arc<RuntimeControl>,
    access: &crate::access::Access,
    id: &str,
    cid: &str,
    now: i64,
) -> Result<Value, ApiError> {
    let mut request = run(id, cid, &[], false);
    request.wake = w::WakePolicy::ExplicitResume;
    // The desktop shows server-queued messages, so it asks to queue while waiting.
    let queue = crate::runtime::task_commands::Submit {
        queue_while_waiting: true,
        slack: false,
        agent: false,
    };
    control
        .task_command_submit_with(id, access, request, queue, now)
        .await
}

pub(super) async fn exercise(
    control: &std::sync::Arc<RuntimeControl>,
    owner: &PgPool,
    pool: &PgPool,
    access: &crate::access::Access,
    master: &crate::crypto::MasterKey,
    plan: impl Fn(&str) -> Value,
    now: i64,
) {
    let caps = vec![
        json!("rust-rpc-v1"),
        json!("rust-session-commands-v1"),
        json!(w::CAPABILITY),
        json!(w::DIRECT_UPLOADS_CAPABILITY),
        json!(w::MESSAGE_ACCESS_MODE_CAPABILITY),
    ];
    let new = |id: &'static str| {
        let plan = plan(id);
        let caps = caps.clone();
        async move { computer(control, pool, access, master, plan, Some(caps), now).await }
    };

    // Setup still running: the message waits for it.
    let id = "send-during-setup";
    new(id).await;
    enrolled(owner, id, "setup", "ready", json!({})).await;
    let accepted = send(control, access, id, "setup-send", now).await.unwrap();
    assert_eq!(accepted["durablyAdmitted"], true);
    assert_eq!(accepted["wake"]["state"], "setup");
    assert!(admitted(pool, id, "setup-send").await);
    assert_eq!(
        mailbox_state(pool, id, "setup-send").await.as_deref(),
        Some("waiting-for-runtime")
    );
    assert!(
        wakes(pool, id).await.is_empty(),
        "setup is never woken again"
    );

    // Setup failed for a reason a restart can't fix by itself: the message
    // waits and Retry stays the user's choice.
    let id = "send-after-failed-setup";
    new(id).await;
    enrolled(
        owner,
        id,
        "setup",
        "ready",
        json!({"preparation":{"repository":{"state":"failed","errorCode":"repository_preparation_failed"}}}),
    )
    .await;
    sqlx::query("UPDATE api_cloud_workspaces SET status_code='repository_preparation_failed' WHERE workspace_id=$1")
        .bind(id).execute(owner).await.unwrap();
    let accepted = send(control, access, id, "failed-setup-send", now)
        .await
        .unwrap();
    assert_eq!(accepted["wake"]["state"], "setup");
    assert_eq!(
        mailbox_state(pool, id, "failed-setup-send")
            .await
            .as_deref(),
        Some("waiting-for-runtime")
    );
    let repairs: i64 =
        sqlx::query_scalar("SELECT count(*) FROM zuse_rust_runtime_repairs WHERE workspace_id=$1")
            .bind(id)
            .fetch_one(pool)
            .await
            .unwrap();
    assert_eq!(repairs, 0);

    // Setup failed because GitHub was unreachable: the send restarts setup
    // (what Retry does) and the message waits for the restarted runtime.
    let id = "send-after-network-failed-setup";
    new(id).await;
    let operation = "65903f35-0c6d-4c67-89ae-1d5cab4f27b8";
    let code = zuse_protocol::cloud_computers::REPOSITORY_NETWORK_UNAVAILABLE;
    enrolled(owner, id, "setup", "ready", json!({
        "rustRuntimeRepairVersion":1, "rustRuntimeSupervisorVersion":1,
        "rustPreparationVersion":1, "rustAllocationOperationId":operation,
        "rustPreparationIngress":{"version":1,"operationId":operation,"generation":1,
            "sourceMachineId":format!("machine:{id}"),"storageIncarnationId":format!("disk:{id}"),"connectedAt":10},
        "preparation":{"repository":{"operationId":operation,"state":"failed",
            "errorCode":code,"startedAt":10,"updatedAt":20}},
    })).await;
    sqlx::query("UPDATE api_cloud_workspaces SET status_code=$2,runtime_state='connecting' WHERE workspace_id=$1")
        .bind(id).bind(code).execute(owner).await.unwrap();
    let accepted = send(control, access, id, "network-setup-send", now)
        .await
        .unwrap();
    assert_eq!(accepted["wake"]["state"], "restarting");
    let current = row(pool, id).await;
    assert_eq!(current["status_code"], "runtime-repair-quiescing");
    assert_eq!(
        current["request_config"]["rustRuntimeRepair"]["phase"],
        "quiescing"
    );
    assert!(admitted(pool, id, "network-setup-send").await);
    // A second send while that restart runs is queued for it (shown as
    // "Restarting computer"); no second restart.
    let accepted = send(control, access, id, "network-setup-send-2", now + 1)
        .await
        .unwrap();
    assert_eq!(accepted["wake"]["state"], "restarting");
    assert_eq!(accepted["state"], "queued");
    assert_eq!(
        accepted["waitingFor"],
        zuse_protocol::cloud_runtime_updates::RESTARTING
    );
    // A client that can't show server-queued messages is still told why.
    let mut old_client = run(id, "network-setup-old-client", &[], false);
    old_client.wake = w::WakePolicy::ExplicitResume;
    assert_eq!(
        control
            .task_command_submit(id, access, old_client, now + 1)
            .await
            .unwrap_err()
            .code,
        "runtime_repair_attention_required"
    );
    let repairs: i64 =
        sqlx::query_scalar("SELECT count(*) FROM zuse_rust_runtime_repairs WHERE workspace_id=$1")
            .bind(id)
            .fetch_one(pool)
            .await
            .unwrap();
    assert_eq!(repairs, 1);

    // Pausing (the idle timer fired as the user sent): the message waits and
    // the computer wakes as soon as the pause completes.
    let id = "send-while-pausing";
    new(id).await;
    let pause = "pause-in-flight";
    lifecycle_op(owner, id, pause, "pause", "quiescing", now).await;
    enrolled(
        owner,
        id,
        "pausing",
        "paused",
        json!({"rustLifecycleOperation":{"id":pause,"action":"pause","phase":"quiescing"}}),
    )
    .await;
    let accepted = send(control, access, id, "pausing-send", now)
        .await
        .unwrap();
    assert_eq!(accepted["wake"]["state"], "waking-after-pause");
    assert_eq!(
        mailbox_state(pool, id, "pausing-send").await.as_deref(),
        Some("waiting-for-runtime")
    );
    let current = row(pool, id).await;
    assert_eq!(current["state"], "pausing", "the pause is not cut short");
    assert_eq!(
        current["request_config"]["rustWakeAfterPause"]["pauseOperationId"],
        pause
    );
    // The pause completes; the worker wakes the computer in that transaction.
    sqlx::query("UPDATE zuse_rust_lifecycle_operations SET phase='paused' WHERE operation_id=$1")
        .bind(pause)
        .execute(owner)
        .await
        .unwrap();
    sqlx::query("UPDATE api_cloud_workspaces SET state='paused',request_config=jsonb_set(request_config,'{rustLifecycleOperation,phase}','\"paused\"') WHERE workspace_id=$1")
        .bind(id).execute(owner).await.unwrap();
    let mut tx = pool.begin().await.unwrap();
    assert!(
        control
            .wake_after_pause_tx(&mut tx, id, pause, now + 5)
            .await
            .unwrap()
    );
    tx.commit().await.unwrap();
    let current = row(pool, id).await;
    assert_eq!(current["state"], "provisioning");
    assert_eq!(current["desired_state"], "ready");
    assert_eq!(
        current["request_config"]["rustLifecycleOperation"]["action"],
        "resume"
    );
    assert!(current["request_config"]["rustWakeAfterPause"].is_null());
    assert_eq!(wakes(pool, id).await, [("resume".into(), "waking".into())]);
    // Another pause completing later does not wake it again.
    let mut tx = pool.begin().await.unwrap();
    assert!(
        !control
            .wake_after_pause_tx(&mut tx, id, pause, now + 6)
            .await
            .unwrap()
    );
    tx.rollback().await.unwrap();

    // Resuming: the message waits for the resume already under way.
    let id = "send-while-resuming";
    new(id).await;
    let resume = "resume-in-flight";
    lifecycle_op(owner, id, resume, "resume", "waking", now).await;
    enrolled(
        owner,
        id,
        "provisioning",
        "ready",
        json!({"rustLifecycleOperation":{"id":resume,"action":"resume","phase":"waking"}}),
    )
    .await;
    let accepted = send(control, access, id, "resuming-send", now)
        .await
        .unwrap();
    assert_eq!(accepted["wake"]["state"], "starting");
    assert!(wakes(pool, id).await.is_empty());

    // A resume that could not start the computer: a send tries again, as the
    // Resume button does, instead of "quiescence required" forever.
    let id = "send-after-failed-resume";
    new(id).await;
    let failed = "resume-failed";
    lifecycle_op(owner, id, failed, "resume", "waking", now).await;
    enrolled(
        owner,
        id,
        "paused",
        "paused",
        json!({"rustLifecycleOperation":{"id":failed,"action":"resume","phase":"waking"}}),
    )
    .await;
    sqlx::query("INSERT INTO zuse_rust_jobs(job_id,idempotency_key,kind,resource_id,resource_generation,payload,state,due_at,last_error_code,created_at,updated_at) VALUES($1,$1,$2,$3,1,$4,'failed',0,'cloud_lifecycle_timed_out',$5,$5)")
        .bind(format!("job:{failed}")).bind(super::super::super::lifecycle::JOB_KIND).bind(id)
        .bind(json!({"operationId":failed})).bind(now).execute(owner).await.unwrap();
    let accepted = send(control, access, id, "failed-resume-send", now)
        .await
        .unwrap();
    assert_eq!(accepted["wake"]["state"], "waking");
    assert_eq!(row(pool, id).await["state"], "provisioning");
    assert_eq!(wakes(pool, id).await, [("resume".into(), "waking".into())]);

    // A pause that is neither complete nor a failed resume can't wake yet:
    // the message is kept and its wake is tried again (`intern_sends`).
    let id = "send-while-unsettled";
    new(id).await;
    let unsettled = "pause-unsettled";
    lifecycle_op(owner, id, unsettled, "pause", "quiesced", now).await;
    enrolled(
        owner,
        id,
        "paused",
        "paused",
        json!({"rustLifecycleOperation":{"id":unsettled,"action":"pause","phase":"quiesced"}}),
    )
    .await;
    let kept = send(control, access, id, "unsettled-send", now)
        .await
        .unwrap();
    assert_eq!(kept["state"], "queued");
    assert_eq!(kept["wake"]["state"], "held");
    assert!(admitted(pool, id, "unsettled-send").await);
}
