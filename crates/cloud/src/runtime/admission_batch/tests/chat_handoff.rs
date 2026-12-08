//! Moving a cloud chat to a device: the record fences the chat, the computer
//! uploads sealed parts through signed links only, exactly one destination
//! claims them, and restored checkpoints leave object storage. Real PG under
//! the restricted role.
use super::asset_release::{SESSION, WS, access, execute, fixture, run};
use super::*;
use zuse_protocol::cloud_handoff::{self as h, cipher};
use zuse_protocol::cloud_task_commands as w;

fn create(key: &str) -> h::Create {
    h::Create {
        session_id: SESSION.into(),
        destination_device_id: "device-laptop".into(),
        destination_name: "Laptop".into(),
        idempotency_key: key.into(),
    }
}

fn source() -> h::Source {
    h::Source {
        head: "1".repeat(40),
        head_tree: "2".repeat(40),
        worktree_tree: "3".repeat(40),
        base: Some("4".repeat(40)),
        branch: Some("task/release".into()),
    }
}

/// A current runtime: it exports checkpoints and sleeps on request.
async fn advertise(application: &PgPool) {
    sqlx::query("UPDATE api_cloud_workspaces SET request_config=jsonb_set(jsonb_set(request_config,'{runtimeBootstrapReceipt,capabilities}',$2),'{rustStorageEnrollment,capabilities}',(request_config#>'{rustStorageEnrollment,capabilities}')||$3) WHERE workspace_id=$1").bind(WS).bind(json!([h::CAPABILITY])).bind(json!([zuse_protocol::cloud_lifecycle::CAPABILITY])).execute(application).await.unwrap();
}

fn code(error: crate::error::ApiError) -> &'static str {
    error.code
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_chat_moves_through_signed_links_and_is_fenced_on_the_computer() {
    use w::ExecutionState::{Completed, Starting};
    let fixture = fixture(&[]).await;
    let (control, application, objects, now) = (
        fixture.control.clone(),
        fixture.application.clone(),
        fixture.objects.clone(),
        fixture.now,
    );
    sqlx::raw_sql(crate::runtime::handoff::MIGRATION)
        .execute(&fixture.pool)
        .await
        .unwrap();
    // The migration grants the restricted role itself.
    execute(
        &control,
        &format!("launch:{WS}"),
        &[Starting, Completed],
        now,
    )
    .await;

    // An older runtime cannot export a checkpoint.
    let old = control
        .handoff_create(WS, &access(), create("move-1"), now)
        .await
        .unwrap_err();
    assert_eq!(code(old), h::RUNTIME_UPDATE_REQUIRED);
    advertise(&application).await;

    let created = control
        .handoff_create(WS, &access(), create("move-1"), now)
        .await
        .unwrap();
    assert_eq!(created.state, h::State::Preparing);
    assert_eq!(
        control
            .handoff_create(WS, &access(), create("move-1"), now)
            .await
            .unwrap(),
        created,
        "a retried create is the same handoff"
    );
    assert_eq!(
        code(
            control
                .handoff_create(WS, &access(), create("move-2"), now)
                .await
                .unwrap_err()
        ),
        h::IN_PROGRESS
    );
    // The fence: no new message reaches the chat on the computer.
    assert_eq!(
        code(
            control
                .task_command_submit(WS, &access(), run("run:fenced", &[]), now)
                .await
                .unwrap_err()
        ),
        h::IN_PROGRESS
    );
    let id = created.handoff_id.as_str();
    let claim = h::Claim {
        destination_device_id: "device-laptop".into(),
    };
    assert_eq!(
        code(
            control
                .handoff_claim(id, &access(), claim.clone(), now)
                .await
                .unwrap_err()
        ),
        h::INCOMPLETE
    );

    // The computer uploads: two sealed parts straight to object storage.
    let checkpoint: Vec<u8> = (0..h::PART_BYTES + 1000).map(|i| (i % 251) as u8).collect();
    let sha256 = format!("{:x}", sha2::Sha256::digest(&checkpoint));
    let start = h::UploadStart {
        size_bytes: checkpoint.len() as u64,
        sha256: sha256.clone(),
        source: source(),
    };
    assert!(
        control
            .runtime_handoff_upload(WS, "not-the-runtime", id, start.clone(), now)
            .await
            .is_err()
    );
    let upload = control
        .runtime_handoff_upload(WS, "runtime-fixture", id, start.clone(), now)
        .await
        .unwrap();
    assert_eq!(upload.parts.len(), 2);
    let key = zuse_protocol::cloud_assets::cipher::key(&upload.key).unwrap();
    let size = checkpoint.len() as u64;
    let sealed: Vec<Vec<u8>> = checkpoint
        .chunks(h::PART_BYTES as usize)
        .enumerate()
        .map(|(seq, part)| cipher::seal(&key, id, seq as u64, size, part))
        .collect();
    objects.put_link(&upload.parts[0].url, &sealed[0]);
    assert_eq!(
        code(
            control
                .runtime_handoff_commit(WS, "runtime-fixture", id, now)
                .await
                .unwrap_err()
        ),
        h::INCOMPLETE
    );
    objects.put_link(&upload.parts[1].url, &sealed[1]);
    // A retried upload gets the same key for the same checkpoint.
    let again = control
        .runtime_handoff_upload(WS, "runtime-fixture", id, start, now)
        .await
        .unwrap();
    assert_eq!(again.key, upload.key);
    let uploaded = control
        .runtime_handoff_commit(WS, "runtime-fixture", id, now)
        .await
        .unwrap();
    assert_eq!(uploaded.state, h::State::Uploaded);
    assert_eq!(uploaded.source, Some(source()));
    // Metadata only in PostgreSQL.
    let stored: i64 = sqlx::query_scalar("SELECT octet_length(to_jsonb(h)::text)::bigint FROM zuse_rust_chat_handoffs h WHERE handoff_id=$1").bind(id).fetch_one(&application).await.unwrap();
    assert!(stored < 4096, "checkpoint bytes in PostgreSQL: {stored}");

    // Only the chosen destination may claim; it reads through signed links.
    let other = h::Claim {
        destination_device_id: "device-other".into(),
    };
    assert!(
        control
            .handoff_claim(id, &access(), other, now)
            .await
            .is_err()
    );
    let claimed = control
        .handoff_claim(id, &access(), claim.clone(), now)
        .await
        .unwrap();
    assert_eq!(claimed.handoff.state, h::State::Restoring);
    let read_key = zuse_protocol::cloud_assets::cipher::key(&claimed.links.key).unwrap();
    let mut restored = Vec::new();
    for link in &claimed.links.parts {
        let sealed = objects.get_link(&link.url);
        restored.extend(cipher::open(&read_key, id, link.seq, size, &sealed).unwrap());
    }
    assert_eq!(restored, checkpoint);
    assert_eq!(claimed.links.sha256, sha256);

    let complete = h::Complete {
        destination_device_id: "device-laptop".into(),
        local_chat_id: "local-chat".into(),
    };
    let completed = control
        .handoff_complete(id, &access(), complete.clone(), now)
        .await
        .unwrap();
    assert_eq!(completed.state, h::State::Completed);
    assert_eq!(completed.local_chat_id.as_deref(), Some("local-chat"));
    // The computer hibernates with its disk kept; it is never deleted.
    assert!(completed.paused);
    let desired: String =
        sqlx::query_scalar("SELECT desired_state FROM api_cloud_workspaces WHERE workspace_id=$1")
            .bind(WS)
            .fetch_one(&application)
            .await
            .unwrap();
    assert_eq!(desired, "paused");
    assert_eq!(
        control
            .handoff_complete(id, &access(), complete, now)
            .await
            .unwrap()
            .state,
        h::State::Completed
    );
    assert_eq!(
        control
            .handoff_latest(WS, SESSION, &access())
            .await
            .unwrap()
            .unwrap()
            .handoff_id,
        id
    );
    // Moved: the cloud chat takes no more messages.
    assert_eq!(
        code(
            control
                .task_command_submit(WS, &access(), run("run:moved", &[]), now)
                .await
                .unwrap_err()
        ),
        h::CHAT_MOVED
    );
    // A day after the restore the checkpoint leaves object storage.
    assert_eq!(objects.keys(id), 2);
    control
        .sweep_handoffs_once(now + h::RESTORED_TTL_MS - 1)
        .await
        .unwrap();
    assert_eq!(objects.keys(id), 2);
    assert!(
        control
            .sweep_handoffs_once(now + h::RESTORED_TTL_MS)
            .await
            .unwrap()
    );
    assert_eq!(objects.keys(id), 0);
    fixture.close().await;
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn an_unfinished_or_failed_handoff_releases_the_chat() {
    use w::ExecutionState::{Completed, Starting};
    let fixture = fixture(&[]).await;
    let (control, application, now) = (
        fixture.control.clone(),
        fixture.application.clone(),
        fixture.now,
    );
    sqlx::raw_sql(crate::runtime::handoff::MIGRATION)
        .execute(&fixture.pool)
        .await
        .unwrap();
    execute(
        &control,
        &format!("launch:{WS}"),
        &[Starting, Completed],
        now,
    )
    .await;
    advertise(&application).await;

    // Failed by the destination (or the computer): the chat stays and works.
    let first = control
        .handoff_create(WS, &access(), create("move-a"), now)
        .await
        .unwrap();
    let failed = control
        .handoff_fail(
            &first.handoff_id,
            &access(),
            h::Fail {
                reason: "The destination is offline".into(),
            },
            now,
        )
        .await
        .unwrap();
    assert_eq!(failed.state, h::State::Failed);
    let mut tx = application.begin().await.unwrap();
    assert_eq!(
        crate::runtime::handoff::fence_tx(&mut tx, WS, SESSION, now)
            .await
            .unwrap(),
        None
    );
    tx.rollback().await.unwrap();

    // Abandoned: past its deadline the sweep fails it and the fence lifts.
    let second = control
        .handoff_create(WS, &access(), create("move-b"), now)
        .await
        .unwrap();
    let later = now + h::DEADLINE_MS;
    let mut tx = application.begin().await.unwrap();
    assert_eq!(
        crate::runtime::handoff::fence_tx(&mut tx, WS, SESSION, later)
            .await
            .unwrap(),
        None
    );
    tx.rollback().await.unwrap();
    assert!(control.sweep_handoffs_once(later).await.unwrap());
    assert_eq!(
        control
            .handoff_get(&second.handoff_id, &access())
            .await
            .unwrap()
            .state,
        h::State::Failed
    );
    control
        .task_command_submit(WS, &access(), run("run:after", &[]), later)
        .await
        .unwrap();
    fixture.close().await;
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn another_running_chat_on_the_computer_does_not_block_a_handoff() {
    use w::ExecutionState::{Completed, Starting};
    let fixture = fixture(&[]).await;
    let (control, application, objects, now) = (
        fixture.control.clone(),
        fixture.application.clone(),
        fixture.objects.clone(),
        fixture.now,
    );
    sqlx::raw_sql(crate::runtime::handoff::MIGRATION)
        .execute(&fixture.pool)
        .await
        .unwrap();
    execute(
        &control,
        &format!("launch:{WS}"),
        &[Starting, Completed],
        now,
    )
    .await;
    advertise(&application).await;
    // A second chat on the same computer has a turn running.
    sqlx::query("INSERT INTO zuse_rust_task_command_sessions SELECT (jsonb_populate_record(NULL::zuse_rust_task_command_sessions, to_jsonb(s) || jsonb_build_object('session_id','session-other'))).* FROM zuse_rust_task_command_sessions s WHERE workspace_id=$1 AND session_id=$2")
        .bind(WS).bind(SESSION).execute(&fixture.pool).await.unwrap();
    sqlx::query("INSERT INTO zuse_rust_task_command_execution SELECT (jsonb_populate_record(NULL::zuse_rust_task_command_execution, jsonb_build_object('workspace_id',$1::text,'command_id','run:other','session_id','session-other','fingerprint','f','state','running','priority',0,'runtime_revision',0,'unknown_reviewed',false,'presentation_ciphertext','x','created_at',$2::bigint,'updated_at',$2::bigint))).*")
        .bind(WS).bind(now).execute(&fixture.pool).await.unwrap();

    let created = control
        .handoff_create(WS, &access(), create("move-other"), now)
        .await
        .unwrap();
    assert_eq!(created.state, h::State::Preparing);
    let id = created.handoff_id.as_str();
    let checkpoint = b"checkpoint".to_vec();
    let size = checkpoint.len() as u64;
    let upload = control
        .runtime_handoff_upload(
            WS,
            "runtime-fixture",
            id,
            h::UploadStart {
                size_bytes: size,
                sha256: format!("{:x}", sha2::Sha256::digest(&checkpoint)),
                source: source(),
            },
            now,
        )
        .await
        .unwrap();
    let key = zuse_protocol::cloud_assets::cipher::key(&upload.key).unwrap();
    objects.put_link(
        &upload.parts[0].url,
        &cipher::seal(&key, id, 0, size, &checkpoint),
    );
    control
        .runtime_handoff_commit(WS, "runtime-fixture", id, now)
        .await
        .unwrap();
    let claim = h::Claim {
        destination_device_id: "device-laptop".into(),
    };
    control
        .handoff_claim(id, &access(), claim, now)
        .await
        .unwrap();
    let completed = control
        .handoff_complete(
            id,
            &access(),
            h::Complete {
                destination_device_id: "device-laptop".into(),
                local_chat_id: "local-chat".into(),
            },
            now,
        )
        .await
        .unwrap();
    assert_eq!(completed.state, h::State::Completed);
    // The other chat is still running, so the computer stays awake.
    assert!(!completed.paused);
    fixture.close().await;
}
