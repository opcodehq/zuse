//! The stored timeline of each message (`zuse_rust_message_events`,
//! migration 0118): write an event, read a message's timeline, find
//! messages that sit where none should, and remove old rows.
//!
//! Nothing here decides anything about a message. A write that fails is
//! logged and dropped; it never fails the transition it describes.

use crate::{Event, Ids, code, reference};
use serde::Serialize;
use sqlx::{Acquire, PgConnection, PgExecutor, Row};

pub const MIGRATION: &str = include_str!("../../cloud/migrations/0118_message_events.sql");
/// Rows older than this are removed.
pub const RETENTION_MS: i64 = 30 * 24 * 60 * 60 * 1000;
const MAX_ID: usize = 512;
const MAX_DETAIL: usize = 1024;

/// Extra facts about an event: numbers, flags and id-shaped words under fixed
/// names. There is no way to put free text in, so message text, file names
/// and URLs cannot reach the table through it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Detail(serde_json::Map<String, serde_json::Value>);

impl Detail {
    pub fn new() -> Self {
        Self::default()
    }

    /// A size, count or position.
    pub fn number(mut self, name: &'static str, value: i64) -> Self {
        self.0.insert(name.to_owned(), value.into());
        self
    }

    pub fn flag(mut self, name: &'static str, value: bool) -> Self {
        self.0.insert(name.to_owned(), value.into());
        self
    }

    /// An id, a state or a code: letters, digits and `_ . : @ -`, at most
    /// 128 characters. Anything else is recorded as not recordable.
    pub fn word(mut self, name: &'static str, value: &str) -> Self {
        let value = if word(value) { value } else { "not-recordable" };
        self.0.insert(name.to_owned(), value.into());
        self
    }

    fn json(&self) -> serde_json::Value {
        let value = serde_json::Value::Object(self.0.clone());
        if value.to_string().len() > MAX_DETAIL {
            return serde_json::json!({"dropped": true});
        }
        value
    }
}

fn word(value: &str) -> bool {
    (1..=128).contains(&value.len())
        && value.bytes().all(|byte| {
            byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b':' | b'@' | b'-')
        })
}

/// One event to store. `at_ms` is the caller's clock.
#[derive(Clone, Debug)]
pub struct Record<'a> {
    pub ids: Ids<'a>,
    pub at_ms: i64,
    pub event: Event,
    pub code: Option<&'a str>,
    pub duration_ms: Option<i64>,
    pub detail: Detail,
}

impl<'a> Record<'a> {
    pub fn new(event: Event, ids: Ids<'a>, at_ms: i64) -> Self {
        Self {
            ids,
            at_ms,
            event,
            code: None,
            duration_ms: None,
            detail: Detail::new(),
        }
    }

    pub fn code(mut self, code: &'a str) -> Self {
        self.code = Some(code);
        self
    }

    pub fn took(mut self, duration_ms: i64) -> Self {
        self.duration_ms = Some(duration_ms);
        self
    }

    pub fn detail(mut self, detail: Detail) -> Self {
        self.detail = detail;
        self
    }
}

#[derive(Debug)]
pub enum Error {
    /// The record names something that is not an id or not a code.
    Invalid(&'static str),
    Database(sqlx::Error),
}

impl std::fmt::Display for Error {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Invalid(what) => write!(formatter, "message event not recordable: {what}"),
            Self::Database(error) => write!(formatter, "message event not stored: {error}"),
        }
    }
}

impl std::error::Error for Error {}

fn id(value: &str, what: &'static str) -> Result<(), Error> {
    if value.is_empty() || value.len() > MAX_ID || value.chars().any(char::is_control) {
        return Err(Error::Invalid(what));
    }
    Ok(())
}

/// Store one event.
pub async fn record<'e>(executor: impl PgExecutor<'e>, record: &Record<'_>) -> Result<(), Error> {
    id(record.ids.workspace, "workspace")?;
    id(record.ids.session, "session")?;
    id(record.ids.message, "message")?;
    if let Some(command) = record.ids.command {
        id(command, "command")?;
    }
    if record.code.is_some_and(|code| !code::valid(code)) {
        return Err(Error::Invalid("code"));
    }
    sqlx::query(
        "INSERT INTO zuse_rust_message_events(workspace_id,session_id,message_id,ref,at,source,event,code,attempt,command_id,duration_ms,detail) \
         VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12)",
    )
    .bind(record.ids.workspace)
    .bind(record.ids.session)
    .bind(record.ids.message)
    .bind(reference::ref_of(record.ids.message))
    .bind(record.at_ms)
    .bind(record.event.source().as_str())
    .bind(record.event.as_str())
    .bind(record.code)
    .bind(record.ids.attempt)
    .bind(record.ids.command)
    .bind(record.duration_ms)
    .bind(record.detail.json())
    .execute(executor)
    .await
    .map(drop)
    .map_err(Error::Database)
}

/// Store one event inside the transaction of the transition it describes,
/// and log it. Runs in a savepoint: when the insert fails (the table is
/// missing on a rolled-back schema, a check refuses the row) the caller's
/// transaction goes on untouched. Returns whether the row was stored.
pub async fn record_in(transaction: &mut PgConnection, event: &Record<'_>) -> bool {
    crate::line::emit(
        event.event,
        event.ids,
        event.code,
        event.duration_ms.and_then(|ms| u64::try_from(ms).ok()),
    );
    let stored = async {
        let mut savepoint = transaction.begin().await.map_err(Error::Database)?;
        match record(&mut *savepoint, event).await {
            Ok(()) => savepoint.commit().await.map_err(Error::Database),
            Err(error) => {
                savepoint.rollback().await.map_err(Error::Database)?;
                Err(error)
            }
        }
    }
    .await;
    match stored {
        Ok(()) => true,
        Err(Error::Invalid(what)) => {
            tracing::warn!(
                event = event.event.as_str(),
                what,
                "message event not recordable"
            );
            false
        }
        Err(Error::Database(error)) => {
            // The kind of failure only: never the statement or its values.
            let sqlstate = error
                .as_database_error()
                .and_then(|error| error.code())
                .map(|code| code.into_owned());
            tracing::warn!(
                event = event.event.as_str(),
                sqlstate = sqlstate.as_deref().unwrap_or("none"),
                "message event not stored"
            );
            false
        }
    }
}

/// A stored event, as the operator read returns it.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Stored {
    pub id: i64,
    pub workspace_id: String,
    pub session_id: String,
    pub message_id: String,
    #[serde(rename = "ref")]
    pub reference: String,
    pub at: i64,
    pub source: String,
    pub event: String,
    pub code: Option<String>,
    pub attempt: Option<i32>,
    pub command_id: Option<String>,
    pub duration_ms: Option<i64>,
    pub detail: serde_json::Value,
}

/// Which events to read.
#[derive(Clone, Copy, Debug)]
pub enum By<'a> {
    Message {
        workspace: &'a str,
        message: &'a str,
    },
    /// What a person read off their screen, as typed.
    Reference(&'a str),
    Conversation {
        workspace: &'a str,
        session: &'a str,
        from_ms: i64,
        to_ms: i64,
    },
    Workspace {
        workspace: &'a str,
        from_ms: i64,
        to_ms: i64,
    },
}

const COLUMNS: &str = "id,workspace_id,session_id,message_id,ref,at,source,event,code,attempt,command_id,duration_ms,detail";

/// Events in the order they were stored, at most `limit` (capped at 5,000).
/// A reference that is not one reads nothing.
pub async fn timeline<'e>(
    executor: impl PgExecutor<'e>,
    by: By<'_>,
    limit: i64,
) -> Result<Vec<Stored>, sqlx::Error> {
    let limit = limit.clamp(1, 5_000);
    let rows = match by {
        By::Message { workspace, message } => {
            sqlx::query(&format!("SELECT {COLUMNS} FROM zuse_rust_message_events WHERE workspace_id=$1 AND message_id=$2 ORDER BY id LIMIT $3"))
                .bind(workspace).bind(message).bind(limit).fetch_all(executor).await?
        }
        By::Reference(typed) => {
            let Some(reference) = reference::parse(typed) else {
                return Ok(Vec::new());
            };
            sqlx::query(&format!("SELECT {COLUMNS} FROM zuse_rust_message_events WHERE ref=$1 ORDER BY id LIMIT $2"))
                .bind(reference).bind(limit).fetch_all(executor).await?
        }
        By::Conversation { workspace, session, from_ms, to_ms } => {
            sqlx::query(&format!("SELECT {COLUMNS} FROM zuse_rust_message_events WHERE workspace_id=$1 AND session_id=$2 AND at BETWEEN $3 AND $4 ORDER BY id LIMIT $5"))
                .bind(workspace).bind(session).bind(from_ms).bind(to_ms).bind(limit).fetch_all(executor).await?
        }
        By::Workspace { workspace, from_ms, to_ms } => {
            sqlx::query(&format!("SELECT {COLUMNS} FROM zuse_rust_message_events WHERE workspace_id=$1 AND at BETWEEN $2 AND $3 ORDER BY id LIMIT $4"))
                .bind(workspace).bind(from_ms).bind(to_ms).bind(limit).fetch_all(executor).await?
        }
    };
    rows.iter()
        .map(|row| {
            Ok(Stored {
                id: row.try_get("id")?,
                workspace_id: row.try_get("workspace_id")?,
                session_id: row.try_get("session_id")?,
                message_id: row.try_get("message_id")?,
                reference: row.try_get("ref")?,
                at: row.try_get("at")?,
                source: row.try_get("source")?,
                event: row.try_get("event")?,
                code: row.try_get("code")?,
                attempt: row.try_get("attempt")?,
                command_id: row.try_get("command_id")?,
                duration_ms: row.try_get("duration_ms")?,
                detail: row.try_get("detail")?,
            })
        })
        .collect()
}

/// How long a message may sit at an event that is not a resting place.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// Accepted, released, retried or waiting on a wake, and not delivered.
    pub undelivered_ms: i64,
    /// Delivered or claimed, and the turn has not started.
    pub unstarted_ms: i64,
    /// A turn that started and neither ended nor asked a question.
    pub running_ms: i64,
    /// How far back to look; older messages are no longer reported.
    pub lookback_ms: i64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            undelivered_ms: 15 * 60 * 1000,
            unstarted_ms: 2 * 60 * 1000,
            running_ms: 8 * 60 * 60 * 1000,
            lookback_ms: 24 * 60 * 60 * 1000,
        }
    }
}

/// What is wrong with a message that sits. The names are alert kinds in
/// `zuse_rust_operator_alerts` and never change.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
pub enum Kind {
    #[serde(rename = "message:not-delivered")]
    NotDelivered,
    #[serde(rename = "message:not-started")]
    NotStarted,
    #[serde(rename = "message:running-too-long")]
    RunningTooLong,
    #[serde(rename = "message:wake-exhausted")]
    WakeExhausted,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NotDelivered => "message:not-delivered",
            Self::NotStarted => "message:not-started",
            Self::RunningTooLong => "message:running-too-long",
            Self::WakeExhausted => "message:wake-exhausted",
        }
    }
}

/// Whether a message whose newest event is `event`, `age_ms` old, is stuck.
/// An event this build does not know (a newer server wrote it) is not.
pub fn classify(event: &str, age_ms: i64, limits: &Limits) -> Option<Kind> {
    let event = Event::parse(event)?;
    if event == Event::WakeExhausted {
        return Some(Kind::WakeExhausted);
    }
    if event.rests() {
        return None;
    }
    let (kind, limit) = match event {
        Event::Delivered | Event::Redelivered | Event::Claimed | Event::RuntimeRestarted => {
            (Kind::NotStarted, limits.unstarted_ms)
        }
        Event::Started | Event::Acted => (Kind::RunningTooLong, limits.running_ms),
        _ => (Kind::NotDelivered, limits.undelivered_ms),
    };
    (age_ms > limit).then_some(kind)
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Stuck {
    pub kind: Kind,
    pub workspace_id: String,
    pub session_id: String,
    pub message_id: String,
    #[serde(rename = "ref")]
    pub reference: String,
    /// The newest event of the message, and its code.
    pub event: String,
    pub code: Option<String>,
    pub since_ms: i64,
}

/// Messages whose newest event is not a resting place and is too old.
/// Events the app reports about itself (`submit_sent`, uploads) are not a
/// message's state and are skipped. Oldest first, at most `limit`.
pub async fn stuck<'e>(
    executor: impl PgExecutor<'e>,
    now_ms: i64,
    limits: &Limits,
    limit: i64,
) -> Result<Vec<Stuck>, sqlx::Error> {
    let resting: Vec<&str> = Event::ALL
        .iter()
        .filter(|event| event.rests() && **event != Event::WakeExhausted)
        .map(|event| event.as_str())
        .collect();
    let rows = sqlx::query(
        "SELECT workspace_id,session_id,message_id,ref,event,code,at FROM (\
           SELECT DISTINCT ON (workspace_id,session_id,message_id) workspace_id,session_id,message_id,ref,event,code,at \
           FROM zuse_rust_message_events WHERE at >= $1 AND source <> 'client' \
           ORDER BY workspace_id,session_id,message_id,id DESC) newest \
         WHERE NOT (event = ANY($2)) ORDER BY at LIMIT $3",
    )
    .bind(now_ms - limits.lookback_ms)
    .bind(&resting)
    .bind(limit.clamp(1, 1_000))
    .fetch_all(executor)
    .await?;
    let mut found = Vec::new();
    for row in rows {
        let event: String = row.try_get("event")?;
        let at: i64 = row.try_get("at")?;
        if let Some(kind) = classify(&event, now_ms - at, limits) {
            found.push(Stuck {
                kind,
                workspace_id: row.try_get("workspace_id")?,
                session_id: row.try_get("session_id")?,
                message_id: row.try_get("message_id")?,
                reference: row.try_get("ref")?,
                event,
                code: row.try_get("code")?,
                since_ms: at,
            });
        }
    }
    Ok(found)
}

/// Make the operator alerts say exactly `stuck`: one open alert per stuck
/// message (kind, subject `workspace/ref`), and every other open `message:`
/// alert resolved. Returns how many are open. Read with
/// `scripts/trace.py alerts`.
pub async fn alert(
    connection: &mut PgConnection,
    stuck: &[Stuck],
    now_ms: i64,
) -> Result<usize, sqlx::Error> {
    let mut subjects = Vec::with_capacity(stuck.len());
    for item in stuck {
        let subject = format!("{}/{}", item.workspace_id, item.reference);
        let minutes = (now_ms - item.since_ms) / 60_000;
        let summary = format!(
            "message {} has been at {} for {minutes} min",
            item.reference, item.event
        );
        let details = serde_json::json!({"workspaceId": item.workspace_id, "sessionId": item.session_id, "messageId": item.message_id,
            "ref": item.reference, "event": item.event, "code": item.code, "sinceMs": item.since_ms});
        tracing::warn!(kind = item.kind.as_str(), workspace = %item.workspace_id, session = %item.session_id, message_id = %item.message_id,
            "ref" = %item.reference, event = %item.event, code = item.code.as_deref().unwrap_or(""), minutes, "Operator alert");
        sqlx::query("INSERT INTO zuse_rust_operator_alerts(kind,subject,summary,details,first_seen_at,last_seen_at) VALUES($1,$2,$3,$4,$5,$5) \
             ON CONFLICT (kind,subject) DO UPDATE SET summary=EXCLUDED.summary,details=EXCLUDED.details,last_seen_at=EXCLUDED.last_seen_at,\
             occurrences=zuse_rust_operator_alerts.occurrences+1,\
             first_seen_at=CASE WHEN zuse_rust_operator_alerts.resolved_at IS NULL THEN zuse_rust_operator_alerts.first_seen_at ELSE EXCLUDED.first_seen_at END,\
             resolved_at=NULL")
            .bind(item.kind.as_str()).bind(&subject).bind(summary).bind(details).bind(now_ms)
            .execute(&mut *connection).await?;
        subjects.push(format!("{}|{subject}", item.kind.as_str()));
    }
    sqlx::query("UPDATE zuse_rust_operator_alerts SET resolved_at=$1 WHERE kind LIKE 'message:%' AND resolved_at IS NULL AND NOT ((kind||'|'||subject) = ANY($2))")
        .bind(now_ms).bind(&subjects).execute(&mut *connection).await?;
    Ok(subjects.len())
}

/// Remove up to `batch` rows older than the retention. Call until it
/// returns 0; each call is one short statement.
pub async fn prune<'e>(
    executor: impl PgExecutor<'e>,
    now_ms: i64,
    batch: i64,
) -> Result<u64, sqlx::Error> {
    sqlx::query("DELETE FROM zuse_rust_message_events WHERE id IN (SELECT id FROM zuse_rust_message_events WHERE at < $1 ORDER BY at LIMIT $2)")
        .bind(now_ms - RETENTION_MS)
        .bind(batch.clamp(1, 10_000))
        .execute(executor)
        .await
        .map(|done| done.rows_affected())
}

#[cfg(test)]
mod tests;
