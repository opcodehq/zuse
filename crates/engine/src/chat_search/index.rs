//! The index file: one SQLite database beside the chat snapshots it is built
//! from. Everything in it can be rebuilt, so a file that is damaged or from
//! another version is deleted rather than repaired.
use super::text::{Columns, columns};
use rusqlite::{Connection, InterruptHandle, OpenFlags, params};
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use zuse_doc::{MessagePart, MessageRole, SessionMessageEntry};
use zuse_protocol::message_attachments;
use zuse_protocol::message_search::MessageAuthor;

/// Raise when the tables, the tokenizer or what is indexed changes.
const VERSION: i64 = 2;
const FILE: &str = "chat-search.sqlite3";
/// Text kept per message part. A longer part is a pasted log or file, whose
/// start is what people remember; the cap bounds memory and file size.
const TEXT_MAX: usize = 64 * 1024;
/// Page cache per connection (there are two), in KiB.
const CACHE_KIB: i64 = 4096;
/// Best text matches considered before recency and archiving reorder them.
const CANDIDATES: i64 = 400;
/// Of those, the most from one chat. More than the one it shows, because a
/// recent message can outrank a slightly better match.
const PER_CHAT: i64 = 12;
/// Text matches ranked from either end of the index, which hold the newest
/// messages: the first run starts with the most recent chats, and later ones
/// are added at the end. Only a word found in more messages than both reaches it.
const RANKED: i64 = 5000;
/// Pages of the word table rewritten in one step after a chat was deleted.
const ERASE_PAGES: i64 = 500;

const SCHEMA: &str = "
CREATE TABLE chats (
    chat_id TEXT PRIMARY KEY,
    version INTEGER NOT NULL
) STRICT, WITHOUT ROWID;
CREATE TABLE passages (
    id         INTEGER PRIMARY KEY,
    chat_id    TEXT NOT NULL,
    message_id TEXT NOT NULL,
    part_id    TEXT NOT NULL,
    author     INTEGER NOT NULL,
    at         INTEGER NOT NULL,
    hash       INTEGER NOT NULL,
    text       TEXT NOT NULL
) STRICT;
CREATE INDEX passages_chat ON passages(chat_id);
-- Holds a row while words of a deleted chat are still in the file.
CREATE TABLE erasing (id INTEGER PRIMARY KEY) STRICT;
CREATE VIRTUAL TABLE passage_words USING fts5(
    prose, code, inner,
    content='', contentless_delete=1, prefix='3',
    tokenize='unicode61 remove_diacritics 0'
);";

pub(super) type Result<T> = rusqlite::Result<T>;

/// Whether an error means the file itself is unusable.
pub(super) fn damaged(error: &rusqlite::Error) -> bool {
    use rusqlite::ErrorCode::{DatabaseCorrupt, NotADatabase};
    match error {
        rusqlite::Error::SqliteFailure(failure, message) => {
            matches!(failure.code, DatabaseCorrupt | NotADatabase)
                || message
                    .as_deref()
                    .is_some_and(|m| m.contains("no such table"))
        }
        _ => false,
    }
}

pub(super) fn path(root: &Path) -> PathBuf {
    root.join(FILE)
}

fn configure(conn: &Connection) -> Result<()> {
    conn.busy_timeout(std::time::Duration::from_secs(5))?;
    conn.pragma_update(None, "cache_size", -CACHE_KIB)
}

fn configure_writer(conn: &Connection) -> Result<()> {
    configure(conn)?;
    conn.pragma_update(None, "journal_mode", "WAL")?;
    conn.pragma_update(None, "synchronous", "NORMAL")?;
    conn.pragma_update(None, "journal_size_limit", 16 * 1024 * 1024)?;
    // What a deleted chat said is overwritten, not just marked as free.
    conn.pragma_update(None, "secure_delete", true)
}

/// The writing side. One per file, on the index's own thread.
pub(super) struct Index {
    conn: Connection,
}

impl Index {
    /// Open the file, or start an empty one when there is none to use. Any
    /// other error, such as a full disk, says nothing about the file: it is kept.
    pub fn open(root: &Path) -> Result<Self> {
        match Self::open_existing(root) {
            Ok(Some(index)) => Ok(index),
            Ok(None) => Self::create(root),
            Err(error) if damaged(&error) => {
                tracing::warn!(%error, "chat search index damaged; rebuilding");
                Self::create(root)
            }
            Err(error) => Err(error),
        }
    }

    fn open_existing(root: &Path) -> Result<Option<Self>> {
        let file = path(root);
        if !file.exists() {
            return Ok(None);
        }
        let conn = Connection::open(&file)?;
        let version: i64 = conn.pragma_query_value(None, "user_version", |row| row.get(0))?;
        if version != VERSION {
            tracing::info!(
                version,
                "chat search index is from another version; rebuilding"
            );
            return Ok(None);
        }
        configure_writer(&conn)?;
        Ok(Some(Self { conn }))
    }

    /// Replace whatever is there with an empty index.
    pub fn create(root: &Path) -> Result<Self> {
        let file = path(root);
        for suffix in ["", "-wal", "-shm"] {
            let mut name = file.clone().into_os_string();
            name.push(suffix);
            if let Err(error) = std::fs::remove_file(&name)
                && error.kind() != std::io::ErrorKind::NotFound
            {
                tracing::warn!(%error, "old chat search index not removed");
            }
        }
        let conn = Connection::open(&file)?;
        configure_writer(&conn)?;
        // The version lands with the tables: a crash between them would
        // otherwise leave a file that opens and then fails every search.
        conn.execute_batch(&format!(
            "BEGIN; {SCHEMA} PRAGMA user_version = {VERSION}; COMMIT;"
        ))?;
        Ok(Self { conn })
    }

    /// Every indexed chat with the snapshot version it was read at.
    pub fn chats(&self) -> Result<HashMap<String, i64>> {
        self.conn
            .prepare("SELECT chat_id, version FROM chats")?
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect()
    }

    /// Bring a chat's passages in line with its messages, writing only the
    /// ones that changed.
    pub fn update(
        &mut self,
        chat: &str,
        version: i64,
        entries: &[SessionMessageEntry],
    ) -> Result<()> {
        let tx = self.conn.transaction()?;
        let mut old: HashMap<(String, String), (i64, i64)> = tx
            .prepare("SELECT message_id, part_id, id, hash FROM passages WHERE chat_id = ?1")?
            .query_map([chat], |row| {
                Ok(((row.get(0)?, row.get(1)?), (row.get(2)?, row.get(3)?)))
            })?
            .collect::<Result<_>>()?;
        let mut seen = HashSet::new();
        for passage in entries.iter().flat_map(passages) {
            let key = (passage.message.to_owned(), passage.part.to_owned());
            let hash = passage.hash();
            let known = old.remove(&key);
            if !seen.insert(key) {
                continue;
            }
            if let Some((id, known)) = known {
                if known == hash {
                    continue;
                }
                remove_passage(&tx, id)?;
            }
            tx.prepare_cached(
                "INSERT INTO passages (chat_id, message_id, part_id, author, at, hash, text)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            )?
            .execute(params![
                chat,
                passage.message,
                passage.part,
                passage.author == MessageAuthor::User,
                passage.at,
                hash,
                passage.text
            ])?;
            let id = tx.last_insert_rowid();
            let Columns { prose, code, inner } = columns(&passage.text);
            tx.prepare_cached(
                "INSERT INTO passage_words (rowid, prose, code, inner) VALUES (?1, ?2, ?3, ?4)",
            )?
            .execute(params![id, prose, code, inner])?;
        }
        for (id, _) in old.into_values() {
            remove_passage(&tx, id)?;
        }
        tx.execute(
            "INSERT INTO chats (chat_id, version) VALUES (?1, ?2)
             ON CONFLICT(chat_id) DO UPDATE SET version = excluded.version",
            params![chat, version],
        )?;
        tx.commit()
    }

    /// `true` when the chat was indexed: [`Self::erase`] finishes the job. It
    /// may have no passages left, and still the words of earlier ones.
    pub fn remove(&mut self, chat: &str) -> Result<bool> {
        let tx = self.conn.transaction()?;
        tx.execute(
            "DELETE FROM passage_words WHERE rowid IN (SELECT id FROM passages WHERE chat_id = ?1)",
            [chat],
        )?;
        tx.execute("DELETE FROM passages WHERE chat_id = ?1", [chat])?;
        let removed = tx.execute("DELETE FROM chats WHERE chat_id = ?1", [chat])? > 0;
        if removed {
            tx.execute("INSERT OR IGNORE INTO erasing VALUES (1)", [])?;
        }
        tx.commit()?;
        Ok(removed)
    }

    /// Rewrite some of the word table without the words of deleted chats,
    /// which it otherwise only marks as deleted. `true` while there is more.
    pub fn erase(&mut self) -> Result<bool> {
        let count = |sql| self.conn.query_row(sql, [], |row| row.get::<_, i64>(0));
        if count("SELECT count(*) FROM erasing")? == 0 {
            return Ok(false);
        }
        let before = count("SELECT total_changes()")?;
        self.conn.execute(
            "INSERT INTO passage_words (passage_words, rank) VALUES ('merge', ?1)",
            [-ERASE_PAGES],
        )?;
        // The statement itself is one change; pages it wrote are more.
        if count("SELECT total_changes()")? - before > 1 {
            return Ok(true);
        }
        // The log has the old pages too. A search reading it now is soon done.
        if count("PRAGMA wal_checkpoint(TRUNCATE)")? != 0 {
            return Ok(true);
        }
        self.conn.execute("DELETE FROM erasing", [])?;
        Ok(false)
    }
}

fn remove_passage(conn: &Connection, id: i64) -> Result<()> {
    conn.prepare_cached("DELETE FROM passage_words WHERE rowid = ?1")?
        .execute([id])?;
    conn.prepare_cached("DELETE FROM passages WHERE id = ?1")?
        .execute([id])?;
    Ok(())
}

/// One text part of a message: what a hit points at.
struct Passage<'a> {
    message: &'a str,
    part: &'a str,
    author: MessageAuthor,
    at: i64,
    text: Cow<'a, str>,
}

impl Passage<'_> {
    fn hash(&self) -> i64 {
        let mut hasher = DefaultHasher::new();
        (self.at, &self.text).hash(&mut hasher);
        hasher.finish() as i64
    }
}

/// The start of a part's text that is kept.
fn kept(text: &str) -> &str {
    let mut end = text.len().min(TEXT_MAX);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].trim()
}

/// The user's text and the agent's prose. Tool calls and their output,
/// reasoning, errors and cards are left out: see `internal-docs/chat-search.md`.
fn passages(entry: &SessionMessageEntry) -> impl Iterator<Item = Passage<'_>> {
    let author = match entry.role {
        MessageRole::User => Some(MessageAuthor::User),
        MessageRole::Assistant => Some(MessageAuthor::Agent),
        MessageRole::System => None,
    };
    entry.parts.iter().filter_map(move |part| {
        let MessagePart::Text { id, text } = part else {
            return None;
        };
        let text = if author == Some(MessageAuthor::User) {
            // The list of attached files is written after the user's own words.
            Cow::Owned(kept(&message_attachments::parse(text).text).to_owned())
        } else {
            Cow::Borrowed(kept(text))
        };
        (!text.is_empty()).then_some(Passage {
            message: &entry.id,
            part: id,
            author: author?,
            at: entry.created_at,
            text,
        })
    })
}

pub(super) struct Candidate {
    id: i64,
    pub chat: String,
    pub message: String,
    pub part: String,
    pub author: MessageAuthor,
    pub at: i64,
    /// Higher is better.
    pub score: f64,
}

/// The searching side, on its own connection: readers never wait for the
/// index to be written.
pub(super) struct Reader {
    conn: Connection,
}

impl Reader {
    pub fn open(root: &Path) -> Result<Self> {
        let conn = Connection::open_with_flags(
            path(root),
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        configure(&conn)?;
        Ok(Self { conn })
    }

    /// Stops a search from another thread.
    pub fn interrupt_handle(&self) -> InterruptHandle {
        self.conn.get_interrupt_handle()
    }

    /// The best text matches, and their texts as they were at that moment:
    /// one read transaction, so indexing meanwhile takes nothing away. Only
    /// `chats` are considered: others would use up the limit.
    pub fn search<'a>(
        &self,
        expression: &str,
        chats: impl Iterator<Item = &'a String>,
    ) -> Result<(Vec<Candidate>, Texts<'_>)> {
        let chats = serde_json::Value::from_iter(chats.map(String::as_str)).to_string();
        let texts = Texts(self.conn.unchecked_transaction()?);
        // Prose counts most; a word inside an identifier or a code block is
        // a weaker sign that the message is about it. The share per chat
        // comes before the limit, or a few long chats would hide the rest.
        let found = texts
            .0
            .prepare_cached(
                "WITH hit AS MATERIALIZED (
                     SELECT * FROM (
                         SELECT rowid AS id, bm25(passage_words, 1.0, 0.3, 0.5) AS score
                         FROM passage_words WHERE passage_words MATCH ?1
                         ORDER BY rowid LIMIT ?4
                     ) UNION SELECT * FROM (
                         SELECT rowid AS id, bm25(passage_words, 1.0, 0.3, 0.5) AS score
                         FROM passage_words WHERE passage_words MATCH ?1
                         ORDER BY rowid DESC LIMIT ?4
                     )
                 ), placed AS (
                     SELECT p.id, p.chat_id, p.message_id, p.part_id, p.author, p.at, hit.score,
                            row_number() OVER (PARTITION BY p.chat_id ORDER BY hit.score) AS place
                     FROM hit CROSS JOIN passages p ON p.id = hit.id
                     WHERE p.chat_id IN (SELECT value FROM json_each(?5))
                 )
                 SELECT id, chat_id, message_id, part_id, author, at, score
                 FROM placed WHERE place <= ?2 ORDER BY score LIMIT ?3",
            )?
            .query_map(
                params![expression, PER_CHAT, CANDIDATES, RANKED, chats],
                |row| {
                    Ok(Candidate {
                        id: row.get(0)?,
                        chat: row.get(1)?,
                        message: row.get(2)?,
                        part: row.get(3)?,
                        author: if row.get(4)? {
                            MessageAuthor::User
                        } else {
                            MessageAuthor::Agent
                        },
                        at: row.get(5)?,
                        score: -row.get::<_, f64>(6)?,
                    })
                },
            )?
            .collect::<Result<_>>()?;
        Ok((found, texts))
    }
}

/// The texts of one search's candidates.
pub(super) struct Texts<'a>(rusqlite::Transaction<'a>);

impl Texts<'_> {
    pub fn get(&self, hit: &Candidate) -> Result<String> {
        self.0
            .prepare_cached("SELECT text FROM passages WHERE id = ?1")?
            .query_row([hit.id], |row| row.get(0))
    }
}
