//! A conversation's messages and their attempts, as the lists of them read
//! them (EGRESS-19).
//!
//! An app reads the newest 64 of a chat again after every step of a turn. Each
//! row carries the message's text and settings, 5 KB on average and up to 256
//! KB, so a chat with 64 messages was sent about 500 KB each time, some seven
//! times for one message, although one row had changed. The rows last read are
//! held in memory, texts still encrypted, and the database sends only those it
//! has another version of. Which rows a list has is always its answer.
use super::held::Held;
use serde_json::Value;
use std::{
    collections::HashMap,
    sync::{Arc, LazyLock},
};

/// JSON text held for all conversations together. The API runs in 384 MB.
const LIMIT: usize = 32 * 1024 * 1024;
/// Rows held of one conversation. Beyond it only those of the last list stay.
const ROWS: usize = 512;

/// The two columns of the row `$alias` that [`List::row`] takes, given the
/// versions held as `$held`. Both are null when a join found no row.
macro_rules! columns {
    ($alias:literal, $held:literal) => {
        concat!(
            $crate::db::versions::version!($alias),
            ",CASE WHEN (",
            $crate::db::versions::version!($alias),
            ")=ANY(",
            $held,
            "::text[]) THEN NULL ELSE to_jsonb(",
            $alias,
            ")::text END"
        )
    };
}
pub(crate) use columns;

/// Rows by what they are of, whatever version.
type Rows = HashMap<Arc<str>, (Arc<str>, Arc<str>)>;

static HELD: LazyLock<Held<Arc<Rows>>> = LazyLock::new(|| Held::new(LIMIT));

/// One read of a list. [`List::versions`] go into its statement, each row it
/// answers with through [`List::row`], and [`List::keep`] holds them.
pub(crate) struct List {
    key: String,
    held: Arc<Rows>,
    /// The rows of this read, and how many of them the database sent.
    read: Rows,
    sent: usize,
}

impl List {
    pub(crate) fn of(workspace: &str, session: &str) -> Self {
        let key = format!("{workspace}/{session}");
        Self {
            held: HELD.get(&key).unwrap_or_default(),
            key,
            read: Rows::new(),
            sent: 0,
        }
    }

    pub(crate) fn versions(&self) -> Vec<String> {
        self.held
            .values()
            .map(|(version, _)| version.to_string())
            .collect()
    }

    /// The row two columns of [`columns!`] answered with, if there is one.
    pub(crate) fn row(
        &mut self,
        version: Option<String>,
        row: Option<String>,
    ) -> Result<Option<Value>, sqlx::Error> {
        let Some(version) = version else {
            return Ok(None);
        };
        let (version, row): (Arc<str>, Arc<str>) = match row {
            Some(row) => {
                self.sent += 1;
                (version.into(), row.into())
            }
            None => self
                .held
                .values()
                .find(|(held, _)| **held == *version)
                .cloned()
                .ok_or(sqlx::Error::RowNotFound)?,
        };
        let value: Value =
            serde_json::from_str(&row).map_err(|error| sqlx::Error::Decode(Box::new(error)))?;
        let of = match (&value["queue_id"], &value["command_id"]) {
            (Value::String(message), _) => format!("message {message}"),
            (_, Value::String(attempt)) => format!("attempt {attempt}"),
            _ => return Err(sqlx::Error::RowNotFound),
        };
        self.read.insert(of.into(), (version, row));
        Ok(Some(value))
    }

    /// Hold what this read answered with. Another list of the same
    /// conversation has some of the same rows, so what it read stays.
    pub(crate) fn keep(self) -> usize {
        if self.sent == 0 {
            return 0;
        }
        let mut rows = (*self.held).clone();
        rows.extend(self.read.iter().map(|(of, row)| (of.clone(), row.clone())));
        if rows.len() > ROWS {
            rows = self.read;
        }
        let bytes = self.key.len()
            + rows
                .iter()
                .map(|(of, (version, row))| of.len() + version.len() + row.len() + 96)
                .sum::<usize>();
        HELD.put(&self.key, Arc::new(rows), bytes);
        self.sent
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIST: &str = concat!(
        "SELECT ",
        columns!("q", "$1"),
        ",",
        columns!("e", "$1"),
        " FROM messages q LEFT JOIN attempts e ON e.command_id=q.claimed ORDER BY q.queue_id"
    );
    type Columns = (
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
    );

    /// EGRESS-19: a list read after one message changed is sent that one.
    #[tokio::test]
    #[ignore = "requires isolated PostgreSQL"]
    async fn a_list_is_sent_only_the_messages_that_changed() {
        let (store, admin, schema) = crate::store::intern_computer_tests::fixture().await;
        let pool = &store.pool;
        sqlx::raw_sql("CREATE TABLE messages(queue_id text,claimed text,state text,ciphertext text);CREATE TABLE attempts(command_id text,state text,ciphertext text);INSERT INTO messages SELECT 'q'||lpad(n::text,3,'0'),CASE WHEN n<64 THEN 'c'||n END,'claimed',repeat('x',5000) FROM generate_series(1,64) n;INSERT INTO attempts SELECT 'c'||n,'completed',repeat('y',5000) FROM generate_series(1,63) n")
            .execute(pool).await.unwrap();
        // Held rows are the process's: no other test may use this name.
        let id = format!("message-rows-{schema}");
        let read = async || {
            let mut list = List::of(&id, "s");
            let answered: Vec<Columns> = sqlx::query_as(LIST)
                .bind(list.versions())
                .fetch_all(pool)
                .await
                .unwrap();
            let mut rows = Vec::new();
            for (q, message, e, attempt) in answered {
                rows.push((
                    list.row(q, message).unwrap().unwrap(),
                    list.row(e, attempt).unwrap(),
                ));
            }
            (rows, list.keep())
        };
        let whole = async || -> Vec<(Value, Option<Value>)> {
            sqlx::query_as("SELECT to_jsonb(q),to_jsonb(e) FROM messages q LEFT JOIN attempts e ON e.command_id=q.claimed ORDER BY q.queue_id")
                .fetch_all(pool).await.unwrap()
        };
        let (rows, sent) = read().await;
        assert_eq!((rows.len(), sent), (64, 127));
        assert_eq!(rows, whole().await);
        assert_eq!(rows[63].1, None);
        for _ in 0..2 {
            let (again, sent) = read().await;
            assert_eq!(sent, 0, "nothing changed, nothing is sent");
            assert_eq!(again, rows);
        }
        sqlx::raw_sql("UPDATE attempts SET state='failed' WHERE command_id='c7';UPDATE messages SET claimed='c64' WHERE queue_id='q064';INSERT INTO attempts VALUES('c64','running','new');DELETE FROM messages WHERE queue_id='q001'")
            .execute(pool).await.unwrap();
        let (rows, sent) = read().await;
        assert_eq!(sent, 3);
        assert_eq!(rows, whole().await);
        assert_eq!(rows.len(), 63);
        assert_eq!(read().await.1, 0);
        // One conversation is never answered with another's rows.
        assert!(List::of(&id, "other").versions().is_empty());
        sqlx::query(&format!("DROP SCHEMA {schema} CASCADE"))
            .execute(&admin)
            .await
            .unwrap();
    }
}
