use super::*;
use crate::providers::{
    ExecResult, ListedMachine, Machine, MachineState,
    contract::{Allocation, OperationState, ProviderOperation},
    manifest::API_KEY,
};
use axum::{body::Body, http::Request};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use std::sync::Mutex;
use tower::ServiceExt;

/// How the fake provider answers, chosen by the start of its API key so each
/// test uses its own keys.
#[derive(Clone, Copy, Debug)]
enum Behaviour {
    Lists,
    Inspects,
    Rejects,
    Busy,
    FindsProbe,
}
fn behaviour(key: &str) -> Behaviour {
    for (prefix, behaviour) in [
        ("lists", Behaviour::Lists),
        ("inspects", Behaviour::Inspects),
        ("rejects", Behaviour::Rejects),
        ("busy", Behaviour::Busy),
        ("finds", Behaviour::FindsProbe),
    ] {
        if key.starts_with(prefix) {
            return behaviour;
        }
    }
    Behaviour::Rejects
}

/// Adapters built so far, by API key.
static CONNECTS: Mutex<BTreeMap<String, usize>> = Mutex::new(BTreeMap::new());
pub(crate) fn connects(key: &str) -> usize {
    CONNECTS.lock().unwrap().get(key).copied().unwrap_or(0)
}

pub(crate) struct FakePlugin;
pub(crate) static FAKE_PLUGINS: &[&dyn ProviderPlugin] = &[&FakePlugin];
impl ProviderPlugin for FakePlugin {
    fn manifest(&self) -> &'static ProviderManifest {
        &crate::providers::boxd::MANIFEST
    }
    fn connect(&self, config: &ProviderConfig) -> Result<Arc<dyn Provider>, ProviderError> {
        let key = config.api_key_for(ProviderId::Boxd)?;
        if key.starts_with("unbuildable") {
            return Err(ProviderError::Rejected);
        }
        *CONNECTS.lock().unwrap().entry(key.clone()).or_default() += 1;
        Ok(Arc::new(FakeProvider {
            behaviour: behaviour(&key),
        }))
    }
}

struct FakeProvider {
    behaviour: Behaviour,
}
#[async_trait::async_trait]
impl Provider for FakeProvider {
    fn id(&self) -> ProviderId {
        ProviderId::Boxd
    }
    async fn inspect(&self, id: &str) -> Result<Option<Machine>, ProviderError> {
        match self.behaviour {
            Behaviour::Inspects => Ok(None),
            Behaviour::FindsProbe => Ok(Some(Machine {
                id: id.into(),
                name: id.into(),
                state: MachineState::Running,
                vcpu: None,
                memory_bytes: None,
            })),
            Behaviour::Busy => Err(ProviderError::Unavailable),
            _ => Err(ProviderError::Rejected),
        }
    }
    async fn list_machines(&self) -> Result<Option<Vec<ListedMachine>>, ProviderError> {
        match self.behaviour {
            Behaviour::Lists => Ok(Some(vec![])),
            Behaviour::Rejects => Err(ProviderError::Rejected),
            _ => Ok(None),
        }
    }
    async fn find_allocation(&self, _: &str) -> Result<Option<Machine>, ProviderError> {
        Err(ProviderError::Rejected)
    }
    async fn allocate(&self, _: &Allocation<'_>) -> Result<Machine, ProviderError> {
        Err(ProviderError::Rejected)
    }
    async fn sleep(&self, _: &str) -> Result<ProviderOperation, ProviderError> {
        Err(ProviderError::Rejected)
    }
    async fn resume(&self, _: &str, _: u32) -> Result<ProviderOperation, ProviderError> {
        Err(ProviderError::Rejected)
    }
    async fn delete(&self, _: &str) -> Result<ProviderOperation, ProviderError> {
        Err(ProviderError::Rejected)
    }
    async fn operation(&self, _: &ProviderOperation) -> Result<OperationState, ProviderError> {
        Err(ProviderError::Rejected)
    }
    async fn execute(&self, _: &str, _: &str) -> Result<ExecResult, ProviderError> {
        Err(ProviderError::Rejected)
    }
    async fn upload(&self, _: &str, _: &str, _: &[u8]) -> Result<(), ProviderError> {
        Err(ProviderError::Rejected)
    }
}

pub(crate) fn master(seed: u8) -> MasterKey {
    MasterKey::parse(&URL_SAFE_NO_PAD.encode([seed; 32])).unwrap()
}
fn fields(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect()
}
fn lazy() -> ProviderConnections {
    let pool = PgPool::connect_lazy("postgres://nobody@127.0.0.1:1/none").unwrap();
    ProviderConnections::with_plugins(pool, master(91), FAKE_PLUGINS)
}

#[tokio::test]
async fn sealing_is_bound_to_account_connection_and_epoch() {
    let connections = lazy();
    let boxd = &crate::providers::boxd::MANIFEST;
    let config = ProviderConfig::from_fields(boxd, &fields(&[(API_KEY, "sealed-secret")])).unwrap();
    let sealed = connections.seal("user-a", "pconn_1", 3, &config).unwrap();
    assert!(!sealed.contains("sealed-secret"));
    let opened = connections
        .open("user-a", "pconn_1", 3, "boxd", &sealed)
        .unwrap();
    assert_eq!(opened.get(API_KEY), Some("sealed-secret"));
    for (account, id, epoch) in [
        ("user-b", "pconn_1", 3),
        ("user-a", "pconn_2", 3),
        ("user-a", "pconn_1", 2),
        ("user-a", "pconn_1", 4),
    ] {
        assert_eq!(
            connections
                .open(account, id, epoch, "boxd", &sealed)
                .unwrap_err(),
            "provider_connection_unreadable",
            "{account} {id} {epoch}"
        );
    }
    // Another server key cannot open it either.
    let other = ProviderConnections::with_plugins(
        PgPool::connect_lazy("postgres://nobody@127.0.0.1:1/none").unwrap(),
        master(92),
        FAKE_PLUGINS,
    );
    assert!(other.open("user-a", "pconn_1", 3, "boxd", &sealed).is_err());
    // Only plugins this process has.
    assert_eq!(
        connections
            .open("user-a", "pconn_1", 3, "e2b", &sealed)
            .unwrap_err(),
        "provider_connection_provider_unknown"
    );
}

#[test]
fn client_input_is_checked_against_the_manifest() {
    let boxd = &crate::providers::boxd::MANIFEST;
    let code = |pairs: &[(&str, &str)]| client_config(boxd, &fields(pairs)).err().map(|e| e.code);
    assert_eq!(code(&[(API_KEY, "k")]), None);
    assert_eq!(
        code(&[(API_KEY, "k"), ("base_url", "https://eu.boxd.example")]),
        None
    );
    assert_eq!(code(&[]), Some("provider_connection_field_missing"));
    assert_eq!(
        code(&[(API_KEY, "")]),
        Some("provider_connection_field_empty")
    );
    assert_eq!(
        code(&[(API_KEY, "k"), ("BOXD_ORG", "x")]),
        Some("provider_connection_field_unknown")
    );
    assert_eq!(
        code(&[(API_KEY, "k\nnext")]),
        Some("invalid_provider_connection")
    );
    let long = "k".repeat(MAX_VALUE_BYTES + 1);
    assert_eq!(
        code(&[(API_KEY, &long)]),
        Some("invalid_provider_connection")
    );
    for refused in [
        "http://eu.boxd.example",
        "https://localhost",
        "https://127.0.0.1",
        "https://[::1]",
        "https://10.0.0.5",
        "https://metadata.internal",
        "https://box.local",
        "https://intranet",
        "https://user:pass@eu.boxd.example",
        "https://eu.boxd.example:8443",
        "file:///etc/passwd",
    ] {
        assert_eq!(
            code(&[(API_KEY, "k"), ("base_url", refused)]),
            Some("provider_connection_endpoint_refused"),
            "{refused}"
        );
    }
    assert!(endpoint_allowed("hibernate"));
    assert!(endpoint_allowed("https://eu.boxd.example:443/v1"));
    assert!(label(" Work ").is_ok_and(|l| l == "Work"));
    assert!(label("").is_err());
    assert!(label("a\tb").is_err());
    assert!(label(&"x".repeat(MAX_LABEL_CHARS + 1)).is_err());
}

#[tokio::test]
async fn the_cheap_read_lists_or_inspects() {
    let check_with = |behaviour| async move { check(&FakeProvider { behaviour }).await };
    assert_eq!(check_with(Behaviour::Lists).await, Ok(()));
    assert_eq!(check_with(Behaviour::Inspects).await, Ok(()));
    assert_eq!(
        check_with(Behaviour::Rejects).await,
        Err(ProviderError::Rejected)
    );
    assert_eq!(
        check_with(Behaviour::Busy).await,
        Err(ProviderError::Unavailable)
    );
    assert_eq!(
        check_with(Behaviour::FindsProbe).await,
        Err(ProviderError::InvalidResponse)
    );
    assert_eq!(
        verdict(ProviderError::Rejected),
        Verdict::Failed("provider_credentials_rejected")
    );
    assert_eq!(
        verdict(ProviderError::RateLimited),
        Verdict::Retry("provider_rate_limited")
    );
}

/// A schema with the legacy catalog, jobs and this table.
pub(crate) struct Db {
    admin: PgPool,
    schema: String,
    pub(crate) pool: PgPool,
}
impl Db {
    pub(crate) async fn new() -> Self {
        let url = std::env::var("ZUSE_CLOUD_TEST_DATABASE_URL").expect("isolated database");
        assert!(matches!(
            reqwest::Url::parse(&url).unwrap().host_str(),
            Some("localhost" | "127.0.0.1" | "::1")
        ));
        let admin = PgPool::connect(&url).await.unwrap();
        let schema = format!("provider_connections_{}", uuid::Uuid::new_v4().simple());
        sqlx::query(&format!("CREATE SCHEMA {schema}"))
            .execute(&admin)
            .await
            .unwrap();
        let scope = schema.clone();
        let pool = sqlx::postgres::PgPoolOptions::new()
            .max_connections(4)
            .after_connect(move |c, _| {
                let scope = scope.clone();
                Box::pin(async move {
                    sqlx::query(&format!("SET search_path={scope}"))
                        .execute(c)
                        .await?;
                    Ok(())
                })
            })
            .connect(&url)
            .await
            .unwrap();
        for sql in [
            include_str!("../../tests/fixtures/legacy-catalog.sql"),
            crate::jobs::MIGRATION,
            include_str!("../../migrations/0067_provider_connections.sql"),
        ] {
            sqlx::raw_sql(sql).execute(&pool).await.unwrap();
        }
        Self {
            admin,
            schema,
            pool,
        }
    }
    pub(crate) fn connections(&self) -> ProviderConnections {
        ProviderConnections::with_plugins(self.pool.clone(), master(93), FAKE_PLUGINS)
    }
    pub(crate) async fn run(&self, sql: &str) {
        sqlx::raw_sql(sql).execute(&self.pool).await.unwrap();
    }
    async fn status(&self, id: &str) -> (String, Option<String>, i64) {
        sqlx::query_as(
            "SELECT status,failure_code,epoch FROM zuse_rust_provider_connections WHERE connection_id=$1",
        )
        .bind(id)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }
    pub(crate) async fn close(self) {
        self.pool.close().await;
        sqlx::query(&format!("DROP SCHEMA {} CASCADE", self.schema))
            .execute(&self.admin)
            .await
            .unwrap();
    }
}

pub(crate) async fn connect(
    connections: &ProviderConnections,
    account: &str,
    key: &str,
    now: i64,
) -> String {
    let created = connections
        .create(
            account,
            CreateConnection {
                provider: "boxd".into(),
                label: "Mine".into(),
                fields: fields(&[(API_KEY, key)]),
            },
            now,
        )
        .await
        .unwrap();
    created["connectionId"].as_str().unwrap().to_owned()
}
fn rotation(key: &str) -> RotateConnection {
    RotateConnection {
        fields: fields(&[(API_KEY, key)]),
        label: None,
    }
}

struct Accounts;
#[async_trait::async_trait]
impl crate::auth::Identity for Accounts {
    async fn verify(&self, token: &str) -> Result<crate::auth::Principal, ApiError> {
        Ok(crate::auth::Principal {
            account_id: format!("user-{token}"),
        })
    }
    async fn membership(&self, _: &str, _: &str) -> Result<crate::auth::Membership, ApiError> {
        Err(ApiError::forbidden("organization_access_denied"))
    }
}

async fn call(
    app: &axum::Router,
    method: &str,
    path: &str,
    token: &str,
    body: Option<Value>,
) -> (StatusCode, String) {
    let request = Request::builder()
        .method(method)
        .uri(path)
        .header("authorization", format!("Bearer {token}"))
        .header("content-type", "application/json");
    let request = match body {
        Some(body) => request.body(Body::from(body.to_string())),
        None => request.body(Body::empty()),
    }
    .unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .unwrap();
    (status, String::from_utf8(bytes.to_vec()).unwrap())
}

fn router(db: &Db, enabled: bool) -> axum::Router {
    let store = crate::store::Store::from_pool(db.pool.clone())
        .with_provider_connections(enabled.then(|| db.connections()));
    crate::routes::router(
        crate::routes::AppState {
            store,
            identity: Arc::new(Accounts),
            organizations_enabled: false,
            organization_ids: Arc::new(vec![]),
            runtime: None,
            gateway: Arc::new(crate::gateway::Hub::default()),
        },
        vec![],
    )
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn routes_are_hidden_when_off_and_never_return_secrets() {
    let db = Db::new().await;
    let off = router(&db, false);
    let create = json!({"provider":"boxd","label":"Mine","fields":{"api_key":"lists-route-secret","organization":"acme"}});
    assert_eq!(
        call(&off, "GET", "/v1/cloud/provider-connections", "bob", None)
            .await
            .0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        call(
            &off,
            "POST",
            "/v1/cloud/provider-connections",
            "bob",
            Some(create.clone())
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );

    let app = router(&db, true);
    let (status, body) = call(
        &app,
        "POST",
        "/v1/cloud/provider-connections",
        "bob",
        Some(create.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(!body.contains("lists-route-secret"));
    let created: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(created["status"], "verifying");
    assert_eq!(created["fields"], json!({"organization":"acme"}));
    assert_eq!(created["secretsSet"], json!(["api_key"]));
    let id = created["connectionId"].as_str().unwrap().to_owned();
    let stored: (String, Value) = sqlx::query_as(
        "SELECT sealed_config,public_config FROM zuse_rust_provider_connections WHERE connection_id=$1",
    )
    .bind(&id)
    .fetch_one(&db.pool)
    .await
    .unwrap();
    assert!(!stored.0.contains("lists-route-secret"));
    assert!(!stored.1.to_string().contains("lists-route-secret"));

    // Bad input.
    for (body, code) in [
        (
            json!({"provider":"nimbus","label":"x","fields":{"api_key":"k"}}),
            "provider_connection_provider_unknown",
        ),
        (
            json!({"provider":"boxd","label":"x","fields":{"api_key":"k","base_url":"https://127.0.0.1"}}),
            "provider_connection_endpoint_refused",
        ),
        (
            json!({"provider":"boxd","label":"x","fields":{}}),
            "provider_connection_field_missing",
        ),
        (
            json!({"provider":"boxd","label":"x","fields":{"api_key":"k"},"extra":1}),
            "invalid_provider_connection",
        ),
    ] {
        let (status, response) = call(
            &app,
            "POST",
            "/v1/cloud/provider-connections",
            "bob",
            Some(body),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{response}");
        assert!(response.contains(code), "{response}");
    }
    // Over the body limit: refused before the label is even read.
    let huge = json!({"provider":"boxd","label":"x".repeat(100_000),"fields":{"api_key":"k"}});
    assert_eq!(
        call(
            &app,
            "POST",
            "/v1/cloud/provider-connections",
            "bob",
            Some(huge)
        )
        .await,
        (
            StatusCode::BAD_REQUEST,
            json!({"error":"invalid_provider_connection"}).to_string()
        )
    );

    let (status, body) = call(&app, "GET", "/v1/cloud/provider-connections", "bob", None).await;
    assert_eq!(status, StatusCode::OK);
    assert!(!body.contains("lists-route-secret"));
    let listed: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(listed["connections"].as_array().unwrap().len(), 1);
    // Another account sees and changes nothing.
    let (_, body) = call(&app, "GET", "/v1/cloud/provider-connections", "eve", None).await;
    assert_eq!(
        serde_json::from_str::<Value>(&body).unwrap()["connections"],
        json!([])
    );
    let rotate = json!({"fields":{"api_key":"lists-rotated-secret"}});
    let path = format!("/v1/cloud/provider-connections/{id}/rotate");
    assert_eq!(
        call(&app, "POST", &path, "eve", Some(rotate.clone()))
            .await
            .0,
        StatusCode::NOT_FOUND
    );
    // Too soon after the last change.
    assert_eq!(
        call(&app, "POST", &path, "bob", Some(rotate.clone()))
            .await
            .0,
        StatusCode::TOO_MANY_REQUESTS
    );
    db.run("UPDATE zuse_rust_provider_connections SET updated_at=updated_at-60000,status='failed'")
        .await;
    let (status, body) = call(&app, "POST", &path, "bob", Some(rotate)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(!body.contains("lists-rotated-secret"));
    let rotated: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(rotated["status"], "verifying");
    // Rotation replaces every field.
    assert_eq!(rotated["fields"], json!({}));
    assert_eq!(db.status(&id).await.2, 2);

    // Removal waits for computers using it.
    db.run(&format!("UPDATE api_cloud_workspaces SET request_config=jsonb_build_object('providerConnectionId','{id}') WHERE workspace_id='ws-bob'")).await;
    let path = format!("/v1/cloud/provider-connections/{id}");
    assert_eq!(
        call(&app, "DELETE", &path, "eve", None).await.0,
        StatusCode::NOT_FOUND
    );
    let (status, body) = call(&app, "DELETE", &path, "bob", None).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert!(body.contains("provider_connection_in_use"));
    db.run("UPDATE api_cloud_workspaces SET state='deleted' WHERE workspace_id='ws-bob'")
        .await;
    assert_eq!(
        call(&app, "DELETE", &path, "bob", None).await.0,
        StatusCode::OK
    );
    assert_eq!(db.status(&id).await, ("revoked".into(), None, 3));
    let sealed: Option<String> = sqlx::query_scalar(
        "SELECT sealed_config FROM zuse_rust_provider_connections WHERE connection_id=$1",
    )
    .bind(&id)
    .fetch_one(&db.pool)
    .await
    .unwrap();
    assert_eq!(sealed, None);
    let (_, body) = call(&app, "GET", "/v1/cloud/provider-connections", "bob", None).await;
    assert_eq!(
        serde_json::from_str::<Value>(&body).unwrap()["connections"],
        json!([])
    );
    assert_eq!(
        call(&app, "DELETE", &path, "bob", None).await.0,
        StatusCode::NOT_FOUND
    );
    db.close().await;
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn verification_sets_ready_or_failed_with_a_code() {
    let db = Db::new().await;
    let connections = db.connections();
    let now = chrono::Utc::now().timestamp_millis();
    assert!(!connections.verify_once(now).await.unwrap());
    let unique = uuid::Uuid::new_v4().simple().to_string();
    let lists = connect(&connections, "user-a", &format!("lists-{unique}"), now).await;
    let inspects = connect(&connections, "user-a", &format!("inspects-{unique}"), now).await;
    let rejects = connect(&connections, "user-a", &format!("rejects-{unique}"), now).await;
    let finds = connect(&connections, "user-a", &format!("finds-{unique}"), now).await;
    let unbuildable = connect(
        &connections,
        "user-a",
        &format!("unbuildable-{unique}"),
        now,
    )
    .await;
    let busy = connect(&connections, "user-a", &format!("busy-{unique}"), now).await;
    // A ciphertext moved to another account does not open.
    let moved = connect(
        &connections,
        "user-a",
        &format!("lists-moved-{unique}"),
        now,
    )
    .await;
    db.run(&format!(
        "UPDATE zuse_rust_provider_connections SET account_id='user-b' WHERE connection_id='{moved}'"
    ))
    .await;
    let mut verified = 0;
    while connections.verify_once(now).await.unwrap() {
        verified += 1;
    }
    assert_eq!(verified, 7);
    assert_eq!(db.status(&lists).await, ("ready".into(), None, 1));
    assert_eq!(db.status(&inspects).await, ("ready".into(), None, 1));
    assert_eq!(
        db.status(&rejects).await,
        (
            "failed".into(),
            Some("provider_credentials_rejected".into()),
            1
        )
    );
    assert_eq!(
        db.status(&finds).await.1.as_deref(),
        Some("provider_invalid_response")
    );
    assert_eq!(
        db.status(&unbuildable).await.1.as_deref(),
        Some("provider_configuration_invalid")
    );
    assert_eq!(
        db.status(&moved).await,
        (
            "failed".into(),
            Some("provider_connection_unreadable".into()),
            1
        )
    );
    // Transient failures wait and try again, then give up.
    assert_eq!(
        db.status(&busy).await,
        ("verifying".into(), Some("provider_unavailable".into()), 1)
    );
    let due: i64 = sqlx::query_scalar(
        "SELECT due_at FROM zuse_rust_provider_connections WHERE connection_id=$1",
    )
    .bind(&busy)
    .fetch_one(&db.pool)
    .await
    .unwrap();
    assert!(due > now);
    db.run(&format!("UPDATE zuse_rust_provider_connections SET due_at=0,attempts={} WHERE connection_id='{busy}'", MAX_ATTEMPTS - 1)).await;
    assert!(connections.verify_once(now).await.unwrap());
    assert_eq!(db.status(&busy).await.0, "failed");
    // A live lease is not claimed twice; an expired one is.
    let again = connect(
        &connections,
        "user-a",
        &format!("lists-again-{unique}"),
        now,
    )
    .await;
    db.run(&format!("UPDATE zuse_rust_provider_connections SET lease_id='other',lease_expires_at={} WHERE connection_id='{again}'", now + 1000)).await;
    assert!(!connections.verify_once(now).await.unwrap());
    assert!(connections.verify_once(now + 1000).await.unwrap());
    assert_eq!(db.status(&again).await.0, "ready");
    db.close().await;
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn resolver_caches_by_epoch_and_refuses_other_connections() {
    let db = Db::new().await;
    let connections = db.connections();
    let now = chrono::Utc::now().timestamp_millis();
    let unique = uuid::Uuid::new_v4().simple().to_string();
    let first = format!("lists-first-{unique}");
    let id = connect(&connections, "user-a", &first, now).await;
    let code = |result: Result<Arc<dyn Provider>, ApiError>| result.err().map(|e| e.code);
    // Not verified yet.
    assert_eq!(
        code(connections.resolve("user-a", &id, ProviderId::Boxd).await),
        Some("cloud_provider_connection_not_ready")
    );
    assert!(connections.verify_once(now).await.unwrap());
    let resolved = connections
        .resolve("user-a", &id, ProviderId::Boxd)
        .await
        .unwrap();
    let again = connections
        .resolve("user-a", &id, ProviderId::Boxd)
        .await
        .unwrap();
    assert!(Arc::ptr_eq(&resolved, &again));
    // Verification connected once; resolving connected once more, then cached.
    assert_eq!(connects(&first), 2);
    assert_eq!(
        code(connections.resolve("user-b", &id, ProviderId::Boxd).await),
        Some("cloud_provider_connection_not_found")
    );
    assert_eq!(
        code(
            connections
                .resolve("user-a", "pconn_missing", ProviderId::Boxd)
                .await
        ),
        Some("cloud_provider_connection_not_found")
    );
    assert_eq!(
        code(connections.resolve("user-a", &id, ProviderId::E2b).await),
        Some("cloud_provider_connection_mismatch")
    );

    // A new epoch is verified again and builds a new adapter.
    let second = format!("lists-second-{unique}");
    let later = now + CHANGE_INTERVAL_MS + 60_000;
    connections
        .rotate("user-a", &id, rotation(&second), later)
        .await
        .unwrap();
    assert_eq!(
        code(connections.resolve("user-a", &id, ProviderId::Boxd).await),
        Some("cloud_provider_connection_not_ready")
    );
    assert!(connections.verify_once(later).await.unwrap());
    let rotated = connections
        .resolve("user-a", &id, ProviderId::Boxd)
        .await
        .unwrap();
    assert!(!Arc::ptr_eq(&resolved, &rotated));
    assert_eq!(connects(&second), 2);
    assert_eq!(connects(&first), 2);
    // Another process (no rotation seen here) still keys by epoch.
    let other = db.connections();
    let fresh = other
        .resolve("user-a", &id, ProviderId::Boxd)
        .await
        .unwrap();
    assert!(!Arc::ptr_eq(&fresh, &rotated));
    assert_eq!(connects(&second), 3);
    db.run(&format!(
        "UPDATE zuse_rust_provider_connections SET status='failed' WHERE connection_id='{id}'"
    ))
    .await;
    assert_eq!(
        code(other.resolve("user-a", &id, ProviderId::Boxd).await),
        Some("cloud_provider_connection_not_ready")
    );
    db.close().await;
}
