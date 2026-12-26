use super::*;
use crate::auth::{Identity, Principal};
use crate::github::native::organizations::WorkosDirectory;
use async_trait::async_trait;
use axum::{
    Json, Router,
    extract::{Path, Query, State},
    http::StatusCode,
    routing::get,
};
use std::collections::HashMap;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};

#[test]
fn flag_is_off_unless_explicitly_on() {
    assert!(!enabled_from(None));
    assert!(!enabled_from(Some("")));
    assert!(!enabled_from(Some("0")));
    assert!(!enabled_from(Some("yes")));
    assert!(enabled_from(Some("1")));
    assert!(enabled_from(Some(" true ")));
}

#[test]
fn legacy_owners_rewrite_to_the_organization_and_back() {
    assert_eq!(
        rewrite_owner("user_1", "user_1", "org_1").as_deref(),
        Some("organization:org_1")
    );
    assert_eq!(
        rewrite_owner("personal:user_1", "user_1", "org_1").as_deref(),
        Some("organization:org_1")
    );
    for other in [
        "user_2",
        "personal:user_2",
        "organization:org_1",
        "personal:",
        "",
    ] {
        assert_eq!(rewrite_owner(other, "user_1", "org_1"), None, "{other:?}");
    }
    assert_eq!(rewrite_owner("", "", "org_1"), None);
    assert_eq!(
        restore_owner("organization:org_1", Form::Account, "user_1", "org_1").as_deref(),
        Some("user_1")
    );
    assert_eq!(
        restore_owner("organization:org_1", Form::Tenant, "user_1", "org_1").as_deref(),
        Some("personal:user_1")
    );
    assert_eq!(
        restore_owner("organization:org_2", Form::Account, "user_1", "org_1"),
        None
    );
    for column in OWNER_COLUMNS {
        let legacy = column.form.legacy("user_1");
        let moved = rewrite_owner(&legacy, "user_1", "org_1").unwrap();
        assert_eq!(
            restore_owner(&moved, column.form, "user_1", "org_1"),
            Some(legacy)
        );
    }
}

#[test]
fn owner_column_list_is_unique_valid_and_names_real_columns() {
    let mut seen = std::collections::BTreeSet::new();
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("migrations");
    let schema: String = std::fs::read_dir(&root)
        .unwrap()
        .map(|entry| std::fs::read_to_string(entry.unwrap().path()).unwrap())
        .collect::<Vec<_>>()
        .join("\n");
    for column in OWNER_COLUMNS {
        assert!(
            seen.insert((column.table, column.column)),
            "{} listed twice",
            key(column)
        );
        identifier(column.table).unwrap();
        identifier(column.column).unwrap();
        assert!(
            schema.contains(column.table),
            "{} is not created by any migration",
            column.table
        );
        assert!(
            schema.contains(column.column),
            "{} is not a column",
            key(column)
        );
        assert_eq!(
            column.form == Form::Tenant,
            column.table.starts_with("zuse_plugin_"),
            "only plugin tenants spell the owner personal:<account>: {}",
            key(column)
        );
    }
}

/// Every owner column the account deletion knows about has a treatment, so
/// a new owner table can't be left behind silently.
#[test]
fn every_account_owned_table_has_a_treatment() {
    for (table, column) in crate::account_deletion::ACCESS
        .iter()
        .chain(crate::account_deletion::RECORDS)
    {
        if !matches!(*column, "account_id" | "owner_id") {
            continue;
        }
        assert!(
            OWNER_COLUMNS
                .iter()
                .any(|c| c.table == *table && c.column == *column),
            "{table}.{column} has no personal migration treatment"
        );
    }
    // The cutover's explicit host tables are all listed as moved by it.
    for table in crate::billing::native::CUTOVER_ACCOUNT_TABLES
        .split("table_name IN (")
        .nth(1)
        .unwrap()
        .split(')')
        .next()
        .unwrap()
        .split(',')
        .map(|t| t.trim_matches('\''))
    {
        if table == "api_cloud_usage_outbox" {
            continue; // has no account_id column; the cutover skips it too
        }
        assert!(
            OWNER_COLUMNS
                .iter()
                .any(|c| c.table == table && c.treatment == Cutover),
            "{table} is moved by the billing cutover"
        );
    }
}

#[test]
fn ordinary_workspace_creation_cannot_claim_the_migration_organization() {
    assert_eq!(
        crate::routes::workspace_members::organization_external_id("alice", REQUEST_KEY),
        crate::routes::workspace_members::organization_external_id("alice", "personal-migration")
    );
    assert_ne!(
        crate::routes::workspace_members::organization_external_id("alice", REQUEST_KEY),
        crate::routes::workspace_members::organization_external_id("bob", REQUEST_KEY)
    );
}

// ---- Postgres-backed tests (explicit isolated localhost PostgreSQL) ----

struct FixtureIdentity;
#[async_trait]
impl Identity for FixtureIdentity {
    async fn verify(&self, token: &str) -> Result<Principal, ApiError> {
        Ok(Principal {
            account_id: token.into(),
        })
    }
    async fn membership(&self, _: &str, _: &str) -> Result<Membership, ApiError> {
        Err(ApiError::forbidden("organization_access_denied"))
    }
}

/// A fake WorkOS directory that records organization creates.
#[derive(Clone, Default)]
pub(crate) struct Directory {
    orgs: Arc<Mutex<Vec<Value>>>,
    members: Arc<Mutex<Vec<Value>>>,
    pub creates: Arc<AtomicUsize>,
}
impl Directory {
    fn router(&self) -> Router {
        Router::new()
            .route(
                "/organizations/external_id/{external}",
                get(
                    |State(d): State<Directory>, Path(external): Path<String>| async move {
                        let orgs = d.orgs.lock().unwrap();
                        match orgs.iter().find(|o| o["external_id"] == external) {
                            Some(org) => Ok(Json(org.clone())),
                            None => Err(StatusCode::NOT_FOUND),
                        }
                    },
                ),
            )
            .route(
                "/organizations",
                axum::routing::post(|State(d): State<Directory>, Json(body): Json<Value>| async move {
                    // Slow enough that a concurrent caller would race here.
                    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                    let n = d.creates.fetch_add(1, Ordering::SeqCst) + 1;
                    let org = json!({"id":format!("org-{n}"),"name":body["name"],"external_id":body["external_id"]});
                    d.orgs.lock().unwrap().push(org.clone());
                    Json(org)
                }),
            )
            .route(
                "/user_management/organization_memberships",
                get(
                    |State(d): State<Directory>, Query(q): Query<HashMap<String, String>>| async move {
                        let rows: Vec<Value> = d
                            .members
                            .lock()
                            .unwrap()
                            .iter()
                            .filter(|m| {
                                q.get("organization_id")
                                    .is_none_or(|o| m["organization_id"] == o.as_str())
                                    && q.get("user_id").is_none_or(|u| m["user_id"] == u.as_str())
                            })
                            .cloned()
                            .collect();
                        Json(json!({"data":rows,"list_metadata":{"after":null}}))
                    },
                )
                .post(|State(d): State<Directory>, Json(body): Json<Value>| async move {
                    let mut members = d.members.lock().unwrap();
                    let row = json!({"id":format!("om-{}",members.len()+1),"user_id":body["user_id"],"organization_id":body["organization_id"],"status":"active","role":{"slug":body["role_slug"]}});
                    members.push(row.clone());
                    Json(row)
                }),
            )
            .with_state(self.clone())
    }
}

pub(crate) struct Fixture {
    pub admin: PgPool,
    pub pool: PgPool,
    pub url: String,
    schema: String,
    pub directory: Directory,
    pub state: AppState,
    server: tokio::task::JoinHandle<()>,
}
impl Fixture {
    pub(crate) async fn finish(self) {
        self.server.abort();
        self.pool.close().await;
        sqlx::raw_sql(&format!("DROP SCHEMA {} CASCADE", self.schema))
            .execute(&self.admin)
            .await
            .unwrap();
        self.admin.close().await;
    }
}
/// Every migration in bootstrap order, then the optional ones, as
/// `infra/cloud/database.py` installs them.
pub(crate) fn all_migrations() -> Vec<String> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let plan = std::fs::read_to_string(root.join("../../infra/cloud/database.py")).unwrap();
    let names = |marker: &str| -> Vec<String> {
        let start = plan.find(marker).unwrap() + marker.len();
        let end = start + plan[start..].find(")\n").unwrap();
        plan[start..end]
            .split('"')
            .skip(1)
            .step_by(2)
            .map(str::to_owned)
            .collect()
    };
    names("\nFILES = (")
        .into_iter()
        .chain(names("\nOPTIONAL_FILES = ("))
        // The plugin service installs its own tables.
        .chain([
            "0009_plugins.sql".into(),
            "0084_workspace_plugin_sharing.sql".into(),
        ])
        .map(|name| std::fs::read_to_string(root.join("migrations").join(name)).unwrap())
        .collect()
}
pub(crate) async fn fixture(prefix: &str, migrations: &[String]) -> Fixture {
    let url = std::env::var("ZUSE_CLOUD_TEST_DATABASE_URL").unwrap();
    assert!(matches!(
        reqwest::Url::parse(&url).unwrap().host_str(),
        Some("localhost" | "127.0.0.1")
    ));
    let admin = PgPool::connect(&url).await.unwrap();
    let schema = format!("{prefix}_{}", uuid::Uuid::new_v4().simple());
    sqlx::raw_sql(&format!("CREATE SCHEMA {schema}"))
        .execute(&admin)
        .await
        .unwrap();
    let mut scoped = reqwest::Url::parse(&url).unwrap();
    scoped
        .query_pairs_mut()
        .append_pair("options", &format!("-csearch_path={schema}"));
    let pool = PgPool::connect(scoped.as_str()).await.unwrap();
    for sql in migrations {
        sqlx::raw_sql(sql).execute(&pool).await.unwrap();
    }
    for (table, sql) in [
        (
            "zuse_workspace_provisioning",
            include_str!("../../migrations/0072_workspace_memberships.sql"),
        ),
        ("zuse_personal_workspace_migrations", MIGRATION),
    ] {
        let present: bool = sqlx::query_scalar("SELECT to_regclass($1) IS NOT NULL")
            .bind(table)
            .fetch_one(&pool)
            .await
            .unwrap();
        if !present {
            sqlx::raw_sql(sql).execute(&pool).await.unwrap();
        }
    }
    let directory = Directory::default();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin =
        reqwest::Url::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
    let app = directory.router();
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let mut store = crate::store::Store::from_pool(pool.clone());
    store.workspace_directory = Some(Arc::new(WorkosDirectory::fixture(origin)));
    let state = AppState {
        store,
        identity: Arc::new(FixtureIdentity),
        organizations_enabled: true,
        runtime: None,
        gateway: Arc::new(crate::gateway::Hub::default()),
    };
    Fixture {
        admin,
        pool,
        url: scoped.to_string(),
        schema,
        directory,
        state,
        server,
    }
}
pub(crate) fn actor(account: &str) -> Access {
    Access {
        actor: Principal {
            account_id: account.into(),
        },
        scope: Scope::Personal,
        owner_id: account.into(),
        membership: None,
    }
}
pub(crate) fn request(dry_run: bool) -> Request<'static> {
    Request {
        name: "Alice's workspace",
        idempotency_key: "personal-migration-alice",
        dry_run,
    }
}

/// Insert one row owned by `owner` into `table`, filling every other required
/// column. Constraints are dropped first: this schema is a throwaway copy.
async fn seed(pool: &PgPool, table: &str, column: &str, owner: &str) {
    let constraints: Vec<String> = sqlx::query_scalar(
        "SELECT conname::text FROM pg_constraint WHERE conrelid=to_regclass($1) AND contype IN ('c','f')",
    )
    .bind(table)
    .fetch_all(pool)
    .await
    .unwrap();
    for name in constraints {
        sqlx::raw_sql(&format!("ALTER TABLE {table} DROP CONSTRAINT \"{name}\""))
            .execute(pool)
            .await
            .unwrap();
    }
    let columns: Vec<(String, String, bool)> = sqlx::query_as(
        "SELECT column_name::text,udt_name::text,(is_nullable='NO' AND column_default IS NULL AND is_identity='NO' AND is_generated='NEVER') FROM information_schema.columns WHERE table_schema=current_schema() AND table_name=$1 ORDER BY ordinal_position",
    )
    .bind(table)
    .fetch_all(pool)
    .await
    .unwrap();
    let mut names = vec![];
    let mut values = vec![];
    for (name, kind, required) in columns {
        if name != column && !required {
            continue;
        }
        let value = if name == column {
            format!("'{owner}'")
        } else if kind.starts_with('_') {
            "'{}'".into()
        } else {
            match kind.as_str() {
                "text" | "varchar" | "bpchar" => format!("'{table}-{name}-{owner}'"),
                "int2" | "int4" | "int8" | "numeric" | "float4" | "float8" => "1".into(),
                "bool" => "false".into(),
                "json" | "jsonb" => "'{}'".into(),
                "bytea" => "'\\x00'".into(),
                "uuid" => "'00000000-0000-0000-0000-000000000001'".into(),
                "timestamptz" | "timestamp" | "date" => "now()".into(),
                "inet" => "'127.0.0.1'".into(),
                "tid" => "'(0,1)'".into(),
                other => panic!("{table}.{name}: no seed value for {other}"),
            }
        };
        names.push(format!("\"{name}\""));
        values.push(format!("{value}::{kind}"));
    }
    sqlx::raw_sql(&format!(
        "INSERT INTO {table}({}) VALUES({})",
        names.join(","),
        values.join(",")
    ))
    .execute(pool)
    .await
    .unwrap_or_else(|e| panic!("seed {table}: {e}"));
}
async fn rows(pool: &PgPool, column: &OwnerColumn, owner: &str) -> i64 {
    sqlx::query_scalar(&format!(
        "SELECT count(*) FROM {} WHERE {}=$1",
        column.table, column.column
    ))
    .bind(owner)
    .fetch_one(pool)
    .await
    .unwrap()
}
async fn table_present(pool: &PgPool, column: &OwnerColumn) -> bool {
    sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM information_schema.columns WHERE table_schema=current_schema() AND table_name=$1 AND column_name=$2)")
        .bind(column.table)
        .bind(column.column)
        .fetch_one(pool)
        .await
        .unwrap()
}
/// Account event tables gain rows from change triggers as other rows move,
/// so their counts are not the seeded ones.
fn trigger_fed(column: &OwnerColumn) -> bool {
    column.table.starts_with("zuse_rust_account_event")
}
/// The columns a self-serve move handles without another service (plain
/// keys, plugin connections, and everything that stays) that this schema has.
/// Tables outside the standalone bootstrap (Slack links) are skipped there too.
async fn seeded(pool: &PgPool) -> Vec<&'static OwnerColumn> {
    let mut present = vec![];
    for column in OWNER_COLUMNS
        .iter()
        .filter(|c| matches!(c.treatment, Rekey | Stays(_)) || c.table == "zuse_plugin_connections")
    {
        if table_present(pool, column).await {
            present.push(column);
        }
    }
    assert!(
        present.len() > 45,
        "most listed tables exist: {}",
        present.len()
    );
    present
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn concurrent_calls_make_one_organization_and_move_every_listed_table() {
    let fixture = fixture("personal_migration", &all_migrations()).await;
    let pool = &fixture.pool;
    let seeded = seeded(pool).await;
    for column in seeded.iter().copied() {
        seed(
            pool,
            column.table,
            column.column,
            &column.form.legacy("alice"),
        )
        .await;
    }
    // Another account's rows never move.
    seed(pool, "cloud_machine_setup_proposals", "owner_id", "bob").await;
    for (account, owns) in [("alice", true), ("bob", true), ("nobody", false)] {
        assert_eq!(
            has_legacy_data(pool, account).await.unwrap(),
            owns,
            "{account}"
        );
    }
    let access = actor("alice");
    let (first, second) = tokio::join!(
        migrate(&fixture.state, &access, request(false)),
        migrate(
            &fixture.state,
            &access,
            Request {
                idempotency_key: "another-client-key",
                ..request(false)
            }
        ),
    );
    let (first, second) = (first.unwrap(), second.unwrap());
    assert_eq!(fixture.directory.creates.load(Ordering::SeqCst), 1);
    assert_eq!(first["workspace"]["id"], "org-1");
    assert_eq!(second["workspace"]["id"], "org-1");
    assert_eq!(first["workspace"]["membershipId"], "om-1");
    assert_eq!(second["workspace"]["membershipId"], "om-1");
    assert_ne!(first["duplicate"], second["duplicate"]);
    let fresh = if first["duplicate"] == false {
        &first
    } else {
        &second
    };
    assert_eq!(fresh["migrated"], true);

    let workspace = workspace_owner("org-1");
    for column in seeded.iter().copied().filter(|c| !trigger_fed(c)) {
        let legacy = column.form.legacy("alice");
        match column.treatment {
            Stays(_) => {
                assert_eq!(
                    rows(pool, column, &legacy).await,
                    1,
                    "{} stays",
                    key(column)
                );
                assert_eq!(rows(pool, column, &workspace).await, 0, "{}", key(column));
            }
            _ => {
                assert_eq!(
                    rows(pool, column, &legacy).await,
                    0,
                    "{} moved",
                    key(column)
                );
                assert_eq!(rows(pool, column, &workspace).await, 1, "{}", key(column));
                assert_eq!(fresh["counts"][key(column)], 1, "{} counted", key(column));
            }
        }
    }
    let bob: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM cloud_machine_setup_proposals WHERE owner_id='bob'",
    )
    .fetch_one(pool)
    .await
    .unwrap();
    assert_eq!(bob, 1);
    // The plugin sign-in stays sealed under the tenant that made it.
    let credential: Option<String> =
        sqlx::query_scalar("SELECT credential_tenant FROM zuse_plugin_connections")
            .fetch_one(pool)
            .await
            .unwrap();
    assert_eq!(credential.as_deref(), Some("personal:alice"));
    // Registered, so the workspace is listed and addressable.
    assert!(
        fixture
            .state
            .store
            .registered_workspace_organization("org-1")
            .await
            .unwrap()
    );
    let (records, provisioned): (i64, i64) = sqlx::query_as("SELECT (SELECT count(*) FROM zuse_personal_workspace_migrations WHERE account_id='alice' AND organization_id='org-1' AND state='migrated'),(SELECT count(*) FROM zuse_workspace_provisioning WHERE actor_id='alice')")
        .fetch_one(pool)
        .await
        .unwrap();
    assert_eq!((records, provisioned), (1, 1));
    // A later call is a no-op that returns the same workspace.
    let again = migrate(&fixture.state, &access, request(false))
        .await
        .unwrap();
    assert_eq!(again["workspace"]["id"], "org-1");
    assert_eq!(again["duplicate"], true);
    assert_eq!(fixture.directory.creates.load(Ordering::SeqCst), 1);
    // What stayed or was only written down is no reason to list the old space.
    assert!(!has_legacy_data(pool, "alice").await.unwrap());
    // Plugins spell their owner another way.
    seed(
        pool,
        "zuse_plugin_connections",
        "tenant_id",
        "personal:carol",
    )
    .await;
    assert!(has_legacy_data(pool, "carol").await.unwrap());
    fixture.finish().await;
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn dry_run_changes_nothing_and_blockers_stop_before_an_organization_exists() {
    let fixture = fixture("personal_migration_dry", &all_migrations()).await;
    let pool = &fixture.pool;
    seed(pool, "cloud_machine_versions", "owner_id", "alice").await;
    seed(pool, "cloud_agent_connections", "owner_id", "alice").await;
    let access = actor("alice");
    let report = migrate(&fixture.state, &access, request(true))
        .await
        .unwrap();
    assert_eq!(report["dryRun"], true);
    assert_eq!(report["migrated"], false);
    assert_eq!(report["counts"]["cloud_machine_versions.owner_id"], 1);
    assert_eq!(report["kept"]["cloud_agent_connections.owner_id"], 1);
    assert_eq!(report["blockers"], json!([]));
    assert_eq!(report["billingCutover"], false);
    let unchanged: i64 =
        sqlx::query_scalar("SELECT count(*) FROM cloud_machine_versions WHERE owner_id='alice'")
            .fetch_one(pool)
            .await
            .unwrap();
    assert_eq!(unchanged, 1);
    let records: i64 =
        sqlx::query_scalar("SELECT count(*) FROM zuse_personal_workspace_migrations")
            .fetch_one(pool)
            .await
            .unwrap();
    assert_eq!(records, 0);

    // Owner-bound ciphertext this move cannot reseal blocks it, before any
    // organization is created.
    seed(
        pool,
        "zuse_rust_provider_connections",
        "account_id",
        "alice",
    )
    .await;
    let report = migrate(&fixture.state, &access, request(true))
        .await
        .unwrap();
    assert_eq!(
        report["blockers"][0]["code"],
        "personal_migration_reseal_required"
    );
    assert_eq!(report["retryable"], false);
    let error = migrate(&fixture.state, &access, request(false))
        .await
        .unwrap_err();
    assert_eq!(error.code, "personal_migration_blocked");

    // A running cloud computer is a retryable refusal, and is never stopped.
    seed(pool, "api_cloud_workspaces", "account_id", "alice").await;
    sqlx::query("UPDATE api_cloud_workspaces SET state='running'")
        .execute(pool)
        .await
        .unwrap();
    let error = migrate(&fixture.state, &access, request(false))
        .await
        .unwrap_err();
    assert_eq!(error.code, "personal_migration_computers_running");
    let state: String = sqlx::query_scalar("SELECT state FROM api_cloud_workspaces")
        .fetch_one(pool)
        .await
        .unwrap();
    assert_eq!(state, "running");
    assert_eq!(fixture.directory.creates.load(Ordering::SeqCst), 0);
    let moved: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM cloud_machine_versions WHERE owner_id LIKE 'organization:%'",
    )
    .fetch_one(pool)
    .await
    .unwrap();
    assert_eq!(moved, 0);
    fixture.finish().await;
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn reverse_restores_every_moved_row_and_stops_further_moves() {
    let fixture = fixture("personal_migration_reverse", &all_migrations()).await;
    let pool = &fixture.pool;
    let seeded = seeded(pool).await;
    for column in seeded.iter().copied() {
        seed(
            pool,
            column.table,
            column.column,
            &column.form.legacy("alice"),
        )
        .await;
    }
    let access = actor("alice");
    migrate(&fixture.state, &access, request(false))
        .await
        .unwrap();
    let preview = reverse(pool, None, "alice", "rollback rehearsal", false)
        .await
        .unwrap();
    assert_eq!(preview["preview"], true);
    assert_eq!(preview["counts"]["cloud_machine_versions.owner_id"], 1);
    let still: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM cloud_machine_versions WHERE owner_id='organization:org-1'",
    )
    .fetch_one(pool)
    .await
    .unwrap();
    assert_eq!(still, 1, "a preview changes nothing");

    let result = reverse(pool, None, "alice", "rollback rehearsal", true)
        .await
        .unwrap();
    assert_eq!(result["reversed"], true);
    let workspace = workspace_owner("org-1");
    for column in seeded.iter().copied().filter(|c| !trigger_fed(c)) {
        assert_eq!(
            rows(pool, column, &column.form.legacy("alice")).await,
            1,
            "{} restored",
            key(column)
        );
        assert_eq!(rows(pool, column, &workspace).await, 0, "{}", key(column));
    }
    assert!(
        !fixture
            .state
            .store
            .registered_workspace_organization("org-1")
            .await
            .unwrap()
    );
    let state: String = sqlx::query_scalar(
        "SELECT state FROM zuse_personal_workspace_migrations WHERE account_id='alice'",
    )
    .fetch_one(pool)
    .await
    .unwrap();
    assert_eq!(state, "reversed");
    // The client is told to stop asking.
    let error = migrate(&fixture.state, &access, request(false))
        .await
        .unwrap_err();
    assert_eq!(error.code, "personal_migration_reversed");
    assert!(reverse(pool, None, "alice", "again", true).await.is_err());
    fixture.finish().await;
}
