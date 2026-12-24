//! An Intern starts a thread's computer while the server has one database
//! connection left. Creation holds the Intern's row and the account's lock for
//! its whole transaction, so whatever it asks the pool for in there waits for
//! itself (staging 2026-12-24: 5.9 s without an answer for anybody, then a
//! refused thread). Nothing between begin and commit may take a connection.
use super::*;
use crate::{
    boundless::{NoProvisioning, store::BoundlessControl},
    crypto::MasterKey,
    inference::{Inference, Model},
    runtime::{RuntimeControl, ThreadRequest},
    tickets::TicketSigner,
};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use sha2::Digest as _;
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
use zuse_protocol::cloud_orchestration::{Action, InternThread, Request};

const OWNER: &str = "user-test";
const CREDENTIAL: &str = "runtime-fixture";
/// How long the pool makes a caller wait, as in production. A creation that
/// asks for a second connection takes at least this long.
const ACQUIRE: Duration = Duration::from_secs(5);

fn model(id: &str, plan_only: bool) -> Model {
    Model {
        id: id.into(),
        label: "Fixture".into(),
        context_window_tokens: 10_000,
        max_output_tokens: 100,
        input_micros_per_million: 1_000_000,
        output_micros_per_million: 2_000_000,
        price_version: "v1".into(),
        reasoning: vec![],
        plan_only,
        images: false,
    }
}

/// A server on `pool`, with its own caches empty.
async fn server(
    pool: &PgPool,
    github: &Arc<crate::github::native::NativeGithub>,
) -> RuntimeControl {
    let key = B64.encode([48; 32]);
    let signing = ed25519_dalek::SigningKey::from_bytes(&[49; 32]);
    let jwk = json!({"kty":"OKP","crv":"Ed25519","d":B64.encode([49;32]),"x":B64.encode(signing.verifying_key().as_bytes())});
    let plan = BoundlessControl::with_backend(
        pool.clone(),
        Arc::new(MasterKey::parse(&key).unwrap()),
        Arc::new(NoProvisioning),
        crate::boundless::default_plan_map(),
        "https://plan.invalid/v1/responses".into(),
    )
    .unwrap();
    let models = vec![
        model("fixture/credit", false),
        model("qwen/qwen4-35b-a3b", true),
    ];
    let inference = Inference::new("fixture-key".into(), models, None)
        .unwrap()
        .with_plan(Arc::new(plan));
    let store =
        crate::store::Store::from_pool(pool.clone()).with_inference(inference, pool.clone());
    let control = RuntimeControl::from_pool(
        pool.clone(),
        MasterKey::parse(&key).unwrap(),
        TicketSigner::from_jwk(&jwk.to_string(), "https://api.example.test").unwrap(),
    )
    .with_creation_accounts(vec![OWNER.into()])
    .with_credential_authority(Arc::new(crate::connections::ConnectionControl::from_pool(
        pool.clone(),
        MasterKey::parse(&key).unwrap(),
        vec![OWNER.into()],
    )));
    control.configure_managed_inference(&store).unwrap();
    control
        .configure_scope_authority(
            Arc::new(crate::github::native::admission_fixture::PersonalIdentity),
            Some(github.clone()),
            false,
        )
        .unwrap();
    control
}

/// The computer of an Intern that runs on `agent` and `model`, started.
async fn intern_computer(
    pool: &PgPool,
    control: &RuntimeControl,
    (agent, model, connection): (&str, &str, Option<&str>),
    now: i64,
) -> (String, String) {
    let mut body = json!({"projectId":"project","providerId":"boxd","baseRef":"main","branch":format!("task/{agent}-{}", uuid::Uuid::new_v4().simple()),"agent":agent,"model":model,"runtimeMode":"auto","firstMessage":"Coordinate","idempotencyKey":uuid::Uuid::new_v4()});
    if let Some(connection) = connection {
        body["agentConnectionId"] = json!(connection);
    }
    let (created, _) = control
        .create_workspace(
            &crate::personal_migration::tests::actor(OWNER),
            serde_json::from_value(body).unwrap(),
            now,
        )
        .await
        .unwrap();
    let text = |key: &str| created["workspace"][key].as_str().unwrap().to_owned();
    let (id, session) = (text("workspaceId"), text("initialSessionId"));
    let started = json!({"runtimeBootstrapReceipt":{"workspaceId":id,"generation":1,"gatewayEpoch":1},"runtimeCredentialExpiresAtMs":now+3_600_000});
    sqlx::query("UPDATE api_cloud_workspaces SET state='ready',runtime_state='online',runtime_credential_hash=$2,request_config=request_config||$3 WHERE workspace_id=$1")
        .bind(&id)
        .bind(format!("{:x}", sha2::Sha256::digest(CREDENTIAL)))
        .bind(started)
        .execute(pool)
        .await
        .unwrap();
    (id, session)
}

/// What the Intern's agent asks for with its thread tool, as the route does
/// it. The settings of the new computer.
async fn start_thread(
    control: &RuntimeControl,
    (id, session): &(String, String),
    now: i64,
) -> Result<Value, ApiError> {
    let intern = InternThread {
        intern_id: "release".into(),
        coordinator_chat_id: session.clone(),
        worker_chat_id: "worker-1".into(),
        name: "Fix login".into(),
    };
    let request = Request {
        workspace_id: id.clone(),
        action: Action::CreateThread {
            request_id: "delegate-1".into(),
            prompt: "Fix the login".into(),
            branch: None,
            intern: Some(intern.clone()),
            model: None,
            reasoning: None,
        },
    };
    // No choice of its own: the thread runs on what the Intern runs on.
    let thread = ThreadRequest {
        request_id: "delegate-1",
        prompt: "Fix the login",
        branch: None,
        intern_thread: Some(&intern),
        model: None,
        reasoning: None,
    };
    let (access, source, config) = control
        .orchestration_authorize(id, CREDENTIAL, session, &request, now)
        .await?;
    let (created, _) = control
        .orchestration_create_thread(
            &access,
            &source,
            &config,
            session,
            CREDENTIAL,
            &thread,
            None,
            now,
        )
        .await?;
    let child = created["workspace"]["workspaceId"].as_str().unwrap();
    control
        .link_intern_thread(id, child, &intern, "delegate-1", now)
        .await?;
    Ok(json!(child))
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn an_intern_starts_a_thread_on_the_last_database_connection() {
    use crate::personal_migration::tests as schema;
    let f = schema::fixture("intern_creation", &schema::all_migrations()).await;
    let now = chrono::Utc::now().timestamp_millis();
    for (id, kind, offer) in [
        (
            "cloud",
            "cloud-workspace",
            zuse_protocol::cloud_billing::plans::CLOUD_MAX_OFFER,
        ),
        (
            "addon",
            zuse_protocol::cloud_billing::plans::BOUNDLESS_ADDON_KIND,
            zuse_protocol::cloud_billing::plans::BOUNDLESS_MAX_OFFER,
        ),
    ] {
        sqlx::query("INSERT INTO api_entitlements(entitlement_id,account_id,kind,provider,provider_subscription_id,offer_id,status,period_start,paid_through,created_at,updated_at) VALUES($1,$2,$3,'stripe',$1,$4,'active',$5-1000,$5+86400000,$5,$5)")
            .bind(id).bind(OWNER).bind(kind).bind(offer).bind(now).execute(&f.pool).await.unwrap();
    }
    sqlx::query("INSERT INTO api_cloud_billing_periods(period_id,account_id,provider_subscription_id,billing_provider,plan_id,status,period_start,period_end,base_price_micros,included_provider_cost_micros,markup_basis_points,price_catalog_version,overage_cap_micros,created_at,updated_at) VALUES('period',$1,'cloud','stripe','cloud-max','active',$2-1000,$2+86400000,0,5000000,0,'machine-minutes-v1',0,$2,$2)")
        .bind(OWNER).bind(now).execute(&f.pool).await.unwrap();
    sqlx::query("INSERT INTO api_cloud_projects(project_id,account_id,repository_identity,repository_url,display_name,default_branch,visibility,git_connection_kind,configuration_digest,state,idempotency_key,created_at,updated_at) VALUES('project',$1,'github.com/example/repo','https://github.com/example/repo.git','repo','main','public','github-app','fixture','connected','project-key',$2,$2)")
        .bind(OWNER).bind(now).execute(&f.pool).await.unwrap();
    let advertised = json!([{"id":"gemini-4-neon","label":"Gemini 4 Neon"}]);
    sqlx::query("INSERT INTO cloud_agent_connections(connection_id,owner_id,idempotency_key,request_digest,agent,method,state,credential_ciphertext,authority_epoch,advertised_models,advertised_models_epoch,created_at,updated_at) VALUES('agy',$1,'auth-key','fixture','antigravity','device-code','connected','synthetic',1,$2,1,$3,$3)")
        .bind(OWNER).bind(&advertised).bind(now).execute(&f.pool).await.unwrap();
    let catalog: Value = serde_json::from_str(include_str!(
        "../../../../infra/cloud/managed-base-antigravity-catalog.json"
    ))
    .unwrap();
    let mut base = json!(tests::admitted());
    base["harnesses"].as_array_mut().unwrap().push(
        json!({"agent":"antigravity","version":"1.6.1","sha256":"c".repeat(64),"catalog":catalog}),
    );
    base["manifest"]["rustGithubCredentialsVersion"] = json!(1);
    base["manifest"]["commandAdmission"]["managedAgentVersion"] = json!(1);
    base["manifest"]["commandAdmission"]["managedInferenceVersion"] = json!(1);
    let base: ManagedBaseRelease = serde_json::from_value(base).unwrap();
    base.register(&f.pool, now).await.unwrap();

    let github = crate::github::native::admission_fixture::connected(&f.pool, OWNER, OWNER).await;
    let ordinary = server(&f.pool, &github.github).await;
    let mut failures = Vec::new();
    let plan_model = "managed/qwen/qwen4-35b-a3b";
    for (name, launch, warm) in [
        (
            "a credit model",
            ("zuse", "managed/fixture/credit", None),
            true,
        ),
        (
            "a model only a plan covers",
            ("zuse", plan_model, None),
            true,
        ),
        (
            "an agent that lists its own models",
            ("antigravity", "gemini-4-neon", Some("agy")),
            true,
        ),
        // The first creation after a server starts also looks for tables.
        (
            "a server that just started",
            ("zuse", "managed/fixture/credit", None),
            false,
        ),
    ] {
        let intern = intern_computer(&f.pool, &ordinary, launch, now).await;
        let last = sqlx::postgres::PgPoolOptions::new()
            .max_connections(1)
            .acquire_timeout(ACQUIRE)
            .connect(&f.url)
            .await
            .unwrap();
        let control = server(&last, &github.github).await;
        if warm {
            assert!(control.user_image_control.available().await.unwrap());
        }
        let began = Instant::now();
        let created = start_thread(&control, &intern, now).await;
        let took = began.elapsed();
        if took >= ACQUIRE {
            failures.push(format!("{name}: waited {} s for itself", took.as_secs()));
        }
        let child = match created {
            Ok(child) => child,
            Err(error) => {
                failures.push(format!("{name}: refused {}", error.code));
                last.close().await;
                continue;
            }
        };
        let config: Value = sqlx::query_scalar(
            "SELECT request_config FROM api_cloud_workspaces WHERE workspace_id=$1",
        )
        .bind(child.as_str())
        .fetch_one(&f.pool)
        .await
        .unwrap();
        // What was read ahead is what the computer keeps.
        let unlimited = config["managedInferenceCatalog"]["models"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|model| model["unlimited"] == true)
            .map(|model| model["id"].clone())
            .collect::<Vec<_>>();
        if unlimited != [json!(plan_model)] {
            failures.push(format!("{name}: unlimited models {unlimited:?}"));
        }
        if launch.0 == "antigravity"
            && config["advertisedAgentModels"]["antigravity"][0]["id"] != "gemini-4-neon"
        {
            failures.push(format!("{name}: its own models are not kept"));
        }
        last.close().await;
    }
    f.finish().await;
    assert!(failures.is_empty(), "{failures:#?}");
}
