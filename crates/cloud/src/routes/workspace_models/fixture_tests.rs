//! Full proxy transport against loopback HTTP and an isolated real shared wallet.
use super::*;
use crate::{
    auth::{Identity, Membership, MembershipRole, Principal},
    billing::BillingControl,
    connections::ConnectionControl,
    crypto::MasterKey,
};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};

struct Member(AtomicBool);
#[async_trait::async_trait]
impl Identity for Member {
    async fn verify(&self, token: &str) -> Result<Principal, ApiError> {
        if token != "actor-bearer" {
            return Err(ApiError::unauthorized("fixture_bearer"));
        }
        Ok(Principal {
            account_id: "alice".into(),
        })
    }
    async fn membership(&self, actor: &str, org: &str) -> Result<Membership, ApiError> {
        if !self.0.load(Ordering::SeqCst) || actor != "alice" || org != "team" {
            return Err(ApiError::forbidden("fixture_removed"));
        }
        Ok(Membership {
            id: "original-membership".into(),
            user_id: actor.into(),
            organization_id: org.into(),
            status: "active".into(),
            role: MembershipRole {
                slug: "member".into(),
            },
        })
    }
}
#[derive(Clone)]
struct Provider(Arc<AtomicUsize>, Arc<AtomicUsize>);
struct LiveStream {
    sent: bool,
    dropped: Arc<AtomicUsize>,
}
impl futures::Stream for LiveStream {
    type Item = Result<Bytes, std::io::Error>;
    fn poll_next(
        mut self: std::pin::Pin<&mut Self>,
        _: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Self::Item>> {
        if !self.sent {
            self.sent = true;
            std::task::Poll::Ready(Some(Ok(Bytes::from_static(b"data: hello\n\n"))))
        } else {
            std::task::Poll::Pending
        }
    }
}
impl Drop for LiveStream {
    fn drop(&mut self) {
        self.dropped.fetch_add(1, Ordering::SeqCst);
    }
}
async fn upstream(
    State(provider): State<Provider>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    assert_eq!(headers["x-api-key"], "workspace-secret-api-key");
    assert_eq!(headers["anthropic-version"], "2023-06-01");
    assert_eq!(headers["anthropic-beta"], "claude-code-2025-02-19");
    assert_eq!(headers["openai-beta"], "responses=v1");
    for name in [
        "authorization",
        "x-zuse-workspace",
        "cookie",
        "x-private-header",
    ] {
        assert!(!headers.contains_key(name), "caller header leaked: {name}");
    }
    provider.0.fetch_add(1, Ordering::SeqCst);
    if body["mode"] == "error" {
        return (
            StatusCode::UNAUTHORIZED,
            [
                ("set-cookie", "workspace-secret-api-key"),
                ("www-authenticate", "workspace-secret-api-key"),
                ("location", "https://evil.invalid"),
            ],
            "workspace-secret-api-key actor-bearer private provider diagnostic",
        )
            .into_response();
    }
    if body["mode"] == "stream" {
        let source = LiveStream {
            sent: false,
            dropped: provider.1.clone(),
        };
        return (
            [
                ("content-type", "text/event-stream"),
                ("set-cookie", "workspace-secret-api-key"),
                ("x-provider-private", "private diagnostic"),
            ],
            axum::body::Body::from_stream(source),
        )
            .into_response();
    }
    (
        [
            ("content-type", "application/json"),
            ("set-cookie", "workspace-secret-api-key"),
            ("x-provider-private", "private diagnostic"),
        ],
        Json(json!({"content":[{"type":"text","text":"hello"}]})),
    )
        .into_response()
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn loopback_native_proxy_keeps_wallet_empty_and_revokes_live_byok() {
    let database = std::env::var("ZUSE_CLOUD_TEST_DATABASE_URL").unwrap();
    assert!(matches!(
        reqwest::Url::parse(&database).unwrap().host_str(),
        Some("localhost" | "127.0.0.1")
    ));
    let admin = sqlx::PgPool::connect(&database).await.unwrap();
    let schema = format!("native_proxy_{}", uuid::Uuid::new_v4().simple());
    sqlx::raw_sql(&format!("CREATE SCHEMA {schema}"))
        .execute(&admin)
        .await
        .unwrap();
    let mut url = reqwest::Url::parse(&database).unwrap();
    url.query_pairs_mut()
        .append_pair("options", &format!("-csearch_path={schema}"));
    let pool = sqlx::PgPool::connect(url.as_str()).await.unwrap();
    for sql in [
        include_str!("../../../migrations/0000_application.sql"),
        include_str!("../../../migrations/0001_control_plane.sql"),
        crate::billing::native::MIGRATION,
        include_str!("../../../migrations/0071_workspace_agreements.sql"),
        include_str!("../../../migrations/0072_workspace_memberships.sql"),
        include_str!("../../../migrations/0075_workspace_commerce_controls.sql"),
    ] {
        sqlx::raw_sql(sql).execute(&pool).await.unwrap();
    }
    sqlx::raw_sql("CREATE TABLE cloud_agent_connections(owner_id text,connection_id text,agent text,method text,state text,credential_ciphertext text,version bigint,authority_epoch bigint,expires_at bigint,created_at bigint,member_id text)").execute(&pool).await.unwrap();
    let now = chrono::Utc::now().timestamp_millis();
    let terms = zuse_protocol::workspace_agreement::WorkspaceAgreement {
        max_concurrent_machines: None,
        seat_price_micros: None,
        seat_price_id: None,
        plan_id: "partner-zero-minutes".into(),
        name: "Partner".into(),
        price_micros: 30_000_000,
        interval: zuse_protocol::workspace_agreement::AgreementInterval::Month,
        included_machine_minutes: 0,
        capabilities: zuse_protocol::workspace_agreement::AgreementCapabilities {
            own_machines: true,
            byok: true,
            hosted_compute: true,
            hosted_models: true,
        },
    };
    sqlx::query("INSERT INTO zuse_brokeboy_agreement_terms VALUES($1,$2,$3)")
        .bind(&terms.plan_id)
        .bind(serde_json::to_value(&terms).unwrap())
        .bind(now)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO zuse_brokeboy_workspace_agreements VALUES('organization:team',1,$1,$2,NULL,'fixture','{}','fixture',$2)").bind(&terms.plan_id).bind(now).execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO api_entitlements(entitlement_id,account_id,kind,offer_id,provider,status,paid_through,credit_balance,created_at,updated_at) VALUES('paid','organization:team','cloud-workspace',$1,'stripe','active',$2,0,$3,$3)").bind(&terms.plan_id).bind(now+60000).bind(now).execute(&pool).await.unwrap();
    let engine = brokeboy::Billing::open(
        brokeboy::core::models::DatabaseConnection {
            driver: brokeboy::core::schema::Dialect::Postgres,
            url: url.to_string(),
            max_connections: Some(4),
            acquire_timeout_ms: Some(3000),
        },
        Default::default(),
    )
    .await
    .unwrap();
    engine.call("catalog.publish",json!({"catalog":{"features":[{"id":"zuse-usd","kind":"consumable"}],"plans":[]},"expectedRevision":0})).await.unwrap();
    engine
        .call(
            "customers.create",
            json!({"id":"organization:team","idempotencyKey":"fixture-customer"}),
        )
        .await
        .unwrap();
    let balance = || {
        engine.call(
            "credits.balance",
            json!({"customerId":"organization:team","feature":"zuse-usd"}),
        )
    };
    let before = balance().await.unwrap();
    assert_eq!(before["available"], "0");
    let master = MasterKey::parse(&URL_SAFE_NO_PAD.encode([61; 32])).unwrap();
    let cipher = master.seal_api("agent-connection:organization:team:key", &json!({"formatVersion":1,"agent":"claude","method":"api-key","secret":"workspace-secret-api-key"}).to_string()).unwrap();
    sqlx::query("INSERT INTO cloud_agent_connections VALUES('organization:team','key','claude','api-key','connected',$1,1,1,NULL,0)").bind(cipher).execute(&pool).await.unwrap();
    let member = Arc::new(Member(AtomicBool::new(true)));
    let mut state = AppState {
        store: Store::from_pool(pool.clone())
            .with_connections(ConnectionControl::from_pool(
                pool.clone(),
                master,
                vec!["organization:team".into(), "alice".into()],
            ))
            .with_billing_control(BillingControl::from_pool(
                pool.clone(),
                vec!["organization:team".into()],
            )),
        identity: member.clone(),
        organizations_enabled: true,
        organization_ids: Arc::new(vec!["team".into()]),
        runtime: None,
        gateway: Arc::new(crate::gateway::Hub::default()),
    };
    let signing = ed25519_dalek::SigningKey::from_bytes(&[93; 32]);
    let jwk = json!({"kty":"OKP","crv":"Ed25519","d":URL_SAFE_NO_PAD.encode([93;32]),"x":URL_SAFE_NO_PAD.encode(signing.verifying_key().as_bytes())});
    let runtime = Arc::new(
        crate::runtime::RuntimeControl::from_pool(
            pool.clone(),
            MasterKey::parse(&URL_SAFE_NO_PAD.encode([61; 32])).unwrap(),
            crate::tickets::TicketSigner::from_jwk(&jwk.to_string(), "https://api.fixture.invalid")
                .unwrap(),
        )
        .with_credential_authority(state.store.connections.as_ref().unwrap().clone()),
    );
    runtime
        .configure_scope_authority(member.clone(), None, vec!["team".into()])
        .unwrap();
    let config = json!({"runtimeGeneration":1,"gatewayEpoch":1,"runtimeBootstrapReceipt":{"workspaceId":"private-chat","generation":1,"gatewayEpoch":1},"runtimeCredentialExpiresAtMs":now+600000,"runtimeCredentialKeyThumbprint":"thumb","runtimeSigningKeyThumbprint":"signing","providerAuthMode":"broker-v1","rustActorId":"alice","agent":"claude","agentConnectionId":"key","agentConnectionOwnerId":"organization:team","sharingPolicy":{"creatorSubject":"alice","creatorMembershipId":"original-membership"},"rustRuntimeStorage":{"storageIncarnationId":"disk"},"rustStorageEnrollment":{"phase":"committed","generation":1,"sourceSandboxId":"sandbox","storageIncarnationId":"disk","credentialKeyThumbprint":"thumb","signingKeyThumbprint":"signing"}});
    sqlx::query("INSERT INTO api_cloud_projects(project_id,account_id,repository_identity,repository_url,display_name,default_branch,visibility,git_connection_kind,configuration_digest,state,idempotency_key,created_at,updated_at) VALUES('project','organization:team','repo','https://github.com/example/repo','Project','main','private','public','digest','ready','project',0,0)").execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO api_cloud_project_builds(build_id,project_id,account_id,provider,template_version,configuration_digest,state,idempotency_key,next_action_at,created_at,updated_at) VALUES('build','project','organization:team','boxd','fixture','digest','ready','build',0,0,0)").execute(&pool).await.unwrap();
    sqlx::query(
        "INSERT INTO zuse_rust_control_owners VALUES('workspace','private-chat','rust',1,$1)",
    )
    .bind(now)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO api_cloud_workspaces(workspace_id,account_id,project_id,build_id,provider,provider_sandbox_id,chat_id,initial_session_id,branch,base_ref,state,desired_state,status_code,idempotency_key,request_config,next_action_at,created_at,updated_at,last_activity_at,runtime_credential_hash) VALUES('private-chat','organization:team','project','build','boxd','sandbox','hosted-chat','session','main','main','ready','ready','ready','task',$1,0,0,0,0,$2)").bind(config).bind({use sha2::Digest;format!("{:x}",sha2::Sha256::digest(b"runtime-secret"))}).execute(&pool).await.unwrap();
    let (hosted_token, base) = runtime
        .issue_model_proxy(
            "private-chat",
            "runtime-secret",
            "claude",
            "organization:team",
            "key",
            1,
            now,
        )
        .await
        .unwrap();
    assert_eq!(base, "https://api.fixture.invalid/v1/runtime/models/claude");
    assert!(
        crate::routes::workspace_model_controls::require_raw_grant_policy(
            &pool,
            "organization:team",
            "organization:team",
            "key"
        )
        .await
        .is_err()
    );
    state.runtime = Some(runtime.clone());
    let calls = Arc::new(AtomicUsize::new(0));
    let dropped = Arc::new(AtomicUsize::new(0));
    let provider_dropped = dropped.clone();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let target = format!("http://{}/messages", listener.local_addr().unwrap());
    let provider = tokio::spawn(async move {
        axum::serve(
            listener,
            Router::new()
                .route("/messages", post(upstream))
                .with_state(Provider(calls, provider_dropped)),
        )
        .await
        .unwrap()
    });
    let invoke = move |headers: HeaderMap, Json(body): Json<Value>| {
        let state = state.clone();
        let target = target.clone();
        async move {
            infer_to(
                state,
                headers,
                "team".into(),
                "claude".into(),
                "messages".into(),
                ChatQuery {
                    chat_id: "private-chat".into(),
                    connection_id: Some("key".into()),
                    authority_epoch: None,
                },
                body,
                &target,
            )
            .await
        }
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}/proxy", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        axum::serve(listener, Router::new().route("/proxy", post(invoke)))
            .await
            .unwrap()
    });
    let client = reqwest::Client::new();
    let send = |mode: &str| {
        client
            .post(&origin)
            .bearer_auth("actor-bearer")
            .header("anthropic-beta", "claude-code-2025-02-19")
            .header("openai-beta", "responses=v1")
            .header("x-zuse-workspace", "organization:team")
            .header("cookie", "actor-private")
            .header("x-private-header", "do-not-forward")
            .json(&json!({"mode":mode,"model":"claude-fixture"}))
    };
    let response = send("ok").send().await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    for name in [
        "set-cookie",
        "www-authenticate",
        "location",
        "x-provider-private",
    ] {
        assert!(!response.headers().contains_key(name));
    }
    assert_eq!(
        response.json::<Value>().await.unwrap()["content"][0]["text"],
        "hello"
    );
    let hosted = |mode: &str| {
        client
            .post(&origin)
            .bearer_auth(&hosted_token)
            .header("anthropic-beta", "claude-code-2025-02-19")
            .header("openai-beta", "responses=v1")
            .json(&json!({"mode":mode,"model":"claude-fixture"}))
    };
    let reply = hosted("ok").send().await.unwrap();
    assert_eq!(reply.status(), StatusCode::OK);
    assert!(
        !reply
            .text()
            .await
            .unwrap()
            .contains("workspace-secret-api-key")
    );
    let response = hosted("stream").send().await.unwrap();
    let mut hosted_stream = response.bytes_stream();
    assert!(hosted_stream.next().await.unwrap().is_ok());
    sqlx::query("UPDATE api_cloud_workspaces SET runtime_credential_hash='revoked' WHERE workspace_id='private-chat'").execute(&pool).await.unwrap();
    assert_eq!(
        hosted("ok").send().await.unwrap().status(),
        StatusCode::UNAUTHORIZED
    );
    let revoked = tokio::time::timeout(Duration::from_secs(8), hosted_stream.next())
        .await
        .expect("runtime revocation stops silent hosted inference");
    assert!(revoked.is_none() || revoked.unwrap().is_err());
    sqlx::query("UPDATE api_cloud_workspaces SET runtime_credential_hash=$1 WHERE workspace_id='private-chat'").bind({use sha2::Digest;format!("{:x}",sha2::Sha256::digest(b"runtime-secret"))}).execute(&pool).await.unwrap();
    let response = send("error").send().await.unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    for name in ["set-cookie", "www-authenticate", "location"] {
        assert!(!response.headers().contains_key(name));
    }
    let body = response.text().await.unwrap();
    assert!(body.contains("native_model_upstream_rejected"));
    assert!(!body.contains("workspace-secret-api-key"));
    assert!(!body.contains("actor-bearer"));
    assert!(!body.contains("private provider diagnostic"));
    let response = send("stream").send().await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let mut stream = response.bytes_stream();
    assert!(String::from_utf8_lossy(&stream.next().await.unwrap().unwrap()).contains("hello"));
    member.0.store(false, Ordering::SeqCst);
    let revoked = tokio::time::timeout(Duration::from_secs(8), stream.next())
        .await
        .expect("silent upstream revoked within lease");
    assert!(revoked.is_none() || revoked.unwrap().is_err());
    let denied = send("ok").send().await.unwrap();
    assert_eq!(denied.status(), StatusCode::FORBIDDEN);
    member.0.store(true, Ordering::SeqCst);
    let response = send("stream").send().await.unwrap();
    let mut canceled = response.bytes_stream();
    assert!(canceled.next().await.unwrap().is_ok());
    let before_cancel = dropped.load(Ordering::SeqCst);
    drop(canceled);
    tokio::time::timeout(Duration::from_secs(3), async {
        while dropped.load(Ordering::SeqCst) <= before_cancel {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("client cancellation drops real upstream response body");
    let response = send("stream").send().await.unwrap();
    let mut restricted = response.bytes_stream();
    assert!(restricted.next().await.unwrap().is_ok());
    sqlx::query("INSERT INTO zuse_workspace_model_policy VALUES('team',1,true,'[\"other-model\"]','admin',$1)").bind(now).execute(&pool).await.unwrap();
    let revoked = tokio::time::timeout(Duration::from_secs(8), restricted.next())
        .await
        .expect("policy revocation closes a silent upstream");
    assert!(revoked.is_none() || revoked.unwrap().is_err());
    assert_eq!(
        send("ok").send().await.unwrap().status(),
        StatusCode::CONFLICT
    );
    sqlx::query("DELETE FROM zuse_workspace_model_policy WHERE organization_id='team'")
        .execute(&pool)
        .await
        .unwrap();
    let response = send("stream").send().await.unwrap();
    let mut credential_stream = response.bytes_stream();
    assert!(credential_stream.next().await.unwrap().is_ok());
    sqlx::query("UPDATE cloud_agent_connections SET authority_epoch=2,state='revoked' WHERE connection_id='key'").execute(&pool).await.unwrap();
    let revoked = tokio::time::timeout(Duration::from_secs(8), credential_stream.next())
        .await
        .expect("credential revocation stops silent real HTTP stream");
    assert!(revoked.is_none() || revoked.unwrap().is_err());
    sqlx::query("INSERT INTO cloud_agent_connections VALUES('alice','new-personal-key','claude','api-key','connected','not-decrypted-on-conflict',1,1,NULL,0)").execute(&pool).await.unwrap();
    let changed = send("ok").send().await.unwrap();
    assert_eq!(changed.status(), StatusCode::CONFLICT);
    assert!(
        changed
            .text()
            .await
            .unwrap()
            .contains("native_model_connection_changed"),
        "a stale selected key must not silently switch to another credential"
    );
    assert_eq!(
        balance().await.unwrap(),
        before,
        "BYOK must not reserve, debit or grant shared wallet credits"
    );
    let ledger: i64 = sqlx::query_scalar("SELECT count(*) FROM api_cloud_billing_ledger")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(ledger, 0);
    server.abort();
    provider.abort();
    engine.close().await.unwrap();
    pool.close().await;
    sqlx::raw_sql(&format!("DROP SCHEMA {schema} CASCADE"))
        .execute(&admin)
        .await
        .unwrap();
    admin.close().await;
}
