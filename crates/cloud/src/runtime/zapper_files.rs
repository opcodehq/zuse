//! A cloud Zapper's files, on its scope Drive under `/zappers/<zapper>/`
//! instead of its computer's disk. The computer calls this with its runtime
//! credential and acts as the person who created it, with their sharing
//! permissions, inside that one folder. Every change carries a command id: a
//! retry returns the first result instead of applying the change again.
use super::*;
use crate::access::{Access, Scope};
use crate::auth::{Membership, MembershipRole, Principal};
use zuse_protocol::drive as wire;

/// Top-level Drive folder holding every Zapper's folder.
const ZAPPERS_FOLDER: &str = "zappers";

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Request {
    /// Every live file (path, version, size) and folder.
    List,
    Snapshot,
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
    },
    /// Delete a file, or a folder with everything in it.
    Delete {
        command_id: String,
        path: String,
        /// For a file: the version being deleted.
        #[serde(default)]
        expected_version: Option<u64>,
    },
    /// Move or rename a file or a folder.
    Move {
        command_id: String,
        path: String,
        to: String,
        #[serde(default)]
        expected_version: Option<u64>,
    },
    DeleteFolder {
        command_id: String,
        path: String,
        files: Vec<zuse_protocol::zappers::ZapperFileVersion>,
    },
    MoveFolder {
        command_id: String,
        path: String,
        to: String,
        files: Vec<zuse_protocol::zappers::ZapperFileVersion>,
    },
    /// A file's versions, newest first.
    History {
        path: String,
    },
    CreateFolder {
        command_id: String,
        path: String,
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

    /// The Zapper's Drive folder, created the first time.
    async fn zapper_root(
        &self,
        id: &str,
        zapper: &str,
        access: &Access,
        now: i64,
    ) -> Result<String, ApiError> {
        let known: Option<String> = sqlx::query_scalar(
            "SELECT item_id FROM zuse_rust_zapper_drive_roots WHERE workspace_id=$1 AND zapper_id=$2",
        )
        .bind(id)
        .bind(zapper)
        .fetch_optional(&self.pool)
        .await?;
        if let Some(root) = known {
            return Ok(root);
        }
        let drive = self.drive()?;
        let container = if access.scope.organization_id().is_some() {
            format!(
                "{ZAPPERS_FOLDER}-{}",
                &self
                    .master
                    .digest_api("zapper-container", &access.actor.account_id)[..24]
            )
        } else {
            ZAPPERS_FOLDER.into()
        };
        let top = match drive.child(access, None, &container).await? {
            Some(top) => top.id,
            None => {
                drive
                    .create_folder(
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
        let root = match drive.child(access, Some(&top), zapper).await? {
            Some(root) => root.id,
            None => {
                drive
                    .create_folder(
                        access,
                        wire::NewFolder {
                            parent_id: Some(top),
                            name: zapper.into(),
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
        .bind(zapper)
        .bind(&root)
        .execute(&self.pool)
        .await?;
        Ok(sqlx::query_scalar(
            "SELECT item_id FROM zuse_rust_zapper_drive_roots WHERE workspace_id=$1 AND zapper_id=$2",
        )
        .bind(id)
        .bind(zapper)
        .fetch_one(&self.pool)
        .await?)
    }

    /// The folder holding `path`'s last part, creating missing folders when
    /// `create` is set. `None` when a folder is missing.
    async fn folder_of(
        &self,
        access: &Access,
        root: &str,
        parts: &[&str],
        create: bool,
        now: i64,
    ) -> Result<Option<String>, ApiError> {
        let drive = self.drive()?;
        let mut folder = root.to_owned();
        for name in &parts[..parts.len() - 1] {
            folder = match drive.child(access, Some(&folder), name).await? {
                Some(item) if item.kind == wire::Kind::Folder => item.id,
                Some(_) => return Err(ApiError::conflict("zapper_file_parent_not_folder")),
                None if create => {
                    drive
                        .create_folder(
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
        access: &Access,
        root: &str,
        path: &str,
        now: i64,
    ) -> Result<Option<(String, wire::Item)>, ApiError> {
        let parts = segments(path)?;
        let Some(folder) = self.folder_of(access, root, &parts, false, now).await? else {
            return Ok(None);
        };
        let item = self
            .drive()?
            .child(access, Some(&folder), parts[parts.len() - 1])
            .await?;
        Ok(item.map(|item| (folder, item)))
    }

    /// Every live file under `folder`, with paths relative to the Zapper.
    async fn walk(
        &self,
        access: &Access,
        folder: &str,
        prefix: &str,
        files: &mut Vec<Value>,
        folders: &mut Vec<String>,
    ) -> Result<(), ApiError> {
        for item in self.drive()?.list(access, Some(folder)).await? {
            let path = format!("{prefix}{}", item.name);
            match item.kind {
                wire::Kind::File => files.push(json!({
                    "path": path,
                    "version": item.version,
                    "sizeBytes": item.size_bytes,
                })),
                wire::Kind::Folder => {
                    folders.push(path.clone());
                    Box::pin(self.walk(access, &item.id, &format!("{path}/"), files, folders))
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
        expected: Vec<zuse_protocol::zappers::ZapperFileVersion>,
    ) -> Result<(), ApiError> {
        if zuse_protocol::zappers::RESERVED_FILES.contains(&path) {
            return Err(invalid());
        }
        let actual = drive.folder_snapshot_tx(tx, access, item).await?;
        let actual: std::collections::BTreeMap<_, _> = actual
            .into_iter()
            .map(|file| (format!("{path}/{}", file.path), file.version))
            .collect();
        let count = expected.len();
        let expected: std::collections::BTreeMap<_, _> = expected
            .into_iter()
            .map(|file| (file.path, file.version))
            .collect();
        if expected.len() != count || actual != expected {
            return Err(ApiError::conflict("zapper_folder_version_conflict"));
        }
        Ok(())
    }

    pub async fn runtime_zapper_files(
        &self,
        id: &str,
        credential: &str,
        zapper: &str,
        request: Request,
        now: i64,
    ) -> Result<Value, ApiError> {
        if zapper.is_empty()
            || zapper.len() > 160
            || !zapper
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
        {
            return Err(invalid());
        }
        let row = {
            let mut tx = self.pool.begin().await?;
            let (row, _, _) = locked_workspace(&mut tx, id).await?;
            super::mailbox::runtime_auth(&row, credential, now)?;
            tx.commit().await?;
            row
        };
        let access = match self
            .scope_chat_access(id, None, crate::access::ChatOperation::Write)
            .await?
        {
            Some((access, revision)) => {
                if !revision.matches(&row) {
                    return Err(ApiError::conflict("workspace_sharing_changed"));
                }
                access
            }
            None => Self::computer_access(&row)?,
        };
        let command = match &request {
            Request::Write { command_id, .. }
            | Request::Delete { command_id, .. }
            | Request::Move { command_id, .. }
            | Request::CreateFolder { command_id, .. }
            | Request::DeleteFolder { command_id, .. }
            | Request::MoveFolder { command_id, .. } => Some(command_id.clone()),
            Request::List | Request::Snapshot | Request::Read { .. } | Request::History { .. } => {
                None
            }
        };
        let mut tx = self.pool.begin().await?;
        // Serialize this computer's file commands, including concurrent retries,
        // until the mutation and its durable replay result commit together.
        if command.is_some() {
            sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
                .bind(format!("zapper-files:{id}"))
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
        let root = self.zapper_root(id, zapper, &access, now).await?;
        let drive = self.drive()?;
        let result = match request {
            Request::List => {
                let (mut files, mut folders) = (vec![], vec![]);
                self.walk(&access, &root, "", &mut files, &mut folders)
                    .await?;
                json!({"files": files, "folders": folders})
            }
            Request::Snapshot => {
                drive.lock_tree_tx(&mut tx, &access).await?;
                let (mut listing, mut folders) = (vec![], vec![]);
                self.walk(&access, &root, "", &mut listing, &mut folders)
                    .await?;
                let mut files = vec![];
                let mut other = 0;
                for entry in listing {
                    let path = entry["path"].as_str().ok_or_else(invalid)?;
                    if !zuse_protocol::zappers::RESERVED_FILES.contains(&path) {
                        other += 1;
                        continue;
                    }
                    let (_, item) = self
                        .find(&access, &root, path, now)
                        .await?
                        .ok_or_else(invalid)?;
                    let (bytes, version) = drive
                        .get_bytes(&access, &item.id, entry["version"].as_u64())
                        .await?;
                    files.push(json!({"path":path,"version":version,"content":String::from_utf8(bytes).map_err(|_|invalid())?,"deleted":false}));
                }
                json!({"files":files,"otherFileCount":other})
            }
            Request::Read { path, version } => {
                let (_, item) = self
                    .find(&access, &root, &path, now)
                    .await?
                    .filter(|(_, item)| item.kind == wire::Kind::File)
                    .ok_or_else(|| ApiError::not_found("zapper_file_not_found"))?;
                let (bytes, version) = drive.get_bytes(&access, &item.id, version).await?;
                let content = String::from_utf8(bytes)
                    .map_err(|_| ApiError::conflict("zapper_file_not_text"))?;
                json!({"path": path, "version": version, "content": content})
            }
            Request::Write {
                command_id,
                path,
                content,
                expected_version,
            } => {
                let parts = segments(&path)?;
                let folder = self
                    .folder_of(&access, &root, &parts, true, now)
                    .await?
                    .ok_or_else(invalid)?;
                let name = parts[parts.len() - 1];
                let existing = drive.child(&access, Some(&folder), name).await?;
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
                let item = drive
                    .put_bytes_tx(
                        &mut tx,
                        &access,
                        &upload,
                        Some(&folder),
                        existing.as_ref().map(|i| i.id.as_str()),
                        name,
                        content.as_bytes(),
                        existing.as_ref().map(|_| expected_version),
                        now,
                    )
                    .await?;
                json!({"path": path, "version": item.version})
            }
            Request::Delete {
                path,
                expected_version,
                ..
            } => {
                drive.lock_tree_tx(&mut tx, &access).await?;
                let (_, item) = self
                    .find(&access, &root, &path, now)
                    .await?
                    .ok_or_else(|| ApiError::not_found("zapper_file_not_found"))?;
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
                ..
            } => {
                let (_, _item) = self
                    .find(&access, &root, &path, now)
                    .await?
                    .ok_or_else(|| ApiError::not_found("zapper_file_not_found"))?;
                let parts = segments(&to)?;
                let folder = self
                    .folder_of(&access, &root, &parts, true, now)
                    .await?
                    .ok_or_else(invalid)?;
                drive.lock_tree_tx(&mut tx, &access).await?;
                let (_, item) = self
                    .find(&access, &root, &path, now)
                    .await?
                    .ok_or_else(|| ApiError::not_found("zapper_file_not_found"))?;
                drive
                    .check_version_tx(&mut tx, &access, &item.id, expected_version)
                    .await?;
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
            Request::DeleteFolder { path, files, .. } => {
                drive.lock_tree_tx(&mut tx, &access).await?;
                let (_, item) = self
                    .find(&access, &root, &path, now)
                    .await?
                    .ok_or_else(|| ApiError::not_found("zapper_file_not_found"))?;
                Self::check_folder_snapshot(&drive, &mut tx, &access, &item.id, &path, files)
                    .await?;
                drive.delete_tx(&mut tx, &access, &item.id, now).await?;
                json!({"path":path,"deleted":true})
            }
            Request::MoveFolder {
                path, to, files, ..
            } => {
                let (_, _item) = self
                    .find(&access, &root, &path, now)
                    .await?
                    .ok_or_else(|| ApiError::not_found("zapper_file_not_found"))?;
                let parts = segments(&to)?;
                let folder = self
                    .folder_of(&access, &root, &parts, true, now)
                    .await?
                    .ok_or_else(invalid)?;
                drive.lock_tree_tx(&mut tx, &access).await?;
                let (_, item) = self
                    .find(&access, &root, &path, now)
                    .await?
                    .ok_or_else(|| ApiError::not_found("zapper_file_not_found"))?;
                Self::check_folder_snapshot(&drive, &mut tx, &access, &item.id, &path, files)
                    .await?;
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
                    .find(&access, &root, &path, now)
                    .await?
                    .filter(|(_, item)| item.kind == wire::Kind::File)
                    .ok_or_else(|| ApiError::not_found("zapper_file_not_found"))?;
                let versions: Vec<Value> = drive
                    .versions(&access, &item.id)
                    .await?
                    .into_iter()
                    .map(|(version, size, at)| json!({"version": version, "sizeBytes": size, "createdAt": at}))
                    .collect();
                json!({"path": path, "versions": versions})
            }
            Request::CreateFolder { path, .. } => {
                let mut parts = segments(&path)?;
                parts.push("");
                self.folder_of(&access, &root, &parts, true, now).await?;
                json!({"path": path})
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
