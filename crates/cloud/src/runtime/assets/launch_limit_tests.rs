//! A new chat's first message runs on the runtime its computer's base boots:
//! twenty files only once every provider's newest base boots a runtime that
//! takes them.
use super::*;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use zuse_protocol::cloud_task_commands::MESSAGE_ATTACHMENTS_CAPABILITY;

fn control(pool: PgPool) -> RuntimeControl {
    let signing = ed25519_dalek::SigningKey::from_bytes(&[71; 32]);
    let jwk = json!({"kty":"OKP","crv":"Ed25519","d":B64.encode([71;32]),"x":B64.encode(signing.verifying_key().as_bytes())});
    RuntimeControl::from_pool(
        pool,
        crate::crypto::MasterKey::parse(&B64.encode([72; 32])).unwrap(),
        crate::tickets::TicketSigner::from_jwk(&jwk.to_string(), "https://api.example.test")
            .unwrap(),
    )
}

async fn base(pool: &PgPool, provider: &str, release: &str, runtime: &str, at: i64) {
    sqlx::query("INSERT INTO cloud_managed_bases(provider,release_id,state,runtime_manifest,created_at) VALUES($1,$2,'verified',$3,$4)")
        .bind(provider)
        .bind(release)
        .bind(json!({"manifest":{"commandAdmission":{"runtimeSha256":runtime}}}))
        .bind(at)
        .execute(pool)
        .await
        .unwrap();
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn new_chats_take_twenty_files_once_every_newest_base_runtime_does() {
    let url = std::env::var("ZUSE_CLOUD_TEST_DATABASE_URL").unwrap();
    assert!(matches!(
        reqwest::Url::parse(&url).unwrap().host_str(),
        Some("127.0.0.1" | "localhost" | "::1")
    ));
    let admin = PgPool::connect(&url).await.unwrap();
    let schema = format!("launch_limit_{}", uuid::Uuid::new_v4().simple());
    sqlx::query(&format!("CREATE SCHEMA {schema}"))
        .execute(&admin)
        .await
        .unwrap();
    let scope = schema.clone();
    let pool = sqlx::postgres::PgPoolOptions::new()
        .max_connections(2)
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
    let control = control(pool.clone());
    // A server whose tables predate managed bases: eight.
    assert_eq!(control.launch_attachment_limit().await.unwrap(), 8);
    sqlx::raw_sql("CREATE TABLE cloud_managed_bases(provider text,release_id text,state text,runtime_manifest jsonb,created_at bigint); CREATE TABLE zuse_rust_runtime_releases(sha256 text PRIMARY KEY,bootstrap_capabilities jsonb)")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO zuse_rust_runtime_releases VALUES('old','[\"rust-direct-uploads-v1\"]'),('new',$1)")
        .bind(json!(["rust-direct-uploads-v1", MESSAGE_ATTACHMENTS_CAPABILITY]))
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        control.launch_attachment_limit().await.unwrap(),
        8,
        "no bases"
    );
    base(&pool, "boxd", "base-1", "old", 1).await;
    assert_eq!(control.launch_attachment_limit().await.unwrap(), 8);
    let mut conn = pool.acquire().await.unwrap();
    assert!(
        !control
            .runtime_takes_many_files(&mut conn, "old")
            .await
            .unwrap()
    );
    assert!(
        control
            .runtime_takes_many_files(&mut conn, "new")
            .await
            .unwrap()
    );
    assert!(
        !control
            .runtime_takes_many_files(&mut conn, "unregistered")
            .await
            .unwrap()
    );
    assert!(
        !control
            .runtime_takes_many_files(&mut conn, "")
            .await
            .unwrap()
    );
    drop(conn);
    // The newest base boots the new runtime: twenty.
    base(&pool, "boxd", "base-2", "new", 2).await;
    assert_eq!(control.launch_attachment_limit().await.unwrap(), 20);
    // Another provider still on an old runtime keeps it at eight.
    base(&pool, "e2b", "base-1", "old", 3).await;
    assert_eq!(control.launch_attachment_limit().await.unwrap(), 8);
    base(&pool, "e2b", "base-2", "new", 4).await;
    assert_eq!(control.launch_attachment_limit().await.unwrap(), 20);
    pool.close().await;
    sqlx::query(&format!("DROP SCHEMA {schema} CASCADE"))
        .execute(&admin)
        .await
        .unwrap();
}
