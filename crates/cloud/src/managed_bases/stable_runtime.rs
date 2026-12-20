//! Base follows runtime (ROLL-10, `internal-docs/base-follows-runtime.md`):
//! a runtime becomes stable only once a verified managed base boots it.
//!
//! On 2026-12-15 and 2026-12-19 a runtime went stable while the newest base
//! still booted an older one. Every new computer ran its first turn on the
//! old runtime and swapped in place only afterwards, so the fix never reached
//! that turn (on 12-19 the first Intern answer was refused).
use super::tests::release;
use super::*;
use crate::runtime_releases::{self as registry, ReleaseState};

const RUNTIME: &str = "1111111111111111111111111111111111111111111111111111111111111111";
const OTHER: &str = "2222222222222222222222222222222222222222222222222222222222222222";

fn base(id: &str, runtime: &str) -> ManagedBaseRelease {
    let mut value = json!(release());
    value["releaseId"] = json!(id);
    value["manifest"]["buildId"] = json!(id);
    // A base that boots a known runtime is one certified for server-admitted
    // commands: the receipt needs its admission version and the managed
    // GitHub CLI beside it, or the release does not validate.
    value["manifest"]["rustCommandAdmissionVersion"] = json!(2);
    value["manifest"]["githubCli"] = json!({"version":"gh version 2.80.0","sha256":"a".repeat(64),"wrapperSha256":"b".repeat(64),"loginShellResolvedManaged":true});
    value["manifest"]["rustGithubCliVersion"] = json!(1);
    value["manifest"]["commandAdmission"] = json!({"version":1,"runtimeSha256":runtime,"commandAdmissionVersion":2,"runtimeRpcProtocol":"zuse-rpc-v1","storageFormat":zuse_protocol::cloud::RUST_RUNTIME_STORAGE_FORMAT,"sessionCommandVersion":1,"executionProgressVersion":1});
    serde_json::from_value(value).unwrap()
}

async fn state(pool: &PgPool, sha: &str) -> String {
    sqlx::query_scalar("SELECT state FROM zuse_rust_runtime_releases WHERE sha256=$1")
        .bind(sha)
        .fetch_one(pool)
        .await
        .unwrap()
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_runtime_becomes_stable_only_once_a_verified_base_boots_it() {
    let url = std::env::var("ZUSE_CLOUD_TEST_DATABASE_URL").expect("isolated PostgreSQL required");
    assert!(matches!(
        reqwest::Url::parse(&url).unwrap().host_str(),
        Some("127.0.0.1" | "localhost" | "::1")
    ));
    let admin = PgPool::connect(&url).await.unwrap();
    let _staging = crate::STAGING_SCHEMA_LOCK.lock().await;
    crate::reset_staging_test_schema(&admin).await;
    let pool = sqlx::postgres::PgPoolOptions::new()
        .max_connections(2)
        .after_connect(|connection, _| {
            Box::pin(async move {
                sqlx::query("SET search_path=zuse_staging")
                    .execute(connection)
                    .await?;
                Ok(())
            })
        })
        .connect(&url)
        .await
        .unwrap();
    for migration in [
        include_str!("../../migrations/0000_application.sql"),
        include_str!("../../migrations/0001_control_plane.sql"),
        include_str!("../../migrations/0002_gateway_leases.sql"),
        include_str!("../../migrations/0003_command_mailbox.sql"),
        include_str!("../../migrations/0004_allocations.sql"),
        include_str!("../../migrations/0005_lifecycle.sql"),
        include_str!("../../migrations/0006_recovery.sql"),
        include_str!("../../migrations/0007_images.sql"),
        include_str!("../../migrations/0007_restore.sql"),
        include_str!("../../migrations/0008_delete.sql"),
        include_str!("../../migrations/0008_launch_assets.sql"),
        include_str!("../../migrations/0009_computers.sql"),
        include_str!("../../migrations/0089_member_agent_connections.sql"),
        include_str!("../../migrations/0010_managed_bases.sql"),
        include_str!("../../migrations/0034_runtime_releases.sql"),
        include_str!("../../migrations/0102_runtime_canary.sql"),
    ] {
        sqlx::raw_sql(migration).execute(&pool).await.unwrap();
    }
    let key = ed25519_dalek::SigningKey::from_bytes(&[71; 32]);
    let verifying = key.verifying_key();
    let now = 1_000;
    let file = registry::signed_test_file(&key, RUNTIME, "1.1.0");

    // Registering straight into stable is refused while no base boots it,
    // and nothing is written.
    assert_eq!(
        file.register(&pool, &verifying, ReleaseState::Stable, now)
            .await
            .unwrap_err()
            .code,
        registry::STABLE_REQUIRES_BASE
    );
    let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM zuse_rust_runtime_releases")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(rows, 0);

    // Staging and canary need no base: they are how a runtime is tried.
    file.register(&pool, &verifying, ReleaseState::Staging, now)
        .await
        .unwrap();
    registry::set_state(&pool, RUNTIME, ReleaseState::Canary, now)
        .await
        .unwrap();

    // A verified base that boots another runtime does not count.
    base("zuse-base-other", OTHER)
        .register(&pool, now)
        .await
        .unwrap();
    assert_eq!(
        registry::set_state(&pool, RUNTIME, ReleaseState::Stable, now)
            .await
            .unwrap_err()
            .code,
        registry::STABLE_REQUIRES_BASE
    );
    // Nor does one that boots it but is not verified.
    let baking = base("zuse-base-baking", RUNTIME);
    baking.register(&pool, now + 1).await.unwrap();
    sqlx::query("UPDATE cloud_managed_bases SET state='preparing' WHERE release_id=$1")
        .bind(&baking.release_id)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        registry::set_state(&pool, RUNTIME, ReleaseState::Stable, now)
            .await
            .unwrap_err()
            .code,
        registry::STABLE_REQUIRES_BASE
    );
    assert_eq!(state(&pool, RUNTIME).await, "canary");

    // Once the base that boots it is verified, the runtime becomes stable,
    // by either path, and re-registering it stays idempotent.
    sqlx::query("UPDATE cloud_managed_bases SET state='verified' WHERE release_id=$1")
        .bind(&baking.release_id)
        .execute(&pool)
        .await
        .unwrap();
    registry::set_state(&pool, RUNTIME, ReleaseState::Stable, now + 2)
        .await
        .unwrap();
    assert_eq!(state(&pool, RUNTIME).await, "stable");
    file.register(&pool, &verifying, ReleaseState::Stable, now + 3)
        .await
        .unwrap();

    // Rolling back is never held: retire the base first, then the runtime.
    sqlx::query("UPDATE cloud_managed_bases SET state='retired' WHERE release_id=$1")
        .bind(&baking.release_id)
        .execute(&pool)
        .await
        .unwrap();
    registry::set_state(&pool, RUNTIME, ReleaseState::Retired, now + 4)
        .await
        .unwrap();
    // A retired runtime whose base is gone cannot come back to stable.
    assert_eq!(
        registry::set_state(&pool, RUNTIME, ReleaseState::Stable, now + 5)
            .await
            .unwrap_err()
            .code,
        registry::STABLE_REQUIRES_BASE
    );
    assert_eq!(
        registry::set_state(&pool, OTHER, ReleaseState::Stable, now)
            .await
            .unwrap_err()
            .code,
        "runtime_release_not_found"
    );
}
