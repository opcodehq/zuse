//! The newest saved messages of a conversation (EGRESS-5).
//!
//! A message is about 14 KB. Opening a chat reads the few that fill a screen
//! ([`NEWEST_PAGE`]); older ones are read when its reader scrolls up to them
//! ([`OLDER_PAGE`]). Messages this process wrote or read are held in memory,
//! still encrypted, and the database sends only those it has another version
//! of. Which messages a page has is always its answer.
use super::held::Held;
use crate::transcript::digest;
use std::{
    collections::BTreeMap,
    sync::{Arc, LazyLock},
};

/// Encrypted text held for all conversations together. The API runs in 384 MB.
const LIMIT: usize = 32 * 1024 * 1024;
/// Messages held of one conversation.
const HOLD: usize = 64;
/// Messages an opened chat is sent, and those sent each time its reader
/// reaches the top. An app fills a taller screen by asking for older ones.
pub(crate) const NEWEST_PAGE: i64 = 10;
pub(crate) const OLDER_PAGE: i64 = 30;
/// Messages sent to an app that never asks for older ones: the phone apps show
/// one page of a chat whose computer sleeps.
pub(crate) const ONLY_PAGE: i64 = 64;
/// A page has at most this many bytes, unless one message alone is larger.
const PAGE_BYTES: i64 = 1024 * 1024;

#[derive(Clone)]
struct Message {
    version: Arc<str>,
    ciphertext: Arc<str>,
}
type Messages = Arc<BTreeMap<i64, Message>>;

static HELD: LazyLock<Held<Messages>> = LazyLock::new(|| Held::new(LIMIT));

/// Messages `$3` and older, newest first. `$5` and `$6` are the ones held; a
/// version is `transcript::digest` of the ciphertext, which is sealed anew on
/// every write.
const NEWEST: &str = "WITH newest AS MATERIALIZED (
       SELECT message_sequence AS sequence,ciphertext FROM zuse_rust_task_history_messages
       WHERE workspace_id=$1 AND session_id=$2 AND message_sequence<=$3 AND projection_cursor=$4
       ORDER BY message_sequence DESC LIMIT $7),
     page AS (SELECT sequence,ciphertext,sum(octet_length(ciphertext)) OVER (ORDER BY sequence DESC) AS bytes FROM newest)
     SELECT p.sequence,v.version,CASE WHEN h.sequence IS NULL THEN p.ciphertext END
     FROM page p
     CROSS JOIN LATERAL (SELECT translate(encode(sha256(convert_to(p.ciphertext,'UTF8')),'base64'),'+/=','-_') AS version) v
     LEFT JOIN unnest($5::bigint[],$6::text[]) h(sequence,version) ON h.sequence=p.sequence AND h.version=v.version
     WHERE p.bytes<=$8 OR p.sequence=(SELECT max(sequence) FROM newest)
     ORDER BY p.sequence DESC";

fn key(workspace: &str, session: &str) -> String {
    format!("{workspace}/{session}")
}

/// Hold these messages with the newest already held of the conversation.
fn hold(key: &str, added: impl IntoIterator<Item = (i64, Message)>) {
    let mut messages = HELD
        .get(key)
        .map(|held| (*held).clone())
        .unwrap_or_default();
    messages.extend(added);
    while messages.len() > HOLD {
        messages.pop_first();
    }
    let bytes = messages
        .values()
        .map(|message| message.ciphertext.len() + message.version.len() + 64)
        .sum::<usize>()
        + key.len();
    HELD.put(key, Arc::new(messages), bytes);
}

/// Messages just written. Harmless if their transaction gives up: a page then
/// finds the database has other versions.
pub(crate) fn wrote<'a>(
    workspace: &str,
    session: &str,
    messages: impl IntoIterator<Item = (i64, &'a str)>,
) {
    let written = messages.into_iter().map(|(sequence, ciphertext)| {
        let message = Message {
            version: digest(ciphertext.as_bytes()).into(),
            ciphertext: ciphertext.into(),
        };
        (sequence, message)
    });
    hold(&key(workspace, session), written);
}

/// The messages up to `last` that `cursor` names, newest first, `limit` at
/// most.
pub(crate) async fn page<'c>(
    db: impl sqlx::PgExecutor<'c>,
    workspace: &str,
    session: &str,
    last: i64,
    cursor: &str,
    limit: i64,
) -> Result<Vec<(i64, Arc<str>)>, sqlx::Error> {
    Ok(read(db, workspace, session, last, cursor, limit).await?.0)
}

async fn read<'c>(
    db: impl sqlx::PgExecutor<'c>,
    workspace: &str,
    session: &str,
    last: i64,
    cursor: &str,
    limit: i64,
) -> Result<(Vec<(i64, Arc<str>)>, usize), sqlx::Error> {
    let key = key(workspace, session);
    let held = HELD.get(&key).unwrap_or_default();
    let sequences: Vec<i64> = held.keys().copied().collect();
    let versions: Vec<&str> = held.values().map(|message| &*message.version).collect();
    let rows: Vec<(i64, String, Option<String>)> = sqlx::query_as(NEWEST)
        .bind(workspace)
        .bind(session)
        .bind(last)
        .bind(cursor)
        .bind(&sequences)
        .bind(&versions)
        .bind(limit)
        .bind(PAGE_BYTES)
        .fetch_all(db)
        .await?;
    let mut page = Vec::with_capacity(rows.len());
    let mut sent = Vec::new();
    for (sequence, version, ciphertext) in rows {
        let ciphertext: Arc<str> = match ciphertext {
            Some(ciphertext) => {
                let message = Message {
                    version: version.into(),
                    ciphertext: ciphertext.into(),
                };
                sent.push((sequence, message.clone()));
                message.ciphertext
            }
            None => held
                .get(&sequence)
                .map(|message| message.ciphertext.clone())
                .ok_or(sqlx::Error::RowNotFound)?,
        };
        page.push((sequence, ciphertext));
    }
    let count = sent.len();
    if count > 0 {
        hold(&key, sent);
    }
    Ok((page, count))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// EGRESS-5: opening a chat again sends the messages that changed, and
    /// one this process just wrote is not read back at all.
    #[tokio::test]
    #[ignore = "requires isolated PostgreSQL"]
    async fn only_messages_that_changed_are_sent_again() {
        let (store, admin, schema) = crate::store::intern_computer_tests::fixture().await;
        let pool = &store.pool;
        sqlx::raw_sql("CREATE TABLE zuse_rust_task_history_messages(workspace_id text,session_id text,message_sequence bigint,projection_cursor text,ciphertext text,PRIMARY KEY(workspace_id,session_id,message_sequence))")
            .execute(pool).await.unwrap();
        // Held messages are the process's: no other test may use this name.
        let id = format!("chat-messages-{schema}");
        let write = async |sequence: i64, cursor: &str, text: &str| {
            sqlx::query("INSERT INTO zuse_rust_task_history_messages VALUES($1,'s',$2,$3,$4) ON CONFLICT(workspace_id,session_id,message_sequence) DO UPDATE SET projection_cursor=EXCLUDED.projection_cursor,ciphertext=EXCLUDED.ciphertext")
                .bind(&id).bind(sequence).bind(cursor).bind(text).execute(pool).await.unwrap();
        };
        let open =
            async |last: i64, cursor: &str| read(pool, &id, "s", last, cursor, 64).await.unwrap();
        for sequence in 1..=70 {
            write(sequence, "a", &format!("message {sequence}")).await;
        }
        let (page, sent) = open(70, "a").await;
        assert_eq!((page.len(), sent), (64, 64));
        assert_eq!((page[0].0, &*page[0].1), (70, "message 70"));
        assert_eq!(page[63].0, 7);
        assert_eq!(open(70, "a").await, (page.clone(), 0));
        let few = read(pool, &id, "s", 70, "a", NEWEST_PAGE).await.unwrap().0;
        assert_eq!(few[..], page[..NEWEST_PAGE as usize]);

        // The next turn: every message moves to the new cursor, one is new and
        // one was finished. This process wrote the new one.
        sqlx::query("UPDATE zuse_rust_task_history_messages SET projection_cursor='b'")
            .execute(pool)
            .await
            .unwrap();
        write(70, "b", "message 70, finished").await;
        write(71, "b", "message 71").await;
        wrote(&id, "s", [(71, "message 71")]);
        let (page, sent) = open(71, "b").await;
        assert_eq!(sent, 1, "only the finished one");
        assert_eq!((page[0].0, &*page[0].1), (71, "message 71"));
        assert_eq!((page[1].0, &*page[1].1), (70, "message 70, finished"));
        assert_eq!(page.len(), 64);
        // An older page is whole and pushes no newer message out.
        assert_eq!(open(7, "b").await.0.len(), 7);
        assert_eq!(open(71, "b").await.1, 0);
        // A write that was given up is not shown.
        wrote(&id, "s", [(71, "never saved")]);
        assert_eq!(&*open(71, "b").await.0[0].1, "message 71");
        assert!(open(71, "a").await.0.is_empty());

        // A page stops before it is too large, but never before its first.
        for sequence in 72..=74 {
            write(sequence, "b", &"x".repeat(700_000)).await;
        }
        assert_eq!(open(74, "b").await.0.len(), 1);
        write(74, "b", &"x".repeat(1_100_000)).await;
        assert_eq!(open(74, "b").await.0.len(), 1);
        sqlx::query(&format!("DROP SCHEMA {schema} CASCADE"))
            .execute(&admin)
            .await
            .unwrap();
    }
}
