//! Actual restricted-role regressions for swap holds, delivery and rollout.
use super::runtime_outdated::{computer, computer_model, run};
use super::runtime_updates::{CREDENTIAL, sha};
use super::update_contracts::{adopted, caps, lease, pending, ready};
use super::*;
use sqlx::Row;
use zuse_protocol::{
    cloud_harness_updates as h, cloud_runtime_updates as u, cloud_task_commands as w,
};
#[allow(clippy::too_many_arguments)]
pub(super) async fn exercise(
    control: &std::sync::Arc<RuntimeControl>,
    canary: &std::sync::Arc<RuntimeControl>,
    owner: &PgPool,
    pool: &PgPool,
    access: &crate::access::Access,
    master: &crate::crypto::MasterKey,
    plan: impl Fn(&str) -> Value,
    now: i64,
) {
    followers_resume_after_cli_swap(control, owner, pool, access, master, &plan, now).await;
    release_and_restart_deliver_without_safety_timer(
        control, owner, pool, access, master, &plan, now,
    )
    .await;
    trigger_ignores_temp_shadow(owner).await;
    cold_boot_invalidates_server_confirmation(control, owner, pool, access, master, &plan, now)
        .await;
    let key = ed25519_dalek::SigningKey::from_bytes(&[61; 32]);
    let digest = sha('6');
    crate::runtime_releases::signed_test_file(&key, &digest, "200.0.0")
        .register(
            owner,
            &key.verifying_key(),
            crate::runtime_releases::ReleaseState::Canary,
            now,
        )
        .await
        .unwrap();
    let id = "runtime-canary-review";
    computer(control, pool, access, master, plan(id), caps(), now).await;
    ready(owner, id, now).await;
    assert!(
        control
            .runtime_update_offer(id, CREDENTIAL, now)
            .await
            .unwrap()
            .directive
            .is_none_or(|d| d.artifact.release.sha256 != digest)
    );
    assert_eq!(
        canary
            .runtime_update_offer(id, CREDENTIAL, now + 1)
            .await
            .unwrap()
            .directive
            .unwrap()
            .artifact
            .release
            .sha256,
        digest
    );
}
#[allow(clippy::too_many_arguments)]
async fn followers_resume_after_cli_swap(
    control: &std::sync::Arc<RuntimeControl>,
    owner: &PgPool,
    pool: &PgPool,
    access: &crate::access::Access,
    master: &crate::crypto::MasterKey,
    plan: &impl Fn(&str) -> Value,
    now: i64,
) {
    let id = "review-update-followers";
    computer_model(
        control,
        pool,
        access,
        master,
        plan(id),
        caps(),
        now,
        "gpt-6.3-astra",
        "first",
    )
    .await;
    ready(owner, id, now).await;
    let directive = pending(control, id, now).await;
    assert!(
        control
            .command_lease(id, CREDENTIAL, &lease(id), now + 1)
            .await
            .unwrap()
            .leases
            .is_empty()
    );
    // A supported direct follower is durably accepted with no update code.
    control
        .task_command_submit(
            id,
            access,
            run(id, "review-direct-follower", &[], false),
            now + 2,
        )
        .await
        .unwrap();
    // A CLI-dependent send is queued even without queueWhileWaiting. The
    // desktop must never have to resend it under a new identity.
    let mut third = run(id, "review-queued-follower", &[], false);
    if let w::Action::Submit {
        payload: zuse_protocol::session_commands::SessionCommandPayload::Run { request, .. },
        ..
    } = &mut third.action
    {
        request.model = Some("gpt-6.3-astra".into());
    }
    let queued = control
        .task_command_submit(id, access, third, now + 3)
        .await
        .unwrap();
    assert_eq!(queued["waitingFor"], u::CODEX_UPDATING);
    assert_eq!(queued["queuedItemId"], "review-queued-follower-message");
    assert_eq!(queued["durablyAdmitted"], true);
    for code in [
        u::CODEX_UPDATING,
        u::CODEX_UPDATE_REQUIRED,
        u::RUNTIME_UPDATE_UNAVAILABLE,
        u::RUNTIME_UPDATING,
    ] {
        sqlx::query("UPDATE zuse_rust_task_command_execution SET error_code=$2 WHERE workspace_id=$1 AND command_id=$3").bind(id).bind(code).bind(format!("launch:{id}")).execute(owner).await.unwrap();
        for component in ["runtime", "harness"] {
            let fence = control
                .begin_update_swap(id, CREDENTIAL, component, now + 4)
                .await
                .unwrap()
                .expect("waiting followers are not executing");
            control
                .end_update_swap(id, CREDENTIAL, &fence.token, now + 5)
                .await
                .unwrap();
        }
    }
    sqlx::query("UPDATE zuse_rust_task_command_execution SET error_code=$2 WHERE workspace_id=$1 AND command_id=$3").bind(id).bind(u::CODEX_UPDATING).bind(format!("launch:{id}")).execute(owner).await.unwrap();
    let before = control.mailbox_revision(id).await.unwrap();
    control
        .harness_update_attest(
            id,
            CREDENTIAL,
            adopted(&directive, h::HarnessOutcome::Adopted),
            now + 6,
        )
        .await
        .unwrap();
    assert!(
        control.mailbox_revision(id).await.unwrap() > before,
        "adoption emits a fresh guest hint"
    );
    for expected in [format!("launch:{id}"), "review-direct-follower".into()] {
        let page = control
            .command_lease(id, CREDENTIAL, &lease(id), now + 7)
            .await
            .unwrap();
        assert_eq!(page.leases.len(), 1);
        assert_eq!(page.leases[0].command.command_id, expected);
        sqlx::query("UPDATE zuse_rust_task_command_execution SET state='completed' WHERE workspace_id=$1 AND command_id=$2").bind(id).bind(&expected).execute(owner).await.unwrap();
        sqlx::query("UPDATE zuse_rust_mailbox_commands SET state='applied' WHERE workspace_id=$1 AND command_id=$2").bind(id).bind(&expected).execute(owner).await.unwrap();
    }
    for review in [false, true] {
        sqlx::query(
            "UPDATE zuse_rust_task_command_sessions SET queue_paused=$2 WHERE workspace_id=$1",
        )
        .bind(id)
        .bind(!review)
        .execute(owner)
        .await
        .unwrap();
        sqlx::query("UPDATE zuse_rust_task_command_queue SET edit_lease_hash=CASE WHEN $2 THEN 'review' END,edit_expires_at=CASE WHEN $2 THEN $3::bigint END WHERE workspace_id=$1").bind(id).bind(review).bind(now+60000).execute(owner).await.unwrap();
        let fence = control
            .begin_update_swap(id, CREDENTIAL, "harness", now + 8)
            .await
            .unwrap()
            .expect("paused/review-held queue does not block swap");
        control
            .end_update_swap(id, CREDENTIAL, &fence.token, now + 8)
            .await
            .unwrap();
    }
    sqlx::query("UPDATE zuse_rust_task_command_queue SET edit_lease_hash=NULL,edit_expires_at=NULL WHERE workspace_id=$1").bind(id).execute(owner).await.unwrap();
    sqlx::query(
        "UPDATE zuse_rust_task_command_drains SET next_attempt_at=$2 WHERE workspace_id=$1",
    )
    .bind(id)
    .bind(now + 9)
    .execute(owner)
    .await
    .unwrap();
    control.work_task_drain_for(id, now + 10).await.unwrap();
    let page = control
        .command_lease(id, CREDENTIAL, &lease(id), now + 11)
        .await
        .unwrap();
    assert_eq!(
        page.leases.len(),
        1,
        "queued follower resumes without a resend"
    );
}
#[allow(clippy::too_many_arguments)]
async fn release_and_restart_deliver_without_safety_timer(
    control: &std::sync::Arc<RuntimeControl>,
    owner: &PgPool,
    pool: &PgPool,
    access: &crate::access::Access,
    master: &crate::crypto::MasterKey,
    plan: &impl Fn(&str) -> Value,
    now: i64,
) {
    for restart in [false, true] {
        let id = if restart {
            "review-restart-hint"
        } else {
            "review-release-hint"
        };
        computer(control, pool, access, master, plan(id), caps(), now).await;
        ready(owner, id, now).await;
        let fence = control
            .begin_update_swap(id, CREDENTIAL, "runtime", now)
            .await
            .unwrap()
            .unwrap();
        control
            .task_command_submit(id, access, run(id, id, &[], false), now + 1)
            .await
            .unwrap();
        let empty = control
            .command_lease(id, CREDENTIAL, &lease(id), now + 2)
            .await
            .unwrap();
        assert!(empty.leases.is_empty());
        assert!(empty.swap_retry_after_ms.unwrap() <= 1000);
        let before = control.mailbox_revision(id).await.unwrap();
        let mut request = lease(id);
        if restart {
            request.complete_swap_token = Some(fence.token);
        } else {
            control
                .end_update_swap(id, CREDENTIAL, &fence.token, now + 3)
                .await
                .unwrap();
            assert!(control.mailbox_revision(id).await.unwrap() > before);
        }
        let page = control
            .command_lease(id, CREDENTIAL, &request, now + 4)
            .await
            .unwrap();
        assert_eq!(
            page.leases.len(),
            1,
            "delivered before five-second expiry / sixty-second timer"
        );
        let held: i64 =
            sqlx::query_scalar("SELECT count(*) FROM zuse_rust_update_swaps WHERE workspace_id=$1")
                .bind(id)
                .fetch_one(pool)
                .await
                .unwrap();
        assert_eq!(held, 0);
    }
}
async fn trigger_ignores_temp_shadow(owner: &PgPool) {
    let mut tx = owner.begin().await.unwrap();
    sqlx::raw_sql("CREATE TEMP TABLE zuse_rust_update_attempts (LIKE zuse_staging.zuse_rust_update_attempts INCLUDING ALL) ON COMMIT DROP; SET LOCAL search_path=pg_temp,zuse_staging,pg_catalog;").execute(&mut *tx).await.unwrap();
    sqlx::query("UPDATE zuse_staging.zuse_rust_runtime_updates SET update_id='search-path-review',state='downloading' WHERE workspace_id='progress-sleep-late'").execute(&mut *tx).await.unwrap();
    let real:i64=sqlx::query_scalar("SELECT count(*) FROM zuse_staging.zuse_rust_update_attempts WHERE update_id='search-path-review'").fetch_one(&mut *tx).await.unwrap();
    assert_eq!(real, 1);
    let fake: i64 = sqlx::query_scalar("SELECT count(*) FROM pg_temp.zuse_rust_update_attempts")
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    assert_eq!(fake, 0);
    tx.rollback().await.unwrap();
}

#[allow(clippy::too_many_arguments)]
async fn cold_boot_invalidates_server_confirmation(
    control: &std::sync::Arc<RuntimeControl>,
    owner: &PgPool,
    pool: &PgPool,
    access: &crate::access::Access,
    master: &crate::crypto::MasterKey,
    plan: &impl Fn(&str) -> Value,
    now: i64,
) {
    let id = "review-reset-launcher";
    computer(control, pool, access, master, plan(id), caps(), now).await;
    ready(owner, id, now).await;
    sqlx::query("UPDATE api_cloud_workspaces SET request_config=request_config||$2 WHERE workspace_id=$1")
        .bind(id).bind(json!({"rustVerifiedRuntimeGate":{"version":2},"rustRuntimeGateBootVerified":true,"rustRuntimeGateStatus":"verified"})).execute(owner).await.unwrap();
    let revision: i64 =
        sqlx::query_scalar("SELECT revision FROM api_cloud_workspaces WHERE workspace_id=$1")
            .bind(id)
            .fetch_one(owner)
            .await
            .unwrap();
    control
        .report_launcher_verification(id, CREDENTIAL, false, now + 1)
        .await
        .unwrap();
    let config: Value =
        sqlx::query_scalar("SELECT request_config FROM api_cloud_workspaces WHERE workspace_id=$1")
            .bind(id)
            .fetch_one(owner)
            .await
            .unwrap();
    assert!(config.get("rustVerifiedRuntimeGate").is_none());
    assert_eq!(config["rustRuntimeGateBootVerified"], false);
    assert_eq!(config["rustRuntimeGateStatus"], "unconfirmed");
    let fleet = sqlx::query(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../infra/cloud/update-fleet.sql"
    )))
    .fetch_all(owner)
    .await
    .unwrap();
    let reset = fleet
        .iter()
        .find(|r| {
            r.get::<String, _>("workspace_id") == id && r.get::<String, _>("component") == "runtime"
        })
        .unwrap();
    assert_eq!(reset.get::<String, _>("launcher_state"), "unconfirmed");
    assert_eq!(reset.get::<String, _>("launcher_boot_verified"), "false");
    let unsupported = fleet
        .iter()
        .find(|r| {
            r.get::<String, _>("workspace_id") == "swap-contract"
                && r.get::<String, _>("component") == "runtime"
        })
        .unwrap();
    assert_eq!(
        unsupported.get::<String, _>("launcher_needs_recreation"),
        "true"
    );
    assert_eq!(
        unsupported.get::<String, _>("launcher_state"),
        "unsupported"
    );
    assert_eq!(
        revision,
        sqlx::query_scalar::<_, i64>(
            "SELECT revision FROM api_cloud_workspaces WHERE workspace_id=$1"
        )
        .bind(id)
        .fetch_one(owner)
        .await
        .unwrap()
    );
}
