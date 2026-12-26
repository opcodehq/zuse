//! API-registered conversations render before a guest document/checkpoint exists.
use super::*;

/// The agent settings a conversation runs with, as the server knows them.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::runtime) struct SessionConfig {
    pub config: Value,
    /// Recorded from a message the server admitted, rather than the launch
    /// settings an untouched computer-started conversation runs on.
    pub admitted: bool,
}

/// The one answer to "what does this conversation run with", for every way a
/// turn starts:
/// - a message the server admits (a desktop send, Slack, an automation)
///   records its settings in the conversation's metadata, and the latest one
///   wins;
/// - an answered question continues the turn it answers, so it changes
///   nothing;
/// - the computer's first conversation, and a launched Intern's coordinator
///   (whose introduction the computer starts by itself), run on the launch
///   settings the person chose when creating the computer.
///
/// Any other conversation has no settings until a message runs in it, so an
/// empty conversation the computer registered can't act as an agent.
pub(in crate::runtime) fn session_config(
    row: &Value,
    policy: &Policy,
    session: &str,
    metadata: &Value,
) -> Option<SessionConfig> {
    recorded_config(metadata).or_else(|| {
        runs_on_launch(row, session).then(|| SessionConfig {
            config: launch_config(policy),
            admitted: false,
        })
    })
}

/// The settings the latest admitted message recorded, when complete.
fn recorded_config(metadata: &Value) -> Option<SessionConfig> {
    let recorded = &metadata["config"];
    serde_json::from_value::<zuse_protocol::ChatConfig>(recorded.clone())
        .is_ok_and(|saved| saved.model.is_some_and(|model| !model.trim().is_empty()))
        .then(|| SessionConfig {
            config: recorded.clone(),
            admitted: true,
        })
}

/// The conversations a computer starts on its launch settings: its first
/// one, and its launched Intern's coordinator.
fn runs_on_launch(row: &Value, session: &str) -> bool {
    row["initial_session_id"] == session || launched_coordinator(row, session)
}

/// The coordinator conversation this Intern's computer starts by itself. Its
/// id is known from the launch, so apps can open it and send to it before the
/// computer has registered it.
pub(super) fn launched_coordinator(row: &Value, session: &str) -> bool {
    crate::store::Workspace::intern_id(row).is_some_and(|intern| {
        // Engines from before the rename name it `zapper-<intern>-0`.
        let legacy = zuse_protocol::interns::legacy::COORDINATOR_CHAT_PREFIX;
        session == zuse_protocol::interns::first_coordinator_chat(intern)
            || session == format!("{legacy}{intern}-0")
    })
}

/// Sealed metadata of a conversation the server expects but its computer has
/// not registered: messages to it stay queued, because the computer takes a
/// message only with the exact start it gave the conversation.
const AWAITS_COMPUTER: &str = "awaitsComputer";

/// The settings a person chose when creating the computer.
pub(in crate::runtime) fn launch_config(policy: &Policy) -> Value {
    json!({
        "harness": policy.catalog.id,
        "model": policy.initial_model,
        "reasoning": policy.reasoning,
        "modelOptions": policy.model_options,
        "sandbox": launch_sandbox(&policy.runtime_mode).0,
    })
}

/// The sandbox a computer's access mode runs turns in, and whether its
/// turns approve tool calls by themselves.
pub(in crate::runtime) fn launch_sandbox(
    mode: &zuse_protocol::cloud::CloudRuntimeMode,
) -> (&'static str, bool) {
    match mode {
        zuse_protocol::cloud::CloudRuntimeMode::FullAccess => ("danger-full-access", true),
        zuse_protocol::cloud::CloudRuntimeMode::Auto => ("auto", false),
        _ => ("workspace-write", false),
    }
}
impl RuntimeControl {
    /// A registered conversation's sealed metadata: its title and the agent
    /// settings its latest message ran with (admission keeps them current).
    pub(in crate::runtime) fn task_session_metadata(
        &self,
        row: &Value,
        session: &Value,
    ) -> Result<Value, ApiError> {
        let id = required(row, "workspace_id")?;
        let owner = required(row, "account_id")?;
        let sid = required(session, "session_id")?;
        let Some(cipher) = session["metadata_ciphertext"].as_str() else {
            return Ok(json!({}));
        };
        let plain = self
            .master
            .open_api(&context(owner, id, sid, "session", "metadata"), cipher)
            .map_err(ApiError::unavailable_because(
                "cloud_task_session_unavailable",
            ))?;
        serde_json::from_slice::<Value>(&plain).map_err(ApiError::unavailable_because(
            "cloud_task_session_unavailable",
        ))
    }
    pub(in crate::runtime) fn seal_session_metadata(
        &self,
        owner: &str,
        id: &str,
        session: &str,
        metadata: &Value,
    ) -> Result<String, ApiError> {
        self.master
            .seal_api(
                &context(owner, id, session, "session", "metadata"),
                &metadata.to_string(),
            )
            .map_err(ApiError::unavailable_because(
                "cloud_task_command_encryption_failed",
            ))
    }
    pub(super) async fn session_known_tx(
        tx: &mut Transaction<'_, Postgres>,
        id: &str,
        session: &str,
    ) -> Result<bool, ApiError> {
        Ok(sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM zuse_rust_task_command_sessions WHERE workspace_id=$1 AND session_id=$2)")
            .bind(id).bind(session).fetch_one(&mut **tx).await?)
    }
    /// Whether this computer has `session`: it is registered, or it is one
    /// the computer starts with (its first conversation, its launched
    /// Intern's coordinator), which exists before anything registers it.
    pub(in crate::runtime) async fn conversation_known_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        row: &Value,
        session: &str,
    ) -> Result<bool, ApiError> {
        Ok(runs_on_launch(row, session)
            || Self::session_known_tx(tx, required(row, "workspace_id")?, session).await?)
    }
    /// Record a new Intern's coordinator before its computer registers it, so
    /// messages to it are kept. `false` for any other conversation.
    pub(in crate::runtime) async fn expect_coordinator_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        row: &Value,
        session: &str,
        now: i64,
    ) -> Result<bool, ApiError> {
        let id = required(row, "workspace_id")?;
        if !launched_coordinator(row, session) || Self::session_known_tx(tx, id, session).await? {
            return Ok(false);
        }
        let metadata = self.seal_session_metadata(
            required(row, "account_id")?,
            id,
            session,
            &json!({AWAITS_COMPUTER:true}),
        )?;
        sqlx::query("INSERT INTO zuse_rust_task_command_sessions(workspace_id,session_id,thread_id,state,metadata_ciphertext,created_at) VALUES($1,$2,$3,'active',$4,$5)")
            .bind(id).bind(session).bind(required(row, "chat_id")?).bind(metadata).bind(now).execute(&mut **tx).await?;
        Ok(true)
    }
    /// Whether `session` still waits for its computer to register it.
    pub(in crate::runtime) async fn session_awaits_computer_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        row: &Value,
        session: &str,
    ) -> Result<bool, ApiError> {
        if !launched_coordinator(row, session) {
            return Ok(false);
        }
        let entry: Option<Value> = sqlx::query_scalar("SELECT to_jsonb(s) FROM zuse_rust_task_command_sessions s WHERE workspace_id=$1 AND session_id=$2")
            .bind(required(row, "workspace_id")?).bind(session).fetch_optional(&mut **tx).await?;
        Ok(match entry {
            Some(entry) => self.task_session_metadata(row, &entry)?[AWAITS_COMPUTER] == true,
            None => false,
        })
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
        // A conversation nothing has run in yet shows what its first turn
        // would run with: the computer's launch settings.
        let config = session_config(row, policy, sid, &metadata)
            .map_or_else(|| launch_config(policy), |saved| saved.config);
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
    /// What `session` runs with ([`session_config`]); `None` outside command
    /// mode, for a conversation of another thread, or for one that has never
    /// had a turn the server knows the settings of.
    pub(in crate::runtime) async fn task_session_saved_config_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        row: &Value,
        session: &str,
    ) -> Result<Option<SessionConfig>, ApiError> {
        if !command_mode(row) {
            return Ok(None);
        }
        let Some(entry):Option<Value>=sqlx::query_scalar("SELECT to_jsonb(s) FROM zuse_rust_task_command_sessions s WHERE workspace_id=$1 AND session_id=$2").bind(required(row,"workspace_id")?).bind(session).fetch_optional(&mut **tx).await? else {
            return Ok(None);
        };
        if entry["thread_id"] != row["chat_id"] {
            return Ok(None);
        }
        let metadata = self.task_session_metadata(row, &entry)?;
        // [`session_config`], reading the launch policy only when needed.
        if let Some(saved) = recorded_config(&metadata) {
            return Ok(Some(saved));
        }
        if !runs_on_launch(row, session) {
            return Ok(None);
        }
        let (policy, _) = self.task_policy_tx(tx, row).await?;
        Ok(Some(SessionConfig {
            config: launch_config(&policy),
            admitted: false,
        }))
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
    /// Intern's coordinator and workers). Register them so people can read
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
        self.record_runtime_sessions(id, credential, sessions, true, now)
            .await
    }
    /// The coordinators named by the Intern copies a computer publishes. A
    /// copy does not say when its conversation started, so this computer's
    /// own coordinator keeps waiting for its registration.
    pub(in crate::runtime) async fn runtime_expect_coordinators(
        &self,
        id: &str,
        credential: &str,
        sessions: &[(String, Option<i64>)],
        now: i64,
    ) -> Result<Value, ApiError> {
        self.record_runtime_sessions(id, credential, sessions, false, now)
            .await
    }
    async fn record_runtime_sessions(
        &self,
        id: &str,
        credential: &str,
        sessions: &[(String, Option<i64>)],
        registering: bool,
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
        let mut confirmed = false;
        for (session, started) in sessions {
            if Self::session_known_tx(&mut tx, id, session).await? {
                if registering
                    && self
                        .session_awaits_computer_tx(&mut tx, &row, session)
                        .await?
                {
                    // The computer has it now, with the start it gave it: the
                    // messages kept for it can go.
                    let entry: Value = sqlx::query_scalar("SELECT to_jsonb(s) FROM zuse_rust_task_command_sessions s WHERE workspace_id=$1 AND session_id=$2")
                        .bind(id).bind(session).fetch_one(&mut *tx).await?;
                    let mut metadata = self.task_session_metadata(&row, &entry)?;
                    if let Some(fields) = metadata.as_object_mut() {
                        fields.remove(AWAITS_COMPUTER);
                    }
                    let metadata = self.seal_session_metadata(owner, id, session, &metadata)?;
                    sqlx::query("UPDATE zuse_rust_task_command_sessions SET metadata_ciphertext=$3,created_at=COALESCE($4,created_at) WHERE workspace_id=$1 AND session_id=$2")
                        .bind(id).bind(session).bind(metadata).bind(started).execute(&mut *tx).await?;
                    self.enqueue_task_drain_tx(&mut tx, &row, session, now)
                        .await?;
                    confirmed = true;
                }
                continue;
            }
            if existing + added >= MAX_RUNTIME_SESSIONS {
                return Err(ApiError::conflict("cloud_task_session_limit"));
            }
            if !registering
                && self
                    .expect_coordinator_tx(&mut tx, &row, session, now)
                    .await?
            {
                added += 1;
                continue;
            }
            let metadata = self.seal_session_metadata(owner, id, session, &json!({}))?;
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
        if added > 0 || confirmed {
            sqlx::query("INSERT INTO zuse_rust_account_event_outbox(owner_id,kind,resource_id,workspace_id,payload,created_at) VALUES($1,'task-command-progress',$2,$3,'{\"commandAdmissionVersion\":2,\"sessionsChanged\":true}'::jsonb,$4)")
                .bind(owner)
                .bind(&sessions[0].0)
                .bind(id)
                .bind(now)
                .execute(&mut *tx)
                .await?;
        }
        tx.commit().await?;
        if confirmed {
            self.notify_task_drain();
        }
        Ok(json!({"registered": added}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn policy() -> Policy {
        serde_json::from_value(json!({
            "agent":"codex", "runtimeMode":"full-access", "initialModel":"gpt-6.1-sol",
            "modelOptions":{}, "catalog":{"id":"codex", "name":"Codex", "defaultModel":"gpt-6.1-sol",
            "models":[{"id":"gpt-6.1-sol","label":"Sol"}]}
        }))
        .unwrap()
    }

    /// A launched Intern's computer: its first conversation and its
    /// coordinator, which the computer registers itself.
    fn intern_computer() -> Value {
        json!({
            "workspace_id": "computer",
            "initial_session_id": "s_first",
            "request_config": {
                "computerPurpose": zuse_protocol::interns::COMPUTER_PURPOSE,
                "zapperLaunch": {"zapperId": "seo"},
            },
        })
    }

    /// CONFIG-1: every way a turn starts reads one answer. A coordinator
    /// whose turns the computer started (its introduction, then an answered
    /// question) runs on the launch settings, so it can start threads; a
    /// message admitted later replaces them; a conversation nothing ran in
    /// has none, so it can't act as an agent.
    #[test]
    fn a_conversation_runs_on_its_latest_message_else_the_launch_it_started_from() {
        let row = intern_computer();
        let policy = policy();
        let coordinator = zuse_protocol::interns::first_coordinator_chat("seo");
        let launch = json!({
            "harness": "codex", "model": "gpt-6.1-sol", "reasoning": null,
            "modelOptions": {}, "sandbox": "danger-full-access",
        });
        assert_eq!(launch_config(&policy), launch);

        let introduced = session_config(&row, &policy, &coordinator, &json!({})).unwrap();
        assert_eq!(
            (introduced.config, introduced.admitted),
            (launch.clone(), false)
        );
        let first = session_config(&row, &policy, "s_first", &json!({"title": "x"})).unwrap();
        assert_eq!(first.config, launch);

        let sent =
            json!({"config": {"harness": "claude-code", "model": "opus", "sandbox": "auto"}});
        let after_send = session_config(&row, &policy, &coordinator, &sent).unwrap();
        assert!(after_send.admitted);
        assert_eq!(after_send.config, sent["config"]);

        // An incomplete record never stands in for a choice.
        let partial = json!({"config": {"harness": "codex", "model": " ", "sandbox": "auto"}});
        assert_eq!(
            session_config(&row, &policy, &coordinator, &partial)
                .unwrap()
                .config,
            launch
        );

        assert_eq!(
            session_config(&row, &policy, "registered-by-computer", &json!({})),
            None
        );
        // Only an Intern's own computer has a launched coordinator.
        let mut plain = row.clone();
        plain["request_config"] = json!({});
        assert_eq!(
            session_config(&plain, &policy, &coordinator, &json!({})),
            None
        );
        assert_eq!(
            launch_sandbox(&zuse_protocol::cloud::CloudRuntimeMode::Auto),
            ("auto", false)
        );
    }
}
