//! Isolated PostgreSQL regression for receipts of uploads that never ended.
use super::*;
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};

#[derive(Default)]
struct Folder {
    looks: AtomicUsize,
    filled: AtomicBool,
}
#[async_trait::async_trait]
impl crate::objects::Objects for Folder {
    fn supports_purge(&self) -> bool {
        true
    }
    async fn get(&self, _: &str) -> Result<Option<Vec<u8>>, ApiError> {
        unreachable!()
    }
    async fn put(&self, _: &str, _: &[u8]) -> Result<(), ApiError> {
        unreachable!()
    }
    async fn purge_prefix(&self, prefix: &str) -> Result<bool, ApiError> {
        assert_eq!(prefix, "workspaces/gone/", "a kept chat is never purged");
        self.looks.fetch_add(1, Ordering::SeqCst);
        // What was there is deleted by this look and gone at the next.
        Ok(!self.filled.swap(false, Ordering::SeqCst))
    }
}

/// Every hour, as the worker does.
async fn hours(control: &RuntimeControl, from: i64, to: i64) {
    for hour in from..to {
        let now = hour * 3_600_000;
        while control.reconcile_object_write_once(now).await.unwrap() {}
    }
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn an_upload_receipt_is_looked_at_for_a_day_and_then_forgotten() {
    let url = std::env::var("ZUSE_CLOUD_TEST_DATABASE_URL").expect("isolated PostgreSQL required");
    assert!(matches!(
        reqwest::Url::parse(&url).unwrap().host_str(),
        Some("localhost" | "127.0.0.1" | "::1")
    ));
    let admin = PgPool::connect(&url).await.unwrap();
    let schema = format!("object_writes_{}", uuid::Uuid::new_v4().simple());
    sqlx::query(&format!("CREATE SCHEMA {schema}"))
        .execute(&admin)
        .await
        .unwrap();
    let search = schema.clone();
    let pool = sqlx::postgres::PgPoolOptions::new()
        .max_connections(2)
        .after_connect(move |c, _| {
            let search = search.clone();
            Box::pin(async move {
                sqlx::query(&format!("SET search_path={search}"))
                    .execute(c)
                    .await?;
                Ok(())
            })
        })
        .connect(&url)
        .await
        .unwrap();
    // The receipts as the migration makes them, beside two chats.
    let migration = include_str!("../../../migrations/0026_task_command_admission.sql");
    let table = &migration[migration
        .find("CREATE TABLE IF NOT EXISTS zuse_rust_object_write_intents")
        .unwrap()..];
    let table = &table[..table.find(";").unwrap()];
    sqlx::raw_sql(table).execute(&pool).await.unwrap();
    sqlx::raw_sql("CREATE TABLE api_cloud_workspaces(workspace_id text PRIMARY KEY,state text NOT NULL,desired_state text NOT NULL);INSERT INTO api_cloud_workspaces VALUES('kept','paused','paused'),('gone','deleted','deleted');INSERT INTO zuse_rust_object_write_intents(intent_id,workspace_id,account_id,object_key,purpose,generation,destruction_fence,created_at,next_reconcile_at) SELECT w||i,w,'owner','workspaces/'||w||'/part'||i,'tool',1,0,0,60000 FROM unnest(ARRAY['kept','gone']) w,generate_series(1,2) i").execute(&pool).await.unwrap();
    let folder = Arc::new(Folder::default());
    let signing = ed25519_dalek::SigningKey::from_bytes(&[71; 32]);
    let jwk = json!({"kty":"OKP","crv":"Ed25519","d":B64.encode([71; 32]),"x":B64.encode(signing.verifying_key().as_bytes())});
    let control = RuntimeControl::from_pool(
        pool.clone(),
        crate::crypto::MasterKey::parse(&B64.encode([72; 32])).unwrap(),
        crate::tickets::TicketSigner::from_jwk(&jwk.to_string(), "https://api.example.test")
            .unwrap(),
    )
    .with_transcript_objects(folder.clone());
    let left = || async {
        sqlx::query_scalar::<_, String>(
            "SELECT intent_id FROM zuse_rust_object_write_intents ORDER BY 1",
        )
        .fetch_all(&pool)
        .await
        .unwrap()
    };

    hours(&control, 1, 24).await;
    assert_eq!(left().await, ["gone1", "gone2", "kept1", "kept2"]);
    let day = folder.looks.load(Ordering::SeqCst);
    assert!((2..=20).contains(&day), "{day} looks in the first day");

    // The upload landed after all: what it left is deleted, and the receipt
    // stays until the folder was seen empty.
    folder.filled.store(true, Ordering::SeqCst);
    hours(&control, 24, 24 * 4).await;
    assert!(left().await.is_empty(), "{:?}", left().await);
    assert!(!folder.filled.load(Ordering::SeqCst));
    let all = folder.looks.load(Ordering::SeqCst);
    assert!(all <= day + 4, "{} looks after the first day", all - day);

    hours(&control, 24 * 4, 24 * 30).await;
    assert_eq!(folder.looks.load(Ordering::SeqCst), all, "never again");
    pool.close().await;
    sqlx::query(&format!("DROP SCHEMA {schema} CASCADE"))
        .execute(&admin)
        .await
        .unwrap();
}
