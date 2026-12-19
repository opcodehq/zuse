//! Workspace doc schema over `loro` — the per-org entity index that replaces zuse's
//! residual entity sync (ARCHITECTURE.md §2.2). Lives in its own DO room (same
//! SessionRoom class, doc id `ws/{orgId}`).
//!
//! Container layout — maps keyed by id, NOT lists: entity rows are LWW upserts, and a
//! map-of-maps means concurrent writers to *different* rows never conflict while writes
//! to the *same* row settle field-by-field LWW (exactly right for renames/archives):
//! - `devices`: LoroMap keyed by deviceId → row map {id, name, platform, lastSeenAt}
//! - `spaces`: LoroMap keyed by spaceId → row map {id, deviceId, path, name?,
//!   gitDetected, gitCheckedAt?, checkoutId?, repositoryId?, remoteRepository?,
//!   createdAt}
//! - `chats`: LoroMap keyed by chatId → row map {id, deviceId, title?, archived, cwd?,
//!   branch?, checkoutId?, config?(json), lastMessagePreview?, lastMessageAt?, createdAt,
//!   harnessSessionId?, harnessSessionCwd?, spaceId?, lastSeenAt?}
//! - `sessions`: LoroMap keyed by chatId → row map {chatId, deviceId, status, startedAt?,
//!   updatedAt}
//! - `meta`: LoroMap {schemaVersion} — in-band detection for future destructive changes
//!
//! Writer discipline (ARCHITECTURE §2.2): each device writes its own device row, its
//! own session rows, and rows for chats it hosts; title/archived renames are LWW map
//! sets from any device — matching zuse's Mutate surface. Presence rides the room's
//! `EphemeralStore` under keys `presence/{deviceId}` (an online timestamp), replacing
//! zuse's 15s heartbeat writes so liveness never grows the oplog.
//!
//! Timestamps are stored as epoch millis (the session-doc convention) and surface as
//! `chrono::DateTime<Utc>` through the `zuse_protocol` entity types.

use chrono::{DateTime, Utc};
use loro::{ExportMode, LoroDoc, LoroMap, LoroValue, ToJson};
use serde::{Deserialize, Serialize};

use zuse_protocol::{Chat, ChatConfig, Device, Session, SessionStatus, Space};

use crate::schema::DocError;

/// Workspace doc schema version. v2 = the spaces overhaul (spaces container,
/// chat spaceId/lastSeenAt) — a destructive break shipped via a fresh doc/room
/// (`workspace2` / `ws2/{orgId}`), so no v1 reader exists.
pub const WORKSPACE_SCHEMA_VERSION: i64 = 2;

/// Ephemeral presence key for a device (`presence/{deviceId}` → online timestamp).
pub fn presence_key(device_id: &str) -> String {
    format!("presence/{device_id}")
}

/// Everything in the workspace doc, materialized (`read_all`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceState {
    pub devices: Vec<Device>,
    pub spaces: Vec<Space>,
    pub chats: Vec<Chat>,
    pub sessions: Vec<Session>,
}

/// Result of a `delete_space` cascade — the chat ids removed alongside the
/// space so the engine can drop local run state / doc-host handles.
#[derive(Debug, Clone, PartialEq)]
pub struct DeletedSpace {
    pub existed: bool,
    pub chat_ids: Vec<String>,
}

/// A workspace doc handle: typed access over a LoroDoc with the schema above.
pub struct WorkspaceDoc {
    doc: LoroDoc,
}

impl Default for WorkspaceDoc {
    fn default() -> Self {
        Self::new()
    }
}

impl WorkspaceDoc {
    /// Fresh, empty workspace doc.
    pub fn new() -> Self {
        Self {
            doc: LoroDoc::new(),
        }
    }

    /// Wrap an existing doc (e.g. imported from a snapshot).
    pub fn from_doc(doc: LoroDoc) -> Self {
        Self { doc }
    }

    pub fn doc(&self) -> &LoroDoc {
        &self.doc
    }

    /// Export a snapshot (persistence) — `ExportMode::Snapshot`.
    pub fn export_snapshot(&self) -> Result<Vec<u8>, DocError> {
        self.doc
            .export(ExportMode::Snapshot)
            .map_err(|e| DocError::Schema(e.to_string()))
    }

    // ── devices ─────────────────────────────────────────────────────────────

    /// Upsert a full device row (writer discipline: callers pass their OWN device).
    pub fn upsert_device(&self, device: &Device) -> Result<(), DocError> {
        let row = self.row("devices", &device.id)?;
        row.insert("id", device.id.as_str())?;
        row.insert("name", device.name.as_str())?;
        row.insert("platform", device.platform.as_str())?;
        set_opt_ms(&row, "lastSeenAt", device.last_seen_at)?;
        set_opt_ms(&row, "createdAt", device.created_at)?;
        set_opt_str(&row, "version", device.version.as_deref())?;
        set_opt_str(
            &row,
            "cursorSdkVersion",
            device.cursor_sdk_version.as_deref(),
        )?;
        // An old engine can update its app version without knowing SDK fields.
        // Treat retained SDK metadata as unknown after such a downgrade.
        set_opt_str(&row, "cursorSdkEngineVersion", device.version.as_deref())?;
        row.insert(
            "capabilities",
            crate::schema::loro_value_from_json(&serde_json::json!(&device.capabilities)),
        )?;
        self.doc.commit();
        Ok(())
    }

    /// LWW rename (settings UI; any device may write). `false` when no such row.
    pub fn rename_device(&self, device_id: &str, name: &str) -> Result<bool, DocError> {
        let Some(row) = self.existing_row("devices", device_id) else {
            return Ok(false);
        };
        row.insert("name", name)?;
        self.doc.commit();
        Ok(true)
    }

    /// Stamp `lastSeenAt` on an existing device row (boot/shutdown only — periodic
    /// liveness rides ephemeral presence, never the oplog). `false` when no such row.
    pub fn set_device_last_seen(
        &self,
        device_id: &str,
        at: DateTime<Utc>,
    ) -> Result<bool, DocError> {
        let Some(row) = self.existing_row("devices", device_id) else {
            return Ok(false);
        };
        row.insert("lastSeenAt", at.timestamp_millis())?;
        self.doc.commit();
        Ok(true)
    }

    pub fn read_devices(&self) -> Result<Vec<Device>, DocError> {
        let mut devices: Vec<Device> = self
            .read_rows::<RawDevice>("devices")?
            .into_iter()
            .map(Device::from)
            .collect();
        devices.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(devices)
    }

    // ── spaces ──────────────────────────────────────────────────────────────

    /// Upsert a full space row (creation from any device; owner-only fields are
    /// enforced one layer up, in the engine).
    pub fn upsert_space(&self, space: &Space) -> Result<(), DocError> {
        let row = self.row("spaces", &space.id)?;
        row.insert("id", space.id.as_str())?;
        row.insert("deviceId", space.device_id.as_str())?;
        row.insert("path", space.path.as_str())?;
        set_opt_str(&row, "name", space.name.as_deref())?;
        row.insert("gitDetected", space.git_detected)?;
        set_opt_ms(&row, "gitCheckedAt", space.git_checked_at)?;
        set_opt_str(&row, "checkoutId", space.checkout_id.as_deref())?;
        set_opt_str(&row, "repositoryId", space.repository_id.as_deref())?;
        set_opt_str(&row, "remoteRepository", space.remote_repository.as_deref())?;
        row.insert("createdAt", space.created_at.timestamp_millis())?;
        self.doc.commit();
        Ok(())
    }

    pub fn space(&self, space_id: &str) -> Result<Option<Space>, DocError> {
        Ok(self.read_spaces()?.into_iter().find(|s| s.id == space_id))
    }

    pub fn read_spaces(&self) -> Result<Vec<Space>, DocError> {
        let mut spaces: Vec<Space> = self
            .read_rows::<RawSpace>("spaces")?
            .into_iter()
            .map(Space::from)
            .collect();
        spaces.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(spaces)
    }

    /// LWW display-name set from any device; `None` clears back to the derived
    /// name (basename of path). `false` when no such row.
    pub fn rename_space(&self, space_id: &str, name: Option<&str>) -> Result<bool, DocError> {
        let Some(row) = self.existing_row("spaces", space_id) else {
            return Ok(false);
        };
        set_opt_str(&row, "name", name)?;
        self.doc.commit();
        Ok(true)
    }

    /// Owner-stamped git presence for the space folder (SpacesSync; ownership is
    /// asserted by the engine layer, this is mechanism only). `false` when no
    /// such row.
    pub fn set_space_git(
        &self,
        space_id: &str,
        detected: bool,
        checkout_id: Option<&str>,
        repository_id: Option<&str>,
        remote_repository: Option<&str>,
        checked_at: DateTime<Utc>,
    ) -> Result<bool, DocError> {
        let Some(row) = self.existing_row("spaces", space_id) else {
            return Ok(false);
        };
        row.insert("gitDetected", detected)?;
        set_opt_str(&row, "checkoutId", checkout_id)?;
        set_opt_str(&row, "repositoryId", repository_id)?;
        set_opt_str(&row, "remoteRepository", remote_repository)?;
        row.insert("gitCheckedAt", checked_at.timestamp_millis())?;
        self.doc.commit();
        Ok(true)
    }

    /// Hard-delete a space and cascade to its chats: tombstone every chat row
    /// (and session-status row) whose `spaceId` matches, then the space row —
    /// one commit. Per-chat transcript docs remain (orphaned, accepted).
    /// Returns the removed chat ids so the engine can drop local state.
    pub fn delete_space(&self, space_id: &str) -> Result<DeletedSpace, DocError> {
        let spaces = self.doc.get_map("spaces");
        let existed = spaces.get(space_id).is_some();
        let chat_ids: Vec<String> = self
            .read_chats()?
            .into_iter()
            .filter(|c| c.space_id.as_deref() == Some(space_id))
            .map(|c| c.id)
            .collect();
        let chats = self.doc.get_map("chats");
        let sessions = self.doc.get_map("sessions");
        for chat_id in &chat_ids {
            chats.delete(chat_id)?;
            sessions.delete(chat_id)?;
        }
        spaces.delete(space_id)?;
        self.doc.commit();
        Ok(DeletedSpace { existed, chat_ids })
    }

    // ── chats ───────────────────────────────────────────────────────────────

    /// Upsert a full chat row (host device, or CreateChat targeting a device).
    pub fn upsert_chat(&self, chat: &Chat) -> Result<(), DocError> {
        let row = self.row("chats", &chat.id)?;
        row.insert("id", chat.id.as_str())?;
        row.insert("deviceId", chat.device_id.as_str())?;
        set_opt_str(&row, "title", chat.title.as_deref())?;
        row.insert("archived", chat.archived)?;
        set_opt_str(&row, "cwd", chat.cwd.as_deref())?;
        set_opt_str(&row, "branch", chat.branch.as_deref())?;
        set_opt_str(&row, "checkoutId", chat.checkout_id.as_deref())?;
        match &chat.source_context {
            Some(context) => row.insert(
                "sourceContext",
                LoroValue::from(serde_json::to_value(context)?),
            )?,
            None => row.delete("sourceContext")?,
        }
        match &chat.config {
            Some(config) => row.insert("config", LoroValue::from(serde_json::to_value(config)?))?,
            None => row.delete("config")?,
        }
        set_opt_str(
            &row,
            "lastMessagePreview",
            chat.last_message_preview.as_deref(),
        )?;
        set_opt_ms(&row, "lastMessageAt", chat.last_message_at)?;
        row.insert("createdAt", chat.created_at.timestamp_millis())?;
        // Preserved on full-row upserts (set_chat_activity/set_chat_host read →
        // modify → upsert; dropping these here would silently amnesia the chat).
        set_opt_str(&row, "harnessSessionId", chat.harness_session_id.as_deref())?;
        set_opt_str(
            &row,
            "harnessSessionCwd",
            chat.harness_session_cwd.as_deref(),
        )?;
        set_opt_str(&row, "spaceId", chat.space_id.as_deref())?;
        set_opt_str(&row, "parentChatId", chat.parent_chat_id.as_deref())?;
        set_opt_ms(&row, "lastSeenAt", chat.last_seen_at)?;
        set_opt_str(&row, "threadId", chat.thread_id.as_deref())?;
        self.doc.commit();
        Ok(())
    }

    /// Synced seen marker (LWW) with a monotonic guard: no oplog write when the
    /// stored stamp is already >= `at` (idempotence backstop — the UI also
    /// guards on "currently unseen" before calling). `false` when no such row.
    pub fn set_chat_seen(&self, chat_id: &str, at: DateTime<Utc>) -> Result<bool, DocError> {
        let Some(row) = self.existing_row("chats", chat_id) else {
            return Ok(false);
        };
        let stamp = |key| match row.get(key) {
            Some(loro::ValueOrContainer::Value(LoroValue::I64(ms))) => Some(ms),
            _ => None,
        };
        // Seeing a chat covers its latest message, even one dated ahead of
        // this clock; otherwise it would read as unseen after every mark.
        let at = at
            .timestamp_millis()
            .max(stamp("lastMessageAt").unwrap_or(i64::MIN));
        if stamp("lastSeenAt").is_some_and(|ms| ms >= at) {
            return Ok(true);
        }
        row.insert("lastSeenAt", at)?;
        self.doc.commit();
        Ok(true)
    }

    pub fn chat(&self, chat_id: &str) -> Result<Option<Chat>, DocError> {
        // Single-row read: this sits on the per-tick `is_host` path, where
        // materializing every chat row per call multiplied with chat count.
        let Some(row) = self.existing_row("chats", chat_id) else {
            return Ok(None);
        };
        let value = row.get_deep_value().to_json_value();
        match serde_json::from_value::<RawChat>(value) {
            Ok(raw) => Ok(Some(raw.into())),
            Err(err) => {
                tracing::warn!(row = %chat_id, error = %err, "skipping malformed chat row");
                Ok(None)
            }
        }
    }

    pub fn read_chats(&self) -> Result<Vec<Chat>, DocError> {
        let mut chats: Vec<Chat> = self
            .read_rows::<RawChat>("chats")?
            .into_iter()
            .map(Chat::from)
            .collect();
        chats.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(chats)
    }

    /// LWW title set from any device. `false` when no such row.
    pub fn rename_chat(&self, chat_id: &str, title: &str) -> Result<bool, DocError> {
        let Some(row) = self.existing_row("chats", chat_id) else {
            return Ok(false);
        };
        row.insert("title", title)?;
        self.doc.commit();
        Ok(true)
    }

    /// LWW archived flag from any device. `false` when no such row.
    pub fn set_chat_archived(&self, chat_id: &str, archived: bool) -> Result<bool, DocError> {
        let Some(row) = self.existing_row("chats", chat_id) else {
            return Ok(false);
        };
        row.insert("archived", archived)?;
        self.doc.commit();
        Ok(true)
    }

    /// Host-side git metadata: the branch checked out at the chat's cwd (HEAD
    /// watcher reconciliation). `false` when no such row.
    pub fn set_chat_branch(&self, chat_id: &str, branch: &str) -> Result<bool, DocError> {
        let Some(row) = self.existing_row("chats", chat_id) else {
            return Ok(false);
        };
        row.insert("branch", branch)?;
        self.doc.commit();
        Ok(true)
    }

    /// Capture repository identity for one conversation. Legacy branch and
    /// checkout fields are written alongside it for older synced clients.
    pub fn set_chat_source_context(
        &self,
        chat_id: &str,
        context: &zuse_protocol::ConversationSourceContext,
    ) -> Result<bool, DocError> {
        let Some(row) = self.existing_row("chats", chat_id) else {
            return Ok(false);
        };
        row.insert(
            "sourceContext",
            LoroValue::from(serde_json::to_value(context)?),
        )?;
        row.insert("branch", context.branch.as_str())?;
        row.insert("checkoutId", context.checkout_id.as_str())?;
        self.doc.commit();
        Ok(true)
    }

    /// Retarget the chat onto another folder — the mid-session "switch to an
    /// existing worktree" move. LWW set;
    /// `false` when no such row. Harness resume is cwd-scoped, so the next
    /// run in the new folder starts a fresh harness conversation by design.
    pub fn set_chat_cwd(&self, chat_id: &str, cwd: &str) -> Result<bool, DocError> {
        let Some(row) = self.existing_row("chats", chat_id) else {
            return Ok(false);
        };
        row.insert("cwd", cwd)?;
        self.doc.commit();
        Ok(true)
    }

    /// Host-side checkout identity for the chat's cwd (diff grouping key).
    /// `false` when no such row.
    pub fn set_chat_checkout(&self, chat_id: &str, checkout_id: &str) -> Result<bool, DocError> {
        let Some(row) = self.existing_row("chats", chat_id) else {
            return Ok(false);
        };
        row.insert("checkoutId", checkout_id)?;
        self.doc.commit();
        Ok(true)
    }

    /// LWW config set. `false` when no such row.
    pub fn set_chat_config(&self, chat_id: &str, config: &ChatConfig) -> Result<bool, DocError> {
        let Some(row) = self.existing_row("chats", chat_id) else {
            return Ok(false);
        };
        row.insert("config", LoroValue::from(serde_json::to_value(config)?))?;
        self.doc.commit();
        Ok(true)
    }

    /// Host-side resume continuity: the harness-native session id of the chat's
    /// latest run and the cwd it was created under (zuse stored the same pair
    /// on the chats table). An empty
    /// `session_id` is the explicit "do not resume" tombstone written after a
    /// harness rejects a resume. `false` when no such row.
    pub fn set_chat_harness_session(
        &self,
        chat_id: &str,
        session_id: &str,
        cwd: &str,
    ) -> Result<bool, DocError> {
        let Some(row) = self.existing_row("chats", chat_id) else {
            return Ok(false);
        };
        row.insert("harnessSessionId", session_id)?;
        row.insert("harnessSessionCwd", cwd)?;
        self.doc.commit();
        Ok(true)
    }

    /// Host-side sidebar freshness: preview + timestamp of the latest message.
    /// `false` when no such row.
    pub fn set_chat_last_message(
        &self,
        chat_id: &str,
        preview: &str,
        at: DateTime<Utc>,
    ) -> Result<bool, DocError> {
        let Some(row) = self.existing_row("chats", chat_id) else {
            return Ok(false);
        };
        row.insert("lastMessagePreview", preview)?;
        row.insert("lastMessageAt", at.timestamp_millis())?;
        self.doc.commit();
        Ok(true)
    }

    /// Tombstone: delete the chat row (and its session-status row). The per-chat
    /// session doc remains — DeleteChat removes the index entry, not the transcript.
    pub fn delete_chat(&self, chat_id: &str) -> Result<bool, DocError> {
        let chats = self.doc.get_map("chats");
        let existed = chats.get(chat_id).is_some();
        chats.delete(chat_id)?;
        self.doc.get_map("sessions").delete(chat_id)?;
        self.doc.commit();
        Ok(existed)
    }

    // ── sessions ────────────────────────────────────────────────────────────

    /// Upsert a session-status row (writer discipline: each device writes only its
    /// own runs' rows). Staleness is checked client-side against `updatedAt`.
    pub fn upsert_session(&self, session: &Session) -> Result<(), DocError> {
        let row = self.row("sessions", &session.chat_id)?;
        row.insert("chatId", session.chat_id.as_str())?;
        row.insert("deviceId", session.device_id.as_str())?;
        row.insert("status", status_str(session.status))?;
        row.insert(
            "lastCompletedTurnAutomatic",
            session.last_completed_turn_automatic,
        )?;
        set_opt_ms(&row, "lastCompletedTurnAt", session.last_completed_turn_at)?;
        set_opt_ms(&row, "lastUrgentAt", session.last_urgent_at)?;
        set_opt_str(
            &row,
            "lastCompletedTurn",
            session.last_completed_turn.as_deref(),
        )?;
        set_opt_ms(&row, "startedAt", session.started_at)?;
        row.insert("updatedAt", session.updated_at.timestamp_millis())?;
        row.insert("runningSubagents", i64::from(session.running_subagents))?;
        set_opt_str(
            &row,
            "awaitingInput",
            session.awaiting_input.map(|kind| match kind {
                zuse_protocol::AwaitingInputKind::Question => "question",
                zuse_protocol::AwaitingInputKind::Permission => "permission",
                zuse_protocol::AwaitingInputKind::Plan => "plan",
            }),
        )?;
        // One JSON string: the list is replaced whole on every change, so a
        // nested container would only add merge state nobody reads.
        let background = (!session.background_tasks.is_empty())
            .then(|| serde_json::to_string(&session.background_tasks))
            .transpose()?;
        set_opt_str(&row, "backgroundTasks", background.as_deref())?;
        set_opt_str(&row, "notice", session.notice.as_deref())?;
        let prompt_suggestion = session
            .prompt_suggestion
            .as_ref()
            .map(serde_json::to_string)
            .transpose()?;
        set_opt_str(&row, "promptSuggestion", prompt_suggestion.as_deref())?;
        self.doc.commit();
        Ok(())
    }

    pub fn read_sessions(&self) -> Result<Vec<Session>, DocError> {
        let mut sessions: Vec<Session> = self
            .read_rows::<RawSession>("sessions")?
            .into_iter()
            .map(Session::from)
            .collect();
        sessions.sort_by(|a, b| a.chat_id.cmp(&b.chat_id));
        Ok(sessions)
    }

    // ── whole-doc read ──────────────────────────────────────────────────────

    pub fn read_all(&self) -> Result<WorkspaceState, DocError> {
        Ok(WorkspaceState {
            devices: self.read_devices()?,
            spaces: self.read_spaces()?,
            chats: self.read_chats()?,
            sessions: self.read_sessions()?,
        })
    }

    // ── meta ────────────────────────────────────────────────────────────────

    /// Stamp `meta.schemaVersion` when absent or lower (idempotent — steady
    /// state adds nothing to the oplog). Returns the version now in the doc.
    pub fn ensure_schema_version(&self) -> Result<i64, DocError> {
        let meta = self.doc.get_map("meta");
        let current = match meta.get("schemaVersion") {
            Some(loro::ValueOrContainer::Value(LoroValue::I64(v))) => Some(v),
            _ => None,
        };
        match current {
            Some(v) if v >= WORKSPACE_SCHEMA_VERSION => Ok(v),
            _ => {
                meta.insert("schemaVersion", WORKSPACE_SCHEMA_VERSION)?;
                self.doc.commit();
                Ok(WORKSPACE_SCHEMA_VERSION)
            }
        }
    }

    // ── row plumbing ────────────────────────────────────────────────────────

    /// The row map for `key`, creating it when absent.
    fn row(&self, container: &str, key: &str) -> Result<LoroMap, DocError> {
        let parent = self.doc.get_map(container);
        match parent.get(key) {
            Some(loro::ValueOrContainer::Container(loro::Container::Map(map))) => Ok(map),
            _ => Ok(parent.insert_container(key, LoroMap::new())?),
        }
    }

    /// The row map for `key`, or `None` when the row doesn't exist.
    fn existing_row(&self, container: &str, key: &str) -> Option<LoroMap> {
        match self.doc.get_map(container).get(key) {
            Some(loro::ValueOrContainer::Container(loro::Container::Map(map))) => Some(map),
            _ => None,
        }
    }

    /// All rows of a container as typed values (malformed rows are skipped with a
    /// warning rather than failing the whole read — a bad peer must not blind us).
    fn read_rows<T: serde::de::DeserializeOwned>(
        &self,
        container: &str,
    ) -> Result<Vec<T>, DocError> {
        let value = self.doc.get_map(container).get_deep_value().to_json_value();
        let serde_json::Value::Object(rows) = value else {
            return Ok(Vec::new());
        };
        let mut out = Vec::with_capacity(rows.len());
        for (key, row) in rows {
            match serde_json::from_value::<T>(row) {
                Ok(parsed) => out.push(parsed),
                Err(err) => {
                    tracing::warn!(container, row = %key, error = %err, "skipping malformed workspace row");
                }
            }
        }
        Ok(out)
    }
}

fn set_opt_str(row: &LoroMap, key: &str, value: Option<&str>) -> Result<(), DocError> {
    match value {
        Some(v) => row.insert(key, v)?,
        None => row.delete(key)?,
    }
    Ok(())
}

fn set_opt_ms(row: &LoroMap, key: &str, value: Option<DateTime<Utc>>) -> Result<(), DocError> {
    match value {
        Some(at) => row.insert(key, at.timestamp_millis())?,
        None => row.delete(key)?,
    }
    Ok(())
}

fn status_str(status: SessionStatus) -> &'static str {
    match status {
        SessionStatus::Idle => "idle",
        SessionStatus::Working => "working",
        SessionStatus::AwaitingInput => "awaitingInput",
        SessionStatus::Errored => "errored",
    }
}

fn dt(ms: i64) -> DateTime<Utc> {
    DateTime::from_timestamp_millis(ms).unwrap_or(DateTime::UNIX_EPOCH)
}

// ── doc-resident row shapes (epoch-millis timestamps) ───────────────────────

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RawDevice {
    id: String,
    name: String,
    platform: String,
    #[serde(default)]
    last_seen_at: Option<i64>,
    #[serde(default)]
    created_at: Option<i64>,
    #[serde(default)]
    version: Option<String>,
    #[serde(default)]
    cursor_sdk_version: Option<String>,
    #[serde(default)]
    cursor_sdk_engine_version: Option<String>,
    #[serde(default)]
    capabilities: Vec<String>,
}

impl From<RawDevice> for Device {
    fn from(raw: RawDevice) -> Self {
        let sdk_version = raw
            .cursor_sdk_version
            .filter(|_| raw.version.is_some() && raw.version == raw.cursor_sdk_engine_version);
        Device {
            id: raw.id,
            name: raw.name,
            platform: raw.platform,
            last_seen_at: raw.last_seen_at.map(dt),
            created_at: raw.created_at.map(dt),
            version: raw.version,
            cursor_sdk_version: sdk_version,
            capabilities: raw.capabilities,
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RawSpace {
    id: String,
    device_id: String,
    path: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    git_detected: bool,
    #[serde(default)]
    git_checked_at: Option<i64>,
    #[serde(default)]
    checkout_id: Option<String>,
    #[serde(default)]
    repository_id: Option<String>,
    #[serde(default)]
    remote_repository: Option<String>,
    #[serde(default)]
    created_at: i64,
}

impl From<RawSpace> for Space {
    fn from(raw: RawSpace) -> Self {
        Space {
            id: raw.id,
            device_id: raw.device_id,
            path: raw.path,
            name: raw.name,
            git_detected: raw.git_detected,
            git_checked_at: raw.git_checked_at.map(dt),
            checkout_id: raw.checkout_id,
            repository_id: raw.repository_id,
            remote_repository: raw.remote_repository,
            created_at: dt(raw.created_at),
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RawChat {
    id: String,
    device_id: String,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    archived: bool,
    #[serde(default)]
    cwd: Option<String>,
    #[serde(default)]
    branch: Option<String>,
    #[serde(default)]
    checkout_id: Option<String>,
    #[serde(default)]
    source_context: Option<zuse_protocol::ConversationSourceContext>,
    /// LENIENT: a config this build can't decode (a harness/reasoning/sandbox
    /// id from a NEWER peer — field incident: pre-v0.2.10 laptops dropped
    /// every `"opencode"` chat row wholesale, so new sessions silently never
    /// appeared in the sidebar) degrades to `None` instead of failing the
    /// row. The chat stays visible and selectable with generic defaults;
    /// up-to-date devices still see the real config.
    #[serde(default, deserialize_with = "lenient_chat_config")]
    config: Option<ChatConfig>,
    #[serde(default)]
    last_message_preview: Option<String>,
    #[serde(default)]
    last_message_at: Option<i64>,
    #[serde(default)]
    created_at: i64,
    #[serde(default)]
    harness_session_id: Option<String>,
    #[serde(default)]
    harness_session_cwd: Option<String>,
    #[serde(default)]
    space_id: Option<String>,
    #[serde(default)]
    last_seen_at: Option<i64>,
    #[serde(default)]
    room_gen: Option<u32>,
    #[serde(default)]
    parent_chat_id: Option<String>,
    #[serde(default)]
    thread_id: Option<String>,
}

/// Decode a chat row's `config` leniently: unknown enum values (a newer
/// peer's harness id, reasoning level or sandbox mode) cost the CONFIG, not
/// the row. Mirrors the transcript salvage rule: a missing field must cost
/// at most what the field carried.
fn lenient_chat_config<'de, D>(deserializer: D) -> Result<Option<ChatConfig>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = Option::<serde_json::Value>::deserialize(deserializer)?;
    Ok(value.and_then(|value| match serde_json::from_value::<ChatConfig>(value) {
        Ok(config) => Some(config),
        Err(err) => {
            tracing::warn!(error = %err, "chat config from a newer peer; showing the row without it");
            None
        }
    }))
}

impl From<RawChat> for Chat {
    fn from(raw: RawChat) -> Self {
        Chat {
            id: raw.id,
            device_id: raw.device_id,
            title: raw.title,
            archived: raw.archived,
            cwd: raw.cwd,
            branch: raw.branch,
            checkout_id: raw.checkout_id,
            source_context: raw.source_context,
            config: raw.config,
            last_message_preview: raw.last_message_preview,
            last_message_at: raw.last_message_at.map(dt),
            created_at: dt(raw.created_at),
            harness_session_id: raw.harness_session_id,
            harness_session_cwd: raw.harness_session_cwd,
            space_id: raw.space_id,
            last_seen_at: raw.last_seen_at.map(dt),
            room_gen: raw.room_gen,
            parent_chat_id: raw.parent_chat_id,
            thread_id: raw.thread_id,
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RawSession {
    #[serde(default)]
    last_completed_turn_automatic: bool,
    #[serde(default)]
    last_completed_turn_at: Option<i64>,
    #[serde(default)]
    last_urgent_at: Option<i64>,
    #[serde(default)]
    last_completed_turn: Option<String>,
    chat_id: String,
    device_id: String,
    status: SessionStatus,
    #[serde(default)]
    started_at: Option<i64>,
    #[serde(default)]
    updated_at: i64,
    #[serde(default)]
    running_subagents: u32,
    #[serde(default)]
    awaiting_input: Option<zuse_protocol::AwaitingInputKind>,
    /// JSON list written by [`WorkspaceDoc::upsert_session`]; unreadable
    /// content (a newer writer's shape) reads as no tasks.
    #[serde(default)]
    background_tasks: Option<String>,
    #[serde(default)]
    notice: Option<String>,
    #[serde(default)]
    prompt_suggestion: Option<String>,
}

impl From<RawSession> for Session {
    fn from(raw: RawSession) -> Self {
        Session {
            last_completed_turn_automatic: raw.last_completed_turn_automatic,
            last_completed_turn_at: raw.last_completed_turn_at.map(dt),
            last_urgent_at: raw.last_urgent_at.map(dt),
            last_completed_turn: raw.last_completed_turn,
            chat_id: raw.chat_id,
            device_id: raw.device_id,
            status: raw.status,
            started_at: raw.started_at.map(dt),
            updated_at: dt(raw.updated_at),
            running_subagents: raw.running_subagents,
            awaiting_input: raw.awaiting_input,
            background_tasks: raw
                .background_tasks
                .and_then(|json| serde_json::from_str(&json).ok())
                .unwrap_or_default(),
            notice: raw.notice,
            prompt_suggestion: raw
                .prompt_suggestion
                .and_then(|json| serde_json::from_str(&json).ok()),
        }
    }
}
