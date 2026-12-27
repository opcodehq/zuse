//! An account's computers, as every list and check over all of them reads
//! them. Rows are wide (tens of KB each) and lists are read again on every
//! change hint, so the rows are held in memory and the database sends only
//! those that changed since (EGRESS-1): reading an unchanged account costs a
//! few hundred bytes however many computers it has.
use crate::{db::held::Held, error::ApiError};
use serde_json::Value;
use sqlx::PgPool;
use std::{
    collections::HashMap,
    hash::{BuildHasher, RandomState},
    sync::Arc,
};

/// JSON text held for all accounts together. The API runs in 384 MB.
const LIMIT: usize = 32 * 1024 * 1024;
const TURNS_LIMIT: usize = 4 * 1024 * 1024;

/// Large settings only the computer's own start and model routes read, from
/// the row itself. No list or permission check may read one of these.
const NOT_LISTED: [&str; 3] = [
    "managedInferenceCatalog",
    "initialRuntimeBootstrap",
    "initialRuntimeBootstrapReceipt",
];

/// The rows of `$1` that differ from the versions held (`$2`, `$3`): changed
/// ones with their content, gone ones without. `xmin` and `ctid` name a row's
/// version: every update of any column moves them, whatever code made it. Only
/// the rows sent are unpacked.
const CHANGED: &str = "WITH changed AS MATERIALIZED (
       SELECT COALESCE(n.id,h.id) AS id,n.version
       FROM (SELECT workspace_id AS id,xmin::text||ctid::text AS version FROM api_cloud_workspaces WHERE account_id=$1) n
       FULL JOIN unnest($2::text[],$3::text[]) h(id,version) ON h.id=n.id
       WHERE n.version IS DISTINCT FROM h.version)
     SELECT c.id,c.version,w.created_at::bigint,
       CASE WHEN c.version IS NOT NULL THEN (to_jsonb(w)||CASE WHEN jsonb_typeof(w.request_config)='object' THEN jsonb_build_object('request_config',w.request_config-$4::text[]) ELSE '{}'::jsonb END)::text END
     FROM changed c LEFT JOIN api_cloud_workspaces w ON w.workspace_id=c.id AND w.account_id=$1";

#[derive(Clone)]
struct Computer {
    id: Arc<str>,
    version: Arc<str>,
    created_at: i64,
    row: Arc<str>,
}

/// What the messages of a computer last said, with the fingerprint the
/// database compares.
#[derive(Clone)]
pub(crate) struct Told<T> {
    pub seen: String,
    pub said: T,
}
type Turns = Arc<HashMap<String, Told<crate::runtime::messages::read::Said>>>;

/// Accounts share these locks by hash.
const READERS: usize = 64;

pub(crate) struct AccountComputers {
    rows: Held<Arc<Vec<Computer>>>,
    /// Held while the database is asked about an account. An app opens with
    /// several lists at once: without it each was sent the whole account after
    /// a restart of the server.
    reading: [tokio::sync::Mutex<()>; READERS],
    hasher: RandomState,
    pub(crate) turns: Held<Turns>,
}

impl Default for AccountComputers {
    fn default() -> Self {
        Self {
            rows: Held::new(LIMIT),
            reading: std::array::from_fn(|_| tokio::sync::Mutex::new(())),
            hasher: RandomState::new(),
            turns: Held::new(TURNS_LIMIT),
        }
    }
}

type Change = (String, Option<String>, Option<i64>, Option<String>);

impl AccountComputers {
    /// Every computer row of `owner`, deleted ones included, oldest first,
    /// without the settings in [`NOT_LISTED`].
    pub(crate) async fn rows(&self, pool: &PgPool, owner: &str) -> Result<Vec<Value>, ApiError> {
        let (rows, _) = self.read(pool, owner).await?;
        rows.iter()
            .map(|computer| {
                serde_json::from_str(&computer.row)
                    .map_err(|_| ApiError::unavailable("cloud_workspace_invalid"))
            })
            .collect()
    }

    /// The rows, and how many the database had to send. A read that waited for
    /// another asks the database itself, and is sent what changed since.
    async fn read(
        &self,
        pool: &PgPool,
        owner: &str,
    ) -> Result<(Arc<Vec<Computer>>, usize), ApiError> {
        let lock = self.hasher.hash_one(owner) as usize % READERS;
        let _reading = self.reading[lock].lock().await;
        let held = self.rows.get(owner).unwrap_or_default();
        let ids: Vec<&str> = held.iter().map(|computer| &*computer.id).collect();
        let versions: Vec<&str> = held.iter().map(|computer| &*computer.version).collect();
        let changes: Vec<Change> = sqlx::query_as(CHANGED)
            .bind(owner)
            .bind(&ids)
            .bind(&versions)
            .bind(NOT_LISTED.as_slice())
            .fetch_all(pool)
            .await?;
        if changes.is_empty() {
            return Ok((held, 0));
        }
        let sent = changes.len();
        let mut rows: HashMap<Arc<str>, Computer> = held
            .iter()
            .map(|computer| (computer.id.clone(), computer.clone()))
            .collect();
        for (id, version, created_at, row) in changes {
            match (version, row) {
                (Some(version), Some(row)) => {
                    let id: Arc<str> = id.into();
                    rows.insert(
                        id.clone(),
                        Computer {
                            id,
                            version: version.into(),
                            created_at: created_at.unwrap_or(i64::MAX),
                            row: row.into(),
                        },
                    );
                }
                _ => {
                    rows.remove(id.as_str());
                }
            }
        }
        let mut rows: Vec<Computer> = rows.into_values().collect();
        rows.sort_by(|a, b| (a.created_at, &a.id).cmp(&(b.created_at, &b.id)));
        let bytes = rows
            .iter()
            .map(|c| c.row.len() + c.id.len() + c.version.len() + 64)
            .sum();
        let rows = Arc::new(rows);
        self.rows.put(owner, rows.clone(), bytes);
        Ok((rows, sent))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// EGRESS-1: a list read again and again must not cost the account's
    /// whole settings each time. In December 2026 one person's 230 computers
    /// were sent in full every few seconds, 1.2 TB in a month.
    #[tokio::test]
    #[ignore = "requires isolated PostgreSQL"]
    async fn only_computers_that_changed_are_sent_again() {
        let (store, admin, schema) = crate::store::intern_computer_tests::fixture().await;
        let pool = &store.pool;
        sqlx::query("INSERT INTO api_cloud_workspaces(workspace_id,account_id,state,created_at,request_config) SELECT 'w'||lpad(n::text,3,'0'),'alice','archived',n,jsonb_build_object('title','chat '||n,'managedInferenceCatalog',repeat('x',9000)) FROM generate_series(1,200) n")
            .execute(pool).await.unwrap();
        sqlx::query("INSERT INTO api_cloud_workspaces(workspace_id,account_id,state) VALUES('other','bob','ready')")
            .execute(pool).await.unwrap();
        let computers = AccountComputers::default();
        let sent = async || computers.read(pool, "alice").await.unwrap().1;
        // Lists read at the same time are sent the account once between them.
        let (a, b, c) = tokio::join!(sent(), sent(), sent());
        assert_eq!(a + b + c, 200);
        for _ in 0..3 {
            assert_eq!(sent().await, 0, "nothing changed, nothing is sent");
        }
        // Any update counts, also one that forgets the row's own revision.
        sqlx::query("UPDATE api_cloud_workspaces SET request_config=jsonb_set(request_config,'{title}','\"renamed\"') WHERE workspace_id='w007'")
            .execute(pool).await.unwrap();
        sqlx::query("UPDATE api_cloud_workspaces SET state='ready' WHERE account_id='bob'")
            .execute(pool)
            .await
            .unwrap();
        assert_eq!(sent().await, 1);
        sqlx::query("DELETE FROM api_cloud_workspaces WHERE workspace_id='w008'")
            .execute(pool)
            .await
            .unwrap();
        assert_eq!(sent().await, 1);
        assert_eq!(sent().await, 0);
        // What is held is what the database has, in the order lists use.
        let held = computers.rows(pool, "alice").await.unwrap();
        let read: Vec<Value> = sqlx::query_scalar("SELECT to_jsonb(w)||jsonb_build_object('request_config',request_config-'managedInferenceCatalog') FROM api_cloud_workspaces w WHERE account_id='alice' ORDER BY created_at,workspace_id")
            .fetch_all(pool).await.unwrap();
        assert_eq!(held, read);
        assert_eq!(held.len(), 199);
        assert_eq!(held[6]["request_config"], json!({"title": "renamed"}));
        // A computer that moves to another account leaves the first.
        sqlx::query("UPDATE api_cloud_workspaces SET account_id='bob' WHERE workspace_id='w009'")
            .execute(pool)
            .await
            .unwrap();
        assert_eq!(computers.rows(pool, "alice").await.unwrap().len(), 198);
        assert_eq!(computers.rows(pool, "bob").await.unwrap().len(), 2);
        sqlx::query(&format!("DROP SCHEMA {schema} CASCADE"))
            .execute(&admin)
            .await
            .unwrap();
    }
}
