use super::*;
use crate::auth::{Identity, Membership, MembershipRole, Principal};
use async_trait::async_trait;
use std::sync::{Arc, Mutex};
type Roster = Arc<Mutex<Vec<Value>>>;
struct FixtureIdentity(Roster);
#[async_trait]
impl Identity for FixtureIdentity {
    async fn verify(&self, token: &str) -> Result<Principal, ApiError> {
        Ok(Principal {
            account_id: token.into(),
        })
    }
    async fn membership(&self, user: &str, organization: &str) -> Result<Membership, ApiError> {
        let rows = self.0.lock().unwrap();
        let row = rows
            .iter()
            .find(|m| {
                m["user_id"] == user
                    && m["organization_id"] == organization
                    && m["status"] == "active"
            })
            .ok_or_else(|| ApiError::forbidden("organization_access_denied"))?;
        Ok(Membership {
            id: row["id"].as_str().unwrap().into(),
            user_id: user.into(),
            organization_id: organization.into(),
            status: "active".into(),
            role: MembershipRole {
                slug: row["role"]["slug"].as_str().unwrap().into(),
            },
        })
    }
}
fn headers(user: &str) -> HeaderMap {
    let mut headers = HeaderMap::new();
    headers.insert(
        "authorization",
        HeaderValue::from_str(&format!("Bearer {user}")).unwrap(),
    );
    headers.insert(
        "x-zuse-workspace",
        HeaderValue::from_static("organization:team"),
    );
    headers
}
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn default_workspace_recovers_registration_after_lost_local_commit() {
    let url = std::env::var("ZUSE_CLOUD_TEST_DATABASE_URL").unwrap();
    assert!(matches!(
        reqwest::Url::parse(&url).unwrap().host_str(),
        Some("localhost" | "127.0.0.1")
    ));
    let admin = sqlx::PgPool::connect(&url).await.unwrap();
    let schema = format!("workspace_recovery_{}", uuid::Uuid::new_v4().simple());
    sqlx::raw_sql(&format!("CREATE SCHEMA {schema}"))
        .execute(&admin)
        .await
        .unwrap();
    let mut scoped = reqwest::Url::parse(&url).unwrap();
    scoped
        .query_pairs_mut()
        .append_pair("options", &format!("-csearch_path={schema}"));
    let pool = sqlx::PgPool::connect(scoped.as_str()).await.unwrap();
    sqlx::raw_sql(include_str!(
        "../../../migrations/0067_workspace_memberships.sql"
    ))
    .execute(&pool)
    .await
    .unwrap();
    let roster: Roster = Arc::new(Mutex::new(vec![
        json!({"id":"owner-membership","user_id":"alice","organization_id":"org-recovered","status":"active","role":{"slug":"owner"}}),
    ]));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin =
        reqwest::Url::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
    let app = Router::new()
        .route(
            "/user_management/organization_memberships",
            get(|State(rows): State<Roster>| async move {
                Json(json!({"data":*rows.lock().unwrap(),"list_metadata":{"after":null}}))
            }),
        )
        .route(
            "/organizations/org-recovered",
            get(|| async { Json(json!({"id":"org-recovered","name":"My workspace"})) }),
        )
        .route(
            "/organizations/external_id/{external}",
            get(|Path(external): Path<String>| async move {
                use sha2::{Digest, Sha256};
                assert_eq!(
                    external,
                    format!("zuse-{:x}", Sha256::digest(b"alice:default-workspace-v1"))
                );
                Json(json!({"id":"org-recovered","name":"My workspace"}))
            }),
        )
        .with_state(roster.clone());
    let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let mut store = crate::store::Store::from_pool(pool.clone());
    store.workspace_directory = Some(Arc::new(WorkosDirectory::fixture(origin)));
    let state = AppState {
        store,
        identity: Arc::new(FixtureIdentity(roster)),
        organizations_enabled: true,
        organization_ids: Arc::new(vec![]),
        runtime: None,
        gateway: Arc::new(crate::gateway::Hub::default()),
    };
    assert!(
        !state
            .store
            .registered_workspace_organization("org-recovered")
            .await
            .unwrap()
    );
    let Json(result) = default_workspace(
        State(state.clone()),
        headers("alice"),
        Json(Create {
            name: None,
            idempotency_key: "client-retry".into(),
        }),
    )
    .await
    .unwrap();
    assert_eq!(result["recovered"], true);
    assert_eq!(result["workspace"]["id"], "org-recovered");
    assert_eq!(result["nativeDefault"], true);
    let Json(list) = list_workspaces(State(state.clone()), headers("alice"))
        .await
        .unwrap();
    assert_eq!(list["workspaces"].as_array().unwrap().len(), 1);
    default_workspace(
        State(state.clone()),
        headers("alice"),
        Json(Create {
            name: None,
            idempotency_key: "different-client-retry".into(),
        }),
    )
    .await
    .unwrap();
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM zuse_workspace_provisioning")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(count, 1);
    task.abort();
    pool.close().await;
    sqlx::raw_sql(&format!("DROP SCHEMA {schema} CASCADE"))
        .execute(&admin)
        .await
        .unwrap();
    admin.close().await;
}
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn owner_changes_are_serialized_and_cross_workspace_targets_are_rejected() {
    let url = std::env::var("ZUSE_CLOUD_TEST_DATABASE_URL").unwrap();
    assert!(matches!(
        reqwest::Url::parse(&url).unwrap().host_str(),
        Some("localhost" | "127.0.0.1")
    ));
    let roster: Roster = Arc::new(Mutex::new(vec![
        json!({"id":"one","user_id":"alice","organization_id":"team","status":"active","role":{"slug":"owner"}}),
        json!({"id":"two","user_id":"bob","organization_id":"team","status":"active","role":{"slug":"owner"}}),
        json!({"id":"outside","user_id":"carol","organization_id":"other","status":"active","role":{"slug":"owner"}}),
    ]));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin =
        reqwest::Url::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
    let service =
        Router::new()
            .route(
                "/user_management/organization_memberships",
                get(|State(rows): State<Roster>| async move {
                    Json(json!({"data":*rows.lock().unwrap(),"list_metadata":{"after":null}}))
                }),
            )
            .route(
                "/user_management/organization_memberships/{id}",
                axum::routing::put(
                    |State(rows): State<Roster>,
                     Path(id): Path<String>,
                     Json(body): Json<Value>| async move {
                        let mut rows = rows.lock().unwrap();
                        let row = rows.iter_mut().find(|r| r["id"] == id).unwrap();
                        row["role"]["slug"] = body["role_slug"].clone();
                        Json(row.clone())
                    },
                )
                .delete(
                    |State(rows): State<Roster>, Path(id): Path<String>| async move {
                        rows.lock().unwrap().retain(|m| m["id"] != id);
                        // The directory committed the removal before the response was lost.
                        StatusCode::SERVICE_UNAVAILABLE
                    },
                ),
            )
            .with_state(roster.clone());
    let task = tokio::spawn(async move { axum::serve(listener, service).await.unwrap() });
    let admin = sqlx::PgPool::connect(&url).await.unwrap();
    let schema = format!("workspace_members_{}", uuid::Uuid::new_v4().simple());
    sqlx::raw_sql(&format!("CREATE SCHEMA {schema}"))
        .execute(&admin)
        .await
        .unwrap();
    let mut scoped = reqwest::Url::parse(&url).unwrap();
    scoped
        .query_pairs_mut()
        .append_pair("options", &format!("-csearch_path={schema}"));
    let pool = sqlx::PgPool::connect(scoped.as_str()).await.unwrap();
    sqlx::raw_sql(include_str!(
        "../../../migrations/0066_workspace_agreements.sql"
    ))
    .execute(&pool)
    .await
    .unwrap();
    sqlx::raw_sql(include_str!(
        "../../../migrations/0067_workspace_memberships.sql"
    ))
    .execute(&pool)
    .await
    .unwrap();
    let mut store = crate::store::Store::from_pool(pool.clone());
    store.workspace_directory = Some(Arc::new(WorkosDirectory::fixture(origin)));
    let state = AppState {
        store,
        identity: Arc::new(FixtureIdentity(roster.clone())),
        organizations_enabled: true,
        organization_ids: Arc::new(vec!["team".into()]),
        runtime: None,
        gateway: Arc::new(crate::gateway::Hub::default()),
    };
    let cross = update(
        State(state.clone()),
        headers("alice"),
        Json(Mutation {
            membership_id: "outside".into(),
            role: Some(WorkspaceRole::Member),
            preview_only: false,
            expected_preview: None,
        }),
    )
    .await
    .unwrap_err();
    assert_eq!(cross.code, "workspace_member_not_found");
    let Json(preview) = update(
        State(state.clone()),
        headers("alice"),
        Json(Mutation {
            membership_id: "one".into(),
            role: Some(WorkspaceRole::Member),
            preview_only: true,
            expected_preview: None,
        }),
    )
    .await
    .unwrap();
    assert_eq!(preview["preview"]["seatBilling"], false);
    assert_eq!(
        roster
            .lock()
            .unwrap()
            .iter()
            .find(|m| m["id"] == "one")
            .unwrap()["role"]["slug"],
        "owner"
    );
    let changes: i64 = sqlx::query_scalar("SELECT count(*) FROM zuse_workspace_member_changes")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(changes, 0);
    let (first, second) = tokio::join!(
        update(
            State(state.clone()),
            headers("alice"),
            Json(Mutation {
                membership_id: "one".into(),
                role: Some(WorkspaceRole::Member),
                preview_only: false,
                expected_preview: None,
            })
        ),
        update(
            State(state.clone()),
            headers("bob"),
            Json(Mutation {
                membership_id: "two".into(),
                role: Some(WorkspaceRole::Member),
                preview_only: false,
                expected_preview: None,
            })
        )
    );
    assert_ne!(first.is_ok(), second.is_ok());
    assert_eq!(
        roster
            .lock()
            .unwrap()
            .iter()
            .filter(|m| m["organization_id"] == "team" && m["role"]["slug"] == "owner")
            .count(),
        1
    );
    for member in roster
        .lock()
        .unwrap()
        .iter_mut()
        .filter(|m| m["organization_id"] == "team")
    {
        member["role"]["slug"] = json!("admin");
    }
    let first = state
        .store
        .bootstrap_workspace_owner("team", "one", "admin", "Explicit owner migration fixture")
        .await
        .unwrap();
    assert_eq!(first["bootstrapped"], true);
    let replay = state
        .store
        .bootstrap_workspace_owner("team", "one", "admin", "Explicit owner migration fixture")
        .await
        .unwrap();
    assert_eq!(replay["duplicate"], true);
    assert_eq!(
        state
            .store
            .bootstrap_workspace_owner("team", "two", "admin", "Different migration")
            .await
            .unwrap_err()
            .code,
        "workspace_owner_bootstrap_conflict"
    );
    sqlx::query("INSERT INTO zuse_brokeboy_agreement_terms(plan_id,terms,created_at) VALUES('seat-test',$1,0)").bind(json!({"seatPriceMicros":1000000})).execute(&pool).await.unwrap();
    sqlx::raw_sql("INSERT INTO zuse_brokeboy_workspace_agreements(account_id,revision,plan_id,effective_at,idempotency_key,request,reason,created_at) VALUES('organization:team',1,'seat-test',0,'fixture','{}','fixture',0)").execute(&pool).await.unwrap();
    assert_eq!(
        require_workspace_seat(&pool, "team", "one", 1)
            .await
            .unwrap_err()
            .code,
        "workspace_seat_payment_pending"
    );
    sqlx::raw_sql("INSERT INTO zuse_workspace_seat_grants VALUES('team','one','seat-test',0)")
        .execute(&pool)
        .await
        .unwrap();
    require_workspace_seat(&pool, "team", "one", 1)
        .await
        .unwrap();
    assert!(
        require_workspace_seat(&pool, "team", "new-membership", 1)
            .await
            .is_err()
    );
    assert!(
        require_workspace_seat(&pool, "team", "two", 1)
            .await
            .is_err()
    );
    require_workspace_seat(&pool, "other-team", "one", 1)
        .await
        .unwrap(); // flat/unassigned retains legacy policy
    // Recreate the two-owner roster and remove both concurrently.
    for row in roster
        .lock()
        .unwrap()
        .iter_mut()
        .filter(|r| r["organization_id"] == "team")
    {
        row["role"]["slug"] = json!("owner");
    }
    sqlx::raw_sql("CREATE TABLE api_cloud_workspaces(workspace_id text,account_id text,request_config jsonb,state text,revision bigint,updated_at bigint);
            INSERT INTO api_cloud_workspaces VALUES
            ('computer-one','organization:team','{\"sharingPolicy\":{\"creatorMembershipId\":\"one\"}}','ready',1,1),
            ('computer-two','organization:team','{\"sharingPolicy\":{\"creatorMembershipId\":\"two\"}}','ready',1,1)")
            .execute(&pool).await.unwrap();
    let leave = |membership: &str| {
        Json(Mutation {
            membership_id: membership.into(),
            role: None,
            preview_only: false,
            expected_preview: None,
        })
    };
    let (a, b) = tokio::join!(
        update(State(state.clone()), headers("alice"), leave("one")),
        update(State(state.clone()), headers("bob"), leave("two")),
    );
    assert!(
        [a, b]
            .into_iter()
            .any(|result| result.unwrap_err().code == "workspace_last_owner")
    );
    assert_eq!(
        roster
            .lock()
            .unwrap()
            .iter()
            .filter(|m| m["organization_id"] == "team")
            .count(),
        1
    );
    let removed: String = sqlx::query_scalar("SELECT membership_id FROM zuse_workspace_member_changes WHERE state='pending' AND desired_role IS NULL")
            .fetch_one(&pool).await.unwrap();
    // Recovery skips the already-applied directory operation and keeps
    // the cleanup receipt until the creator's computer has stopped.
    assert_eq!(
        state
            .store
            .reconcile_workspace_memberships(None)
            .await
            .unwrap(),
        0
    );
    let phase: String = sqlx::query_scalar(
        "SELECT state FROM zuse_workspace_member_changes WHERE membership_id=$1",
    )
    .bind(&removed)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(phase, "applied");
    sqlx::query("UPDATE api_cloud_workspaces SET state='paused' WHERE request_config#>>'{sharingPolicy,creatorMembershipId}'=$1")
            .bind(&removed).execute(&pool).await.unwrap();
    assert_eq!(
        state
            .store
            .reconcile_workspace_memberships(None)
            .await
            .unwrap(),
        1
    );
    task.abort();
    pool.close().await;
    sqlx::raw_sql(&format!("DROP SCHEMA {schema} CASCADE"))
        .execute(&admin)
        .await
        .unwrap();
    admin.close().await;
}
