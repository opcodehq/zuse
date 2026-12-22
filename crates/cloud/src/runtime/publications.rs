//! Durable static artifacts with immutable uploads and transactional activation.
use super::*;
use crate::{
    access::{Access, Permission},
    account_deletion::{ensure_active, lock_active_account},
    objects::{Objects, Presign, R2},
};
use sqlx::{PgConnection, types::Json};
use std::collections::HashSet;
use zuse_protocol::publications::*;
/// The publications schema as deployed: 0085 plus the cascade added by 0087.
pub const MIGRATION: &str = concat!(
    include_str!("../../migrations/0085_publications.sql"),
    "\n",
    include_str!("../../migrations/0087_publication_cascade.sql")
);
pub struct Config {
    pub(crate) objects: Arc<dyn Objects>,
    domain: String,
    edge_token: zeroize::Zeroizing<String>,
}
impl Config {
    #[cfg(test)]
    pub(crate) fn for_test(objects: Arc<dyn Objects>) -> Self {
        Self {
            objects,
            domain: "publish.example".into(),
            edge_token: "service-token-000000000000000000000000000"
                .to_owned()
                .into(),
        }
    }

    pub fn from_env() -> anyhow::Result<Option<Self>> {
        let vars = [
            "CLOUD_PUBLICATION_R2_ENDPOINT",
            "CLOUD_PUBLICATION_R2_BUCKET",
            "CLOUD_PUBLICATION_R2_ACCESS_KEY_ID",
            "CLOUD_PUBLICATION_R2_SECRET_ACCESS_KEY",
            "CLOUD_PUBLICATION_DOMAIN",
            "CLOUD_PUBLICATION_EDGE_TOKEN",
        ]
        .map(|k| std::env::var(k).ok());
        if vars.iter().all(Option::is_none) {
            return Ok(None);
        }
        let [endpoint, bucket, access, secret, domain, token] = vars.map(|v| v.unwrap_or_default());
        anyhow::ensure!(
            hostname(&domain),
            "Invalid publication Access configuration"
        );
        anyhow::ensure!(
            (32..=256).contains(&token.len()) && token.bytes().all(|b| b.is_ascii_graphic()),
            "Invalid publication edge service token"
        );
        Ok(Some(Self {
            objects: Arc::new(R2::new(&endpoint, &bucket, &access, &secret)?),
            domain,
            edge_token: token.into(),
        }))
    }
}
fn hostname(s: &str) -> bool {
    s.len() <= 253
        && s.contains('.')
        && s.split('.').all(|p| {
            !p.is_empty()
                && p.len() <= 63
                && !p.starts_with('-')
                && !p.ends_with('-')
                && p.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        })
}
fn now() -> i64 {
    chrono::Utc::now().timestamp_millis()
}
pub(crate) fn canonical_id(s: &str) -> bool {
    uuid::Uuid::parse_str(s).is_ok_and(|id| id.to_string() == s)
}
/// An account identifier as it appears in an Access policy or recipient list.
pub(crate) fn account_id(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}
pub fn valid_path(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 512
        && !s.starts_with('/')
        && !s.contains(['\\', '%', '?', '#'])
        && !s.chars().any(|c| c.is_control())
        && s.split('/').all(|p| !p.is_empty() && p != "." && p != "..")
}
fn ids(ids: &[&str]) -> Result<(), ApiError> {
    if ids.iter().all(|id| canonical_id(id)) {
        Ok(())
    } else {
        Err(ApiError::bad_request("invalid_publication_id"))
    }
}
fn digest(v: &impl Serialize) -> Result<String, ApiError> {
    Ok(format!(
        "{:x}",
        Sha256::digest(
            serde_json::to_vec(v).map_err(|_| ApiError::bad_request("invalid_publication"))?
        )
    ))
}
fn validate(r: &BeginRequest) -> Result<i64, ApiError> {
    ids(&[&r.publication_id, &r.request_id])?;
    let mut paths = HashSet::new();
    let mut size = 0u64;
    if r.name.trim().is_empty()
        || r.name.len() > 128
        || r.name.chars().any(char::is_control)
        || r.files.is_empty()
        || r.files.len() > 128
    {
        return Err(ApiError::bad_request("invalid_publication_manifest"));
    }
    for f in &r.files {
        if !valid_path(&f.path)
            || !paths.insert(&f.path)
            || f.sha256.len() != 64
            || !f
                .sha256
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            || f.size > 32 * 1024 * 1024
            || f.content_type.is_empty()
            || f.content_type.len() > 128
            || !f
                .content_type
                .bytes()
                .all(|b| b.is_ascii_graphic() || b == b' ')
        {
            return Err(ApiError::bad_request("invalid_publication_manifest"));
        }
        size += f.size;
    }
    if size > 256 * 1024 * 1024 {
        return Err(ApiError::bad_request("publication_size_limit"));
    }
    Ok(size as i64)
}
fn key(id: &str, version: &str, index: usize) -> String {
    format!("publications/{id}/versions/{version}/{index}")
}

/// One `zuse_rust_publications` row, read through `to_jsonb`.
#[derive(Deserialize)]
struct Row {
    publication_id: String,
    owner_id: String,
    workspace_id: String,
    source_policy: Value,
    name: String,
    hostname: String,
    access_audience: String,
    access_team_domain: String,
    recipients: Vec<String>,
    visibility: Visibility,
    state: String,
    revision: i64,
    active_version_id: Option<String>,
    /// Read from the latest visibility receipt (see [`WITH_ACTOR`]).
    #[serde(default)]
    visibility_changed_by: Option<VisibilityActor>,
}
/// A publication row plus who last switched its visibility, taken from the
/// newest `visibility` receipt so no column has to be kept in step.
const WITH_ACTOR: &str = "to_jsonb(p)||jsonb_build_object('visibility_changed_by',(SELECT a.result->'visibilityChangedBy' FROM zuse_rust_publication_audit a WHERE a.publication_id=p.publication_id AND a.action='visibility' ORDER BY a.revision DESC LIMIT 1))";
impl Row {
    fn publication(&self) -> Publication {
        Publication {
            id: self.publication_id.clone(),
            name: self.name.clone(),
            url: format!("https://{}/", self.hostname),
            visibility: self.visibility.clone(),
            state: self.state.clone(),
            revision: self.revision,
            version_id: self.active_version_id.clone(),
            source_workspace_id: self.workspace_id.clone(),
            recipients: self.recipients.clone(),
            can_change_visibility: false,
            visibility_changed_by: self.visibility_changed_by.clone(),
        }
    }
    /// The publication as `access` reads it, saying whether they may switch
    /// it between private and public (the visibility route's own rule:
    /// administration access and edit permission on its source).
    fn publication_for(&self, access: &Access) -> Publication {
        Publication {
            can_change_visibility: may_change_visibility(access)
                && self.authorize(access, true).is_ok(),
            ..self.publication()
        }
    }
    fn authorize(&self, access: &Access, edit: bool) -> Result<(), ApiError> {
        let permission = access.workspace_permission(&self.owner_id, &self.source_policy)?;
        if edit && permission != Permission::Edit {
            return Err(ApiError::forbidden("publication_edit_required"));
        }
        Ok(())
    }
    /// A runtime only changes publications from its own workspace and owner.
    fn runtime_owner(&self, source: &Value) -> Result<(), ApiError> {
        if source["account_id"] != self.owner_id || source["workspace_id"] != self.workspace_id {
            return Err(ApiError::forbidden("publication_workspace_mismatch"));
        }
        Ok(())
    }
    fn require_private(&self) -> Result<(), ApiError> {
        if self.visibility == Visibility::Public {
            return Err(ApiError::forbidden(
                "publication_public_update_requires_private",
            ));
        }
        Ok(())
    }
}
/// Locks the publication for update; a deleted owner's publications are frozen.
async fn find(db: &mut PgConnection, id: &str) -> Result<Option<Row>, ApiError> {
    let row: Option<Json<Row>> = sqlx::query_scalar(&format!(
        "SELECT {WITH_ACTOR} FROM zuse_rust_publications p WHERE publication_id=$1 FOR UPDATE OF p"
    ))
    .bind(id)
    .fetch_optional(&mut *db)
    .await?;
    if let Some(Json(row)) = &row {
        ensure_active(&mut *db, &row.owner_id).await?;
    }
    Ok(row.map(|Json(row)| row))
}
async fn lock(db: &mut PgConnection, id: &str) -> Result<Row, ApiError> {
    find(db, id)
        .await?
        .ok_or_else(|| ApiError::not_found("publication_not_found"))
}
async fn quota(db: &mut PgConnection, owner: &str, size: i64) -> Result<(), ApiError> {
    let (count, bytes): (i64, i64) = sqlx::query_as("SELECT count(*),coalesce(sum(v.size_bytes),0)::bigint FROM zuse_rust_publication_versions v JOIN zuse_rust_publications p USING(publication_id) WHERE p.owner_id=$1").bind(owner).fetch_one(db).await?;
    if count >= 128 || bytes + size > 1024 * 1024 * 1024 {
        return Err(ApiError::conflict("publication_quota_exceeded"));
    }
    Ok(())
}
/// The stored result of an earlier identical request; a different request
/// reusing its ID is refused.
async fn receipt(
    db: &mut PgConnection,
    id: &str,
    request: &str,
    action: &str,
    fingerprint: &str,
) -> Result<Option<Publication>, ApiError> {
    let row:Option<(String,Json<Publication>)>=sqlx::query_as("SELECT fingerprint,result FROM zuse_rust_publication_audit WHERE publication_id=$1 AND request_id=$2 AND action=$3").bind(id).bind(request).bind(action).fetch_optional(db).await?;
    match row {
        Some((f, Json(result))) if f == fingerprint => Ok(Some(result)),
        Some(_) => Err(ApiError::conflict("publication_idempotency_conflict")),
        None => Ok(None),
    }
}
async fn audit(
    db: &mut PgConnection,
    request: &str,
    action: &str,
    fingerprint: &str,
    actor: &str,
    result: &Publication,
) -> Result<(), ApiError> {
    sqlx::query("INSERT INTO zuse_rust_publication_audit(publication_id,request_id,action,fingerprint,actor_id,revision,result,created_at) VALUES($1,$2,$3,$4,$5,$6,$7,$8)").bind(&result.id).bind(request).bind(action).bind(fingerprint).bind(actor).bind(result.revision).bind(Json(result)).bind(now()).execute(db).await?;
    Ok(())
}
async fn activate(db: &mut PgConnection, id: &str, version: &str) -> Result<Row, ApiError> {
    let Json(row) = sqlx::query_scalar("UPDATE zuse_rust_publications p SET active_version_id=$2,state='active',revision=revision+1,updated_at=$3 WHERE publication_id=$1 RETURNING to_jsonb(p)").bind(id).bind(version).bind(now()).fetch_one(db).await?;
    Ok(row)
}

/// A change to a publication made by someone who can edit its source workspace.
#[derive(Serialize)]
pub enum Change {
    Visibility {
        visibility: Visibility,
        recipients: Option<Vec<String>>,
    },
    Unpublish,
    Activate {
        version_id: String,
    },
}

impl RuntimeControl {
    pub(crate) fn publication_config(&self) -> Result<&Config, ApiError> {
        self.publications
            .as_ref()
            .ok_or_else(|| ApiError::unavailable("publications_disabled"))
    }
    /// The serving edge authenticates with its own service token.
    pub(crate) fn publication_edge(&self, token: &str) -> Result<&Config, ApiError> {
        let config = self.publication_config()?;
        if token.len() > 256 || !bool::from(token.as_bytes().ct_eq(config.edge_token.as_bytes())) {
            return Err(ApiError::unauthorized(
                "invalid_publication_service_credential",
            ));
        }
        Ok(config)
    }
    /// Records the version and returns write-once upload links. A new
    /// publication's protected route is provisioned between two attempts,
    /// never while a transaction is open.
    pub async fn publication_begin(
        &self,
        workspace: &str,
        credential: &str,
        r: BeginRequest,
    ) -> Result<BeginResponse, ApiError> {
        let size = validate(&r)?;
        let config = self.publication_config()?;
        let fingerprint = digest(&r)?;
        let id = r.publication_id.as_str();
        let host = format!("p-{id}.{}", config.domain);
        let mut route = None;
        loop {
            let (mut tx, source) = self.runtime_workspace(workspace, credential, true).await?;
            let owner = required(&source, "account_id")?;
            // Serializes quota and creation with an account deletion request.
            lock_active_account(&mut tx, owner).await?;
            let row = match find(&mut tx, id).await? {
                Some(row) => row,
                None => {
                    let Some(route) = route.take() else {
                        quota(&mut tx, owner, size).await?;
                        drop(tx);
                        let provisioned = self.preview_provider()?.publication(id, false).await?;
                        if provisioned.hostname != host {
                            return Err(ApiError::unavailable("publication_domain_mismatch"));
                        }
                        route = Some(provisioned);
                        continue;
                    };
                    sqlx::query("INSERT INTO zuse_rust_publications(publication_id,owner_id,workspace_id,source_policy,name,hostname,access_audience,access_team_domain,created_at,updated_at) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$9) ON CONFLICT(publication_id) DO NOTHING").bind(id).bind(owner).bind(workspace).bind(json!({"sharingPolicy":source["request_config"]["sharingPolicy"]})).bind(&r.name).bind(&host).bind(&route.audience).bind(&route.team_domain).bind(now()).execute(&mut *tx).await?;
                    lock(&mut tx, id).await?
                }
            };
            row.runtime_owner(&source)?;
            row.require_private()?;
            let existing:Option<(String,String)>=sqlx::query_as("SELECT version_id,fingerprint FROM zuse_rust_publication_versions WHERE publication_id=$1 AND request_id=$2").bind(id).bind(&r.request_id).fetch_optional(&mut *tx).await?;
            let version = match existing {
                Some((_, previous)) if previous != fingerprint => {
                    return Err(ApiError::conflict("publication_idempotency_conflict"));
                }
                Some((version, _)) => version,
                None => {
                    quota(&mut tx, owner, size).await?;
                    let version = uuid::Uuid::new_v4().to_string();
                    sqlx::query("INSERT INTO zuse_rust_publication_versions(version_id,publication_id,request_id,fingerprint,manifest,size_bytes,base_revision,state,created_at) VALUES($1,$2,$3,$4,$5,$6,$7,'uploading',$8)").bind(&version).bind(id).bind(&r.request_id).bind(&fingerprint).bind(Json(&r.files)).bind(size).bind(row.revision).bind(now()).execute(&mut *tx).await?;
                    audit(
                        &mut tx,
                        &r.request_id,
                        "begin",
                        &fingerprint,
                        workspace,
                        &row.publication(),
                    )
                    .await?;
                    version
                }
            };
            let uploads = r
                .files
                .iter()
                .enumerate()
                .map(|(index, f)| {
                    Ok(Upload {
                        path: f.path.clone(),
                        url: config.objects.presign(
                            Presign::Put {
                                length: f.size as usize,
                            },
                            &key(id, &version, index),
                            now(),
                        )?,
                        headers: [
                            ("content-length".into(), f.size.to_string()),
                            ("if-none-match".into(), "*".into()),
                        ]
                        .into(),
                    })
                })
                .collect::<Result<Vec<_>, ApiError>>()?;
            // Account deletion waits for every issued upload link to expire.
            sqlx::query("UPDATE zuse_rust_publications SET upload_expires_at=GREATEST(upload_expires_at,$2) WHERE publication_id=$1").bind(id).bind(now()+i64::from(zuse_protocol::cloud_assets::LINK_EXPIRES_SECS)*1000).execute(&mut *tx).await?;
            tx.commit().await?;
            return Ok(BeginResponse {
                publication: row.publication(),
                version_id: version,
                uploads,
            });
        }
    }
    /// Activates an uploaded version once every object matches its manifest.
    /// The bytes are verified between two attempts, outside any transaction.
    pub async fn publication_commit(
        &self,
        workspace: &str,
        credential: &str,
        r: CommitRequest,
    ) -> Result<Publication, ApiError> {
        ids(&[&r.publication_id, &r.version_id, &r.request_id])?;
        let config = self.publication_config()?;
        let fingerprint = digest(&r)?;
        let mut verified = false;
        loop {
            let (mut tx, source) = self
                .runtime_workspace(workspace, credential, verified)
                .await?;
            let row = lock(&mut tx, &r.publication_id).await?;
            row.runtime_owner(&source)?;
            if let Some(result) = receipt(
                &mut tx,
                &r.publication_id,
                &r.request_id,
                "commit",
                &fingerprint,
            )
            .await?
            {
                tx.commit().await?;
                return Ok(result);
            }
            row.require_private()?;
            let (state,base,Json(files)):(String,i64,Json<Vec<FileSpec>>)=sqlx::query_as("SELECT state,base_revision,manifest FROM zuse_rust_publication_versions WHERE version_id=$1 AND publication_id=$2 FOR UPDATE").bind(&r.version_id).bind(&r.publication_id).fetch_optional(&mut *tx).await?.ok_or_else(||ApiError::not_found("publication_version_not_found"))?;
            if state != "uploading" || base != row.revision {
                return Err(ApiError::conflict("publication_revision_conflict"));
            }
            if !verified {
                drop(tx);
                let _verification = self
                    .publication_verifications
                    .try_acquire()
                    .map_err(|_| ApiError::unavailable("publication_verification_busy"))?;
                for (i, f) in files.iter().enumerate() {
                    let bytes = config
                        .objects
                        .get_asset(&key(&r.publication_id, &r.version_id, i))
                        .await?
                        .filter(|bytes| bytes.len() as u64 == f.size)
                        .ok_or_else(|| ApiError::conflict("publication_upload_incomplete"))?;
                    if format!("{:x}", Sha256::digest(&bytes)) != f.sha256 {
                        return Err(ApiError::conflict("publication_upload_checksum_mismatch"));
                    }
                }
                verified = true;
                continue;
            }
            sqlx::query("UPDATE zuse_rust_publication_versions SET state='committed',committed_at=$2 WHERE version_id=$1").bind(&r.version_id).bind(now()).execute(&mut *tx).await?;
            let result = activate(&mut tx, &r.publication_id, &r.version_id)
                .await?
                .publication();
            audit(
                &mut tx,
                &r.request_id,
                "commit",
                &fingerprint,
                workspace,
                &result,
            )
            .await?;
            tx.commit().await?;
            return Ok(result);
        }
    }
    pub async fn publication_list(
        &self,
        access: &Access,
        workspace: Option<&str>,
    ) -> Result<Value, ApiError> {
        self.publication_config()?;
        let mut db = self.pool.acquire().await?;
        ensure_active(&mut db, &access.owner_id).await?;
        let rows = rows(&mut db, &access.owner_id, workspace).await?;
        Ok(
            json!({"publications":rows.iter().filter(|r|r.authorize(access,false).is_ok()).map(|r|r.publication_for(access)).collect::<Vec<_>>()}),
        )
    }
    pub async fn publication_runtime_list(
        &self,
        workspace: &str,
        credential: &str,
    ) -> Result<Value, ApiError> {
        self.publication_config()?;
        let (mut tx, source) = self.runtime_workspace(workspace, credential, false).await?;
        let owner = required(&source, "account_id")?;
        ensure_active(&mut tx, owner).await?;
        let rows = rows(&mut tx, owner, Some(workspace)).await?;
        Ok(json!({"publications":rows.iter().map(Row::publication).collect::<Vec<_>>()}))
    }
    pub async fn publication_get(
        &self,
        access: &Access,
        id: &str,
    ) -> Result<Publication, ApiError> {
        self.publication_config()?;
        let row = lock(&mut *self.pool.acquire().await?, id).await?;
        row.authorize(access, false)?;
        Ok(row.publication_for(access))
    }
    pub async fn publication_versions(&self, access: &Access, id: &str) -> Result<Value, ApiError> {
        self.publication_get(access, id).await?;
        let rows:Vec<Value>=sqlx::query_scalar("SELECT jsonb_build_object('id',version_id,'versionId',version_id,'state',state,'createdAt',created_at,'committedAt',committed_at,'sizeBytes',size_bytes,'totalBytes',size_bytes,'files',manifest) FROM zuse_rust_publication_versions WHERE publication_id=$1 ORDER BY created_at DESC LIMIT 128").bind(id).fetch_all(&self.pool).await?;
        Ok(json!({"versions":rows}))
    }
    pub async fn publication_change(
        &self,
        access: &Access,
        id: &str,
        r: MutationRequest,
        change: Change,
    ) -> Result<Publication, ApiError> {
        self.publication_config()?;
        ids(&[id, &r.request_id])?;
        let mut tx = self.pool.begin().await?;
        let row = lock(&mut tx, id).await?;
        row.authorize(access, true)?;
        let actor = VisibilityActor {
            kind: ActorKind::Person,
            id: access.actor.account_id.clone(),
            name: None,
            at: 0,
        };
        let result = self.apply_change(&mut tx, &row, actor, &r, change).await?;
        tx.commit().await?;
        Ok(result)
    }
    pub async fn publication_runtime_unpublish(
        &self,
        workspace: &str,
        credential: &str,
        id: &str,
        r: MutationRequest,
    ) -> Result<Publication, ApiError> {
        self.publication_config()?;
        ids(&[id, &r.request_id])?;
        let (mut tx, source) = self.runtime_workspace(workspace, credential, true).await?;
        let row = lock(&mut tx, id).await?;
        row.runtime_owner(&source)?;
        let result = self
            .apply_change(
                &mut tx,
                &row,
                computer(workspace, None),
                &r,
                Change::Unpublish,
            )
            .await?;
        tx.commit().await?;
        Ok(result)
    }
    /// The computer that created a publication switches it between private
    /// and public with its own credential, through the same change (and
    /// Access policy update) as a person's switch. Recipients stay as they are.
    pub async fn publication_runtime_visibility(
        &self,
        workspace: &str,
        credential: &str,
        id: &str,
        r: RuntimeVisibilityRequest,
    ) -> Result<Publication, ApiError> {
        self.publication_config()?;
        ids(&[id, &r.request_id])?;
        let (mut tx, source) = self.runtime_workspace(workspace, credential, true).await?;
        let row = lock(&mut tx, id).await?;
        row.runtime_owner(&source)?;
        let request = MutationRequest {
            request_id: r.request_id,
            expected_revision: r.expected_revision,
        };
        let change = Change::Visibility {
            visibility: r.visibility,
            recipients: None,
        };
        let actor = computer(workspace, r.actor_name.as_deref());
        let result = self
            .apply_change(&mut tx, &row, actor, &request, change)
            .await?;
        tx.commit().await?;
        Ok(result)
    }
    /// The Access policy changes while the row stays locked, so concurrent
    /// visibility changes cannot leave the provider and the row disagreeing.
    /// Every caller (a person through the admin route, the owning computer
    /// through its runtime route) goes through here, so the Access bypass is
    /// added and removed in one place. A visibility change records `actor`
    /// on its result, which later reads show as who made it public or private.
    async fn apply_change(
        &self,
        tx: &mut PgConnection,
        row: &Row,
        mut actor: VisibilityActor,
        r: &MutationRequest,
        change: Change,
    ) -> Result<Publication, ApiError> {
        let id = row.publication_id.as_str();
        let action = match change {
            Change::Visibility { .. } => "visibility",
            Change::Unpublish => "unpublish",
            Change::Activate { .. } => "activate",
        };
        let fingerprint = digest(&(r, &change))?;
        if let Some(result) = receipt(tx, id, &r.request_id, action, &fingerprint).await? {
            return Ok(result);
        }
        if row.revision != r.expected_revision {
            return Err(ApiError::conflict("publication_revision_conflict"));
        }
        let updated = match change {
            Change::Visibility {
                visibility,
                recipients,
            } => {
                if recipients
                    .as_ref()
                    .is_some_and(|v| v.len() > 64 || !v.iter().all(|s| account_id(s)))
                {
                    return Err(ApiError::bad_request("invalid_publication_recipients"));
                }
                let public = visibility == Visibility::Public;
                let route = self.preview_provider()?.publication(id, public).await?;
                if route.hostname != row.hostname {
                    return Err(ApiError::unavailable("publication_domain_mismatch"));
                }
                let Json(row) = sqlx::query_scalar("UPDATE zuse_rust_publications p SET visibility=$2,recipients=COALESCE($3,recipients),access_audience=$4,access_team_domain=$5,revision=revision+1,updated_at=$6 WHERE publication_id=$1 RETURNING to_jsonb(p)").bind(id).bind(if public{"public"}else{"private"}).bind(recipients.map(Json)).bind(&route.audience).bind(&route.team_domain).bind(now()).fetch_one(&mut *tx).await?;
                row
            }
            Change::Unpublish => {
                let Json(row) = sqlx::query_scalar("UPDATE zuse_rust_publications p SET state='unpublished',revision=revision+1,updated_at=$2 WHERE publication_id=$1 RETURNING to_jsonb(p)").bind(id).bind(now()).fetch_one(&mut *tx).await?;
                row
            }
            Change::Activate { version_id } => {
                let committed:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM zuse_rust_publication_versions WHERE publication_id=$1 AND version_id=$2 AND state='committed')").bind(id).bind(&version_id).fetch_one(&mut *tx).await?;
                if !committed {
                    return Err(ApiError::conflict("publication_version_uncommitted"));
                }
                activate(tx, id, &version_id).await?
            }
        };
        let mut result = updated.publication();
        result.visibility_changed_by = if action == "visibility" {
            actor.at = now();
            Some(actor.clone())
        } else {
            row.visibility_changed_by.clone()
        };
        audit(tx, &r.request_id, action, &fingerprint, &actor.id, &result).await?;
        Ok(result)
    }
    /// Whether a signed-in viewer may read a private publication.
    pub async fn publication_authorize(&self, id: &str, actor: &str) -> Result<Value, ApiError> {
        self.publication_config()?;
        if !account_id(actor) {
            return Err(ApiError::bad_request("invalid_publication_actor"));
        }
        ids(&[id])?;
        let mut db = self.pool.acquire().await?;
        ensure_active(&mut db, actor).await?;
        let Json(row): Json<Row> = sqlx::query_scalar(
            "SELECT to_jsonb(p) FROM zuse_rust_publications p WHERE publication_id=$1 AND state='active'",
        )
        .bind(id)
        .fetch_optional(&mut *db)
        .await?
        .ok_or_else(|| ApiError::not_found("publication_not_found"))?;
        ensure_active(&mut db, &row.owner_id).await?;
        drop(db);
        if !(row.visibility == Visibility::Public
            || row.owner_id == actor
            || row.recipients.iter().any(|r| r == actor))
        {
            if !row.owner_id.starts_with("organization:") {
                return Err(ApiError::forbidden("publication_access_denied"));
            }
            row.authorize(&self.scope_actor(&row.owner_id, actor).await?, false)?;
        }
        Ok(json!({"authorized":true,"revision":row.revision}))
    }
    /// Maps a served request to one immutable object of the active version.
    pub async fn publication_resolve(
        &self,
        host: &str,
        path: &str,
        spa: bool,
    ) -> Result<Value, ApiError> {
        self.publication_config()?;
        let mut db = self.pool.acquire().await?;
        let (Json(row),Json(files)):(Json<Row>,Json<Vec<FileSpec>>)=sqlx::query_as("SELECT to_jsonb(p),v.manifest FROM zuse_rust_publications p JOIN zuse_rust_publication_versions v ON v.version_id=p.active_version_id AND v.publication_id=p.publication_id WHERE p.hostname=$1 AND p.state='active' AND v.state='committed'").bind(host).fetch_optional(&mut *db).await?.ok_or_else(||ApiError::not_found("publication_not_found"))?;
        ensure_active(&mut db, &row.owner_id).await?;
        let version = row.active_version_id.as_deref().unwrap_or_default();
        let mut result = json!({"publicationId":row.publication_id,"versionId":version,"revision":row.revision,"visibility":row.visibility,"ownerId":row.owner_id,"accessAudience":row.access_audience,"accessTeamDomain":row.access_team_domain});
        let Some(found) = served(&files, path, spa)? else {
            result["name"] = json!(row.name);
            result["listing"] = files
                .iter()
                .map(|f| json!({"path":f.path,"size":f.size,"contentType":f.content_type}))
                .collect();
            return Ok(result);
        };
        let file = &files[found];
        result["storageKey"] = json!(key(&row.publication_id, version, found));
        result["contentType"] = json!(file.content_type);
        result["path"] = json!(file.path);
        result["size"] = json!(file.size);
        result["sha256"] = json!(file.sha256);
        Ok(result)
    }
}
/// Whether `access` holds what the visibility route requires
/// (`AccessKind::Administration`): a personal account's owner, or an admin
/// of the team. Agents switch only their own computer's publications, through
/// its credential and the runtime visibility route.
fn may_change_visibility(access: &Access) -> bool {
    match access.scope {
        crate::access::Scope::Personal => {
            access.membership.is_none() && access.actor.account_id == access.owner_id
        }
        crate::access::Scope::Organization { .. } => access
            .workspace_role()
            .is_some_and(zuse_protocol::workspace_account::WorkspaceRole::can_manage),
    }
}
/// The computer as the actor of a change; `name` is the Intern it reported,
/// kept short and printable because it is only shown.
fn computer(workspace: &str, name: Option<&str>) -> VisibilityActor {
    let name = name
        .map(|n| {
            n.chars()
                .filter(|c| !c.is_control())
                .take(80)
                .collect::<String>()
                .trim()
                .to_owned()
        })
        .filter(|n| !n.is_empty());
    VisibilityActor {
        kind: ActorKind::Computer,
        id: workspace.to_owned(),
        name,
        at: 0,
    }
}
/// The manifest entry that answers a request path, or `None` for the listing
/// of a multi-file publication without an index. Single-page applications get
/// their index for extensionless routes.
fn served(files: &[FileSpec], path: &str, spa: bool) -> Result<Option<usize>, ApiError> {
    let path = match path.strip_prefix('/') {
        Some("") => "index.html".to_owned(),
        Some(p) => p
            .strip_suffix('/')
            .map_or_else(|| p.to_owned(), |dir| format!("{dir}/index.html")),
        None => String::new(),
    };
    if !valid_path(&path) {
        return Err(ApiError::bad_request("invalid_publication_path"));
    }
    let index = path == "index.html";
    if index && files.len() > 1 && !files.iter().any(|f| f.path == path) {
        return Ok(None);
    }
    let route = spa && !path.rsplit('/').next().unwrap_or_default().contains('.');
    files
        .iter()
        .position(|f| f.path == path)
        .or_else(|| (index && files.len() == 1).then_some(0))
        .or_else(|| {
            route
                .then(|| files.iter().position(|f| f.path == "index.html"))
                .flatten()
        })
        .map(Some)
        .ok_or_else(|| ApiError::not_found("publication_file_not_found"))
}
async fn rows(
    db: &mut PgConnection,
    owner: &str,
    workspace: Option<&str>,
) -> Result<Vec<Row>, ApiError> {
    let rows: Vec<Json<Row>> = sqlx::query_scalar(&format!("SELECT {WITH_ACTOR} FROM zuse_rust_publications p WHERE owner_id=$1 AND ($2::text IS NULL OR workspace_id=$2) ORDER BY created_at DESC LIMIT 128")).bind(owner).bind(workspace).fetch_all(db).await?;
    Ok(rows.into_iter().map(|Json(row)| row).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn manifest_paths_and_sizes_are_bounded() {
        for p in [
            "../secret",
            "/root",
            "a//b",
            "a/./b",
            "a/%2e/b",
            "a\\b",
            "a?b",
            "a#b",
            "x\n",
        ] {
            assert!(!valid_path(p), "{p}")
        }
        for p in ["index.html", "assets/app.js", "report.txt", "a b/é.txt"] {
            assert!(valid_path(p), "{p}")
        }
        let mut r = BeginRequest {
            publication_id: uuid::Uuid::new_v4().to_string(),
            request_id: uuid::Uuid::new_v4().to_string(),
            name: "Site".into(),
            files: vec![FileSpec {
                path: "index.html".into(),
                sha256: "a".repeat(64),
                size: 12,
                content_type: "text/html".into(),
            }],
        };
        assert_eq!(validate(&r).unwrap(), 12);
        r.files.push(r.files[0].clone());
        assert!(validate(&r).is_err());
        r.files.pop();
        r.files[0].size = 32 * 1024 * 1024 + 1;
        assert!(validate(&r).is_err());
        r.files[0].size = 1;
        r.request_id = r.request_id.to_uppercase();
        assert!(validate(&r).is_err());
    }
    /// Only a person with administration access (a personal account's owner,
    /// a team's owner or admin) is offered the private/public switch, the
    /// same rule the visibility route enforces. A team member who can run
    /// but not manage, and a member of another team, are not.
    #[test]
    fn only_owners_and_team_admins_may_switch_a_publication_public() {
        use crate::{
            access::Scope,
            auth::{Membership, MembershipRole, Principal},
        };
        let personal = |actor: &str| Access {
            actor: Principal {
                account_id: actor.into(),
            },
            scope: Scope::Personal,
            owner_id: "user-owner".into(),
            membership: None,
        };
        assert!(may_change_visibility(&personal("user-owner")));
        assert!(!may_change_visibility(&personal("user-other")));
        let team = |role: &str, org: &str| Access {
            actor: Principal {
                account_id: "user-member".into(),
            },
            scope: Scope::Organization {
                organization_id: "org-a".into(),
            },
            owner_id: "organization:org-a".into(),
            membership: Some(Membership {
                id: "member-1".into(),
                user_id: "user-member".into(),
                organization_id: org.into(),
                status: "active".into(),
                role: MembershipRole { slug: role.into() },
            }),
        };
        assert!(may_change_visibility(&team("owner", "org-a")));
        assert!(may_change_visibility(&team("admin", "org-a")));
        assert!(!may_change_visibility(&team("member", "org-a")));
        assert!(!may_change_visibility(&team("developer", "org-a")));
        assert!(!may_change_visibility(&team("admin", "org-b")));
        // The flag is additive: older apps read a publication without it.
        let row: Publication = serde_json::from_value(json!({"id":"p","name":"n","url":"u","visibility":"private","state":"active","revision":1,"versionId":null,"sourceWorkspaceId":"w"})).unwrap();
        assert!(!row.can_change_visibility);
        assert!(
            serde_json::to_value(&row)
                .unwrap()
                .get("canChangeVisibility")
                .is_none()
        );
    }
    #[test]
    fn requests_resolve_to_files_listings_and_application_routes() {
        let site = ["index.html", "app.js"];
        let files = ["report.pdf", "notes/readme.txt"];
        for (paths, path, spa, expected) in [
            (&site[..1], "/", false, Ok(Some(0))),
            (&site[..], "/app.js", false, Ok(Some(1))),
            (&site[..], "/nested/route", true, Ok(Some(0))),
            (
                &site[..],
                "/nested/route",
                false,
                Err("publication_file_not_found"),
            ),
            (
                &site[..],
                "/missing.js",
                true,
                Err("publication_file_not_found"),
            ),
            (&files[..1], "/", false, Ok(Some(0))),
            (&files[..], "/", false, Ok(None)),
            (&files[..], "/notes/readme.txt", false, Ok(Some(1))),
            (&["docs/index.html"][..], "/docs/", false, Ok(Some(0))),
            (
                &site[..],
                "/%2e%2e/index.html",
                false,
                Err("invalid_publication_path"),
            ),
            (&site[..], "app.js", false, Err("invalid_publication_path")),
        ] {
            let manifest = paths
                .iter()
                .map(|path| FileSpec {
                    path: path.to_string(),
                    sha256: "a".repeat(64),
                    size: 1,
                    content_type: "text/plain".into(),
                })
                .collect::<Vec<_>>();
            assert_eq!(
                served(&manifest, path, spa).map_err(|e| e.code),
                expected,
                "{path}"
            );
        }
    }
}
