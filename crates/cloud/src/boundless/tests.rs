use super::*;
use crate::crypto::MasterKey;
use axum::{
    Json, Router,
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    response::IntoResponse,
    routing::{delete, get, post, put},
};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

#[derive(Default)]
struct MockState {
    expected_prov_key: String,
    users_by_ext: BTreeMap<String, Value>,
    users_by_id: BTreeMap<String, Value>,
    subscriptions: BTreeMap<String, Value>,
    keys: BTreeMap<String, Vec<Value>>,
    last_idempotency_key: Option<String>,
    last_key_models: Option<Vec<String>>,
    last_usage_group_by: Option<String>,
    force_response: Option<(StatusCode, Option<String>, Option<u64>)>,
}

fn check_auth(headers: &HeaderMap, state: &MockState) -> Result<(), axum::response::Response> {
    if let Some((status, body, retry_after)) = &state.force_response {
        let mut resp = (*status, body.clone().unwrap_or_default()).into_response();
        if let Some(secs) = retry_after {
            resp.headers_mut()
                .insert("retry-after", secs.to_string().parse().unwrap());
        }
        return Err(resp);
    }
    let auth = headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default();
    if auth != format!("Bearer {}", state.expected_prov_key) {
        return Err(StatusCode::UNAUTHORIZED.into_response());
    }
    Ok(())
}

async fn mock_create_user(
    State(shared): State<Arc<Mutex<MockState>>>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Result<(StatusCode, Json<Value>), axum::response::Response> {
    let mut state = shared.lock().unwrap();
    check_auth(&headers, &state)?;
    state.last_idempotency_key = headers
        .get("idempotency-key")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let ext = body["external_id"]
        .as_str()
        .ok_or_else(|| StatusCode::UNPROCESSABLE_ENTITY.into_response())?
        .to_owned();
    if let Some(existing) = state.users_by_ext.get(&ext) {
        return Ok((StatusCode::OK, Json(existing.clone())));
    }
    let id = format!("vu_{}", state.users_by_id.len() + 1);
    let user = json!({
        "id": id,
        "external_id": ext,
        "name": body.get("name").cloned().unwrap_or(Value::Null),
        "subscription": Value::Null,
        "created_at": "2026-12-17T11:00:00Z"
    });
    state.users_by_ext.insert(ext, user.clone());
    state.users_by_id.insert(id, user.clone());
    Ok((StatusCode::CREATED, Json(user)))
}

async fn mock_list_users(
    State(shared): State<Arc<Mutex<MockState>>>,
    headers: HeaderMap,
    Query(params): Query<BTreeMap<String, String>>,
) -> Result<Json<Value>, axum::response::Response> {
    let state = shared.lock().unwrap();
    check_auth(&headers, &state)?;
    let users: Vec<Value> = if let Some(ext) = params.get("external_id") {
        state.users_by_ext.get(ext).cloned().into_iter().collect()
    } else {
        state.users_by_id.values().cloned().collect()
    };
    Ok(Json(json!({ "data": users })))
}

async fn mock_get_user(
    State(shared): State<Arc<Mutex<MockState>>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Value>, axum::response::Response> {
    let state = shared.lock().unwrap();
    check_auth(&headers, &state)?;
    state
        .users_by_id
        .get(&id)
        .cloned()
        .map(Json)
        .ok_or_else(|| StatusCode::NOT_FOUND.into_response())
}

async fn mock_delete_user(
    State(shared): State<Arc<Mutex<MockState>>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<StatusCode, axum::response::Response> {
    let mut state = shared.lock().unwrap();
    check_auth(&headers, &state)?;
    state.last_idempotency_key = headers
        .get("idempotency-key")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let Some(user) = state.users_by_id.remove(&id) else {
        return Err(StatusCode::NOT_FOUND.into_response());
    };
    if let Some(ext) = user["external_id"].as_str() {
        state.users_by_ext.remove(ext);
    }
    state.subscriptions.remove(&id);
    state.keys.remove(&id);
    Ok(StatusCode::NO_CONTENT)
}

async fn mock_set_sub(
    State(shared): State<Arc<Mutex<MockState>>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(body): Json<Value>,
) -> Result<Json<Value>, axum::response::Response> {
    let mut state = shared.lock().unwrap();
    check_auth(&headers, &state)?;
    if !state.users_by_id.contains_key(&id) {
        return Err(StatusCode::NOT_FOUND.into_response());
    }
    state.last_idempotency_key = headers
        .get("idempotency-key")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let plan = body["plan"]
        .as_str()
        .ok_or_else(|| StatusCode::UNPROCESSABLE_ENTITY.into_response())?;
    let sub = json!({
        "user_id": id,
        "plan": plan,
        "status": "active",
        "current_period_end": "2027-01-17T11:00:00Z",
        "limits": { "concurrency": if plan == "max" { 6 } else { 3 } }
    });
    state.subscriptions.insert(id, sub.clone());
    Ok(Json(sub))
}

async fn mock_cancel_sub(
    State(shared): State<Arc<Mutex<MockState>>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<StatusCode, axum::response::Response> {
    let mut state = shared.lock().unwrap();
    check_auth(&headers, &state)?;
    state.last_idempotency_key = headers
        .get("idempotency-key")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    state.subscriptions.remove(&id);
    Ok(StatusCode::NO_CONTENT)
}

async fn mock_mint_key(
    State(shared): State<Arc<Mutex<MockState>>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(body): Json<Value>,
) -> Result<(StatusCode, Json<Value>), axum::response::Response> {
    let mut state = shared.lock().unwrap();
    check_auth(&headers, &state)?;
    if !state.users_by_id.contains_key(&id) {
        return Err(StatusCode::NOT_FOUND.into_response());
    }
    state.last_key_models = body.get("models").and_then(|v| {
        v.as_array().map(|arr| {
            arr.iter()
                .filter_map(|m| m.as_str().map(str::to_owned))
                .collect()
        })
    });
    let entry = state.keys.entry(id.clone()).or_default();
    let key_id = format!("key_{}", entry.len() + 1);
    let secret = format!("sk-boundless-secret-{key_id}");
    let summary = json!({
        "id": key_id,
        "user_id": id,
        "name": body.get("name").cloned().unwrap_or(json!("default")),
        "expires_at": body.get("expires_at").cloned().unwrap_or(Value::Null),
    });
    entry.push(summary);
    Ok((
        StatusCode::CREATED,
        Json(json!({
            "id": key_id,
            "user_id": id,
            "key": secret,
            "name": body.get("name").cloned().unwrap_or(json!("default")),
            "expires_at": body.get("expires_at").cloned().unwrap_or(Value::Null),
        })),
    ))
}

async fn mock_list_keys(
    State(shared): State<Arc<Mutex<MockState>>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Value>, axum::response::Response> {
    let state = shared.lock().unwrap();
    check_auth(&headers, &state)?;
    let keys = state.keys.get(&id).cloned().unwrap_or_default();
    Ok(Json(json!({ "data": keys })))
}

async fn mock_revoke_key(
    State(shared): State<Arc<Mutex<MockState>>>,
    headers: HeaderMap,
    Path((id, key_id)): Path<(String, String)>,
) -> Result<StatusCode, axum::response::Response> {
    let mut state = shared.lock().unwrap();
    check_auth(&headers, &state)?;
    if let Some(list) = state.keys.get_mut(&id) {
        list.retain(|k| k["id"] != key_id);
    }
    Ok(StatusCode::NO_CONTENT)
}

async fn mock_usage(
    State(shared): State<Arc<Mutex<MockState>>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Query(params): Query<BTreeMap<String, String>>,
) -> Result<Json<Value>, axum::response::Response> {
    let mut state = shared.lock().unwrap();
    check_auth(&headers, &state)?;
    if !state.users_by_id.contains_key(&id) {
        return Err(StatusCode::NOT_FOUND.into_response());
    }
    state.last_usage_group_by = params.get("group_by").cloned();
    Ok(Json(json!({
        "user_id": id,
        "from": params.get("from").cloned().unwrap_or_else(|| "2026-12-01".into()),
        "to": params.get("to").cloned().unwrap_or_else(|| "2026-12-17".into()),
        "requests": 42,
        "input_tokens": 120_000,
        "output_tokens": 15_000,
        "by_model": [{ "model": "deepseek/deepseek-v4.1-flash-1214", "requests": 42 }]
    })))
}

async fn mock_ping(
    State(shared): State<Arc<Mutex<MockState>>>,
    headers: HeaderMap,
) -> Result<Json<Value>, axum::response::Response> {
    let state = shared.lock().unwrap();
    check_auth(&headers, &state)?;
    Ok(Json(json!({ "enabled": true, "cap": 25 })))
}

async fn mock_team_usage(
    State(shared): State<Arc<Mutex<MockState>>>,
    headers: HeaderMap,
) -> Result<Json<Value>, axum::response::Response> {
    let state = shared.lock().unwrap();
    check_auth(&headers, &state)?;
    Ok(Json(json!({
        "data": [{ "user_id": "vu_1", "date": "2026-12-17", "requests": 42 }]
    })))
}

async fn spawn_mock(prov_key: &str) -> (String, Arc<Mutex<MockState>>) {
    let shared = Arc::new(Mutex::new(MockState {
        expected_prov_key: prov_key.into(),
        ..Default::default()
    }));
    let app = Router::new()
        .route("/v1/provisioning/ping", get(mock_ping))
        .route(
            "/v1/provisioning/users",
            post(mock_create_user).get(mock_list_users),
        )
        .route(
            "/v1/provisioning/users/{id}",
            get(mock_get_user).delete(mock_delete_user),
        )
        .route(
            "/v1/provisioning/users/{id}/subscription",
            put(mock_set_sub).delete(mock_cancel_sub),
        )
        .route(
            "/v1/provisioning/users/{id}/keys",
            post(mock_mint_key).get(mock_list_keys),
        )
        .route(
            "/v1/provisioning/users/{id}/keys/{key_id}",
            delete(mock_revoke_key),
        )
        .route("/v1/provisioning/users/{id}/usage", get(mock_usage))
        .route("/v1/provisioning/usage", get(mock_team_usage))
        .with_state(shared.clone());

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (format!("http://{addr}"), shared)
}

#[tokio::test]
async fn provisioning_client_full_lifecycle() {
    let (origin, state) = spawn_mock("sk-prov-test").await;
    let client = BoundlessClient::new(origin, "sk-prov-test".into()).unwrap();

    // 0. Ping verifies key validity, enabled flag, and cap.
    let ping = client.ping().await.unwrap();
    assert!(ping.enabled);
    assert_eq!(ping.cap, Some(25));

    // 1. Create user with Idempotency-Key & verify idempotency on external_id.
    let u1 = client
        .create_or_get_user("organization:org_1", Some("Acme"), None, Some("create-1"))
        .await
        .unwrap();
    assert_eq!(u1.external_id, "organization:org_1");
    assert_eq!(
        state.lock().unwrap().last_idempotency_key.as_deref(),
        Some("create-1")
    );
    let u2 = client
        .create_or_get_user("organization:org_1", Some("Acme"), None, Some("create-1"))
        .await
        .unwrap();
    assert_eq!(u1.id, u2.id);

    // 2. List & get user.
    let listed = client.list_users(Some("organization:org_1")).await.unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, u1.id);
    let fetched = client.get_user(&u1.id).await.unwrap();
    assert_eq!(fetched.id, u1.id);

    // 3. Assign subscription with idempotency key.
    let sub = client
        .set_subscription(&u1.id, "max", false, Some("idem-1"))
        .await
        .unwrap();
    assert_eq!(sub.plan, "max");
    assert_eq!(sub.status, "active");
    assert_eq!(sub.limits.as_ref().and_then(|l| l.concurrency), Some(6));
    assert_eq!(
        state.lock().unwrap().last_idempotency_key.as_deref(),
        Some("idem-1")
    );

    // 4. Mint (with models filter), list, and revoke key.
    let allowed = vec!["deepseek/deepseek-v4.1-flash-1214".to_owned()];
    let k1 = client
        .mint_key(
            &u1.id,
            Some("zuse-relay"),
            None,
            Some(&allowed),
            Some("key-1"),
        )
        .await
        .unwrap();
    assert!(k1.key.as_str().starts_with("sk-boundless-secret-"));
    assert_eq!(
        state.lock().unwrap().last_key_models.as_deref(),
        Some(allowed.as_slice())
    );
    let keys = client.list_keys(&u1.id).await.unwrap();
    assert_eq!(keys.len(), 1);
    assert_eq!(keys[0].id, k1.id);
    client
        .revoke_key(&u1.id, &k1.id, Some("rev-1"))
        .await
        .unwrap();
    assert!(client.list_keys(&u1.id).await.unwrap().is_empty());

    // 5. Usage report (per-user with group_by=key, plus team-wide usage).
    let usage = client
        .get_usage(&u1.id, Some("2026-12-01"), Some("2026-12-17"), Some("key"))
        .await
        .unwrap();
    assert_eq!(usage.requests, 42);
    assert_eq!(usage.input_tokens, 120_000);
    assert_eq!(usage.output_tokens, 15_000);
    assert_eq!(
        state.lock().unwrap().last_usage_group_by.as_deref(),
        Some("key")
    );
    let team_usage = client
        .get_team_usage(
            Some("2026-12-01"),
            Some("2026-12-17"),
            Some("model"),
            Some(1000),
            None,
        )
        .await
        .unwrap();
    assert_eq!(team_usage["data"][0]["requests"], 42);

    // 6. Cancel subscription & delete user (404 delete is idempotent).
    client
        .cancel_subscription(&u1.id, Some("cancel-1"))
        .await
        .unwrap();
    client.delete_user(&u1.id, Some("del-1")).await.unwrap();
    client.delete_user(&u1.id, Some("del-1")).await.unwrap();
}

#[tokio::test]
async fn provisioning_client_error_mapping() {
    let (origin, state) = spawn_mock("sk-prov-test").await;
    let bad_auth = BoundlessClient::new(origin.clone(), "sk-prov-wrong".into()).unwrap();
    let err = bad_auth
        .create_or_get_user("user:1", None, None, None)
        .await
        .unwrap_err();
    assert!(matches!(err, BoundlessError::Unauthorized));

    let client = BoundlessClient::new(origin, "sk-prov-test".into()).unwrap();

    // 402 payment_failed -> 503 boundless_provider_unavailable (never leaks billing details).
    state.lock().unwrap().force_response = Some((
        StatusCode::PAYMENT_REQUIRED,
        Some(r#"{"code":"payment_failed"}"#.into()),
        None,
    ));
    let err = client
        .create_or_get_user("user:1", None, None, None)
        .await
        .unwrap_err();
    assert!(matches!(err, BoundlessError::PaymentRequired));
    assert_eq!(err.into_api_error().code, "boundless_provider_unavailable");

    // 403 virtual_users_disabled -> 503 boundless_provisioning_disabled.
    state.lock().unwrap().force_response = Some((
        StatusCode::FORBIDDEN,
        Some(r#"{"code":"virtual_users_disabled"}"#.into()),
        None,
    ));
    let err = client.ping().await.unwrap_err();
    assert!(matches!(err, BoundlessError::Disabled));
    assert_eq!(err.into_api_error().code, "boundless_provisioning_disabled");

    // 409 virtual_user_limit_reached -> 503 boundless_capacity_reached.
    state.lock().unwrap().force_response = Some((
        StatusCode::CONFLICT,
        Some(r#"{"code":"virtual_user_limit_reached"}"#.into()),
        None,
    ));
    let err = client
        .create_or_get_user("user:1", None, None, None)
        .await
        .unwrap_err();
    assert!(matches!(
        err,
        BoundlessError::Conflict(Some(ref c)) if c == "virtual_user_limit_reached"
    ));
    assert_eq!(err.into_api_error().code, "boundless_capacity_reached");

    // 422 plan_not_allowed.
    state.lock().unwrap().force_response = Some((
        StatusCode::UNPROCESSABLE_ENTITY,
        Some(r#"{"code":"plan_not_allowed"}"#.into()),
        None,
    ));
    let err = client
        .create_or_get_user("user:1", None, None, None)
        .await
        .unwrap_err();
    assert!(matches!(
        err,
        BoundlessError::Unprocessable(Some(ref c)) if c == "plan_not_allowed"
    ));

    // 429 with Retry-After header.
    state.lock().unwrap().force_response = Some((StatusCode::TOO_MANY_REQUESTS, None, Some(12)));
    let err = client
        .create_or_get_user("user:1", None, None, None)
        .await
        .unwrap_err();
    assert!(matches!(
        err,
        BoundlessError::RateLimited {
            retry_after_secs: Some(12)
        }
    ));
}

#[test]
fn key_encryption_binds_aad_to_account_id() {
    let master = MasterKey::parse(&B64.encode([42u8; 32])).unwrap();
    let ciphertext = master
        .seal_api(&store::aad_context("user:alice"), "sk-secret-alice")
        .unwrap();
    let decrypted = master
        .open_api(&store::aad_context("user:alice"), &ciphertext)
        .unwrap();
    assert_eq!(decrypted.as_slice(), b"sk-secret-alice");

    // Attempting to decrypt under a different account_id must fail authentication.
    assert!(
        master
            .open_api(&store::aad_context("user:bob"), &ciphertext)
            .is_err()
    );
}

#[test]
fn url_and_plan_map_validation() {
    assert_eq!(DEFAULT_API_URL, "https://api.inference.boundless.network");
    assert_eq!(
        validate_origin_url("https://api.inference.boundless.network/", API_URL_ENV).unwrap(),
        "https://api.inference.boundless.network"
    );
    assert_eq!(
        validate_origin_url("http://127.0.0.1:9000/", API_URL_ENV).unwrap(),
        "http://127.0.0.1:9000"
    );
    assert!(validate_origin_url("http://api.inference.boundless.network", API_URL_ENV).is_err());
    assert!(validate_origin_url("https://user:pass@api.boundless.network", API_URL_ENV).is_err());
    assert!(validate_origin_url("https://api.boundless.network?a=1", API_URL_ENV).is_err());

    let defaults = default_plan_map();
    assert!(!defaults.contains_key("cloud-trial"));
    assert!(!defaults.contains_key("cloud"));
    assert_eq!(
        zuse_protocol::cloud_billing::plans::BOUNDLESS_MAX_PRICE_MICROS,
        209_000_000
    );
    assert_eq!(
        defaults
            .get(zuse_protocol::cloud_billing::plans::BOUNDLESS_MAX_OFFER)
            .map(String::as_str),
        Some("max")
    );

    let parsed = parse_plan_map(r#"{"boundless-max-v1":"max","boundless-pro-v1":"pro"}"#).unwrap();
    assert_eq!(
        parsed.get("boundless-max-v1").map(String::as_str),
        Some("max")
    );
    assert!(parse_plan_map(r#"{"boundless-max-v1":""}"#).is_err());
}

#[derive(Default)]
struct FakeProvisioning {
    created: Mutex<Vec<String>>,
    subs: Mutex<Vec<(String, String)>>,
    minted: Mutex<u32>,
    revoked: Mutex<Vec<String>>,
    deleted: Mutex<Vec<String>>,
    fail_next_sub: Mutex<bool>,
}

#[async_trait::async_trait]
impl ProvisioningBackend for FakeProvisioning {
    async fn ping(&self) -> Result<PingStatus, BoundlessError> {
        Ok(PingStatus {
            enabled: true,
            cap: Some(25),
        })
    }
    async fn create_or_get_user(
        &self,
        external_id: &str,
        name: Option<&str>,
        _metadata: Option<&BTreeMap<String, String>>,
        _idempotency_key: Option<&str>,
    ) -> Result<VirtualUser, BoundlessError> {
        let mut created = self.created.lock().unwrap();
        created.push(external_id.to_owned());
        Ok(VirtualUser {
            id: format!("vu_{}", created.len()),
            external_id: external_id.to_owned(),
            name: name.map(str::to_owned),
            subscription: None,
            created_at: Some("2026-12-18T00:00:00Z".into()),
        })
    }
    async fn delete_user(
        &self,
        user_id: &str,
        _idempotency_key: Option<&str>,
    ) -> Result<(), BoundlessError> {
        self.deleted.lock().unwrap().push(user_id.to_owned());
        Ok(())
    }
    async fn set_subscription(
        &self,
        user_id: &str,
        plan: &str,
        _cancel_at_period_end: bool,
        _idempotency_key: Option<&str>,
    ) -> Result<Subscription, BoundlessError> {
        let mut fail = self.fail_next_sub.lock().unwrap();
        if *fail {
            *fail = false;
            return Err(BoundlessError::RateLimited {
                retry_after_secs: Some(5),
            });
        }
        self.subs
            .lock()
            .unwrap()
            .push((user_id.to_owned(), plan.to_owned()));
        Ok(Subscription {
            user_id: Some(user_id.to_owned()),
            plan: plan.to_owned(),
            status: "active".into(),
            current_period_end: Some("2027-01-18T00:00:00Z".into()),
            limits: Some(SubscriptionLimits {
                concurrency: Some(6),
            }),
        })
    }
    async fn cancel_subscription(
        &self,
        user_id: &str,
        _idempotency_key: Option<&str>,
    ) -> Result<(), BoundlessError> {
        self.subs
            .lock()
            .unwrap()
            .push((user_id.to_owned(), "canceled".into()));
        Ok(())
    }
    async fn mint_key(
        &self,
        user_id: &str,
        name: Option<&str>,
        expires_at: Option<&str>,
        _models: Option<&[String]>,
        _idempotency_key: Option<&str>,
    ) -> Result<MintedKey, BoundlessError> {
        let mut n = self.minted.lock().unwrap();
        *n += 1;
        Ok(MintedKey {
            id: format!("key_{}", *n),
            user_id: user_id.to_owned(),
            key: Zeroizing::new(format!("sk-fake-{}", *n)),
            name: name.map(str::to_owned),
            expires_at: expires_at.map(str::to_owned),
        })
    }
    async fn revoke_key(
        &self,
        _user_id: &str,
        key_id: &str,
        _idempotency_key: Option<&str>,
    ) -> Result<(), BoundlessError> {
        self.revoked.lock().unwrap().push(key_id.to_owned());
        Ok(())
    }
    async fn get_usage(
        &self,
        user_id: &str,
        from: Option<&str>,
        to: Option<&str>,
        _group_by: Option<&str>,
    ) -> Result<UsageReport, BoundlessError> {
        Ok(UsageReport {
            user_id: user_id.to_owned(),
            from: from.map(str::to_owned),
            to: to.map(str::to_owned),
            requests: 7,
            input_tokens: 1000,
            output_tokens: 200,
            by_model: vec![],
            by_key: vec![],
        })
    }
    async fn get_team_usage(
        &self,
        _from: Option<&str>,
        _to: Option<&str>,
        _group_by: Option<&str>,
        _limit: Option<u32>,
        _cursor: Option<&str>,
    ) -> Result<Value, BoundlessError> {
        Ok(json!({ "data": [] }))
    }
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn boundless_control_addon_lifecycle_and_outbox_sync() {
    let url = std::env::var("ZUSE_CLOUD_TEST_DATABASE_URL")
        .expect("isolated localhost PostgreSQL required");
    let admin = sqlx::PgPool::connect(&url).await.unwrap();
    let schema = format!("boundless_test_{}", uuid::Uuid::new_v4().simple());
    sqlx::raw_sql(&format!("CREATE SCHEMA {schema}"))
        .execute(&admin)
        .await
        .unwrap();
    let mut scoped = reqwest::Url::parse(&url).unwrap();
    scoped
        .query_pairs_mut()
        .append_pair("options", &format!("-csearch_path={schema}"));
    let pool = sqlx::PgPool::connect(scoped.as_str()).await.unwrap();
    crate::inference::tests::subscription_fixture(&pool).await;
    // The real table's columns the add-on reads and writes beyond the
    // fixture's (appended, so the fixture's positional inserts still fit).
    sqlx::raw_sql(
        "ALTER TABLE api_entitlements ADD COLUMN entitlement_id text,
         ADD COLUMN created_at bigint NOT NULL DEFAULT 0,
         ADD COLUMN updated_at bigint NOT NULL DEFAULT 0",
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::raw_sql(MIGRATION).execute(&pool).await.unwrap();

    let master = Arc::new(MasterKey::parse(&B64.encode([99u8; 32])).unwrap());
    let fake = Arc::new(FakeProvisioning::default());
    let control = Arc::new(
        BoundlessControl::with_backend(
            pool.clone(),
            master,
            fake.clone(),
            default_plan_map(),
            format!("{DEFAULT_API_URL}/v1/responses"),
        )
        .unwrap(),
    );
    use crate::inference::PlanUpstream;

    let now = chrono::Utc::now().timestamp_millis();
    // Workspace with only cloud-workspace subscription gets None (falls back to Stage 1).
    crate::inference::tests::fixture_subscription(&pool, "organization:acme", "cloud", now).await;
    assert!(
        control
            .resolve_active_key("organization:acme")
            .await
            .unwrap()
            .is_none()
    );

    // Grant the separate $209 Boundless add-on entitlement.
    sqlx::query(
        "INSERT INTO api_entitlements(entitlement_id,account_id,kind,offer_id,provider,provider_subscription_id,status,period_start,paid_through,created_at,updated_at)
         VALUES('ent_addon_1','organization:acme',$1,$2,'stripe','sub_addon_1','active',$3,$4,$3,$3)",
    )
    .bind(zuse_protocol::cloud_billing::plans::BOUNDLESS_ADDON_KIND)
    .bind(zuse_protocol::cloud_billing::plans::BOUNDLESS_MAX_OFFER)
    .bind(now - 1000)
    .bind(now + 3_600_000)
    .execute(&pool)
    .await
    .unwrap();

    // First call lazily provisions user, plan, and encrypted key; second hits fast path.
    let key1 = control
        .resolve_active_key("organization:acme")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(key1.as_str(), "sk-fake-1");
    let key2 = control
        .resolve_active_key("organization:acme")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(key2.as_str(), "sk-fake-1");
    assert_eq!(fake.created.lock().unwrap().len(), 1);

    // Routing: covered open models run on the plan key; closed and unknown
    // models stay on credits even for a subscriber.
    let plan = control
        .credential("organization:acme", "qwen/qwen4-35b-a3b")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(plan.key.as_str(), "sk-fake-1");
    for model in [
        "anthropic/claude-fable-5.2",
        "openai/gpt-6-luna",
        "some/unknown",
    ] {
        assert!(
            control
                .credential("organization:acme", model)
                .await
                .unwrap()
                .is_none()
        );
    }
    assert_eq!(
        control
            .covered(
                "organization:acme",
                &["qwen/qwen4-35b-a3b", "anthropic/claude-fable-5.2"]
            )
            .await
            .unwrap()
            .into_iter()
            .collect::<Vec<_>>(),
        vec!["qwen/qwen4-35b-a3b"]
    );
    assert!(
        control
            .covered("organization:other", &["qwen/qwen4-35b-a3b"])
            .await
            .unwrap()
            .is_empty()
    );

    // Rotate key mints key_2 and revokes key_1.
    control.rotate_key("organization:acme").await.unwrap();
    let rotated = control
        .resolve_active_key("organization:acme")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(rotated.as_str(), "sk-fake-2");
    assert_eq!(fake.revoked.lock().unwrap().as_slice(), &["key_1"]);

    // Grace status suspends immediately; active unsuspends and enqueues set_plan.
    let mut tx = pool.begin().await.unwrap();
    sync::record_addon_change(
        &mut tx,
        sync::AddonSubscriptionChange {
            account_id: "organization:acme",
            offer: zuse_protocol::cloud_billing::plans::BOUNDLESS_MAX_OFFER,
            subscription_id: "sub_addon_1",
            status: "grace",
            period_start: now,
            now,
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(
        control
            .resolve_active_key("organization:acme")
            .await
            .unwrap_err()
            .code,
        "boundless_account_suspended"
    );

    // A billing hold moves covered models back to credits, never an error.
    assert!(
        control
            .credential("organization:acme", "qwen/qwen4-35b-a3b")
            .await
            .unwrap()
            .is_none()
    );

    // Fail-closed deletion guard refuses when Boundless is unconfigured.
    assert_eq!(
        delete_or_guard(None, &pool, "organization:acme")
            .await
            .unwrap_err()
            .code,
        "boundless_provider_unavailable"
    );
    delete_or_guard(Some(&control), &pool, "organization:acme")
        .await
        .unwrap();
    assert_eq!(fake.deleted.lock().unwrap().as_slice(), &["vu_1"]);

    pool.close().await;
    sqlx::raw_sql(&format!("DROP SCHEMA {schema} CASCADE"))
        .execute(&admin)
        .await
        .unwrap();
}

#[test]
fn closed_models_are_never_plan_covered() {
    use coverage::*;
    for closed in [
        "anthropic/claude-fable-5.2",
        "claude-fable-5.2",
        "openai/gpt-6-luna",
        "gpt-6-luna",
        "google/gemini-4-pro",
        "x-ai/grok-5",
    ] {
        assert!(closed_model(closed), "{closed}");
    }
    for open in ["qwen/qwen4-35b-a3b", "z-ai/glm-5.3-flash", "glm-5.3-flash"] {
        assert!(!closed_model(open), "{open}");
    }
    let allowed =
        parse_allow_list(" qwen/qwen4-35b-a3b , anthropic/claude-fable-5.2,,openai/gpt-6-luna");
    assert_eq!(
        allowed.into_iter().collect::<Vec<_>>(),
        vec!["qwen/qwen4-35b-a3b"]
    );
}

#[test]
fn coverage_is_the_allow_list_narrowed_by_the_live_list() {
    use coverage::*;
    let coverage = Coverage::new(
        parse_allow_list(DEFAULT_UNLIMITED_MODELS),
        "https://api.staging.inference.boundless.network/v1/responses",
    )
    .unwrap();
    // Before any live list: the allow-list alone, never anything else.
    assert!(coverage.covers("qwen/qwen4-35b-a3b"));
    assert!(coverage.covers("z-ai/glm-5.3-flash"));
    assert!(!coverage.covers("anthropic/claude-fable-5.2"));
    assert!(!coverage.covers("boundless/e2e-private"));
    // Our catalog names models without a maker; the plan's id is sent.
    assert_eq!(
        coverage.upstream("qwen4-35b-a3b").as_deref(),
        Some("qwen/qwen4-35b-a3b")
    );
    assert_eq!(
        coverage.upstream("glm-5.3-flash").as_deref(),
        Some("z-ai/glm-5.3-flash")
    );
    assert_eq!(coverage.upstream("qwen4-35b-a3b-uncensored"), None);
    assert_eq!(coverage.upstream("claude-fable-5.2"), None);
    // The staging list (closed models included) narrows, never widens.
    let live = parse_model_list(&json!({"object":"list","data":[
        {"id":"qwen/qwen4-35b-a3b","object":"model","owned_by":"openai"},
        {"id":"anthropic/claude-fable-5.2","object":"model","owned_by":"openai"},
        {"id":"openai/gpt-6-luna","object":"model","owned_by":"openai"}
    ]}))
    .unwrap();
    coverage.set_live(Some(live));
    assert!(coverage.covers("qwen/qwen4-35b-a3b"));
    assert!(!coverage.covers("z-ai/glm-5.3-flash"));
    assert!(!coverage.covers("glm-5.3-flash"));
    assert!(coverage.covers("qwen4-35b-a3b"));
    assert!(!coverage.covers("anthropic/claude-fable-5.2"));
    assert_eq!(
        models_url("https://api.staging.inference.boundless.network/v1/responses").unwrap(),
        "https://api.staging.inference.boundless.network/v1/models"
    );
}
