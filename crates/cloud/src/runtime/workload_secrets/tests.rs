use super::*;
use crate::{
    access::{Access, Scope},
    auth::Principal,
};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use rsa::{RsaPrivateKey, RsaPublicKey, traits::PublicKeyParts};
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn workload_vault_is_encrypted_scoped_versioned_and_recipient_fenced() {
    let url = std::env::var("ZUSE_CLOUD_TEST_DATABASE_URL").expect("isolated database required");
    assert!(matches!(
        reqwest::Url::parse(&url).unwrap().host_str(),
        Some("127.0.0.1" | "localhost" | "::1")
    ));
    let admin = PgPool::connect(&url).await.unwrap();
    let schema = format!("workload_{}", uuid::Uuid::new_v4().simple());
    sqlx::query(&format!("CREATE SCHEMA {schema}"))
        .execute(&admin)
        .await
        .unwrap();
    let scope = schema.clone();
    let pool = PgPoolOptions::new()
        .max_connections(3)
        .after_connect(move |connection, _| {
            let scope = scope.clone();
            Box::pin(async move {
                sqlx::query(&format!("SET search_path={scope}"))
                    .execute(connection)
                    .await?;
                Ok(())
            })
        })
        .connect(&url)
        .await
        .unwrap();
    sqlx::raw_sql("CREATE TABLE api_cloud_projects(project_id text PRIMARY KEY,account_id text,included boolean); CREATE TABLE api_cloud_workspaces(workspace_id text PRIMARY KEY,account_id text,project_id text,request_config jsonb,state text,desired_state text,runtime_credential_hash text); CREATE TABLE zuse_rust_control_owners(resource_kind text,resource_id text,backend text,generation bigint); INSERT INTO api_cloud_projects VALUES('repo','owner',true),('other','owner',true); INSERT INTO zuse_rust_control_owners VALUES('workspace','computer','rust',1)").execute(&pool).await.unwrap();
    sqlx::raw_sql(include_str!(
        "../../../migrations/0019_workload_secrets.sql"
    ))
    .execute(&pool)
    .await
    .unwrap();
    let master = MasterKey::parse(&B64.encode([61; 32])).unwrap();
    let signing = ed25519_dalek::SigningKey::from_bytes(&[62; 32]);
    let signer=TicketSigner::from_jwk(&json!({"kty":"OKP","crv":"Ed25519","d":B64.encode([62;32]),"x":B64.encode(signing.verifying_key().as_bytes())}).to_string(),"https://fixture.example").unwrap();
    let control = RuntimeControl::from_pool(pool.clone(), master, signer);
    let access = Access {
        actor: Principal {
            account_id: "owner".into(),
        },
        scope: Scope::Personal,
        owner_id: "owner".into(),
        membership: None,
    };
    let save = |revision| SaveWorkloadSecret {
        name: "PROJECT_REGISTRY_TOKEN".into(),
        value: "private-workload-token".into(),
        expected_revision: revision,
        scope: SecretScope::Shared,
    };
    let first = control
        .save_workload_secret(&access, "repo", save(0), 10)
        .await
        .unwrap();
    assert_eq!(first["revision"], 1);
    assert!(!first.to_string().contains("private-workload-token"));
    let id = first["secretId"].as_str().unwrap().to_owned();
    let ciphertext: String =
        sqlx::query_scalar("SELECT ciphertext FROM zuse_rust_workload_secrets WHERE secret_id=$1")
            .bind(&id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(!ciphertext.contains("private-workload-token"));
    assert_eq!(
        &*control
            .master
            .open_api(&context("owner", "repo", &id, 1), &ciphertext)
            .unwrap(),
        b"private-workload-token"
    );
    assert!(
        control
            .master
            .open_api(&context("stranger", "repo", &id, 1), &ciphertext)
            .is_err()
    );
    assert_eq!(
        control
            .save_workload_secret(&access, "repo", save(0), 11)
            .await
            .unwrap_err()
            .code,
        "workload_secret_revision_changed"
    );
    assert!(
        !control
            .workload_secrets(&access, "repo")
            .await
            .unwrap()
            .to_string()
            .contains("private-workload-token")
    );
    let stranger = Access {
        actor: Principal {
            account_id: "stranger".into(),
        },
        scope: Scope::Personal,
        owner_id: "stranger".into(),
        membership: None,
    };
    assert_eq!(
        control
            .workload_secrets(&stranger, "repo")
            .await
            .unwrap_err()
            .code,
        "cloud_project_not_found"
    );
    for name in ["PATH", "ZUSE_RUNTIME_TOKEN", "OPENAI_API_KEY", "LD_PRELOAD"] {
        let request = SaveWorkloadSecret {
            name: name.into(),
            value: "secret".into(),
            expected_revision: 0,
            scope: SecretScope::Shared,
        };
        assert_eq!(
            control
                .save_workload_secret(&access, "repo", request, 12)
                .await
                .unwrap_err()
                .code,
            "invalid_workload_secret"
        );
    }
    let key = RsaPrivateKey::new(&mut rand::thread_rng(), 2048).unwrap();
    let public = RsaPublicKey::from(&key);
    let jwk=json!({"kty":"RSA","e":B64.encode(public.e().to_bytes_be()),"n":B64.encode(public.n().to_bytes_be())}).to_string();
    let thumb = credential_thumbprint(&jwk).unwrap();
    let config = json!({"runtimeGeneration":1,"gatewayEpoch":1,"runtimeRpcProtocol":zuse_protocol::cloud_gateway::RUST_RPC,"runtimeBootstrapReceipt":{"workspaceId":"computer","generation":1,"gatewayEpoch":1},"runtimeCredentialExpiresAtMs":10000,"runtimeCredentialKeyThumbprint":thumb,"rustWorkloadSecretsVersion":1,"workloadSecretBindings":[id]});
    sqlx::query(
        "INSERT INTO api_cloud_workspaces VALUES('computer','owner','repo',$1,'ready','ready',$2)",
    )
    .bind(config)
    .bind(hash("runtime-token"))
    .execute(&pool)
    .await
    .unwrap();
    let request = |generation, bindings: Vec<String>| WorkloadGrantRequest {
        managed_inference: false,
        protocol_version: 1,
        request_id: uuid::Uuid::new_v4().to_string(),
        runtime_generation: generation,
        credential_public_jwk: jwk.clone(),
        bindings,
    };
    assert_eq!(
        control
            .workload_grant("computer", "wrong-token", request(1, vec![id.clone()]), 100)
            .await
            .unwrap_err()
            .code,
        "workspace_runtime_fenced"
    );
    assert_eq!(
        control
            .workload_grant(
                "computer",
                "runtime-token",
                request(2, vec![id.clone()]),
                100
            )
            .await
            .unwrap_err()
            .code,
        "workspace_runtime_fenced"
    );
    assert_eq!(
        control
            .workload_grant(
                "computer",
                "runtime-token",
                request(1, vec!["unselected".into()]),
                100
            )
            .await
            .unwrap_err()
            .code,
        "workload_secret_not_selected"
    );
    let grant = control
        .workload_grant(
            "computer",
            "runtime-token",
            request(1, vec![id.clone()]),
            100,
        )
        .await
        .unwrap();
    assert!(!grant.to_string().contains("private-workload-token"));
    let parts: Vec<_> = grant["sealedGrant"].as_str().unwrap().split('.').collect();
    let cek = zeroize::Zeroizing::new(
        key.decrypt(rsa::Oaep::new::<Sha256>(), &B64.decode(parts[1]).unwrap())
            .unwrap(),
    );
    use aes_gcm::{
        Aes256Gcm, KeyInit, Nonce,
        aead::{Aead, Payload},
    };
    let mut ciphertext = B64.decode(parts[3]).unwrap();
    ciphertext.extend(B64.decode(parts[4]).unwrap());
    let iv = B64.decode(parts[2]).unwrap();
    let plain = zeroize::Zeroizing::new(
        Aes256Gcm::new_from_slice(&cek)
            .unwrap()
            .decrypt(
                Nonce::from_slice(&iv),
                Payload {
                    msg: &ciphertext,
                    aad: parts[0].as_bytes(),
                },
            )
            .unwrap(),
    );
    let value: Value = serde_json::from_slice(&plain).unwrap();
    assert_eq!(
        value["environment"]["PROJECT_REGISTRY_TOKEN"],
        "private-workload-token"
    );
    assert_eq!(value["ownerId"], "owner");
    assert_eq!(value["runtimeGeneration"], 1);
    control
        .revoke_workload_secret(&access, "repo", &id, 1, 200)
        .await
        .unwrap();
    assert_eq!(
        control
            .workload_grant("computer", "runtime-token", request(1, vec![id]), 201)
            .await
            .unwrap_err()
            .code,
        "workload_secret_revoked"
    );
    exercise_inference_grant(control, &pool, &key, &jwk).await;
    pool.close().await;
    sqlx::query(&format!("DROP SCHEMA {schema} CASCADE"))
        .execute(&admin)
        .await
        .unwrap();
    admin.close().await;
}
// Use the real sealing path, live runtime fence and durable inference ledger.
/// A computer keeps one connection for hours and renews its credential every
/// few minutes. What it may do on that connection follows from the computer
/// as it is now, not from the credential the connection was opened with.
async fn credits_follow_the_computer_not_the_opening_of_its_connection(
    state: &crate::routes::AppState,
    pool: &PgPool,
    token: &str,
    now: i64,
) {
    use zuse_protocol::cloud_gateway::{InferenceReply, InferenceRequest};
    let ask_on =
        async |computer: &str, operation: &str, opened: i64, generation: i64| -> (u16, String) {
            let channel = crate::gateway::Grant {
                workspace: computer.into(),
                generation,
                epoch: 1,
                runtime: true,
                protocol: zuse_protocol::cloud_gateway::RUST_PROTOCOL.into(),
                actor: "owner".into(),
                permission: "edit".into(),
                expires_at: opened + 15 * 60_000,
            };
            let request: InferenceRequest = serde_json::from_value(json!({
                "id":"r1","token":token,"operation":operation,"headers":{},
                "body":{"model":"fixture/model","stream":true,"input":"x","max_output_tokens":10}
            }))
            .unwrap();
            let replies = Arc::new(std::sync::Mutex::new(Vec::<InferenceReply>::new()));
            let seen = replies.clone();
            let control = state.runtime.clone().unwrap();
            let requests = crate::inference::relay::OpenRequests::default();
            let open = requests.open("r1");
            crate::inference::relay::serve(control, channel, request, open, move |reply| {
                seen.lock().unwrap().push(reply);
                async { true }
            })
            .await;
            let replies = replies.lock().unwrap();
            let body = replies.iter().flat_map(|r| r.data.clone()).collect();
            let status = replies.iter().find_map(|reply| reply.status);
            (status.unwrap(), String::from_utf8(body).unwrap())
        };
    let ask = async |operation: &str, opened: i64, generation: i64| {
        ask_on("computer", operation, opened, generation).await
    };
    let set = async |sql: &str| {
        sqlx::query(&format!(
            "UPDATE api_cloud_workspaces SET {sql} WHERE workspace_id='computer'"
        ))
        .execute(pool)
        .await
        .unwrap();
    };
    const MINUTE: i64 = 60_000;
    // Opened just now, and long ago with the credential renewed since.
    for minutes in [0, 14, 16, 600] {
        let (status, body) = ask("models", now - minutes * MINUTE, 1).await;
        assert_eq!(status, 200, "{minutes} minutes: {body}");
    }
    // One turn asks its model again and again. Its requests all get as far as
    // billing, which this fixture has off, on both sides of the 15 minutes.
    for minutes in [13, 14, 15, 16, 17] {
        let (_, body) = ask("responses", now - minutes * MINUTE, 1).await;
        assert!(
            body.contains("cloud_billing_writes_disabled"),
            "{minutes} minutes: {body}"
        );
    }
    sqlx::query("DELETE FROM zuse_inference_requests")
        .execute(pool)
        .await
        .unwrap();
    // A connection that a newer start of the computer has replaced.
    assert_eq!(ask("models", now, 2).await.0, 401);
    // Another computer's connection, with the same numbers as this one's.
    sqlx::query("INSERT INTO api_cloud_workspaces SELECT (jsonb_populate_record(w,'{\"workspace_id\":\"neighbour\"}')).* FROM api_cloud_workspaces w WHERE workspace_id='computer'")
        .execute(pool)
        .await
        .unwrap();
    for operation in ["models", "responses"] {
        let (status, body) = ask_on("neighbour", operation, now, 1).await;
        assert_eq!(status, 403, "{operation}: {body}");
        assert!(
            body.contains("inference_gateway_computer_mismatch"),
            "{body}"
        );
    }
    sqlx::query("DELETE FROM api_cloud_workspaces WHERE workspace_id='neighbour'")
        .execute(pool)
        .await
        .unwrap();
    // The computer as it is now decides, however new the connection is.
    for (gone, back) in [
        (
            "request_config=jsonb_set(request_config,'{runtimeCredentialExpiresAtMs}','1')",
            format!("request_config=jsonb_set(request_config,'{{runtimeCredentialExpiresAtMs}}','{}')", now + 60 * MINUTE),
        ),
        (
            "request_config=request_config||jsonb_build_object('test_hash',runtime_credential_hash),runtime_credential_hash=NULL",
            "runtime_credential_hash=request_config->>'test_hash',request_config=request_config-'test_hash'".into(),
        ),
        ("desired_state='deleted'", "desired_state='ready'".into()),
        (
            "request_config=jsonb_set(request_config,'{gatewayEpoch}','2')",
            "request_config=jsonb_set(request_config,'{gatewayEpoch}','1')".into(),
        ),
    ] {
        set(gone).await;
        let (status, body) = ask("models", now, 1).await;
        assert_eq!(status, 401, "{gone}: {body}");
        set(&back).await;
        assert_eq!(ask("models", now, 1).await.0, 200, "{back}");
    }
}

/// A computer's memory survives a sleep, and the pass in it. Every sleep and
/// every wake is a new lifecycle operation of the same computer, so neither
/// ends the pass; a computer that is not awake, not there any more or no
/// longer this one does.
async fn a_pass_lasts_through_a_sleep_but_not_past_its_computer(
    state: &crate::routes::AppState,
    pool: &PgPool,
    token: &str,
) {
    let runtime = state.runtime.as_ref().unwrap();
    // Issued before any sleep, as an older server issues it too.
    let accepted = async || runtime.inference_grant_access(token).await.is_ok();
    let set = async |status: &str, desired: &str, config: Value| {
        sqlx::query("UPDATE api_cloud_workspaces SET state=$1,desired_state=$2,request_config=request_config||$3 WHERE workspace_id='computer'")
            .bind(status)
            .bind(desired)
            .bind(config)
            .execute(pool)
            .await
            .unwrap();
    };
    let operation = |id: &str, action: &str, phase: &str| json!({"rustLifecycleOperation":{"id":id,"action":action,"phase":phase}});
    assert!(accepted().await);
    set(
        "pausing",
        "paused",
        operation("sleep-1", "pause", "quiescing"),
    )
    .await;
    assert!(!accepted().await, "falling asleep");
    set("paused", "paused", operation("sleep-1", "pause", "paused")).await;
    assert!(!accepted().await, "asleep");
    set("resuming", "ready", operation("wake-1", "resume", "waking")).await;
    assert!(accepted().await, "waking");
    set("ready", "ready", operation("wake-1", "resume", "ready")).await;
    assert!(accepted().await, "awake again");
    // The computer also reads its model list with the pass, before a turn.
    let mut headers = axum::http::HeaderMap::new();
    headers.insert("authorization", format!("Bearer {token}").parse().unwrap());
    let models = crate::inference::models_relay(
        state.store.clone(),
        state.runtime.as_deref(),
        headers,
        Some("computer"),
    )
    .await
    .unwrap();
    assert_eq!(models.0["data"][0]["id"], "fixture/model");

    let awake: (Value, i64) = sqlx::query_as("SELECT w.request_config,o.generation FROM api_cloud_workspaces w JOIN zuse_rust_control_owners o ON o.resource_id=w.workspace_id WHERE w.workspace_id='computer'")
        .fetch_one(pool)
        .await
        .unwrap();
    // The operation stays the wake's: what refuses is the computer itself.
    for (case, change) in [
        ("archived", "state='archived',desired_state='archived'"),
        (
            "an archive asked for",
            "request_config=jsonb_set(request_config,'{cloudMailboxLifecyclePending}','{\"action\":\"archive\"}')",
        ),
        ("captured for its archive", "runtime_credential_hash=NULL"),
        ("deleted", "state='deleted',desired_state='deleted'"),
        ("under repair", "state='pausing',desired_state='paused'"),
        ("another account's", "account_id='other'"),
        (
            "another member's",
            "request_config=jsonb_set(request_config,'{sharingPolicy}','{\"creatorMembershipId\":\"someone\"}')",
        ),
        (
            "the same number with another key",
            "request_config=jsonb_set(request_config,'{runtimeCredentialKeyThumbprint}','\"new-key\"')",
        ),
    ] {
        sqlx::query(&format!(
            "UPDATE api_cloud_workspaces SET {change} WHERE workspace_id='computer'"
        ))
        .execute(pool)
        .await
        .unwrap();
        assert!(!accepted().await, "{case}");
        sqlx::query("UPDATE api_cloud_workspaces SET state='ready',desired_state='ready',account_id='owner',runtime_credential_hash=$1,request_config=$2 WHERE workspace_id='computer'")
            .bind(hash("runtime-token"))
            .bind(&awake.0)
            .execute(pool)
            .await
            .unwrap();
        assert!(accepted().await, "{case}, undone");
    }
    // Replaced, or restored from its archive: every new machine is a new
    // generation, and so is a second one from the same archive.
    for generation in [awake.1 + 1, awake.1 + 2] {
        let enrolled = json!({"runtimeGeneration":generation,"gatewayEpoch":generation});
        let mut receipt = awake.0["runtimeBootstrapReceipt"].clone();
        receipt["generation"] = json!(generation);
        receipt["gatewayEpoch"] = json!(generation);
        set("ready", "ready", enrolled).await;
        set("ready", "ready", json!({"runtimeBootstrapReceipt":receipt})).await;
        sqlx::query(
            "UPDATE zuse_rust_control_owners SET generation=$1 WHERE resource_id='computer'",
        )
        .bind(generation)
        .execute(pool)
        .await
        .unwrap();
        assert!(!accepted().await, "machine {generation}");
    }
    set("ready", "ready", awake.0.clone()).await;
    sqlx::query("UPDATE zuse_rust_control_owners SET generation=$1 WHERE resource_id='computer'")
        .bind(awake.1)
        .execute(pool)
        .await
        .unwrap();
    assert!(accepted().await);
}

async fn exercise_inference_grant(
    control: RuntimeControl,
    pool: &PgPool,
    key: &RsaPrivateKey,
    jwk: &str,
) {
    use crate::inference::{self, Inference};
    use axum::{
        extract::{Path, State},
        http::{HeaderMap, StatusCode},
    };
    let now = chrono::Utc::now().timestamp_millis();
    for migration in [
        inference::MIGRATION,
        include_str!("../../../migrations/0096_cloud_inference_attribution.sql"),
    ] {
        sqlx::raw_sql(migration).execute(pool).await.unwrap();
    }
    sqlx::query("ALTER TABLE api_cloud_workspaces ADD COLUMN provider_sandbox_id text DEFAULT 'fixture-machine'")
        .execute(pool).await.unwrap();
    inference::tests::subscription_fixture(pool).await;
    inference::tests::fixture_subscription(pool, "owner", "cloud", now - 600_000).await;
    let model = inference::Model {
        id: "fixture/model".into(),
        upstream: None,
        label: "Fixture".into(),
        context_window_tokens: 1000,
        max_output_tokens: 100,
        input_micros_per_million: 1_000_000,
        output_micros_per_million: 1_000_000,
        price_version: "v1".into(),
        reasoning: vec![],
        plan_only: false,
        images: false,
        cache: None,
    };
    let store = crate::store::Store::from_pool(pool.clone()).with_inference(
        Inference::new("fixture-key".into(), vec![model], None).unwrap(),
        pool.clone(),
    );
    control.configure_managed_inference(&store).unwrap();
    sqlx::query("UPDATE api_cloud_workspaces SET request_config=request_config || $1 WHERE workspace_id='computer'")
        .bind(json!({"rustManagedInferenceVersion":1, "runtimeCredentialExpiresAtMs":now+3_600_000}))
        .execute(pool).await.unwrap();
    sqlx::query("UPDATE api_cloud_workspaces SET request_config=jsonb_set(jsonb_set(request_config,'{runtimeBootstrapReceipt,capabilities}',$1),'{runtimeBootstrapReceipt,inferenceOwnerId}',to_jsonb(account_id)) WHERE workspace_id='computer'")
        .bind(json!([zuse_protocol::cloud_catalog::MANAGED_INFERENCE_CAPABILITY])).execute(pool).await.unwrap();
    let request = || WorkloadGrantRequest {
        managed_inference: true,
        protocol_version: 1,
        request_id: uuid::Uuid::new_v4().to_string(),
        runtime_generation: 1,
        credential_public_jwk: jwk.into(),
        bindings: vec![],
    };
    let issue = |at| control.workload_grant("computer", "runtime-token", request(), at);
    let grant = issue(now).await.unwrap();
    assert!(grant.get("managedInferenceToken").is_none());
    let plain = open_grant(key, &grant);
    assert_eq!(plain["environment"], json!({}));
    assert_eq!(plain["ownerId"], "owner");
    let token = plain["managedInferenceToken"].as_str().unwrap();
    assert!(control.signer.verify_model_proxy(token, now).is_err());
    let expired = open_grant(key, &issue(now - 301_000).await.unwrap());
    assert!(
        control
            .inference_grant_access(expired["managedInferenceToken"].as_str().unwrap())
            .await
            .is_err()
    );

    struct FixtureIdentity;
    #[async_trait::async_trait]
    impl crate::auth::Identity for FixtureIdentity {
        async fn verify(&self, _: &str) -> Result<Principal, ApiError> {
            panic!("workload grants must never reach the account identity provider")
        }
        async fn membership(&self, _: &str, _: &str) -> Result<crate::auth::Membership, ApiError> {
            panic!("this fixture has no organization membership")
        }
    }
    let state = crate::routes::AppState {
        store,
        runtime: Some(Arc::new(control)),
        identity: Arc::new(FixtureIdentity),
        organizations_enabled: true,
        gateway: Arc::new(crate::gateway::Hub::default()),
    };
    // Treat the entire guest as readable: a shell exports the decrypted grant
    // from a file and attempts ordinary HTTP replay outside the runtime channel.
    let token_file = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(token_file.path(), token).unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/models", listener.local_addr().unwrap());
    let replay_server = tokio::spawn(
        axum::serve(
            listener,
            axum::Router::new()
                .route("/models", axum::routing::get(inference::models))
                .with_state(state.clone()),
        )
        .into_future(),
    );
    let replay = tokio::process::Command::new("sh")
        .args(["-c", r#"token=$(cat "$1"); curl --silent --show-error --header "Authorization: Bearer $token" "$2""#, "grant-replay"])
        .arg(token_file.path()).arg(url).output().await.unwrap();
    assert!(replay.status.success());
    assert!(
        String::from_utf8(replay.stdout)
            .unwrap()
            .contains("inference_gateway_required")
    );
    replay_server.abort();
    let mut headers = HeaderMap::new();
    headers.insert(
        "authorization",
        "Bearer local-account-session".parse().unwrap(),
    );
    assert_eq!(
        inference::models(State(state.clone()), headers.clone())
            .await
            .unwrap_err()
            .code,
        "managed_inference_cloud_computer_required"
    );
    headers.insert("authorization", format!("Bearer {token}").parse().unwrap());
    assert_eq!(
        state
            .access(&headers, crate::access::AccessKind::Content)
            .await
            .err()
            .unwrap()
            .status,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        inference::models(State(state.clone()), headers.clone())
            .await
            .unwrap_err()
            .code,
        "inference_gateway_required"
    );
    assert_eq!(
        inference::models_relay(
            state.store.clone(),
            state.runtime.as_deref(),
            headers.clone(),
            Some("another-computer")
        )
        .await
        .unwrap_err()
        .code,
        "inference_gateway_computer_mismatch"
    );
    assert_eq!(
        inference::workspace_models(State(state.clone()), Path("other".into()), headers.clone())
            .await
            .unwrap_err()
            .code,
        "inference_gateway_required"
    );
    let data = inference::models_relay(
        state.store.clone(),
        state.runtime.as_deref(),
        headers.clone(),
        Some("computer"),
    )
    .await
    .unwrap()
    .0;
    assert_eq!(data["data"][0]["id"], "fixture/model");
    credits_follow_the_computer_not_the_opening_of_its_connection(&state, pool, token, now).await;
    headers.insert("x-zuse-request-id", "attributed".parse().unwrap());
    let body =
        json!({"model":"fixture/model","stream":true,"input":"fixture","max_output_tokens":10});
    let send = || {
        inference::responses_relay(
            state.store.clone(),
            state.runtime.as_deref(),
            headers.clone(),
            body.clone(),
            Some("computer"),
        )
    };
    // Billing writes are disabled in this fixture. Admission still durably
    // records where the request came from, then refuses upstream dispatch.
    assert_eq!(
        send().await.unwrap_err().code,
        "cloud_billing_writes_disabled"
    );
    let ledger: (String, String) = sqlx::query_as(
        "SELECT account_id, computer_id FROM zuse_inference_requests WHERE request_id='attributed'",
    )
    .fetch_one(pool)
    .await
    .unwrap();
    assert_eq!(ledger, ("owner".into(), "computer".into()));

    {
        let mut headers = headers.clone();
        headers.insert("x-zuse-request-id", "ceiling-attempt".parse().unwrap());
        // Reservations, including uncertain admissions, consume the account's
        // ceiling, whichever computer made them. One computer may use it all.
        for (computer, amount, expected) in [
            ("computer", 49_000_000i64, "cloud_billing_writes_disabled"),
            ("computer", 50_000_000i64, "inference_owner_spend_limit"),
            ("other", 50_000_000i64, "inference_owner_spend_limit"),
        ] {
            sqlx::query("INSERT INTO zuse_inference_requests(account_id,request_id,chat_id,model,price_version,state,created_at,estimate_micros,computer_id) VALUES('owner','ceiling','chat','fixture/model','v1','reconciliation',$1,$2,$3)")
            .bind(now).bind(amount).bind(computer).execute(pool).await.unwrap();

            assert_eq!(
                inference::responses_relay(
                    state.store.clone(),
                    state.runtime.as_deref(),
                    headers.clone(),
                    body.clone(),
                    Some("computer")
                )
                .await
                .unwrap_err()
                .code,
                expected
            );
            sqlx::query("DELETE FROM zuse_inference_requests WHERE request_id IN ('ceiling','ceiling-attempt')")
                .execute(pool)
                .await
                .unwrap();
        }
        for n in 0..20 {
            sqlx::query("INSERT INTO zuse_inference_requests(account_id,request_id,chat_id,model,price_version,state,created_at,estimate_micros,computer_id) VALUES('owner',$1,'chat','fixture/model','v1','released',$2,1,'computer')")
            .bind(format!("rate-{n}")).bind(now).execute(pool).await.unwrap();
        }
        assert_eq!(
            inference::responses_relay(
                state.store.clone(),
                state.runtime.as_deref(),
                headers.clone(),
                body.clone(),
                Some("computer")
            )
            .await
            .unwrap_err()
            .code,
            "inference_computer_rate_limit"
        );
        sqlx::query("DELETE FROM zuse_inference_requests WHERE request_id LIKE 'rate-%'")
            .execute(pool)
            .await
            .unwrap();
    }
    {
        let mut headers = headers.clone();
        headers.insert("x-zuse-request-id", "owner-rate-attempt".parse().unwrap());
        for n in 0..60 {
            sqlx::query("INSERT INTO zuse_inference_requests(account_id,request_id,chat_id,model,price_version,state,created_at,estimate_micros,computer_id) VALUES('owner',$1,'chat','fixture/model','v1','released',$2,1,'other-computer')")
                .bind(format!("owner-rate-{n}")).bind(now).execute(pool).await.unwrap();
        }
        assert_eq!(
            inference::responses_relay(
                state.store.clone(),
                state.runtime.as_deref(),
                headers,
                body.clone(),
                Some("computer")
            )
            .await
            .unwrap_err()
            .code,
            "inference_owner_rate_limit"
        );
        sqlx::query("DELETE FROM zuse_inference_requests WHERE request_id LIKE 'owner-rate-%'")
            .execute(pool)
            .await
            .unwrap();
    }
    sqlx::query("UPDATE api_entitlements SET status='grace'")
        .execute(pool)
        .await
        .unwrap();
    assert_eq!(
        send().await.unwrap_err().code,
        "managed_inference_subscription_required"
    );
    sqlx::query("UPDATE api_entitlements SET status='active'")
        .execute(pool)
        .await
        .unwrap();

    sqlx::query("UPDATE api_cloud_workspaces SET account_id='other' WHERE workspace_id='computer'")
        .execute(pool)
        .await
        .unwrap();
    assert_eq!(send().await.unwrap_err().status, StatusCode::UNAUTHORIZED);
    sqlx::query("UPDATE api_cloud_workspaces SET account_id='owner',state='paused',desired_state='paused' WHERE workspace_id='computer'").execute(pool).await.unwrap();
    assert_eq!(send().await.unwrap_err().status, StatusCode::UNAUTHORIZED);
    sqlx::query("UPDATE api_cloud_workspaces SET state='ready',desired_state='ready' WHERE workspace_id='computer'").execute(pool).await.unwrap();
    a_pass_lasts_through_a_sleep_but_not_past_its_computer(&state, pool, token).await;
    let runtime = state.runtime.as_ref().unwrap();
    let renewed = runtime
        .workload_grant("computer", "runtime-token", request(), now)
        .await
        .unwrap();
    let renewed = open_grant(key, &renewed);
    let fresh = renewed["managedInferenceToken"].as_str().unwrap();
    assert!(runtime.inference_grant_access(fresh).await.is_ok());
    // An older server compares this field with the computer's operation, so a
    // pass from this one has to carry it for a rollback.
    let claims = fresh.split('.').nth_back(1).unwrap();
    let claims: Value = serde_json::from_slice(&B64.decode(claims).unwrap()).unwrap();
    assert_eq!(claims["lifecycle_operation"], "wake-1");
    sqlx::query("DELETE FROM api_cloud_workspaces WHERE workspace_id='computer'")
        .execute(pool)
        .await
        .unwrap();
    assert!(runtime.inference_grant_access(fresh).await.is_err());
}

#[test]
fn every_cloud_provider_key_is_a_reserved_workload_secret_name() {
    use zuse_protocol::cloud_computers::ProviderId;
    for id in ProviderId::ALL {
        assert!(!valid_name(id.api_key_env()), "{id:?} key accepted");
    }
    assert!(!valid_name("PRIZED_API_KEY"));
    assert!(valid_name("PROJECT_REGISTRY_TOKEN"));
}

fn open_grant(key: &RsaPrivateKey, grant: &Value) -> Value {
    use aes_gcm::{
        Aes256Gcm, KeyInit, Nonce,
        aead::{Aead, Payload},
    };
    let parts: Vec<_> = grant["sealedGrant"].as_str().unwrap().split('.').collect();
    let cek = key
        .decrypt(rsa::Oaep::new::<Sha256>(), &B64.decode(parts[1]).unwrap())
        .unwrap();
    let mut ciphertext = B64.decode(parts[3]).unwrap();
    ciphertext.extend(B64.decode(parts[4]).unwrap());
    let iv = B64.decode(parts[2]).unwrap();
    let plain = Aes256Gcm::new_from_slice(&cek)
        .unwrap()
        .decrypt(
            Nonce::from_slice(&iv),
            Payload {
                msg: &ciphertext,
                aad: parts[0].as_bytes(),
            },
        )
        .unwrap();
    serde_json::from_slice(&plain).unwrap()
}

/// Every caller is an active member with ID `membership-<user>`.
struct Members;
#[async_trait::async_trait]
impl crate::auth::Identity for Members {
    async fn verify(&self, _: &str) -> Result<Principal, ApiError> {
        unreachable!()
    }
    async fn membership(
        &self,
        actor: &str,
        org: &str,
    ) -> Result<crate::auth::Membership, ApiError> {
        Ok(crate::auth::Membership {
            id: format!("membership-{actor}"),
            user_id: actor.into(),
            organization_id: org.into(),
            status: "active".into(),
            role: crate::auth::MembershipRole {
                slug: "member".into(),
            },
        })
    }
}

fn member_access(role: &str, user: &str, membership: &str) -> Access {
    Access {
        actor: Principal {
            account_id: user.into(),
        },
        scope: Scope::Organization {
            organization_id: "team".into(),
        },
        owner_id: "organization:team".into(),
        membership: Some(crate::auth::Membership {
            id: membership.into(),
            user_id: user.into(),
            organization_id: "team".into(),
            status: "active".into(),
            role: crate::auth::MembershipRole { slug: role.into() },
        }),
    }
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn personal_secrets_reach_only_their_creators_chats_and_win_over_shared_ones() {
    let url = std::env::var("ZUSE_CLOUD_TEST_DATABASE_URL").expect("isolated database required");
    assert!(matches!(
        reqwest::Url::parse(&url).unwrap().host_str(),
        Some("127.0.0.1" | "localhost" | "::1")
    ));
    let admin = PgPool::connect(&url).await.unwrap();
    let schema = format!("personal_{}", uuid::Uuid::new_v4().simple());
    sqlx::query(&format!("CREATE SCHEMA {schema}"))
        .execute(&admin)
        .await
        .unwrap();
    let scope = schema.clone();
    let pool = PgPoolOptions::new()
        .max_connections(3)
        .after_connect(move |connection, _| {
            let scope = scope.clone();
            Box::pin(async move {
                sqlx::query(&format!("SET search_path={scope}"))
                    .execute(connection)
                    .await?;
                Ok(())
            })
        })
        .connect(&url)
        .await
        .unwrap();
    sqlx::raw_sql("CREATE TABLE api_cloud_projects(project_id text PRIMARY KEY,account_id text,included boolean); CREATE TABLE api_cloud_workspaces(workspace_id text PRIMARY KEY,account_id text,project_id text,request_config jsonb,state text,desired_state text,runtime_credential_hash text); CREATE TABLE zuse_rust_control_owners(resource_kind text,resource_id text,backend text,generation bigint); INSERT INTO api_cloud_projects VALUES('repo','organization:team',true); INSERT INTO zuse_rust_control_owners VALUES('workspace','alice-chat','rust',1),('workspace','bob-chat','rust',1); CREATE TABLE api_github_enrollments(organization_id text,account_id text,installation_id bigint,data jsonb); CREATE TABLE api_github_join_policies(organization_id text,installation_id bigint,data jsonb)").execute(&pool).await.unwrap();
    for migration in [
        include_str!("../../../migrations/0019_workload_secrets.sql"),
        include_str!("../../../migrations/0077_workspace_environment.sql"),
    ] {
        sqlx::raw_sql(migration).execute(&pool).await.unwrap();
    }
    let master = MasterKey::parse(&B64.encode([71; 32])).unwrap();
    let signing = ed25519_dalek::SigningKey::from_bytes(&[72; 32]);
    let signer=TicketSigner::from_jwk(&json!({"kty":"OKP","crv":"Ed25519","d":B64.encode([72;32]),"x":B64.encode(signing.verifying_key().as_bytes())}).to_string(),"https://fixture.example").unwrap();
    let control = RuntimeControl::from_pool(pool.clone(), master, signer);
    control
        .configure_scope_authority(std::sync::Arc::new(Members), None, true)
        .unwrap();
    let developer = member_access("developer", "alice", "membership-alice");
    let member = member_access("member", "bob", "membership-bob");
    let save = |name: &str, value: &str, scope| SaveWorkloadSecret {
        name: name.into(),
        value: value.into(),
        expected_revision: 0,
        scope,
    };
    // Members cannot change shared secrets; developers can.
    assert_eq!(
        control
            .save_workload_secret(
                &member,
                "repo",
                save("NPM_TOKEN", "shared-value", SecretScope::Shared),
                10
            )
            .await
            .unwrap_err()
            .code,
        "workspace_environment_editor_required"
    );
    let shared = control
        .save_workload_secret(
            &developer,
            "repo",
            save("NPM_TOKEN", "shared-value", SecretScope::Shared),
            10,
        )
        .await
        .unwrap();
    let shared_id = shared["secretId"].as_str().unwrap().to_owned();
    // Anyone who runs chats keeps personal secrets of their own.
    let mine = control
        .save_workload_secret(
            &member,
            "repo",
            save("NPM_TOKEN", "bob-value", SecretScope::Personal),
            11,
        )
        .await
        .unwrap();
    assert_eq!(mine["scope"], "personal");
    let mine_id = mine["secretId"].as_str().unwrap().to_owned();
    assert!(mine_id.starts_with("psecret_"));
    let extra = control
        .save_workload_secret(
            &member,
            "repo",
            save("BOB_ONLY", "bob-extra", SecretScope::Personal),
            12,
        )
        .await
        .unwrap();
    let extra_id = extra["secretId"].as_str().unwrap().to_owned();
    // Listing shows shared secrets and only the caller's own personal ones.
    let bob_list = control.workload_secrets(&member, "repo").await.unwrap();
    assert_eq!(bob_list["secrets"].as_array().unwrap().len(), 3);
    assert_eq!(bob_list["canEditShared"], false);
    assert_eq!(bob_list["personalAvailable"], true);
    let alice_list = control.workload_secrets(&developer, "repo").await.unwrap();
    assert_eq!(alice_list["secrets"].as_array().unwrap().len(), 1);
    assert!(!alice_list.to_string().contains("bob-value"));
    // Nobody else can delete a personal secret.
    assert!(
        control
            .revoke_workload_secret(&developer, "repo", &mine_id, 1, 13)
            .await
            .is_err()
    );
    // New chats bind their creator's personal secrets only.
    let mut tx = pool.begin().await.unwrap();
    let bob_bindings = control
        .personal_workload_bindings_tx(&mut tx, "organization:team", "repo", "membership-bob")
        .await
        .unwrap();
    let alice_bindings = control
        .personal_workload_bindings_tx(&mut tx, "organization:team", "repo", "membership-alice")
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(bob_bindings.len(), 2);
    assert!(alice_bindings.is_empty());

    let key = RsaPrivateKey::new(&mut rand::thread_rng(), 2048).unwrap();
    let public = RsaPublicKey::from(&key);
    let jwk=json!({"kty":"RSA","e":B64.encode(public.e().to_bytes_be()),"n":B64.encode(public.n().to_bytes_be())}).to_string();
    let thumb = credential_thumbprint(&jwk).unwrap();
    let chat = |id: &str, creator: &str, bindings: Vec<String>| json!({"rustActorId":creator,"runtimeGeneration":1,"gatewayEpoch":1,"runtimeRpcProtocol":zuse_protocol::cloud_gateway::RUST_RPC,"runtimeBootstrapReceipt":{"workspaceId":id,"generation":1,"gatewayEpoch":1},"runtimeCredentialExpiresAtMs":10000,"runtimeCredentialKeyThumbprint":thumb,"rustWorkloadSecretsVersion":1,"workloadSecretBindings":bindings,"sharingPolicy":{"creatorSubject":creator,"creatorMembershipId":format!("membership-{creator}"),"audience":"organization","permission":"edit","grants":[],"revision":1}});
    let mut bob_all = vec![shared_id.clone()];
    bob_all.extend(bob_bindings.clone());
    for (id, config) in [
        ("bob-chat", chat("bob-chat", "bob", bob_all.clone())),
        // Alice's chat even lists Bob's secret IDs: never delivered.
        ("alice-chat", chat("alice-chat", "alice", bob_all.clone())),
    ] {
        sqlx::query(
            "INSERT INTO api_cloud_workspaces VALUES($1,'organization:team','repo',$2,'ready','ready',$3)",
        )
        .bind(id)
        .bind(config)
        .bind(hash("runtime-token"))
        .execute(&pool)
        .await
        .unwrap();
    }
    let request = |bindings: Vec<String>| WorkloadGrantRequest {
        managed_inference: false,
        protocol_version: 1,
        request_id: uuid::Uuid::new_v4().to_string(),
        runtime_generation: 1,
        credential_public_jwk: jwk.clone(),
        bindings,
    };
    let grant = control
        .workload_grant("bob-chat", "runtime-token", request(bob_all.clone()), 100)
        .await
        .unwrap();
    let value = open_grant(&key, &grant);
    assert_eq!(value["environment"]["NPM_TOKEN"], "bob-value");
    assert_eq!(value["environment"]["BOB_ONLY"], "bob-extra");
    assert_eq!(value["bindings"].as_object().unwrap().len(), 3);
    // Alice's chat gets the shared value and never Bob's personal one.
    assert_eq!(
        control
            .workload_grant(
                "alice-chat",
                "runtime-token",
                request(vec![shared_id.clone(), extra_id.clone()]),
                100
            )
            .await
            .unwrap_err()
            .code,
        "workload_secret_revoked"
    );
    let grant = control
        .workload_grant(
            "alice-chat",
            "runtime-token",
            request(vec![shared_id.clone()]),
            100,
        )
        .await
        .unwrap();
    assert_eq!(
        open_grant(&key, &grant)["environment"]["NPM_TOKEN"],
        "shared-value"
    );
    // Removing the personal value falls back to the shared one.
    control
        .revoke_workload_secret(&member, "repo", &mine_id, 1, 200)
        .await
        .unwrap();
    let grant = control
        .workload_grant(
            "bob-chat",
            "runtime-token",
            request(vec![shared_id.clone()]),
            201,
        )
        .await
        .unwrap();
    assert_eq!(
        open_grant(&key, &grant)["environment"]["NPM_TOKEN"],
        "shared-value"
    );
    pool.close().await;
    sqlx::query(&format!("DROP SCHEMA {schema} CASCADE"))
        .execute(&admin)
        .await
        .unwrap();
    admin.close().await;
}
