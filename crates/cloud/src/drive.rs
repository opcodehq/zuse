//! One Drive per scope. PostgreSQL holds the folder tree, file versions and
//! sharing; object storage holds each version's sealed parts. Bytes go from
//! the app straight to object storage and back, never through this server.
//!
//! ```text
//! start  ─▶ upload row + sealed key ─▶ signed PUT links
//! commit ─▶ every part stored at its sealed size ─▶ version row, current_version
//! read   ─▶ open key ─▶ signed GET links
//! sweep  ─▶ expired, uncommitted uploads ─▶ parts purged, row deleted
//! ```
//!
//! An item's sharing policy is its own or, when NULL, its nearest ancestor's.
//! A top-level item always has one: new items are private to their creator.
use crate::{
    access::{Access, Permission, SharingPolicy},
    crypto::MasterKey,
    error::ApiError,
    objects::{Objects, Presign},
};
use sqlx::{PgPool, Postgres, Transaction};
use zuse_protocol::cloud_assets::{self as parts, cipher};
use zuse_protocol::drive as wire;

/// An upload's links can be renewed by repeating start until this passes.
const UPLOAD_EXPIRES_MS: i64 = 60 * 60 * 1000;
/// Uncommitted uploads one scope may hold at once.
const MAX_PENDING_UPLOADS: i64 = 64;
/// Part size checks in flight during a commit.
const PARALLEL_CHECKS: usize = 32;

pub struct Drive<'a> {
    pool: &'a PgPool,
    master: &'a MasterKey,
    objects: &'a dyn Objects,
}

pub(crate) struct ResolvedVersion {
    owner: String,
    object: String,
    size: usize,
    sealed: String,
    version: u64,
    pub(crate) created_at: i64,
}

struct Row {
    owner_id: String,
    item_id: String,
    parent_id: Option<String>,
    name: String,
    kind: String,
    sharing: Option<serde_json::Value>,
    current_version: Option<i64>,
    size_bytes: Option<i64>,
    updated_at: i64,
}

struct UploadRow {
    object_id: String,
    item_id: String,
    parent_id: Option<String>,
    name: String,
    size_bytes: i64,
    expected_version: Option<i64>,
    sealed_key: String,
    committed_version: Option<i64>,
    created_by: String,
    expires_at: i64,
}

type RowColumns = (
    String,
    String,
    Option<String>,
    String,
    String,
    Option<serde_json::Value>,
    Option<i64>,
    Option<i64>,
    i64,
);
impl From<RowColumns> for Row {
    fn from(c: RowColumns) -> Self {
        Self {
            owner_id: c.0,
            item_id: c.1,
            parent_id: c.2,
            name: c.3,
            kind: c.4,
            sharing: c.5,
            current_version: c.6,
            size_bytes: c.7,
            updated_at: c.8,
        }
    }
}
type UploadColumns = (
    String,
    String,
    Option<String>,
    String,
    i64,
    Option<i64>,
    String,
    Option<i64>,
    String,
    i64,
);
impl From<UploadColumns> for UploadRow {
    fn from(c: UploadColumns) -> Self {
        Self {
            object_id: c.0,
            item_id: c.1,
            parent_id: c.2,
            name: c.3,
            size_bytes: c.4,
            expected_version: c.5,
            sealed_key: c.6,
            committed_version: c.7,
            created_by: c.8,
            expires_at: c.9,
        }
    }
}
const UPLOAD: &str = "SELECT object_id,item_id,parent_id,name,size_bytes,expected_version,sealed_key,committed_version,created_by,expires_at FROM zuse_drive_uploads WHERE owner_id=$1 AND upload_id=$2";

const ITEM: &str = "SELECT i.owner_id,i.item_id,i.parent_id,i.name,i.kind,i.sharing,i.current_version,v.size_bytes,i.updated_at FROM zuse_drive_items i LEFT JOIN zuse_drive_versions v ON v.owner_id=i.owner_id AND v.item_id=i.item_id AND v.version=i.current_version";

fn invalid() -> ApiError {
    ApiError::bad_request("drive_request_invalid")
}
fn missing() -> ApiError {
    ApiError::not_found("drive_item_not_found")
}
fn failed() -> ApiError {
    ApiError::unavailable("drive_unavailable")
}
fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= wire::MAX_NAME_BYTES
        && !matches!(name, "." | "..")
        && !name.contains(['/', '\\', '\0'])
        && name.trim() == name
}
fn valid_id(id: &str) -> bool {
    (1..=128).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
}
fn new_id() -> String {
    uuid::Uuid::new_v4().simple().to_string()
}
fn key_context(owner: &str, object: &str) -> String {
    format!("drive\n{owner}\n{object}\npart-key")
}

impl<'a> Drive<'a> {
    pub fn new(pool: &'a PgPool, master: &'a MasterKey, objects: &'a dyn Objects) -> Self {
        Self {
            pool,
            master,
            objects,
        }
    }

    /// Scope ids never appear in object keys.
    pub(crate) fn scope_prefix(&self, owner: &str) -> String {
        let scope = &self.master.digest_api("drive-scope", owner)[..32];
        format!("drive/{scope}/")
    }

    fn object_prefix(&self, owner: &str, object: &str) -> String {
        format!("{}objects/{object}/", self.scope_prefix(owner))
    }

    pub(crate) async fn purge_scope(&self, owner: &str) -> Result<bool, ApiError> {
        self.objects.purge_prefix(&self.scope_prefix(owner)).await
    }
    fn part_key(&self, owner: &str, object: &str, seq: usize) -> String {
        format!("{}{seq}.part", self.object_prefix(owner, object))
    }

    /// The item and every ancestor, nearest first. Fails when any is deleted.
    async fn chain(
        &self,
        executor: &mut sqlx::PgConnection,
        owner: &str,
        item: &str,
    ) -> Result<Vec<Row>, ApiError> {
        let rows: Vec<(RowColumns, Option<i64>)> = sqlx::query_as::<_, (String, String, Option<String>, String, String, Option<serde_json::Value>, Option<i64>, Option<i64>, i64, Option<i64>)>(
            "WITH RECURSIVE up(item_id,depth,path) AS (SELECT $2::text,0,ARRAY[$2::text] UNION ALL SELECT p.parent_id,up.depth+1,up.path||p.parent_id FROM up JOIN zuse_drive_items p ON p.owner_id=$1 AND p.item_id=up.item_id WHERE p.parent_id IS NOT NULL AND NOT p.parent_id=ANY(up.path)) SELECT i.owner_id,i.item_id,i.parent_id,i.name,i.kind,i.sharing,i.current_version,v.size_bytes,i.updated_at,i.deleted_at FROM up JOIN zuse_drive_items i ON i.owner_id=$1 AND i.item_id=up.item_id LEFT JOIN zuse_drive_versions v ON v.owner_id=i.owner_id AND v.item_id=i.item_id AND v.version=i.current_version ORDER BY up.depth",
        )
        .bind(owner)
        .bind(item)
        .fetch_all(executor)
        .await?
        .into_iter()
        .map(|c| ((c.0, c.1, c.2, c.3, c.4, c.5, c.6, c.7, c.8), c.9))
        .collect();
        if rows.is_empty()
            || rows.iter().any(|(_, deleted)| deleted.is_some())
            || rows.last().is_some_and(|(row, _)| row.2.is_some())
        {
            return Err(missing());
        }
        Ok(rows.into_iter().map(|(row, _)| row.into()).collect())
    }

    /// What `access` may do with an item whose nearest policy is `policy`:
    /// the same check as a chat's, so one set of sharing rules covers both.
    /// No access reads as not found, so items outside it stay invisible.
    fn permission_under(
        access: &Access,
        owner: &str,
        policy: Option<&serde_json::Value>,
    ) -> Result<Permission, ApiError> {
        access
            .workspace_permission(owner, &serde_json::json!({ "sharingPolicy": policy }))
            .map_err(|_| missing())
    }

    /// What `access` may do with the first item of `chain`.
    fn permission(access: &Access, chain: &[Row]) -> Result<Permission, ApiError> {
        let owner = &chain.first().ok_or_else(missing)?.owner_id;
        Self::permission_under(
            access,
            owner,
            chain.iter().find_map(|row| row.sharing.as_ref()),
        )
    }

    async fn authorized(
        &self,
        executor: &mut sqlx::PgConnection,
        access: &Access,
        item: &str,
        edit: bool,
    ) -> Result<(Vec<Row>, Permission), ApiError> {
        let chain = self.chain(executor, &access.owner_id, item).await?;
        let permission = Self::permission(access, &chain)?;
        if edit && permission != Permission::Edit {
            return Err(ApiError::forbidden("drive_edit_denied"));
        }
        Ok((chain, permission))
    }

    /// Personal writes share a database fence with the account tombstone.
    /// Shared admission locks allow unrelated uploads to proceed together;
    /// account deletion takes the exclusive form to drain admitted writes.
    pub(crate) async fn admit_personal_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        access: &Access,
    ) -> Result<(), ApiError> {
        if !access.owner_id.starts_with("organization:") {
            sqlx::query("SELECT pg_advisory_xact_lock_shared(hashtextextended($1,65001))")
                .bind(&access.owner_id)
                .execute(&mut **tx)
                .await?;
            crate::account_deletion::ensure_active(tx, &access.owner_id).await?;
        }
        Ok(())
    }

    /// Serialize mutations of this scope's tree before reading ancestry or versions.
    pub(crate) async fn lock_tree_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        access: &Access,
    ) -> Result<(), ApiError> {
        self.admit_personal_tx(tx, access).await?;
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,0))")
            .bind(format!("drive-tree:{}", access.owner_id))
            .execute(&mut **tx)
            .await?;
        Ok(())
    }

    pub(crate) async fn check_version_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        access: &Access,
        item: &str,
        expected: Option<u64>,
    ) -> Result<(), ApiError> {
        self.lock_tree_tx(tx, access).await?;
        let current: Option<i64> = sqlx::query_scalar("SELECT current_version FROM zuse_drive_items WHERE owner_id=$1 AND item_id=$2 AND deleted_at IS NULL FOR UPDATE")
            .bind(&access.owner_id).bind(item).fetch_optional(&mut **tx).await?.ok_or_else(missing)?;
        self.authorized(tx, access, item, true).await?;
        if expected.is_some_and(|expected| current != Some(expected as i64)) {
            return Err(ApiError::conflict("zapper_file_version_conflict"));
        }
        Ok(())
    }

    async fn authorize_subtree_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        access: &Access,
        item: &str,
    ) -> Result<(), ApiError> {
        // The root is already authorized. Every inherited policy therefore
        // belongs to the root or to one of these explicit descendant policies.
        let policies: Vec<serde_json::Value> = sqlx::query_scalar(
            "WITH RECURSIVE down(item_id) AS (
                SELECT $2::text UNION
                SELECT c.item_id FROM zuse_drive_items c JOIN down
                  ON c.owner_id=$1 AND c.parent_id=down.item_id
                WHERE c.deleted_at IS NULL
            ) SELECT i.sharing FROM down JOIN zuse_drive_items i
                ON i.owner_id=$1 AND i.item_id=down.item_id
              WHERE i.item_id<>$2 AND i.sharing IS NOT NULL",
        )
        .bind(&access.owner_id)
        .bind(item)
        .fetch_all(&mut **tx)
        .await?;
        for policy in &policies {
            if Self::permission_under(access, &access.owner_id, Some(policy))? != Permission::Edit {
                return Err(ApiError::forbidden("drive_edit_denied"));
            }
        }
        Ok(())
    }

    pub(crate) async fn folder_snapshot_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        access: &Access,
        item: &str,
    ) -> Result<Vec<zuse_protocol::interns::InternFileVersion>, ApiError> {
        self.lock_tree_tx(tx, access).await?;
        let (chain, _) = self.authorized(tx, access, item, true).await?;
        if chain[0].kind != "folder" {
            return Err(ApiError::conflict("drive_parent_not_folder"));
        }
        self.authorize_subtree_tx(tx, access, item).await?;
        let rows: Vec<(String,String,i64)> = sqlx::query_as("WITH RECURSIVE down(item_id,path,seen) AS (SELECT $2::text,''::text,ARRAY[$2::text] UNION ALL SELECT c.item_id,CASE WHEN down.path='' THEN c.name ELSE down.path||'/'||c.name END,down.seen||c.item_id FROM zuse_drive_items c JOIN down ON c.owner_id=$1 AND c.parent_id=down.item_id WHERE c.deleted_at IS NULL AND NOT c.item_id=ANY(down.seen)) SELECT i.item_id,down.path,CASE WHEN i.kind='folder' THEN 0 ELSE i.current_version END FROM down JOIN zuse_drive_items i ON i.owner_id=$1 AND i.item_id=down.item_id WHERE i.item_id<>$2 ORDER BY down.path")
            .bind(&access.owner_id).bind(item).fetch_all(&mut **tx).await?;
        let mut files = vec![];
        for (id, path, version) in rows {
            files.push(zuse_protocol::interns::InternFileVersion {
                path,
                item_id: Some(id),
                version: u32::try_from(version)
                    .map_err(|_| ApiError::conflict("zapper_file_version_overflow"))?,
            });
        }
        Ok(files)
    }

    /// A new top-level item gets a policy private to its creator. Personal
    /// scopes have no membership; their single owner is the creator.
    fn policy_for_new(access: &Access, parent: Option<&str>) -> Option<serde_json::Value> {
        if parent.is_some() {
            return None;
        }
        let membership = access
            .membership
            .as_ref()
            .map(|m| m.id.as_str())
            .unwrap_or(&access.actor.account_id);
        Some(serde_json::json!({
            "audience": "private",
            "permission": "view",
            "creatorSubject": access.actor.account_id,
            "creatorMembershipId": membership,
            "grants": [],
            "revision": 1,
        }))
    }

    async fn require_folder(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        access: &Access,
        parent: Option<&str>,
    ) -> Result<(), ApiError> {
        let Some(parent) = parent else { return Ok(()) };
        let (chain, _) = self.authorized(tx, access, parent, true).await?;
        if chain.len() >= 65 {
            return Err(ApiError::conflict("drive_tree_too_deep"));
        }
        if chain[0].kind != "folder" {
            return Err(ApiError::conflict("drive_parent_not_folder"));
        }
        Ok(())
    }

    fn item(row: Row, permission: Permission) -> wire::Item {
        wire::Item {
            id: row.item_id,
            parent_id: row.parent_id,
            name: row.name,
            kind: if row.kind == "folder" {
                wire::Kind::Folder
            } else {
                wire::Kind::File
            },
            version: row.current_version.map(|v| v as u64),
            size_bytes: row.size_bytes.map(|v| v as u64),
            access: match permission {
                Permission::View => wire::Access::View,
                Permission::Edit => wire::Access::Edit,
            },
            updated_at: row.updated_at,
        }
    }

    async fn read(&self, access: &Access, item: &str) -> Result<wire::Item, ApiError> {
        let mut connection = self.pool.acquire().await?;
        self.read_in(&mut connection, access, item).await
    }

    async fn read_in(
        &self,
        connection: &mut sqlx::PgConnection,
        access: &Access,
        item: &str,
    ) -> Result<wire::Item, ApiError> {
        let (mut chain, permission) = self.authorized(connection, access, item, false).await?;
        Ok(Self::item(chain.swap_remove(0), permission))
    }

    /// The children of a folder, or the top level, that the caller can see.
    pub async fn list(
        &self,
        access: &Access,
        parent: Option<&str>,
    ) -> Result<Vec<wire::Item>, ApiError> {
        let mut tx = self.pool.begin().await?;
        self.list_tx(&mut tx, access, parent).await
    }

    pub(crate) async fn list_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        access: &Access,
        parent: Option<&str>,
    ) -> Result<Vec<wire::Item>, ApiError> {
        let ancestors = match parent {
            Some(parent) => {
                let (chain, _) = self.authorized(tx, access, parent, false).await?;
                chain
            }
            None => vec![],
        };
        let rows: Vec<RowColumns> = sqlx::query_as(&format!(
            "{ITEM} WHERE i.owner_id=$1 AND i.parent_id IS NOT DISTINCT FROM $2 AND i.deleted_at IS NULL ORDER BY i.kind DESC,i.name"
        ))
        .bind(&access.owner_id)
        .bind(parent)
        .fetch_all(&mut **tx)
        .await?;
        let mut items = vec![];
        for row in rows.into_iter().map(Row::from) {
            let chain: Vec<&Row> = std::iter::once(&row).chain(&ancestors).collect();
            let policy = chain.iter().find_map(|r| r.sharing.as_ref());
            if let Ok(permission) = Self::permission_under(access, &row.owner_id, policy) {
                items.push(Self::item(row, permission));
            }
        }
        Ok(items)
    }

    pub async fn create_folder(
        &self,
        access: &Access,
        request: wire::NewFolder,
        now: i64,
    ) -> Result<wire::Item, ApiError> {
        let mut tx = self.pool.begin().await?;
        let item = self.create_folder_tx(&mut tx, access, request, now).await?;
        tx.commit().await?;
        Ok(item)
    }

    pub(crate) async fn create_folder_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        access: &Access,
        request: wire::NewFolder,
        now: i64,
    ) -> Result<wire::Item, ApiError> {
        if !valid_name(&request.name) {
            return Err(invalid());
        }
        let parent = request.parent_id.as_deref();
        self.lock_tree_tx(tx, access).await?;
        self.require_folder(tx, access, parent).await?;
        let id = new_id();
        let inserted = sqlx::query("INSERT INTO zuse_drive_items(owner_id,item_id,parent_id,name,kind,created_by,sharing,created_at,updated_at) VALUES($1,$2,$3,$4,'folder',$5,$6,$7,$7) ON CONFLICT DO NOTHING")
            .bind(&access.owner_id)
            .bind(&id)
            .bind(parent)
            .bind(&request.name)
            .bind(&access.actor.account_id)
            .bind(Self::policy_for_new(access, parent))
            .bind(now)
            .execute(&mut **tx)
            .await?
            .rows_affected();
        if inserted == 0 {
            return Err(ApiError::conflict("drive_name_taken"));
        }
        self.read_in(tx, access, &id).await
    }

    /// Look up or create a top-level Drive folder shared across the whole
    /// workspace (`organization` + `edit` in organization scopes; private to
    /// the owner in personal scopes). Child files and folders inherit this policy.
    pub(crate) async fn ensure_shared_root_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        access: &Access,
        name: &str,
        now: i64,
    ) -> Result<String, ApiError> {
        if !valid_name(name) {
            return Err(invalid());
        }
        self.lock_tree_tx(tx, access).await?;
        if let Some(existing) = self.child_tx(tx, access, None, name).await? {
            return Ok(existing.id);
        }
        let id = new_id();
        let membership = access
            .membership
            .as_ref()
            .map(|m| m.id.as_str())
            .unwrap_or(&access.actor.account_id);
        let (audience, permission) = if access.scope.organization_id().is_some() {
            ("organization", "edit")
        } else {
            ("private", "view")
        };
        let sharing = serde_json::json!({
            "audience": audience,
            "permission": permission,
            "creatorSubject": access.actor.account_id,
            "creatorMembershipId": membership,
            "grants": [],
            "revision": 1,
        });
        sqlx::query("INSERT INTO zuse_drive_items(owner_id,item_id,parent_id,name,kind,created_by,sharing,created_at,updated_at) VALUES($1,$2,NULL,$3,'folder',$4,$5,$6,$6) ON CONFLICT DO NOTHING")
            .bind(&access.owner_id)
            .bind(&id)
            .bind(name)
            .bind(&access.actor.account_id)
            .bind(sharing)
            .bind(now)
            .execute(&mut **tx)
            .await?;
        let resolved = self
            .child_tx(tx, access, None, name)
            .await?
            .ok_or_else(|| {
                ApiError::new(
                    axum::http::StatusCode::INTERNAL_SERVER_ERROR,
                    "drive_shared_root_missing",
                )
            })?;
        Ok(resolved.id)
    }

    /// Signed links to read one version of a file, the current one by default.
    pub async fn content(
        &self,
        access: &Access,
        item: &str,
        version: Option<u64>,
        now: i64,
    ) -> Result<wire::Content, ApiError> {
        let mut connection = self.pool.acquire().await?;
        let (chain, _) = self
            .authorized(&mut connection, access, item, false)
            .await?;
        let version = version
            .map(|v| v as i64)
            .or(chain[0].current_version)
            .ok_or_else(|| ApiError::conflict("drive_item_is_folder"))?;
        let (object, size, sha256, sealed): (String, i64, String, String) = sqlx::query_as("SELECT object_id,size_bytes,sha256,sealed_key FROM zuse_drive_versions WHERE owner_id=$1 AND item_id=$2 AND version=$3")
            .bind(&access.owner_id)
            .bind(item)
            .bind(version)
            .fetch_optional(&mut *connection)
            .await?
            .ok_or_else(|| ApiError::not_found("drive_version_not_found"))?;
        let key = self
            .master
            .open_api(&key_context(&access.owner_id, &object), &sealed)
            .map_err(|_| failed())?;
        let key = String::from_utf8(key.to_vec()).map_err(|_| failed())?;
        let links = (0..parts::part_count(size as usize))
            .map(|seq| {
                Ok(parts::PartLink {
                    seq,
                    url: self.objects.presign(
                        Presign::Get,
                        &self.part_key(&access.owner_id, &object, seq),
                        now,
                    )?,
                })
            })
            .collect::<Result<_, ApiError>>()?;
        Ok(wire::Content {
            object_id: object,
            version: version as u64,
            size_bytes: size as u64,
            sha256,
            links: parts::Links {
                key,
                parts: links,
                expires_at: now + i64::from(parts::LINK_EXPIRES_SECS) * 1000,
            },
        })
    }

    /// Store `bytes` as a new file, or as the next version of `item`, through
    /// the same upload and commit an app uses: parts are sealed here instead
    /// of on a client, and an abandoned attempt is swept like any upload.
    #[allow(clippy::too_many_arguments)]
    pub async fn put_bytes(
        &self,
        access: &Access,
        upload_id: &str,
        parent: Option<&str>,
        item: Option<&str>,
        name: &str,
        bytes: &[u8],
        expected_version: Option<u64>,
        now: i64,
    ) -> Result<wire::Item, ApiError> {
        let clock = uploads::UploadClock::from(now);
        let upload = self
            .start_upload(
                access,
                wire::StartUpload {
                    upload_id: upload_id.into(),
                    parent_id: parent.map(str::to_owned),
                    item_id: item.map(str::to_owned),
                    name: name.into(),
                    size_bytes: bytes.len(),
                    expected_version,
                },
                now,
            )
            .await?;
        let sha256 = self.put_upload_bytes(access, &upload, bytes).await?;
        let mut tx = self.pool.begin().await?;
        let item = self
            .commit_upload_tx(
                &mut tx,
                access,
                wire::Commit {
                    upload_id: upload_id.into(),
                    sha256,
                },
                clock,
            )
            .await?;
        tx.commit().await?;
        Ok(item)
    }

    async fn admit_staged_part(
        &self,
        access: &Access,
        upload: &wire::Upload,
    ) -> Result<tokio::time::Instant, ApiError> {
        let mut tx = self.pool.begin().await?;
        self.admit_personal_tx(&mut tx, access).await?;
        let started = tokio::time::Instant::now();
        let remaining = sqlx::query_scalar::<_, i64>(
            "SELECT expires_at-ceil(EXTRACT(EPOCH FROM clock_timestamp())*1000)::bigint FROM zuse_drive_uploads WHERE owner_id=$1 AND upload_id=$2 AND object_id=$3 AND committed_version IS NULL",
        )
        .bind(&access.owner_id)
        .bind(&upload.upload_id)
        .bind(&upload.object_id)
        .fetch_optional(&mut *tx)
        .await?
        .filter(|ms| *ms > 0)
        .ok_or_else(|| ApiError::conflict("drive_upload_not_pending"))?;
        tx.commit().await?;
        Ok(started + std::time::Duration::from_millis(remaining.min(60_000) as u64))
    }

    /// Upload to an already committed staging row without holding a database connection.
    pub(crate) async fn put_upload_bytes(
        &self,
        access: &Access,
        upload: &wire::Upload,
        bytes: &[u8],
    ) -> Result<String, ApiError> {
        let key = cipher::key(&upload.key).ok_or_else(failed)?;
        for seq in 0..parts::part_count(bytes.len()) {
            let start = seq * parts::PART_BYTES;
            let end = (start + parts::PART_BYTES).min(bytes.len());
            let sealed = cipher::seal(
                &key,
                &upload.object_id,
                seq,
                bytes.len(),
                &bytes[start..end],
            );
            let deadline = self.admit_staged_part(access, upload).await?;
            if tokio::time::Instant::now() >= deadline {
                return Err(failed());
            }
            tokio::time::timeout_at(
                deadline,
                self.objects.put(
                    &self.part_key(&access.owner_id, &upload.object_id, seq),
                    &sealed,
                ),
            )
            .await
            .map_err(|_| failed())??;
        }
        use base64::Engine as _;
        use sha2::Digest as _;
        let sha256 =
            base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(sha2::Sha256::digest(bytes));
        Ok(sha256)
    }

    /// One version of a file, the current one by default, read and opened
    /// here. Returns the bytes and the version read.
    pub async fn get_bytes(
        &self,
        access: &Access,
        item: &str,
        version: Option<u64>,
    ) -> Result<(Vec<u8>, u64), ApiError> {
        let mut connection = self.pool.acquire().await?;
        let resolved = self
            .resolve_version(&mut connection, access, None, item, version)
            .await?;
        drop(connection);
        self.read_resolved(resolved).await
    }

    pub(crate) async fn resolve_version(
        &self,
        connection: &mut sqlx::PgConnection,
        access: &Access,
        root: Option<&str>,
        item: &str,
        version: Option<u64>,
    ) -> Result<ResolvedVersion, ApiError> {
        let (chain, _) = self.authorized(connection, access, item, false).await?;
        if root.is_some_and(|root| !chain.iter().any(|row| row.item_id == root)) {
            return Err(ApiError::not_found("zapper_file_not_found"));
        }
        let version = version
            .map(|v| v as i64)
            .or(chain[0].current_version)
            .ok_or_else(|| ApiError::conflict("drive_item_is_folder"))?;
        let (object, size, sealed, created_at): (String, i64, String, i64) = sqlx::query_as("SELECT object_id,size_bytes,sealed_key,created_at FROM zuse_drive_versions WHERE owner_id=$1 AND item_id=$2 AND version=$3")
            .bind(&access.owner_id)
            .bind(item)
            .bind(version)
            .fetch_optional(&mut *connection)
            .await?
            .ok_or_else(|| ApiError::not_found("drive_version_not_found"))?;
        Ok(ResolvedVersion {
            owner: access.owner_id.clone(),
            object,
            size: size as usize,
            sealed,
            version: version as u64,
            created_at,
        })
    }

    pub(crate) async fn read_resolved(
        &self,
        resolved: ResolvedVersion,
    ) -> Result<(Vec<u8>, u64), ApiError> {
        let ResolvedVersion {
            owner,
            object,
            size,
            sealed,
            version,
            created_at: _,
        } = resolved;
        let key = self
            .master
            .open_api(&key_context(&owner, &object), &sealed)
            .map_err(|_| failed())?;
        let key = String::from_utf8(key.to_vec()).map_err(|_| failed())?;
        let key = cipher::key(&key).ok_or_else(failed)?;
        let mut bytes = Vec::with_capacity(size);
        for seq in 0..parts::part_count(size) {
            let sealed = self
                .objects
                .get(&self.part_key(&owner, &object, seq))
                .await?
                .ok_or_else(failed)?;
            bytes.extend(cipher::open(&key, &object, seq, size, &sealed).ok_or_else(failed)?);
        }
        Ok((bytes, version))
    }

    /// A file's versions, newest first: (version, size, created at).
    pub async fn versions(
        &self,
        access: &Access,
        item: &str,
    ) -> Result<Vec<(u64, u64, i64)>, ApiError> {
        let mut connection = self.pool.acquire().await?;
        self.authorized(&mut connection, access, item, false)
            .await?;
        let rows: Vec<(i64, i64, i64)> = sqlx::query_as("SELECT version,size_bytes,created_at FROM zuse_drive_versions WHERE owner_id=$1 AND item_id=$2 ORDER BY version DESC")
            .bind(&access.owner_id)
            .bind(item)
            .fetch_all(&mut *connection)
            .await?;
        Ok(rows
            .into_iter()
            .map(|(v, size, at)| (v as u64, size as u64, at))
            .collect())
    }

    /// The live child of `parent` (or a top-level item) named `name`.
    pub async fn child(
        &self,
        access: &Access,
        parent: Option<&str>,
        name: &str,
    ) -> Result<Option<wire::Item>, ApiError> {
        let mut tx = self.pool.begin().await?;
        self.child_tx(&mut tx, access, parent, name).await
    }

    pub(crate) async fn child_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        access: &Access,
        parent: Option<&str>,
        name: &str,
    ) -> Result<Option<wire::Item>, ApiError> {
        if let Some(parent) = parent {
            self.authorized(tx, access, parent, false).await?;
        }
        let id: Option<String> = sqlx::query_scalar("SELECT item_id FROM zuse_drive_items WHERE owner_id=$1 AND parent_id IS NOT DISTINCT FROM $2 AND name=$3 AND deleted_at IS NULL")
            .bind(&access.owner_id).bind(parent).bind(name).fetch_optional(&mut **tx).await?;
        match id {
            Some(id) => self.read_in(tx, access, &id).await.map(Some).or_else(|e| {
                if e.code == "drive_item_not_found" {
                    Ok(None)
                } else {
                    Err(e)
                }
            }),
            None => Ok(None),
        }
    }

    /// Rename or move an item. Moving to the top level pins its current
    /// effective policy, so who can see it does not change.
    pub async fn change(
        &self,
        access: &Access,
        item: &str,
        request: wire::Change,
        now: i64,
    ) -> Result<wire::Item, ApiError> {
        let mut tx = self.pool.begin().await?;
        let result = self.change_tx(&mut tx, access, item, request, now).await?;
        tx.commit().await?;
        Ok(result)
    }

    pub(crate) async fn change_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        access: &Access,
        item: &str,
        request: wire::Change,
        now: i64,
    ) -> Result<wire::Item, ApiError> {
        if request.name.as_deref().is_some_and(|n| !valid_name(n))
            || (request.move_to_top && request.parent_id.is_some())
        {
            return Err(invalid());
        }
        self.lock_tree_tx(tx, access).await?;
        let (chain, _) = self.authorized(tx, access, item, true).await?;
        let parent = if request.move_to_top {
            None
        } else {
            request.parent_id.clone().or(chain[0].parent_id.clone())
        };
        if parent != chain[0].parent_id {
            let parent_depth = if let Some(parent) = &parent {
                self.require_folder(tx, access, Some(parent)).await?;
                let target = self.chain(tx, &access.owner_id, parent).await?;
                if target.iter().any(|row| row.item_id == item) {
                    return Err(ApiError::conflict("drive_move_into_itself"));
                }
                target.len()
            } else {
                0
            };
            let height: i64 = sqlx::query_scalar("WITH RECURSIVE down(item_id,depth) AS (SELECT $2::text,0 UNION ALL SELECT c.item_id,down.depth+1 FROM zuse_drive_items c JOIN down ON c.owner_id=$1 AND c.parent_id=down.item_id WHERE c.deleted_at IS NULL AND down.depth<65) SELECT COALESCE(MAX(depth),0)::bigint FROM down")
                .bind(&access.owner_id).bind(item).fetch_one(&mut **tx).await?;
            if parent_depth + height as usize > 64 {
                return Err(ApiError::conflict("drive_tree_too_deep"));
            }
        }
        let pinned = match (&parent, &chain[0].sharing) {
            (None, None) => chain.iter().find_map(|row| row.sharing.clone()),
            (_, own) => own.clone(),
        };
        let updated = sqlx::query("UPDATE zuse_drive_items SET name=$3,parent_id=$4,sharing=$5,updated_at=$6 WHERE owner_id=$1 AND item_id=$2 AND NOT EXISTS(SELECT 1 FROM zuse_drive_items o WHERE o.owner_id=$1 AND o.parent_id IS NOT DISTINCT FROM $4 AND o.name=$3 AND o.item_id<>$2 AND o.deleted_at IS NULL)")
            .bind(&access.owner_id)
            .bind(item)
            .bind(request.name.as_deref().unwrap_or(&chain[0].name))
            .bind(&parent)
            .bind(pinned)
            .bind(now)
            .execute(&mut **tx)
            .await?
            .rows_affected();
        if updated == 0 {
            return Err(ApiError::conflict("drive_name_taken"));
        }
        self.read_in(tx, access, item).await
    }

    /// Replace an item's own sharing policy; `None` inherits from its folder.
    pub async fn share(
        &self,
        access: &Access,
        item: &str,
        policy: Option<SharingPolicy>,
        now: i64,
    ) -> Result<wire::Item, ApiError> {
        let mut tx = self.pool.begin().await?;
        self.lock_tree_tx(&mut tx, access).await?;
        let (chain, _) = self.authorized(&mut tx, access, item, true).await?;
        let valid = |p: &SharingPolicy| {
            serde_json::to_value(p).ok().is_some_and(|p| {
                SharingPolicy::parse(&serde_json::json!({ "sharingPolicy": p })).is_ok()
            })
        };
        if policy.as_ref().is_some_and(|p| !valid(p))
            || (policy.is_none() && chain[0].parent_id.is_none())
        {
            return Err(invalid());
        }
        sqlx::query(
            "UPDATE zuse_drive_items SET sharing=$3,updated_at=$4 WHERE owner_id=$1 AND item_id=$2",
        )
        .bind(&access.owner_id)
        .bind(item)
        .bind(policy.map(|p| serde_json::to_value(p).expect("sharing policy serializes")))
        .bind(now)
        .execute(&mut *tx)
        .await?;
        // A policy that removes the caller's access must fail before commit.
        let result = self.read_in(&mut tx, access, item).await?;
        tx.commit().await?;
        Ok(result)
    }

    /// Delete an item and everything under it. Versions stay until the
    /// scope's Drive is purged.
    pub async fn delete(&self, access: &Access, item: &str, now: i64) -> Result<(), ApiError> {
        let mut tx = self.pool.begin().await?;
        let result = self.delete_tx(&mut tx, access, item, now).await?;
        tx.commit().await?;
        Ok(result)
    }

    pub(crate) async fn delete_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        access: &Access,
        item: &str,
        now: i64,
    ) -> Result<(), ApiError> {
        self.lock_tree_tx(tx, access).await?;
        self.authorized(tx, access, item, true).await?;
        self.authorize_subtree_tx(tx, access, item).await?;
        sqlx::query("WITH RECURSIVE down(item_id) AS (SELECT $2::text UNION SELECT c.item_id FROM zuse_drive_items c JOIN down ON c.owner_id=$1 AND c.parent_id=down.item_id WHERE c.deleted_at IS NULL) UPDATE zuse_drive_items SET deleted_at=$3,updated_at=$3 WHERE owner_id=$1 AND item_id IN (SELECT item_id FROM down) AND deleted_at IS NULL")
            .bind(&access.owner_id)
            .bind(item)
            .bind(now)
            .execute(&mut **tx)
            .await?;
        Ok(())
    }
}

mod uploads;

#[cfg(test)]
mod tests;
