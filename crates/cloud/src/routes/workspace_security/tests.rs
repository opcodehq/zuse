//! Single sign-on and the audit log over the real router and PostgreSQL,
//! with a fake directory standing in for WorkOS.
use super::*;
use crate::auth::{Identity, Membership, MembershipRole, Principal, WorkosIdentity};
use async_trait::async_trait;
use std::sync::Mutex;
use tower::ServiceExt;

/// What the fake directory knows, and what it was asked to do.
#[derive(Default)]
struct World {
    members: Vec<Value>,
    users: Vec<Value>,
    domains: Vec<Value>,
    connections: Vec<Value>,
    events: Vec<Value>,
    /// Sessions as the directory lists them, by the token that belongs to each.
    sessions: Vec<Value>,
    /// The domains are left out of an organization's answer, or incomplete.
    broken_domains: Option<Value>,
    calls: Vec<String>,
    /// The next `verify` finds the record.
    record_published: bool,
    /// Session lookups fail.
    sessions_down: bool,
    /// Reading events takes longer than its caller waits.
    events_stall: bool,
}
type Shared = Arc<Mutex<World>>;

/// Tokens are `person/anything`, and each token is a session of its own:
/// [`Fixture::sso`] starts one through a connection, and one the directory
/// does not list as single sign-on is a password session. The real client asks
/// the fake directory about them.
struct FakeIdentity(Shared, WorkosIdentity);
fn role_of(row: &Value) -> Membership {
    let text = |key: &str| row[key].as_str().unwrap().to_owned();
    Membership {
        id: text("id"),
        user_id: text("user_id"),
        organization_id: text("organization_id"),
        status: text("status"),
        role: MembershipRole {
            slug: row["role"]["slug"].as_str().unwrap().to_owned(),
        },
    }
}
#[async_trait]
impl Identity for FakeIdentity {
    async fn verify(&self, token: &str) -> Result<Principal, ApiError> {
        Ok(Principal {
            account_id: token.split('/').next().unwrap().to_owned(),
        })
    }
    async fn sso_session(
        &self,
        account: &str,
        token: &str,
    ) -> Result<Option<(String, i64)>, ApiError> {
        use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
        let claims = URL_SAFE_NO_PAD.encode(json!({"sub": account, "sid": token}).to_string());
        self.1
            .sso_session(account, &format!("e30.{claims}.sig"))
            .await
    }
    async fn membership(&self, user: &str, organization: &str) -> Result<Membership, ApiError> {
        self.account_memberships(user)
            .await?
            .into_iter()
            .find(|m| m.organization_id == organization && m.status == "active")
            .ok_or_else(|| ApiError::forbidden("organization_access_denied"))
    }
    async fn account_memberships(&self, user: &str) -> Result<Vec<Membership>, ApiError> {
        let world = self.0.lock().unwrap();
        Ok(world
            .members
            .iter()
            .filter(|row| row["user_id"] == user)
            .map(role_of)
            .collect())
    }
}

fn found(row: Option<Value>) -> Response {
    match row {
        Some(row) => Json(row).into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

fn fake_workos(world: Shared) -> Router {
    type Q = Query<std::collections::HashMap<String, String>>;
    let page = |rows: Vec<Value>| Json(json!({"data": rows, "list_metadata": {"after": null}}));
    Router::new()
        .route(
            "/user_management/organization_memberships",
            get(move |State(world): State<Shared>, Query(q): Q| async move {
                let world = world.lock().unwrap();
                page(
                    world
                        .members
                        .iter()
                        .filter(|row| {
                            ["user_id", "organization_id"]
                                .iter()
                                .all(|key| q.get(*key).is_none_or(|v| row[*key] == v.as_str()))
                        })
                        .cloned()
                        .collect(),
                )
            })
            .post(
                |State(world): State<Shared>, Json(body): Json<Value>| async move {
                    let mut world = world.lock().unwrap();
                    let row = member(
                        body["user_id"].as_str().unwrap(),
                        body["organization_id"].as_str().unwrap(),
                        body["role_slug"].as_str().unwrap(),
                    );
                    world.members.push(row.clone());
                    Json(row)
                },
            ),
        )
        .route(
            "/user_management/organization_memberships/{id}",
            axum::routing::put(
                |State(world): State<Shared>, Path(id): Path<String>, Json(body): Json<Value>| async move {
                    let mut world = world.lock().unwrap();
                    let row = world.members.iter_mut().find(|m| m["id"] == id).unwrap();
                    row["role"]["slug"] = body["role_slug"].clone();
                    Json(row.clone())
                },
            )
            .delete(
                |State(world): State<Shared>, Path(id): Path<String>| async move {
                    world.lock().unwrap().members.retain(|m| m["id"] != id);
                    StatusCode::NO_CONTENT
                },
            ),
        )
        .route(
            "/user_management/users/{id}",
            get(|State(world): State<Shared>, Path(id): Path<String>| async move {
                found(world.lock().unwrap().users.iter().find(|u| u["id"] == id).cloned())
            }),
        )
        .route(
            "/user_management/users/{id}/sessions",
            get(move |State(world): State<Shared>, Path(id): Path<String>| async move {
                let world = world.lock().unwrap();
                if world.sessions_down {
                    return StatusCode::SERVICE_UNAVAILABLE.into_response();
                }
                page(world.sessions.iter().filter(|s| s["user_id"] == id).cloned().collect())
                    .into_response()
            }),
        )
        .route(
            "/user_management/invitations",
            get(move || async move { page(vec![]) }).post(|Json(body): Json<Value>| async move {
                Json(json!({"id":"invitation-1","email":body["email"],"state":"pending"}))
            }),
        )
        .route(
            "/organizations/{id}",
            get(|State(world): State<Shared>, Path(id): Path<String>| async move {
                let world = world.lock().unwrap();
                let domains: Vec<_> = world
                    .domains
                    .iter()
                    .filter(|d| d["organization_id"] == id)
                    .collect();
                match &world.broken_domains {
                    Some(Value::Null) => Json(json!({"id": id, "name": id})),
                    Some(broken) => Json(json!({"id": id, "name": id, "domains": broken})),
                    None => Json(json!({"id": id, "name": id, "domains": domains})),
                }
            }),
        )
        .route(
            "/organization_domains",
            post(|State(world): State<Shared>, Json(body): Json<Value>| async move {
                let mut world = world.lock().unwrap();
                let name = body["domain"].as_str().unwrap().to_owned();
                if world.domains.iter().any(|d| d["domain"] == name) {
                    return StatusCode::CONFLICT.into_response();
                }
                let row = json!({"id": format!("domain-{name}"), "domain": name, "state": "pending",
                    "organization_id": body["organization_id"], "verification_strategy": "dns",
                    "verification_prefix": "zuse-domain-verification-a1", "verification_token": "tok123"});
                world.domains.push(row.clone());
                Json(row).into_response()
            }),
        )
        .route(
            "/organization_domains/{id}",
            axum::routing::delete(
                |State(world): State<Shared>, Path(id): Path<String>| async move {
                    let mut world = world.lock().unwrap();
                    world.calls.push(format!("delete {id}"));
                    world.domains.retain(|d| d["id"] != id);
                    StatusCode::NO_CONTENT
                },
            ),
        )
        .route(
            "/organization_domains/{id}/verify",
            post(|State(world): State<Shared>, Path(id): Path<String>| async move {
                let mut world = world.lock().unwrap();
                let state = if world.record_published { "verified" } else { "pending" };
                let row = world.domains.iter_mut().find(|d| d["id"] == id).unwrap();
                row["state"] = json!(state);
                Json(row.clone())
            }),
        )
        .route(
            "/connections",
            get(move |State(world): State<Shared>, Query(q): Q| async move {
                let rows = world.lock().unwrap().connections.clone();
                page(rows.into_iter().filter(|c| c["organization_id"] == q["organization_id"].as_str()).collect())
            }),
        )
        .route(
            "/portal/generate_link",
            post(|State(world): State<Shared>, Json(body): Json<Value>| async move {
                world.lock().unwrap().calls.push(format!(
                    "portal {} {}",
                    body["organization"].as_str().unwrap(),
                    body["intent"].as_str().unwrap()
                ));
                Json(json!({"link": "https://setup.workos.example/launch?secret=short-lived"}))
            }),
        )
        .route(
            "/events",
            get(|State(world): State<Shared>, axum::extract::RawQuery(raw): axum::extract::RawQuery| async move {
                if world.lock().unwrap().events_stall {
                    tokio::time::sleep(std::time::Duration::from_secs(5)).await;
                }
                // The real one refuses both and needs one of them.
                let raw = raw.unwrap();
                let after = raw.split('&').find_map(|p| p.strip_prefix("after="));
                assert_ne!(after.is_some(), raw.contains("range_start="));
                let world = world.lock().unwrap();
                let kinds: Vec<_> = raw.split('&').filter_map(|p| p.strip_prefix("events=")).collect();
                let events: Vec<_> = world.events.iter()
                    .filter(|e| kinds.contains(&e["event"].as_str().unwrap())).collect();
                let from = match after {
                    Some(id) => match events.iter().position(|e| e["id"] == id) {
                        Some(at) => at + 1,
                        None => return StatusCode::BAD_REQUEST.into_response(),
                    },
                    None => 0,
                };
                // Two at a time, so reading them all takes several pages.
                let rows: Vec<Value> = events[from..].iter().take(2).map(|e| (*e).clone()).collect();
                let next = (from + rows.len() < events.len()).then(|| rows.last().unwrap()["id"].clone());
                Json(json!({"data": rows, "list_metadata": {"after": next}})).into_response()
            }),
        )
        .with_state(world)
}

fn member(user: &str, organization: &str, role: &str) -> Value {
    json!({"id": format!("m-{user}-{organization}"), "user_id": user, "organization_id": organization,
        "status": "active", "role": {"slug": role}})
}
fn user(id: &str, email: &str, verified: bool) -> Value {
    json!({"id": id, "email": email, "email_verified": verified, "first_name": id, "last_name": "Example"})
}

struct Fixture {
    world: Shared,
    state: AppState,
    app: Router,
    pool: sqlx::PgPool,
    admin: sqlx::PgPool,
    schema: String,
    server: tokio::task::JoinHandle<()>,
}

impl Fixture {
    /// Workspace `team`: `{prefix}-owner`, `-admin`, `-dana` on acme.example
    /// and `-guest` on another domain. People are named per test: names and
    /// addresses are remembered for a while by the process.
    async fn new(prefix: &str) -> Self {
        let url = std::env::var("ZUSE_CLOUD_TEST_DATABASE_URL").unwrap();
        assert!(matches!(
            reqwest::Url::parse(&url).unwrap().host_str(),
            Some("localhost" | "127.0.0.1")
        ));
        let admin = sqlx::PgPool::connect(&url).await.unwrap();
        let schema = format!("security_{}", uuid::Uuid::new_v4().simple());
        sqlx::raw_sql(&format!("CREATE SCHEMA {schema}"))
            .execute(&admin)
            .await
            .unwrap();
        let mut scoped = reqwest::Url::parse(&url).unwrap();
        scoped
            .query_pairs_mut()
            .append_pair("options", &format!("-csearch_path={schema}"));
        let pool = sqlx::PgPool::connect(scoped.as_str()).await.unwrap();
        let folder = concat!(env!("CARGO_MANIFEST_DIR"), "/migrations");
        let mut files: Vec<_> = std::fs::read_dir(folder)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            // Superseded by 0027 and never installed.
            .filter(|path| !path.ends_with("0022_computer_recreations.sql"))
            .filter(|path| path.extension().is_some_and(|e| e == "sql"))
            .collect();
        files.sort();
        // Installing ours twice is safe.
        files.push(format!("{folder}/0125_workspace_security.sql").into());
        for file in files {
            sqlx::raw_sql(&std::fs::read_to_string(&file).unwrap())
                .execute(&pool)
                .await
                .unwrap_or_else(|e| panic!("{}: {e}", file.display()));
        }
        let named = |name: &str| format!("{prefix}-{name}");
        let world: Shared = Arc::new(Mutex::new(World {
            members: vec![
                member(&named("owner"), "team", "owner"),
                member(&named("admin"), "team", "admin"),
                member(&named("dana"), "team", "member"),
                member(&named("guest"), "team", "member"),
                member(&named("dana"), "other", "owner"),
            ],
            users: vec![
                user(&named("owner"), "owner@acme.example", true),
                user(&named("admin"), "admin@acme.example", true),
                user(&named("dana"), "dana@acme.example", true),
                user(&named("guest"), "guest@studio.example", true),
                user(&named("new"), "new@acme.example", true),
                user(&named("unconfirmed"), "x@acme.example", false),
                user(&named("stranger"), "stranger@studio.example", true),
            ],
            ..World::default()
        }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin =
            reqwest::Url::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
        let service = fake_workos(world.clone());
        let server = tokio::spawn(async move { axum::serve(listener, service).await.unwrap() });
        let mut store = Store::from_pool(pool.clone());
        store.workspace_directory = Some(Arc::new(WorkosDirectory::fixture(origin.clone())));
        let state = AppState {
            store,
            identity: Arc::new(FakeIdentity(world.clone(), WorkosIdentity::fixture(origin))),
            organizations_enabled: true,
            runtime: None,
            gateway: Arc::new(crate::gateway::Hub::default()),
        };
        let app = router(state.clone(), vec![]);
        Self {
            world,
            state,
            app,
            pool,
            admin,
            schema,
            server,
        }
    }
    async fn call(
        &self,
        token: &str,
        organization: Option<&str>,
        method: &str,
        path: &str,
        body: Value,
    ) -> (u16, Value) {
        let mut request = axum::http::Request::builder()
            .method(method)
            .uri(path)
            .header("authorization", format!("Bearer {token}"))
            .header("user-agent", "Zuse/9.9.9 (linux)")
            .header("content-type", "application/json");
        if let Some(organization) = organization {
            request = request.header("x-zuse-workspace", format!("organization:{organization}"));
        }
        let body = if body.is_null() {
            axum::body::Body::empty()
        } else {
            axum::body::Body::from(body.to_string())
        };
        let response = self
            .app
            .clone()
            .oneshot(request.body(body).unwrap())
            .await
            .unwrap();
        let status = response.status().as_u16();
        let bytes = axum::body::to_bytes(response.into_body(), 4 << 20)
            .await
            .unwrap();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }
    async fn team(&self, token: &str, method: &str, path: &str, body: Value) -> (u16, Value) {
        self.call(token, Some("team"), method, path, body).await
    }
    /// Actions in the team's log, oldest first.
    async fn actions(&self) -> Vec<String> {
        sqlx::query_scalar(
            "SELECT action FROM zuse_workspace_audit_events WHERE organization_id='team' ORDER BY event_id",
        )
        .fetch_all(&self.pool)
        .await
        .unwrap()
    }
    /// Sign in through `organization`'s connection: the directory lists the
    /// session and reports both the connection's answer and the session.
    fn sso(&self, person: &str, organization: &str) -> String {
        let token = format!("{person}/{organization}-{}", uuid::Uuid::new_v4().simple());
        self.vouch(person, organization, 1_000);
        self.session(&token, "sso", organization, 0);
        token
    }
    /// The identity provider of `organization` let `person` in, `ago` ms ago.
    fn vouch(&self, person: &str, organization: &str, ago: i64) {
        self.report(
            "authentication.sso_succeeded",
            json!({"user_id":person,"email":format!("{person}@acme.example"),"sso":{"organization_id":organization,"connection_id":"conn","session_id":"saml_session_1"}}),
            ago,
        );
    }
    /// A session of the token's person that began in `organization`.
    fn session(&self, token: &str, method: &str, organization: &str, ago: i64) {
        let person = token.split('/').next().unwrap();
        self.world.lock().unwrap().sessions.push(json!({"id":token,"user_id":person,"auth_method":method,"organization_id":organization}));
        self.report(
            "session.created",
            json!({"id":token,"user_id":person,"organization_id":organization}),
            ago,
        );
    }
    fn report(&self, kind: &str, data: Value, ago: i64) {
        let at = chrono::Utc::now() - chrono::Duration::milliseconds(ago);
        let mut world = self.world.lock().unwrap();
        let id = format!("event-{:04}", world.events.len());
        world
            .events
            .push(json!({"id":id,"event":kind,"created_at":at.to_rfc3339(),"data":data}));
    }
    /// What a refresh for another workspace may do to the listed session.
    fn switch(&self, token: &str, organization: &str) {
        for session in &mut self.world.lock().unwrap().sessions {
            if session["id"] == token {
                session["organization_id"] = json!(organization);
            }
        }
    }
    /// acme.example verified and the connection active.
    fn connected(&self) {
        let mut world = self.world.lock().unwrap();
        world.domains.push(json!({"id":"domain-acme","domain":"acme.example","organization_id":"team","state":"verified"}));
        world.connections.push(json!({"id":"conn-1","name":"Acme Okta","connection_type":"OktaSAML","state":"active","organization_id":"team"}));
    }
    async fn save(&self, token: &str, required: bool, auto_join: bool) -> (u16, Value) {
        let (_, now) = self
            .team(token, "GET", "/v1/workspace/security", Value::Null)
            .await;
        self.team(
            token,
            "PUT",
            "/v1/workspace/security",
            json!({"required":required,"autoJoin":auto_join,"defaultRole":"developer","expectedRevision":now["revision"]}),
        )
        .await
    }
    async fn close(self) {
        self.server.abort();
        self.pool.close().await;
        sqlx::raw_sql(&format!("DROP SCHEMA {} CASCADE", self.schema))
            .execute(&self.admin)
            .await
            .unwrap();
    }
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn an_admin_verifies_a_domain_opens_setup_and_then_requires_sso() {
    let f = Fixture::new("setup").await;
    let base = "/v1/workspace/security";
    // Members get nothing here, not even to read it.
    for (method, path, body) in [
        ("GET", base.to_owned(), Value::Null),
        (
            "PUT",
            base.to_owned(),
            json!({"required":false,"autoJoin":false,"defaultRole":"member","expectedRevision":0}),
        ),
        (
            "POST",
            format!("{base}/domains"),
            json!({"domain":"acme.example"}),
        ),
        (
            "POST",
            format!("{base}/domains/verify"),
            json!({"domainId":"x"}),
        ),
        (
            "POST",
            format!("{base}/domains/remove"),
            json!({"domainId":"x"}),
        ),
        ("POST", format!("{base}/portal"), Value::Null),
        ("GET", "/v1/workspace/audit".into(), Value::Null),
        ("GET", "/v1/workspace/audit/export".into(), Value::Null),
    ] {
        let (status, answer) = f.team("setup-dana", method, &path, body).await;
        assert_eq!(
            (status, &answer["error"]),
            (403, &json!("workspace_access_denied")),
            "{method} {path}: {answer}"
        );
    }
    let admin = "setup-admin";
    let (status, empty) = f.team(admin, "GET", base, Value::Null).await;
    assert_eq!(status, 200, "{empty}");
    assert_eq!(empty["domains"], json!([]));
    assert_eq!(empty["connection"], Value::Null);

    for (name, code) in [
        ("gmail.com", "workspace_domain_public"),
        ("not a domain", "workspace_domain_invalid"),
        ("acme", "workspace_domain_invalid"),
    ] {
        let (status, answer) = f
            .team(
                admin,
                "POST",
                &format!("{base}/domains"),
                json!({"domain":name}),
            )
            .await;
        assert_eq!((status, &answer["error"]), (400, &json!(code)), "{name}");
    }
    let add = json!({"domain":" Acme.Example "});
    let (status, added) = f
        .team(admin, "POST", &format!("{base}/domains"), add.clone())
        .await;
    assert_eq!(status, 200, "{added}");
    assert_eq!(added["domains"][0]["state"], "pending");
    assert_eq!(
        added["domains"][0]["record"],
        json!({"type":"TXT","name":"acme.example","value":"zuse-domain-verification-a1=tok123"})
    );
    // Adding it again changes nothing.
    let (_, again) = f.team(admin, "POST", &format!("{base}/domains"), add).await;
    assert_eq!(again["domains"].as_array().unwrap().len(), 1);
    // Another workspace can neither claim it nor touch it.
    let (status, taken) = f
        .call(
            "setup-dana",
            Some("other"),
            "POST",
            &format!("{base}/domains"),
            json!({"domain":"acme.example"}),
        )
        .await;
    assert_eq!(
        (status, &taken["error"]),
        (409, &json!("workspace_domain_taken"))
    );
    let (status, _) = f
        .call(
            "setup-dana",
            Some("other"),
            "POST",
            &format!("{base}/domains/remove"),
            json!({"domainId":"domain-acme.example"}),
        )
        .await;
    assert_eq!(status, 404);
    assert!(f.world.lock().unwrap().calls.is_empty());

    // Nothing can be required while the domain is unproven.
    let (status, refused) = f.save(admin, true, false).await;
    assert_eq!(
        (status, &refused["error"]),
        (409, &json!("workspace_domain_required"))
    );
    let verify = json!({"domainId":"domain-acme.example"});
    let (_, waiting) = f
        .team(
            admin,
            "POST",
            &format!("{base}/domains/verify"),
            verify.clone(),
        )
        .await;
    assert_eq!(waiting["domains"][0]["state"], "pending");
    f.world.lock().unwrap().record_published = true;
    let (_, proven) = f
        .team(admin, "POST", &format!("{base}/domains/verify"), verify)
        .await;
    assert_eq!(proven["domains"][0]["state"], "verified");
    let (status, refused) = f.save(admin, true, false).await;
    assert_eq!(
        (status, &refused["error"]),
        (409, &json!("workspace_sso_connection_required"))
    );

    let (status, link) = f
        .team(admin, "POST", &format!("{base}/portal"), Value::Null)
        .await;
    assert_eq!(status, 200, "{link}");
    assert_eq!(
        link["url"],
        "https://setup.workos.example/launch?secret=short-lived"
    );
    assert!(link["expiresAt"].as_i64().unwrap() > chrono::Utc::now().timestamp_millis());
    assert_eq!(f.world.lock().unwrap().calls, ["portal team sso"]);

    f.world.lock().unwrap().connections.push(json!({"id":"conn-1","name":"Acme Okta","connection_type":"OktaSAML","state":"active","organization_id":"team"}));
    let (status, on) = f.save(admin, true, false).await;
    assert_eq!(status, 200, "{on}");
    assert_eq!(on["required"], true);
    assert_eq!(on["connection"]["state"], "active");
    // A change based on what someone saw earlier is refused.
    let (status, stale) = f
        .team(
            "setup-owner",
            "PUT",
            base,
            json!({"required":false,"autoJoin":false,"defaultRole":"member","expectedRevision":0}),
        )
        .await;
    assert_eq!(
        (status, &stale["error"]),
        (409, &json!("workspace_security_changed"))
    );

    // The last domain takes the requirement with it: nobody would be covered.
    let (status, off) = f
        .team(
            "setup-owner",
            "POST",
            &format!("{base}/domains/remove"),
            json!({"domainId":"domain-acme.example"}),
        )
        .await;
    assert_eq!(status, 200, "{off}");
    assert_eq!(off["required"], false);
    assert_eq!(
        f.actions().await,
        [
            "sso.domain.add",
            "sso.domain.verified",
            "sso.setup.open",
            "sso.require.on",
            // The fixture also picks another role for people who join.
            "sso.join.update",
            "sso.owner_access",
            "sso.domain.remove",
            "sso.require.off",
        ]
    );
    let log: String = sqlx::query_scalar(
        "SELECT string_agg(to_jsonb(e)::text,'') FROM zuse_workspace_audit_events e",
    )
    .fetch_one(&f.pool)
    .await
    .unwrap();
    assert!(!log.contains("short-lived") && !log.contains("tok123"));
    f.close().await;
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn required_sso_stops_other_sign_ins_but_never_the_owner_or_local_work() {
    let f = Fixture::new("enforce").await;
    f.connected();
    let (status, on) = f.save("enforce-admin", true, false).await;
    assert_eq!(status, 200, "{on}");
    let team = "/v1/workspace/team";
    let refused = |answer: &(u16, Value)| answer.0 == 403 && answer.1["error"] == sso::REQUIRED;

    let headers = |token: &str| {
        let mut headers = HeaderMap::new();
        headers.insert("authorization", format!("Bearer {token}").parse().unwrap());
        headers.insert("x-zuse-workspace", "organization:team".parse().unwrap());
        headers
    };
    // A connection opened before the requirement ends, without an entry that
    // says this person was kept out.
    let open = sso::recheck(
        f.state
            .access(&headers("enforce-dana"), AccessKind::Content),
    )
    .await;
    assert_eq!(open.err().unwrap().code, sso::REQUIRED);
    assert!(!f.actions().await.contains(&"signin.refused".to_owned()));

    // Password, or another workspace's identity provider: not enough.
    let other = f.sso("enforce-dana", "other");
    for token in ["enforce-dana", other.as_str(), "enforce-admin"] {
        let answer = f.team(token, "GET", team, Value::Null).await;
        assert!(refused(&answer), "{token}: {answer:?}");
    }
    let through = f.sso("enforce-dana", "team");
    assert_eq!(f.team(&through, "GET", team, Value::Null).await.0, 200);
    // Someone on a domain the workspace does not own signs in as before.
    assert_eq!(
        f.team("enforce-guest", "GET", team, Value::Null).await.0,
        200
    );
    // The same person's other workspace is unaffected.
    assert_eq!(
        f.call("enforce-dana", Some("other"), "GET", team, Value::Null)
            .await
            .0,
        200
    );
    // Agents on a member's own computer keep running: that request answers
    // the same however they signed in. (Billing isn't set up here, so the
    // answer itself comes from the check after this one.)
    let admission = |token: String| {
        let f = &f;
        async move {
            f.team(
                &token,
                "POST",
                "/v1/workspace/admission",
                json!({"capability":"own-machines"}),
            )
            .await
        }
    };
    let password = admission("enforce-dana".into()).await;
    assert_eq!(password, admission(through.clone()).await);
    assert_eq!(password.1["error"], "cloud_billing_writes_disabled");

    // The list still has the workspace, and says how to get in.
    let (_, listed) = f
        .call("enforce-dana", None, "GET", "/v1/workspaces", Value::Null)
        .await;
    let required = |id: &str| {
        listed["workspaces"]
            .as_array()
            .unwrap()
            .iter()
            .find(|w| w["id"] == id)
            .unwrap()["ssoRequired"]
            .clone()
    };
    assert_eq!(
        (required("team"), required("other")),
        (json!(true), json!(false))
    );

    // The owner reaches the settings, not the workspace's content.
    let owner = "enforce-owner";
    let content = f.state.access(&headers(owner), AccessKind::Content).await;
    assert_eq!(content.err().unwrap().code, sso::REQUIRED);
    for kind in [
        AccessKind::Membership,
        AccessKind::Administration,
        AccessKind::Billing,
    ] {
        f.state.access(&headers(owner), kind).await.unwrap();
    }
    // Even when nobody can tell how anyone signed in.
    f.world.lock().unwrap().sessions_down = true;
    assert_eq!(
        f.team("enforce-dana/unlisted", "GET", team, Value::Null)
            .await
            .0,
        503
    );
    f.state
        .access(&headers(owner), AccessKind::Administration)
        .await
        .unwrap();
    // And with the connection gone, the owner turns the requirement off.
    f.world.lock().unwrap().connections.clear();
    let (status, off) = f.save(owner, false, false).await;
    assert_eq!(status, 200, "{off}");
    f.world.lock().unwrap().sessions_down = false;
    assert_eq!(
        f.team("enforce-dana", "GET", team, Value::Null).await.0,
        200
    );

    // Repeated refusals are one entry each, for the member and the admin. The
    // owner's visit is `sso.owner_access` and not a refusal as well.
    let mut actions = f.actions().await;
    actions.sort();
    assert_eq!(
        actions,
        [
            "signin.refused",
            "signin.refused",
            "sso.join.update",
            "sso.owner_access",
            "sso.require.off",
            "sso.require.on"
        ]
    );
    f.close().await;
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn only_the_sign_in_itself_proves_which_connection_was_used() {
    let f = Fixture::new("proof").await;
    f.connected();
    assert_eq!(f.save("proof-admin", true, true).await.0, 200);
    let dana = "proof-dana";
    let get = |token: String| {
        let f = &f;
        async move {
            f.team(&token, "GET", "/v1/workspace/team", Value::Null)
                .await
        }
    };
    let refused = |answer: &(u16, Value)| answer.0 == 403 && answer.1["error"] == sso::REQUIRED;

    // Through an identity provider Dana runs, then switched to the team before
    // the first request there. Whether the directory rewrites the session's
    // organization or leaves it, that is not the team's connection.
    for rewritten in [true, false] {
        let token = f.sso(dana, "other");
        if rewritten {
            f.switch(&token, "team");
        }
        let answer = get(token).await;
        assert!(refused(&answer), "rewritten: {rewritten}, {answer:?}");
    }
    // The other way round: a proven session stays proven after a switch.
    let token = f.sso(dana, "team");
    f.switch(&token, "other");
    assert_eq!(get(token.clone()).await.0, 200);
    // Another person cannot use that proof.
    assert!(refused(
        &f.team(
            &token.replace(dana, "proof-admin"),
            "GET",
            "/v1/workspace/team",
            Value::Null
        )
        .await
    ));

    // Listed as single sign-on, but nothing shows whose: no proof, no entry.
    let unreported = format!("{dana}/unreported");
    f.world
        .lock()
        .unwrap()
        .sessions
        .push(json!({"id":unreported,"user_id":dana,"auth_method":"sso","organization_id":"team"}));
    assert!(refused(&get(unreported).await));
    // Began in the team, but the last connection that answered was another's.
    let mixed = format!("{dana}/mixed");
    f.vouch(dana, "team", 5_000);
    f.vouch(dana, "other", 1_000);
    f.session(&mixed, "sso", "team", 0);
    assert!(refused(&get(mixed).await));
    // A password session beside a real single sign-on borrows nothing from it.
    f.sso(dana, "team");
    let password = format!("{dana}/password");
    f.session(&password, "password", "team", 0);
    assert!(refused(&get(password).await));

    // A look whose caller hung up settles nothing: the next request looks again.
    let slow = format!("{dana}/slow");
    f.session(&slow, "sso", "team", 0);
    f.vouch(dana, "team", 500);
    f.world.lock().unwrap().events_stall = true;
    let hung_up = tokio::time::timeout(std::time::Duration::from_secs(1), get(slow.clone()));
    assert!(hung_up.await.is_err(), "the look outlasts its caller");
    f.world.lock().unwrap().events_stall = false;
    assert_eq!(get(slow).await.0, 200);

    // The regular reader stores the same proof, whatever comes first.
    let later = format!("{dana}/later");
    f.session(&later, "sso", "team", 0);
    f.vouch(dana, "team", 500);
    f.state.follow_workspace_security().await.unwrap();
    f.world.lock().unwrap().events.clear();
    assert_eq!(get(later).await.0, 200);
    f.close().await;
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn an_incomplete_answer_never_turns_the_requirement_off() {
    let f = Fixture::new("broken").await;
    f.connected();
    assert_eq!(f.save("broken-owner", true, true).await.0, 200);
    let base = "/v1/workspace/security";
    for broken in [
        Value::Null,
        json!({}),
        json!([{"id":"domain-acme","domain":"acme.example"}]),
        json!([null]),
    ] {
        f.world.lock().unwrap().broken_domains = Some(broken.clone());
        let (status, answer) = f.team("broken-owner", "GET", base, Value::Null).await;
        assert_eq!(
            (status, &answer["error"]),
            (503, &json!("organizations_invalid_response")),
            "{broken}"
        );
        let policy = sso::policy(&f.pool, "team").await.unwrap();
        assert!(policy.required && policy.auto_join, "{broken}");
        assert_eq!(policy.domains, ["acme.example"]);
    }
    assert!(!f.actions().await.contains(&"sso.require.off".to_owned()));
    // A complete answer without any domain does.
    f.world.lock().unwrap().broken_domains = Some(json!([]));
    let (status, off) = f.team("broken-owner", "GET", base, Value::Null).await;
    assert_eq!((status, &off["required"]), (200, &json!(false)));
    f.close().await;
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn people_join_on_their_first_sso_sign_in_only_when_allowed() {
    let f = Fixture::new("join").await;
    f.connected();
    let workspaces = |token: &str| {
        let (f, token) = (&f, token.to_owned());
        async move {
            let (status, listed) = f
                .call(&token, None, "GET", "/v1/workspaces", Value::Null)
                .await;
            assert_eq!(status, 200, "{listed}");
            listed["workspaces"]
                .as_array()
                .unwrap()
                .iter()
                .map(|w| {
                    format!(
                        "{}:{}",
                        w["id"].as_str().unwrap(),
                        w["role"].as_str().unwrap()
                    )
                })
                .collect::<Vec<_>>()
        }
    };
    let [new, unconfirmed, stranger] =
        ["join-new", "join-unconfirmed", "join-stranger"].map(|person| f.sso(person, "team"));
    assert!(
        workspaces(&new).await.is_empty(),
        "off until an admin allows it"
    );
    assert_eq!(f.save("join-owner", false, true).await.0, 200);
    assert!(
        workspaces("join-new").await.is_empty(),
        "a password sign-in does not join"
    );
    assert!(
        workspaces(&unconfirmed).await.is_empty(),
        "unconfirmed address"
    );
    assert!(workspaces(&stranger).await.is_empty(), "another domain");
    assert_eq!(workspaces(&new).await, ["team:developer"]);
    assert_eq!(workspaces(&new).await, ["team:developer"]);
    // Removed by an admin: signing in again does not undo that.
    let (status, removed) = f
        .team(
            "join-owner",
            "POST",
            "/v1/workspace/members/update",
            json!({"membershipId":"m-join-new-team","role":null}),
        )
        .await;
    assert_eq!(status, 200, "{removed}");
    assert!(workspaces(&new).await.is_empty());
    assert_eq!(
        f.actions().await,
        [
            "sso.join.update",
            "workspace.member.join",
            "workspace.member.remove"
        ]
    );
    f.close().await;
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn the_audit_log_filters_pages_exports_and_cannot_be_rewritten() {
    let f = Fixture::new("log").await;
    f.connected();
    let owner = "log-owner";
    assert_eq!(
        f.team(
            owner,
            "POST",
            "/v1/workspace/invitations",
            json!({"email":"=cmd@acme.example"})
        )
        .await
        .0,
        200
    );
    assert_eq!(
        f.team(
            "log-admin",
            "POST",
            "/v1/workspace/members/update",
            json!({"membershipId":"m-log-guest-team","role":"billing"})
        )
        .await
        .0,
        200
    );
    assert_eq!(
        f.team(
            "log-dana",
            "POST",
            "/v1/workspace/members/update",
            json!({"membershipId":"m-log-dana-team","role":null})
        )
        .await
        .0,
        200
    );
    assert_eq!(
        f.team(owner, "POST", "/v1/workspace/security/portal", Value::Null)
            .await
            .0,
        200
    );

    let list = |query: &str| {
        let path = format!("/v1/workspace/audit?{query}");
        let f = &f;
        async move {
            let (status, page) = f.team(owner, "GET", &path, Value::Null).await;
            assert_eq!(status, 200, "{page}");
            page
        }
    };
    let actions = |page: &Value| -> Vec<String> {
        page["events"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["action"].as_str().unwrap().to_owned())
            .collect()
    };
    let all = list("").await;
    assert_eq!(
        actions(&all),
        [
            "sso.setup.open",
            "workspace.member.leave",
            "workspace.member.role",
            "workspace.invitation.create"
        ]
    );
    let role = &all["events"][2];
    assert_eq!(role["actorName"], "log-admin Example");
    assert_eq!(role["actorEmail"], "admin@acme.example");
    assert_eq!(role["client"], "Zuse 9.9.9");
    assert_eq!(
        role["summary"],
        "Changed guest@studio.example from Member to Billing"
    );
    assert_eq!(all["groups"][0], json!({"id":"signin","label":"Sign-ins"}));
    assert_eq!(role["ip"], Value::Null, "no proxy header is configured");
    assert_eq!(
        role["detail"],
        json!({"name":"guest@studio.example","from":"member","role":"billing"})
    );

    assert_eq!(actions(&list("action=sso").await), ["sso.setup.open"]);
    assert_eq!(
        actions(&list("action=members,sso&actor=log-admin").await),
        ["workspace.member.role"]
    );
    assert!(actions(&list("action=billing").await).is_empty());
    let at = role["createdAt"].as_i64().unwrap();
    assert!(
        actions(&list(&format!("to={at}")).await)
            .iter()
            .all(|a| a == "workspace.invitation.create")
    );
    assert!(actions(&list(&format!("from={}", at + 60_000)).await).is_empty());
    assert_eq!(
        f.team(
            owner,
            "GET",
            "/v1/workspace/audit?action=nonsense",
            Value::Null
        )
        .await
        .0,
        400
    );
    let first = list("limit=3").await;
    let second = list(&format!(
        "limit=3&before={}",
        first["nextCursor"].as_str().unwrap()
    ))
    .await;
    assert_eq!(
        (
            first["events"].as_array().unwrap().len(),
            actions(&second).len()
        ),
        (3, 1)
    );
    assert_eq!(second["nextCursor"], Value::Null);
    // Another workspace's admin sees their own log.
    let (_, other) = f
        .call(
            "log-dana",
            Some("other"),
            "GET",
            "/v1/workspace/audit",
            Value::Null,
        )
        .await;
    assert_eq!(other["events"], json!([]));

    let (_, one) = f
        .team(
            owner,
            "GET",
            "/v1/workspace/audit/export?limit=2",
            Value::Null,
        )
        .await;
    let (_, two) = f
        .team(
            owner,
            "GET",
            &format!(
                "/v1/workspace/audit/export?limit=1000&before={}",
                one["nextCursor"].as_str().unwrap()
            ),
            Value::Null,
        )
        .await;
    assert_eq!(two["nextCursor"], Value::Null);
    let csv = format!(
        "{}{}",
        one["csv"].as_str().unwrap(),
        two["csv"].as_str().unwrap()
    );
    let lines: Vec<_> = csv.lines().collect();
    assert_eq!(lines.len(), 5, "{csv}");
    assert!(lines[0].starts_with("time,person,email"));
    assert!(lines[1].contains("Zuse/9.9.9 (linux)"), "as it was sent");
    assert!(lines[4].contains(",'=cmd@acme.example,"), "{}", lines[4]);
    assert_eq!(
        actions(&list("limit=1").await),
        ["settings.audit.export"],
        "exports are recorded once"
    );

    for sql in [
        "UPDATE zuse_workspace_audit_events SET actor_id='x'",
        "DELETE FROM zuse_workspace_audit_events",
    ] {
        assert!(
            sqlx::query(sql)
                .execute(&f.pool)
                .await
                .unwrap_err()
                .to_string()
                .contains("append-only")
        );
    }
    let now = chrono::Utc::now().timestamp_millis();
    for age_days in [364_i64, 366] {
        sqlx::query("INSERT INTO zuse_workspace_audit_events(organization_id,actor_id,actor_membership_id,action,target_id,reason,created_at) VALUES('old','a','','signin.succeeded','','',$1)")
            .bind(now - age_days * 86_400_000).execute(&f.pool).await.unwrap();
    }
    assert_eq!(audit::forget_old(&f.pool, now).await.unwrap(), 1);
    f.close().await;
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn directory_events_become_entries_once_in_the_right_workspace() {
    let f = Fixture::new("events").await;
    f.connected();
    assert_eq!(f.save("events-owner", false, false).await.0, 200);
    let at = chrono::Utc::now().to_rfc3339();
    let event = |id: &str, kind: &str, data: Value| json!({"id":id,"event":kind,"created_at":at,"data":data});
    f.world.lock().unwrap().events = vec![
        event(
            "e1",
            "authentication.sso_succeeded",
            json!({"user_id":"events-dana","email":"dana@acme.example","ip_address":"203.0.113.9","user_agent":"Firefox","sso":{"organization_id":"team"}}),
        ),
        event(
            "e2",
            "authentication.password_failed",
            json!({"user_id":null,"email":"ghost@acme.example","error":{"code":"invalid_credentials","message":"no"}}),
        ),
        // Dana is in two workspaces: only the one that owns the address sees it.
        event(
            "e3",
            "authentication.oauth_succeeded",
            json!({"user_id":"events-dana","email":"dana@acme.example"}),
        ),
        event(
            "e4",
            "authentication.password_failed",
            json!({"user_id":null,"email":"nobody@elsewhere.example"}),
        ),
        // A contractor's own sign-in is not the client's business.
        event(
            "e4b",
            "authentication.password_succeeded",
            json!({"user_id":"events-guest","email":"guest@studio.example","ip_address":"198.51.100.7","user_agent":"Safari"}),
        ),
        // Unless they came through the client's connection.
        event(
            "e4c",
            "authentication.sso_succeeded",
            json!({"user_id":"events-guest","email":"guest@studio.example","sso":{"organization_id":"team"}}),
        ),
        event(
            "e5",
            "connection.deactivated",
            json!({"id":"conn-1","name":"Acme Okta","organization_id":"team"}),
        ),
    ];
    let due = || async {
        sqlx::query("UPDATE zuse_workspace_event_cursor SET updated_at=0")
            .execute(&f.pool)
            .await
            .unwrap();
    };
    f.state.follow_workspace_security().await.unwrap();
    // Not due yet, then due with nothing new, then from the start again.
    f.state.follow_workspace_security().await.unwrap();
    due().await;
    f.state.follow_workspace_security().await.unwrap();
    due().await;
    sqlx::query("UPDATE zuse_workspace_event_cursor SET after_id=NULL")
        .execute(&f.pool)
        .await
        .unwrap();
    f.state.follow_workspace_security().await.unwrap();
    // An event the directory no longer has restarts the cursor.
    due().await;
    sqlx::query("UPDATE zuse_workspace_event_cursor SET after_id='gone'")
        .execute(&f.pool)
        .await
        .unwrap();
    f.state.follow_workspace_security().await.unwrap();
    let cursor: Option<String> =
        sqlx::query_scalar("SELECT after_id FROM zuse_workspace_event_cursor")
            .fetch_one(&f.pool)
            .await
            .unwrap();
    assert_eq!(cursor, None);

    let (_, log) = f
        .team(
            "events-owner",
            "GET",
            "/v1/workspace/audit?action=signin,sso",
            Value::Null,
        )
        .await;
    let rows: Vec<_> = log["events"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| {
            (
                e["action"].as_str().unwrap(),
                e["actorEmail"].as_str().unwrap_or(""),
            )
        })
        .filter(|(action, _)| *action != "sso.join.update")
        .collect();
    assert_eq!(
        rows,
        [
            ("sso.connection.inactive", ""),
            ("signin.succeeded", "guest@studio.example"),
            ("signin.succeeded", "dana@acme.example"),
            ("signin.failed", "ghost@acme.example"),
            ("signin.succeeded", "dana@acme.example"),
        ]
    );
    let events = log["events"].as_array().unwrap();
    let sso = events
        .iter()
        .rev()
        .find(|e| e["action"] == "signin.succeeded")
        .unwrap();
    assert_eq!(
        (&sso["ip"], &sso["client"], &sso["detail"]["method"]),
        (&json!("203.0.113.9"), &json!("Firefox"), &json!("sso"))
    );
    let failed = events
        .iter()
        .find(|e| e["action"] == "signin.failed")
        .unwrap();
    assert_eq!(failed["detail"]["code"], "invalid_credentials");
    let (_, other) = f
        .call(
            "events-dana",
            Some("other"),
            "GET",
            "/v1/workspace/audit",
            Value::Null,
        )
        .await;
    assert_eq!(other["events"], json!([]));
    f.close().await;
}

#[test]
fn every_recorded_action_belongs_to_a_filter_and_has_a_sentence() {
    // Otherwise an entry disappears when filtering, or shows its raw name.
    let mut pending = vec![std::path::PathBuf::from(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/src"
    ))];
    let mut checked = 0;
    while let Some(path) = pending.pop() {
        if path.is_dir() {
            pending.extend(std::fs::read_dir(path).unwrap().map(|e| e.unwrap().path()));
            continue;
        }
        if path.extension().is_none_or(|e| e != "rs") || path.ends_with("tests.rs") {
            continue;
        }
        let source = std::fs::read_to_string(&path).unwrap();
        for part in source.split("Event::new(").skip(1) {
            let part = part.strip_prefix("format!(").unwrap_or(part).trim_start();
            let Some(action) = part.strip_prefix('"').and_then(|p| p.split('"').next()) else {
                continue;
            };
            checked += 1;
            // Formatted names are covered by the plugin, invitation and
            // cleanup tests; the rest is spelled out here.
            if !action.contains('{') {
                assert_ne!(
                    audit::summary(action, &json!({})),
                    action,
                    "{}",
                    path.display()
                );
            }
            assert!(
                audit::GROUPS
                    .iter()
                    .any(|(_, prefixes)| prefixes.iter().any(|p| action.starts_with(p))),
                "{action} in {}",
                path.display()
            );
        }
    }
    assert!(checked > 30, "{checked}");
}
