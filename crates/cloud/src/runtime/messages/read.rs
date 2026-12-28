//! A conversation's messages as every app shows them: the records read of
//! the message routes, and the receipt a request answers.
use super::*;
use crate::db::message_rows::{List, columns};
use crate::store::computers::Told;
use state::{Attempt, Facts, state_of};
use std::{collections::HashMap, sync::Arc};
use zuse_protocol::cloud_task_commands::{Input, MessageRecord, MessageState};
use zuse_protocol::failure_class::FailureClass;
use zuse_protocol::messages::{
    Intent, MAX_READ, Paused, RECENT_FINISHED, ReadQuery, Receipt, Records, SettingsView,
};

/// A message and its latest attempt, each as [`List::row`] takes it.
type Columns = (
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
);

/// A message with its latest attempt, whether an earlier message of its
/// conversation still waits, and whether the conversation has a turn going.
fn with_attempt(columns: &str, chosen: &str) -> String {
    format!("SELECT {columns},
      EXISTS(SELECT 1 FROM zuse_rust_task_command_queue b WHERE b.workspace_id=q.workspace_id AND b.session_id=q.session_id AND b.state='queued' AND (b.position,b.queue_id)<(q.position,q.queue_id)),
      EXISTS(SELECT 1 FROM zuse_rust_task_command_execution r WHERE r.workspace_id=q.workspace_id AND r.session_id=q.session_id AND r.message_id IS NOT NULL AND r.state IN ('queued','starting','running','waiting-input'))
     FROM zuse_rust_task_command_queue q LEFT JOIN zuse_rust_task_command_execution e ON e.workspace_id=q.workspace_id AND e.command_id=q.claimed_command_id
     WHERE q.workspace_id=$1 AND q.session_id=$2 AND {chosen}")
}

/// The rows of [`tell_turns`] for the computers `$1`. The states sort as they
/// count: running before waiting for a person. However long a conversation is,
/// each part reads one end of an index (0119).
pub(in crate::runtime) const TURNS: &str = "SELECT w.at,
          (SELECT min(e.state) FROM zuse_rust_task_command_execution e WHERE e.workspace_id=w.id AND e.message_id IS NOT NULL AND e.state IN ('running','waiting-input')),
          GREATEST((SELECT max(q.created_at) FROM zuse_rust_task_command_queue q WHERE q.workspace_id=w.id AND q.ciphertext<>''),
                   last.finished_at),
          last.state,last.error_code
         FROM unnest($1::text[]) WITH ORDINALITY w(id,at)
         LEFT JOIN LATERAL (SELECT e.finished_at,e.state,e.error_code FROM zuse_rust_task_command_execution e WHERE e.workspace_id=w.id AND e.message_id IS NOT NULL AND e.finished_at IS NOT NULL ORDER BY e.finished_at DESC LIMIT 1) last ON true";

/// What [`TURNS`] says of one computer: `turn`, `last`, `state`, `code`.
pub(crate) type Said = (Option<String>, Option<i64>, Option<String>, Option<String>);

/// Write what the messages of each computer say into its row of a chat list:
/// `turn`, while one of its conversations has a turn that runs (`running`) or
/// waits for a person (`waiting-input`), `lastMessageAt`, when a message was
/// last accepted or ended, and `lastTurn`, how the last one that ended did:
/// the `state` and `outcomeCode` its record has. One that runs again by itself
/// has not ended. One query for the whole list, which sends only the answers
/// that differ from those held for `owner` (EGRESS-1).
pub(crate) async fn tell_turns(
    pool: &sqlx::PgPool,
    held: &crate::db::held::Held<Arc<HashMap<String, Told<Said>>>>,
    owner: &str,
    list: &mut [Value],
) -> Result<(), ApiError> {
    if list.is_empty()
        || !crate::db::schema::present(
            pool,
            "SELECT to_regclass('zuse_rust_message_events') IS NOT NULL",
        )
        .await?
    {
        return Ok(());
    }
    let ids: Vec<String> = list
        .iter()
        .map(|row| row["workspaceId"].as_str().unwrap_or_default().to_owned())
        .collect();
    let mut told = held.get(owner).unwrap_or_default();
    let seen: Vec<Option<&str>> = ids
        .iter()
        .map(|id| told.get(id).map(|told| told.seen.as_str()))
        .collect();
    type Changed = (
        i64,
        Option<String>,
        Option<i64>,
        Option<String>,
        Option<String>,
        String,
    );
    let changed: Vec<Changed> = sqlx::query_as(&format!(
        "SELECT n.* FROM (SELECT t.*,md5(ROW(t.turn,t.last,t.state,t.code)::text) AS seen FROM ({TURNS}) t(at,turn,last,state,code)) n JOIN unnest($2::text[]) WITH ORDINALITY h(seen,at) ON h.at=n.at WHERE h.seen IS DISTINCT FROM n.seen"
    ))
    .bind(&ids)
    .bind(&seen)
    .fetch_all(pool)
    .await?;
    if !changed.is_empty() {
        let now = Arc::make_mut(&mut told);
        for (at, turn, last, state, code, seen) in changed {
            let said = (turn, last, state, code);
            now.insert(ids[at as usize - 1].clone(), Told { seen, said });
        }
        let bytes = told.len() * 256;
        held.put(owner, told.clone(), bytes);
    }
    for (row, id) in list.iter_mut().zip(&ids) {
        let Some(Told {
            said: (turn, last, state, code),
            ..
        }) = told.get(id)
        else {
            continue;
        };
        if let Some(turn) = turn {
            row["turn"] = json!(turn);
        }
        if let Some(last) = last {
            row["lastMessageAt"] = json!(last);
        }
        if let Some(state) = state {
            let shown = state_of(&Facts {
                attempt: Some(Attempt {
                    state,
                    delivered: true,
                    code: code.as_deref(),
                }),
                ..Facts::default()
            });
            row["lastTurn"] = json!({"state": shown.state});
            if let Some(code) = outcome_code(shown.state, code.as_deref()) {
                row["lastTurn"]["outcomeCode"] = json!(code);
            }
        }
    }
    Ok(())
}

/// [`state_of`] the stored rows.
fn shown(
    message: Option<&Value>,
    attempt: Option<&Value>,
    behind: bool,
    turn_running: bool,
) -> state::Shown {
    state_of(&Facts {
        row: message.and_then(|message| message["state"].as_str()),
        held: message.and_then(|message| message["held_reason"].as_str()),
        editing: message.is_some_and(|message| message["edit_lease_hash"].is_string()),
        behind,
        turn_running,
        attempt: attempt.map(|attempt| Attempt {
            state: attempt["state"].as_str().unwrap_or_default(),
            delivered: attempt["delivered_at"].is_i64(),
            code: attempt["error_code"].as_str(),
        }),
    })
}

/// Why a message failed or was interrupted, as its class.
fn outcome_code(state: MessageState, code: Option<&str>) -> Option<&'static str> {
    matches!(state, MessageState::Failed | MessageState::Interrupted)
        .then(|| FailureClass::from_error_code(code))
        .flatten()
        .map(|class| class.as_str())
}

/// An id that was cancelled before its message arrived: it says nothing.
fn tombstone(message: &Value) -> bool {
    message["state"] == "deleted" && message["ciphertext"] == ""
}

impl RuntimeControl {
    /// One stored message as its record. `None` for one nobody can open: it
    /// must not take the read with it.
    fn record_of(
        &self,
        row: &Value,
        session: &str,
        message: Option<&Value>,
        attempt: Option<&Value>,
        behind: bool,
        turn_running: bool,
    ) -> Result<Option<MessageRecord>, ApiError> {
        let id = required(row, "workspace_id")?;
        let Some(source) = message.or(attempt) else {
            return Ok(None);
        };
        let opened = match message {
            Some(message) if tombstone(message) => Ok(Input::text(String::new())),
            Some(message) => self.open_queue_input(row, session, message),
            None => self.open_presentation(required(row, "account_id")?, id, session, source),
        };
        let input = match opened {
            Ok(input) => input,
            Err(error) => {
                tracing::warn!(workspace = %id, message_id = %source["message_id"], code = error.code, "Message record left out: it can't be opened");
                return Ok(None);
            }
        };
        let at = |row: Option<&Value>, key: &str| row.and_then(|row| row[key].as_i64());
        let waiting = message.filter(|message| message["state"] == "queued");
        let code = attempt.and_then(|attempt| attempt["error_code"].as_str());
        let shown = shown(message, attempt, behind, turn_running);
        let origin = message.and_then(|message| message["origin"].as_str());
        // Nobody wrote it, so nobody is asked about it.
        let internal = origin.is_some_and(zuse_protocol::messages::origin::internal);
        Ok(Some(MessageRecord {
            message_id: required(source, "message_id")?.to_owned(),
            session_id: session.to_owned(),
            state: shown.state,
            held_reason: shown.held.map(str::to_owned),
            outcome_code: outcome_code(shown.state, code).map(str::to_owned),
            waiting_for_person: shown.waiting_for_person,
            attempt: at(message, "attempt")
                .and_then(|attempt| u32::try_from(attempt).ok())
                .unwrap_or(1),
            retry_cause: message
                .and_then(|message| message["retry_cause"].as_str())
                .map(str::to_owned),
            notice_open: attempt.is_some_and(|attempt| attempt["notice_open"] == true) && !internal,
            can_retry: message.is_some()
                && !internal
                && !input.as_goal
                && matches!(
                    shown.state,
                    MessageState::Failed | MessageState::Interrupted
                ),
            revision: at(message, "record_revision").unwrap_or(0),
            position: at(waiting, "position"),
            queue_id: waiting
                .and_then(|message| message["queue_id"].as_str())
                .map(str::to_owned),
            turn_id: attempt
                .and_then(|attempt| attempt["turn_id"].as_str())
                .map(str::to_owned),
            accepted_at: at(Some(source), "created_at").unwrap_or_default(),
            delivered_at: at(attempt, "delivered_at"),
            started_at: at(attempt, "started_at"),
            finished_at: at(attempt, "finished_at").or(at(message, "cancelled_at")),
            input,
            origin: origin.map(str::to_owned),
            // Where it was placed: sent to wait for the turn to end, or
            // waiting behind a turn or an earlier message all the same.
            intent: if message.is_some_and(|message| message["hold_for_turn_end"] == true)
                || (waiting.is_some() && (behind || turn_running))
            {
                Intent::Queue
            } else {
                Intent::Run
            },
            settings_kept: message
                .and_then(|message| message["settings_kept"].as_str())
                .map(str::to_owned),
        }))
    }

    /// Nobody can run a message again whose files are gone.
    async fn files_kept_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        id: &str,
        records: &mut [MessageRecord],
    ) -> Result<(), ApiError> {
        let files: Vec<&str> = records
            .iter()
            .filter(|record| record.can_retry)
            .flat_map(|record| &record.input.attachments)
            .map(|file| file.asset_id.as_str())
            .collect();
        if files.is_empty() {
            return Ok(());
        }
        let kept: Vec<String> = sqlx::query_scalar("SELECT asset_id FROM zuse_rust_launch_assets WHERE workspace_id=$1 AND asset_id=ANY($2) AND state='ready'")
            .bind(id).bind(&files).fetch_all(&mut **tx).await?;
        for record in records {
            let files = &record.input.attachments;
            record.can_retry &= files.iter().all(|file| kept.contains(&file.asset_id));
        }
        Ok(())
    }

    /// The conversation's newest settled messages ([`MessageRecord::settled`])
    /// and the others, in the order they were sent: every one that is not
    /// over, and those that ended without running, whose text is only here. A
    /// message from before every message had a row is read from its attempt.
    /// An id cancelled before its message arrived is nobody's record: it is
    /// not here.
    pub(in crate::runtime) async fn message_records_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        row: &Value,
        session: &str,
    ) -> Result<Vec<MessageRecord>, ApiError> {
        if !super::super::task_commands::command_mode(row) {
            return Ok(vec![]);
        }
        let id = required(row, "workspace_id")?;
        let mut list = List::of(id, session);
        let answered: Vec<Columns> = sqlx::query_as(concat!("WITH newest AS (SELECT queue_id FROM zuse_rust_task_command_queue WHERE workspace_id=$1 AND session_id=$2 AND (state<>'deleted' OR (cancelled_at IS NOT NULL AND ciphertext<>'')) ORDER BY state IN ('queued','carried') DESC,created_at DESC,queue_id DESC LIMIT $3+(SELECT count(*) FROM zuse_rust_task_command_queue WHERE workspace_id=$1 AND session_id=$2 AND state IN ('queued','carried'))),
             unrun AS (SELECT q.queue_id FROM zuse_rust_task_command_queue q JOIN zuse_rust_task_command_execution e ON e.workspace_id=q.workspace_id AND e.command_id=q.claimed_command_id WHERE q.workspace_id=$1 AND q.session_id=$2 AND q.state<>'deleted' AND e.state IN ('failed','outcome-unknown') AND (e.notice_open OR e.started_at IS NULL) AND (q.origin IS NULL OR q.origin<>ALL($5)) ORDER BY q.created_at DESC,q.queue_id DESC LIMIT $4),
             earlier AS (SELECT command_id FROM zuse_rust_task_command_execution e WHERE workspace_id=$1 AND session_id=$2 AND message_id IS NOT NULL AND NOT EXISTS(SELECT 1 FROM zuse_rust_task_command_queue q WHERE q.workspace_id=e.workspace_id AND q.session_id=e.session_id AND (q.message_id=e.message_id OR q.claimed_command_id=e.command_id)) ORDER BY created_at DESC,command_id DESC LIMIT $3)
             SELECT ", columns!("q", "$6"), ",", columns!("e", "$6"), " FROM zuse_rust_task_command_queue q LEFT JOIN zuse_rust_task_command_execution e ON e.workspace_id=q.workspace_id AND e.command_id=q.claimed_command_id
             WHERE q.workspace_id=$1 AND q.session_id=$2 AND q.queue_id IN (SELECT queue_id FROM newest UNION SELECT queue_id FROM unrun)
             UNION ALL SELECT NULL::text,NULL::text,", columns!("e", "$6"), " FROM zuse_rust_task_command_execution e WHERE e.workspace_id=$1 AND e.command_id IN (SELECT command_id FROM earlier)"))
            .bind(id).bind(session).bind(RECENT_FINISHED as i64).bind(MAX_READ as i64).bind(&zuse_protocol::messages::origin::INTERNAL[..]).bind(list.versions()).fetch_all(&mut **tx).await?;
        let mut stored = Vec::with_capacity(answered.len());
        for (of_message, message, of_attempt, attempt) in answered {
            stored.push((
                list.row(of_message, message)?,
                list.row(of_attempt, attempt)?,
            ));
        }
        list.keep();
        let first = stored
            .iter()
            .filter_map(|(message, _)| message.as_ref())
            .filter(|message| message["state"] == "queued")
            .map(|message| (message["position"].as_i64(), message["queue_id"].as_str()))
            .min();
        let turn_running = stored.iter().any(|(_, attempt)| {
            attempt.as_ref().is_some_and(|attempt| {
                matches!(
                    attempt["state"].as_str(),
                    Some("queued" | "starting" | "running" | "waiting-input")
                )
            })
        });
        let mut records = Vec::with_capacity(stored.len());
        for (message, attempt) in &stored {
            let behind = message.as_ref().is_some_and(|message| {
                message["state"] == "queued"
                    && first != Some((message["position"].as_i64(), message["queue_id"].as_str()))
            });
            records.extend(self.record_of(
                row,
                session,
                message.as_ref(),
                attempt.as_ref(),
                behind,
                turn_running,
            )?);
        }
        self.files_kept_tx(tx, id, &mut records).await?;
        records.sort_by_key(|record| {
            // What waits comes last, in the order it will be sent.
            (
                record.position.is_some(),
                record.position,
                record.accepted_at,
            )
        });
        let settled = records.iter().filter(|record| record.settled()).count();
        let mut old = settled.saturating_sub(RECENT_FINISHED);
        records.retain(|record| {
            let dropped = old > 0 && record.settled();
            old -= usize::from(dropped);
            !dropped
        });
        Ok(records)
    }

    /// The records read of the message routes
    /// ([`zuse_protocol::messages::ReadQuery`]).
    pub async fn message_records(
        &self,
        id: &str,
        access: &crate::access::Access,
        session: &str,
        query: &ReadQuery,
    ) -> Result<Records, ApiError> {
        if !super::super::task_commands::validation::id(session) {
            return Err(ApiError::bad_request("cloud_task_command_identity_invalid"));
        }
        let fresh = self
            .scope_chat_actor(id, access, crate::access::ChatOperation::Read)
            .await?;
        let mut tx = self.pool.begin().await?;
        // Not read-only: reading the settings may repair the stored policy.
        sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ")
            .execute(&mut *tx)
            .await?;
        let row = self
            .task_read_workspace_tx(&mut tx, id, fresh.as_ref().map_or(access, |(a, _)| a))
            .await?;
        if fresh.is_some_and(|(_, policy)| !policy.matches(&row)) {
            return Err(ApiError::conflict("workspace_sharing_changed"));
        }
        let records = self.records_tx(&mut tx, &row, session, query).await?;
        tx.commit().await?;
        Ok(records)
    }

    /// One snapshot: the computer's revision is read with the records, and a
    /// change commits in the order of its revision (the mailbox row stays
    /// locked until then), so every change up to `revision` is in it.
    async fn records_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        row: &Value,
        session: &str,
        query: &ReadQuery,
    ) -> Result<Records, ApiError> {
        let id = required(row, "workspace_id")?;
        // A wrong id is never read as an empty chat. A conversation is known
        // from the moment it is opened or its computer is created, before it
        // has a message.
        if super::super::task_commands::command_mode(row)
            && !self.conversation_known_tx(tx, row, session).await?
        {
            return Err(ApiError::not_found("cloud_task_session_not_registered"));
        }
        let now: i64 = sqlx::query_scalar(
            "SELECT COALESCE((SELECT revision FROM zuse_rust_mailboxes WHERE workspace_id=$1),0)",
        )
        .bind(id)
        .fetch_one(&mut **tx)
        .await?;
        let limit = query.limit.unwrap_or(MAX_READ).clamp(1, MAX_READ);
        let ids: Option<Vec<&str>> = query.ids.as_deref().map(|ids| {
            ids.split(',')
                .filter(|id| !id.is_empty())
                .take(MAX_READ)
                .collect()
        });
        let (mut revision, mut more) = (now, false);
        let records = if query.since.is_none() && ids.is_none() {
            self.message_records_tx(tx, row, session).await?
        } else {
            // By change when asked what changed, else as they were sent. An
            // id cancelled before its message arrived is here only by name.
            type Changed = (
                Option<String>,
                Option<String>,
                Option<String>,
                Option<String>,
                bool,
                bool,
            );
            let mut list = List::of(id, session);
            let answered: Vec<Changed> = sqlx::query_as(&with_attempt(concat!(columns!("q", "$7"), ",", columns!("e", "$7")), "q.record_revision>$3 AND ($4::text[] IS NULL OR q.message_id=ANY($4)) AND ($4::text[] IS NOT NULL OR NOT (q.state='deleted' AND q.ciphertext='')) ORDER BY CASE WHEN $5 THEN q.record_revision END,q.created_at,q.queue_id LIMIT $6"))
                .bind(id).bind(session).bind(query.since.unwrap_or(-1)).bind(&ids).bind(query.since.is_some()).bind(limit as i64 + 1).bind(list.versions())
                .fetch_all(&mut **tx).await?;
            let mut stored = Vec::with_capacity(answered.len());
            for (of_message, message, of_attempt, attempt, behind, turn_running) in answered {
                let Some(message) = list.row(of_message, message)? else {
                    continue;
                };
                let attempt = list.row(of_attempt, attempt)?;
                stored.push((message, attempt, behind, turn_running));
            }
            list.keep();
            more = stored.len() > limit;
            let mut records = Vec::with_capacity(limit);
            for (message, attempt, behind, turn_running) in stored.iter().take(limit) {
                if more && query.since.is_some() {
                    revision = message["record_revision"].as_i64().unwrap_or(revision);
                }
                records.extend(self.record_of(
                    row,
                    session,
                    Some(message),
                    attempt.as_ref(),
                    *behind,
                    *turn_running,
                )?);
            }
            self.files_kept_tx(tx, id, &mut records).await?;
            records
        };
        let settings = self
            .settings_view_tx(tx, row, session)
            .await?
            .unwrap_or_else(|| SettingsView {
                session_id: session.to_owned(),
                settings: None,
                account: None,
                revision: 0,
                changed_by: None,
                changed_at: None,
                fixed: vec![],
            });
        let paused: bool = sqlx::query_scalar("SELECT COALESCE((SELECT queue_paused FROM zuse_rust_task_command_sessions WHERE workspace_id=$1 AND session_id=$2),false)")
            .bind(id).bind(session).fetch_one(&mut **tx).await?;
        Ok(Records {
            records,
            revision,
            more,
            settings,
            paused: paused.then(Paused::default),
        })
    }

    /// What a request answers about the message it named by its message or
    /// queue id.
    pub(in crate::runtime) async fn message_receipt_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        workspace: &str,
        session: &str,
        key: &str,
    ) -> Result<Option<Receipt>, ApiError> {
        let found: Option<(Value, Option<Value>, bool, bool)> = sqlx::query_as(&with_attempt(
            "to_jsonb(q)-'ciphertext',to_jsonb(e)-'presentation_ciphertext'",
            "(q.message_id=$3 OR q.queue_id=$3) ORDER BY q.message_id=$3 DESC LIMIT 1",
        ))
        .bind(workspace)
        .bind(session)
        .bind(key)
        .fetch_optional(&mut **tx)
        .await?;
        let Some((message, attempt, behind, turn_running)) = found else {
            return Ok(None);
        };
        let shown = shown(Some(&message), attempt.as_ref(), behind, turn_running);
        let message_id = required(&message, "message_id")?;
        Ok(Some(Receipt {
            message_id: message_id.to_owned(),
            state: shown.state,
            held_reason: shown.held.map(str::to_owned),
            attempt: message["attempt"]
                .as_i64()
                .and_then(|attempt| u32::try_from(attempt).ok())
                .unwrap_or(1),
            revision: message["record_revision"].as_i64().unwrap_or(0),
            reference: Some(reference(message_id)),
            settings_kept: message["settings_kept"].as_str().map(str::to_owned),
        }))
    }
}
