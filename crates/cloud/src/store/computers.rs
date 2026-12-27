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

/// Settings no list shows of a computer that is archived or deleted: how its
/// last start went and what its machine was. They were 5 KB of each such row,
/// and people have hundreds of them (EGRESS-20).
const NOT_LISTED_AT_REST: [&str; 12] = [
    "startupTimings",
    "runtimeBootstrapReceipt",
    "rustStorageEnrollment",
    "preparation",
    "rustMachineImage",
    "rustRepositoryCheckout",
    "rustPreparationIngress",
    "runtimeCredentialRenewal",
    "environmentRecipe",
    "rustMemoryParked",
    "runtimeSigningPublicJwk",
    "rustVerifiedRuntimeGate",
];

/// Which computers of an account a reader needs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Which {
    /// Those a chat list shows: neither archived nor gone for good.
    Open,
    /// The archived and deleted ones too. Only pages that show those, or that
    /// add up over them, ask for this (EGRESS-23).
    All,
}

/// The rows of `$1` that differ from the versions held (`$2`, `$3`): changed
/// ones with their content, gone ones without. Unless `$6`, a computer at rest
/// counts as gone: archived, or deleted and past its tombstone at `$7`. `xmin` and `ctid` name a row's
/// version: every update of any column moves them, whatever code made it. Only
/// the rows sent are unpacked. A backup's pieces, 16 KB on average, are sent as
/// their number, which is all `archive::status` reads of them.
const CHANGED: &str = "WITH changed AS MATERIALIZED (
       SELECT COALESCE(n.id,h.id) AS id,n.version
       FROM (SELECT workspace_id AS id,xmin::text||ctid::text AS version FROM api_cloud_workspaces
         WHERE account_id=$1 AND ($6 OR (state<>'archived' AND (state<>'deleted' OR deletion_tombstone_expires_at>$7)))) n
       FULL JOIN unnest($2::text[],$3::text[]) h(id,version) ON h.id=n.id
       WHERE n.version IS DISTINCT FROM h.version)
     SELECT c.id,c.version,w.created_at::bigint,
       w.state='archived' OR (w.state='deleted' AND COALESCE(w.deletion_tombstone_expires_at,0)<=$7),
       CASE WHEN c.version IS NOT NULL THEN (to_jsonb(w)||CASE WHEN jsonb_typeof(w.request_config)='object' THEN jsonb_build_object('request_config',
         CASE WHEN jsonb_typeof(l.config#>'{recoveryArchive,manifest,chunks}')='array'
           THEN jsonb_set(l.config,'{recoveryArchive,manifest,chunks}',to_jsonb(jsonb_array_length(l.config#>'{recoveryArchive,manifest,chunks}')))
           ELSE l.config END) ELSE '{}'::jsonb END)::text END
     FROM changed c LEFT JOIN api_cloud_workspaces w ON w.workspace_id=c.id AND w.account_id=$1
     LEFT JOIN LATERAL (SELECT CASE WHEN jsonb_typeof(w.request_config)='object' THEN w.request_config-CASE WHEN w.state IN ('archived','deleted') THEN $4::text[]||$5::text[] ELSE $4::text[] END END AS config) l ON true";

#[derive(Clone)]
struct Computer {
    id: Arc<str>,
    version: Arc<str>,
    created_at: i64,
    /// Not among [`Which::Open`]: held apart, so chat lists never load it.
    at_rest: bool,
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
    open: Held<Arc<Vec<Computer>>>,
    at_rest: Held<Arc<Vec<Computer>>>,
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
            open: Held::new(LIMIT / 2),
            at_rest: Held::new(LIMIT / 2),
            reading: std::array::from_fn(|_| tokio::sync::Mutex::new(())),
            hasher: RandomState::new(),
            turns: Held::new(TURNS_LIMIT),
        }
    }
}

type Change = (
    String,
    Option<String>,
    Option<i64>,
    Option<bool>,
    Option<String>,
);

impl AccountComputers {
    /// The computer rows of `owner`, oldest first, without the settings in
    /// [`NOT_LISTED`] and [`NOT_LISTED_AT_REST`].
    pub(crate) async fn rows(
        &self,
        pool: &PgPool,
        owner: &str,
        which: Which,
    ) -> Result<Vec<Value>, ApiError> {
        let (rows, _) = self.read(pool, owner, which).await?;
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
        which: Which,
    ) -> Result<(Arc<Vec<Computer>>, usize), ApiError> {
        let all = which == Which::All;
        let lock = self.hasher.hash_one(owner) as usize % READERS;
        let _reading = self.reading[lock].lock().await;
        let open = self.open.get(owner).unwrap_or_default();
        let at_rest = if all {
            self.at_rest.get(owner).unwrap_or_default()
        } else {
            Default::default()
        };
        // A computer opened again since its archived row was read is in both:
        // the open one was read later.
        let mut held: HashMap<Arc<str>, Computer> = at_rest
            .iter()
            .chain(open.iter())
            .map(|computer| (computer.id.clone(), computer.clone()))
            .collect();
        let (ids, versions): (Vec<&str>, Vec<&str>) = held
            .values()
            .map(|computer| (&*computer.id, &*computer.version))
            .unzip();
        let changes: Vec<Change> = sqlx::query_as(CHANGED)
            .bind(owner)
            .bind(&ids)
            .bind(&versions)
            .bind(NOT_LISTED.as_slice())
            .bind(NOT_LISTED_AT_REST.as_slice())
            .bind(all)
            .bind(chrono::Utc::now().timestamp_millis())
            .fetch_all(pool)
            .await?;
        if changes.is_empty() && !all {
            return Ok((open, 0));
        }
        let sent = changes.len();
        for (id, version, created_at, at_rest, row) in changes {
            match (version, row) {
                (Some(version), Some(row)) => {
                    let id: Arc<str> = id.into();
                    held.insert(
                        id.clone(),
                        Computer {
                            id,
                            version: version.into(),
                            created_at: created_at.unwrap_or(i64::MAX),
                            at_rest: at_rest.unwrap_or(false),
                            row: row.into(),
                        },
                    );
                }
                _ => {
                    held.remove(id.as_str());
                }
            }
        }
        let mut rows: Vec<Computer> = held.into_values().collect();
        rows.sort_by(|a, b| (a.created_at, &a.id).cmp(&(b.created_at, &b.id)));
        let rows = Arc::new(rows);
        if !all {
            hold(&self.open, owner, rows.clone());
        } else if sent > 0 {
            let (at_rest, open) = rows.iter().cloned().partition(|c: &Computer| c.at_rest);
            hold(&self.open, owner, Arc::new(open));
            hold(&self.at_rest, owner, Arc::new(at_rest));
        }
        Ok((rows, sent))
    }
}

fn hold(held: &Held<Arc<Vec<Computer>>>, owner: &str, rows: Arc<Vec<Computer>>) {
    let bytes = rows
        .iter()
        .map(|c| c.row.len() + c.id.len() + c.version.len() + 64)
        .sum();
    held.put(owner, rows, bytes);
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
        let sent = async || computers.read(pool, "alice", Which::All).await.unwrap().1;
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
        let held = computers.rows(pool, "alice", Which::All).await.unwrap();
        let read: Vec<Value> = sqlx::query_scalar("SELECT to_jsonb(w)||jsonb_build_object('request_config',request_config-'managedInferenceCatalog') FROM api_cloud_workspaces w WHERE account_id='alice' ORDER BY created_at,workspace_id")
            .fetch_all(pool).await.unwrap();
        assert_eq!(held, read);
        assert_eq!(held.len(), 199);
        assert_eq!(held[6]["request_config"], json!({"title": "renamed"}));
        // EGRESS-20: an archived chat is a title and dates here, not how its
        // machine was made, and a list shows the same of it.
        let digest = "a".repeat(64);
        let archive = json!({"version":1,"id":"op","sourceSandboxId":"machine","archivedAtMs":1,"expiresAtMs":2,"phase":"retired","verifiedChunks":200,
            "manifest":{"version":1,"operationId":"op","workspaceId":"w010","chatId":"chat","sessionId":"session","chunks":vec![digest.clone(); 200],"archiveSha256":digest}});
        sqlx::query("ALTER TABLE api_cloud_workspaces ADD initial_session_id text")
            .execute(pool)
            .await
            .unwrap();
        sqlx::query("UPDATE api_cloud_workspaces SET chat_id='chat',initial_session_id='session',request_config=jsonb_build_object('title','old','agent','codex','rustPreparationVersion',1,'recoveryArchive',$1::jsonb,'startupTimings',jsonb_build_object('note',repeat('x',2500)),'runtimeBootstrapReceipt',repeat('x',1800)) WHERE workspace_id='w010'")
            .bind(&archive).execute(pool).await.unwrap();
        let whole: Value = sqlx::query_scalar(
            "SELECT to_jsonb(w) FROM api_cloud_workspaces w WHERE workspace_id='w010'",
        )
        .fetch_one(pool)
        .await
        .unwrap();
        let listed = computers.rows(pool, "alice", Which::All).await.unwrap();
        let listed = listed.iter().find(|r| r["workspace_id"] == "w010").unwrap();
        let size = |row: &Value| row.to_string().len();
        assert!(size(&whole["request_config"]) > 15_000);
        assert!(size(&listed["request_config"]) < 700, "{listed}");
        let public = |row: &Value| crate::store::Workspace { row: row.clone() }.public();
        assert_eq!(public(listed), public(&whole));
        assert_eq!(public(listed)["archiveStatus"]["backupVerified"], true);
        assert_eq!(public(listed)["archiveStatus"]["totalChunks"], 200);
        // A chat in use is listed with how it starts.
        sqlx::query("UPDATE api_cloud_workspaces SET state='ready' WHERE workspace_id='w010'")
            .execute(pool)
            .await
            .unwrap();
        let listed = computers.rows(pool, "alice", Which::All).await.unwrap();
        let listed = listed.iter().find(|r| r["workspace_id"] == "w010").unwrap();
        assert!(listed["request_config"]["startupTimings"].is_object());

        // A computer that moves to another account leaves the first.
        sqlx::query("UPDATE api_cloud_workspaces SET account_id='bob' WHERE workspace_id='w009'")
            .execute(pool)
            .await
            .unwrap();
        assert_eq!(
            computers
                .rows(pool, "alice", Which::All)
                .await
                .unwrap()
                .len(),
            198
        );
        assert_eq!(
            computers.rows(pool, "bob", Which::All).await.unwrap().len(),
            2
        );
        sqlx::query(&format!("DROP SCHEMA {schema} CASCADE"))
            .execute(&admin)
            .await
            .unwrap();
    }

    /// EGRESS-23: a chat list is sent the open chats alone, however many
    /// archived ones the account has. In December 2026 opening an app sent
    /// 172 archived chats to show one.
    #[tokio::test]
    #[ignore = "requires isolated PostgreSQL"]
    async fn a_chat_list_never_loads_archived_chats() {
        let (store, admin, schema) = crate::store::intern_computer_tests::fixture().await;
        let pool = &store.pool;
        let later = chrono::Utc::now().timestamp_millis() + 60_000;
        sqlx::query("INSERT INTO api_cloud_workspaces(workspace_id,account_id,state,created_at,deletion_tombstone_expires_at) SELECT 'old'||n,'alice',CASE WHEN n>150 THEN 'deleted' ELSE 'archived' END,n,1 FROM generate_series(1,200) n UNION ALL VALUES('open','alice','ready',300,NULL),('leaving','alice','deleted',301,$1)")
            .bind(later).execute(pool).await.unwrap();
        let computers = AccountComputers::default();
        let read = async |which| {
            let (rows, sent) = computers.read(pool, "alice", which).await.unwrap();
            let ids: Vec<String> = rows.iter().map(|row| row.id.to_string()).collect();
            (ids, sent)
        };
        let state = async |id: &str, state: &str| {
            sqlx::query("UPDATE api_cloud_workspaces SET state=$2 WHERE workspace_id=$1")
                .bind(id)
                .bind(state)
                .execute(pool)
                .await
                .unwrap();
        };
        let open = |ids: &[&str], sent: usize| -> (Vec<String>, usize) {
            (ids.iter().map(|id| id.to_string()).collect(), sent)
        };
        // A chat just deleted is still told, so apps let go of it.
        assert_eq!(read(Which::Open).await, open(&["open", "leaving"], 2));
        assert_eq!(read(Which::Open).await, open(&["open", "leaving"], 0));
        // The Archived page asks for the rest, and only the rest is sent.
        let (all, sent) = read(Which::All).await;
        assert_eq!((all.len(), sent), (202, 200));
        assert_eq!(read(Which::All).await.1, 0);
        assert_eq!(read(Which::Open).await, open(&["open", "leaving"], 0));
        // A chat archived leaves the open ones; its new content is only sent
        // to who asks for archived ones.
        state("open", "archived").await;
        assert_eq!(read(Which::Open).await, open(&["leaving"], 1));
        assert_eq!(read(Which::Open).await, open(&["leaving"], 0));
        let (all, sent) = read(Which::All).await;
        assert_eq!((all.len(), sent), (202, 1));
        // A chat restored is open again, and listed once.
        state("old7", "paused").await;
        assert_eq!(read(Which::Open).await, open(&["old7", "leaving"], 1));
        let (all, sent) = read(Which::All).await;
        assert_eq!((all.len(), sent), (202, 0));
        state("old7", "archived").await;
        let (all, sent) = read(Which::All).await;
        assert_eq!((all.len(), sent), (202, 1));
        assert_eq!(read(Which::Open).await, open(&["leaving"], 0));
        sqlx::query(&format!("DROP SCHEMA {schema} CASCADE"))
            .execute(&admin)
            .await
            .unwrap();
    }
}
