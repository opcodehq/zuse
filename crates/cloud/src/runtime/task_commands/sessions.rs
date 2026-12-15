//! API-registered conversations render before a guest document/checkpoint exists.
use super::*;
impl RuntimeControl {
    /// A registered conversation's sealed metadata: its title and the agent
    /// settings its latest message ran with (admission keeps them current).
    fn task_session_metadata(&self, row: &Value, session: &Value) -> Result<Value, ApiError> {
        let id = required(row, "workspace_id")?;
        let owner = required(row, "account_id")?;
        let sid = required(session, "session_id")?;
        let Some(cipher) = session["metadata_ciphertext"].as_str() else {
            return Ok(json!({}));
        };
        let plain = self
            .master
            .open_api(&context(owner, id, sid, "session", "metadata"), cipher)
            .map_err(|_| ApiError::unavailable("cloud_task_session_unavailable"))?;
        serde_json::from_slice::<Value>(&plain)
            .map_err(|_| ApiError::unavailable("cloud_task_session_unavailable"))
    }
    fn task_registered_chat(
        &self,
        row: &Value,
        policy: &Policy,
        session: &Value,
    ) -> Result<Value, ApiError> {
        let id = required(row, "workspace_id")?;
        let sid = required(session, "session_id")?;
        if session["thread_id"] != row["chat_id"] {
            return Err(error("cloud_task_session_identity_conflict"));
        }
        let metadata = self.task_session_metadata(row, session)?;
        let sandbox = match policy.runtime_mode {
            zuse_protocol::cloud::CloudRuntimeMode::FullAccess => "danger-full-access",
            zuse_protocol::cloud::CloudRuntimeMode::Auto => "auto",
            _ => "workspace-write",
        };
        let config=metadata.get("config").cloned().unwrap_or_else(||json!({"harness":if policy.agent=="claude"{"claude-code"}else{&policy.agent},"model":policy.initial_model,"reasoning":policy.reasoning,"modelOptions":policy.model_options,"sandbox":sandbox}));
        let at = session["created_at"]
            .as_i64()
            .ok_or_else(|| error("cloud_task_session_invalid"))?;
        let at = chrono::DateTime::<chrono::Utc>::from_timestamp_millis(at)
            .ok_or_else(|| error("cloud_task_session_invalid"))?;
        let chat:zuse_protocol::Chat=serde_json::from_value(json!({"id":sid,"threadId":row["chat_id"],"deviceId":format!("cloud:{id}"),"title":metadata["title"],"archived":session["state"]=="archived","cwd":".","branch":row["branch"],"createdAt":at,"config":config})).map_err(|_|error("cloud_task_session_invalid"))?;
        serde_json::to_value(chat).map_err(|_| error("cloud_task_session_invalid"))
    }
    pub(in crate::runtime) async fn task_registered_session_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        row: &Value,
        session: &str,
    ) -> Result<Option<Value>, ApiError> {
        if !command_mode(row) {
            return Ok(None);
        }
        let entry:Value=sqlx::query_scalar("SELECT to_jsonb(s) FROM zuse_rust_task_command_sessions s WHERE workspace_id=$1 AND session_id=$2").bind(required(row,"workspace_id")?).bind(session).fetch_optional(&mut **tx).await?.ok_or_else(||ApiError::not_found("cloud_task_session_not_registered"))?;
        let (policy, _) = self.task_policy_tx(tx, row).await?;
        let chat = self.task_registered_chat(row, &policy, &entry)?;
        Ok(Some(
            json!({"sessionId":session,"threadId":row["chat_id"],"createdAt":entry["created_at"],"queuePaused":entry["queue_paused"],"chat":chat}),
        ))
    }
    /// The agent settings the latest message in `session` ran with, as
    /// admission recorded them; `None` before one has run or outside
    /// command mode.
    pub(in crate::runtime) async fn task_session_saved_config_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        row: &Value,
        session: &str,
    ) -> Result<Option<Value>, ApiError> {
        if !command_mode(row) {
            return Ok(None);
        }
        let Some(entry):Option<Value>=sqlx::query_scalar("SELECT to_jsonb(s) FROM zuse_rust_task_command_sessions s WHERE workspace_id=$1 AND session_id=$2").bind(required(row,"workspace_id")?).bind(session).fetch_optional(&mut **tx).await? else {
            return Ok(None);
        };
        if entry["thread_id"] != row["chat_id"] {
            return Ok(None);
        }
        let config = self.task_session_metadata(row, &entry)?["config"].clone();
        // Only a complete choice replaces the computer's copy.
        let complete = serde_json::from_value::<zuse_protocol::ChatConfig>(config.clone())
            .is_ok_and(|saved| saved.model.is_some_and(|model| !model.trim().is_empty()));
        Ok(complete.then_some(config))
    }
    pub(in crate::runtime) async fn task_registered_chats_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        row: &Value,
    ) -> Result<Vec<Value>, ApiError> {
        if !command_mode(row) {
            return Ok(vec![]);
        }
        let (policy, _) = self.task_policy_tx(tx, row).await?;
        let entries:Vec<Value>=sqlx::query_scalar("SELECT to_jsonb(s) FROM zuse_rust_task_command_sessions s WHERE workspace_id=$1 AND state='active' ORDER BY created_at DESC,session_id DESC LIMIT 64").bind(required(row,"workspace_id")?).fetch_all(&mut **tx).await?;
        entries
            .iter()
            .map(|entry| self.task_registered_chat(row, &policy, entry))
            .collect()
    }
    pub async fn task_command_sessions(
        &self,
        id: &str,
        access: &Access,
        after: Option<(i64, String)>,
    ) -> Result<Value, ApiError> {
        if after
            .as_ref()
            .is_some_and(|(at, sid)| *at < 0 || !validation::id(sid))
        {
            return Err(ApiError::bad_request("cloud_task_session_cursor_invalid"));
        }
        let fresh = self
            .scope_chat_actor(id, access, crate::access::ChatOperation::Read)
            .await?;
        let authorized = fresh.as_ref().map_or(access, |(access, _)| access);
        let mut tx = self.pool.begin().await?;
        sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
            .execute(&mut *tx)
            .await?;
        let row = self.task_read_workspace_tx(&mut tx, id, authorized).await?;
        if fresh
            .as_ref()
            .is_some_and(|(_, policy)| !policy.matches(&row))
        {
            return Err(ApiError::conflict("workspace_sharing_changed"));
        }
        let (policy, _) = self.task_policy_tx(&mut tx, &row).await?;
        let rows:Vec<Value>=sqlx::query_scalar("SELECT to_jsonb(s) FROM zuse_rust_task_command_sessions s WHERE workspace_id=$1 AND state='active' AND ($2::bigint IS NULL OR (created_at,session_id)<($2,$3)) ORDER BY created_at DESC,session_id DESC LIMIT 65").bind(id).bind(after.as_ref().map(|a|a.0)).bind(after.as_ref().map(|a|a.1.as_str())).fetch_all(&mut *tx).await?;
        let more = rows.len() > 64;
        let rows = &rows[..rows.len().min(64)];
        let chats = rows
            .iter()
            .map(|entry| self.task_registered_chat(&row, &policy, entry))
            .collect::<Result<Vec<_>, _>>()?;
        let next = if more {
            rows.last()
                .map(|last| json!({"createdAt":last["created_at"],"sessionId":last["session_id"]}))
        } else {
            None
        };
        tx.commit().await?;
        Ok(json!({"workspaceId":id,"items":chats,"nextCursor":next}))
    }
}

/// Conversations one computer may register itself.
const MAX_RUNTIME_SESSIONS: i64 = 256;
/// How far ahead of the server a computer's clock may be.
const STARTED_SKEW_MS: i64 = 10 * 60 * 1000;

impl RuntimeControl {
    /// The computer started conversations of its own in its thread (a
    /// Zapper's coordinator and workers). Register them so people can read
    /// and message them like any other conversation. Repeating it is harmless.
    /// Each is registered as it started on the computer (`started`, in ms;
    /// older computers send none): a message to it later carries that same
    /// identity, so the computer binds it to its existing conversation.
    pub async fn runtime_register_sessions(
        &self,
        id: &str,
        credential: &str,
        sessions: &[(String, Option<i64>)],
        now: i64,
    ) -> Result<Value, ApiError> {
        if sessions.is_empty()
            || sessions.len() > 32
            || sessions.iter().any(|(s, started)| {
                s.is_empty()
                    || s.len() > 512
                    || s.chars().any(char::is_control)
                    || started.is_some_and(|t| t <= 0 || t > now + STARTED_SKEW_MS)
            })
        {
            return Err(ApiError::bad_request("cloud_task_session_invalid"));
        }
        let mut tx = self.pool.begin().await?;
        let (row, _, _) = locked_workspace(&mut tx, id).await?;
        super::super::mailbox::runtime_auth(&row, credential, now)?;
        let owner = required(&row, "account_id")?;
        let thread = required(&row, "chat_id")?;
        let existing: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM zuse_rust_task_command_sessions WHERE workspace_id=$1",
        )
        .bind(id)
        .fetch_one(&mut *tx)
        .await?;
        let mut added = 0i64;
        for (session, started) in sessions {
            let known: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM zuse_rust_task_command_sessions WHERE workspace_id=$1 AND session_id=$2)",
            )
            .bind(id)
            .bind(session)
            .fetch_one(&mut *tx)
            .await?;
            if known {
                continue;
            }
            if existing + added >= MAX_RUNTIME_SESSIONS {
                return Err(ApiError::conflict("cloud_task_session_limit"));
            }
            let metadata = self
                .master
                .seal_api(
                    &context(owner, id, session, "session", "metadata"),
                    &json!({}).to_string(),
                )
                .map_err(|_| ApiError::unavailable("cloud_task_command_encryption_failed"))?;
            added += sqlx::query("INSERT INTO zuse_rust_task_command_sessions(workspace_id,session_id,thread_id,state,metadata_ciphertext,created_at) VALUES($1,$2,$3,'active',$4,$5) ON CONFLICT DO NOTHING")
                .bind(id)
                .bind(session)
                .bind(thread)
                .bind(metadata)
                .bind(started.unwrap_or(now))
                .execute(&mut *tx)
                .await?
                .rows_affected() as i64;
        }
        if added > 0 {
            sqlx::query("INSERT INTO zuse_rust_account_event_outbox(owner_id,kind,resource_id,workspace_id,payload,created_at) VALUES($1,'task-command-progress',$2,$3,'{\"commandAdmissionVersion\":2,\"sessionsChanged\":true}'::jsonb,$4)")
                .bind(owner)
                .bind(&sessions[0].0)
                .bind(id)
                .bind(now)
                .execute(&mut *tx)
                .await?;
        }
        tx.commit().await?;
        Ok(json!({"registered": added}))
    }
}
