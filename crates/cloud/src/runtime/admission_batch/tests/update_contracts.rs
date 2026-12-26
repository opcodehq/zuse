//! Durable update contracts under the actual restricted application role.
use super::runtime_outdated::{computer, computer_model, run};
use super::runtime_updates::{CREDENTIAL, attach_runtime, attestation, register, sha};
use super::*;
use zuse_protocol::{
    cloud_commands::LeaseRequest, cloud_harness_updates as h, cloud_runtime_updates as u,
    cloud_task_commands as w,
};

pub(super) async fn ready(pool: &PgPool, id: &str, now: i64) {
    let extra = json!({"rustRuntimeStorage":{"storageIncarnationId":format!("disk:{id}")},"runtimeCredentialKeyThumbprint":"key","runtimeSigningKeyThumbprint":"sign","rustStorageEnrollment":{"phase":"committed","generation":1,"sourceSandboxId":format!("contract-{id}"),"storageIncarnationId":format!("disk:{id}"),"credentialKeyThumbprint":"key","signingKeyThumbprint":"sign","capabilities":caps().unwrap()}});
    sqlx::query("UPDATE api_cloud_workspaces SET state='ready',desired_state='ready',runtime_state='online',provider_sandbox_id=$3,request_config=request_config||$2 WHERE workspace_id=$1").bind(id).bind(extra).bind(format!("contract-{id}")).execute(pool).await.unwrap();
    attach_runtime(pool, id, &sha('1'), now).await;
}
pub(super) fn lease(id: &str) -> LeaseRequest {
    LeaseRequest {
        complete_swap_token: None,
        storage_incarnation_id: format!("disk:{id}"),
        control_only: false,
        max_items: None,
        wait_ms: Some(0),
        after_revision: None,
        settings_after: None,
    }
}
pub(super) fn caps() -> Option<Vec<Value>> {
    Some(vec![
        json!("rust-rpc-v1"),
        json!("rust-session-commands-v1"),
        json!(w::CAPABILITY),
        json!(h::CAPABILITY),
        json!(u::CAPABILITY),
    ])
}
pub(super) async fn pending(control: &RuntimeControl, id: &str, now: i64) -> h::HarnessDirective {
    control
        .harness_update_poll(
            id,
            CREDENTIAL,
            h::HarnessPoll {
                architecture: "x86_64".into(),
                agents: vec![h::AgentHarness {
                    agent: "codex".into(),
                    adapters: vec![h::adapter_for("codex").unwrap().into()],
                    current: Some(h::HarnessBinding {
                        sha256: None,
                        version: "0.166.0".into(),
                        state_format: "image-tested-v1".into(),
                    }),
                }],
            },
            now,
        )
        .await
        .unwrap()
        .directives
        .into_iter()
        .find(|d| d.artifact.bundle.agent == "codex")
        .expect("new Codex offer")
}
pub(super) fn adopted(
    d: &h::HarnessDirective,
    outcome: h::HarnessOutcome,
) -> h::HarnessAttestation {
    h::HarnessAttestation {
        update_id: Some(d.update_id.clone()),
        outcome,
        agent: "codex".into(),
        sha256: d.artifact.bundle.sha256.clone(),
        version: d.artifact.bundle.version.clone(),
        previous_sha256: None,
        error_code: Some("harness_update_probe_failed".into()),
    }
}
#[allow(clippy::too_many_arguments)]
pub(super) async fn exercise(
    control: &std::sync::Arc<RuntimeControl>,
    owner: &PgPool,
    pool: &PgPool,
    access: &crate::access::Access,
    master: &crate::crypto::MasterKey,
    plan: impl Fn(&str) -> Value,
    now: i64,
) {
    // A message submitted while commit holds the fence stays durable. The
    // fence expires in seconds even if the guest disappears after committing.
    let id = "swap-contract";
    computer(control, pool, access, master, plan(id), caps(), now).await;
    ready(owner, id, now).await;
    let fence = control
        .begin_update_swap(id, CREDENTIAL, "runtime", now)
        .await
        .unwrap()
        .unwrap();
    assert!(
        control
            .begin_update_swap(id, CREDENTIAL, "runtime", now + 1)
            .await
            .unwrap()
            .is_none()
    );
    control
        .task_command_submit(id, access, run(id, "during-swap", &[], false), now + 1)
        .await
        .unwrap();
    assert!(
        control
            .command_lease(id, CREDENTIAL, &lease(id), now + 2)
            .await
            .unwrap()
            .leases
            .is_empty()
    );
    assert_eq!(fence.expires_at, now + 5000);
    let page = control
        .command_lease(id, CREDENTIAL, &lease(id), fence.expires_at)
        .await
        .unwrap();
    assert_eq!(page.leases.len(), 1);
    let command = page.leases[0].command.command_id.clone();
    assert!(
        control
            .command_lease(id, CREDENTIAL, &lease(id), fence.expires_at + 1)
            .await
            .unwrap()
            .leases
            .is_empty()
    );
    control
        .task_command_submit(id, access, run(id, "during-swap", &[], false), now + 6000)
        .await
        .unwrap();
    let count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM zuse_rust_mailbox_commands WHERE workspace_id=$1")
            .bind(id)
            .fetch_one(pool)
            .await
            .unwrap();
    assert_eq!(count, 1, "same message is never duplicated");
    assert!(!command.is_empty());
    assert!(
        control
            .begin_update_swap(id, CREDENTIAL, "runtime", now + 6000)
            .await
            .unwrap()
            .is_none(),
        "leased command prevents swap"
    );

    // Backfill on an unsupported running layout is metadata only: no
    // provider exists in this registry, and command revisions stay valid.
    sqlx::query("INSERT INTO cloud_managed_bases(provider,release_id,artifact_id,architecture,capabilities,state,created_at) VALUES('boxd','unsupported-layout','fixture','x86_64','[]','verified',$1)").bind(now).execute(owner).await.unwrap();
    sqlx::query("UPDATE api_cloud_workspaces SET managed_release_id='unsupported-layout',request_config=request_config||'{\"providerConnectionId\":\"custom\"}'::jsonb WHERE workspace_id=$1").bind(id).execute(owner).await.unwrap();
    let revision: i64 =
        sqlx::query_scalar("SELECT revision FROM zuse_rust_mailboxes WHERE workspace_id=$1")
            .bind(id)
            .fetch_one(pool)
            .await
            .unwrap();
    let registry = crate::providers::registry::Registry::default();
    control.upgrade_runtime_launchers(&registry).await.unwrap();
    let config: Value =
        sqlx::query_scalar("SELECT request_config FROM api_cloud_workspaces WHERE workspace_id=$1")
            .bind(id)
            .fetch_one(pool)
            .await
            .unwrap();
    assert_eq!(config["rustRuntimeGateStatus"], "unsupported");
    control.upgrade_runtime_launchers(&registry).await.unwrap();
    let later: Value =
        sqlx::query_scalar("SELECT request_config FROM api_cloud_workspaces WHERE workspace_id=$1")
            .bind(id)
            .fetch_one(pool)
            .await
            .unwrap();
    assert_eq!(
        config["rustRuntimeGateRetryAfter"], later["rustRuntimeGateRetryAfter"],
        "backoff prevents repeated probes"
    );
    let current: i64 =
        sqlx::query_scalar("SELECT revision FROM zuse_rust_mailboxes WHERE workspace_id=$1")
            .bind(id)
            .fetch_one(pool)
            .await
            .unwrap();
    assert_eq!(
        current, revision,
        "backfill cannot invalidate concurrent commands"
    );

    // The INITIAL envelope waits for a model's pending CLI, then starts with
    // its original identity, without a second submit. Other models are unaffected.
    let key = ed25519_dalek::SigningKey::from_bytes(&[71; 32]);
    let file = crate::harness_bundles::signed_test_file(&key, "codex", &sha('8'), "0.177.3");
    file.register(
        owner,
        &key.verifying_key(),
        crate::harness_bundles::BundleState::Stable,
        now + 100,
    )
    .await
    .unwrap();
    for (id, fail) in [
        ("initial-cli-ready", false),
        ("initial-cli-failed", true),
        ("restore-cli-unknown", false),
    ] {
        computer_model(
            control,
            pool,
            access,
            master,
            plan(id),
            caps(),
            now,
            "gpt-6.3-astra",
            "first message",
        )
        .await;
        ready(owner, id, now).await;
        let d = pending(control, id, now + 1).await;
        if id == "restore-cli-unknown" {
            sqlx::query("DELETE FROM zuse_rust_harness_bindings WHERE workspace_id=$1")
                .bind(id)
                .execute(owner)
                .await
                .unwrap();
            assert_eq!(
                control
                    .command_lease(id, CREDENTIAL, &lease(id), now + 2)
                    .await
                    .unwrap()
                    .leases
                    .len(),
                1,
                "unknown CLI is allowed to try"
            );
            continue;
        }
        assert!(
            control
                .command_lease(id, CREDENTIAL, &lease(id), now + 2)
                .await
                .unwrap()
                .leases
                .is_empty()
        );
        let q = control
            .task_command_queue(id, access, &format!("session:{id}"))
            .await
            .unwrap();
        assert_eq!(q["queueError"], u::CODEX_UPDATING);
        assert_eq!(q["initialTurnError"], u::CODEX_UPDATING);
        let boundary = control
            .begin_update_swap(id, CREDENTIAL, "harness", now + 3)
            .await
            .unwrap()
            .expect("unsupported deferred message permits CLI adoption");
        control
            .end_update_swap(id, CREDENTIAL, &boundary.token, now + 3)
            .await
            .unwrap();
        if fail {
            control
                .harness_update_attest(
                    id,
                    CREDENTIAL,
                    adopted(&d, h::HarnessOutcome::Failed),
                    now + 4,
                )
                .await
                .unwrap();
            let retry = pending(control, id, now + 5).await;
            control
                .harness_update_attest(
                    id,
                    CREDENTIAL,
                    adopted(&retry, h::HarnessOutcome::Failed),
                    now + 6,
                )
                .await
                .unwrap();
            assert!(
                control
                    .command_lease(id, CREDENTIAL, &lease(id), now + 7)
                    .await
                    .unwrap()
                    .leases
                    .is_empty()
            );
            let q = control
                .task_command_queue(id, access, &format!("session:{id}"))
                .await
                .unwrap();
            assert_eq!(q["queueError"], u::RUNTIME_UPDATE_UNAVAILABLE);
            assert_eq!(q["initialTurnError"], u::RUNTIME_UPDATE_UNAVAILABLE);
        } else {
            control
                .harness_update_attest(
                    id,
                    CREDENTIAL,
                    adopted(&d, h::HarnessOutcome::Adopted),
                    now + 4,
                )
                .await
                .unwrap();
            assert_eq!(
                control
                    .command_lease(id, CREDENTIAL, &lease(id), now + 5)
                    .await
                    .unwrap()
                    .leases
                    .len(),
                1
            );
            assert!(
                control
                    .command_lease(id, CREDENTIAL, &lease(id), now + 6)
                    .await
                    .unwrap()
                    .leases
                    .is_empty()
            );
        }
        let count: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM zuse_rust_mailbox_commands WHERE workspace_id=$1",
        )
        .bind(id)
        .fetch_one(pool)
        .await
        .unwrap();
        assert_eq!(count, 1);
    }
    deadlines(control, owner, pool, access, master, &plan, now).await;
    late_pins(control, owner, pool, access, master, &plan, now).await;
    retried_swap_pin(control, owner, pool, access, master, plan, now).await;
}
#[allow(clippy::too_many_arguments)]
async fn deadlines(
    control: &std::sync::Arc<RuntimeControl>,
    owner: &PgPool,
    pool: &PgPool,
    access: &crate::access::Access,
    master: &crate::crypto::MasterKey,
    plan: impl Fn(&str) -> Value,
    now: i64,
) {
    let id = "progress-sleep-late";
    computer(control, pool, access, master, plan(id), caps(), now).await;
    ready(owner, id, now).await;
    let key = ed25519_dalek::SigningKey::from_bytes(&[61; 32]);
    let target = sha('9');
    register(owner, &key, &target, "99.0.0", None, now).await;
    let first = control
        .runtime_update_offer(id, CREDENTIAL, now)
        .await
        .unwrap()
        .directive
        .unwrap();
    let window = crate::runtime::runtime_updates::IN_FLIGHT_DEADLINE_MS;
    let deadline = |pool: PgPool, id: String, attempt: String| async move {
        sqlx::query_scalar::<_,i64>("SELECT deadline_at FROM zuse_rust_update_attempts WHERE workspace_id=$1 AND component='runtime' AND update_id=$2").bind(id).bind(attempt).fetch_one(&pool).await.unwrap()
    };
    for (step, bytes, phase) in [
        (1, 100, u::ProgressPhase::Downloading),
        (2, 200, u::ProgressPhase::Downloading),
        (3, 200, u::ProgressPhase::Staged),
        (4, 200, u::ProgressPhase::Swapped),
    ] {
        control
            .update_progress(
                id,
                CREDENTIAL,
                vec![u::UpdateProgress {
                    component: "runtime".into(),
                    update_id: first.update_id.clone(),
                    bytes_downloaded: bytes,
                    phase,
                }],
                now + step * 1000,
            )
            .await
            .unwrap();
        assert_eq!(
            deadline(pool.clone(), id.into(), first.update_id.clone()).await,
            now + step * 1000 + window
        );
    }
    control
        .update_progress(
            id,
            CREDENTIAL,
            vec![u::UpdateProgress {
                component: "runtime".into(),
                update_id: first.update_id.clone(),
                bytes_downloaded: 200,
                phase: u::ProgressPhase::Staged,
            }],
            now + 5000,
        )
        .await
        .unwrap();
    control
        .runtime_update_offer(id, CREDENTIAL, now + 6000)
        .await
        .unwrap();
    let end = deadline(pool.clone(), id.into(), first.update_id.clone()).await;
    assert_eq!(end, now + 4000 + window);
    sqlx::query("UPDATE api_cloud_workspaces SET state='paused',desired_state='paused',runtime_state='offline' WHERE workspace_id=$1").bind(id).execute(owner).await.unwrap();
    // A late byte report must not revive an already elapsed deadline even
    // in the interval before the background expiry sweep executes.
    control
        .update_progress(
            id,
            CREDENTIAL,
            vec![u::UpdateProgress {
                component: "runtime".into(),
                update_id: first.update_id.clone(),
                bytes_downloaded: 300,
                phase: u::ProgressPhase::Swapped,
            }],
            end + 1,
        )
        .await
        .unwrap();
    assert_eq!(
        deadline(pool.clone(), id.into(), first.update_id.clone()).await,
        end
    );
    control.expire_runtime_updates(end).await.unwrap();
    let state: String = sqlx::query_scalar(
        "SELECT state FROM zuse_rust_update_attempts WHERE workspace_id=$1 AND update_id=$2",
    )
    .bind(id)
    .bind(&first.update_id)
    .fetch_one(pool)
    .await
    .unwrap();
    assert_eq!(state, "expired");
    ready(owner, id, end).await;
    let second = control
        .runtime_update_offer(id, CREDENTIAL, end + 1)
        .await
        .unwrap()
        .directive
        .unwrap();
    assert_ne!(first.update_id, second.update_id);
    for _ in 0..2 {
        control
            .runtime_update_attest(
                id,
                CREDENTIAL,
                attestation(
                    u::Outcome::Failed,
                    Some(first.update_id.clone()),
                    &sha('1'),
                    &[],
                ),
                end + 2,
            )
            .await
            .unwrap();
    }
    let count:i32=sqlx::query_scalar("SELECT failures FROM zuse_rust_runtime_update_failures WHERE workspace_id=$1 AND sha256=$2").bind(id).bind(&target).fetch_one(pool).await.unwrap();
    assert_eq!(count, 1);
    control
        .expire_runtime_updates(end + 1 + window)
        .await
        .unwrap();
    ready(owner, id, end + 1 + window).await;
    let third = control
        .runtime_update_offer(id, CREDENTIAL, end + 2 + window)
        .await
        .unwrap()
        .directive
        .unwrap();
    assert_ne!(second.update_id, third.update_id);
    control
        .runtime_update_attest(
            id,
            CREDENTIAL,
            attestation(u::Outcome::Failed, Some(second.update_id), &sha('1'), &[]),
            end + 3 + window,
        )
        .await
        .unwrap();
    let count:i32=sqlx::query_scalar("SELECT failures FROM zuse_rust_runtime_update_failures WHERE workspace_id=$1 AND sha256=$2").bind(id).bind(&target).fetch_one(pool).await.unwrap();
    assert_eq!(count, 2);
    let offer = control
        .runtime_update_offer(id, CREDENTIAL, end + 4 + window)
        .await
        .unwrap();
    assert!(
        offer
            .directive
            .as_ref()
            .is_none_or(|d| d.artifact.release.sha256 != target),
        "two real failures stop the bad digest"
    );
}

/// A successful delayed report is useful too: recover the installed pin after
/// sleep, without allowing an old packet to undo a newer committed swap.
#[allow(clippy::too_many_arguments)]
async fn late_pins(
    control: &std::sync::Arc<RuntimeControl>,
    owner: &PgPool,
    pool: &PgPool,
    access: &crate::access::Access,
    master: &crate::crypto::MasterKey,
    plan: impl Fn(&str) -> Value,
    now: i64,
) {
    let id = "late-success-pin";
    computer(control, pool, access, master, plan(id), caps(), now).await;
    ready(owner, id, now).await;
    let first = control
        .runtime_update_offer(id, CREDENTIAL, now)
        .await
        .unwrap()
        .directive
        .unwrap();
    let end = now + crate::runtime::runtime_updates::IN_FLIGHT_DEADLINE_MS;
    control.expire_runtime_updates(end).await.unwrap();
    ready(owner, id, end).await;
    let retry = control
        .runtime_update_offer(id, CREDENTIAL, end + 1)
        .await
        .unwrap()
        .directive
        .unwrap();
    assert_ne!(first.update_id, retry.update_id);
    let target = first.artifact.release.sha256.clone();
    for outcome in [u::Outcome::Installed, u::Outcome::Committed] {
        control
            .runtime_update_attest(
                id,
                CREDENTIAL,
                attestation(
                    outcome,
                    Some(first.update_id.clone()),
                    &target,
                    &caps().unwrap(),
                ),
                end + 2,
            )
            .await
            .unwrap();
    }
    let config: Value =
        sqlx::query_scalar("SELECT request_config FROM api_cloud_workspaces WHERE workspace_id=$1")
            .bind(id)
            .fetch_one(pool)
            .await
            .unwrap();
    assert_eq!(config["runtimeRelease"]["sha256"], target);
    assert_ne!(config["runtimeRelease"]["provisional"], true);
    let key = ed25519_dalek::SigningKey::from_bytes(&[61; 32]);
    let newest = sha('7');
    register(owner, &key, &newest, "100.0.0", None, end + 3).await;
    let new = control
        .runtime_update_offer(id, CREDENTIAL, end + 4)
        .await
        .unwrap()
        .directive
        .unwrap();
    control
        .runtime_update_attest(
            id,
            CREDENTIAL,
            attestation(
                u::Outcome::Committed,
                Some(new.update_id.clone()),
                &newest,
                &caps().unwrap(),
            ),
            end + 5,
        )
        .await
        .unwrap();
    control
        .runtime_update_attest(
            id,
            CREDENTIAL,
            attestation(
                u::Outcome::Committed,
                Some(first.update_id.clone()),
                &target,
                &caps().unwrap(),
            ),
            end + 6,
        )
        .await
        .unwrap();
    let config: Value =
        sqlx::query_scalar("SELECT request_config FROM api_cloud_workspaces WHERE workspace_id=$1")
            .bind(id)
            .fetch_one(pool)
            .await
            .unwrap();
    assert_eq!(
        config["runtimeRelease"]["sha256"], newest,
        "late packet cannot undo newer committed runtime"
    );
    // Cold launch can fail after health/commit and after a newer offer was
    // issued. Rollback must repair the committed pin too, never a newer pin.
    control
        .runtime_update_attest(
            id,
            CREDENTIAL,
            attestation(
                u::Outcome::RolledBack,
                Some(first.update_id),
                &sha('1'),
                &caps().unwrap(),
            ),
            end + 7,
        )
        .await
        .unwrap();
    let config: Value =
        sqlx::query_scalar("SELECT request_config FROM api_cloud_workspaces WHERE workspace_id=$1")
            .bind(id)
            .fetch_one(pool)
            .await
            .unwrap();
    assert_eq!(config["runtimeRelease"]["sha256"], newest);
    control
        .runtime_update_attest(
            id,
            CREDENTIAL,
            attestation(
                u::Outcome::RolledBack,
                Some(new.update_id),
                &target,
                &caps().unwrap(),
            ),
            end + 8,
        )
        .await
        .unwrap();
    let config: Value =
        sqlx::query_scalar("SELECT request_config FROM api_cloud_workspaces WHERE workspace_id=$1")
            .bind(id)
            .fetch_one(pool)
            .await
            .unwrap();
    assert_eq!(
        config["runtimeRelease"]["sha256"], target,
        "failed cold launch restores the previously committed pin"
    );
}

#[allow(clippy::too_many_arguments)]
async fn retried_swap_pin(
    control: &std::sync::Arc<RuntimeControl>,
    owner: &PgPool,
    pool: &PgPool,
    access: &crate::access::Access,
    master: &crate::crypto::MasterKey,
    plan: impl Fn(&str) -> Value,
    now: i64,
) {
    let id = "retried-swap-pin";
    computer(control, pool, access, master, plan(id), caps(), now).await;
    ready(owner, id, now).await;
    let window = crate::runtime::runtime_updates::IN_FLIGHT_DEADLINE_MS;
    sqlx::query("UPDATE api_cloud_workspaces SET request_config=jsonb_set(request_config,'{runtimeCredentialExpiresAtMs}',to_jsonb($2::bigint)) WHERE workspace_id=$1").bind(id).bind(now+10*window).execute(owner).await.unwrap();
    let first = control
        .runtime_update_offer(id, CREDENTIAL, now)
        .await
        .unwrap()
        .directive
        .unwrap();
    let target = first.artifact.release.sha256;
    control
        .runtime_update_attest(
            id,
            CREDENTIAL,
            attestation(
                u::Outcome::Installed,
                Some(first.update_id.clone()),
                &target,
                &caps().unwrap(),
            ),
            now + 1,
        )
        .await
        .unwrap();
    let expired = now + 1 + window;
    control.expire_runtime_updates(expired).await.unwrap();
    let retry = control
        .runtime_update_offer(id, CREDENTIAL, expired + 1)
        .await
        .unwrap()
        .directive
        .unwrap();
    assert_ne!(first.update_id, retry.update_id);
    control
        .runtime_update_attest(
            id,
            CREDENTIAL,
            attestation(
                u::Outcome::Installed,
                Some(retry.update_id.clone()),
                &target,
                &caps().unwrap(),
            ),
            expired + 2,
        )
        .await
        .unwrap();
    let expired_again = expired + 2 + window;
    control.expire_runtime_updates(expired_again).await.unwrap();
    let third = control
        .runtime_update_offer(id, CREDENTIAL, expired_again + 1)
        .await
        .unwrap()
        .directive
        .unwrap();
    assert_ne!(retry.update_id, third.update_id);
    // An older rollback cannot undo the retry's provisional installation.
    control
        .runtime_update_attest(
            id,
            CREDENTIAL,
            attestation(
                u::Outcome::RolledBack,
                Some(first.update_id),
                &sha('1'),
                &caps().unwrap(),
            ),
            expired_again + 2,
        )
        .await
        .unwrap();
    let config: Value =
        sqlx::query_scalar("SELECT request_config FROM api_cloud_workspaces WHERE workspace_id=$1")
            .bind(id)
            .fetch_one(pool)
            .await
            .unwrap();
    assert_eq!(config["runtimeRelease"]["sha256"], target);
    assert_eq!(config["runtimeRelease"]["attemptId"], retry.update_id);
    // Its actual owner's late rollback repairs the pin even after a third
    // offer has replaced the latest-offer slot. It also stops that bad digest.
    control
        .runtime_update_attest(
            id,
            CREDENTIAL,
            attestation(
                u::Outcome::RolledBack,
                Some(retry.update_id),
                &sha('1'),
                &caps().unwrap(),
            ),
            expired_again + 3,
        )
        .await
        .unwrap();
    let config: Value =
        sqlx::query_scalar("SELECT request_config FROM api_cloud_workspaces WHERE workspace_id=$1")
            .bind(id)
            .fetch_one(pool)
            .await
            .unwrap();
    assert_eq!(config["runtimeRelease"]["sha256"], sha('1'));
    let offered = control
        .runtime_update_offer(id, CREDENTIAL, expired_again + 4)
        .await
        .unwrap();
    assert!(
        offered
            .directive
            .is_none_or(|d| d.artifact.release.sha256 != target)
    );
}
