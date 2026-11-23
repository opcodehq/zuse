use super::*;
use async_trait::async_trait;
struct Identity;
#[async_trait]
impl crate::auth::Identity for Identity {
    async fn verify(&self, token: &str) -> Result<crate::auth::Principal, ApiError> {
        Ok(crate::auth::Principal {
            account_id: token.into(),
        })
    }
    async fn membership(&self, user: &str, org: &str) -> Result<crate::auth::Membership, ApiError> {
        Ok(crate::auth::Membership {
            id: format!("membership-{user}"),
            user_id: user.into(),
            organization_id: org.into(),
            status: "active".into(),
            role: crate::auth::MembershipRole { slug: user.into() },
        })
    }
}
fn headers(role: &str, org: &str) -> HeaderMap {
    let mut h = HeaderMap::new();
    h.insert("authorization", format!("Bearer {role}").parse().unwrap());
    h.insert(
        "x-zuse-workspace",
        format!("organization:{org}").parse().unwrap(),
    );
    h
}
fn change() -> Change {
    Change {
        idempotency_key: "delete-reviewed".into(),
        reason: "Owner-approved closure".into(),
        name: None,
        expected_name: None,
        confirm_workspace_id: Some("team".into()),
        preview_only: false,
    }
}
#[tokio::test]
#[ignore = "requires isolated PostgreSQL"]
async fn workspace_admin_isolation_deletion_fence_and_content_free_audit() {
    let url = std::env::var("ZUSE_CLOUD_TEST_DATABASE_URL").unwrap();
    assert!(matches!(
        reqwest::Url::parse(&url).unwrap().host_str(),
        Some("127.0.0.1" | "localhost" | "::1")
    ));
    let admin = sqlx::PgPool::connect(&url).await.unwrap();
    let schema = format!("admin_{}", uuid::Uuid::new_v4().simple());
    sqlx::query(&format!("CREATE SCHEMA {schema}"))
        .execute(&admin)
        .await
        .unwrap();
    let mut scoped = reqwest::Url::parse(&url).unwrap();
    scoped
        .query_pairs_mut()
        .append_pair("options", &format!("-csearch_path={schema}"));
    let pool = sqlx::PgPool::connect(scoped.as_str()).await.unwrap();
    sqlx::raw_sql(include_str!(
        "../../../migrations/0069_workspace_administration.sql"
    ))
    .execute(&pool)
    .await
    .unwrap();
    sqlx::raw_sql("CREATE TABLE api_cloud_workspaces(account_id text,state text,provider_sandbox_id text);INSERT INTO api_cloud_workspaces VALUES('organization:team','paused','machine-original');").execute(&pool).await.unwrap();
    let state = AppState {
        store: Store::from_pool(pool.clone()),
        identity: Arc::new(Identity),
        organizations_enabled: true,
        organization_ids: Arc::new(vec!["team".into(), "other".into()]),
        runtime: None,
        gateway: Arc::new(crate::gateway::Hub::default()),
    };
    assert!(
        request_deletion(
            State(state.clone()),
            headers("admin", "team"),
            Json(change())
        )
        .await
        .is_err()
    );
    assert!(
        request_deletion(
            State(state.clone()),
            headers("member", "team"),
            Json(change())
        )
        .await
        .is_err()
    );
    let mut preview = change();
    preview.preview_only = true;
    let Json(value) = request_deletion(
        State(state.clone()),
        headers("owner", "team"),
        Json(preview),
    )
    .await
    .unwrap();
    assert_eq!(value["preview"]["hostedMachines"], 1);
    require_open(&pool, "team").await.unwrap();
    request_deletion(
        State(state.clone()),
        headers("owner", "team"),
        Json(change()),
    )
    .await
    .unwrap();
    assert!(require_open(&pool, "team").await.is_err());
    require_open(&pool, "other").await.unwrap();
    assert!(
        state
            .access(&headers("billing", "team"), AccessKind::Billing)
            .await
            .is_ok()
    );
    assert!(
        state
            .access(&headers("owner", "team"), AccessKind::Administration)
            .await
            .is_ok()
    );
    let Json(events) = audit_log(
        State(state.clone()),
        headers("owner", "team"),
        Query(Cursor {
            before: None,
            limit: Some(10),
        }),
    )
    .await
    .unwrap();
    assert_eq!(events["events"].as_array().unwrap().len(), 1);
    let text = events.to_string();
    assert!(!text.contains("machine-original"));
    assert!(!text.contains("prompt"));
    let Json(events) = audit_log(
        State(state.clone()),
        headers("owner", "other"),
        Query(Cursor {
            before: None,
            limit: Some(10),
        }),
    )
    .await
    .unwrap();
    assert!(events["events"].as_array().unwrap().is_empty());
    assert!(
        audit_log(
            State(state.clone()),
            headers("member", "team"),
            Query(Cursor {
                before: None,
                limit: None
            })
        )
        .await
        .is_err()
    );
    let organization_name = Arc::new(std::sync::Mutex::new("Original".to_owned()));
    let remote=axum::Router::new()
        .route("/organizations/{id}",get(|State(name):State<Arc<std::sync::Mutex<String>>>,Path(id):Path<String>|async move{Json(json!({"id":id,"name":*name.lock().unwrap()}))}).put(|State(name):State<Arc<std::sync::Mutex<String>>>,Path(id):Path<String>,Json(body):Json<Value>|async move{*name.lock().unwrap()=body["name"].as_str().unwrap().into();Json(json!({"id":id,"name":body["name"]}))})).with_state(organization_name.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin =
        reqwest::Url::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
    let server = tokio::spawn(async move { axum::serve(listener, remote).await.unwrap() });
    let mut configured = state.clone();
    configured.store.workspace_directory = Some(Arc::new(WorkosDirectory::fixture(origin)));
    // Every new administration/membership admission is fenced before remote
    // WorkOS or processor effects, while retained reads above remain usable.
    let mut blocked_rename = change();
    blocked_rename.name = Some("Blocked".into());
    blocked_rename.expected_name = Some("Original".into());
    assert_eq!(
        rename(
            State(configured.clone()),
            headers("owner", "team"),
            Json(blocked_rename)
        )
        .await
        .unwrap_err()
        .code,
        "workspace_closing"
    );
    {
        use tower::ServiceExt;
        let router = super::super::workspace_members::routes().with_state(configured.clone());
        for (path, body) in [
            (
                "/v1/workspace/invitations",
                json!({"email":"new@example.test"}),
            ),
            (
                "/v1/workspace/members/update",
                json!({"membershipId":"target","role":"member"}),
            ),
        ] {
            let mut request = axum::http::Request::builder()
                .method("POST")
                .uri(path)
                .header("content-type", "application/json")
                .body(axum::body::Body::from(body.to_string()))
                .unwrap();
            *request.headers_mut() = headers("owner", "team");
            request
                .headers_mut()
                .insert("content-type", "application/json".parse().unwrap());
            let response = router.clone().oneshot(request).await.unwrap();
            let body = axum::body::to_bytes(response.into_body(), 4096)
                .await
                .unwrap();
            assert!(
                String::from_utf8_lossy(&body).contains("workspace_closing"),
                "{}: {}",
                path,
                String::from_utf8_lossy(&body)
            );
        }
    }
    // A close holding the shared boundary must become visible to a waiting
    // admission before that admission can perform any remote financial effect.
    sqlx::query("DELETE FROM zuse_workspace_deletions WHERE organization_id='team'")
        .execute(&pool)
        .await
        .unwrap();
    let mut closing = pool.begin().await.unwrap();
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended('organization:team',68149))")
        .execute(&mut *closing)
        .await
        .unwrap();
    sqlx::query("INSERT INTO zuse_workspace_deletions(organization_id,request_key,actor_id,actor_membership_id,reason,created_at,updated_at) VALUES('team','racing','owner','membership-owner','race',1,1)").execute(&mut *closing).await.unwrap();
    let pending_pool = pool.clone();
    let pending = tokio::spawn(async move {
        let mut tx = pending_pool.begin().await.unwrap();
        lock_open(&mut tx, "team").await
    });
    tokio::task::yield_now().await;
    assert!(!pending.is_finished());
    closing.commit().await.unwrap();
    assert_eq!(
        pending.await.unwrap().unwrap_err().code,
        "workspace_closing"
    );
    // The remaining fixture exercises open-workspace operations independently.
    sqlx::query("DELETE FROM zuse_workspace_deletions WHERE organization_id='team'")
        .execute(&pool)
        .await
        .unwrap();
    let mut first = change();
    first.idempotency_key = "rename-first".into();
    first.name = Some("First".into());
    first.expected_name = Some("Original".into());
    rename(
        State(configured.clone()),
        headers("owner", "team"),
        Json(first),
    )
    .await
    .unwrap();
    let mut second = change();
    second.idempotency_key = "rename-second".into();
    second.name = Some("Second".into());
    second.expected_name = Some("First".into());
    rename(
        State(configured.clone()),
        headers("owner", "team"),
        Json(second),
    )
    .await
    .unwrap();
    let mut replay = change();
    replay.idempotency_key = "rename-first".into();
    replay.name = Some("First".into());
    replay.expected_name = Some("Original".into());
    let Json(replayed) = rename(State(configured), headers("owner", "team"), Json(replay))
        .await
        .unwrap();
    assert_eq!(replayed["duplicate"], true);
    assert_eq!(*organization_name.lock().unwrap(), "Second");
    server.abort();
    pool.close().await;
    sqlx::query(&format!("DROP SCHEMA {schema} CASCADE"))
        .execute(&admin)
        .await
        .unwrap();
}
#[test]
fn administrative_changes_require_review_identity_and_bounded_reason() {
    let mut body = change();
    assert!(validate(&body).is_ok());
    body.reason.clear();
    assert!(validate(&body).is_err());
    assert!(
        serde_json::from_value::<Change>(
            json!({"idempotencyKey":"key","reason":"reviewed","ownerId":"other"})
        )
        .is_err()
    );
}
