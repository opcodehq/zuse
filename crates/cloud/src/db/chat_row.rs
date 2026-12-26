//! A chat's own row, as everything about one chat reads it (EGRESS-4).
//!
//! The row is about 30 KB, most of it settings, and every message, progress
//! update and permission check reads it whole. It rarely changes: in December
//! 2026 it was read 2.5 million times and changed 2,000 times. So the last one
//! read is held in memory, and the database sends it again only when it is
//! another version. The read still happens each time, with the lock the caller
//! asks for, so the answer is always what the database has now.
use super::held::Held;
use serde_json::Value;
use std::sync::{Arc, LazyLock};

/// JSON text held for all chats together. The API runs in 384 MB.
const LIMIT: usize = 16 * 1024 * 1024;

#[derive(Clone)]
pub(crate) struct Known {
    version: Arc<str>,
    row: Arc<str>,
}

static ROWS: LazyLock<Held<Known>> = LazyLock::new(|| Held::new(LIMIT));

/// The two columns of `api_cloud_workspaces w` that [`received`] takes, given
/// the version held as `$2`. `xmin` and `ctid` name a row's version: every
/// update of any column moves them, whatever code made it, also inside its own
/// transaction.
pub(crate) const COLUMNS: &str = "w.tableoid::text||'.'||w.xmin::text||w.ctid::text AS version,CASE WHEN w.tableoid::text||'.'||w.xmin::text||w.ctid::text IS DISTINCT FROM $2::text THEN to_jsonb(w)::text END AS row";

#[derive(Clone, Copy)]
pub(crate) enum Lock {
    None,
    NoKeyUpdate,
    Update,
}

/// What is held of the chat `id`, to compare with in a statement that selects
/// [`COLUMNS`].
pub(crate) fn known(id: &str) -> Option<Known> {
    ROWS.get(id)
}

impl Known {
    pub(crate) fn version(known: &Option<Self>) -> Option<&str> {
        known.as_ref().map(|known| &*known.version)
    }
}

/// The row a statement selecting [`COLUMNS`] answered with: what it sent, or
/// `known` when the database said that is still the version it has.
pub(crate) fn received(
    id: &str,
    known: Option<Known>,
    version: Option<String>,
    row: Option<String>,
) -> Result<Option<Value>, sqlx::Error> {
    let Some(version) = version else {
        return Ok(None);
    };
    let row: Arc<str> = match (row, known) {
        (Some(row), _) => {
            let row: Arc<str> = row.into();
            let version: Arc<str> = version.into();
            let bytes = id.len() + version.len() + row.len();
            let known = Known {
                version,
                row: row.clone(),
            };
            ROWS.put(id, known, bytes);
            row
        }
        (None, Some(known)) if *known.version == *version => known.row,
        (None, _) => return Err(sqlx::Error::RowNotFound),
    };
    serde_json::from_str(&row)
        .map(Some)
        .map_err(|error| sqlx::Error::Decode(Box::new(error)))
}

async fn fetch<'c>(
    db: impl sqlx::PgExecutor<'c>,
    id: &str,
    owner: Option<&str>,
    lock: Lock,
) -> Result<(Option<Value>, bool), sqlx::Error> {
    let known = known(id);
    let of_owner = if owner.is_some() {
        " AND w.account_id=$3"
    } else {
        ""
    };
    let lock = match lock {
        Lock::None => "",
        Lock::NoKeyUpdate => " FOR NO KEY UPDATE",
        Lock::Update => " FOR UPDATE",
    };
    let statement = format!(
        "SELECT {COLUMNS} FROM api_cloud_workspaces w WHERE w.workspace_id=$1{of_owner}{lock}"
    );
    let query = sqlx::query_as::<_, (String, Option<String>)>(&statement)
        .bind(id)
        .bind(Known::version(&known));
    let query = match owner {
        Some(owner) => query.bind(owner),
        None => query,
    };
    let Some((version, row)) = query.fetch_optional(db).await? else {
        return Ok((None, false));
    };
    let sent = row.is_some();
    Ok((received(id, known, Some(version), row)?, sent))
}

/// The row of the chat `id`, of `owner` if one is named.
pub(crate) async fn optional<'c>(
    db: impl sqlx::PgExecutor<'c>,
    id: &str,
    owner: Option<&str>,
    lock: Lock,
) -> Result<Option<Value>, sqlx::Error> {
    Ok(fetch(db, id, owner, lock).await?.0)
}

/// As [`optional`], for a chat that must exist.
pub(crate) async fn one<'c>(
    db: impl sqlx::PgExecutor<'c>,
    id: &str,
    owner: Option<&str>,
    lock: Lock,
) -> Result<Value, sqlx::Error> {
    optional(db, id, owner, lock)
        .await?
        .ok_or(sqlx::Error::RowNotFound)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Code that reads the row of one chat reads it here.
    #[test]
    fn nothing_reads_a_whole_chat_row_past_this() {
        fn sources(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    sources(&path, out);
                } else if path.extension().is_some_and(|e| e == "rs") {
                    out.push(path);
                }
            }
        }
        // The row, or the settings that are most of it.
        let reads = [
            ["SELECT to_jsonb(w) FROM ", "api_cloud_workspaces w"],
            ["request_config FROM ", "api_cloud_workspaces"],
        ]
        .map(|read| read.concat() + " WHERE workspace_id=$1");
        let mut files = Vec::new();
        sources(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
            &mut files,
        );
        // Tests check what the database has: they unwrap the answer.
        let past: Vec<_> = files
            .iter()
            .filter(|path| {
                let source = std::fs::read_to_string(path).unwrap();
                reads.iter().any(|read| {
                    source.split(read).skip(1).any(|rest| {
                        let rest = rest.strip_prefix(" AND account_id=$2").unwrap_or(rest);
                        let statement = rest.split(';').next().unwrap();
                        rest.starts_with('"') && !statement.contains(".unwrap()")
                    })
                })
            })
            .collect();
        assert!(past.is_empty(), "use db::chat_row in {past:#?}");
    }

    /// EGRESS-4: the row is sent once per version, and what is answered is
    /// always what the database has, inside a transaction and after one that
    /// was given up.
    #[tokio::test]
    #[ignore = "requires isolated PostgreSQL"]
    async fn a_row_that_did_not_change_is_not_sent_again() {
        let (store, admin, schema) = crate::store::intern_computer_tests::fixture().await;
        let pool = &store.pool;
        // Held rows are the process's: no other test may use this name.
        let id = format!("chat-row-{schema}");
        sqlx::query("INSERT INTO api_cloud_workspaces(workspace_id,account_id,state,created_at,request_config) VALUES($1,'alice','ready',1,jsonb_build_object('title','first','large',repeat('x',9000)))")
            .bind(&id).execute(pool).await.unwrap();
        let set = "UPDATE api_cloud_workspaces SET request_config=jsonb_set(request_config,'{title}',to_jsonb($2::text)) WHERE workspace_id=$1";
        let title = |row: &Option<Value>| row.as_ref().unwrap()["request_config"]["title"].clone();

        let (first, sent) = fetch(pool, &id, None, Lock::None).await.unwrap();
        assert!(sent);
        let whole: Value = sqlx::query_scalar(
            "SELECT to_jsonb(w) FROM api_cloud_workspaces w WHERE workspace_id=$1",
        )
        .bind(&id)
        .fetch_one(pool)
        .await
        .unwrap();
        assert_eq!(first, Some(whole));
        for (owner, lock) in [
            (None, Lock::None),
            (Some("alice"), Lock::None),
            (None, Lock::NoKeyUpdate),
            (Some("alice"), Lock::Update),
        ] {
            let (again, sent) = fetch(pool, &id, owner, lock).await.unwrap();
            assert!(!sent, "nothing changed, nothing is sent");
            assert_eq!(again, first);
        }
        assert!(
            optional(pool, &id, Some("bob"), Lock::None)
                .await
                .unwrap()
                .is_none(),
            "what is held is never shown to another account"
        );

        // A transaction reads its own changes, one after the other.
        let mut tx = pool.begin().await.unwrap();
        for name in ["second", "third"] {
            sqlx::query(set)
                .bind(&id)
                .bind(name)
                .execute(&mut *tx)
                .await
                .unwrap();
            let row = optional(&mut *tx, &id, None, Lock::Update).await.unwrap();
            assert_eq!(title(&row), name);
        }
        // Until it commits nobody else does, and never if it gives up.
        assert_eq!(optional(pool, &id, None, Lock::None).await.unwrap(), first);
        tx.rollback().await.unwrap();
        assert_eq!(optional(pool, &id, None, Lock::None).await.unwrap(), first);

        // One that waited for another's change answers with that change.
        let mut tx = pool.begin().await.unwrap();
        sqlx::query(set)
            .bind(&id)
            .bind("fourth")
            .execute(&mut *tx)
            .await
            .unwrap();
        let waits = tokio::spawn({
            let (pool, id) = (pool.clone(), id.clone());
            async move { one(&pool, &id, None, Lock::Update).await.unwrap() }
        });
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        tx.commit().await.unwrap();
        assert_eq!(title(&Some(waits.await.unwrap())), "fourth");
        assert!(!fetch(pool, &id, None, Lock::None).await.unwrap().1);

        sqlx::query("DELETE FROM api_cloud_workspaces WHERE workspace_id=$1")
            .bind(&id)
            .execute(pool)
            .await
            .unwrap();
        assert!(
            optional(pool, &id, None, Lock::None)
                .await
                .unwrap()
                .is_none()
        );
        sqlx::query(&format!("DROP SCHEMA {schema} CASCADE"))
            .execute(&admin)
            .await
            .unwrap();
    }
}
