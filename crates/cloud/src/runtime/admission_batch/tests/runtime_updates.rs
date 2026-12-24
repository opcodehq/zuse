//! In-place runtime updates end to end against the restricted role: an
//! operator registers signed releases, a message that needs a newer runtime
//! demands one, the runtime polls, swaps and attests, and the same message is
//! then admitted.
use super::runtime_outdated::{admitted, computer, enqueued, run};
use super::*;
use zuse_protocol::{cloud_runtime_updates as u, cloud_task_commands as w};

pub(super) const FILE: &str = "/home/zuse/.zuse-data/uploads/a/shot.png";
pub(super) const CREDENTIAL: &str = "workspace_runtime_fixture_credential";

pub(super) fn sha(c: char) -> String {
    c.to_string().repeat(64)
}

pub(super) async fn register(
    owner: &PgPool,
    key: &ed25519_dalek::SigningKey,
    sha: &str,
    version: &str,
    names: Option<Vec<&str>>,
    now: i64,
) {
    let mut file = crate::runtime_releases::signed_test_file(key, sha, version);
    file.bootstrap_capabilities = names.map(|n| n.into_iter().map(str::to_owned).collect());
    file.register(
        owner,
        &key.verifying_key(),
        crate::runtime_releases::ReleaseState::Staging,
        now,
    )
    .await
    .unwrap();
    // These tests are about updating to a stable release, not promoting one:
    // promotion needs a verified base that boots the release (ROLL-10,
    // `managed_bases/stable_runtime.rs`), so the fixture moves the row itself.
    sqlx::query("UPDATE zuse_rust_runtime_releases SET state='stable' WHERE sha256=$1")
        .bind(sha)
        .execute(owner)
        .await
        .unwrap();
}

/// Give the computer a live runtime credential and a pinned runtime.
pub(super) async fn attach_runtime(owner: &PgPool, id: &str, runtime: &str, now: i64) {
    let hash: String = Sha256::digest(CREDENTIAL.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    sqlx::query("UPDATE api_cloud_workspaces SET runtime_credential_hash=$2,request_config=request_config||jsonb_build_object('runtimeCredentialExpiresAtMs',$3::bigint,'runtimeRelease',jsonb_build_object('sha256',$4::text,'version','1.0.0','appliedAt',0)) WHERE workspace_id=$1")
        .bind(id)
        .bind(hash)
        .bind(now + 3_600_000)
        .bind(runtime)
        .execute(owner)
        .await
        .unwrap();
}

async fn config(pool: &PgPool, id: &str) -> Value {
    sqlx::query_scalar("SELECT request_config FROM api_cloud_workspaces WHERE workspace_id=$1")
        .bind(id)
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn status(control: &RuntimeControl, pool: &PgPool, id: &str) -> u::UpdateStatus {
    let row: Value =
        sqlx::query_scalar("SELECT to_jsonb(w) FROM api_cloud_workspaces w WHERE workspace_id=$1")
            .bind(id)
            .fetch_one(pool)
            .await
            .unwrap();
    control.runtime_update_status(&row).await.unwrap()
}

/// REGRESSION GUARD for "Downloading forever": an in-flight update on a
/// paused computer that stops reporting resolves to a visible failure, not
/// counted against the release, and the next poll starts a new attempt.
/// Leaves the original attempt in flight again for the caller.
async fn in_flight_deadline(
    control: &RuntimeControl,
    owner: &PgPool,
    pool: &PgPool,
    id: &str,
    update_id: &str,
    offered: i64,
) {
    use crate::runtime::runtime_updates::{IN_FLIGHT_DEADLINE_MS, TIMED_OUT};
    let saved: (String, String, String, i64) = sqlx::query_as("SELECT state,desired_state,runtime_state,updated_at FROM api_cloud_workspaces WHERE workspace_id=$1").bind(id).fetch_one(owner).await.unwrap();
    let started: i64 = sqlx::query_scalar(
        "SELECT offered_at FROM zuse_rust_runtime_updates WHERE workspace_id=$1",
    )
    .bind(id)
    .fetch_one(owner)
    .await
    .unwrap();
    let late = started + IN_FLIGHT_DEADLINE_MS;
    let refreshed = control
        .runtime_update_offer(id, CREDENTIAL, offered + 600_000)
        .await
        .unwrap()
        .directive
        .unwrap();
    assert_eq!(refreshed.update_id, update_id);
    // Asleep: it doesn't poll, and swaps a staged update on its next start.
    sqlx::query("UPDATE api_cloud_workspaces SET state='paused',desired_state='paused',runtime_state='offline' WHERE workspace_id=$1").bind(id).execute(owner).await.unwrap();
    // Neither the URL refresh nor the sleep resets the deadline.
    assert_eq!(control.expire_runtime_updates(late - 2).await.unwrap(), 0);
    assert_eq!(
        status(control, pool, id).await.state,
        u::UpdateState::Downloading
    );
    assert_eq!(control.expire_runtime_updates(late).await.unwrap(), 1);
    let timed_out = status(control, pool, id).await;
    assert_eq!(timed_out.state, u::UpdateState::Failed);
    assert_eq!(timed_out.error_code.as_deref(), Some(TIMED_OUT));
    let failures: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM zuse_rust_runtime_update_failures WHERE workspace_id=$1",
    )
    .bind(id)
    .fetch_one(owner)
    .await
    .unwrap();
    assert_eq!(failures, 0, "a silent guest is not a bad release");
    assert_eq!(control.expire_runtime_updates(late).await.unwrap(), 0);
    sqlx::query("UPDATE api_cloud_workspaces SET state='ready',desired_state='ready',runtime_state='online' WHERE workspace_id=$1").bind(id).execute(owner).await.unwrap();
    // A late explicit failure still consumes exactly one failure after expiry.
    let current = config(pool, id).await;
    let serving = current["runtimeRelease"]["sha256"].as_str().unwrap();
    for _ in 0..2 {
        control
            .runtime_update_attest(
                id,
                CREDENTIAL,
                attestation(u::Outcome::Failed, Some(update_id.into()), serving, &[]),
                late,
            )
            .await
            .unwrap();
    }
    let failures: i32 = sqlx::query_scalar(
        "SELECT failures FROM zuse_rust_runtime_update_failures WHERE workspace_id=$1",
    )
    .bind(id)
    .fetch_one(owner)
    .await
    .unwrap();
    assert_eq!(
        failures, 1,
        "late reports count once, including duplicate delivery"
    );
    // Isolate this expiry regression from the caller's failure-budget scenario.
    sqlx::query("DELETE FROM zuse_rust_runtime_update_failures WHERE workspace_id=$1")
        .bind(id)
        .execute(owner)
        .await
        .unwrap();
    // The next poll is the retry: a new attempt.
    let retry = control
        .runtime_update_offer(id, CREDENTIAL, late + 1)
        .await
        .unwrap()
        .directive
        .expect("offered again after the timeout");
    assert_ne!(retry.update_id, update_id);
    assert_eq!(
        status(control, pool, id).await.state,
        u::UpdateState::Downloading
    );
    sqlx::query("DELETE FROM zuse_rust_update_attempts WHERE workspace_id=$1")
        .bind(id)
        .execute(owner)
        .await
        .unwrap();
    sqlx::query("UPDATE zuse_rust_runtime_updates SET update_id=$2,urgency='now',state='downloading',error_code=NULL,attested_at=NULL WHERE workspace_id=$1").bind(id).bind(update_id).execute(owner).await.unwrap();
    sqlx::query("UPDATE api_cloud_workspaces SET state=$2,desired_state=$3,runtime_state=$4 WHERE workspace_id=$1").bind(id).bind(&saved.0).bind(&saved.1).bind(&saved.2).execute(owner).await.unwrap();
}

pub(super) fn attestation(
    outcome: u::Outcome,
    update_id: Option<String>,
    serving: &str,
    capabilities: &[Value],
) -> u::RuntimeAttestation {
    u::RuntimeAttestation {
        update_id,
        outcome,
        sha256: serving.into(),
        version: "1.1.0".into(),
        capabilities: capabilities
            .iter()
            .map(|c| c.as_str().unwrap().to_owned())
            .collect(),
        previous_sha256: None,
        error_code: (outcome != u::Outcome::Committed).then(|| "runtime_update_rolled_back".into()),
    }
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
    let key = ed25519_dalek::SigningKey::from_bytes(&[61; 32]);
    let (old, new) = (sha('1'), sha('2'));
    // The application role reads the registry but can never write it.
    assert!(
        !sqlx::query_scalar::<_, bool>(
            "SELECT has_table_privilege(current_user,'zuse_rust_runtime_releases','INSERT')"
        )
        .fetch_one(pool)
        .await
        .unwrap()
    );
    // A release signed by any other key is refused before anything is written.
    let forged = crate::runtime_releases::signed_test_file(
        &ed25519_dalek::SigningKey::from_bytes(&[62; 32]),
        &new,
        "1.1.0",
    );
    let refused = forged
        .register(
            owner,
            &key.verifying_key(),
            crate::runtime_releases::ReleaseState::Stable,
            now,
        )
        .await
        .unwrap_err();
    assert_eq!(refused.code, "runtime_release_signature_invalid");
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM zuse_rust_runtime_releases")
            .fetch_one(pool)
            .await
            .unwrap(),
        0
    );
    register(owner, &key, &old, "1.0.0", None, now - 10).await;
    register(
        owner,
        &key,
        &new,
        "1.1.0",
        Some(vec![
            "rust-rpc-v1",
            w::DIRECT_UPLOADS_CAPABILITY,
            w::MESSAGE_ACCESS_MODE_CAPABILITY,
            u::CAPABILITY,
        ]),
        now,
    )
    .await;
    // Registration is idempotent; a changed release under the same digest is not.
    register(
        owner,
        &key,
        &new,
        "1.1.0",
        Some(vec![
            "rust-rpc-v1",
            w::DIRECT_UPLOADS_CAPABILITY,
            w::MESSAGE_ACCESS_MODE_CAPABILITY,
            u::CAPABILITY,
        ]),
        now,
    )
    .await;
    let mut changed = crate::runtime_releases::signed_test_file(&key, &new, "1.1.0");
    changed.compressed_size_bytes += 1;
    assert_eq!(
        changed
            .register(
                owner,
                &key.verifying_key(),
                crate::runtime_releases::ReleaseState::Stable,
                now,
            )
            .await
            .unwrap_err()
            .code,
        "runtime_release_immutable"
    );

    let old_caps = vec![
        json!("rust-rpc-v1"),
        json!("rust-session-commands-v1"),
        json!(w::CAPABILITY),
        json!(u::CAPABILITY),
    ];
    let mut new_caps = old_caps.clone();
    new_caps.push(json!(w::DIRECT_UPLOADS_CAPABILITY));
    new_caps.push(json!(w::MESSAGE_ACCESS_MODE_CAPABILITY));
    new_caps.push(json!("capability-this-server-does-not-know-v1"));

    // 0. A computer whose runtime has not started yet (no bootstrap receipt)
    // is judged by the runtime its base boots: on a base booting `new`, a
    // message with files and another access mode is admitted at once; on a
    // base booting `old`, it is refused as before (staging 2026-12-16: a new
    // cloud Intern's first call, made seconds before the first bootstrap).
    for (base, runtime) in [
        ("zuse-base-not-started-current", &new),
        ("zuse-base-not-started-old", &old),
    ] {
        sqlx::query("INSERT INTO cloud_managed_bases(provider,release_id,artifact_id,architecture,capabilities,state,created_at,runtime_manifest) VALUES('boxd',$1,'not-started-artifact','x86_64','[]','verified',$2,$3)")
            .bind(base)
            .bind(now)
            .bind(json!({"manifest":{"commandAdmission":{"runtimeSha256":runtime}}}))
            .execute(owner)
            .await
            .unwrap();
        let id = base.trim_start_matches("zuse-base-");
        computer(control, pool, access, master, plan(id), None, now).await;
        sqlx::query("UPDATE api_cloud_workspaces SET provider='boxd',managed_release_id=$2 WHERE workspace_id=$1")
            .bind(id)
            .bind(base)
            .execute(owner)
            .await
            .unwrap();
        let sent = control
            .task_command_submit(
                id,
                access,
                run(id, &format!("{id}-files-and-mode"), &[FILE], true),
                now,
            )
            .await;
        if runtime == &new {
            sent.unwrap();
            assert!(admitted(pool, id, &format!("{id}-files-and-mode")).await);
        } else {
            assert_eq!(sent.unwrap_err().code, u::RUNTIME_UPDATE_UNAVAILABLE);
        }
    }

    // 1. Demand, offer, a rollback, a retry, commit, then the message runs.
    let id = "runtime-updatable";
    computer(
        control,
        pool,
        access,
        master,
        plan(id),
        Some(old_caps.clone()),
        now,
    )
    .await;
    attach_runtime(owner, id, &old, now).await;
    assert_eq!(
        status(control, pool, id).await.state,
        u::UpdateState::Pending
    );
    let before = enqueued(pool, id).await;
    let files = format!("{id}-files");
    let refused = control
        .task_command_submit(id, access, run(id, &files, &[FILE], false), now)
        .await
        .unwrap_err();
    assert_eq!(refused.code, u::RUNTIME_UPDATING);
    assert_eq!(refused.status, axum::http::StatusCode::CONFLICT);
    assert!(!admitted(pool, id, &files).await);
    assert_eq!(enqueued(pool, id).await, before);
    let urgency: (String, String) =
        sqlx::query_as("SELECT urgency,state FROM zuse_rust_runtime_updates WHERE workspace_id=$1")
            .bind(id)
            .fetch_one(pool)
            .await
            .unwrap();
    assert_eq!(urgency, ("now".into(), "pending".into()));
    let pending = status(control, pool, id).await;
    assert_eq!(pending.state, u::UpdateState::Pending);
    assert!(pending.update_id.is_some());

    let offer = control
        .runtime_update_offer(id, CREDENTIAL, now + 1)
        .await
        .unwrap();
    let directive = offer.directive.expect("an update is offered");
    assert_eq!(directive.urgency, u::Urgency::Now);
    assert_eq!(Some(&directive.update_id), pending.update_id.as_ref());
    assert_eq!(directive.artifact.release.sha256, new);
    assert_eq!(directive.artifact.release.version, "1.1.0");
    assert!(directive.artifact.url.starts_with(&format!(
        "https://account.r2.example.test/zuse-runtime/runtime/x86_64/{new}.zst?"
    )));
    assert_eq!(
        directive.artifact.url_expires_at,
        (now + 1) / 1000 * 1000 + 600_000
    );
    // The signature in the offer verifies with the release key.
    use base64::Engine as _;
    let signature: [u8; 64] = base64::engine::general_purpose::STANDARD
        .decode(&directive.artifact.signature)
        .unwrap()
        .try_into()
        .unwrap();
    key.verifying_key()
        .verify_strict(
            &directive.artifact.release.signing_bytes(),
            &ed25519_dalek::Signature::from_bytes(&signature),
        )
        .unwrap();
    assert_eq!(
        status(control, pool, id).await.state,
        u::UpdateState::Downloading
    );
    // A wrong credential is fenced like every runtime route.
    assert_eq!(
        control
            .runtime_update_offer(id, "workspace_runtime_wrong", now + 1)
            .await
            .unwrap_err()
            .code,
        "workspace_runtime_fenced"
    );
    in_flight_deadline(control, owner, pool, id, &directive.update_id, now + 1).await;

    // The swapping runtime reports the binary installed before restarting:
    // the pin follows the file on disk (provisional), so a retained start
    // before the new runtime commits verifies the right binary.
    let before_config = config(pool, id).await;
    let before_install = before_config["runtimeRelease"].clone();
    let mut installed = attestation(
        u::Outcome::Installed,
        Some(directive.update_id.clone()),
        &new,
        &old_caps,
    );
    installed.previous_sha256 = Some(old.clone());
    installed.error_code = None;
    control
        .runtime_update_attest(id, CREDENTIAL, installed, now + 2)
        .await
        .unwrap();
    let provisional = config(pool, id).await;
    assert_eq!(provisional["runtimeRelease"]["sha256"], new);
    assert_eq!(provisional["runtimeRelease"]["provisional"], true);
    // A report that names no attempt never moves the pin.
    let mut anonymous = attestation(u::Outcome::Installed, None, &old, &old_caps);
    anonymous.error_code = None;
    control
        .runtime_update_attest(id, CREDENTIAL, anonymous, now + 2)
        .await
        .unwrap();
    assert_eq!(config(pool, id).await["runtimeRelease"]["sha256"], new);
    assert_eq!(
        provisional["runtimeBootstrapReceipt"]["capabilities"],
        before_config["runtimeBootstrapReceipt"]["capabilities"],
        "capabilities change only on commit"
    );
    assert_eq!(
        status(control, pool, id).await.state,
        u::UpdateState::Downloading
    );

    control
        .runtime_update_attest(
            id,
            CREDENTIAL,
            attestation(
                u::Outcome::RolledBack,
                Some(directive.update_id.clone()),
                &old,
                &old_caps,
            ),
            now + 2,
        )
        .await
        .unwrap();
    // The restored runtime's report moves the provisional pin back to it.
    let reverted = config(pool, id).await["runtimeRelease"].clone();
    assert_eq!(reverted["sha256"], old);
    assert_eq!(before_install["sha256"], old);
    assert!(reverted["provisional"].is_null());
    let rolled = status(control, pool, id).await;
    assert_eq!(rolled.state, u::UpdateState::RolledBack);
    assert_eq!(
        rolled.error_code.as_deref(),
        Some("runtime_update_rolled_back")
    );
    // A retry is a new background attempt.
    let retry = control
        .runtime_update_offer(id, CREDENTIAL, now + 3)
        .await
        .unwrap()
        .directive
        .unwrap();
    assert_ne!(retry.update_id, directive.update_id);
    assert_eq!(retry.urgency, u::Urgency::Background);

    control
        .runtime_update_attest(
            id,
            CREDENTIAL,
            attestation(
                u::Outcome::Committed,
                Some(retry.update_id.clone()),
                &new,
                &new_caps,
            ),
            now + 4,
        )
        .await
        .unwrap();
    let stored = config(pool, id).await;
    assert_eq!(stored["runtimeRelease"]["sha256"], new);
    assert!(stored["runtimeRelease"]["provisional"].is_null());
    assert_eq!(stored["runtimeRelease"]["version"], "1.1.0");
    assert_eq!(stored["runtimeRelease"]["previousSha256"], old);
    assert_eq!(stored["runtimeRelease"]["appliedAt"], now + 4);
    assert_eq!(
        stored["runtimeBootstrapReceipt"]["capabilities"],
        json!(new_caps)
    );
    // The bootstrap fence is untouched.
    assert_eq!(stored["runtimeBootstrapReceipt"]["workspaceId"], id);
    let committed = status(control, pool, id).await;
    assert_eq!(committed.state, u::UpdateState::Committed);
    assert_eq!(committed.update_id, Some(retry.update_id));
    assert!(
        control
            .runtime_update_offer(id, CREDENTIAL, now + 5)
            .await
            .unwrap()
            .directive
            .is_none()
    );
    let again = format!("{id}-files-after-update");
    control
        .task_command_submit(id, access, run(id, &again, &[FILE], true), now + 6)
        .await
        .unwrap();
    assert!(admitted(pool, id, &again).await);
    assert_eq!(enqueued(pool, id).await, before + 1);
    // An attestation for a digest nobody registered is refused.
    assert_eq!(
        control
            .runtime_update_attest(
                id,
                CREDENTIAL,
                attestation(u::Outcome::Committed, None, &sha('9'), &new_caps),
                now + 7,
            )
            .await
            .unwrap_err()
            .code,
        "cloud_runtime_release_unknown"
    );

    // 2. Update support but already on the newest release: nothing to install.
    let id = "runtime-updatable-on-newest";
    computer(
        control,
        pool,
        access,
        master,
        plan(id),
        Some(old_caps.clone()),
        now,
    )
    .await;
    attach_runtime(owner, id, &new, now).await;
    let refused = control
        .task_command_submit(
            id,
            access,
            run(id, &format!("{id}-files"), &[FILE], false),
            now,
        )
        .await
        .unwrap_err();
    assert_eq!(refused.code, u::RUNTIME_UPDATE_UNAVAILABLE);
    assert_eq!(
        status(control, pool, id).await.state,
        u::UpdateState::Current
    );

    // 3. No update support at all.
    let id = "runtime-not-updatable";
    let mut without = old_caps.clone();
    without.retain(|c| c != u::CAPABILITY);
    computer(control, pool, access, master, plan(id), Some(without), now).await;
    attach_runtime(owner, id, &old, now).await;
    let refused = control
        .task_command_submit(id, access, run(id, &format!("{id}-mode"), &[], true), now)
        .await
        .unwrap_err();
    assert_eq!(refused.code, u::RUNTIME_UPDATE_UNAVAILABLE);
    assert!(
        sqlx::query_scalar::<_, Option<String>>(
            "SELECT urgency FROM zuse_rust_runtime_updates WHERE workspace_id=$1"
        )
        .bind(id)
        .fetch_optional(pool)
        .await
        .unwrap()
        .is_none()
    );
    let unsupported = status(control, pool, id).await;
    assert_eq!(unsupported.state, u::UpdateState::Unavailable);
    assert!(
        control
            .runtime_update_offer(id, CREDENTIAL, now)
            .await
            .unwrap()
            .directive
            .is_none()
    );

    // 4. Two failed attempts at one release stop it being offered.
    let id = "runtime-update-exhausted";
    computer(
        control,
        pool,
        access,
        master,
        plan(id),
        Some(old_caps.clone()),
        now,
    )
    .await;
    attach_runtime(owner, id, &old, now).await;
    for attempt in 0..2 {
        let offered = control
            .runtime_update_offer(id, CREDENTIAL, now + attempt)
            .await
            .unwrap()
            .directive
            .unwrap();
        let report = attestation(u::Outcome::Failed, Some(offered.update_id), &old, &old_caps);
        control
            .runtime_update_attest(id, CREDENTIAL, report.clone(), now + attempt)
            .await
            .unwrap();
        // A duplicate report is not a second failure.
        control
            .runtime_update_attest(id, CREDENTIAL, report, now + attempt)
            .await
            .unwrap();
    }
    assert!(
        control
            .runtime_update_offer(id, CREDENTIAL, now + 3)
            .await
            .unwrap()
            .directive
            .is_none()
    );
    let exhausted = status(control, pool, id).await;
    assert_eq!(exhausted.state, u::UpdateState::Unavailable);
    assert_eq!(
        exhausted.error_code.as_deref(),
        Some("runtime_update_rolled_back")
    );
    let refused = control
        .task_command_submit(
            id,
            access,
            run(id, &format!("{id}-files"), &[FILE], false),
            now,
        )
        .await
        .unwrap_err();
    assert_eq!(refused.code, u::RUNTIME_UPDATE_UNAVAILABLE);

    strict_base(
        control, owner, pool, access, master, &plan, &old, &new, &old_caps, now,
    )
    .await;
}

/// REGRESSION GUARD (2026-11-24): the base image's harness gate refuses a
/// runtime whose version differs from the one it was built for, so a computer
/// updated in place to another version failed its next cold launch. On such a
/// base nothing of another version is offered, and a computer already pinned
/// to one is offered the base runtime back.
#[allow(clippy::too_many_arguments)]
async fn strict_base(
    control: &std::sync::Arc<RuntimeControl>,
    owner: &PgPool,
    pool: &PgPool,
    access: &crate::access::Access,
    master: &crate::crypto::MasterKey,
    plan: &impl Fn(&str) -> Value,
    old: &str,
    new: &str,
    old_caps: &[Value],
    now: i64,
) {
    let base = "zuse-base-strict-harness-fixture";
    sqlx::query("INSERT INTO cloud_managed_bases(provider,release_id,artifact_id,architecture,capabilities,state,created_at,runtime_manifest) VALUES('boxd',$1,'strict-artifact','x86_64','[]','verified',$2,$3)")
        .bind(base)
        .bind(now)
        .bind(json!({"manifest":{"commandAdmission":{"runtimeSha256":old}}}))
        .execute(owner)
        .await
        .unwrap();
    let on_base = |id: &'static str| async move {
        sqlx::query("UPDATE api_cloud_workspaces SET provider='boxd',managed_release_id=$2 WHERE workspace_id=$1")
            .bind(id)
            .bind(base)
            .execute(owner)
            .await
            .unwrap();
    };

    // On the base runtime: the newer version is not offered in place, and
    // the status says a recreation is the update (never a silent pin).
    let id = "runtime-update-strict-base";
    computer(
        control,
        pool,
        access,
        master,
        plan(id),
        Some(old_caps.to_vec()),
        now,
    )
    .await;
    attach_runtime(owner, id, old, now).await;
    on_base(id).await;
    assert!(
        control
            .runtime_update_offer(id, CREDENTIAL, now)
            .await
            .unwrap()
            .directive
            .is_none()
    );
    let pinned = status(control, pool, id).await;
    assert_eq!(pinned.state, u::UpdateState::Unavailable);
    assert_eq!(
        pinned.error_code.as_deref(),
        Some(crate::runtime::runtime_updates::REQUIRES_RECREATION)
    );

    // Pinned to the newer version in place: offered the base runtime back.
    let id = "runtime-update-strict-base-heal";
    computer(
        control,
        pool,
        access,
        master,
        plan(id),
        Some(old_caps.to_vec()),
        now,
    )
    .await;
    attach_runtime(owner, id, new, now).await;
    on_base(id).await;
    let heal = control
        .runtime_update_offer(id, CREDENTIAL, now + 1)
        .await
        .unwrap()
        .directive
        .expect("the base runtime is offered back");
    assert_eq!(heal.artifact.release.sha256, old);
    assert_eq!(heal.artifact.release.version, "1.0.0");
    assert_eq!(
        status(control, pool, id).await.state,
        u::UpdateState::Downloading
    );
    let mut report = attestation(u::Outcome::Committed, Some(heal.update_id), old, old_caps);
    report.version = "1.0.0".into();
    control
        .runtime_update_attest(id, CREDENTIAL, report, now + 2)
        .await
        .unwrap();
    assert_eq!(config(pool, id).await["runtimeRelease"]["sha256"], old);
    assert!(
        control
            .runtime_update_offer(id, CREDENTIAL, now + 3)
            .await
            .unwrap()
            .directive
            .is_none()
    );

    a_lost_launcher_is_repaired_then_updated(
        control, owner, pool, access, master, plan, base, old, new, now,
    )
    .await;
}

/// A machine whose launcher installs, or fails to, as told.
struct Launcher {
    machine: String,
    exit_code: std::sync::atomic::AtomicI32,
}
#[async_trait::async_trait]
impl crate::providers::contract::Provider for Launcher {
    fn id(&self) -> zuse_protocol::cloud_computers::ProviderId {
        zuse_protocol::cloud_computers::ProviderId::Boxd
    }
    async fn inspect(
        &self,
        id: &str,
    ) -> Result<Option<crate::providers::Machine>, crate::providers::ProviderError> {
        Ok((id == self.machine).then(|| crate::providers::Machine {
            id: id.into(),
            name: id.into(),
            state: crate::providers::MachineState::Running,
            vcpu: None,
            memory_bytes: None,
        }))
    }
    async fn execute(
        &self,
        _: &str,
        _: &str,
    ) -> Result<crate::providers::ExecResult, crate::providers::ProviderError> {
        Ok(crate::providers::ExecResult {
            stdout: b"verified-runtime-gate-v2\n".to_vec(),
            stderr: vec![],
            exit_code: self.exit_code.load(std::sync::atomic::Ordering::SeqCst),
        })
    }
    async fn find_allocation(
        &self,
        _: &str,
    ) -> Result<Option<crate::providers::Machine>, crate::providers::ProviderError> {
        unreachable!()
    }
    async fn allocate(
        &self,
        _: &crate::providers::contract::Allocation<'_>,
    ) -> Result<crate::providers::Machine, crate::providers::ProviderError> {
        unreachable!("a repair never allocates")
    }
    async fn sleep(
        &self,
        _: &str,
    ) -> Result<crate::providers::contract::ProviderOperation, crate::providers::ProviderError>
    {
        unreachable!("a repair never sleeps a machine")
    }
    async fn resume(
        &self,
        _: &str,
        _: u32,
    ) -> Result<crate::providers::contract::ProviderOperation, crate::providers::ProviderError>
    {
        unreachable!("a repair never wakes a machine")
    }
    async fn delete(
        &self,
        _: &str,
    ) -> Result<crate::providers::contract::ProviderOperation, crate::providers::ProviderError>
    {
        unreachable!("a repair never deletes a machine")
    }
    async fn operation(
        &self,
        _: &crate::providers::contract::ProviderOperation,
    ) -> Result<crate::providers::contract::OperationState, crate::providers::ProviderError> {
        unreachable!()
    }
    async fn upload(
        &self,
        _: &str,
        _: &str,
        _: &[u8],
    ) -> Result<(), crate::providers::ProviderError> {
        unreachable!()
    }
}

/// REGRESSION GUARD (2026-12-24, UPD-28): a computer whose launcher lost its
/// repair said so at every check, and the server forgot it every time there
/// was nothing to offer. The repair believed the launcher was fine, so the
/// computer stayed on its base's version. The report is saved, the launcher
/// repaired and the newer runtime offered, with nothing for the person to do.
#[allow(clippy::too_many_arguments)]
async fn a_lost_launcher_is_repaired_then_updated(
    control: &std::sync::Arc<RuntimeControl>,
    owner: &PgPool,
    pool: &PgPool,
    access: &crate::access::Access,
    master: &crate::crypto::MasterKey,
    plan: &impl Fn(&str) -> Value,
    base: &str,
    old: &str,
    new: &str,
    now: i64,
) {
    use super::update_contracts::{caps, ready};
    let id = "runtime-update-lost-launcher";
    computer(control, pool, access, master, plan(id), caps(), now).await;
    ready(owner, id, now).await;
    attach_runtime(owner, id, old, now).await;
    let machine = format!("contract-{id}");
    sqlx::query("UPDATE api_cloud_workspaces SET provider='boxd',managed_release_id=$2,request_config=request_config||jsonb_build_object('rustRuntimeGateBootVerified',true,'rustRuntimeGateStatus','verified','rustRuntimeGateInstallerVersion',2,'rustVerifiedRuntimeGate',jsonb_build_object('version',2,'provider','boxd','machine',$3::text,'base',$2::text,'generation',(request_config->>'runtimeGeneration')::bigint,'storage',request_config#>>'{rustRuntimeStorage,storageIncarnationId}')) WHERE workspace_id=$1")
        .bind(id)
        .bind(base)
        .bind(&machine)
        .execute(owner)
        .await
        .unwrap();
    let check = |verified: bool, at: i64| async move {
        let poll = u::UpdatePoll {
            launcher_verified: Some(verified),
            harness: None,
        };
        let answer = control.computer_updates(id, CREDENTIAL, poll, at).await;
        answer.unwrap().runtime.directive
    };
    assert!(check(false, now).await.is_none(), "nothing to offer yet");
    let saved = config(pool, id).await;
    assert_eq!(
        saved["rustRuntimeGateBootVerified"], false,
        "the launcher's report is saved even when there is nothing to offer"
    );
    assert!(saved.get("rustVerifiedRuntimeGate").is_none());
    // The same report again writes nothing.
    let version = || async move {
        sqlx::query_scalar::<_, String>(
            "SELECT xmin::text FROM api_cloud_workspaces WHERE workspace_id=$1",
        )
        .bind(id)
        .fetch_one(owner)
        .await
        .unwrap()
    };
    let before = version().await;
    assert!(check(false, now + 1).await.is_none());
    assert_eq!(
        version().await,
        before,
        "an unchanged report is not a write"
    );

    // A repair that failed once is still on its way: the app has nothing to
    // ask the person, a message that needs the update waits for it, and any
    // other message runs on the current version.
    let launcher = std::sync::Arc::new(Launcher {
        machine,
        exit_code: 1.into(),
    });
    let mut registry = crate::providers::registry::Registry::default();
    registry.insert(launcher.clone()).unwrap();
    control.upgrade_runtime_launchers(&registry).await.unwrap();
    let failed = config(pool, id).await;
    assert_eq!(failed["rustRuntimeGateStatus"], "deferred");
    assert_eq!(failed["rustRuntimeGateAttempts"], 1);
    let waiting = status(control, pool, id).await;
    assert_eq!(waiting.state, u::UpdateState::Pending);
    assert_eq!(waiting.error_code, None);
    let submit = |key: &'static str, files: &'static [&'static str]| {
        control.task_command_submit(id, access, run(id, key, files, false), now + 2)
    };
    let refused = submit("lost-launcher-files", &[FILE]).await.unwrap_err();
    assert_eq!(refused.code, u::RUNTIME_UPDATING);
    submit("lost-launcher-plain", &[]).await.unwrap();
    assert!(admitted(pool, id, "lost-launcher-plain").await);

    // The next attempt succeeds, and the next check brings the update.
    launcher
        .exit_code
        .store(0, std::sync::atomic::Ordering::SeqCst);
    sqlx::query("UPDATE api_cloud_workspaces SET request_config=request_config||jsonb_build_object('rustRuntimeGateRetryAfter',$2::bigint) WHERE workspace_id=$1")
        .bind(id)
        .bind(now)
        .execute(owner)
        .await
        .unwrap();
    control.upgrade_runtime_launchers(&registry).await.unwrap();
    assert_eq!(config(pool, id).await["rustRuntimeGateStatus"], "verified");
    let offered = check(true, now + 3).await.expect("the newer runtime");
    assert_eq!(offered.artifact.release.sha256, new);
}
