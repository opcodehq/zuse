//! The verified bases, as every screen that starts a chat reads them. Each
//! manifest is several KB and bases change a few times a month, but every read
//! of the cloud setup was sent all of them, three times over (EGRESS-22). They
//! are held in memory, and the database sends only those that are new.
use serde_json::Value;
use sqlx::PgPool;
use std::sync::{Arc, Mutex};

pub(crate) struct VerifiedBase {
    pub provider: String,
    pub capabilities: Value,
    /// The record as it was registered; readers validate it.
    pub record: Value,
}

struct Held {
    version: String,
    base: Arc<VerifiedBase>,
}

/// `xmin` and `ctid` name a row's version: every update of any column moves
/// them, whatever code made it.
const VERIFIED: &str = "SELECT provider,version,
    CASE WHEN version=ANY($1) THEN NULL ELSE capabilities END,
    CASE WHEN version=ANY($1) THEN NULL ELSE runtime_manifest END
  FROM (SELECT *,xmin::text||ctid::text AS version FROM cloud_managed_bases) b
  WHERE state='verified' AND runtime_manifest IS NOT NULL
  ORDER BY created_at DESC,release_id DESC";

#[derive(Default)]
pub(crate) struct VerifiedBases(Mutex<Arc<Vec<Held>>>);

impl VerifiedBases {
    /// Every verified base with a manifest, newest first.
    pub(crate) async fn read(&self, pool: &PgPool) -> Result<Vec<Arc<VerifiedBase>>, sqlx::Error> {
        Ok(self.read_counted(pool).await?.0)
    }

    /// The bases, and how many of them the database had to send.
    async fn read_counted(
        &self,
        pool: &PgPool,
    ) -> Result<(Vec<Arc<VerifiedBase>>, usize), sqlx::Error> {
        if !crate::db::schema::present(pool, "SELECT EXISTS(SELECT 1 FROM information_schema.columns WHERE table_schema=current_schema() AND table_name='cloud_managed_bases' AND column_name='runtime_manifest')").await? {
            return Ok((vec![], 0));
        }
        let held = self.0.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let versions: Vec<&str> = held.iter().map(|h| h.version.as_str()).collect();
        let rows: Vec<(String, String, Option<Value>, Option<Value>)> = sqlx::query_as(VERIFIED)
            .bind(&versions)
            .fetch_all(pool)
            .await?;
        let mut sent = 0;
        let mut now = Vec::with_capacity(rows.len());
        for (provider, version, capabilities, record) in rows {
            let base = match (capabilities, record) {
                (Some(capabilities), Some(record)) => {
                    sent += 1;
                    Arc::new(VerifiedBase {
                        provider,
                        capabilities,
                        record,
                    })
                }
                _ => match held.iter().find(|h| h.version == version) {
                    Some(h) => h.base.clone(),
                    None => continue,
                },
            };
            now.push(Held { version, base });
        }
        let bases = now.iter().map(|h| h.base.clone()).collect();
        *self.0.lock().unwrap_or_else(|e| e.into_inner()) = Arc::new(now);
        Ok((bases, sent))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    #[ignore = "requires isolated PostgreSQL"]
    async fn a_base_is_sent_once_until_it_changes() {
        let (store, admin, schema) = crate::store::intern_computer_tests::fixture().await;
        let pool = &store.pool;
        sqlx::raw_sql("DROP TABLE IF EXISTS cloud_managed_bases; CREATE TABLE cloud_managed_bases(provider text,release_id text,capabilities jsonb,state text,created_at bigint,runtime_manifest jsonb);
            INSERT INTO cloud_managed_bases VALUES('boxd','old','{}','verified',1,'{\"n\":1}'),('boxd','new','{}','verified',2,'{\"n\":2}'),('boxd','without','{}','verified',3,NULL)")
            .execute(pool).await.unwrap();
        let bases = VerifiedBases::default();
        let read = async || {
            let (bases, sent) = bases.read_counted(pool).await.unwrap();
            let numbers: Vec<i64> = bases
                .iter()
                .map(|b| b.record["n"].as_i64().unwrap())
                .collect();
            (numbers, sent)
        };
        assert_eq!(read().await, (vec![2, 1], 2));
        assert_eq!(read().await, (vec![2, 1], 0));
        // A new base is there at once, and a retired one is gone at once.
        sqlx::query(
            "INSERT INTO cloud_managed_bases VALUES('boxd','newest','{}','verified',4,'{\"n\":4}')",
        )
        .execute(pool)
        .await
        .unwrap();
        assert_eq!(read().await, (vec![4, 2, 1], 1));
        sqlx::query("UPDATE cloud_managed_bases SET state='retired' WHERE release_id='newest'")
            .execute(pool)
            .await
            .unwrap();
        assert_eq!(read().await, (vec![2, 1], 0));
        sqlx::query(
            "UPDATE cloud_managed_bases SET runtime_manifest='{\"n\":9}' WHERE release_id='old'",
        )
        .execute(pool)
        .await
        .unwrap();
        assert_eq!(read().await, (vec![2, 9], 1));
        sqlx::query(&format!("DROP SCHEMA {schema} CASCADE"))
            .execute(&admin)
            .await
            .unwrap();
    }
}
