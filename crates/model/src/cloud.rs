//! Read-only cloud context shared by native and browser viewports.
mod retained_history;
use crate::schema::SessionMessageEntry;
use crate::transcript_delta::TranscriptUpdate;
pub use retained_history::{merge_loaded_prefix, precedes_shown};
use serde::{Deserialize, Serialize};
use zuse_protocol::Chat;
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Cursor {
    pub epoch: String,
    pub version: i64,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Head {
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub slack_results: std::collections::BTreeMap<String, zuse_protocol::slack::TurnResult>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_usage: Option<zuse_protocol::usage::CheckpointUsage>,
    pub schema_version: u32,
    pub payload_format: String,
    pub workspace_id: String,
    pub session_id: String,
    pub runtime_generation: i64,
    pub cursor: Cursor,
    pub chat: Chat,
    pub conversations: Vec<Chat>,
    pub transcript: TranscriptUpdate,
    pub queue: serde_json::Value,
    pub queue_paused: bool,
    pub older_message_sequence: Option<i64>,
}

/// Overlay server-persisted chat settings onto a cached head when revalidating
/// by cursor without re-downloading the full transcript payload.
pub fn overlay_saved_config(head: &mut Head, session: &str, config: &serde_json::Value) {
    if !config.is_object() {
        return;
    }
    let Ok(parsed) = serde_json::from_value::<zuse_protocol::ChatConfig>(config.clone()) else {
        return;
    };
    if head.chat.id == session {
        head.chat.config = Some(parsed.clone());
    }
    for chat in &mut head.conversations {
        if chat.id == session {
            chat.config = Some(parsed.clone());
        }
    }
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Page {
    pub schema_version: u32,
    pub payload_format: String,
    pub workspace_id: String,
    pub session_id: String,
    pub runtime_generation: i64,
    pub cursor: Cursor,
    pub before_sequence: i64,
    pub entries: Vec<SessionMessageEntry>,
    pub older_message_sequence: Option<i64>,
}
#[derive(Default, Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalMirrorCleanup {
    pub state: String,
    pub removed: usize,
    pub preserved: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}
impl LocalMirrorCleanup {
    pub fn pending() -> Self {
        Self {
            state: "pending".into(),
            ..Self::default()
        }
    }
}
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Workspace {
    pub workspace_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<i64>,
    pub chat_id: String,
    pub initial_session_id: String,
    pub branch: String,
    pub state: String,
    pub desired_state: String,
    pub status_code: String,
    pub revision: i64,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub rpc_protocol: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_mirror_cleanup: Option<LocalMirrorCleanup>,
    #[serde(
        default,
        deserialize_with = "read_archive_status",
        skip_serializing_if = "Option::is_none"
    )]
    pub archive_status: Option<zuse_protocol::cloud::CloudArchiveStatus>,
    /// A setup chat: it can change the account's machine image
    /// (`zuse_protocol::machine_setup::WORKSPACE_FIELD`). Older servers
    /// leave it out.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub machine_setup: bool,
    /// `"zapper"` (pre-rename, still what servers write) for an Intern's computer, which is never a chat
    /// (`zuse_protocol::interns::COMPUTER_PURPOSE_FIELD`). Older servers
    /// leave it out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub computer_purpose: Option<String>,
    /// The Intern owning this computer, when it is one. Servers send it under
    /// its pre-rename name (`zapperId`); either reads.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "zapperId",
        alias = "internId"
    )]
    pub intern_id: Option<String>,
    /// The Intern whose thread this computer runs
    /// (`zuse_protocol::interns::THREAD_FIELD`): it is that Intern's, never
    /// a project chat. Older servers leave it out.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "zapperThread",
        alias = "internThread"
    )]
    pub intern_thread: Option<zuse_protocol::cloud_orchestration::InternThread>,
    /// How this chat is shared in its workspace, from the caller's point of view.
    #[serde(
        default,
        deserialize_with = "read_sharing",
        skip_serializing_if = "Option::is_none"
    )]
    pub sharing: Option<ChatSharing>,
}
/// A cloud chat's sharing badge. `your_permission` is `"view"` or `"edit"`;
/// view-only chats are read-only for the caller.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatSharing {
    /// `"private"` or `"organization"`.
    pub audience: String,
    pub your_permission: String,
    /// Set for chats someone else created.
    #[serde(default)]
    pub creator_display_name: Option<String>,
    /// Shared with anyone besides its creator.
    #[serde(default)]
    pub shared: bool,
    /// The caller created the chat and may change its sharing.
    #[serde(default)]
    pub can_manage: bool,
}
impl ChatSharing {
    pub fn read_only(&self) -> bool {
        self.your_permission != "edit"
    }
}
fn read_sharing<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<ChatSharing>, D::Error> {
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(serde_json::from_value(value).ok())
}
fn read_archive_status<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<zuse_protocol::cloud::CloudArchiveStatus>, D::Error> {
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(serde_json::from_value(value).ok())
}
impl Workspace {
    pub fn archive_status(&self) -> Option<&zuse_protocol::cloud::CloudArchiveStatus> {
        self.archive_status.as_ref().filter(|status| {
            status.workspace_id == self.workspace_id
                && status.archived
                && self.archived()
                && !self.deleting()
        })
    }
    pub fn recovery_pending(&self) -> bool {
        use zuse_protocol::cloud::ArchivePhase;
        self.archive_status().is_some_and(|status| {
            status.error_code.is_none()
                && matches!(
                    status.phase,
                    Some(
                        ArchivePhase::Uploading
                            | ArchivePhase::Verifying
                            | ArchivePhase::Retiring
                            | ArchivePhase::Restoring
                    )
                )
        })
    }
    pub fn archived(&self) -> bool {
        matches!(self.state.as_str(), "archiving" | "archived") || self.desired_state == "archived"
    }
    pub fn deleting(&self) -> bool {
        self.desired_state == "deleted" && self.state != "deleted"
    }
    pub fn archive_visible(&self) -> bool {
        self.archived()
            || self.deleting()
            || (self.state == "deleted" && (self.cleanup_pending() || self.cleanup_failed()))
    }
    pub fn cleanup_pending(&self) -> bool {
        self.local_mirror_cleanup
            .as_ref()
            .is_some_and(|s| s.state == "pending")
    }
    pub fn cleanup_failed(&self) -> bool {
        self.local_mirror_cleanup
            .as_ref()
            .is_some_and(|s| s.state == "error")
    }
    pub fn cleanup_label(&self) -> Option<&str> {
        self.local_mirror_cleanup
            .as_ref()
            .and_then(|s| match s.state.as_str() {
                "pending" => Some("Cleaning up the local mirror…"),
                "error" => s.error.as_deref(),
                _ => None,
            })
    }
    pub fn delete_failed(&self) -> bool {
        self.deleting() && self.status_code.starts_with("cloud_")
    }
    pub fn deletion_label(&self) -> &'static str {
        match self.status_code.as_str() {
            _ if self.delete_failed() => "Deletion could not finish. Retry to continue cleanup.",
            "delete-waiting-for-execution" => "Stopping background work…",
            "delete-provider-cleanup" => "Removing cloud workspace…",
            "delete-purging-data" => "Removing saved history and backups…",
            "delete-clearing-metadata" => "Finishing deletion…",
            _ => "Deleting cloud thread…",
        }
    }
    pub fn label(&self) -> &str {
        self.title
            .as_deref()
            .filter(|s| !s.is_empty())
            .unwrap_or(&self.branch)
    }
}
#[derive(Clone, Default)]
pub struct ArchivedCloud {
    pub account: Option<String>,
    pub rows: Vec<Workspace>,
    pub selected: Option<String>,
    pub head: Option<Head>,
    pub loading: bool,
    pub busy: bool,
    pub error: Option<String>,
    pub revision: u64,
}
impl ArchivedCloud {
    pub fn clear(&mut self) {
        let rev = self.revision.wrapping_add(1);
        *self = Self::default();
        self.revision = rev;
    }
    pub fn select(&mut self, id: &str) -> Option<u64> {
        if !self
            .rows
            .iter()
            .any(|w| w.workspace_id == id && w.archived())
        {
            return None;
        }
        self.revision = self.revision.wrapping_add(1);
        self.selected = Some(id.into());
        self.head = None;
        self.error = None;
        self.loading = true;
        Some(self.revision)
    }
    pub fn receive(&mut self, revision: u64, head: Head) -> bool {
        if self.revision != revision || self.selected.as_deref() != Some(head.workspace_id.as_str())
        {
            return false;
        }
        if let Some(row) = self
            .rows
            .iter_mut()
            .find(|r| r.workspace_id == head.workspace_id)
        {
            row.title = head.chat.title.clone();
        }
        self.head = Some(head);
        self.loading = false;
        true
    }
    pub fn list(&mut self, account: String, mut rows: Vec<Workspace>) {
        if self.account.as_deref() != Some(&account) {
            self.clear();
        }
        for row in &mut rows {
            if row.title.is_none() {
                row.title = self
                    .rows
                    .iter()
                    .find(|old| old.workspace_id == row.workspace_id)
                    .and_then(|old| old.title.clone());
            }
        }
        self.account = Some(account);
        self.rows = rows;
        if self.selected.as_ref().is_some_and(|id| {
            !self
                .rows
                .iter()
                .any(|r| &r.workspace_id == id && r.archived())
        }) {
            self.back();
        }
    }
    pub fn update_workspace(&mut self, mut row: Workspace) {
        if let Some(old) = self
            .rows
            .iter_mut()
            .find(|r| r.workspace_id == row.workspace_id)
        {
            if row.title.is_none() {
                row.title = old.title.clone();
            }
            *old = row;
        } else {
            self.rows.push(row);
        }
        self.back();
    }
    pub fn deleting(&self) -> bool {
        self.rows.iter().any(Workspace::deleting)
    }
    pub fn needs_poll(&self) -> bool {
        self.rows.iter().any(|r| {
            r.state == "archiving" || r.deleting() || r.cleanup_pending() || r.recovery_pending()
        })
    }
    pub fn back(&mut self) {
        self.selected = None;
        self.head = None;
        self.loading = false;
        self.busy = false;
        self.error = None;
        self.revision = self.revision.wrapping_add(1);
    }
    pub fn restored(&mut self, id: &str) {
        self.rows.retain(|w| w.workspace_id != id);
        self.back();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn workspace(id: &str) -> Workspace {
        Workspace {
            workspace_id: id.into(),
            project_id: None,
            provider_id: None,
            created_at: None,
            updated_at: None,
            chat_id: format!("chat-{id}"),
            initial_session_id: format!("session-{id}"),
            branch: "feature".into(),
            state: "archived".into(),
            desired_state: "archived".into(),
            status_code: "archived".into(),
            revision: 1,
            title: None,
            rpc_protocol: Some("zuse-rpc-v1".into()),
            local_mirror_cleanup: None,
            archive_status: None,
            machine_setup: false,
            computer_purpose: None,
            intern_id: None,
            intern_thread: None,
            sharing: None,
        }
    }
    fn recovery(id: &str, phase: &str) -> zuse_protocol::cloud::CloudArchiveStatus {
        serde_json::from_value(serde_json::json!({"workspaceId":id,"archived":true,"machineRetained":true,
            "backupVerified":false,"computeRetired":false,"verifiedChunks":1,"totalChunks":2,"phase":phase})).unwrap()
    }
    /// Rows carry an Intern's link under its pre-rename names (what servers
    /// write and older apps read); rows under the current names read too.
    #[test]
    fn intern_fields_read_under_either_name_and_write_the_pre_rename_one() {
        let link = serde_json::json!({"coordinatorChatId":"zapper-seo-0",
            "workerChatId":"zapper-worker-1","name":"Audit"});
        for (id, thread, link_id) in [
            ("zapperId", "zapperThread", "zapperId"),
            ("internId", "internThread", "internId"),
        ] {
            let mut row = serde_json::to_value(workspace("one")).unwrap();
            row[id] = serde_json::json!("seo");
            row[thread] = link.clone();
            row[thread][link_id] = serde_json::json!("seo");
            let read: Workspace = serde_json::from_value(row).unwrap();
            assert_eq!(read.intern_id.as_deref(), Some("seo"));
            assert_eq!(read.intern_thread.as_ref().unwrap().intern_id, "seo");
            let wire = serde_json::to_value(&read).unwrap();
            assert_eq!(wire["zapperId"], "seo");
            assert_eq!(wire["zapperThread"]["zapperId"], "seo");
        }
    }
    #[test]
    fn optional_recovery_metadata_round_trips_and_keeps_old_catalogs_readable() {
        let mut row = workspace("one");
        row.archive_status = Some(recovery("one", "verifying"));
        let mut wire = serde_json::to_value(&row).unwrap();
        let read: Workspace = serde_json::from_value(wire.clone()).unwrap();
        assert!(read.recovery_pending());
        assert_eq!(read.archive_status().unwrap().verified_chunks, 1);
        wire["archiveStatus"]["phase"] = serde_json::json!("future-phase");
        let read: Workspace = serde_json::from_value(wire.clone()).unwrap();
        assert!(read.archive_status().is_none());
        wire.as_object_mut().unwrap().remove("archiveStatus");
        assert!(
            serde_json::from_value::<Workspace>(wire)
                .unwrap()
                .archive_status()
                .is_none()
        );
    }

    #[test]
    fn workspace_list_round_trip_preserves_the_sharing_badge() {
        let mut wire = serde_json::to_value(workspace("task")).unwrap();
        assert!(wire.get("sharing").is_none());
        wire["sharing"] = serde_json::json!({"audience":"organization","yourPermission":"view","creatorDisplayName":"Alice","shared":true,"canManage":false});
        let row: Workspace = serde_json::from_value(wire).unwrap();
        let sharing = row.sharing.clone().unwrap();
        assert!(sharing.read_only());
        assert_eq!(sharing.creator_display_name.as_deref(), Some("Alice"));
        assert_eq!(
            serde_json::to_value(&row).unwrap()["sharing"]["yourPermission"],
            "view"
        );
        // A malformed badge never hides the chat.
        let mut wire = serde_json::to_value(workspace("task")).unwrap();
        wire["sharing"] = serde_json::json!("shared");
        assert!(
            serde_json::from_value::<Workspace>(wire)
                .unwrap()
                .sharing
                .is_none()
        );
    }
}
