//! Guest-owned encrypted projection outbox. Commands and writable engine snapshots never leave through this path.
use crate::Authority;
use anyhow::{Result, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};
use zuse_cloud_projection::{Cursor, FORMAT, Head, TranscriptKey, Upload, digest};
use zuse_engine::{EngineCore, doc_host::ChatDocHandle};
use zuse_protocol::{
    cloud::CloudRuntimeBootstrap,
    usage::{CHECKPOINT_RECORD_LIMIT, CheckpointUsage, MeteredRecord},
};

const MAX_PG_ENTRY_BYTES: usize = 512 * 1024;

#[derive(Clone)]
struct PrefixSnapshot {
    runtime_generation: i64,
    cursor: Cursor,
    entry_digests: Vec<Option<[u8; 32]>>,
}

fn entry_prefix_digests(entries: &[zuse_doc::SessionMessageEntry]) -> Vec<Option<[u8; 32]>> {
    entries
        .iter()
        .map(|entry| {
            serde_json::to_vec(entry).ok().and_then(|bytes| {
                (bytes.len() <= MAX_PG_ENTRY_BYTES).then(|| Sha256::digest(&bytes).into())
            })
        })
        .collect()
}

pub struct Publisher {
    database: PathBuf,
    key: TranscriptKey,
    observed: Mutex<HashMap<String, Vec<u8>>>,
    published_prefixes: Mutex<HashMap<String, PrefixSnapshot>>,
    pending_prefixes: Mutex<HashMap<String, PrefixSnapshot>>,
}
impl Publisher {
    pub fn open(database: &Path, encoded_key: &str) -> Result<Self> {
        let publisher = Self {
            database: database.into(),
            key: TranscriptKey::parse(encoded_key)?,
            observed: Mutex::new(HashMap::new()),
            published_prefixes: Mutex::new(HashMap::new()),
            pending_prefixes: Mutex::new(HashMap::new()),
        };
        publisher.connect()?.execute_batch("CREATE TABLE IF NOT EXISTS zuse_cloud_projection_outbox (session_id TEXT PRIMARY KEY,epoch TEXT NOT NULL,version INTEGER NOT NULL,fingerprint TEXT NOT NULL,uploads TEXT,next_index INTEGER NOT NULL DEFAULT 0); CREATE TABLE IF NOT EXISTS zuse_cloud_projection_usage (workspace_id TEXT NOT NULL, session_id TEXT NOT NULL, record_id TEXT NOT NULL, fingerprint TEXT NOT NULL, PRIMARY KEY(workspace_id,session_id,record_id));")?;
        Ok(publisher)
    }
    fn connect(&self) -> Result<Connection> {
        ensure!(self.database.is_file(), "runtime_storage_missing");
        let db = Connection::open_with_flags(
            &self.database,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE,
        )?;
        db.busy_timeout(Duration::from_secs(5))?;
        db.pragma_update(None, "synchronous", "FULL")?;
        Ok(db)
    }
    pub async fn capture(
        &self,
        core: &EngineCore,
        boot: &CloudRuntimeBootstrap,
        handles: &[Arc<ChatDocHandle>],
        force_usage: bool,
    ) -> Result<bool> {
        if handles.is_empty() {
            return Ok(false);
        }

        let mut usage = core
            .usage
            .attributed(&core.workspace, core.doc_host.device_id(), force_usage)
            .await
            .map(|records| {
                let mut by_chat = HashMap::<_, Vec<_>>::new();
                for record in records {
                    by_chat
                        .entry(record.chat_id)
                        .or_default()
                        .push(record.usage);
                }
                by_chat
            })
            .ok();
        let mut chats = crate::lifecycle::family(core, boot)?
            .into_iter()
            .map(|id| {
                core.workspace
                    .chat(&id)?
                    .ok_or_else(|| anyhow::anyhow!("projection_conversation_missing"))
            })
            .collect::<Result<Vec<_>>>()?;
        chats.sort_by(|a, b| a.id.cmp(&b.id));
        let family = serde_json::to_vec(&chats)?;
        let mut usage_pending = false;
        for handle in handles {
            let doc = handle.doc_arc();
            let session = doc
                .chat_id()
                .ok_or_else(|| anyhow::anyhow!("projection_conversation_missing"))?;
            let id = session.as_str();
            let Some(chat) = chats.iter().find(|c| c.id == id).cloned() else {
                anyhow::bail!("projection_conversation_scope_mismatch")
            };
            let before = doc.doc().oplog_vv();
            let mut signature = before.encode();
            signature.extend_from_slice(&family);
            let mut db = self.connect()?;
            let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            let prior:Option<(String,i64,String,Option<String>)>=tx.query_row("SELECT epoch,version,fingerprint,uploads FROM zuse_cloud_projection_outbox WHERE session_id=?1",[id],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).optional()?;
            if prior.as_ref().is_some_and(|p| p.3.is_some()) {
                usage_pending = true;
                continue;
            }
            let (agent_usage, sent) = if let Some(by_chat) = usage.as_mut() {
                let records = by_chat.remove(id).unwrap_or_default();
                let (snapshot, sent, more) = usage_batch(
                    &tx,
                    &boot.workspace_id,
                    id,
                    records,
                    chat.last_message_at.is_some(),
                )?;
                usage_pending |= more;
                (Some(snapshot), sent)
            } else {
                (None, Vec::new())
            };
            signature.extend_from_slice(&serde_json::to_vec(&agent_usage)?);
            if self.observed.lock().unwrap().get(id) == Some(&signature) {
                continue;
            }
            let prefix_dedup =
                boot.extra.get("rustTaskHistoryPrefixDedup") == Some(&serde_json::json!(true));
            let entries = doc.read_entries()?;
            let entry_digests = prefix_dedup.then(|| entry_prefix_digests(&entries));
            let previous_prefix = if prefix_dedup {
                self.published_prefixes
                    .lock()
                    .unwrap()
                    .get(id)
                    .filter(|snap| snap.runtime_generation == boot.runtime_generation)
                    .cloned()
            } else {
                None
            };
            let epoch = prior
                .as_ref()
                .map(|p| p.0.clone())
                .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
            let mut head = Head {
                slack_results: doc.slack_turn_results(),
                agent_usage,
                schema_version: 1,
                payload_format: FORMAT.into(),
                workspace_id: boot.workspace_id.clone(),
                session_id: id.into(),
                runtime_generation: boot.runtime_generation,
                cursor: Cursor { epoch, version: 0 },
                chat,
                conversations: chats.clone(),
                transcript: zuse_doc::TranscriptUpdate {
                    frame: zuse_doc::TranscriptFrame::Reset {
                        reset: entries.into(),
                    },
                    context_usage: doc.context_usage(),
                    thread_goal: doc.thread_goal(),
                    rewind: None,
                    replay_baseline: None,
                    rejected_sends: Vec::new(),
                },
                queue: serde_json::to_value(doc.read_queue()?)?,
                queue_paused: doc.queue_paused().unwrap_or(false),
                older_message_sequence: None,
            };
            let capture_tools = || -> Result<()> {
                if boot.extra.get("rustToolOutputVersion") == Some(&serde_json::json!(1)) {
                    let zuse_doc::TranscriptFrame::Reset { reset } = &head.transcript.frame else {
                        anyhow::bail!("projection_complete_frame_required");
                    };
                    crate::tool_output::guest::capture(core, &self.database, id, reset)?;
                }
                Ok(())
            };
            if before != doc.doc().oplog_vv() {
                continue;
            }
            let fingerprint = digest(&serde_json::to_vec(&head)?);
            if prior.as_ref().is_some_and(|p| p.2 == fingerprint) {
                // A crash may leave a committed head without its tool chunks.
                // Release this writer before the tool journal opens its own.
                tx.commit()?;
                capture_tools()?;
                self.observed.lock().unwrap().insert(id.into(), signature);
                continue;
            }
            head.cursor.version = prior.as_ref().map_or(1, |p| p.1.saturating_add(1));
            ensure!(
                head.cursor.version <= 9_007_199_254_740_991,
                "projection_cursor_exhausted"
            );
            let mut uploads = zuse_cloud_projection::encode(head.clone(), &self.key)?;
            if let (Some(digests), Some(prev)) = (&entry_digests, &previous_prefix)
                && let Some(older_limit) = uploads.get(1).and_then(|u| u.before_sequence)
                && older_limit > 0
            {
                let limit = (older_limit as usize)
                    .min(digests.len())
                    .min(prev.entry_digests.len());
                let matching = (0..limit)
                    .take_while(|&i| digests[i].is_some() && digests[i] == prev.entry_digests[i])
                    .count();
                if matching > 0 && prev.cursor != head.cursor {
                    uploads[0].preserved_prefix_cursor = Some(prev.cursor.clone());
                    uploads[0].preserved_prefix_count = Some(matching as i64);
                }
            }
            tx.execute("INSERT INTO zuse_cloud_projection_outbox(session_id,epoch,version,fingerprint,uploads,next_index) VALUES(?1,?2,?3,?4,?5,0) ON CONFLICT(session_id) DO UPDATE SET version=excluded.version,fingerprint=excluded.fingerprint,uploads=excluded.uploads,next_index=0",params![id,head.cursor.epoch,head.cursor.version,fingerprint,serde_json::to_string(&uploads)?])?;
            // Metering records are durably queued in the same transaction as the
            // transcript head. A lost request leaves the original batch in the outbox.
            if !sent.is_empty() {
                let mut save = tx.prepare_cached("INSERT INTO zuse_cloud_projection_usage(workspace_id,session_id,record_id,fingerprint) VALUES(?1,?2,?3,?4) ON CONFLICT(workspace_id,session_id,record_id) DO UPDATE SET fingerprint=excluded.fingerprint")?;
                for (record, fingerprint) in sent {
                    save.execute(params![boot.workspace_id, id, record, fingerprint])?;
                }
            }
            tx.commit()?;
            if let Some(digests) = entry_digests {
                self.pending_prefixes.lock().unwrap().insert(
                    id.into(),
                    PrefixSnapshot {
                        runtime_generation: boot.runtime_generation,
                        cursor: head.cursor.clone(),
                        entry_digests: digests,
                    },
                );
            }
            // Tool uploads require a previously published transcript reference.
            // Journal their authorizing head first, then its chunks, so publish
            // can always drain the head before attempting those chunks.
            capture_tools()?;
            self.observed.lock().unwrap().insert(id.into(), signature);
        }
        Ok(usage_pending)
    }
    pub async fn publish(&self, authority: &Authority, boot: &CloudRuntimeBootstrap) -> Result<()> {
        loop {
            let pending:Option<(String,String,i64)>=self.connect()?.query_row("SELECT session_id,uploads,next_index FROM zuse_cloud_projection_outbox WHERE uploads IS NOT NULL ORDER BY session_id LIMIT 1",[],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional()?;
            let Some((session, raw, index)) = pending else {
                break;
            };
            let uploads: Vec<Upload> = serde_json::from_str(&raw)?;
            ensure!(
                index >= 0 && (index as usize) < uploads.len(),
                "projection_journal_invalid"
            );
            let upload = &uploads[index as usize];
            let suffix = if upload.before_sequence.is_some() {
                "transcript-message-page"
            } else {
                "transcript-checkpoint"
            };
            let response = authority
                .post(
                    &boot.workspace_id,
                    &["runtime", suffix],
                    &boot.runtime_credential,
                    &serde_json::to_value(upload)?,
                )
                .await?;
            if index == 0 {
                let server_preserved = response["preservedPrefixCount"]
                    .as_i64()
                    .unwrap_or(0)
                    .max(0);
                if server_preserved > 0 && uploads.len() > 1 {
                    let mut filtered = Vec::with_capacity(uploads.len());
                    filtered.push(uploads[0].clone());
                    filtered.extend(
                        uploads
                            .iter()
                            .skip(1)
                            .filter(|u| u.before_sequence.is_none_or(|b| b > server_preserved))
                            .cloned(),
                    );
                    if filtered.len() == 1 {
                        let saved = self.connect()?.execute(
                            "UPDATE zuse_cloud_projection_outbox SET next_index=?2,uploads=NULL WHERE session_id=?1 AND uploads=?3 AND next_index=?4",
                            params![session, uploads.len() as i64, raw, index],
                        )?;
                        ensure!(saved == 1, "projection_journal_contended");
                        self.promote_prefix(&session, &uploads[0].cursor);
                        continue;
                    }
                    if filtered.len() < uploads.len() {
                        let next_raw = serde_json::to_string(&filtered)?;
                        let saved = self.connect()?.execute(
                            "UPDATE zuse_cloud_projection_outbox SET next_index=1,uploads=?2 WHERE session_id=?1 AND uploads=?3 AND next_index=0",
                            params![session, next_raw, raw],
                        )?;
                        ensure!(saved == 1, "projection_journal_contended");
                        continue;
                    }
                }
            }
            let saved = self.connect()?.execute("UPDATE zuse_cloud_projection_outbox SET next_index=?2,uploads=CASE WHEN ?2=?3 THEN NULL ELSE uploads END WHERE session_id=?1 AND uploads=?4 AND next_index=?5", params![session, index + 1, uploads.len() as i64, raw, index])?;
            ensure!(saved == 1, "projection_journal_contended");
            if (index + 1) as usize == uploads.len() {
                self.promote_prefix(&session, &uploads[0].cursor);
            }
        }
        if boot.extra.get("rustToolOutputVersion") == Some(&serde_json::json!(1)) {
            crate::tool_output::guest::publish(&self.database, authority, boot, 4).await?;
        }
        Ok(())
    }
    fn promote_prefix(&self, session: &str, cursor: &Cursor) {
        let mut pending = self.pending_prefixes.lock().unwrap();
        if pending.get(session).is_some_and(|s| &s.cursor == cursor)
            && let Some(snapshot) = pending.remove(session)
        {
            self.published_prefixes
                .lock()
                .unwrap()
                .insert(session.into(), snapshot);
        }
    }
    pub async fn finish(
        &self,
        core: &EngineCore,
        authority: &Authority,
        boot: &CloudRuntimeBootstrap,
        handles: &[Arc<ChatDocHandle>],
    ) -> Result<()> {
        self.publish(authority, boot).await?;
        let mut force_usage = true;
        loop {
            let more = self.capture(core, boot, handles, force_usage).await?;
            self.publish(authority, boot).await?;
            if !more {
                break;
            }
            force_usage = false;
        }
        while boot.extra.get("rustToolOutputVersion") == Some(&serde_json::json!(1))
            && crate::tool_output::guest::pending(&self.database)?
        {
            crate::tool_output::guest::publish(&self.database, authority, boot, 16).await?;
        }
        Ok(())
    }
    pub async fn run(
        &self,
        core: Arc<EngineCore>,
        authority: Authority,
        credentials: tokio::sync::watch::Receiver<CloudRuntimeBootstrap>,
        cancel: tokio_util::sync::CancellationToken,
    ) {
        // Subscribe before the baseline. Dirty IDs do not pin old conversations in
        // memory; lag, metadata changes and repair ticks request a full rescan.
        let mut changes = core.doc_host.document_changes();
        let mut chats = core.workspace.watch_chats();
        let mut repair = tokio::time::interval(Duration::from_secs(30));
        repair.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut retry_at = None;
        let mut next_checkpoint = tokio::time::Instant::now();
        let mut pending = std::collections::HashSet::new();
        let mut needs_rescan = true;
        loop {
            let mut rescan = needs_rescan;
            tokio::select! {
                _ = cancel.cancelled() => return,
                changed = changes.recv() => match changed {
                    Ok(id) => { pending.insert(id); },
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => rescan = true,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
                },
                changed = chats.changed() => {
                    if changed.is_err() { return; }
                    rescan = true;
                },
                _ = repair.tick() => rescan = true,
                _ = async {
                    match retry_at {
                        Some(deadline) => tokio::time::sleep_until(deadline).await,
                        None => std::future::pending::<()>().await,
                    }
                } => rescan = true,
            };
            // These are still full encrypted checkpoints, not incremental events.
            // Coalesce dirty bursts, but never publish full snapshots at token rate.
            // Live RPC streaming is independent; shutdown flushes via finish().
            let batch_at =
                (tokio::time::Instant::now() + Duration::from_millis(100)).max(next_checkpoint);
            let deadline = retry_at.map_or(batch_at, |retry| retry.max(batch_at));
            tokio::select! {
                _ = cancel.cancelled() => return,
                _ = tokio::time::sleep_until(deadline) => {},
            }
            loop {
                match changes.try_recv() {
                    Ok(id) => {
                        pending.insert(id);
                    }
                    Err(tokio::sync::broadcast::error::TryRecvError::Lagged(_)) => rescan = true,
                    Err(_) => break,
                }
            }
            let boot = credentials.borrow().clone();
            let result = async {
                self.publish(&authority, &boot).await?;
                let ids = crate::lifecycle::family(&core, &boot)?;
                let handles = ids
                    .iter()
                    .filter(|id| rescan || pending.contains(*id))
                    .map(|id| core.doc_host.open_local(id).map_err(Into::into))
                    .collect::<Result<Vec<_>>>()?;
                let usage_pending = self.capture(&core, &boot, &handles, false).await?;
                self.publish(&authority, &boot).await?;
                Ok::<_, anyhow::Error>(usage_pending)
            };
            tokio::select! {
                _ = cancel.cancelled() => return,
                result = result => {
                    next_checkpoint = tokio::time::Instant::now() + Duration::from_secs(2);
                    retry_at = match result {
                        Err(_) => {
                            needs_rescan = true;
                            tracing::warn!("Encrypted transcript publication deferred; durable outbox retained");
                            Some(tokio::time::Instant::now() + Duration::from_secs(2))
                        }
                        Ok(usage_pending) => {
                            needs_rescan = usage_pending;
                            pending.clear();
                            (usage_pending || (boot.extra.get("rustToolOutputVersion")==Some(&serde_json::json!(1)) && crate::tool_output::guest::pending(&self.database).unwrap_or(true))).then(||tokio::time::Instant::now()+Duration::from_secs(2))
                        }
                    };
                }
            }
        }
    }
}

fn usage_batch(
    tx: &rusqlite::Transaction<'_>,
    workspace: &str,
    session: &str,
    mut records: Vec<MeteredRecord>,
    has_messages: bool,
) -> Result<(CheckpointUsage, Vec<(String, String)>, bool)> {
    let mut query = tx.prepare_cached("SELECT record_id,fingerprint FROM zuse_cloud_projection_usage WHERE workspace_id=?1 AND session_id=?2")?;
    let published = query
        .query_map([workspace, session], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?
        .collect::<Result<HashMap<_, _>, _>>()?;
    let missing = records.is_empty() && has_messages && published.is_empty();
    records.sort_by(|a, b| a.ended_at.cmp(&b.ended_at).then_with(|| a.id.cmp(&b.id)));
    let mut upload = Vec::new();
    let mut sent = Vec::new();
    let mut more = false;
    for record in records {
        let fingerprint = digest(&serde_json::to_vec(&record)?);
        if published.get(&record.id) == Some(&fingerprint) {
            continue;
        }
        if upload.len() == CHECKPOINT_RECORD_LIMIT {
            more = true;
            break;
        }
        sent.push((record.id.clone(), fingerprint));
        upload.push(record);
    }
    Ok((
        CheckpointUsage {
            records: upload,
            partial: more || missing,
        },
        sent,
        more,
    ))
}
