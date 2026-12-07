use super::*;
use crate::{
    auth::{Identity, Membership, MembershipRole, Principal},
    gateway::Hub,
    routes::{AppState, router},
};
use async_trait::async_trait;
use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use tower::ServiceExt;
struct TestIdentity;
#[async_trait]
impl Identity for TestIdentity {
    async fn verify(&self, token: &str) -> Result<Principal, ApiError> {
        let token = if token == "dev-user"
            && std::env::var_os("ZUSE_CLOUD_PROJECTS_UI_FIXTURE_FILE").is_some()
        {
            "alice"
        } else {
            token
        };
        if token == "invalid" {
            return Err(ApiError::unauthorized("invalid_workos_token"));
        }
        Ok(Principal {
            account_id: format!("user-{token}"),
        })
    }
    async fn membership(&self, account: &str, organization: &str) -> Result<Membership, ApiError> {
        let role = account.strip_prefix("user-").unwrap();
        if organization != "org-team" || !["admin", "member", "billing"].contains(&role) {
            return Err(ApiError::forbidden("organization_access_denied"));
        }
        Ok(Membership {
            id: format!("member-{role}"),
            user_id: account.into(),
            organization_id: organization.into(),
            status: "active".into(),
            role: MembershipRole { slug: role.into() },
        })
    }
}
fn app(store: Store) -> Router {
    router(
        AppState {
            store,
            identity: Arc::new(TestIdentity),
            organizations_enabled: true,
            organization_ids: Arc::new(vec!["org-team".into()]),
            runtime: None,
            gateway: Arc::new(Hub::default()),
        },
        vec![],
    )
}
async fn call(
    app: &Router,
    method: &str,
    path: &str,
    token: &str,
    scope: Option<&str>,
    body: Option<&Value>,
) -> (StatusCode, Value) {
    let mut req = Request::builder()
        .method(method)
        .uri(path)
        .header("authorization", format!("Bearer {token}"));
    if let Some(scope) = scope {
        req = req.header("x-zuse-workspace", scope);
    }
    let req = if let Some(body) = body {
        req.header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .unwrap()
    } else {
        req.body(Body::empty()).unwrap()
    };
    let response = app.clone().oneshot(req).await.unwrap();
    assert_eq!(response.headers()["cache-control"], "no-store");
    let status = response.status();
    let bytes = to_bytes(response.into_body(), 1_000_000).await.unwrap();
    (status, serde_json::from_slice(&bytes).unwrap())
}
fn request(key: &str) -> Value {
    json!({"repositoryUrl":" GitHub.com/SwarajBachu/Zuse.git/ ","defaultBranch":"main","displayName":"Zuse","visibility":"private","cloudEnvironment":{"NODE_ENV":"development"},"idempotencyKey":key})
}
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn scoped_http_repository_connect_list_remove_preserves_existing_workspaces() {
    let url = std::env::var("ZUSE_CLOUD_TEST_DATABASE_URL").expect("isolated PostgreSQL required");
    assert!(matches!(
        reqwest::Url::parse(&url).unwrap().host_str(),
        Some("127.0.0.1" | "localhost" | "::1")
    ));
    let admin = PgPool::connect(&url).await.unwrap();
    let schema = format!("projects_{}", uuid::Uuid::new_v4().simple());
    sqlx::query(&format!("CREATE SCHEMA {schema}"))
        .execute(&admin)
        .await
        .unwrap();
    let copy = schema.clone();
    let pool = sqlx::postgres::PgPoolOptions::new()
        .max_connections(8)
        .after_connect(move |conn, _| {
            let schema = copy.clone();
            Box::pin(async move {
                sqlx::query(&format!("SET search_path={schema}"))
                    .execute(conn)
                    .await?;
                Ok(())
            })
        })
        .connect(&url)
        .await
        .unwrap();
    for sql in [
        include_str!("../../tests/fixtures/legacy-catalog.sql"),
        include_str!("../../tests/fixtures/projects.sql"),
        crate::jobs::MIGRATION,
    ] {
        sqlx::raw_sql(sql).execute(&pool).await.unwrap();
    }
    sqlx::raw_sql("INSERT INTO zuse_rust_control_owners VALUES('project-catalog','user-alice','rust',1,0),('project-catalog','organization:org-team','rust',1,0),('project-catalog','user-expired','rust',1,0); INSERT INTO api_entitlements VALUES('expired','user-expired','cloud-workspace',NULL,'stripe',NULL,'active',1,NULL,1,1)").execute(&pool).await.unwrap();
    let store = Store::from_pool(pool.clone())
        .with_project_templates(BTreeMap::from([("boxd".into(), "current".into())]))
        .with_project_control(ProjectControl::from_pool(
            pool.clone(),
            vec![
                "user-alice".into(),
                "user-bob".into(),
                "user-expired".into(),
                "organization:org-team".into(),
            ],
        ));
    let api = app(store.clone());
    let readonly = app(Store::from_pool(pool.clone()));
    assert_eq!(
        call(
            &readonly,
            "POST",
            "/v1/cloud/projects",
            "alice",
            None,
            Some(&request("disabled"))
        )
        .await
        .0,
        StatusCode::SERVICE_UNAVAILABLE
    );
    assert_eq!(
        call(&api, "GET", "/v1/cloud/projects", "invalid", None, None)
            .await
            .0,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        call(
            &api,
            "POST",
            "/v1/cloud/projects",
            "bob",
            None,
            Some(&request("not-owned"))
        )
        .await
        .0,
        StatusCode::CONFLICT
    );
    assert_eq!(
        call(
            &api,
            "POST",
            "/v1/cloud/projects",
            "expired",
            None,
            Some(&request("expired"))
        )
        .await
        .0,
        StatusCode::CREATED
    );
    let same = request("same");
    let (a, b) = tokio::join!(
        call(
            &api,
            "POST",
            "/v1/cloud/projects",
            "alice",
            None,
            Some(&same)
        ),
        call(
            &api,
            "POST",
            "/v1/cloud/projects",
            "alice",
            None,
            Some(&same)
        )
    );
    assert_eq!(a.0, StatusCode::CREATED);
    assert_eq!(a.1, b.1);
    let id = a.1["projectId"].as_str().unwrap().to_owned();
    assert_eq!(a.1["repositoryIdentity"], "github.com/swarajbachu/zuse");
    assert_eq!(a.1["state"], "connected");
    assert!(a.1.get("cloudEnvironment").is_none());
    let mut retry = request("same");
    retry["defaultBranch"] = json!("stale-body");
    let repeated = call(
        &api,
        "POST",
        "/v1/cloud/projects",
        "alice",
        None,
        Some(&retry),
    )
    .await;
    assert_eq!(repeated.1, a.1);
    sqlx::query("UPDATE api_cloud_workspaces SET project_id=$1 WHERE workspace_id='ws-alice'")
        .bind(&id)
        .execute(&pool)
        .await
        .unwrap();
    let original: Value = sqlx::query_scalar(
        "SELECT to_jsonb(w) FROM api_cloud_workspaces w WHERE workspace_id='ws-alice'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    for (build, state, template, created, updated) in [
        ("ready-old", "ready", "old", 2, 2),
        ("ready-current", "ready", "current", 3, 3),
        ("latest-failed", "failed", "current", 4, 4),
    ] {
        sqlx::query("INSERT INTO api_cloud_project_builds(build_id,project_id,account_id,provider,template_version,configuration_digest,state,idempotency_key,next_action_at,revision,created_at,updated_at,last_error_code,settings,log_text) VALUES($1,$2,'user-alice','boxd',$3,'digest',$4,$1,0,0,$5,$6,'fixture-failure','{\"privateSetting\":\"PRIVATE-CREDENTIAL\"}','PRIVATE-BUILD-LOG')").bind(build).bind(&id).bind(template).bind(state).bind(created as i64).bind(updated as i64).execute(&pool).await.unwrap();
    }
    let listed = call(&api, "GET", "/v1/cloud/projects", "alice", None, None).await;
    assert_eq!(
        listed.1["projects"][0]["activeBuilds"]["boxd"],
        "ready-current"
    );
    assert_eq!(
        listed.1["projects"][0]["latestBuilds"]["boxd"]["buildId"],
        "latest-failed"
    );
    assert!(!listed.1.to_string().contains("PRIVATE"));
    assert_eq!(
        call(&api, "GET", "/v1/cloud/projects", "bob", None, None)
            .await
            .1["projects"],
        json!([])
    );
    for role in ["member", "billing"] {
        assert_eq!(
            call(
                &api,
                "POST",
                "/v1/cloud/projects",
                role,
                Some("organization:org-team"),
                Some(&request(role))
            )
            .await
            .0,
            StatusCode::FORBIDDEN
        );
    }
    let org = call(
        &api,
        "POST",
        "/v1/cloud/projects",
        "admin",
        Some("organization:org-team"),
        Some(&request("organization")),
    )
    .await;
    assert_eq!(org.0, StatusCode::CREATED);
    assert_ne!(org.1["projectId"], id);
    assert_eq!(
        call(
            &api,
            "GET",
            "/v1/cloud/projects",
            "member",
            Some("organization:org-team"),
            None
        )
        .await
        .1["projects"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        call(
            &api,
            "DELETE",
            &format!("/v1/cloud/projects/{id}"),
            "admin",
            Some("organization:org-team"),
            None
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
    let removed = call(
        &api,
        "DELETE",
        &format!("/v1/cloud/projects/{id}"),
        "alice",
        None,
        None,
    )
    .await;
    assert_eq!(removed.0, StatusCode::OK);
    assert_eq!(
        call(&api, "GET", "/v1/cloud/projects", "alice", None, None)
            .await
            .1["projects"],
        json!([])
    );
    let after: Value = sqlx::query_scalar(
        "SELECT to_jsonb(w) FROM api_cloud_workspaces w WHERE workspace_id='ws-alice'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(after, original);
    let restored = call(
        &api,
        "POST",
        "/v1/cloud/projects",
        "alice",
        None,
        Some(&request("reconnect")),
    )
    .await;
    assert_eq!(restored.1["projectId"], id);
    assert_eq!(restored.1["createdAt"], a.1["createdAt"]);
    let mut unsafe_env = request("unsafe");
    unsafe_env["cloudEnvironment"] = json!({"API_KEY":"NEVER-ECHO"});
    let rejected = call(
        &api,
        "POST",
        "/v1/cloud/projects",
        "alice",
        None,
        Some(&unsafe_env),
    )
    .await;
    assert_eq!(rejected.0, StatusCode::BAD_REQUEST);
    assert!(!rejected.1.to_string().contains("NEVER-ECHO"));
    let mut secrets = request("secret-binding");
    secrets["secretBindings"] = json!(["unavailable-vault-secret"]);
    assert_eq!(
        call(
            &api,
            "POST",
            "/v1/cloud/projects",
            "alice",
            None,
            Some(&secrets)
        )
        .await
        .0,
        StatusCode::CONFLICT
    );
    sqlx::query("UPDATE zuse_rust_control_owners SET backend='legacy' WHERE resource_kind='project-catalog' AND resource_id='user-alice'").execute(&pool).await.unwrap();
    assert_eq!(
        call(
            &api,
            "DELETE",
            &format!("/v1/cloud/projects/{id}"),
            "alice",
            None,
            None
        )
        .await
        .0,
        StatusCode::CONFLICT
    );
    if let Ok(path) = std::env::var("ZUSE_CLOUD_PROJECTS_UI_FIXTURE_FILE") {
        sqlx::query("UPDATE zuse_rust_control_owners SET backend='rust' WHERE resource_kind='project-catalog' AND resource_id='user-alice'").execute(&pool).await.unwrap();
        sqlx::raw_sql(include_str!("../../tests/fixtures/billing.sql"))
            .execute(&pool)
            .await
            .unwrap();
        let now = chrono::Utc::now().timestamp_millis();
        sqlx::query("INSERT INTO api_cloud_billing_periods VALUES('ui-period','user-alice','stripe','sub-preserved','active','USD',$1,$2,40000000,35000000,500,25000000,$1)").bind(now-86400000).bind(now+86400000).execute(&pool).await.unwrap();
        let upstream=axum::Router::new().route("/catalog",axum::routing::get(||async{axum::Json(json!({"configured":true,"user":{"login":"swarajbachu","name":"Swaraj","email":"fixture@example.test"},"installations":[{"installationId":123,"accountLogin":"example","accountType":"Organization","repositorySelection":"selected","suspended":false}],"repositories":[{"nameWithOwner":"swarajbachu/zuse","description":"Zuse","sshUrl":"git@github.com:swarajbachu/zuse.git","httpsUrl":"https://github.com/swarajbachu/zuse.git","isPrivate":true,"defaultBranch":"main","updatedAt":"2026-10-23T00:00:00Z"},{"nameWithOwner":"example/cloud-app","description":"Cloud application","sshUrl":"git@github.com:example/cloud-app.git","httpsUrl":"https://github.com/example/cloud-app.git","isPrivate":true,"defaultBranch":"main","updatedAt":"2026-10-23T00:00:00Z"}]}))}));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let authority = tokio::spawn(async move { axum::serve(listener, upstream).await.unwrap() });
        let mut github = crate::github::LegacyGithub::new("https://api.zuse.sh").unwrap();
        github.test_url(format!("http://{address}/catalog").parse().unwrap());
        let app = app(store.clone().with_github_authority(github));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let file = std::path::Path::new(&path);
        std::fs::write(file, format!("http://{address}")).unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(900), async {
            while !file.with_extension("done").exists() {
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            }
        })
        .await
        .expect("Repository UI acceptance timed out");
        let count:i64=sqlx::query_scalar("SELECT COUNT(*) FROM api_cloud_projects WHERE account_id='user-alice' AND repository_identity='github.com/example/cloud-app' AND included=true").fetch_one(&pool).await.unwrap();
        assert_eq!(count, 1);
        let after: Value = sqlx::query_scalar(
            "SELECT to_jsonb(w) FROM api_cloud_workspaces w WHERE workspace_id='ws-alice'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(after, original);
        server.abort();
        authority.abort();
    }
    pool.close().await;
    sqlx::query(&format!("DROP SCHEMA {schema} CASCADE"))
        .execute(&admin)
        .await
        .unwrap();
    admin.close().await;
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn conditional_create_is_atomic_and_never_reconnects_existing_or_removed_projects() {
    let url = std::env::var("ZUSE_CLOUD_TEST_DATABASE_URL").expect("isolated PostgreSQL required");
    assert!(matches!(
        reqwest::Url::parse(&url).unwrap().host_str(),
        Some("127.0.0.1" | "localhost" | "::1")
    ));
    let admin = PgPool::connect(&url).await.unwrap();
    let schema = format!("conditional_projects_{}", uuid::Uuid::new_v4().simple());
    sqlx::query(&format!("CREATE SCHEMA {schema}"))
        .execute(&admin)
        .await
        .unwrap();
    let copy = schema.clone();
    let pool = sqlx::postgres::PgPoolOptions::new()
        .max_connections(8)
        .after_connect(move |conn, _| {
            let schema = copy.clone();
            Box::pin(async move {
                sqlx::query(&format!("SET search_path={schema}"))
                    .execute(conn)
                    .await?;
                Ok(())
            })
        })
        .connect(&url)
        .await
        .unwrap();
    for sql in [
        include_str!("../../tests/fixtures/legacy-catalog.sql"),
        include_str!("../../tests/fixtures/projects.sql"),
        crate::jobs::MIGRATION,
    ] {
        sqlx::raw_sql(sql).execute(&pool).await.unwrap();
    }
    sqlx::raw_sql(
        "INSERT INTO zuse_rust_control_owners VALUES('project-catalog','user-alice','rust',1,0)",
    )
    .execute(&pool)
    .await
    .unwrap();
    let api = app(
        Store::from_pool(pool.clone()).with_project_control(ProjectControl::from_pool(
            pool.clone(),
            vec!["user-alice".into()],
        )),
    );
    async fn create(api: &Router, body: &Value, precondition: &str) -> (StatusCode, Value) {
        let request = Request::builder()
            .method("POST")
            .uri("/v1/cloud/projects")
            .header("authorization", "Bearer alice")
            .header("content-type", "application/json")
            .header("if-none-match", precondition)
            .body(Body::from(body.to_string()))
            .unwrap();
        let response = api.clone().oneshot(request).await.unwrap();
        let status = response.status();
        (
            status,
            serde_json::from_slice(&to_bytes(response.into_body(), 1_000_000).await.unwrap())
                .unwrap(),
        )
    }
    let mut initial = request("conditional-initial");
    initial["repositoryUrl"] = json!("https://github.com/example/conditional.git");
    for invalid in ["", "\"tag\"", "*, \"tag\"", "W/\"*\""] {
        assert_eq!(
            create(&api, &initial, invalid).await.0,
            StatusCode::BAD_REQUEST
        );
    }
    let (status, created) = create(&api, &initial, "*").await;
    assert_eq!(status, StatusCode::CREATED);
    let id = created["projectId"].as_str().unwrap();
    let before: Value =
        sqlx::query_scalar("SELECT to_jsonb(p) FROM api_cloud_projects p WHERE project_id=$1")
            .bind(id)
            .fetch_one(&pool)
            .await
            .unwrap();
    let mut reused_key = initial.clone();
    reused_key["repositoryUrl"] = json!("https://github.com/example/different-repository.git");
    assert_eq!(create(&api, &reused_key, "*").await.0, StatusCode::CONFLICT);
    let mut duplicate = initial.clone();
    duplicate["displayName"] = json!("must-not-overwrite");
    for key in ["conditional-initial", "conditional-other-key"] {
        duplicate["idempotencyKey"] = json!(key);
        let (status, error) = create(&api, &duplicate, "*").await;
        assert_eq!(status, StatusCode::PRECONDITION_FAILED);
        assert_eq!(error["error"], "cloud_project_already_exists");
        let current: Value =
            sqlx::query_scalar("SELECT to_jsonb(p) FROM api_cloud_projects p WHERE project_id=$1")
                .bind(id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(current, before);
    }
    sqlx::query("UPDATE api_cloud_projects SET included=false WHERE project_id=$1")
        .bind(id)
        .execute(&pool)
        .await
        .unwrap();
    let removed: Value =
        sqlx::query_scalar("SELECT to_jsonb(p) FROM api_cloud_projects p WHERE project_id=$1")
            .bind(id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(
        create(&api, &duplicate, "*").await.0,
        StatusCode::PRECONDITION_FAILED
    );
    let after: Value =
        sqlx::query_scalar("SELECT to_jsonb(p) FROM api_cloud_projects p WHERE project_id=$1")
            .bind(id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(after, removed);
    // The existing ordinary reconnect contract remains available without a condition.
    assert_eq!(
        call(
            &api,
            "POST",
            "/v1/cloud/projects",
            "alice",
            None,
            Some(&duplicate)
        )
        .await
        .0,
        StatusCode::CREATED
    );
    let ordinary: Value =
        sqlx::query_scalar("SELECT to_jsonb(p) FROM api_cloud_projects p WHERE project_id=$1")
            .bind(id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(ordinary["display_name"], "must-not-overwrite");
    assert_eq!(ordinary["included"], true);
    // Competing HTTP conditional creates serialize under the existing owner/repo
    // locks. Exactly one creates; the loser cannot reconnect or alter its row.
    let mut left = initial.clone();
    left["repositoryUrl"] = json!("https://github.com/example/racing.git");
    left["displayName"] = json!("left");
    left["idempotencyKey"] = json!("racing-left");
    let mut right = left.clone();
    right["displayName"] = json!("right");
    right["idempotencyKey"] = json!("racing-right");
    let (a, b) = tokio::join!(create(&api, &left, "*"), create(&api, &right, "*"));
    assert!(matches!(
        (a.0, b.0),
        (StatusCode::CREATED, StatusCode::PRECONDITION_FAILED)
            | (StatusCode::PRECONDITION_FAILED, StatusCode::CREATED)
    ));
    let winner = if a.0 == StatusCode::CREATED {
        left
    } else {
        right
    };
    let row: Value = sqlx::query_scalar("SELECT to_jsonb(p) FROM api_cloud_projects p WHERE account_id='user-alice' AND repository_identity='github.com/example/racing'").fetch_one(&pool).await.unwrap();
    assert_eq!(row["display_name"], winner["displayName"]);
    assert_eq!(row["idempotency_key"], winner["idempotencyKey"]);
    pool.close().await;
    sqlx::query(&format!("DROP SCHEMA {schema} CASCADE"))
        .execute(&admin)
        .await
        .unwrap();
    admin.close().await;
}
