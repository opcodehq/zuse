//! Read-only task history uses PostgreSQL and never dispatches execution or wakes compute.
use super::*;
use crate::{access::Access, transcript::Upload};
use sqlx::Row;

pub const MIGRATION: &str = include_str!("../../migrations/0016_task_history.sql");
const MAX_ENTRY_BYTES: usize = 512 * 1024;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TaskHistoryOptions {
    /// Asked for by the desktop and web apps when they open a chat. They load
    /// older messages by themselves, so they are sent a short first page.
    pub include_workspace: bool,
    pub projection_only: bool,
    pub known_generation: Option<i64>,
    pub known_epoch: Option<String>,
    pub known_version: Option<i64>,
}

pub(crate) async fn workspace_public_view(
    access: &Access,
    row: &Value,
    runtime: Option<&RuntimeControl>,
) -> Result<Value, ApiError> {
    let mut public = crate::store::Workspace { row: row.clone() }.public();
    let can_edit = access.workspace_permission(&access.owner_id, &row["request_config"])?
        == crate::access::Permission::Edit;
    public["computerRecreationCanEdit"] = json!(can_edit);
    public["computerRecreationAvailable"] = json!(if can_edit {
        if let Some(runtime) = runtime {
            runtime.recreation_available(row).await?
        } else {
            false
        }
    } else {
        false
    });
    public["runtimeRepairCanEdit"] = json!(can_edit);
    if super::task_commands::command_mode(row) {
        public["taskCommandCanEdit"] = json!(can_edit);
    }
    if !can_edit {
        if public["allocationRecovery"].is_object() {
            public["allocationRecovery"]["retryAvailable"] = json!(false);
        }
        public["runtimeRepairAvailable"] = json!(false);
    }
    Ok(public)
}

fn known_cursor_matches(
    options: &TaskHistoryOptions,
    generation: i64,
    epoch: &str,
    version: i64,
) -> bool {
    match (
        options.known_generation,
        options.known_epoch.as_deref(),
        options.known_version,
    ) {
        (Some(known_gen), Some(known_epoch), Some(known_version)) => {
            !known_epoch.is_empty()
                && known_gen == generation
                && known_epoch == epoch
                && known_version == version
        }
        _ => false,
    }
}

pub(super) async fn enabled(tx: &mut Transaction<'_, Postgres>) -> Result<bool, ApiError> {
    Ok(crate::db::schema::present_in(&mut **tx, "SELECT to_regclass('zuse_rust_task_admissions') IS NOT NULL AND to_regclass('zuse_rust_task_history_messages') IS NOT NULL").await?)
}
fn admission_context(owner: &str, id: &str) -> String {
    format!("task-admission:{owner}:{id}")
}
pub(crate) fn history_context(
    owner: &str,
    id: &str,
    session: &str,
    sequence: Option<i64>,
) -> String {
    format!(
        "task-history:{owner}:{id}:{session}:{}",
        sequence
            .map(|s| s.to_string())
            .unwrap_or_else(|| "metadata".into())
    )
}

impl RuntimeControl {
    /// An admission as creation's batch stores it.
    #[cfg(test)]
    async fn save_task_admission_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        owner: &str,
        id: &str,
        session: &str,
        intent: &Value,
        now: i64,
    ) -> Result<(), ApiError> {
        if !enabled(tx).await? {
            return Ok(());
        }
        let ciphertext = self
            .master
            .seal_api(&admission_context(owner, id), &intent.to_string())
            .map_err(|_| ApiError::unavailable("task_admission_encryption_failed"))?;
        sqlx::query("INSERT INTO zuse_rust_task_admissions(workspace_id,session_id,ciphertext,created_at) VALUES($1,$2,$3,$4)")
            .bind(id).bind(session).bind(ciphertext).bind(now).execute(&mut **tx).await?;
        Ok(())
    }

    /// The caller has authenticated the generation and committed the exact native
    /// transcript cursor. Projection writes share that transaction and workspace lock.
    pub(super) async fn save_task_history_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        row: &Value,
        upload: &Upload,
        now: i64,
    ) -> Result<i64, ApiError> {
        if !enabled(tx).await?
            || upload.payload_format.as_deref() != Some(zuse_cloud_projection::FORMAT)
        {
            return Ok(0);
        }
        let owner = row["account_id"].as_str().ok_or_else(invalid)?;
        let id = row["workspace_id"].as_str().ok_or_else(invalid)?;
        let wrapped = row["wrapped_transcript_key"].as_str().ok_or_else(invalid)?;
        let encoded = self
            .master
            .open_transcript_key(owner, id, wrapped)
            .map_err(|_| invalid())?;
        let key = zuse_cloud_projection::TranscriptKey::parse(&encoded).map_err(|_| invalid())?;
        let mut value: Value = key
            .open(
                id,
                &upload.session_id,
                &upload.cursor,
                upload.before_sequence,
                &upload.ciphertext,
            )
            .map_err(|_| invalid())?;
        if value["workspaceId"] != id
            || value["sessionId"] != upload.session_id
            || value["cursor"] != json!(upload.cursor)
            || value["payloadFormat"] != zuse_cloud_projection::FORMAT
        {
            return Err(invalid());
        }
        let generation = row["request_config"]["runtimeGeneration"]
            .as_i64()
            .ok_or_else(invalid)?;
        if value["runtimeGeneration"] != generation {
            return Err(invalid());
        }
        let mut head_exists = None;
        let (start, entries) = if let Some(before) = upload.before_sequence {
            serde_json::from_value::<zuse_cloud_projection::Page>(value.clone())
                .map_err(|_| invalid())?;
            let entries = value["entries"].as_array().ok_or_else(invalid)?.clone();
            if entries.len() > 64 {
                return Err(invalid());
            }
            let start = before
                .checked_sub(entries.len() as i64)
                .filter(|s| *s >= 0)
                .ok_or_else(invalid)?;
            if value["beforeSequence"] != before
                || value["olderMessageSequence"].as_i64().unwrap_or(0) != start
            {
                return Err(invalid());
            }
            (start, entries)
        } else {
            let head = serde_json::from_value::<zuse_cloud_projection::Head>(value.clone())
                .map_err(|_| invalid())?;
            if let Some(usage) = head
                .agent_usage
                .as_ref()
                .filter(|_| head.chat.id == upload.session_id)
            {
                self.save_agent_usage(tx, owner, id, &head.chat, usage, now)
                    .await?;
            }
            // The usage ledger owns retention. Transcript readers do not need raw records.
            value
                .as_object_mut()
                .ok_or_else(invalid)?
                .remove("agentUsage");
            let entries = value["transcript"]["reset"]
                .as_array()
                .ok_or_else(invalid)?
                .clone();
            let start = value["olderMessageSequence"].as_i64().unwrap_or(0);
            if start < 0 || start > 1_000_000 || entries.len() > 64 {
                return Err(invalid());
            }
            value["transcript"]["reset"] = json!([]);
            value["transcript"]
                .as_object_mut()
                .ok_or_else(invalid)?
                .remove("replayBaseline");
            let metadata = self
                .master
                .seal_api(
                    &history_context(owner, id, &upload.session_id, None),
                    &value.to_string(),
                )
                .map_err(|_| invalid())?;
            if metadata.len() > 2 * 1024 * 1024 {
                return Ok(0);
            } // The authenticated object projection remains the fallback.
            let total = start + entries.len() as i64;
            if std::env::var("ZUSE_CLOUD_ACCOUNT_EVENTS").as_deref() == Ok("true") {
                let last = entries.last();
                crate::events::store::projection_summary(
                    tx,
                    id,
                    &upload.session_id,
                    total,
                    last.and_then(|e| e["id"].as_str()),
                    last.and_then(|e| e["status"].as_str()),
                    now,
                )
                .await?;
            }
            head_exists = Some(sqlx::query_scalar::<_,bool>("WITH saved AS (INSERT INTO zuse_rust_task_history_sessions(workspace_id,session_id,runtime_generation,stream_epoch,stream_version,message_count,ciphertext,updated_at) VALUES($1,$2,$3,$4,$5,$6,$7,$8) ON CONFLICT(workspace_id,session_id) DO UPDATE SET runtime_generation=EXCLUDED.runtime_generation,stream_epoch=EXCLUDED.stream_epoch,stream_version=EXCLUDED.stream_version,message_count=EXCLUDED.message_count,ciphertext=EXCLUDED.ciphertext,updated_at=EXCLUDED.updated_at RETURNING workspace_id,session_id,runtime_generation,stream_epoch,stream_version,message_count), trimmed AS (DELETE FROM zuse_rust_task_history_messages m USING saved s WHERE m.workspace_id=s.workspace_id AND m.session_id=s.session_id AND m.message_sequence>$6) SELECT EXISTS(SELECT 1 FROM saved WHERE workspace_id=$1 AND session_id=$2 AND runtime_generation=$3 AND stream_epoch=$4 AND stream_version=$5 AND message_count>=$6)")
                .bind(id).bind(&upload.session_id).bind(generation).bind(&upload.cursor.epoch).bind(upload.cursor.version).bind(total).bind(metadata).bind(now).fetch_one(&mut **tx).await?);
            (start, entries)
        };
        let exists: bool = if let Some(exists) = head_exists {
            exists
        } else {
            sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM zuse_rust_task_history_sessions WHERE workspace_id=$1 AND session_id=$2 AND runtime_generation=$3 AND stream_epoch=$4 AND stream_version=$5 AND message_count>=$6)")
                .bind(id).bind(&upload.session_id).bind(generation).bind(&upload.cursor.epoch).bind(upload.cursor.version).bind(start+entries.len() as i64).fetch_one(&mut **tx).await?
        };
        if !exists {
            return Ok(0);
        }
        super::tool_output::allow_refs(tx, id, &upload.session_id, &entries).await?;
        let mut messages: Vec<(i64, String)> = Vec::with_capacity(entries.len());
        let mut oversized = Vec::new();
        let cursor = format!(
            "{generation}:{}:{}",
            upload.cursor.epoch, upload.cursor.version
        );
        for (index, entry) in entries.iter().enumerate() {
            let sequence = start + index as i64 + 1;
            let plain = entry.to_string();
            if plain.len() > MAX_ENTRY_BYTES {
                // Large payloads remain accessible through the original encrypted object contract.
                oversized.push(sequence);
                continue;
            }
            let ciphertext = self
                .master
                .seal_api(
                    &history_context(owner, id, &upload.session_id, Some(sequence)),
                    &plain,
                )
                .map_err(|_| invalid())?;
            messages.push((sequence, ciphertext));
        }
        if !messages.is_empty() || !oversized.is_empty() {
            let rows: Vec<Value> = messages
                .iter()
                .map(|(sequence, ciphertext)| json!({"sequence":sequence,"ciphertext":ciphertext}))
                .collect();
            // Sequences are unique and the two sets are disjoint. Publish the
            // whole bounded page in one round trip while retaining the caller's
            // authenticated cursor transaction and workspace lock.
            sqlx::query("WITH removed AS (DELETE FROM zuse_rust_task_history_messages WHERE workspace_id=$1 AND session_id=$2 AND message_sequence=ANY($5::bigint[])) INSERT INTO zuse_rust_task_history_messages(workspace_id,session_id,message_sequence,projection_cursor,ciphertext) SELECT $1,$2,m.sequence,$3,m.ciphertext FROM jsonb_to_recordset($4::jsonb) AS m(sequence bigint,ciphertext text) ON CONFLICT(workspace_id,session_id,message_sequence) DO UPDATE SET projection_cursor=EXCLUDED.projection_cursor,ciphertext=EXCLUDED.ciphertext")
                .bind(id).bind(&upload.session_id).bind(&cursor).bind(json!(rows)).bind(oversized).execute(&mut **tx).await?;
            crate::db::chat_messages::wrote(
                id,
                &upload.session_id,
                messages
                    .iter()
                    .map(|(sequence, ciphertext)| (*sequence, ciphertext.as_str())),
            );
        }
        let mut preserved = 0i64;
        if upload.before_sequence.is_none()
            && let (Some(prev), Some(count)) = (
                &upload.preserved_prefix_cursor,
                upload.preserved_prefix_count,
            )
        {
            let prev_cursor = format!("{generation}:{}:{}", prev.epoch, prev.version);
            if count > 0 && count <= start && prev_cursor != cursor {
                let existing: i64 = sqlx::query_scalar(
                    "SELECT count(*) FROM zuse_rust_task_history_messages WHERE workspace_id=$1 AND session_id=$2 AND message_sequence>=1 AND message_sequence<=$3 AND projection_cursor=$4",
                )
                .bind(id)
                .bind(&upload.session_id)
                .bind(count)
                .bind(&prev_cursor)
                .fetch_one(&mut **tx)
                .await?;
                if existing == count {
                    sqlx::query(
                        "UPDATE zuse_rust_task_history_messages SET projection_cursor=$5 WHERE workspace_id=$1 AND session_id=$2 AND message_sequence>=1 AND message_sequence<=$3 AND projection_cursor=$4",
                    )
                    .bind(id)
                    .bind(&upload.session_id)
                    .bind(count)
                    .bind(&prev_cursor)
                    .bind(&cursor)
                    .execute(&mut **tx)
                    .await?;
                    preserved = count;
                }
            }
        }
        Ok(preserved)
    }

    pub async fn task_history(
        &self,
        access: &Access,
        id: &str,
        session: &str,
        before: Option<i64>,
    ) -> Result<Value, ApiError> {
        self.task_history_cached(access, id, session, before, false)
            .await
    }
    pub async fn task_history_cached(
        &self,
        access: &Access,
        id: &str,
        session: &str,
        before: Option<i64>,
        include_cache: bool,
    ) -> Result<Value, ApiError> {
        self.task_history_with_options(
            access,
            id,
            session,
            before,
            include_cache,
            TaskHistoryOptions::default(),
        )
        .await
    }

    pub async fn task_history_with_options(
        &self,
        access: &Access,
        id: &str,
        session: &str,
        before: Option<i64>,
        include_cache: bool,
        options: TaskHistoryOptions,
    ) -> Result<Value, ApiError> {
        // Native org enrollment/sharing is checked before the read transaction;
        // legacy history retains its original membership path.
        let fresh = if access.membership.is_some() {
            let native: bool = sqlx::query_scalar("SELECT coalesce(bool_or(request_config->>'commandDeliveryMode'='server-admitted-v2'),false) FROM api_cloud_workspaces WHERE workspace_id=$1 AND account_id=$2").bind(id).bind(&access.owner_id).fetch_one(&self.pool).await?;
            if native {
                self.scope_chat_actor(id, access, crate::access::ChatOperation::Read)
                    .await?
            } else {
                None
            }
        } else {
            None
        };
        let access = fresh.as_ref().map_or(access, |(access, _)| access);
        let (row, admissions, messages, settings, conversations, queue_paused, mut result) = {
            let mut tx = self.pool.begin().await?;
            sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
                .execute(&mut *tx)
                .await?;
            let row: Value = crate::db::chat_row::optional(
                &mut *tx,
                id,
                Some(&access.owner_id),
                crate::db::chat_row::Lock::None,
            )
            .await?
            .ok_or_else(|| ApiError::not_found("cloud_workspace_not_found"))?;
            access.workspace_permission(&access.owner_id, &row["request_config"])?;
            if fresh
                .as_ref()
                .is_some_and(|(_, policy)| !policy.matches(&row))
            {
                return Err(ApiError::conflict("workspace_sharing_changed"));
            }
            if matches!(row["state"].as_str(), Some("deleted" | "deleting"))
                || row["desired_state"] == "deleted"
            {
                return Err(ApiError::not_found("cloud_workspace_not_found"));
            }
            if !enabled(&mut tx).await? {
                return Err(ApiError::unavailable("cloud_task_history_schema_not_ready"));
            }
            let metadata = crate::db::sealed::history_head(&mut *tx, id, session).await?;
            // A runtime may publish its genuine empty head before checkout/auth are
            // ready. Keep the durable first user entry as a separate presentation
            // overlay; never alter that head's cursor, baseline or certificate.
            let mut admissions = self
                .task_command_admissions_tx(&mut tx, &row, session)
                .await?;
            let messages = Some(self.message_records_tx(&mut tx, &row, session).await?);
            if !super::task_commands::command_mode(&row)
                && before.is_none()
                && row["initial_session_id"] == session
                && metadata
                    .as_ref()
                    .is_some_and(|(_, messages)| *messages == 0)
            {
                if let Some(entry) = sqlx::query(
                    "SELECT ciphertext,created_at FROM zuse_rust_task_admissions WHERE workspace_id=$1 AND session_id=$2",
                )
                .bind(id)
                .bind(session)
                .fetch_optional(&mut *tx)
                .await?
                {
                    let raw = self
                        .master
                        .open_api(&admission_context(&access.owner_id, id), entry.get("ciphertext"))
                        .map_err(|_| invalid())?;
                    let intent: Value = serde_json::from_slice(&raw).map_err(|_| invalid())?;
                    if intent["firstMessage"]
                        .as_str()
                        .is_some_and(|s| !s.trim().is_empty())
                        || intent["attachments"]
                            .as_array()
                            .is_some_and(|a| !a.is_empty())
                    {
                        let mid = intent["turnId"]
                            .as_str()
                            .filter(|s| !s.is_empty())
                            .ok_or_else(invalid)?;
                        admissions.push(json!({"commandId":intent["commandId"],"messageId":mid,"sessionId":session,"text":intent["firstMessage"].as_str().unwrap_or_default(),"attachments":intent.get("attachments").cloned().unwrap_or(json!([])),"executionState":"accepted","createdAt":entry.get::<i64,_>("created_at")}));
                    }
                }
            }
            let registered = self
                .task_registered_session_tx(&mut tx, &row, session)
                .await?;
            let conversations = self.task_registered_chats_tx(&mut tx, &row).await?;
            // The computer's chat config is the one the chat was created with;
            // the server records what every later message ran with.
            // Only a message's settings replace the computer's own record.
            let saved_config = self
                .task_session_saved_config_tx(&mut tx, &row, session)
                .await?
                .filter(|saved| saved.admitted)
                .map(|saved| saved.config);
            let settings = self.settings_view_tx(&mut tx, &row, session).await?;
            let queue_paused = registered.as_ref().and_then(|v| v["queuePaused"].as_bool());

            let orig_before = before;
            let body = if let Some((sealed, total)) = metadata {
                let before = orig_before.unwrap_or(total + 1);
                if before < 1 || before > total + 1 {
                    return Err(ApiError::bad_request("invalid_history_cursor"));
                }
                let plain = self
                    .master
                    .open_api(
                        &history_context(&access.owner_id, id, session, None),
                        &sealed,
                    )
                    .map_err(|_| invalid())?;
                let mut head: Value = serde_json::from_slice(&plain).map_err(|_| invalid())?;
                let generation = head["runtimeGeneration"].as_i64().ok_or_else(invalid)?;
                let epoch = head["cursor"]["epoch"]
                    .as_str()
                    .ok_or_else(invalid)?
                    .to_owned();
                let version = head["cursor"]["version"].as_i64().ok_or_else(invalid)?;
                let cursor = format!("{generation}:{epoch}:{version}");
                let limit = match orig_before {
                    Some(_) => crate::db::chat_messages::OLDER_PAGE,
                    None if options.include_workspace => crate::db::chat_messages::NEWEST_PAGE,
                    None => crate::db::chat_messages::ONLY_PAGE,
                };
                // `not-modified` must describe what a full read would serve. A gap in
                // the opening page sends that read to the object checkpoint, which can
                // be newer than this row, so only answer from the validator when the
                // opening page is complete. Counting key-only rows skips decryption.
                let reopened = reopened(&row, &head);
                let known_page_complete = if orig_before.is_none()
                    && !reopened
                    && known_cursor_matches(&options, generation, &epoch, version)
                {
                    let expected = (before - 1).min(limit);
                    let stored: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM zuse_rust_task_history_messages WHERE workspace_id=$1 AND session_id=$2 AND message_sequence>=$3 AND message_sequence<$4 AND projection_cursor=$5")
                        .bind(id).bind(session).bind(before - expected).bind(before).bind(&cursor).fetch_one(&mut *tx).await?;
                    stored == expected
                } else {
                    false
                };
                if known_page_complete {
                    json!({
                        "source": "not-modified",
                        "sessionId": session,
                        "runtimeGeneration": generation,
                        "cursor": head["cursor"],
                        "beforeSequence": before,
                        "savedConfig": saved_config,
                    })
                } else {
                    if let Some(config) = &saved_config {
                        overlay_saved_config(&mut head, session, config);
                    }
                    if reopened {
                        clear_archived(&mut head);
                    }
                    let records = crate::db::chat_messages::page(
                        &mut *tx,
                        id,
                        session,
                        before - 1,
                        &cursor,
                        limit,
                    )
                    .await?;
                    let mut next = before - 1;
                    let mut entries = Vec::new();
                    let mut missing_page = false;
                    for (sequence, ciphertext) in records {
                        if sequence != next {
                            missing_page = true;
                            break;
                        }
                        let plain = self
                            .master
                            .open_api(
                                &history_context(&access.owner_id, id, session, Some(sequence)),
                                &ciphertext,
                            )
                            .map_err(|_| invalid())?;
                        entries
                            .push(serde_json::from_slice::<Value>(&plain).map_err(|_| invalid())?);
                        next -= 1;
                    }
                    if missing_page || (entries.is_empty() && next > 0) {
                        json!({"source":"object-fallback","reason":"history_page_not_in_postgres"})
                    } else {
                        entries.reverse();
                        let older = (next > 0).then_some(next);
                        head["transcript"]["reset"] = json!(entries);
                        head["olderMessageSequence"] = json!(older);
                        let projection_before = (before <= total).then_some(before - 1);
                        let projection = if include_cache && projection_before != Some(0) {
                            self.seal_history_cache(&row, &head, projection_before)
                                .unwrap_or(Value::Null)
                        } else {
                            Value::Null
                        };
                        if options.projection_only && orig_before.is_none() && !projection.is_null()
                        {
                            json!({"source":"runtime","beforeSequence":before,"olderMessageSequence":older,"cacheProjection":projection})
                        } else {
                            json!({"source":"runtime","head":head,"beforeSequence":before,"olderMessageSequence":older,"cacheProjection":projection})
                        }
                    }
                }
            } else {
                if orig_before.is_some() {
                    return Err(ApiError::bad_request("invalid_history_cursor"));
                }
                let admission = sqlx::query(
                    "SELECT session_id,ciphertext,created_at FROM zuse_rust_task_admissions WHERE workspace_id=$1 AND session_id=$2",
                )
                .bind(id)
                .bind(session)
                .fetch_optional(&mut *tx)
                .await?;
                if let Some(admission) = admission {
                    let plain = self
                        .master
                        .open_api(
                            &admission_context(&access.owner_id, id),
                            admission.get("ciphertext"),
                        )
                        .map_err(|_| invalid())?;
                    let intent: Value = serde_json::from_slice(&plain).map_err(|_| invalid())?;
                    json!({"source":"admission","workspaceId":id,"sessionId":session,"acceptedAt":admission.get::<i64,_>("created_at"),"admission":intent,"session":registered})
                } else if let Some(registered) = registered {
                    json!({"source":"admission","workspaceId":id,"sessionId":session,"session":registered})
                } else {
                    json!({"source":"object-fallback","reason":"legacy_history"})
                }
            };
            tx.commit().await?;
            (
                row,
                admissions,
                messages,
                settings,
                conversations,
                queue_paused,
                body,
            )
        };

        let workspace_view = if options.include_workspace {
            Some(workspace_public_view(access, &row, Some(self)).await?)
        } else {
            None
        };
        if !admissions.is_empty() {
            result["commandAdmissions"] = json!(admissions);
        }
        if super::task_commands::command_mode(&row) {
            result["commandDeliveryMode"] = json!(zuse_protocol::cloud_task_commands::MODE);
            result["queueRunSelectionVersion"] =
                json!(zuse_protocol::cloud_task_commands::QUEUE_RUN_SELECTION_VERSION);
            if let Some(models) =
                row["request_config"]["managedInferenceCatalog"]["models"].as_array()
            {
                result["managedInferenceModelIds"] = json!(
                    models
                        .iter()
                        .filter_map(|model| model["id"].as_str())
                        .collect::<Vec<_>>()
                );
            }
            result[zuse_protocol::cloud_assets::MESSAGE_LIMIT_FIELD] =
                json!(zuse_protocol::cloud_assets::MAX_ASSETS);
            result["commandAdmissionVersion"] = json!(zuse_protocol::cloud_task_commands::VERSION);
            result["taskCommandCanEdit"] = json!(
                access
                    .workspace_permission(&access.owner_id, &row["request_config"])
                    .ok()
                    == Some(crate::access::Permission::Edit)
            );
            if let Some(messages) = messages {
                result["messages"] = json!(messages);
            }
            if let Some(settings) = settings {
                result["conversationSettings"] = json!(settings);
            }
            result["registeredConversations"] = json!(conversations);
            result["queuePaused"] = json!(queue_paused);
        }
        if let Some(workspace_view) = workspace_view {
            result["workspace"] = workspace_view;
        }
        Ok(result)
    }
    fn seal_history_cache(
        &self,
        row: &Value,
        head: &Value,
        before: Option<i64>,
    ) -> Result<Value, ApiError> {
        let id = row["workspace_id"].as_str().ok_or_else(invalid)?;
        let owner = row["account_id"].as_str().ok_or_else(invalid)?;
        let session = head["sessionId"].as_str().ok_or_else(invalid)?;
        let encoded = self
            .master
            .open_transcript_key(
                owner,
                id,
                row["wrapped_transcript_key"].as_str().ok_or_else(invalid)?,
            )
            .map_err(|_| invalid())?;
        let key = zuse_cloud_projection::TranscriptKey::parse(&encoded).map_err(|_| invalid())?;
        let cursor: zuse_cloud_projection::Cursor =
            serde_json::from_value(head["cursor"].clone()).map_err(|_| invalid())?;
        let payload = if let Some(before) = before {
            json!({"schemaVersion":1,"payloadFormat":zuse_cloud_projection::FORMAT,"workspaceId":id,"sessionId":session,"runtimeGeneration":head["runtimeGeneration"],"cursor":cursor,"beforeSequence":before,"entries":head["transcript"]["reset"],"olderMessageSequence":head["olderMessageSequence"]})
        } else {
            head.clone()
        };
        let upload = key
            .seal(id, session, &cursor, before, &payload)
            .map_err(|_| invalid())?;
        Ok(
            json!({"workspaceId":id,"sessionId":session,"cursor":cursor,"beforeSequence":before,"ciphertext":upload.ciphertext,"transcriptKey":encoded.as_str()}),
        )
    }
}
fn invalid() -> ApiError {
    ApiError::unavailable("cloud_task_history_invalid")
}
/// Whether `head` still carries the mark of an archive the chat has left. Its
/// computer saves the mark as it archives and lifts it once it runs again,
/// which only a message starts: an app that reads the mark takes none.
fn reopened(row: &Value, head: &Value) -> bool {
    head["chat"]["archived"] == true
        && row["desired_state"] != "archived"
        && !matches!(row["state"].as_str(), Some("archiving" | "archived"))
}
/// The computer archives all conversations of its chat together, never one.
fn clear_archived(head: &mut Value) {
    head["chat"]["archived"] = json!(false);
    for chat in head["conversations"].as_array_mut().into_iter().flatten() {
        chat["archived"] = json!(false);
    }
}
/// Show `session` with the agent settings its latest message ran with. The
/// computer only records a chat's settings when it creates the chat, so its
/// saved head would otherwise send every reader back to the first model.
fn overlay_saved_config(head: &mut Value, session: &str, config: &Value) {
    if head["chat"]["id"] == session && head["chat"].is_object() {
        head["chat"]["config"] = config.clone();
    }
    if let Some(conversations) = head["conversations"].as_array_mut() {
        for chat in conversations {
            if chat["id"] == session && chat.is_object() {
                chat["config"] = config.clone();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        access::Scope,
        auth::{Membership, MembershipRole, Principal},
    };
    use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};

    #[test]
    fn known_cursor_matches_requires_complete_matching_tuple() {
        let complete = TaskHistoryOptions {
            include_workspace: true,
            projection_only: true,
            known_generation: Some(4),
            known_epoch: Some("epoch-a".into()),
            known_version: Some(12),
        };
        assert!(known_cursor_matches(&complete, 4, "epoch-a", 12));
        assert!(!known_cursor_matches(&complete, 5, "epoch-a", 12));
        assert!(!known_cursor_matches(&complete, 4, "epoch-b", 12));
        assert!(!known_cursor_matches(&complete, 4, "epoch-a", 13));

        let missing_version = TaskHistoryOptions {
            known_version: None,
            ..complete.clone()
        };
        assert!(!known_cursor_matches(&missing_version, 4, "epoch-a", 12));

        let empty_epoch = TaskHistoryOptions {
            known_epoch: Some(String::new()),
            ..complete
        };
        assert!(!known_cursor_matches(&empty_epoch, 4, "", 12));
    }

    #[test]
    fn overlay_saved_config_updates_target_session_only() {
        let mut head = json!({
            "chat": {"id": "sess-1", "config": {"model": "old-model"}},
            "conversations": [
                {"id": "sess-1", "config": {"model": "old-model"}},
                {"id": "sess-2", "config": {"model": "other-model"}}
            ]
        });
        let saved = json!({"model": "new-model", "reasoning": "high"});
        overlay_saved_config(&mut head, "sess-1", &saved);
        assert_eq!(head["chat"]["config"], saved);
        assert_eq!(head["conversations"][0]["config"], saved);
        assert_eq!(
            head["conversations"][1]["config"],
            json!({"model": "other-model"})
        );
    }

    #[tokio::test]
    async fn workspace_public_view_masks_permissions_for_viewers_and_editors() {
        let row = |state: &str, sandbox: Value, extra: Value| {
            let mut config = json!({
                "commandDeliveryMode": "server-admitted-v2",
                "rustCommandAdmissionVersion": 2,
                "rustCommandMailboxEnabled": true,
                "runtimeRpcProtocol": zuse_protocol::cloud_gateway::RUST_RPC,
                "runtimeGeneration": 1,
                "rustRuntimeStorage": {"storageIncarnationId": "inc-1"},
                "sharingPolicy": {
                    "audience": "organization",
                    "permission": "view",
                    "creatorSubject": "user-owner",
                    "creatorMembershipId": "mem-owner",
                    "grants": [],
                    "revision": 1
                }
            });
            for (key, value) in extra.as_object().unwrap() {
                config[key] = value.clone();
            }
            json!({
                "workspace_id": "ws-1",
                "account_id": "organization:org-1",
                "state": state,
                "desired_state": "ready",
                "provider_sandbox_id": sandbox,
                "request_config": config
            })
        };
        // A rejected first start the owner may retry.
        let retry_row = row(
            "provisioning",
            Value::Null,
            json!({
                "rustAllocationOperationId": "op-1",
                "rustAllocationRejection": {
                    "version": 1,
                    "operationId": "op-1",
                    "generation": 1,
                    "storageIncarnationId": "inc-1",
                    "reason": "rejected"
                }
            }),
        );
        // A ready computer with committed storage that supports repair.
        let repair_row = row(
            "ready",
            json!("machine-1"),
            json!({
                "gatewayEpoch": 1,
                "runtimeBootstrapReceipt": {"workspaceId": "ws-1", "generation": 1, "gatewayEpoch": 1},
                "rustStorageEnrollment": {
                    "phase": "committed",
                    "generation": 1,
                    "sourceSandboxId": "machine-1",
                    "storageIncarnationId": "inc-1",
                    "credentialKeyThumbprint": "credential",
                    "signingKeyThumbprint": "signing"
                },
                "runtimeCredentialKeyThumbprint": "credential",
                "runtimeSigningKeyThumbprint": "signing",
                "rustRuntimeRepairVersion": 1,
                "rustRuntimeSupervisorVersion": 1
            }),
        );
        let access = |subject: &str, membership: &str| Access {
            actor: Principal {
                account_id: subject.into(),
            },
            scope: Scope::Organization {
                organization_id: "org-1".into(),
            },
            owner_id: "organization:org-1".into(),
            membership: Some(Membership {
                id: membership.into(),
                user_id: subject.into(),
                organization_id: "org-1".into(),
                status: "active".into(),
                role: MembershipRole {
                    slug: "member".into(),
                },
            }),
        };
        let editor = access("user-owner", "mem-owner");
        let viewer = access("user-viewer", "mem-viewer");

        let editor_retry = workspace_public_view(&editor, &retry_row, None)
            .await
            .unwrap();
        assert_eq!(editor_retry["allocationRecovery"]["retryAvailable"], true);
        let editor_repair = workspace_public_view(&editor, &repair_row, None)
            .await
            .unwrap();
        assert_eq!(editor_repair["computerRecreationCanEdit"], true);
        assert_eq!(editor_repair["computerRecreationAvailable"], false);
        assert_eq!(editor_repair["runtimeRepairCanEdit"], true);
        assert_eq!(editor_repair["runtimeRepairAvailable"], true);
        assert_eq!(editor_repair["taskCommandCanEdit"], true);

        let viewer_retry = workspace_public_view(&viewer, &retry_row, None)
            .await
            .unwrap();
        assert_eq!(viewer_retry["allocationRecovery"]["retryAvailable"], false);
        let viewer_repair = workspace_public_view(&viewer, &repair_row, None)
            .await
            .unwrap();
        assert_eq!(viewer_repair["computerRecreationCanEdit"], false);
        assert_eq!(viewer_repair["computerRecreationAvailable"], false);
        assert_eq!(viewer_repair["runtimeRepairCanEdit"], false);
        assert_eq!(viewer_repair["runtimeRepairAvailable"], false);
        assert_eq!(viewer_repair["taskCommandCanEdit"], false);
    }

    #[tokio::test]
    #[ignore = "requires explicit isolated localhost PostgreSQL"]
    async fn task_history_is_durable_scoped_paginated_and_bound_to_real_projection_cursors() {
        let url =
            std::env::var("ZUSE_CLOUD_TEST_DATABASE_URL").expect("isolated PostgreSQL required");
        let parsed = reqwest::Url::parse(&url).unwrap();
        assert!(matches!(
            parsed.host_str(),
            Some("localhost" | "127.0.0.1" | "::1")
        ));
        let admin = PgPool::connect(&url).await.unwrap();
        let schema = format!("task_history_{}", uuid::Uuid::new_v4().simple());
        sqlx::query(&format!("CREATE SCHEMA {schema}"))
            .execute(&admin)
            .await
            .unwrap();
        let scope = schema.clone();
        let pool = PgPoolOptions::new()
            .max_connections(3)
            .after_connect(move |connection, _| {
                let scope = scope.clone();
                Box::pin(async move {
                    sqlx::query(&format!("SET search_path={scope}"))
                        .execute(connection)
                        .await?;
                    Ok(())
                })
            })
            .connect(&url)
            .await
            .unwrap();
        sqlx::raw_sql("CREATE TABLE api_cloud_workspaces(workspace_id text PRIMARY KEY,account_id text,request_config jsonb,wrapped_transcript_key text,state text,desired_state text)").execute(&pool).await.unwrap();
        sqlx::raw_sql(MIGRATION).execute(&pool).await.unwrap();
        sqlx::raw_sql(include_str!("../../migrations/0061_agent_usage.sql"))
            .execute(&pool)
            .await
            .unwrap();
        let master = MasterKey::parse(&URL_SAFE_NO_PAD.encode([26; 32])).unwrap();
        let (key, wrapped) = master.create_transcript_key("owner", "computer").unwrap();
        let signing = ed25519_dalek::SigningKey::from_bytes(&[27; 32]);
        let jwk = json!({"kty":"OKP","crv":"Ed25519","d":URL_SAFE_NO_PAD.encode([27;32]),"x":URL_SAFE_NO_PAD.encode(signing.verifying_key().as_bytes())});
        let control = RuntimeControl::from_pool(
            pool.clone(),
            master,
            TicketSigner::from_jwk(&jwk.to_string(), "https://api.example.test").unwrap(),
        );
        sqlx::query("INSERT INTO api_cloud_workspaces VALUES('computer','owner','{\"runtimeGeneration\":1}',$1,'setup','ready')").bind(wrapped).execute(&pool).await.unwrap();
        let access = Access {
            actor: Principal {
                account_id: "owner".into(),
            },
            scope: Scope::Personal,
            owner_id: "owner".into(),
            membership: None,
        };
        let mut tx = pool.begin().await.unwrap();
        control.save_task_admission_tx(&mut tx,"owner","computer","session",&json!({"commandId":"original-command","firstMessage":"Preserve this admitted prompt"}),10).await.unwrap();
        tx.commit().await.unwrap();
        let saved = control
            .task_history(&access, "computer", "session", None)
            .await
            .unwrap();
        assert_eq!(saved["source"], "admission");
        assert!(saved.get("cursor").is_none());
        assert_eq!(saved["admission"]["commandId"], "original-command");
        let stranger = Access {
            actor: Principal {
                account_id: "stranger".into(),
            },
            scope: Scope::Personal,
            owner_id: "stranger".into(),
            membership: None,
        };
        assert_eq!(
            control
                .task_history(&stranger, "computer", "session", None)
                .await
                .unwrap_err()
                .code,
            "cloud_workspace_not_found"
        );
        let entries:Vec<Value>=(0..70).map(|n| json!({"id":format!("message-{n}"),"role":"user","parts":[{"kind":"text","id":format!("part-{n}"),"text":format!("Saved message {n}")}],"createdAt":n,"deviceId":"guest"})).collect();
        let head:zuse_cloud_projection::Head=serde_json::from_value(json!({"schemaVersion":1,"payloadFormat":zuse_cloud_projection::FORMAT,"workspaceId":"computer","sessionId":"session","runtimeGeneration":1,"cursor":{"epoch":"real-engine-epoch","version":4},
            "chat":{"id":"session","deviceId":"guest","title":"Task","archived":false,"cwd":"/repo","branch":"task","checkoutId":null,"config":null,"lastMessagePreview":null,"lastMessageAt":null,"createdAt":"2026-10-30T00:00:00Z"},
            "conversations":[],"transcript":{"reset":entries},"queue":[],"queuePaused":false,"olderMessageSequence":null,
            "agentUsage":{"partial":false,"records":[{"id":"provider-record","model":"model-a","startedAt":"2026-10-30T00:00:00Z","endedAt":"2026-10-30T00:00:01Z","tokens":{"inputTokens":30,"outputTokens":5,"cacheReadTokens":20,"cacheCreationTokens":0,"reasoningTokens":0},"costUsd":0.001,"funding":"api-key"}]}
        })).unwrap();
        let uploads = zuse_cloud_projection::encode(
            head,
            &zuse_cloud_projection::TranscriptKey::parse(&key).unwrap(),
        )
        .unwrap();
        let row: Value = sqlx::query_scalar(
            "SELECT to_jsonb(w) FROM api_cloud_workspaces w WHERE workspace_id='computer'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        for upload in &uploads {
            let mut tx = pool.begin().await.unwrap();
            control
                .save_task_history_tx(&mut tx, &row, upload, 20)
                .await
                .unwrap();
            tx.commit().await.unwrap();
        }
        let mut replay = pool.begin().await.unwrap();
        control
            .save_task_history_tx(&mut replay, &row, &uploads[0], 21)
            .await
            .unwrap();
        replay.commit().await.unwrap();
        let usage_scope = zuse_protocol::usage::SummaryRequest {
            machine_id: Some("computer".into()),
            chat_id: Some("session".into()),
            ..Default::default()
        };
        let computers = std::slice::from_ref(&row);
        let usage = control
            .agent_usage(&access, &usage_scope, computers)
            .await
            .unwrap();
        assert_eq!(usage.summary.record_count, 1);
        assert_eq!(usage.summary.tokens.total(), 55);
        assert_eq!(usage.summary.cost_usd, Some(0.001));
        assert_eq!(usage.by_chat[0].label, "Task");
        assert_eq!(usage.by_funding[0].label, "API key");
        assert_eq!(
            control
                .agent_usage(&stranger, &usage_scope, computers)
                .await
                .unwrap_err()
                .code,
            "cloud_workspace_not_found"
        );
        // EGRESS-16: the database adds a chat's records up. Its totals are
        // those of the records themselves, whatever they lack.
        let records: Vec<zuse_protocol::usage::MeteredRecord> = (0..400_i64)
            .map(|n| {
                let started = 1_793_400_000_000 + n * 600_000;
                let mut record = json!({
                    "id":format!("record-{n}"),"model":if n % 3 == 0 {"model-a"} else {"model-b"},
                    "startedAt":chrono::DateTime::from_timestamp_millis(started),
                    "endedAt":chrono::DateTime::from_timestamp_millis(started + 90_000),
                    "tokens":{"inputTokens":n,"outputTokens":2*n,"cacheReadTokens":3*n,"cacheCreationTokens":1,"reasoningTokens":n%7},
                    "costUsd":(n % 5 != 0).then_some(0.25),"partial":n == 399
                });
                if n % 2 == 0 {
                    record["funding"] = json!("subscription");
                }
                serde_json::from_value(record).unwrap()
            })
            .collect();
        sqlx::query("DELETE FROM zuse_cloud_agent_usage_records")
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO zuse_cloud_agent_usage_records(workspace_id,session_id,record_id,started_at,ended_at,record) SELECT 'computer','session',value->>'id',(value->>'started')::bigint,(value->>'ended')::bigint,value->'usage' FROM jsonb_array_elements($1)")
            .bind(Value::from_iter(records.iter().map(|record| {
                json!({"id":record.id,"started":record.started_at.timestamp_millis(),"ended":record.ended_at.timestamp_millis(),"usage":record})
            })))
            .execute(&pool)
            .await
            .unwrap();
        let attributed: Vec<_> = records
            .into_iter()
            .map(|record| zuse_usage::aggregate::AttributedRecord {
                machine_id: "computer".into(),
                machine_label: usage.by_machine[0].label.clone(),
                chat_id: "session".into(),
                chat_label: "Task".into(),
                usage: record,
            })
            .collect();
        let whole = zuse_protocol::usage::SummaryRequest {
            machine_id: Some("computer".into()),
            chat_id: Some("session".into()),
            ..Default::default()
        };
        let part = zuse_protocol::usage::SummaryRequest {
            since: chrono::DateTime::from_timestamp_millis(1_793_400_000_000 + 50 * 600_000),
            until: chrono::DateTime::from_timestamp_millis(1_793_400_000_000 + 200 * 600_000),
            ..whole.clone()
        };
        for (scope, count) in [(whole, 400), (part, 150)] {
            let told = control
                .agent_usage(&access, &scope, computers)
                .await
                .unwrap();
            let expected = zuse_usage::aggregate::scoped_summary(
                &attributed,
                &scope,
                false,
                told.generated_at,
            );
            assert_eq!(told.summary.record_count, count);
            assert_eq!(
                serde_json::to_value(&told).unwrap(),
                serde_json::to_value(&expected).unwrap()
            );
        }
        let latest = control
            .task_history(&access, "computer", "session", None)
            .await
            .unwrap();
        assert_eq!(latest["source"], "runtime");
        assert_eq!(latest["head"]["cursor"]["epoch"], "real-engine-epoch");
        assert_eq!(latest["head"]["cursor"]["version"], 4);
        assert_eq!(
            latest["head"]["transcript"]["reset"]
                .as_array()
                .unwrap()
                .len(),
            64
        );
        assert_eq!(latest["olderMessageSequence"], 6);
        // EGRESS-20: an app that loads older messages as its reader scrolls is
        // sent a screen of them.
        let opened = control
            .task_history_with_options(
                &access,
                "computer",
                "session",
                None,
                false,
                TaskHistoryOptions {
                    include_workspace: true,
                    ..TaskHistoryOptions::default()
                },
            )
            .await
            .unwrap();
        assert_eq!(opened["olderMessageSequence"], 60);
        let scrolled = control
            .task_history(&access, "computer", "session", Some(61))
            .await
            .unwrap();
        assert_eq!(scrolled["olderMessageSequence"], 30);
        let cached = control
            .task_history_cached(&access, "computer", "session", None, true)
            .await
            .unwrap();
        let projection = &cached["cacheProjection"];
        let projection_key = zuse_cloud_projection::TranscriptKey::parse(
            projection["transcriptKey"].as_str().unwrap(),
        )
        .unwrap();
        let decoded: zuse_cloud_projection::Head = projection_key
            .open(
                "computer",
                "session",
                &serde_json::from_value(projection["cursor"].clone()).unwrap(),
                None,
                projection["ciphertext"].as_str().unwrap(),
            )
            .unwrap();
        assert_eq!(
            serde_json::to_value(decoded).unwrap()["transcript"]["reset"],
            cached["head"]["transcript"]["reset"]
        );
        let older = control
            .task_history(&access, "computer", "session", Some(7))
            .await
            .unwrap();
        assert_eq!(older["head"]["transcript"]["reset"][0]["id"], "message-0");
        assert!(older["olderMessageSequence"].is_null());
        let cached = control
            .task_history_cached(&access, "computer", "session", Some(7), true)
            .await
            .unwrap();
        let projection = &cached["cacheProjection"];
        assert_eq!(projection["beforeSequence"], 6);
        let decoded: zuse_cloud_projection::Page = projection_key
            .open(
                "computer",
                "session",
                &serde_json::from_value(projection["cursor"].clone()).unwrap(),
                Some(6),
                projection["ciphertext"].as_str().unwrap(),
            )
            .unwrap();
        assert_eq!(decoded.entries.len(), 6);
        // A matching validator skips the message rows only while the opening
        // page is complete; a gap must still reach the object checkpoint.
        let known = TaskHistoryOptions {
            known_generation: latest["head"]["runtimeGeneration"].as_i64(),
            known_epoch: Some("real-engine-epoch".into()),
            known_version: Some(4),
            ..TaskHistoryOptions::default()
        };
        let unchanged = control
            .task_history_with_options(&access, "computer", "session", None, false, known.clone())
            .await
            .unwrap();
        assert_eq!(unchanged["source"], "not-modified");
        let saved_cursor: String = sqlx::query_scalar(
            "SELECT projection_cursor FROM zuse_rust_task_history_messages WHERE workspace_id='computer' AND session_id='session' AND message_sequence=40",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        sqlx::query("UPDATE zuse_rust_task_history_messages SET projection_cursor='gap' WHERE workspace_id='computer' AND session_id='session' AND message_sequence=40")
            .execute(&pool)
            .await
            .unwrap();
        let gapped = control
            .task_history_with_options(&access, "computer", "session", None, false, known.clone())
            .await
            .unwrap();
        assert_eq!(gapped["source"], "object-fallback");
        sqlx::query("UPDATE zuse_rust_task_history_messages SET projection_cursor=$1 WHERE workspace_id='computer' AND session_id='session' AND message_sequence=40")
            .bind(saved_cursor)
            .execute(&pool)
            .await
            .unwrap();
        assert_eq!(
            control
                .task_history(&access, "computer", "session", Some(999))
                .await
                .unwrap_err()
                .code,
            "invalid_history_cursor"
        );
        // A new head cannot silently label an earlier page as its own cursor.
        let mut next = uploads[0].clone();
        let projection_key = zuse_cloud_projection::TranscriptKey::parse(&key).unwrap();
        let mut value: Value = projection_key
            .open("computer", "session", &next.cursor, None, &next.ciphertext)
            .unwrap();
        next.cursor.version = 5;
        value["cursor"]["version"] = json!(5);
        value["chat"]["archived"] = json!(true);
        value["conversations"] = json!([value["chat"]]);
        next = projection_key
            .seal("computer", "session", &next.cursor, None, &value)
            .unwrap();
        let mut tx = pool.begin().await.unwrap();
        control
            .save_task_history_tx(&mut tx, &row, &next, 30)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        let stale = control
            .task_history(&access, "computer", "session", Some(7))
            .await
            .unwrap();
        assert_eq!(stale["source"], "object-fallback");
        // That copy was saved as the chat was archived. Reopened, it takes
        // messages again before its computer runs, also in an app that has it.
        let known = TaskHistoryOptions {
            known_version: Some(5),
            ..known
        };
        for (state, archived, source) in [
            ("archived", true, "not-modified"),
            ("paused", false, "runtime"),
        ] {
            sqlx::query("UPDATE api_cloud_workspaces SET state=$1,desired_state=$1")
                .bind(state)
                .execute(&pool)
                .await
                .unwrap();
            let copy = control
                .task_history(&access, "computer", "session", None)
                .await
                .unwrap();
            assert_eq!(copy["head"]["chat"]["archived"], archived);
            assert_eq!(copy["head"]["conversations"][0]["archived"], archived);
            let again = control
                .task_history_with_options(
                    &access,
                    "computer",
                    "session",
                    None,
                    false,
                    known.clone(),
                )
                .await
                .unwrap();
            assert_eq!(again["source"], source);
        }
        let raw: Vec<String> =
            sqlx::query_scalar("SELECT ciphertext FROM zuse_rust_task_history_messages")
                .fetch_all(&pool)
                .await
                .unwrap();
        assert!(raw.iter().all(|cipher| !cipher.contains("Saved message")));
        // Replacing one entry by an oversized value removes its old cached
        // ciphertext without dropping the other entries in the same batch.
        let mut oversized = value.clone();
        oversized["cursor"]["version"] = json!(6);
        oversized["transcript"]["reset"][0]["parts"][0]["text"] =
            json!("x".repeat(MAX_ENTRY_BYTES));
        let cursor = zuse_cloud_projection::Cursor {
            epoch: next.cursor.epoch.clone(),
            version: 6,
        };
        let mixed = projection_key
            .seal("computer", "session", &cursor, None, &oversized)
            .unwrap();
        let mut tx = pool.begin().await.unwrap();
        control
            .save_task_history_tx(&mut tx, &row, &mixed, 31)
            .await
            .unwrap();
        tx.rollback().await.unwrap();
        let count: i64 = sqlx::query_scalar("SELECT count(*) FROM zuse_rust_task_history_messages")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(
            count, 70,
            "rolling back a batch must retain the original messages"
        );
        let mut tx = pool.begin().await.unwrap();
        control
            .save_task_history_tx(&mut tx, &row, &mixed, 32)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        let sequences:Vec<i64>=sqlx::query_scalar("SELECT message_sequence FROM zuse_rust_task_history_messages ORDER BY message_sequence").fetch_all(&pool).await.unwrap();
        assert_eq!(sequences.len(), 69);
        assert!(
            !sequences.contains(&7),
            "the first entry of this head starts at sequence seven"
        );
        assert!(sequences.contains(&70));
        let references = json!([{"parts":[
            {"kind":"tool","resolved":true,"outputRef":"session/output","diffRef":"session/output"},
            {"kind":"tool","resolved":true,"outputRef":"session/diff","diffRef":"other/private"},
            {"kind":"tool","resolved":false,"outputRef":"session/pending"},
            {"kind":"text","resolved":true,"outputRef":"session/text"},
            {"kind":"tool","resolved":true,"outputRef":"session/../invalid"}]}]);
        for _ in 0..2 {
            let mut tx = pool.begin().await.unwrap();
            super::super::tool_output::allow_refs(
                &mut tx,
                "computer",
                "session",
                references.as_array().unwrap(),
            )
            .await
            .unwrap();
            tx.commit().await.unwrap();
        }
        let refs: Vec<String> =
            sqlx::query_scalar("SELECT blob_ref FROM zuse_rust_tool_output_refs ORDER BY blob_ref")
                .fetch_all(&pool)
                .await
                .unwrap();
        assert_eq!(refs, vec!["session/diff", "session/output"]);
        // Summary and outbox publication must remain deduplicated and atomic
        // when sent as a single SQL statement.
        let event_tables = crate::events::store::MIGRATION
            .split("CREATE FUNCTION zuse_rust_workspace_event_outbox")
            .next()
            .unwrap();
        sqlx::raw_sql(event_tables).execute(&pool).await.unwrap();
        for _ in 0..2 {
            let mut tx = pool.begin().await.unwrap();
            crate::events::store::projection_summary(
                &mut tx,
                "computer",
                "session",
                70,
                Some("message-69"),
                None,
                40,
            )
            .await
            .unwrap();
            tx.commit().await.unwrap();
        }
        let mut tx = pool.begin().await.unwrap();
        crate::events::store::projection_summary(
            &mut tx,
            "computer",
            "session",
            71,
            Some("message-70"),
            Some("running"),
            41,
        )
        .await
        .unwrap();
        tx.rollback().await.unwrap();
        let count: i64 = sqlx::query_scalar("SELECT count(*) FROM zuse_rust_account_event_outbox")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(
            count, 1,
            "duplicate and rolled-back summaries must not publish events"
        );
        let mut tx = pool.begin().await.unwrap();
        crate::events::store::projection_summary(
            &mut tx,
            "computer",
            "session",
            71,
            Some("message-70"),
            Some("running"),
            42,
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();
        let events:Vec<Value>=sqlx::query_scalar("SELECT jsonb_build_object('owner',owner_id,'payload',payload) FROM zuse_rust_account_event_outbox ORDER BY outbox_id").fetch_all(&pool).await.unwrap();
        assert_eq!(events.len(), 2);
        assert_eq!(
            events[1],
            json!({"owner":"owner","payload":{"messageCount":71,"lastMessageId":"message-70","lastMessageStatus":"running"}})
        );
        sqlx::query(
            "UPDATE api_cloud_workspaces SET desired_state='deleted' WHERE workspace_id='computer'",
        )
        .execute(&pool)
        .await
        .unwrap();
        assert_eq!(
            control
                .task_history(&access, "computer", "session", None)
                .await
                .unwrap_err()
                .code,
            "cloud_workspace_not_found"
        );
        pool.close().await;
        sqlx::query(&format!("DROP SCHEMA {schema} CASCADE"))
            .execute(&admin)
            .await
            .unwrap();
        admin.close().await;
    }
}
