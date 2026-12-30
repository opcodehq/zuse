//! A cloud Intern's files, on its scope Drive under `/zappers/<intern>/`
//! instead of its computer's disk. The computer calls this with its runtime
//! credential and acts as the person who created it, with their sharing
//! permissions, inside that one folder. Every change carries a command id: a
//! retry returns the first result instead of applying the change again.
use super::*;
use crate::access::{Access, Scope};
use crate::auth::{Membership, MembershipRole, Principal};
use zuse_protocol::drive as wire;

/// Top-level Drive folder holding every Intern's folder.
const INTERNS_FOLDER: &str = "zappers";
/// Top-level Drive folder holding workspace-wide shared team memory.
const TEAM_MEMORY_FOLDER: &str = "team-memory";

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Request {
    /// Every live file (path, version, size) and folder.
    List,
    Snapshot,
    ReadItem {
        item_id: String,
        version: u64,
    },
    Read {
        path: String,
        #[serde(default)]
        version: Option<u64>,
    },
    /// Create a file (`expected_version: 0`) or its next version.
    Write {
        command_id: String,
        path: String,
        content: String,
        expected_version: u64,
        #[serde(default)]
        expected_item_id: Option<String>,
    },
    /// Delete a file, or a folder with everything in it.
    Delete {
        command_id: String,
        path: String,
        /// For a file: the version being deleted.
        #[serde(default)]
        expected_version: Option<u64>,
        #[serde(default)]
        expected_item_id: Option<String>,
    },
    /// Move or rename a file or a folder.
    Move {
        command_id: String,
        path: String,
        to: String,
        #[serde(default)]
        expected_version: Option<u64>,
        #[serde(default)]
        expected_item_id: Option<String>,
    },
    DeleteFolder {
        command_id: String,
        path: String,
        files: Vec<zuse_protocol::interns::InternFileVersion>,
        #[serde(default)]
        expected_item_id: Option<String>,
    },
    MoveFolder {
        command_id: String,
        path: String,
        to: String,
        files: Vec<zuse_protocol::interns::InternFileVersion>,
    },
    /// A file's versions, newest first.
    History {
        path: String,
    },
    CreateFolder {
        command_id: String,
        path: String,
        #[serde(default)]
        must_be_new: bool,
    },
}

fn invalid() -> ApiError {
    ApiError::bad_request("zapper_file_invalid")
}

/// `reports/day-1.md` → ["reports", "day-1.md"]. No empty, `.` or `..` part.
fn segments(path: &str) -> Result<Vec<&str>, ApiError> {
    let parts: Vec<&str> = path.split('/').collect();
    if path.len() > 256
        || parts
            .iter()
            .any(|p| p.is_empty() || matches!(*p, "." | ".."))
    {
        return Err(invalid());
    }
    Ok(parts)
}

impl RuntimeControl {
    /// The computer acts as its creator: the personal owner, or the member
    /// who created it in an organization.
    pub(super) fn computer_access(row: &Value) -> Result<Access, ApiError> {
        let owner = required(row, "account_id")?.to_owned();
        if let Some(organization) = owner.strip_prefix("organization:") {
            let policy = &row["request_config"]["sharingPolicy"];
            let creator = policy["creatorSubject"].as_str().unwrap_or_default();
            let membership = policy["creatorMembershipId"].as_str().unwrap_or_default();
            if creator.is_empty() || membership.is_empty() {
                return Err(ApiError::forbidden("workspace_sharing_policy_invalid"));
            }
            return Ok(Access {
                actor: Principal {
                    account_id: creator.into(),
                },
                scope: Scope::Organization {
                    organization_id: organization.into(),
                },
                owner_id: owner.clone(),
                membership: Some(Membership {
                    id: membership.into(),
                    user_id: creator.into(),
                    organization_id: organization.into(),
                    status: "active".into(),
                    role: MembershipRole {
                        slug: "member".into(),
                    },
                }),
            });
        }
        Ok(Access {
            actor: Principal {
                account_id: owner.clone(),
            },
            scope: Scope::Personal,
            owner_id: owner,
            membership: None,
        })
    }

    /// The Intern's Drive folder, created the first time.
    async fn intern_root(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        id: &str,
        intern: &str,
        access: &Access,
        now: i64,
    ) -> Result<String, ApiError> {
        if intern == zuse_protocol::interns::TEAM_MEMORY_SCOPE {
            return self
                .drive()?
                .ensure_shared_root_tx(tx, access, TEAM_MEMORY_FOLDER, now)
                .await;
        }
        let known: Option<String> = sqlx::query_scalar(
            "SELECT item_id FROM zuse_rust_zapper_drive_roots WHERE workspace_id=$1 AND zapper_id=$2",
        )
        .bind(id)
        .bind(intern)
        .fetch_optional(&mut **tx)
        .await?;
        if let Some(root) = known {
            return Ok(root);
        }
        let drive = self.drive()?;
        let container = if access.scope.organization_id().is_some() {
            format!(
                "{INTERNS_FOLDER}-{}",
                &self
                    .master
                    .digest_api("zapper-container", &access.actor.account_id)[..24]
            )
        } else {
            INTERNS_FOLDER.into()
        };
        let top = match drive.child_tx(tx, access, None, &container).await? {
            Some(top) => top.id,
            None => {
                drive
                    .create_folder_tx(
                        tx,
                        access,
                        wire::NewFolder {
                            parent_id: None,
                            name: container,
                        },
                        now,
                    )
                    .await?
                    .id
            }
        };
        let root = match drive.child_tx(tx, access, Some(&top), intern).await? {
            Some(root) => root.id,
            None => {
                drive
                    .create_folder_tx(
                        tx,
                        access,
                        wire::NewFolder {
                            parent_id: Some(top),
                            name: intern.into(),
                        },
                        now,
                    )
                    .await?
                    .id
            }
        };
        sqlx::query(
            "INSERT INTO zuse_rust_zapper_drive_roots VALUES($1,$2,$3) ON CONFLICT DO NOTHING",
        )
        .bind(id)
        .bind(intern)
        .bind(&root)
        .execute(&mut **tx)
        .await?;
        Ok(sqlx::query_scalar(
            "SELECT item_id FROM zuse_rust_zapper_drive_roots WHERE workspace_id=$1 AND zapper_id=$2",
        )
        .bind(id)
        .bind(intern)
        .fetch_one(&mut **tx)
        .await?)
    }

    /// The folder holding `path`'s last part, creating missing folders when
    /// `create` is set. `None` when a folder is missing.
    async fn folder_of(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        access: &Access,
        root: &str,
        parts: &[&str],
        create: bool,
        now: i64,
    ) -> Result<Option<String>, ApiError> {
        let drive = self.drive()?;
        let mut folder = root.to_owned();
        for name in &parts[..parts.len() - 1] {
            folder = match drive.child_tx(tx, access, Some(&folder), name).await? {
                Some(item) if item.kind == wire::Kind::Folder => item.id,
                Some(_) => return Err(ApiError::conflict("zapper_file_parent_not_folder")),
                None if create => {
                    drive
                        .create_folder_tx(
                            tx,
                            access,
                            wire::NewFolder {
                                parent_id: Some(folder.clone()),
                                name: (*name).into(),
                            },
                            now,
                        )
                        .await?
                        .id
                }
                None => return Ok(None),
            };
        }
        Ok(Some(folder))
    }

    async fn find(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        access: &Access,
        root: &str,
        path: &str,
        now: i64,
    ) -> Result<Option<(String, wire::Item)>, ApiError> {
        let parts = segments(path)?;
        let Some(folder) = self.folder_of(tx, access, root, &parts, false, now).await? else {
            return Ok(None);
        };
        let item = self
            .drive()?
            .child_tx(tx, access, Some(&folder), parts[parts.len() - 1])
            .await?;
        Ok(item.map(|item| (folder, item)))
    }

    /// Every live file under `folder`, with paths relative to the Intern.
    async fn walk(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        access: &Access,
        folder: &str,
        prefix: &str,
        files: &mut Vec<Value>,
        folders: &mut Vec<String>,
        folder_ids: &mut std::collections::BTreeMap<String, String>,
    ) -> Result<(), ApiError> {
        for item in self.drive()?.list_tx(tx, access, Some(folder)).await? {
            let path = format!("{prefix}{}", item.name);
            match item.kind {
                wire::Kind::File => files.push(json!({
                    "path": path,
                    "itemId": item.id,
                    "version": item.version,
                    "sizeBytes": item.size_bytes,
                })),
                wire::Kind::Folder => {
                    folders.push(path.clone());
                    folder_ids.insert(path.clone(), item.id.clone());
                    Box::pin(self.walk(
                        tx,
                        access,
                        &item.id,
                        &format!("{path}/"),
                        files,
                        folders,
                        folder_ids,
                    ))
                    .await?;
                }
            }
        }
        Ok(())
    }

    async fn check_folder_snapshot(
        drive: &crate::drive::Drive<'_>,
        tx: &mut Transaction<'_, Postgres>,
        access: &Access,
        item: &str,
        path: &str,
        expected: Vec<zuse_protocol::interns::InternFileVersion>,
        deleting: bool,
    ) -> Result<(), ApiError> {
        if zuse_protocol::interns::RESERVED_FILES.contains(&path) {
            return Err(invalid());
        }
        let actual = drive.folder_snapshot_tx(tx, access, item).await?;
        let mut actual: std::collections::BTreeMap<_, _> = actual
            .into_iter()
            .filter(|entry| deleting || entry.version != 0)
            .map(|file| {
                (
                    format!("{path}/{}", file.path),
                    (file.version, file.item_id),
                )
            })
            .collect();
        actual.insert(path.to_owned(), (0, Some(item.to_owned())));
        let count = expected.len();
        let expected: std::collections::BTreeMap<_, _> = expected
            .into_iter()
            .map(|file| (file.path, (file.version, file.item_id)))
            .collect();
        if expected.len() != count || actual != expected {
            return Err(ApiError::conflict("zapper_folder_version_conflict"));
        }
        Ok(())
    }

    /// Who a computer's runtime credential acts for, if it is still current.
    pub(crate) async fn runtime_access(
        &self,
        id: &str,
        credential: &str,
        now: i64,
    ) -> Result<Access, ApiError> {
        Ok(self.runtime_identity(id, credential, now).await?.1)
    }

    /// The computer's row, who it acts for, and the sharing that was read,
    /// to check again under a lock.
    async fn runtime_identity(
        &self,
        id: &str,
        credential: &str,
        now: i64,
    ) -> Result<(Value, Access, Option<crate::access::ChatRevision>), ApiError> {
        let row: Value =
            crate::db::chat_row::optional(&self.pool, id, None, crate::db::chat_row::Lock::None)
                .await?
                .ok_or_else(|| ApiError::not_found("cloud_workspace_not_found"))?;
        super::mailbox::runtime_auth(&row, credential, now)?;
        let creator = Self::computer_access(&row)?;
        let fresh = self
            .scope_chat_access(
                id,
                Some(&creator.actor.account_id),
                crate::access::ChatOperation::Write,
            )
            .await?;
        let (access, revision) = match fresh {
            Some((access, revision)) => (access, Some(revision)),
            None => (creator, None),
        };
        Ok((row, access, revision))
    }

    pub async fn runtime_intern_files(
        &self,
        id: &str,
        credential: &str,
        intern: &str,
        request: Request,
        now: i64,
    ) -> Result<Value, ApiError> {
        if intern.is_empty()
            || intern.len() > 160
            || !intern
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
        {
            return Err(invalid());
        }
        let (row, access, revision) = self.runtime_identity(id, credential, now).await?;
        let command = match &request {
            Request::Write { command_id, .. }
            | Request::Delete { command_id, .. }
            | Request::Move { command_id, .. }
            | Request::CreateFolder { command_id, .. }
            | Request::DeleteFolder { command_id, .. }
            | Request::MoveFolder { command_id, .. } => Some(command_id.clone()),
            Request::List
            | Request::Snapshot
            | Request::Read { .. }
            | Request::ReadItem { .. }
            | Request::History { .. } => None,
        };
        let mut tx = self.pool.begin().await?;
        let (current, _, _) = locked_workspace(&mut tx, id).await?;
        super::mailbox::runtime_auth(&current, credential, now)?;
        if current["account_id"] != row["account_id"]
            || Self::computer_access(&current)?.actor.account_id != access.actor.account_id
        {
            return Err(ApiError::conflict("workspace_sharing_changed"));
        }
        if revision
            .as_ref()
            .is_some_and(|revision| !revision.matches(&current))
        {
            return Err(ApiError::conflict("workspace_sharing_changed"));
        }
        // Serialize file commands (per workspace scope for shared team memory,
        // per computer for an Intern's own files) until commit.
        let lock_key = if intern == zuse_protocol::interns::TEAM_MEMORY_SCOPE {
            format!("team-memory:{}", access.owner_id)
        } else {
            format!("zapper-files:{id}")
        };
        if command.is_some() {
            sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
                .bind(&lock_key)
                .execute(&mut *tx)
                .await?;
        }
        if let Some(command) = &command {
            if command.is_empty() || command.len() > 256 {
                return Err(invalid());
            }
            let done: Option<Value> = sqlx::query_scalar(
                "SELECT result FROM zuse_rust_zapper_drive_writes WHERE workspace_id=$1 AND command_id=$2",
            )
            .bind(id)
            .bind(command)
            .fetch_optional(&mut *tx)
            .await?;
            if let Some(result) = done {
                return Ok(result);
            }
        }
        let drive = self.drive()?;
        drive.lock_tree_tx(&mut tx, &access).await?;
        let root = self.intern_root(&mut tx, id, intern, &access, now).await?;
        let result = match request {
            Request::List => {
                let (mut files, mut folders, mut folder_ids) =
                    (vec![], vec![], std::collections::BTreeMap::new());
                self.walk(
                    &mut tx,
                    &access,
                    &root,
                    "",
                    &mut files,
                    &mut folders,
                    &mut folder_ids,
                )
                .await?;
                json!({"files": files, "folders": folders,"folderIds":folder_ids})
            }
            Request::Snapshot => {
                let (mut listing, mut folders, mut folder_ids) =
                    (vec![], vec![], std::collections::BTreeMap::new());
                self.walk(
                    &mut tx,
                    &access,
                    &root,
                    "",
                    &mut listing,
                    &mut folders,
                    &mut folder_ids,
                )
                .await?;
                let other = listing
                    .iter()
                    .filter(|entry| {
                        !zuse_protocol::interns::RESERVED_FILES
                            .contains(&entry["path"].as_str().unwrap_or_default())
                    })
                    .count();
                listing.retain(|entry| {
                    zuse_protocol::interns::RESERVED_FILES
                        .contains(&entry["path"].as_str().unwrap_or_default())
                });
                json!({"files":listing,"otherFileCount":other})
            }
            Request::ReadItem { item_id, version } => {
                let resolved = drive
                    .resolve_version(&mut tx, &access, Some(&root), &item_id, Some(version))
                    .await?;
                tx.commit().await?;
                let (bytes, version) = drive.read_resolved(resolved).await?;
                return Ok(
                    json!({"itemId":item_id,"version":version,"content":String::from_utf8(bytes).map_err(|_|invalid())?}),
                );
            }
            Request::Read { path, version } => {
                let (_, item) = self
                    .find(&mut tx, &access, &root, &path, now)
                    .await?
                    .filter(|(_, item)| item.kind == wire::Kind::File)
                    .ok_or_else(|| ApiError::not_found("zapper_file_not_found"))?;
                let resolved = drive
                    .resolve_version(
                        &mut tx,
                        &access,
                        Some(&root),
                        &item.id,
                        version.or(item.version),
                    )
                    .await?;
                tx.commit().await?;
                let written = resolved.created_at;
                let (bytes, version) = drive.read_resolved(resolved).await?;
                let content = String::from_utf8(bytes)
                    .map_err(|_| ApiError::conflict("zapper_file_not_text"))?;
                return Ok(
                    json!({"path": path, "itemId":item.id,"version": version, "content": content, "updatedAt": written}),
                );
            }
            Request::Write {
                command_id,
                path,
                content,
                expected_version,
                expected_item_id,
            } => {
                let parts = segments(&path)?;
                let folder = self
                    .folder_of(&mut tx, &access, &root, &parts, true, now)
                    .await?
                    .ok_or_else(invalid)?;
                let name = parts[parts.len() - 1];
                let existing = drive
                    .child_tx(&mut tx, &access, Some(&folder), name)
                    .await?;
                if expected_item_id
                    .as_ref()
                    .is_some_and(|id| existing.as_ref().map(|item| &item.id) != Some(id))
                {
                    return Err(ApiError::conflict("zapper_file_identity_conflict"));
                }
                let current = existing.as_ref().and_then(|i| i.version).unwrap_or(0);
                if current != expected_version {
                    return Err(ApiError::conflict("zapper_file_version_conflict"));
                }
                let upload = format!(
                    "zf-{}",
                    &self
                        .master
                        .digest_api("zapper-file", &format!("{id}\n{command_id}"))[..40]
                );
                let staged_item = existing.as_ref().map(|item| item.id.clone());
                let staged = drive
                    .start_upload_tx(
                        &mut tx,
                        &access,
                        wire::StartUpload {
                            upload_id: upload.clone(),
                            parent_id: Some(folder.clone()),
                            item_id: staged_item.clone(),
                            name: name.into(),
                            size_bytes: content.len(),
                            expected_version: staged_item.as_ref().map(|_| expected_version),
                        },
                        now,
                    )
                    .await?;
                // The upload row must outlive an interrupted PUT. No pool connection
                // or metadata lock is held while object storage receives the parts.
                tx.commit().await?;
                let digest = drive
                    .put_upload_bytes(&access, &staged, content.as_bytes())
                    .await?;
                let finished = chrono::Utc::now().timestamp_millis();
                let live = self
                    .scope_chat_access(
                        id,
                        Some(&access.actor.account_id),
                        crate::access::ChatOperation::Write,
                    )
                    .await?;
                let final_access = live.as_ref().map_or(&access, |(fresh, _)| fresh);
                tx = self.pool.begin().await?;
                let (row, _, _) = locked_workspace(&mut tx, id).await?;
                super::mailbox::runtime_auth(&row, credential, finished)?;
                if row["account_id"].as_str() != Some(final_access.owner_id.as_str())
                    || Self::computer_access(&row)?.actor.account_id
                        != final_access.actor.account_id
                {
                    return Err(ApiError::conflict("workspace_sharing_changed"));
                }
                if live
                    .as_ref()
                    .is_some_and(|(_, revision)| !revision.matches(&row))
                {
                    return Err(ApiError::conflict("workspace_sharing_changed"));
                }
                let write_lock_key = if intern == zuse_protocol::interns::TEAM_MEMORY_SCOPE {
                    format!("team-memory:{}", final_access.owner_id)
                } else {
                    format!("zapper-files:{id}")
                };
                sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
                    .bind(&write_lock_key)
                    .execute(&mut *tx)
                    .await?;
                drive.lock_tree_tx(&mut tx, final_access).await?;
                if let Some(done) = sqlx::query_scalar::<_,Value>("SELECT result FROM zuse_rust_zapper_drive_writes WHERE workspace_id=$1 AND command_id=$2").bind(id).bind(&command_id).fetch_optional(&mut *tx).await? {
                    return Ok(done);
                }
                let current_root: Option<String> = if intern
                    == zuse_protocol::interns::TEAM_MEMORY_SCOPE
                {
                    drive
                        .child_tx(&mut tx, final_access, None, TEAM_MEMORY_FOLDER)
                        .await?
                        .map(|item| item.id)
                } else {
                    sqlx::query_scalar("SELECT item_id FROM zuse_rust_zapper_drive_roots WHERE workspace_id=$1 AND zapper_id=$2")
                            .bind(id)
                            .bind(intern)
                            .fetch_optional(&mut *tx)
                            .await?
                };
                if current_root.as_deref() != Some(root.as_str()) {
                    return Err(ApiError::conflict("zapper_file_identity_conflict"));
                }
                let current_parent = self
                    .folder_of(&mut tx, final_access, &root, &parts, false, finished)
                    .await?;
                if current_parent.as_deref() != Some(folder.as_str()) {
                    return Err(ApiError::conflict("zapper_file_identity_conflict"));
                }
                let current_item = drive
                    .child_tx(&mut tx, final_access, Some(&folder), name)
                    .await?;
                if current_item.as_ref().map(|item| &item.id) != staged_item.as_ref()
                    || current_item
                        .as_ref()
                        .and_then(|item| item.version)
                        .unwrap_or(0)
                        != expected_version
                {
                    return Err(ApiError::conflict("zapper_file_version_conflict"));
                }
                let item = drive
                    .commit_upload_tx(
                        &mut tx,
                        final_access,
                        wire::Commit {
                            upload_id: upload,
                            sha256: digest,
                        },
                        finished,
                    )
                    .await?;
                json!({"path": path,"itemId":item.id, "version": item.version})
            }
            Request::Delete {
                path,
                expected_version,
                expected_item_id,
                ..
            } => {
                drive.lock_tree_tx(&mut tx, &access).await?;
                let (_, item) = self
                    .find(&mut tx, &access, &root, &path, now)
                    .await?
                    .ok_or_else(|| ApiError::not_found("zapper_file_not_found"))?;
                if expected_item_id.as_ref().is_some_and(|id| id != &item.id) {
                    return Err(ApiError::conflict("zapper_file_identity_conflict"));
                }
                drive
                    .check_version_tx(&mut tx, &access, &item.id, expected_version)
                    .await?;
                drive.delete_tx(&mut tx, &access, &item.id, now).await?;
                json!({"path": path, "deleted": true})
            }
            Request::Move {
                path,
                to,
                expected_version,
                expected_item_id,
                ..
            } => {
                let parts = segments(&to)?;
                let (_, item) = self
                    .find(&mut tx, &access, &root, &path, now)
                    .await?
                    .ok_or_else(|| ApiError::not_found("zapper_file_not_found"))?;
                if expected_item_id.as_ref().is_some_and(|id| id != &item.id) {
                    return Err(ApiError::conflict("zapper_file_identity_conflict"));
                }
                drive
                    .check_version_tx(&mut tx, &access, &item.id, expected_version)
                    .await?;
                let folder = self
                    .folder_of(&mut tx, &access, &root, &parts, true, now)
                    .await?
                    .ok_or_else(invalid)?;
                drive
                    .change_tx(
                        &mut tx,
                        &access,
                        &item.id,
                        wire::Change {
                            name: Some(parts[parts.len() - 1].into()),
                            parent_id: Some(folder),
                            move_to_top: false,
                        },
                        now,
                    )
                    .await?;
                json!({"path": to})
            }
            Request::DeleteFolder {
                path,
                mut files,
                expected_item_id,
                ..
            } => {
                drive.lock_tree_tx(&mut tx, &access).await?;
                let (_, item) = self
                    .find(&mut tx, &access, &root, &path, now)
                    .await?
                    .ok_or_else(|| ApiError::not_found("zapper_file_not_found"))?;
                if let Some(id) = expected_item_id {
                    if id != item.id {
                        return Err(ApiError::conflict("zapper_file_identity_conflict"));
                    }
                    files.push(zuse_protocol::interns::InternFileVersion {
                        path: path.clone(),
                        version: 0,
                        item_id: Some(id),
                    });
                }
                Self::check_folder_snapshot(&drive, &mut tx, &access, &item.id, &path, files, true)
                    .await?;
                drive.delete_tx(&mut tx, &access, &item.id, now).await?;
                json!({"path":path,"deleted":true})
            }
            Request::MoveFolder {
                path, to, files, ..
            } => {
                let parts = segments(&to)?;
                let (_, item) = self
                    .find(&mut tx, &access, &root, &path, now)
                    .await?
                    .ok_or_else(|| ApiError::not_found("zapper_file_not_found"))?;
                Self::check_folder_snapshot(
                    &drive, &mut tx, &access, &item.id, &path, files, false,
                )
                .await?;
                let folder = self
                    .folder_of(&mut tx, &access, &root, &parts, true, now)
                    .await?
                    .ok_or_else(invalid)?;
                drive
                    .change_tx(
                        &mut tx,
                        &access,
                        &item.id,
                        wire::Change {
                            name: Some(parts[parts.len() - 1].into()),
                            parent_id: Some(folder),
                            move_to_top: false,
                        },
                        now,
                    )
                    .await?;
                json!({"path":to})
            }
            Request::History { path } => {
                let (_, item) = self
                    .find(&mut tx, &access, &root, &path, now)
                    .await?
                    .filter(|(_, item)| item.kind == wire::Kind::File)
                    .ok_or_else(|| ApiError::not_found("zapper_file_not_found"))?;
                tx.commit().await?;
                let versions: Vec<Value> = drive
                    .versions(&access, &item.id)
                    .await?
                    .into_iter()
                    .map(|(version, size, at)| json!({"version": version, "sizeBytes": size, "createdAt": at}))
                    .collect();
                return Ok(json!({"path": path, "versions": versions}));
            }
            Request::CreateFolder {
                path, must_be_new, ..
            } => {
                let parts = segments(&path)?;
                let folder = self
                    .folder_of(&mut tx, &access, &root, &parts, true, now)
                    .await?
                    .ok_or_else(invalid)?;
                let name = parts[parts.len() - 1];
                let item = match drive
                    .child_tx(&mut tx, &access, Some(&folder), name)
                    .await?
                {
                    Some(_) if must_be_new => {
                        return Err(ApiError::conflict("zapper_folder_already_exists"));
                    }
                    Some(item) if item.kind == wire::Kind::Folder => item,
                    Some(_) => return Err(ApiError::conflict("zapper_file_parent_not_folder")),
                    None => {
                        drive
                            .create_folder_tx(
                                &mut tx,
                                &access,
                                wire::NewFolder {
                                    parent_id: Some(folder),
                                    name: name.into(),
                                },
                                now,
                            )
                            .await?
                    }
                };
                json!({"path":path,"itemId":item.id})
            }
        };
        if let Some(command) = command {
            sqlx::query("INSERT INTO zuse_rust_zapper_drive_writes VALUES($1,$2,$3,$4) ON CONFLICT DO NOTHING")
                .bind(id)
                .bind(&command)
                .bind(&result)
                .bind(now)
                .execute(&mut *tx)
                .await?;
        }
        tx.commit().await?;
        Ok(result)
    }
}
