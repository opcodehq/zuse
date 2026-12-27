//! The two encrypted records every step of a turn reads whole (EGRESS-18):
//! what a computer may run (18 KB on average, up to 60 KB, read some 40 times
//! for one message) and the head of a conversation's saved history (4 KB, up
//! to 38 KB). They are held in memory, still encrypted, and sent again only
//! when they changed.
use super::versions::{Known, Versions, columns};
use std::sync::{Arc, LazyLock};

const LIMIT: usize = 8 * 1024 * 1024;

static POLICIES: LazyLock<Versions> = LazyLock::new(|| Versions::new(LIMIT));
static HEADS: LazyLock<Versions> = LazyLock::new(|| Versions::new(LIMIT));

/// The policy of the computer `workspace` of `owner`: its revision and text.
pub(crate) async fn policy<'c>(
    db: impl sqlx::PgExecutor<'c>,
    workspace: &str,
    owner: &str,
) -> Result<Option<(i64, Arc<str>)>, sqlx::Error> {
    let known = POLICIES.known(workspace);
    let read: Option<(i64, String, Option<String>)> = sqlx::query_as(concat!(
        "SELECT p.policy_revision,",
        columns!("p", "$3", "p.ciphertext"),
        " FROM zuse_rust_task_command_policies p WHERE p.workspace_id=$1 AND p.owner_id=$2"
    ))
    .bind(workspace)
    .bind(owner)
    .bind(Known::version(&known))
    .fetch_optional(db)
    .await?;
    let Some((revision, version, text)) = read else {
        return Ok(None);
    };
    let text = POLICIES.received(workspace, known, version, text)?;
    Ok(Some((revision, text)))
}

/// The head of the saved history of `session`: its text and how many messages
/// the history has.
pub(crate) async fn history_head<'c>(
    db: impl sqlx::PgExecutor<'c>,
    workspace: &str,
    session: &str,
) -> Result<Option<(Arc<str>, i64)>, sqlx::Error> {
    let key = format!("{workspace}/{session}");
    let known = HEADS.known(&key);
    let read: Option<(i64, String, Option<String>)> = sqlx::query_as(concat!(
        "SELECT s.message_count,",
        columns!("s", "$3", "s.ciphertext"),
        " FROM zuse_rust_task_history_sessions s WHERE s.workspace_id=$1 AND s.session_id=$2"
    ))
    .bind(workspace)
    .bind(session)
    .bind(Known::version(&known))
    .fetch_optional(db)
    .await?;
    let Some((messages, version, text)) = read else {
        return Ok(None);
    };
    let text = HEADS.received(&key, known, version, text)?;
    Ok(Some((text, messages)))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// EGRESS-18: sent once per version, and only to its owner.
    #[tokio::test]
    #[ignore = "requires isolated PostgreSQL"]
    async fn a_policy_or_history_head_that_did_not_change_is_not_sent_again() {
        let (store, admin, schema) = crate::store::intern_computer_tests::fixture().await;
        let pool = &store.pool;
        sqlx::raw_sql("CREATE TABLE zuse_rust_task_command_policies(workspace_id text PRIMARY KEY,owner_id text,policy_revision bigint,ciphertext text);CREATE TABLE zuse_rust_task_history_sessions(workspace_id text,session_id text,message_count bigint,ciphertext text,PRIMARY KEY(workspace_id,session_id))")
            .execute(pool).await.unwrap();
        // Held rows are the process's: no other test may use this name.
        let id = format!("sealed-{schema}");
        sqlx::query("INSERT INTO zuse_rust_task_command_policies VALUES($1,'alice',1,'first')")
            .bind(&id)
            .execute(pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO zuse_rust_task_history_sessions VALUES($1,'s',1,'head')")
            .bind(&id)
            .execute(pool)
            .await
            .unwrap();
        for _ in 0..2 {
            let (revision, text) = policy(pool, &id, "alice").await.unwrap().unwrap();
            assert_eq!((revision, &*text), (1, "first"));
            let (text, messages) = history_head(pool, &id, "s").await.unwrap().unwrap();
            assert_eq!((&*text, messages), ("head", 1));
        }
        // The version held is the one the database has, so it sends nothing.
        for (held, table) in [
            (POLICIES.known(&id), "zuse_rust_task_command_policies"),
            (
                HEADS.known(&format!("{id}/s")),
                "zuse_rust_task_history_sessions",
            ),
        ] {
            let version: String = sqlx::query_scalar(&format!(
                "SELECT {} FROM {table} t",
                super::super::versions::version!("t")
            ))
            .fetch_one(pool)
            .await
            .unwrap();
            assert_eq!(Known::version(&held), Some(&*version));
        }
        assert!(policy(pool, &id, "bob").await.unwrap().is_none());
        assert!(history_head(pool, &id, "other").await.unwrap().is_none());

        // A change that forgets the revision counts too, and one that is given
        // up is seen by nobody else.
        let set = "UPDATE zuse_rust_task_command_policies SET ciphertext='second'";
        let mut tx = pool.begin().await.unwrap();
        sqlx::query(set).execute(&mut *tx).await.unwrap();
        let read = policy(&mut *tx, &id, "alice").await.unwrap().unwrap();
        assert_eq!(&*read.1, "second");
        tx.rollback().await.unwrap();
        let read = policy(pool, &id, "alice").await.unwrap().unwrap();
        assert_eq!(&*read.1, "first");
        sqlx::query(set).execute(pool).await.unwrap();
        let read = policy(pool, &id, "alice").await.unwrap().unwrap();
        assert_eq!(&*read.1, "second");
        sqlx::query(&format!("DROP SCHEMA {schema} CASCADE"))
            .execute(&admin)
            .await
            .unwrap();
    }
}
