use super::*;
use crate::{auth::Identity, crypto::MasterKey, gateway::Hub, store::Store, tickets::TicketSigner};
use axum::{
    body::Body,
    http::{Request, StatusCode},
};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use serde_json::json;
use std::{
    collections::{BTreeSet, HashSet},
    sync::Mutex,
};
use tower::ServiceExt;

/// A person who can sign in until they ask to be deleted.
#[derive(Default)]
struct People {
    refused: Mutex<HashSet<String>>,
    deleted: Mutex<Vec<String>>,
    unavailable: std::sync::atomic::AtomicBool,
}
#[async_trait::async_trait]
impl Identity for People {
    async fn verify(&self, token: &str) -> Result<Principal, ApiError> {
        if token == "invalid" {
            return Err(ApiError::unauthorized("invalid_workos_token"));
        }
        let account_id = format!("user-{token}");
        if self.refused.lock().unwrap().contains(&account_id) {
            return Err(ApiError::unauthorized(DELETED));
        }
        Ok(Principal { account_id })
    }
    async fn membership(&self, _: &str, _: &str) -> Result<crate::auth::Membership, ApiError> {
        Err(ApiError::forbidden("organization_access_denied"))
    }
    fn refuse(&self, account: &str) {
        self.refused.lock().unwrap().insert(account.into());
    }
    async fn delete_account(&self, account: &str) -> Result<(), ApiError> {
        if self.unavailable.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(ApiError::unavailable("workos_auth_unavailable"));
        }
        self.deleted.lock().unwrap().push(account.into());
        Ok(())
    }
}

struct PausedPut {
    started: tokio::sync::oneshot::Sender<()>,
    resume: tokio::sync::oneshot::Receiver<()>,
}

#[derive(Default)]
struct MemoryObjects {
    keys: Mutex<std::collections::BTreeMap<String, Vec<u8>>>,
    purged: Mutex<Vec<String>>,
    pause_put: Mutex<Option<PausedPut>>,
}
#[async_trait::async_trait]
impl crate::objects::Objects for MemoryObjects {
    async fn get(&self, key: &str) -> Result<Option<Vec<u8>>, ApiError> {
        Ok(self.keys.lock().unwrap().get(key).cloned())
    }
    async fn put(&self, key: &str, bytes: &[u8]) -> Result<(), ApiError> {
        let pause = self.pause_put.lock().unwrap().take();
        if let Some(pause) = pause {
            pause.started.send(()).unwrap();
            pause.resume.await.unwrap();
        }
        self.keys.lock().unwrap().insert(key.into(), bytes.into());
        Ok(())
    }
    fn presign(&self, _: crate::objects::Presign, key: &str, _: i64) -> Result<String, ApiError> {
        Ok(format!("https://objects.test/{key}"))
    }
    fn supports_purge(&self) -> bool {
        true
    }
    async fn purge_prefix(&self, prefix: &str) -> Result<bool, ApiError> {
        self.purged.lock().unwrap().push(prefix.into());
        let mut keys = self.keys.lock().unwrap();
        let existed = keys.keys().any(|key| key.starts_with(prefix));
        keys.retain(|key, _| !key.starts_with(prefix));
        Ok(!existed)
    }
}

struct Fixture {
    admin: PgPool,
    schema: String,
    pool: PgPool,
    people: Arc<People>,
    state: AppState,
    deletions: Arc<AccountDeletions>,
    transcript_objects: Arc<MemoryObjects>,
    publication_objects: Arc<MemoryObjects>,
}
impl Fixture {
    /// Every migration, so a new table is seen by these tests on the day it is added.
    async fn new() -> Self {
        let url = std::env::var("ZUSE_CLOUD_TEST_DATABASE_URL").unwrap();
        assert!(matches!(
            reqwest::Url::parse(&url).unwrap().host_str(),
            Some("localhost" | "127.0.0.1" | "::1")
        ));
        let admin = PgPool::connect(&url).await.unwrap();
        let schema = format!("account_deletion_{}", uuid::Uuid::new_v4().simple());
        sqlx::query(&format!("CREATE SCHEMA {schema}"))
            .execute(&admin)
            .await
            .unwrap();
        let scope = schema.clone();
        let pool = sqlx::postgres::PgPoolOptions::new()
            .max_connections(6)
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
        let folder = concat!(env!("CARGO_MANIFEST_DIR"), "/migrations");
        let mut files: Vec<_> = std::fs::read_dir(folder)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            // Superseded by 0027 and never installed.
            .filter(|path| !path.ends_with("0022_computer_recreations.sql"))
            .filter(|path| path.extension().is_some_and(|e| e == "sql"))
            .collect();
        files.sort();
        for file in files {
            sqlx::raw_sql(&std::fs::read_to_string(&file).unwrap())
                .execute(&pool)
                .await
                .unwrap_or_else(|e| panic!("{}: {e}", file.display()));
        }
        let key = ed25519_dalek::SigningKey::from_bytes(&[71; 32]);
        let jwk = json!({"kty":"OKP","crv":"Ed25519","d":URL_SAFE_NO_PAD.encode([71;32]),"x":URL_SAFE_NO_PAD.encode(key.verifying_key().as_bytes())});
        let transcript_objects = Arc::new(MemoryObjects::default());
        let mut runtime = crate::runtime::RuntimeControl::from_pool(
            pool.clone(),
            MasterKey::parse(&URL_SAFE_NO_PAD.encode([72; 32])).unwrap(),
            TicketSigner::from_jwk(&jwk.to_string(), "https://api.example.test").unwrap(),
        )
        .with_transcript_objects(transcript_objects.clone());
        let publication_objects = Arc::new(MemoryObjects::default());
        runtime.publications = Some(crate::runtime::publications::Config::for_test(
            publication_objects.clone(),
        ));
        let deletions = AccountDeletions::open(pool.clone()).await.unwrap().unwrap();
        let people = Arc::new(People::default());
        let mut store = Store::from_pool(pool.clone());
        store.account_deletions = Some(deletions.clone());
        let state = AppState {
            store,
            identity: people.clone(),
            organizations_enabled: false,
            runtime: Some(Arc::new(runtime)),
            gateway: Arc::new(Hub::default()),
        };
        Self {
            admin,
            schema,
            pool,
            people,
            state,
            deletions,
            transcript_objects,
            publication_objects,
        }
    }
    async fn close(self) {
        self.pool.close().await;
        sqlx::query(&format!("DROP SCHEMA {} CASCADE", self.schema))
            .execute(&self.admin)
            .await
            .unwrap();
    }
    async fn run(&self, sql: &str) {
        sqlx::raw_sql(sql)
            .execute(&self.pool)
            .await
            .unwrap_or_else(|e| panic!("{sql}: {e}"));
    }
    async fn count(&self, sql: &str) -> i64 {
        sqlx::query_scalar(sql).fetch_one(&self.pool).await.unwrap()
    }
    async fn text(&self, sql: &str) -> Option<String> {
        sqlx::query_scalar(sql).fetch_one(&self.pool).await.unwrap()
    }
    async fn names(&self, sql: &str) -> BTreeSet<String> {
        sqlx::query_scalar(sql)
            .bind(&self.schema)
            .fetch_all(&self.pool)
            .await
            .unwrap()
            .into_iter()
            .collect()
    }
    /// One account's project, finished build, chat, usage and links.
    async fn seed(&self, name: &str) {
        let account = format!("user-{name}");
        self.run(&format!("
INSERT INTO api_cloud_projects(project_id,account_id,repository_identity,repository_url,display_name,default_branch,visibility,git_connection_kind,cloud_environment,configuration_digest,state,idempotency_key,created_at,updated_at) VALUES('p-{name}','{account}','github.com/{name}/private','https://github.com/{name}/private','{name} private','main','private','github','{{\"setup\":\"secret\"}}','x','ready','k-{name}',1,1);
INSERT INTO api_devices(device_id,account_id,platform,dpop_thumbprint,updated_at) VALUES('d-{name}','{account}','ios','t-{name}',1);
INSERT INTO zuse_rust_github_users(actor_id,updated_at) VALUES('{account}',1);
")).await;
    }
    async fn delete(&self, token: &str) -> (StatusCode, serde_json::Value) {
        self.account_request(Request::delete("/v1/account"), token)
            .await
    }
    async fn account_request(
        &self,
        request: axum::http::request::Builder,
        token: &str,
    ) -> (StatusCode, serde_json::Value) {
        let response = crate::routes::router(self.state.clone(), vec![])
            .oneshot(
                request
                    .header("authorization", format!("Bearer {token}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), 4096)
            .await
            .unwrap();
        (status, serde_json::from_slice(&bytes).unwrap())
    }
    async fn expire_drive_grants(&self) {
        self.run("UPDATE zuse_rust_account_deletions SET drive_cleanup_after=floor(EXTRACT(EPOCH FROM clock_timestamp())*1000)::bigint WHERE account_id='user-alice'").await;
    }
    /// The next pass, `after` milliseconds from now.
    async fn pass(&self, after: i64) {
        self.run("UPDATE zuse_rust_account_deletions SET next_attempt_at=0")
            .await;
        assert!(
            self.deletions
                .run_once(&self.state, now() + after)
                .await
                .unwrap()
        );
    }
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn every_account_table_is_deleted_or_kept_on_purpose() {
    let f = Fixture::new().await;
    let owned = f.names("SELECT DISTINCT table_name::text FROM information_schema.columns WHERE table_schema=$1 AND column_name IN ('account_id','owner_id','actor_id','subject','tenant_id','credential_owner_id','creator_user_id','scope_owner')").await;
    let listed: BTreeSet<String> = ACCESS
        .iter()
        .chain(RECORDS)
        .map(|(table, _)| *table)
        .chain(KEPT.iter().copied())
        .map(str::to_owned)
        .collect();
    let missing: Vec<_> = owned.difference(&listed).collect();
    assert!(
        missing.is_empty(),
        "say what an account deletion does with {missing:?}"
    );
    let unknown: Vec<_> = listed.difference(&owned).collect();
    assert!(unknown.is_empty(), "no such account table: {unknown:?}");
    for (table, column) in ACCESS.iter().chain(RECORDS) {
        let known: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM information_schema.columns WHERE table_schema=$1 AND table_name=$2 AND column_name=$3)")
            .bind(&f.schema).bind(table).bind(column).fetch_one(&f.pool).await.unwrap();
        assert!(known, "{table}.{column}");
        assert!(!KEPT.contains(table), "{table} is both deleted and kept");
        // Tables added after 0065 grant the app role DELETE in their own
        // migration.
        let later = [
            include_str!("../../migrations/0067_provider_connections.sql"),
            include_str!("../../migrations/0088_cloud_phones.sql"),
            include_str!("../../migrations/0091_drive.sql"),
            include_str!("../../migrations/0103_github_mentions.sql"),
            include_str!("../../migrations/0105_slack_cloud_zappers.sql"),
            include_str!("../../migrations/0106_slack_zapper_posts.sql"),
            include_str!("../../migrations/0110_discord_zappers.sql"),
        ];
        let target = format!("%I.{table}");
        let granted_by_migration = later.iter().flat_map(|sql| sql.lines()).any(|line| {
            line.split_once("GRANT SELECT,INSERT,UPDATE,DELETE ON TABLE ")
                .and_then(|(_, grant)| grant.split_once(" TO "))
                .is_some_and(|(tables, _)| tables.split(',').any(|name| name.trim() == target))
        });
        let workspace_installer = include_str!("../../../../infra/cloud/database.py");
        let granted_by_workspace_installer = table.starts_with("zuse_workspace_")
            && workspace_installer.contains(r"tablename LIKE 'zuse\\_workspace\\_%'");
        let slack_migration = include_str!("../../migrations/0104_slack_workspaces.sql");
        let granted_by_slack_migration = table.starts_with("zuse_rust_slack_")
            && slack_migration.contains("starts_with(tablename,'zuse_rust_slack_')")
            && slack_migration.contains("GRANT SELECT,INSERT,UPDATE,DELETE ON TABLE %I.%I");
        assert!(
            MIGRATION.contains(&format!("'{table}'"))
                || granted_by_workspace_installer
                || granted_by_slack_migration
                || granted_by_migration,
            "The schema installer must let the app role delete from {table}"
        );
    }
    f.close().await;
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn slack_access_is_removed_but_workspace_installations_stay() {
    let f = Fixture::new().await;
    f.run("INSERT INTO zuse_rust_slack_installs(team_id,team_name,bot_user_id,credentials,generation,scope_owner) VALUES
        ('personal','Personal','bot','sealed','generation','user-alice'),
        ('other','Other','bot','sealed','generation','user-bob'),
        ('shared','Shared','bot','sealed','generation','organization:team');
        INSERT INTO zuse_rust_slack_members(team_id,user_id,account_id,actor_id,settings,revision) VALUES
        ('personal','alice','user-alice','user-alice','{}','revision'),
        ('other','bob','user-bob','user-bob','{}','revision'),
        ('shared','alice','organization:team','user-alice','{}','revision'),
        ('shared','bob','organization:team','user-bob','{}','revision');
        INSERT INTO zuse_rust_slack_pending(pending_id,team_id,user_id,account_id,actor_id,payload,expires_at)
        SELECT team_id||user_id,team_id,user_id,account_id,actor_id,'sealed',1 FROM zuse_rust_slack_members;
        INSERT INTO zuse_rust_slack_threads(team_id,channel_id,thread_ts,account_id,actor_id,creation_request)
        SELECT team_id,'channel',user_id,account_id,actor_id,'sealed' FROM zuse_rust_slack_members;
        INSERT INTO zuse_rust_slack_links(link_id,account_id,actor_id,chat_key,team_id,channel_id,channel_name,thread_ts,created_at)
        SELECT team_id||user_id,account_id,actor_id,team_id||user_id,team_id,'channel','Channel',user_id,1 FROM zuse_rust_slack_members;
        INSERT INTO zuse_rust_slack_link_posts(link_id,message_id,created_at)
        SELECT link_id,'message',1 FROM zuse_rust_slack_links;
        INSERT INTO zuse_rust_slack_inbox(link_id,event_id,message_ts,payload,created_at)
        SELECT link_id,'event','timestamp','sealed',1 FROM zuse_rust_slack_links;").await;
    // Repeated cleanup removes personal credentials and the departing member's
    // access inside a workspace, while retaining that workspace's installation.
    for _ in 0..2 {
        f.deletions
            .revoke_access("user-alice", now())
            .await
            .unwrap();
    }
    assert_eq!(
        f.count("SELECT count(*) FROM zuse_rust_slack_installs WHERE scope_owner='user-alice'")
            .await,
        0
    );
    assert_eq!(f.count("SELECT count(*) FROM zuse_rust_slack_installs WHERE scope_owner IN ('user-bob','organization:team')").await, 2);
    for table in [
        "zuse_rust_slack_members",
        "zuse_rust_slack_pending",
        "zuse_rust_slack_threads",
        "zuse_rust_slack_links",
    ] {
        assert_eq!(
            f.count(&format!(
                "SELECT count(*) FROM {table} WHERE actor_id='user-alice'"
            ))
            .await,
            0,
            "{table}"
        );
        assert_eq!(
            f.count(&format!(
                "SELECT count(*) FROM {table} WHERE actor_id='user-bob'"
            ))
            .await,
            2,
            "{table}"
        );
    }
    for table in ["zuse_rust_slack_link_posts", "zuse_rust_slack_inbox"] {
        assert_eq!(
            f.count(&format!("SELECT count(*) FROM {table}")).await,
            2,
            "{table} follows its link"
        );
    }
    f.close().await;
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn rows_are_deleted_before_the_rows_they_reference() {
    let f = Fixture::new().await;
    let links: Vec<(String, String)> = sqlx::query_as("SELECT DISTINCT child.relname::text,parent.relname::text FROM pg_constraint k JOIN pg_class child ON child.oid=k.conrelid JOIN pg_class parent ON parent.oid=k.confrelid JOIN pg_namespace n ON n.oid=child.relnamespace WHERE k.contype='f' AND k.confdeltype IN ('a','r') AND n.nspname=$1 AND child.oid<>parent.oid")
        .bind(&f.schema).fetch_all(&f.pool).await.unwrap();
    let place = |table: &str| {
        // Deleted through its request, ahead of both lists.
        if table == "zuse_rust_project_preparation_keys" {
            return Some((0, 0));
        }
        let index = |list: &[(&str, &str)]| {
            (
                list.iter().position(|(t, _)| *t == table),
                list.iter().rposition(|(t, _)| *t == table),
            )
        };
        match (index(ACCESS), index(RECORDS)) {
            ((Some(first), Some(last)), _) => Some((first + 1, last + 1)),
            (_, (Some(first), Some(last))) => {
                Some((first + 1 + ACCESS.len(), last + 1 + ACCESS.len()))
            }
            _ => None,
        }
    };
    for (child, parent) in links {
        if let Some((first, _)) = place(&parent) {
            let (_, last) = place(&child).unwrap_or_else(|| panic!("{child} blocks {parent}"));
            assert!(last < first, "{child} must go before {parent}");
        }
    }
    f.close().await;
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_request_is_durable_repeatable_and_signs_the_person_out() {
    let f = Fixture::new().await;
    let (status, body) = f.delete("invalid").await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
    assert_eq!(
        f.count("SELECT count(*) FROM zuse_rust_account_deletions")
            .await,
        0
    );
    for _ in 0..2 {
        let (status, body) = f.delete("alice").await;
        assert_eq!(status, StatusCode::ACCEPTED, "{body}");
        assert_eq!(body, json!({"cleanupPending":true}));
    }
    assert_eq!(
        f.deletions.refused(now()).await.unwrap(),
        ["user-alice".to_owned()]
    );
    assert_eq!(
        f.people.verify("alice").await.unwrap_err().code,
        DELETED,
        "the person's sign-in stops working at once"
    );
    assert!(f.people.verify("bob").await.is_ok());
    // A team is never an account.
    assert!(
        f.deletions
            .request(&f.state, "organization:team", 1)
            .await
            .is_err()
    );
    f.close().await;
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn sole_owner_keeps_access_until_a_workspace_has_another_owner() {
    use crate::github::native::organizations::WorkosDirectory;
    use axum::{Json, Router, routing::get};

    let mut f = Fixture::new().await;
    let co_owner = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let roster = co_owner.clone();
    let directory = Router::new().route(
        "/user_management/organization_memberships",
        get(move || {
            let roster = roster.clone();
            async move {
                let role = if roster.load(std::sync::atomic::Ordering::SeqCst) {
                    "owner"
                } else {
                    "member"
                };
                let members = vec![
                    json!({"id":"alice-membership","user_id":"user-alice",
                        "organization_id":"team","status":"active","role":{"slug":"owner"}}),
                    json!({"id":"bob-membership","user_id":"user-bob",
                        "organization_id":"team","status":"active","role":{"slug":role}}),
                ];
                Json(json!({"data":members,"list_metadata":{"after":null}}))
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, directory).await.unwrap() });
    f.state.organizations_enabled = true;
    f.state.store.workspace_directory =
        Some(Arc::new(WorkosDirectory::fixture(origin.parse().unwrap())));

    let (status, impact) = f
        .account_request(Request::get("/v1/account"), "alice")
        .await;
    assert_eq!(status, StatusCode::OK, "{impact}");
    assert_eq!(impact["workspaces"][0]["id"], "team");
    assert_eq!(impact["workspaces"][0]["blocksDeletion"], true);
    let (_, teammate) = f.account_request(Request::get("/v1/account"), "bob").await;
    assert_eq!(teammate["workspaces"], json!([]));
    let (status, body) = f.delete("alice").await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert!(f.people.verify("alice").await.is_ok());
    assert_eq!(
        f.count("SELECT count(*) FROM zuse_workspace_member_changes")
            .await,
        0
    );

    co_owner.store(true, std::sync::atomic::Ordering::SeqCst);
    let (status, body) = f.delete("alice").await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    assert_eq!(f.people.verify("alice").await.unwrap_err().code, DELETED);
    assert_eq!(
        f.count("SELECT count(*) FROM zuse_workspace_member_changes WHERE target_user_id='user-alice' AND desired_role IS NULL AND state='pending'").await,
        1
    );
    f.pass(1).await;
    assert!(f.people.deleted.lock().unwrap().is_empty());
    server.abort();
    f.close().await;
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn deleting_the_only_members_account_queues_workspace_closure() {
    use crate::github::native::organizations::WorkosDirectory;
    use axum::{Json, Router, routing::get};

    let mut fixture = Fixture::new().await;
    let directory = Router::new().route(
        "/user_management/organization_memberships",
        get(|| async {
            Json(
                json!({"data":[{"id":"alice-membership","user_id":"user-alice",
                "organization_id":"team","status":"active","role":{"slug":"owner"}}],
                "list_metadata":{"after":null}}),
            )
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap())
        .parse()
        .unwrap();
    let server = tokio::spawn(async move { axum::serve(listener, directory).await.unwrap() });
    fixture.state.organizations_enabled = true;
    fixture.state.store.workspace_directory = Some(Arc::new(WorkosDirectory::fixture(origin)));

    let (status, impact) = fixture
        .account_request(Request::get("/v1/account"), "alice")
        .await;
    assert_eq!(status, StatusCode::OK, "{impact}");
    assert_eq!(impact["workspaces"][0]["id"], "team");
    assert_eq!(impact["workspaces"][0]["blocksDeletion"], false);
    assert_eq!(
        fixture
            .count("SELECT count(*) FROM zuse_workspace_deletions")
            .await,
        0
    );
    let (status, body) = fixture.delete("alice").await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    assert_eq!(
        fixture
            .text("SELECT state FROM zuse_workspace_deletions WHERE organization_id='team'")
            .await
            .as_deref(),
        Some("requested"),
    );
    assert!(
        !fixture
            .state
            .finish_account_workspace_departures("user-alice")
            .await
            .unwrap()
    );
    fixture
        .run("UPDATE zuse_workspace_deletions SET state='closed' WHERE organization_id='team'")
        .await;
    assert!(
        fixture
            .state
            .finish_account_workspace_departures("user-alice")
            .await
            .unwrap()
    );
    server.abort();
    fixture.close().await;
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn everything_goes_except_billing_and_other_people() {
    let f = Fixture::new().await;
    f.seed("alice").await;
    f.seed("bob").await;
    f.run("
INSERT INTO api_cloud_project_builds(build_id,project_id,account_id,provider,source_commit,template_version,configuration_digest,log_text,state,idempotency_key,next_action_at,created_at,updated_at) VALUES('b-alice','p-alice','user-alice','boxd','abc','1','x','private log','ready','k',1,1,1);
INSERT INTO api_cloud_workspaces(workspace_id,account_id,project_id,build_id,provider,chat_id,initial_session_id,branch,base_ref,state,desired_state,status_code,idempotency_key,request_config,next_action_at,created_at,updated_at,last_activity_at,managed_release_id) VALUES('ws-alice','user-alice','p-alice','b-alice','boxd','c','s','secret-branch','main','ready','ready','ready','k','{\"runtimeGeneration\":1,\"gatewayEpoch\":1,\"runtimeRpcProtocol\":\"PROTOCOL\"}',1,1,1,1,NULL);
INSERT INTO zuse_rust_control_owners VALUES('workspace','ws-alice','rust',1,1);
INSERT INTO api_cloud_billing_usage(entry_id,period_id,account_id,resource_kind,resource_id,provider,started_at,ended_at,vcpu_count,memory_mib,provider_cost_micros,status,created_at) VALUES('u','period','user-alice','workspace','ws-alice','boxd',1,2,1,1,1,'closed',1);
".replace("PROTOCOL", zuse_protocol::cloud_gateway::RUST_RPC).as_str()).await;
    f.run("INSERT INTO zuse_rust_update_attempts(workspace_id,component,update_id,target_sha256,state,progress_at,deadline_at,created_at) VALUES('ws-alice','runtime','attempt',repeat('a',64),'in-flight',1,1000,1); INSERT INTO zuse_rust_update_swaps VALUES('ws-alice','swap',1000); INSERT INTO zuse_rust_computers(workspace_id,generation,desired_presence,desired_reason,due_at,created_at,updated_at) VALUES('ws-alice',1,'asleep','idle',1,1,1); INSERT INTO zuse_rust_computer_steps VALUES('ws-alice','step',1,1,'sleep','idle',NULL,1,2)").await;
    f.people
        .unavailable
        .store(true, std::sync::atomic::Ordering::SeqCst);
    f.delete("alice").await;

    // The sign-in provider is down: everything else still happens.
    f.pass(0).await;
    assert_eq!(
        f.text("SELECT last_error_code FROM zuse_rust_account_deletions")
            .await
            .as_deref(),
        Some("workos_auth_unavailable")
    );
    assert_eq!(
        f.text("SELECT waiting_on FROM zuse_rust_account_deletions")
            .await
            .as_deref(),
        Some("sign-in,cloud-computers,images,drive,settling")
    );
    assert_eq!(
        f.count("SELECT count(*) FROM api_devices WHERE account_id='user-alice'")
            .await,
        0
    );
    assert_eq!(
        f.text("SELECT desired_state FROM api_cloud_workspaces WHERE workspace_id='ws-alice'")
            .await
            .as_deref(),
        Some("deleted"),
        "the computer's own deletion is under way"
    );
    assert_eq!(f.count("SELECT count(*) FROM zuse_rust_jobs WHERE kind='workspace-delete' AND resource_id='ws-alice'").await, 1);

    // It comes back, but the computer isn't gone yet.
    f.people
        .unavailable
        .store(false, std::sync::atomic::Ordering::SeqCst);
    f.pass(SETTLE_MS + i64::from(zuse_protocol::cloud_assets::LINK_EXPIRES_SECS) * 1000 + 1000)
        .await;
    f.pass(SETTLE_MS + i64::from(zuse_protocol::cloud_assets::LINK_EXPIRES_SECS) * 1000 + 1000)
        .await;
    assert_eq!(
        *f.people.deleted.lock().unwrap(),
        ["user-alice"],
        "a step done at another company is not repeated"
    );
    assert_eq!(
        f.text("SELECT waiting_on FROM zuse_rust_account_deletions")
            .await
            .as_deref(),
        Some("cloud-computers,images,drive")
    );
    assert_eq!(
        f.count("SELECT count(*) FROM zuse_rust_account_deletions WHERE completed_at IS NULL")
            .await,
        1
    );

    f.run("UPDATE api_cloud_workspaces SET state='deleted'")
        .await;
    f.expire_drive_grants().await;
    f.pass(SETTLE_MS + i64::from(zuse_protocol::cloud_assets::LINK_EXPIRES_SECS) * 1000 + 1000)
        .await;
    assert_eq!(
        f.count("SELECT count(*) FROM zuse_rust_account_deletions WHERE completed_at IS NOT NULL AND waiting_on IS NULL").await,
        1
    );
    for (table, column) in ACCESS.iter().chain(RECORDS) {
        assert_eq!(
            f.count(&format!(
                "SELECT count(*) FROM {table} WHERE {column}='user-alice'"
            ))
            .await,
            0,
            "{table}"
        );
    }
    assert_eq!(
        f.text("SELECT concat_ws('|',repository_identity,repository_url,display_name,default_branch,cloud_environment::text,idempotency_key) FROM api_cloud_projects WHERE account_id='user-alice'").await.as_deref(),
        Some("deleted:p-alice||||{}|deleted:p-alice")
    );
    assert_eq!(
        f.count("SELECT count(*) FROM api_cloud_project_builds WHERE log_text IS NULL AND source_commit IS NULL").await,
        1
    );
    assert_eq!(
        f.count("SELECT count(*) FROM api_cloud_billing_usage WHERE account_id='user-alice'")
            .await,
        1,
        "what was billed stays on record"
    );
    assert_eq!(
        f.count("SELECT count(*) FROM api_cloud_workspaces WHERE workspace_id='ws-alice'")
            .await,
        1,
        "the billing tombstone stays"
    );
    assert_eq!(
        f.count("SELECT count(*) FROM zuse_rust_update_attempts WHERE workspace_id='ws-alice'")
            .await,
        0,
        "attempt history is explicitly erased"
    );
    assert_eq!(
        f.count("SELECT count(*) FROM zuse_rust_update_swaps WHERE workspace_id='ws-alice'")
            .await,
        0,
        "swap fences are explicitly erased"
    );
    for table in ["zuse_rust_computers", "zuse_rust_computer_steps"] {
        assert_eq!(
            f.count(&format!(
                "SELECT count(*) FROM {table} WHERE workspace_id='ws-alice'"
            ))
            .await,
            0,
            "{table} is explicitly erased"
        );
    }
    // Nobody else is touched.
    for sql in [
        "SELECT count(*) FROM api_devices WHERE account_id='user-bob'",
        "SELECT count(*) FROM zuse_rust_github_users WHERE actor_id='user-bob'",
        "SELECT count(*) FROM api_cloud_projects WHERE account_id='user-bob' AND included AND display_name='bob private'",
    ] {
        assert_eq!(f.count(sql).await, 1, "{sql}");
    }
    assert!(!f.deletions.run_once(&f.state, now()).await.unwrap());
    f.close().await;
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_paying_account_keeps_its_sign_in_until_the_subscription_ends() {
    let f = Fixture::new().await;
    f.run("INSERT INTO api_stripe_customers(account_id,customer_id,created_at) VALUES('user-alice','cus_alice',1)").await;
    f.delete("alice").await;
    f.expire_drive_grants().await;
    f.pass(SETTLE_MS + i64::from(zuse_protocol::cloud_assets::LINK_EXPIRES_SECS) * 1000 + 1000)
        .await;
    assert_eq!(
        f.text("SELECT waiting_on FROM zuse_rust_account_deletions")
            .await
            .as_deref(),
        Some("subscription,sign-in")
    );
    assert_eq!(
        f.text("SELECT last_error_code FROM zuse_rust_account_deletions")
            .await
            .as_deref(),
        Some("billing_provider_unavailable")
    );
    assert!(f.people.deleted.lock().unwrap().is_empty());
    assert_eq!(f.transcript_objects.purged.lock().unwrap().len(), 1);
    f.pass(SETTLE_MS).await;
    assert_eq!(f.transcript_objects.purged.lock().unwrap().len(), 1);
    f.close().await;
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn drive_parts_and_intern_records_go_without_removing_other_workspaces() {
    let f = Fixture::new().await;
    f.seed("alice").await;
    f.seed("bob").await;
    f.run(r#"
INSERT INTO api_cloud_project_builds(build_id,project_id,account_id,provider,template_version,configuration_digest,state,idempotency_key,next_action_at,created_at,updated_at)
VALUES ('build-alice','p-alice','user-alice','boxd','1','x','ready','alice-build',1,1,1), ('build-bob','p-bob','user-bob','boxd','1','x','ready','bob-build',1,1,1);
INSERT INTO api_cloud_workspaces(workspace_id,account_id,project_id,build_id,provider,chat_id,initial_session_id,branch,base_ref,state,desired_state,status_code,idempotency_key,next_action_at,created_at,updated_at,last_activity_at)
VALUES ('alice-parent','user-alice','p-alice','build-alice','boxd','alice-chat','s1','main','main','deleted','deleted','deleted','parent',1,1,1,1),
       ('alice-child','user-alice','p-alice','build-alice','boxd','alice-thread','s2','workers/alice','main','deleted','deleted','deleted','child',1,1,1,1),
       ('bob-parent','user-bob','p-bob','build-bob','boxd','bob-chat','s3','main','main','ready','ready','ready','parent',1,1,1,1),
       ('bob-child','user-bob','p-bob','build-bob','boxd','bob-thread','s4','workers/bob','main','ready','ready','ready','child',1,1,1,1);
INSERT INTO zuse_drive_items(owner_id,item_id,name,kind,created_by,sharing,current_version,created_at,updated_at)
VALUES ('user-alice','file','zapper.txt','file','user-alice','{}',1,1,1),
       ('organization:team','file','shared.txt','file','user-alice','{}',1,1,1);
INSERT INTO zuse_drive_versions VALUES
 ('user-alice','file',1,'committed',1,'digest','sealed','user-alice',1),
 ('organization:team','file',1,'shared',1,'digest','sealed','user-alice',1);
INSERT INTO zuse_drive_uploads(owner_id,upload_id,object_id,item_id,name,size_bytes,sealed_key,created_by,expires_at)
VALUES ('user-alice','upload','pending','pending-file','pending.txt',1,'sealed','user-alice',86400000);
INSERT INTO zuse_rust_zapper_snapshots VALUES ('alice-parent','zapper','sealed',1), ('bob-parent','zapper','sealed',1);
INSERT INTO zuse_rust_zapper_drive_roots VALUES ('alice-parent','zapper','file'), ('bob-parent','zapper','file');
INSERT INTO zuse_rust_zapper_drive_writes VALUES ('alice-parent','command','{}',1), ('bob-parent','command','{}',1);
INSERT INTO zuse_rust_zapper_threads VALUES
 ('alice-child','alice-parent','alice-chat','zapper','alice-thread','worker',1),
 ('bob-child','bob-parent','bob-chat','zapper','bob-thread','worker',1);
INSERT INTO zuse_rust_zapper_thread_reports(child_workspace,command_id,state,created_at,due_at)
VALUES ('alice-child','command','queued',1,1), ('bob-child','command','queued',1,1);
"#).await;
    let drive = f.state.runtime.as_ref().unwrap().drive().unwrap();
    let prefix = drive.scope_prefix("user-alice");
    let shared_prefix = drive.scope_prefix("organization:team");
    let pending = format!("{prefix}objects/pending/0.part");
    let committed = format!("{prefix}objects/committed/0.part");
    let shared = format!("{shared_prefix}objects/shared/0.part");
    f.transcript_objects.keys.lock().unwrap().extend([
        (pending, vec![1]),
        (committed, vec![2]),
        (shared.clone(), vec![3]),
    ]);
    assert_eq!(f.delete("alice").await.0, StatusCode::ACCEPTED);
    let refused = drive
        .start_upload(
            &personal("user-alice"),
            zuse_protocol::drive::StartUpload {
                upload_id: "retry".into(),
                parent_id: None,
                item_id: None,
                name: "new.txt".into(),
                size_bytes: 1,
                expected_version: None,
            },
            now(),
        )
        .await
        .err()
        .expect("a deleted account cannot get another signed link");
    assert_eq!(refused.code, DELETED);

    f.pass(SETTLE_MS).await;
    assert!(f.transcript_objects.purged.lock().unwrap().is_empty());
    assert_eq!(
        f.text("SELECT waiting_on FROM zuse_rust_account_deletions")
            .await
            .as_deref(),
        Some("drive")
    );

    let expired =
        i64::from(zuse_protocol::cloud_assets::LINK_EXPIRES_SECS) * 1000 + SETTLE_MS + 5_000;
    f.expire_drive_grants().await;
    f.pass(expired).await;
    assert_eq!(f.count("SELECT count(*) FROM zuse_drive_uploads").await, 0);
    assert_eq!(
        f.count("SELECT count(*) FROM zuse_drive_versions WHERE owner_id='user-alice'")
            .await,
        1
    );
    assert_eq!(
        f.count("SELECT count(*) FROM zuse_rust_account_deletions WHERE completed_at IS NULL")
            .await,
        1
    );
    f.pass(expired).await;

    assert_eq!(
        *f.transcript_objects.purged.lock().unwrap(),
        [prefix.clone(), prefix]
    );
    assert_eq!(
        f.transcript_objects
            .keys
            .lock()
            .unwrap()
            .keys()
            .cloned()
            .collect::<Vec<_>>(),
        [shared]
    );
    assert_eq!(f.count("SELECT count(*) FROM zuse_drive_uploads").await, 0);
    assert_eq!(
        f.count("SELECT count(*) FROM zuse_drive_versions WHERE owner_id='user-alice'")
            .await,
        0
    );
    assert_eq!(
        f.count("SELECT count(*) FROM zuse_drive_items WHERE owner_id='organization:team'")
            .await,
        1
    );
    for table in [
        "zuse_rust_zapper_snapshots",
        "zuse_rust_zapper_drive_roots",
        "zuse_rust_zapper_drive_writes",
    ] {
        assert_eq!(
            f.text(&format!("SELECT workspace_id FROM {table}"))
                .await
                .as_deref(),
            Some("bob-parent")
        );
    }
    for table in [
        "zuse_rust_zapper_threads",
        "zuse_rust_zapper_thread_reports",
    ] {
        assert_eq!(
            f.text(&format!("SELECT child_workspace FROM {table}"))
                .await
                .as_deref(),
            Some("bob-child")
        );
    }
    assert_eq!(
        f.count("SELECT count(*) FROM api_cloud_workspaces WHERE account_id='user-alice'")
            .await,
        2
    );
    assert_eq!(
        f.count("SELECT count(*) FROM zuse_rust_account_deletions WHERE completed_at IS NOT NULL")
            .await,
        1
    );
    f.close().await;
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn phone_records_and_credentials_stay_until_stop_and_billing_finish() {
    let f = Fixture::new().await;
    f.run(r#"
INSERT INTO zuse_cloud_phone_settings(owner_id,sealed_key,key_hint,updated_at)
VALUES ('user-alice','sealed','hint',1), ('organization:team','shared','hint',1);
INSERT INTO zuse_cloud_phones(phone_id,owner_id,actor_id,chat_id,platform,model,os_version,billing,state,created_at,ended_at,deadline_at)
VALUES ('alice','user-alice','user-alice','chat-alice','ios','fixture','1','credits','stopping',1,2,5),
       ('team','organization:team','user-alice','chat-team','ios','fixture','1','credits','running',1,NULL,5);
"#).await;
    assert_eq!(f.delete("alice").await.0, StatusCode::ACCEPTED);
    f.expire_drive_grants().await;
    f.pass(SETTLE_MS).await;
    assert_eq!(
        f.text("SELECT waiting_on FROM zuse_rust_account_deletions")
            .await
            .as_deref(),
        Some("cloud-phones")
    );
    assert_eq!(
        f.count("SELECT count(*) FROM zuse_cloud_phone_settings")
            .await,
        2
    );
    f.run("UPDATE zuse_cloud_phones SET state='stopped' WHERE phone_id='alice'")
        .await;
    f.pass(SETTLE_MS).await;
    assert_eq!(f.count("SELECT count(*) FROM zuse_cloud_phones").await, 2);
    f.run("UPDATE zuse_cloud_phones SET settled_at=3 WHERE phone_id='alice'")
        .await;
    f.pass(SETTLE_MS).await;
    assert_eq!(
        f.text("SELECT owner_id FROM zuse_cloud_phones")
            .await
            .as_deref(),
        Some("organization:team")
    );
    assert_eq!(
        f.text("SELECT owner_id FROM zuse_cloud_phone_settings")
            .await
            .as_deref(),
        Some("organization:team")
    );
    f.close().await;
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn publications_are_revoked_immediately_and_purged_after_upload_grants_expire() {
    let f = Fixture::new().await;
    let publication = uuid::Uuid::new_v4().to_string();
    let bob = uuid::Uuid::new_v4().to_string();
    let team = uuid::Uuid::new_v4().to_string();
    for (id, owner) in [
        (&publication, "user-alice"),
        (&bob, "user-bob"),
        (&team, "organization:team"),
    ] {
        sqlx::query("INSERT INTO zuse_rust_publications(publication_id,owner_id,workspace_id,source_policy,name,hostname,access_audience,access_team_domain,recipients,visibility,state,active_version_id,created_at,updated_at) VALUES($1,$2,'retired-workspace','{}','Report',$3,'audience','https://team.cloudflareaccess.com','[\"user-alice\"]','private','active',$1,1,1)").bind(id).bind(owner).bind(format!("p-{id}.publish.example")).execute(&f.pool).await.unwrap();
        sqlx::query("INSERT INTO zuse_rust_publication_versions(version_id,publication_id,request_id,fingerprint,manifest,size_bytes,base_revision,state,created_at) VALUES($1,$1,$1,'digest',$2,5,1,'committed',1)").bind(id).bind(json!([{"path":"report.pdf","sha256":"a".repeat(64),"size":5,"contentType":"application/pdf"}])).execute(&f.pool).await.unwrap();
        sqlx::query("INSERT INTO zuse_rust_publication_audit(publication_id,request_id,action,fingerprint,actor_id,revision,result,created_at) VALUES($1,$1,'commit','digest',$2,1,'{}',1)").bind(id).bind(owner).execute(&f.pool).await.unwrap();
        f.publication_objects.keys.lock().unwrap().insert(
            format!("publications/{id}/versions/{id}/0"),
            b"bytes".to_vec(),
        );
    }
    sqlx::query("UPDATE zuse_rust_publications SET visibility='public' WHERE publication_id=$1")
        .bind(&publication)
        .execute(&f.pool)
        .await
        .unwrap();
    let runtime = f.state.runtime.as_ref().unwrap();
    let host = format!("p-{publication}.publish.example");
    assert_eq!(
        runtime
            .publication_resolve(&host, "/", false)
            .await
            .unwrap()["visibility"],
        "public"
    );
    let authorize = || {
        Request::builder()
            .method("POST")
            .uri("/v1/cloud/publications/authorize")
            .header(
                "authorization",
                "Bearer service-token-000000000000000000000000000",
            )
            .header("content-type", "application/json")
            .body(Body::from(
                json!({"publicationId":bob,"actorId":"user-alice"}).to_string(),
            ))
            .unwrap()
    };
    assert_eq!(
        crate::routes::router(f.state.clone(), vec![])
            .oneshot(authorize())
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
    let requested = now();
    let deadline = requested + i64::from(zuse_protocol::cloud_assets::LINK_EXPIRES_SECS) * 1000;
    let expiry = format!(
        "SELECT upload_expires_at FROM zuse_rust_publications WHERE publication_id='{publication}'"
    );
    for at in [requested, requested + 5000] {
        f.deletions
            .request(&f.state, "user-alice", at)
            .await
            .unwrap();
        assert_eq!(
            f.count(&expiry).await,
            deadline,
            "retry does not extend upload-grant settlement forever"
        );
    }
    assert!(
        runtime
            .publication_resolve(&host, "/", false)
            .await
            .is_err()
    );
    assert_eq!(
        crate::routes::router(f.state.clone(), vec![])
            .oneshot(authorize())
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN,
        "a recipient's old Access JWT does not survive their deletion request"
    );
    // Recreate the effect of a transaction admitted before account deletion.
    sqlx::query("UPDATE zuse_rust_publications SET state='active' WHERE publication_id=$1")
        .bind(&publication)
        .execute(&f.pool)
        .await
        .unwrap();
    assert_eq!(
        runtime
            .publication_resolve(&host, "/", false)
            .await
            .unwrap_err()
            .code,
        DELETED
    );
    assert_eq!(
        runtime
            .publication_authorize(&publication, "user-bob")
            .await
            .unwrap_err()
            .code,
        DELETED
    );
    assert_eq!(
        runtime
            .publication_change(
                &personal("user-alice"),
                &publication,
                zuse_protocol::publications::MutationRequest {
                    request_id: uuid::Uuid::new_v4().to_string(),
                    expected_revision: 2
                },
                crate::runtime::publications::Change::Activate {
                    version_id: publication.clone()
                }
            )
            .await
            .unwrap_err()
            .code,
        DELETED
    );
    assert!(
        !f.deletions
            .remove_publications(&f.state, "user-alice", deadline - 1)
            .await
            .unwrap()
    );
    assert!(f.publication_objects.purged.lock().unwrap().is_empty());
    // A previously issued conditional PUT can finish during its remaining lease.
    f.publication_objects.keys.lock().unwrap().insert(
        format!("publications/{publication}/versions/{publication}/1"),
        b"late upload".to_vec(),
    );
    let settled = deadline + SETTLE_MS;
    assert!(
        !f.deletions
            .remove_publications(&f.state, "user-alice", settled - 1)
            .await
            .unwrap()
    );
    assert!(
        !f.deletions
            .remove_publications(&f.state, "user-alice", settled)
            .await
            .unwrap(),
        "the first purge only deletes a bounded page"
    );
    assert!(
        f.deletions
            .remove_publications(&f.state, "user-alice", settled)
            .await
            .unwrap(),
        "a subsequent empty listing proves completion"
    );
    assert_eq!(
        f.count("SELECT count(*) FROM zuse_rust_publications WHERE owner_id='user-alice'")
            .await,
        0
    );
    assert_eq!(
        f.count(&format!("SELECT (SELECT count(*) FROM zuse_rust_publication_versions WHERE publication_id='{publication}')+(SELECT count(*) FROM zuse_rust_publication_audit WHERE publication_id='{publication}')")).await,
        0
    );
    assert_eq!(
        f.publication_objects.keys.lock().unwrap().len(),
        2,
        "another person and the organization retain their bytes"
    );
    assert!(
        f.publication_objects
            .purged
            .lock()
            .unwrap()
            .iter()
            .all(|prefix| prefix == &format!("publications/{publication}/"))
    );
    f.expire_drive_grants().await;
    assert!(
        f.deletions
            .remove_drive(&f.state, "user-alice")
            .await
            .unwrap()
    );
    f.deletions.finish("user-alice", settled).await.unwrap();
    assert_eq!(
        f.count("SELECT count(*) FROM zuse_rust_account_deletions WHERE completed_at IS NOT NULL")
            .await,
        1
    );
    f.close().await;
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn account_deletion_waits_for_drive_grants_and_preserves_other_scopes() {
    let f = Fixture::new().await;
    assert_eq!(
        f.deletions
            .require_drive_cleanup(None)
            .await
            .unwrap_err()
            .code,
        "drive_storage_unconfigured"
    );
    f.deletions
        .require_drive_cleanup(f.state.runtime.as_deref())
        .await
        .unwrap();
    sqlx::raw_sql(include_str!("../../migrations/0091_drive.sql"))
        .execute(&f.pool)
        .await
        .unwrap();
    let t = now();
    for owner in ["user-alice", "user-bob", "organization:team"] {
        sqlx::query("INSERT INTO zuse_drive_items(owner_id,item_id,name,kind,created_by,sharing,created_at,updated_at) VALUES($1,'folder','Private','folder','user-alice','{}',0,0)")
            .bind(owner).execute(&f.pool).await.unwrap();
    }
    sqlx::query("INSERT INTO zuse_drive_uploads(owner_id,upload_id,object_id,item_id,name,size_bytes,sealed_key,created_by,expires_at) VALUES('user-alice','upload','object','file','File',1,'key','user-alice',$1)")
        .bind(t).execute(&f.pool).await.unwrap();
    let master = MasterKey::parse(&URL_SAFE_NO_PAD.encode([72; 32])).unwrap();
    let prefix = |owner: &str| format!("drive/{}/", &master.digest_api("drive-scope", owner)[..32]);
    for owner in ["user-alice", "user-bob", "organization:team"] {
        f.transcript_objects
            .keys
            .lock()
            .unwrap()
            .insert(format!("{}objects/part", prefix(owner)), vec![1]);
    }
    let requested = t - i64::from(zuse_protocol::cloud_assets::LINK_EXPIRES_SECS) * 1000;
    sqlx::query("INSERT INTO zuse_rust_account_deletions(account_id,requested_at,next_attempt_at) VALUES('user-alice',$1,$1)")
        .bind(requested).execute(&f.pool).await.unwrap();
    assert!(
        !f.deletions
            .remove_drive(&f.state, "user-alice")
            .await
            .unwrap()
    );
    assert!(f.transcript_objects.purged.lock().unwrap().is_empty());
    f.expire_drive_grants().await;
    assert!(
        !f.deletions
            .remove_drive(&f.state, "user-alice")
            .await
            .unwrap()
    );
    assert_eq!(
        f.count("SELECT count(*) FROM zuse_drive_items WHERE owner_id='user-alice'")
            .await,
        1
    );
    assert!(
        f.deletions
            .remove_drive(&f.state, "user-alice")
            .await
            .unwrap()
    );
    assert!(
        f.transcript_objects
            .keys
            .lock()
            .unwrap()
            .keys()
            .all(|key| !key.starts_with(&prefix("user-alice")))
    );
    for owner in ["user-bob", "organization:team"] {
        assert!(
            f.transcript_objects
                .keys
                .lock()
                .unwrap()
                .contains_key(&format!("{}objects/part", prefix(owner)))
        );
    }

    assert_eq!(
        f.count("SELECT count(*) FROM zuse_drive_items WHERE owner_id='user-alice'")
            .await,
        0
    );
    assert_eq!(
        f.count("SELECT count(*) FROM zuse_drive_uploads WHERE owner_id='user-alice'")
            .await,
        0
    );
    assert_eq!(f.count("SELECT count(*) FROM zuse_drive_items WHERE owner_id IN ('user-bob','organization:team')").await,2);
    f.close().await;
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn expired_or_removed_staging_cannot_start_another_part() {
    let f = Fixture::new().await;
    let drive = f.state.runtime.as_ref().unwrap().drive().unwrap();
    let alice = personal("user-alice");
    let upload = drive
        .start_upload(
            &alice,
            zuse_protocol::drive::StartUpload {
                upload_id: "staged".into(),
                name: "file".into(),
                parent_id: None,
                item_id: None,
                size_bytes: 1,
                expected_version: None,
            },
            now(),
        )
        .await
        .unwrap();
    for sql in [
        "UPDATE zuse_drive_uploads SET expires_at=0",
        "DELETE FROM zuse_drive_uploads",
    ] {
        f.run(sql).await;
        assert_eq!(
            drive
                .put_upload_bytes(&alice, &upload, b"x")
                .await
                .unwrap_err()
                .code,
            "drive_upload_not_pending"
        );
    }
    assert!(f.transcript_objects.keys.lock().unwrap().is_empty());
    f.close().await;
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn deletion_revokes_the_next_staged_part_and_purges_the_one_in_flight() {
    let f = Fixture::new().await;
    let drive = f.state.runtime.as_ref().unwrap().drive().unwrap();
    let alice = personal("user-alice");
    let bytes = vec![1; zuse_protocol::cloud_assets::PART_BYTES + 1];
    let upload = drive
        .start_upload(
            &alice,
            zuse_protocol::drive::StartUpload {
                upload_id: "staged".into(),
                name: "file".into(),
                parent_id: None,
                item_id: None,
                size_bytes: bytes.len(),
                expected_version: None,
            },
            now(),
        )
        .await
        .unwrap();
    let (started, writing) = tokio::sync::oneshot::channel();
    let (resume, pause) = tokio::sync::oneshot::channel();
    *f.transcript_objects.pause_put.lock().unwrap() = Some(PausedPut {
        started,
        resume: pause,
    });
    let mut writing_parts = Box::pin(drive.put_upload_bytes(&alice, &upload, &bytes));
    tokio::select! {
        result = &mut writing_parts => panic!("part writer exited before first PUT: {result:?}"),
        result = writing => result.unwrap(),
    }
    assert_eq!(f.delete("alice").await.0, StatusCode::ACCEPTED);
    resume.send(()).unwrap();
    assert_eq!(writing_parts.await.unwrap_err().code, DELETED);
    assert_eq!(f.transcript_objects.keys.lock().unwrap().len(), 1);
    assert!(
        !f.deletions
            .remove_drive(&f.state, "user-alice")
            .await
            .unwrap()
    );
    f.expire_drive_grants().await;
    assert!(
        !f.deletions
            .remove_drive(&f.state, "user-alice")
            .await
            .unwrap()
    );
    assert!(
        f.deletions
            .remove_drive(&f.state, "user-alice")
            .await
            .unwrap()
    );
    assert!(f.transcript_objects.keys.lock().unwrap().is_empty());
    f.close().await;
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn drive_cleanup_purges_the_account_prefix_even_after_upload_rows_are_gone() {
    let f = Fixture::new().await;
    let t = now();
    sqlx::query("INSERT INTO zuse_rust_account_deletions(account_id,requested_at,next_attempt_at) VALUES('user-alice',$1,$1)")
        .bind(t).execute(&f.pool).await.unwrap();
    f.run("UPDATE zuse_rust_account_deletions SET drive_cleanup_after=NULL")
        .await;
    let master = MasterKey::parse(&URL_SAFE_NO_PAD.encode([72; 32])).unwrap();
    let prefix = format!(
        "drive/{}/",
        &master.digest_api("drive-scope", "user-alice")[..32]
    );
    assert!(
        !f.deletions
            .remove_drive(&f.state, "user-alice")
            .await
            .unwrap()
    );
    assert!(f.transcript_objects.purged.lock().unwrap().is_empty());
    assert_eq!(f.count("SELECT count(*) FROM zuse_rust_account_deletions WHERE drive_cleanup_after > EXTRACT(EPOCH FROM clock_timestamp())*1000").await, 1);
    // A part can finish after the upload sweep removed its row. The account
    // tombstone still delays final cleanup and the prefix is always inspected.
    f.transcript_objects
        .keys
        .lock()
        .unwrap()
        .insert(format!("{prefix}objects/late"), vec![1]);
    f.expire_drive_grants().await;
    assert!(
        !f.deletions
            .remove_drive(&f.state, "user-alice")
            .await
            .unwrap()
    );
    let error = sqlx::query(
        "UPDATE zuse_rust_account_deletions SET completed_at=1 WHERE account_id='user-alice'",
    )
    .execute(&f.pool)
    .await
    .unwrap_err();
    assert_eq!(
        error.as_database_error().unwrap().message(),
        "drive_cleanup_pending"
    );
    assert!(
        f.deletions
            .remove_drive(&f.state, "user-alice")
            .await
            .unwrap()
    );
    assert!(f.transcript_objects.keys.lock().unwrap().is_empty());
    f.deletions.finish("user-alice", t).await.unwrap();
    f.close().await;
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn account_tombstone_drains_admitted_drive_writes_and_fences_old_api_processes() {
    let f = Fixture::new().await;
    let master = MasterKey::parse(&URL_SAFE_NO_PAD.encode([72; 32])).unwrap();
    let drive = crate::drive::Drive::new(&f.pool, &master, &*f.transcript_objects);
    let alice = personal("user-drive-fence");
    let mut admitted = f.pool.begin().await.unwrap();
    drive
        .create_folder_tx(
            &mut admitted,
            &alice,
            zuse_protocol::drive::NewFolder {
                parent_id: None,
                name: "admitted".into(),
            },
            1,
        )
        .await
        .unwrap();
    let mut deleting = f.pool.begin().await.unwrap();
    let try_lock = || {
        sqlx::query_scalar::<_, bool>(
            "SELECT pg_try_advisory_xact_lock(hashtextextended($1,65001))",
        )
        .bind(&alice.owner_id)
    };
    assert!(!try_lock().fetch_one(&mut *deleting).await.unwrap());
    admitted.commit().await.unwrap();
    assert!(try_lock().fetch_one(&mut *deleting).await.unwrap());
    sqlx::query("INSERT INTO zuse_rust_account_deletions(account_id,requested_at,next_attempt_at) VALUES($1,1,1)")
            .bind(&alice.owner_id)
            .execute(&mut *deleting)
            .await
            .unwrap();
    deleting.commit().await.unwrap();
    assert_eq!(
        drive
            .create_folder(
                &alice,
                zuse_protocol::drive::NewFolder {
                    parent_id: None,
                    name: "late".into()
                },
                2
            )
            .await
            .unwrap_err()
            .code,
        DELETED
    );
    assert_eq!(
        drive
            .start_upload(
                &alice,
                zuse_protocol::drive::StartUpload {
                    upload_id: "late".into(),
                    parent_id: None,
                    item_id: None,
                    name: "late".into(),
                    size_bytes: 1,
                    expected_version: None
                },
                2
            )
            .await
            .map(|_| ())
            .unwrap_err()
            .code,
        DELETED
    );
    // This raw SQL stands in for an old API build without the new Rust guard.
    for statement in [
        "INSERT INTO zuse_drive_items(owner_id,item_id,name,kind,created_by,sharing,created_at,updated_at) VALUES($1,'old-process','late','folder',$1,'{}',0,0)",
        "INSERT INTO zuse_drive_uploads(owner_id,upload_id,object_id,item_id,name,size_bytes,sealed_key,created_by,expires_at) VALUES($1,'old-process','object','item','late',1,'key',$1,100)",
    ] {
        let error = sqlx::query(statement)
            .bind(&alice.owner_id)
            .execute(&f.pool)
            .await
            .unwrap_err();
        assert_eq!(error.as_database_error().unwrap().message(), DELETED);
    }
    sqlx::query("INSERT INTO zuse_drive_items(owner_id,item_id,name,kind,created_by,sharing,created_at,updated_at) VALUES('organization:team','kept','kept','folder',$1,'{}',0,0)").bind(&alice.owner_id).execute(&f.pool).await.unwrap();
    f.close().await;
}
