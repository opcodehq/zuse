//! Whether a message on a credit model may run is decided by whichever
//! process takes it: the API, the worker or the automation worker. Real PG
//! under the restricted role.
use super::asset_release::{Fixture, WS, access};
use super::message_record::{idle, progress, record, stored};
use super::steer_settings::{runs, settings, submit};
use super::*;
use crate::inference::{Inference, Model, Models};
use crate::runtime::RuntimeConfig;
use base64::Engine as _;
use zuse_protocol::{cloud_task_commands::ExecutionState as E, messages::MessageState as S};

const MINUTE: i64 = 60_000;

/// The computer of a paying account, on the built-in agent, that offers a
/// model on credits next to its own.
async fn on_credits() -> Fixture {
    let f = idle().await;
    let owner = access().owner_id;
    // What a process asks for as it opens, and which plan a period is, that
    // credit models ask for.
    let opens = include_str!("../../../../migrations/0024_credential_delivery_journal.sql");
    let wakeups = include_str!("../../../../migrations/0043_work_wakeups.sql");
    let notify = &wakeups[..wakeups.find("END $body$;").unwrap() + "END $body$;".len()];
    let plans = include_str!("../../../../migrations/0054_machine_minute_plans.sql");
    for sql in [opens, notify, plans] {
        sqlx::raw_sql(sql).execute(&f.pool).await.unwrap();
    }
    let context = format!("task-command-v2:{owner}:{WS}::policy:1");
    let cipher: String = sqlx::query_scalar(
        "SELECT ciphertext FROM zuse_rust_task_command_policies WHERE workspace_id=$1",
    )
    .bind(WS)
    .fetch_one(&f.pool)
    .await
    .unwrap();
    let mut policy: Value =
        serde_json::from_slice(&f.control.master.open_api(&context, &cipher).unwrap()).unwrap();
    policy["catalogs"]["zuse"] = json!({"id":"zuse","name":"Fixture","defaultModel":"managed/fixture","models":[{"id":"managed/fixture","label":"Fixture"}]});
    let cipher = f
        .control
        .master
        .seal_api(&context, &policy.to_string())
        .unwrap();
    sqlx::query("UPDATE zuse_rust_task_command_policies SET ciphertext=$2 WHERE workspace_id=$1")
        .bind(WS)
        .bind(cipher)
        .execute(&f.pool)
        .await
        .unwrap();
    sqlx::query("UPDATE api_cloud_workspaces SET request_config=jsonb_set(request_config,'{runtimeBootstrapReceipt,capabilities}',$2) WHERE workspace_id=$1")
        .bind(WS).bind(json!([zuse_protocol::cloud_catalog::NATIVE_MODELS_CAPABILITY])).execute(&f.pool).await.unwrap();
    let offer = zuse_protocol::cloud_billing::plans::CLOUD_MAX_OFFER;
    sqlx::query("UPDATE api_entitlements SET provider='stripe',provider_subscription_id='credits',offer_id=$2,period_start=$3 WHERE account_id=$1")
        .bind(&owner).bind(offer).bind(f.now - 1000).execute(&f.pool).await.unwrap();
    sqlx::query("UPDATE api_cloud_billing_periods SET billing_provider='stripe',provider_subscription_id='credits',plan_id='cloud-max' WHERE account_id=$1")
        .bind(&owner).execute(&f.pool).await.unwrap();
    // The API knows them; it is the one that accepts the message.
    let _ = f.control.inference.set(models().credits.unwrap());
    f
}

fn models() -> Models {
    let model = Model {
        id: "fixture".into(),
        upstream: None,
        label: "Fixture".into(),
        context_window_tokens: 10_000,
        max_output_tokens: 100,
        input_micros_per_million: 1_000_000,
        output_micros_per_million: 2_000_000,
        price_version: "v1".into(),
        reasoning: vec![],
        plan_only: false,
        images: false,
        cache: None,
    };
    let credits = Inference::new("fixture-key".into(), vec![model], None).unwrap();
    Models {
        credits: Some(Arc::new(credits)),
        plan: None,
    }
}

/// Another process next to the one that accepts messages, opened as every
/// one is.
async fn process(f: &Fixture, models: &Models) -> Arc<RuntimeControl> {
    let b64 = base64::engine::general_purpose::URL_SAFE_NO_PAD;
    let signing = ed25519_dalek::SigningKey::from_bytes(&[49; 32]);
    let jwk = json!({"kty":"OKP","crv":"Ed25519","d":b64.encode([49u8;32]),"x":b64.encode(signing.verifying_key().as_bytes())});
    let config = RuntimeConfig {
        staging_candidate: None,
        master: crate::crypto::MasterKey::parse(&b64.encode([48u8; 32])).unwrap(),
        signer: crate::tickets::TicketSigner::from_jwk(
            &jwk.to_string(),
            "https://api.example.test",
        )
        .unwrap(),
        idle_ms: 10 * MINUTE,
        creation_accounts: Default::default(),
        legacy_auth_url: None,
        recovery_enabled: false,
        recovery_workspaces: vec![],
    };
    RuntimeControl::open(f.application.clone(), config, models)
        .await
        .unwrap()
}

/// `m1` on the credit model and then `m2` on the computer's own waited for a
/// turn, and since `over` it is over: whichever process looks first sends `m1`.
async fn waits_on_credits(f: &Fixture, over: i64) {
    let now = f.now;
    let own = || Some(settings("codex", "fixture"));
    submit(f, "busy", "run", own(), now).await;
    runs(f, "send:busy", now).await;
    let credits = settings("zuse", "managed/fixture");
    for (id, settings) in [("m1", Some(credits)), ("m2", own())] {
        assert_eq!(submit(f, id, "queue", settings, now).await.state, S::Held);
    }
    progress(f, "send:busy", 4, E::Completed, None, over)
        .await
        .unwrap();
}

/// The API accepts the message, and the worker is the one that takes it.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn the_worker_takes_a_waiting_message_on_a_credit_model() {
    let f = on_credits().await;
    let worker = process(&f, &models()).await;
    waits_on_credits(&f, f.now).await;
    worker.work_task_drain_for(WS, f.now + 1).await.unwrap();
    let message = stored(&f, "m1").await;
    assert_eq!(message["held_reason"], Value::Null);
    assert_eq!(message["state"], "claimed");
    f.close().await;
}

/// A server that keeps refusing a message for a reason of its own says
/// nothing false about the computer, tries for ten minutes, and then the
/// message can be tried again by its person. The ones behind it go on.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_message_the_server_keeps_refusing_ends_as_not_started_after_ten_minutes() {
    let f = on_credits().await;
    let worker = process(&f, &Models::default()).await;
    waits_on_credits(&f, f.now).await;
    for minute in 0..10 {
        worker
            .work_task_drain_for(WS, f.now + 1 + minute * MINUTE)
            .await
            .unwrap();
        assert_eq!(
            stored(&f, "m1").await["held_reason"],
            "managed_inference_disabled"
        );
        let shown = record(&f, "m1").await;
        assert_eq!((shown.state, shown.held_reason), (S::Accepted, None));
        assert_eq!(stored(&f, "m2").await["state"], "queued");
    }
    for _ in 0..2 {
        worker
            .work_task_drain_for(WS, f.now + 1 + 10 * MINUTE)
            .await
            .unwrap();
    }
    let shown = record(&f, "m1").await;
    assert_eq!(shown.state, S::Failed);
    assert_eq!(shown.outcome_code.as_deref(), Some("not_started"));
    assert!(shown.can_retry && shown.notice_open);
    assert_eq!(stored(&f, "m2").await["state"], "claimed", "it goes on");
    f.close().await;
}

/// The ten minutes count from the first refusal, not from when the message was
/// written: one refusal after a long wait behind a turn ends nothing.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn one_refusal_after_a_long_wait_behind_a_turn_does_not_end_a_message() {
    let f = on_credits().await;
    let without = process(&f, &Models::default()).await;
    let with = process(&f, &models()).await;
    let over = f.now + 20 * MINUTE;
    waits_on_credits(&f, over).await;
    without.work_task_drain_for(WS, over + 1).await.unwrap();
    let refused = stored(&f, "m1").await;
    assert_eq!(refused["state"], "queued");
    assert_eq!(refused["held_reason"], "managed_inference_disabled");
    with.work_task_drain_for(WS, over + MINUTE).await.unwrap();
    assert_eq!(stored(&f, "m1").await["state"], "claimed", "it is sent");
    f.close().await;
}
