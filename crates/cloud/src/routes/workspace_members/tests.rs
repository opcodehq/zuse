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
async fn create_recovers_registration_after_lost_local_commit() {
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
        "../../../migrations/0072_workspace_memberships.sql"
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
                    format!("zuse-{:x}", Sha256::digest(b"alice:client-retry"))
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
    let retry = || {
        create_workspace(
            State(state.clone()),
            headers("alice"),
            Json(Create {
                name: None,
                idempotency_key: "client-retry".into(),
            }),
        )
    };
    let Json(result) = retry().await.unwrap();
    assert_eq!(result["workspace"]["id"], "org-recovered");
    let Json(list) = list_workspaces(
        State(state.clone()),
        headers("alice"),
        Query(ListQuery::default()),
    )
    .await
    .unwrap();
    assert_eq!(list["workspaces"].as_array().unwrap().len(), 1);
    let _ = retry().await.unwrap();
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
        "../../../migrations/0071_workspace_agreements.sql"
    ))
    .execute(&pool)
    .await
    .unwrap();
    sqlx::raw_sql(include_str!(
        "../../../migrations/0072_workspace_memberships.sql"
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
    let refused: Vec<_> = [a, b]
        .into_iter()
        .filter_map(Result::err)
        .map(|error| error.code)
        .collect();
    // One leave is refused as the last owner. The other is applied; the
    // fixture directory may drop its acknowledgement, which recovery replays.
    assert_eq!(
        refused
            .iter()
            .filter(|code| **code == "workspace_last_owner")
            .count(),
        1
    );
    assert!(
        refused
            .iter()
            .all(|code| matches!(*code, "workspace_last_owner" | "organizations_unavailable"))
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

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn invitation_inbox_and_acceptance_follow_verified_recipient_and_seat_authority() {
    use axum::{
        body::{Body, to_bytes},
        http::Request,
    };
    use tower::ServiceExt;

    let url = std::env::var("ZUSE_CLOUD_TEST_DATABASE_URL").unwrap();
    let mut scoped = reqwest::Url::parse(&url).unwrap();
    assert!(matches!(scoped.host_str(), Some("localhost" | "127.0.0.1")));
    let admin = sqlx::PgPool::connect(&url).await.unwrap();
    let schema = format!("workspace_invites_{}", uuid::Uuid::new_v4().simple());
    sqlx::raw_sql(&format!("CREATE SCHEMA {schema}"))
        .execute(&admin)
        .await
        .unwrap();
    scoped
        .query_pairs_mut()
        .append_pair("options", &format!("-csearch_path={schema}"));
    let pool = sqlx::PgPool::connect(scoped.as_str()).await.unwrap();
    for migration in [
        include_str!("../../../migrations/0071_workspace_agreements.sql"),
        include_str!("../../../migrations/0072_workspace_memberships.sql"),
    ] {
        sqlx::raw_sql(migration).execute(&pool).await.unwrap();
    }
    let now = chrono::Utc::now();
    let invitations: Roster = Arc::new(Mutex::new([
        ("join", "new-team", "fay@example.test", "pending", true),
        ("paid", "paid-team", "fay@example.test", "pending", true),
        ("expired", "new-team", "fay@example.test", "pending", false),
        ("revoked", "new-team", "fay@example.test", "revoked", true),
        ("decline", "new-team", "fay@example.test", "pending", true),
        ("other", "new-team", "other@example.test", "pending", true),
    ].into_iter().map(|(id, org, email, state, current)| {
        let expires = now + chrono::Duration::days(if current { 1 } else { -1 });
        json!({"id":id,"organization_id":org,"email":email,"state":state,"expires_at":expires.to_rfc3339(),
            "token":"directory-only","accept_invitation_url":"https://example.test/directory-only",
            "inviter_user_id":"inbox-inviter","role_slug":"developer"})
    }).collect()));
    let roster: Roster = Default::default();
    type Fixture = (Roster, Roster);
    let directory = Router::new()
        .route("/user_management/users/{id}", get(|Path(id): Path<String>| async move {
            Json(json!({"id":id,"first_name":"Alice","last_name":"River",
                "email":if id == "unverified" {"fay@example.test".into()} else {format!("{id}@example.test")},
                "email_verified":id != "unverified"}))
        }))
        .route("/organizations/{id}", get(|Path(id): Path<String>| async move {
            Json(json!({"id":id,"name":if id == "paid-team" {"Paid Team"} else {"New Team"}}))
        }))
        .route("/user_management/invitations", get(
            |State((invites, _)): State<Fixture>, Query(query): Query<std::collections::HashMap<String, String>>| async move {
                assert_eq!(query["email"], "fay@example.test");
                // Even an overbroad directory response must never leak another recipient's invite.
                Json(json!({"data":*invites.lock().unwrap(),"list_metadata":{"after":null}}))
            }))
        .route("/user_management/invitations/{id}", get(
            |State((invites, _)): State<Fixture>, Path(id): Path<String>| async move {
                Json(invites.lock().unwrap().iter().find(|row| row["id"] == id).unwrap().clone())
            }))
        .route("/user_management/invitations/{id}/{action}", post(
            |State((invites, members)): State<Fixture>, Path((id, action)): Path<(String, String)>| async move {
                let mut invites = invites.lock().unwrap();
                let row = invites.iter_mut().find(|row| row["id"] == id).unwrap();
                assert_eq!(row["state"], "pending");
                if action == "accept" {
                    row["state"] = json!("accepted");
                    row["accepted_user_id"] = json!("fay");
                    members.lock().unwrap().push(json!({
                        "id":format!("{id}-membership"),"organization_id":row["organization_id"],
                        "user_id":"fay","status":"active","role":{"slug":row["role_slug"]},
                    }));
                } else {
                    assert_eq!(action, "revoke");
                    row["state"] = json!("revoked");
                }
                Json(row.clone())
            }))
        .route("/user_management/organization_memberships", get(
            |State((_, roster)): State<Fixture>| async move {
                Json(json!({"data":*roster.lock().unwrap(),"list_metadata":{"after":null}}))
            }))
        .with_state((invitations.clone(), roster.clone()));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin =
        reqwest::Url::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
    let server = tokio::spawn(async move { axum::serve(listener, directory).await.unwrap() });
    let mut store = crate::store::Store::from_pool(pool.clone());
    store.workspace_directory = Some(Arc::new(WorkosDirectory::fixture(origin)));
    let state = AppState {
        store,
        identity: Arc::new(FixtureIdentity(roster.clone())),
        organizations_enabled: true,
        organization_ids: Arc::new(vec![]),
        runtime: None,
        gateway: Arc::new(crate::gateway::Hub::default()),
    };
    let router = routes().with_state(state.clone());
    let call = |user: &'static str, path: &'static str, invitation: Option<&'static str>| {
        let router = router.clone();
        async move {
            let request = Request::builder()
                .method(if invitation.is_some() { "POST" } else { "GET" })
                .uri(path)
                .header("authorization", format!("Bearer {user}"))
                .header("x-zuse-workspace", "organization:ignored")
                .header("content-type", "application/json")
                .body(match invitation {
                    Some(id) => Body::from(json!({"invitationId":id}).to_string()),
                    None => Body::empty(),
                })
                .unwrap();
            let response = router.oneshot(request).await.unwrap();
            let status = response.status();
            let bytes = to_bytes(response.into_body(), 8192).await.unwrap();
            (status, serde_json::from_slice::<Value>(&bytes).unwrap())
        }
    };
    const INBOX: &str = "/v1/workspaces/invitations";
    const ACCEPT: &str = "/v1/workspaces/invitations/accept";
    const DECLINE: &str = "/v1/workspaces/invitations/decline";

    let (status, inbox) = call("fay", INBOX, None).await;
    assert_eq!(status, StatusCode::OK);
    let rows = inbox["invitations"].as_array().unwrap();
    assert_eq!(
        rows.iter()
            .map(|row| row["id"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["join", "paid", "decline"]
    );
    assert_eq!(rows[0]["workspaceName"], "New Team");
    assert_eq!(rows[0]["inviterName"], "Alice River");
    assert_eq!(rows[0]["role"], "developer");
    assert!(rows[0]["expiresAt"].is_string());
    assert!(!inbox.to_string().contains("directory-only"));
    assert_eq!(
        call("unverified", INBOX, None).await.1["invitations"],
        json!([])
    );

    for (account, invitation) in [
        ("other", "join"),
        ("unverified", "join"),
        ("fay", "expired"),
        ("fay", "revoked"),
    ] {
        assert_eq!(
            call(account, ACCEPT, Some(invitation)).await.0,
            StatusCode::NOT_FOUND
        );
    }
    assert_eq!(
        call("other", DECLINE, Some("decline")).await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        call("fay", DECLINE, Some("decline")).await.1["declined"],
        true
    );
    assert_eq!(
        call("fay", ACCEPT, Some("decline")).await.0,
        StatusCode::NOT_FOUND
    );

    let (first, retry) = tokio::join!(
        call("fay", ACCEPT, Some("join")),
        call("fay", ACCEPT, Some("join"))
    );
    assert_eq!(first.0, StatusCode::OK);
    assert_eq!(first, retry);
    assert_eq!(first.1["workspace"]["membershipId"], "join-membership");
    assert_eq!(roster.lock().unwrap().len(), 1);
    assert!(
        state
            .store
            .registered_workspace_organization("new-team")
            .await
            .unwrap()
    );
    assert_eq!(
        call("fay", "/v1/workspaces", None).await.1["workspaces"][0]["id"],
        "new-team"
    );
    // Clients that treat every space as a workspace see the legacy personal
    // space first, then the organizations.
    let listed = call("fay", "/v1/workspaces?includePersonal=true", None)
        .await
        .1;
    assert_eq!(listed["workspaces"][0]["id"], "personal");
    assert_eq!(listed["workspaces"][0]["legacy"], true);
    assert_eq!(listed["workspaces"][1]["id"], "new-team");

    sqlx::raw_sql("INSERT INTO zuse_brokeboy_agreement_terms(plan_id,terms,created_at)
        VALUES('seat-test','{\"seatPriceMicros\":1000000}',0);
        INSERT INTO zuse_brokeboy_workspace_agreements(account_id,revision,plan_id,effective_at,idempotency_key,request,reason,created_at)
        VALUES('organization:paid-team',1,'seat-test',0,'fixture','{}','fixture',0);")
        .execute(&pool).await.unwrap();
    let (status, receipt) = call("fay", ACCEPT, Some("paid")).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(receipt["error"], "workspace_seat_payment_pending");
    let mut paid_headers = headers("fay");
    paid_headers.insert(
        "x-zuse-workspace",
        HeaderValue::from_static("organization:paid-team"),
    );
    assert_eq!(
        state
            .access(&paid_headers, AccessKind::Content)
            .await
            .err()
            .unwrap()
            .code,
        "workspace_seat_payment_pending"
    );
    sqlx::raw_sql("INSERT INTO zuse_workspace_seat_grants VALUES('paid-team','paid-membership','seat-test',0)")
        .execute(&pool).await.unwrap();
    assert_eq!(call("fay", ACCEPT, Some("paid")).await.0, StatusCode::OK);
    assert!(
        state
            .access(&paid_headers, AccessKind::Content)
            .await
            .is_ok()
    );
    assert_eq!(roster.lock().unwrap().len(), 2);
    server.abort();
    pool.close().await;
    sqlx::raw_sql(&format!("DROP SCHEMA {schema} CASCADE"))
        .execute(&admin)
        .await
        .unwrap();
}

#[::core::prelude::v1::test]
fn legacy_personal_is_listed_only_when_asked_for() {
    let query: ListQuery = serde_json::from_value(json!({})).unwrap();
    assert!(!query.include_personal);
    let query: ListQuery = serde_json::from_value(json!({"includePersonal": true})).unwrap();
    assert!(query.include_personal);
    let row = legacy_personal_row();
    assert_eq!(
        zuse_protocol::workspace_account::WorkspaceId::parse(row["id"].as_str().unwrap()),
        Some(zuse_protocol::workspace_account::WorkspaceId::LegacyPersonal)
    );
    assert_eq!(row["role"], "owner");
}
