//! Durable static artifacts with immutable uploads and transactional activation.
use crate::{
    access::{Access, Permission},
    error::ApiError,
    objects::{Objects, Presign, R2},
    runtime::RuntimeControl,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::{Postgres, Row, Transaction};
use std::{collections::HashSet, sync::Arc};
use zuse_protocol::publications::*;
pub const MIGRATION: &str = include_str!("../migrations/0070_publications.sql");
pub struct Config {
    pub(crate) objects: Arc<dyn Objects>,
    domain: String,
    pub(crate) edge_token: zeroize::Zeroizing<String>,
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
fn uuid(s: &str) -> Result<(), ApiError> {
    if uuid::Uuid::parse_str(s).is_ok_and(|id| id.to_string() == s) {
        Ok(())
    } else {
        Err(ApiError::bad_request("invalid_publication_id"))
    }
}
fn digest(v: &impl serde::Serialize) -> Result<String, ApiError> {
    Ok(format!(
        "{:x}",
        Sha256::digest(
            serde_json::to_vec(v).map_err(|_| ApiError::bad_request("invalid_publication"))?
        )
    ))
}
pub fn valid_path(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 512
        && !s.starts_with('/')
        && !s.contains(['\\', '%', '?', '#'])
        && !s.chars().any(|c| c.is_control())
        && s.split('/').all(|p| !p.is_empty() && p != "." && p != "..")
}
fn validate(r: &BeginRequest) -> Result<u64, ApiError> {
    uuid(&r.publication_id)?;
    uuid(&r.request_id)?;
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
        size = size
            .checked_add(f.size)
            .ok_or_else(|| ApiError::bad_request("publication_size_limit"))?;
    }
    if size > 256 * 1024 * 1024 {
        return Err(ApiError::bad_request("publication_size_limit"));
    }
    Ok(size)
}
fn public(row: &Value) -> Publication {
    Publication {
        id: row["publication_id"].as_str().unwrap_or_default().into(),
        name: row["name"].as_str().unwrap_or_default().into(),
        url: format!("https://{}/", row["hostname"].as_str().unwrap_or_default()),
        visibility: if row["visibility"] == "public" {
            Visibility::Public
        } else {
            Visibility::Private
        },
        state: row["state"].as_str().unwrap_or_default().into(),
        revision: row["revision"].as_i64().unwrap_or_default(),
        version_id: row["active_version_id"].as_str().map(str::to_owned),
        source_workspace_id: row["workspace_id"].as_str().unwrap_or_default().into(),
        recipients: row["recipients"]
            .as_array()
            .map(|v| {
                v.iter()
                    .filter_map(|v| v.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default(),
    }
}
fn permission(row: &Value, access: &Access, edit: bool) -> Result<(), ApiError> {
    let p = access.workspace_permission(
        row["owner_id"].as_str().unwrap_or_default(),
        &row["source_policy"],
    )?;
    if edit && p != Permission::Edit {
        return Err(ApiError::forbidden("publication_edit_required"));
    }
    Ok(())
}
pub(crate) async fn owner_active(pool: &sqlx::PgPool, owner: &str) -> Result<(), ApiError> {
    if owner.starts_with("organization:") {
        return Ok(());
    }
    if crate::db::schema::present(
        pool,
        "SELECT to_regclass('zuse_rust_account_deletions') IS NOT NULL",
    )
    .await?
    {
        let deleted: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM zuse_rust_account_deletions WHERE account_id=$1)",
        )
        .bind(owner)
        .fetch_one(pool)
        .await?;
        if deleted {
            return Err(ApiError::forbidden(crate::account_deletion::DELETED));
        }
    }
    Ok(())
}
async fn owner_active_tx(tx: &mut Transaction<'_, Postgres>, owner: &str) -> Result<(), ApiError> {
    if owner.starts_with("organization:") {
        return Ok(());
    }
    if crate::db::schema::present_in(
        &mut **tx,
        "SELECT to_regclass('zuse_rust_account_deletions') IS NOT NULL",
    )
    .await?
    {
        let deleted: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM zuse_rust_account_deletions WHERE account_id=$1)",
        )
        .bind(owner)
        .fetch_one(&mut **tx)
        .await?;
        if deleted {
            return Err(ApiError::forbidden(crate::account_deletion::DELETED));
        }
    }
    Ok(())
}
async fn lock(tx: &mut Transaction<'_, Postgres>, id: &str) -> Result<Value, ApiError> {
    let row: Value = sqlx::query_scalar(
        "SELECT to_jsonb(p) FROM zuse_rust_publications p WHERE publication_id=$1 FOR UPDATE",
    )
    .bind(id)
    .fetch_optional(&mut **tx)
    .await?
    .ok_or_else(|| ApiError::not_found("publication_not_found"))?;
    owner_active_tx(
        tx,
        row["owner_id"]
            .as_str()
            .ok_or_else(|| ApiError::unavailable("publication_owner_missing"))?,
    )
    .await?;
    Ok(row)
}
fn runtime_owner(row: &Value, source: &Value) -> Result<(), ApiError> {
    if row["owner_id"] != source["account_id"] || row["workspace_id"] != source["workspace_id"] {
        return Err(ApiError::forbidden("publication_workspace_mismatch"));
    }
    Ok(())
}
fn key(id: &str, version: &str, index: usize) -> String {
    format!("publications/{id}/versions/{version}/{index}")
}
impl RuntimeControl {
    pub(crate) fn publication_config(&self) -> Result<&Config, ApiError> {
        self.publications
            .as_ref()
            .ok_or_else(|| ApiError::unavailable("publications_disabled"))
    }
    pub async fn publication_begin(
        &self,
        workspace: &str,
        credential: &str,
        r: BeginRequest,
    ) -> Result<BeginResponse, ApiError> {
        let size = validate(&r)?;
        let config = self.publication_config()?;
        let fingerprint = digest(&r)?;
        self.publication_runtime_scope(workspace, credential)
            .await?;
        let mut tx = self.pool.begin().await?;
        let source = self
            .publication_runtime_row(&mut tx, workspace, credential, true)
            .await?;
        owner_active_tx(&mut tx, source["account_id"].as_str().unwrap_or_default()).await?;
        if let Some(existing) = sqlx::query_scalar::<_, Value>(
            "SELECT to_jsonb(p) FROM zuse_rust_publications p WHERE publication_id=$1",
        )
        .bind(&r.publication_id)
        .fetch_optional(&mut *tx)
        .await?
        {
            runtime_owner(&existing, &source)?;
            if existing["visibility"] == "public" {
                return Err(ApiError::forbidden(
                    "publication_public_update_requires_private",
                ));
            }
        }
        let owner = source["account_id"]
            .as_str()
            .ok_or_else(|| ApiError::forbidden("publication_owner_missing"))?;
        let retry:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM zuse_rust_publication_versions WHERE publication_id=$1 AND request_id=$2)").bind(&r.publication_id).bind(&r.request_id).fetch_one(&mut *tx).await?;
        if !retry {
            let(count,bytes):(i64,i64)=sqlx::query_as("SELECT count(*),coalesce(sum(v.size_bytes),0)::bigint FROM zuse_rust_publication_versions v JOIN zuse_rust_publications p USING(publication_id) WHERE p.owner_id=$1").bind(owner).fetch_one(&mut *tx).await?;
            if count >= 128 || bytes + size as i64 > 1024 * 1024 * 1024 {
                return Err(ApiError::conflict("publication_quota_exceeded"));
            }
        }
        tx.commit().await?;
        let owner = source["account_id"]
            .as_str()
            .ok_or_else(|| ApiError::forbidden("publication_owner_missing"))?;
        let route = self.publication_route(owner, &r.publication_id).await?;
        if route.hostname != format!("p-{}.{}", r.publication_id, config.domain) {
            return Err(ApiError::unavailable("publication_domain_mismatch"));
        }
        let mut tx = self.pool.begin().await?;
        let source = self
            .publication_runtime_row(&mut tx, workspace, credential, true)
            .await?;
        if source["account_id"].as_str() != Some(owner) {
            return Err(ApiError::unauthorized("workspace_runtime_fenced"));
        }
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,65001))")
            .bind(owner)
            .execute(&mut *tx)
            .await?;
        owner_active_tx(&mut tx, owner).await?;
        let host = format!("p-{}.{}", r.publication_id, config.domain);
        sqlx::query("INSERT INTO zuse_rust_publications(publication_id,owner_id,workspace_id,source_policy,name,hostname,access_audience,access_team_domain,created_at,updated_at) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$9) ON CONFLICT(publication_id) DO NOTHING").bind(&r.publication_id).bind(owner).bind(workspace).bind(json!({"sharingPolicy":source["request_config"]["sharingPolicy"]})).bind(&r.name).bind(host).bind(&route.audience).bind(&route.team_domain).bind(now()).execute(&mut *tx).await?;
        let row = lock(&mut tx, &r.publication_id).await?;
        runtime_owner(&row, &source)?;
        if row["visibility"] == "public" {
            return Err(ApiError::forbidden(
                "publication_public_update_requires_private",
            ));
        }
        let _ = receipt(
            &mut tx,
            &r.publication_id,
            &r.request_id,
            "begin",
            &fingerprint,
        )
        .await?;
        let existing:Option<(String,String)>=sqlx::query_as("SELECT version_id,fingerprint FROM zuse_rust_publication_versions WHERE publication_id=$1 AND request_id=$2").bind(&r.publication_id).bind(&r.request_id).fetch_optional(&mut *tx).await?;
        let version = if let Some((id, fp)) = existing {
            if fp != fingerprint {
                return Err(ApiError::conflict("publication_idempotency_conflict"));
            }
            id
        } else {
            let (count,bytes):(i64,i64)=sqlx::query_as("SELECT count(*),coalesce(sum(v.size_bytes),0)::bigint FROM zuse_rust_publication_versions v JOIN zuse_rust_publications p USING(publication_id) WHERE p.owner_id=$1").bind(owner).fetch_one(&mut *tx).await?;
            if count >= 128 || bytes + size as i64 > 1024 * 1024 * 1024 {
                return Err(ApiError::conflict("publication_quota_exceeded"));
            }
            let id = uuid::Uuid::new_v4().to_string();
            sqlx::query("INSERT INTO zuse_rust_publication_versions(version_id,publication_id,request_id,fingerprint,manifest,size_bytes,base_revision,state,created_at) VALUES($1,$2,$3,$4,$5,$6,$7,'uploading',$8)").bind(&id).bind(&r.publication_id).bind(&r.request_id).bind(&fingerprint).bind(json!(r.files)).bind(size as i64).bind(row["revision"].as_i64().unwrap()).bind(now()).execute(&mut *tx).await?;
            audit(
                &mut tx,
                &r.publication_id,
                &r.request_id,
                "begin",
                &fingerprint,
                workspace,
                &public(&row),
            )
            .await?;
            id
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
                        &key(&r.publication_id, &version, index),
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
        sqlx::query("UPDATE zuse_rust_publications SET upload_expires_at=GREATEST(upload_expires_at,$2) WHERE publication_id=$1").bind(&r.publication_id).bind(now()+i64::from(zuse_protocol::cloud_assets::LINK_EXPIRES_SECS)*1000).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(BeginResponse {
            publication: public(&row),
            version_id: version,
            uploads,
        })
    }
    pub async fn publication_commit(
        &self,
        workspace: &str,
        credential: &str,
        r: CommitRequest,
    ) -> Result<Publication, ApiError> {
        uuid(&r.publication_id)?;
        uuid(&r.version_id)?;
        uuid(&r.request_id)?;
        let config = self.publication_config()?;
        self.publication_runtime_scope(workspace, credential)
            .await?;
        let mut authorization = self.pool.begin().await?;
        let source = self
            .publication_runtime_row(&mut authorization, workspace, credential, false)
            .await?;
        let publication = lock(&mut authorization, &r.publication_id).await?;
        runtime_owner(&publication, &source)?;
        let fingerprint = digest(&r)?;
        if let Some(result) = receipt(
            &mut authorization,
            &r.publication_id,
            &r.request_id,
            "commit",
            &fingerprint,
        )
        .await?
        {
            authorization.commit().await?;
            return serde_json::from_value(result)
                .map_err(|_| ApiError::unavailable("publication_receipt_invalid"));
        }
        if publication["visibility"] == "public" {
            return Err(ApiError::forbidden(
                "publication_public_update_requires_private",
            ));
        }
        authorization.commit().await?;
        let _verification = self
            .publication_verifications
            .try_acquire()
            .map_err(|_| ApiError::unavailable("publication_verification_busy"))?;
        let manifest:Value=sqlx::query_scalar("SELECT manifest FROM zuse_rust_publication_versions v JOIN zuse_rust_publications p USING(publication_id) WHERE v.version_id=$1 AND p.publication_id=$2 AND p.workspace_id=$3").bind(&r.version_id).bind(&r.publication_id).bind(workspace).fetch_optional(&self.pool).await?.ok_or_else(||ApiError::not_found("publication_version_not_found"))?;
        let files: Vec<FileSpec> = serde_json::from_value(manifest)
            .map_err(|_| ApiError::unavailable("publication_manifest_invalid"))?;
        for (i, f) in files.iter().enumerate() {
            let k = key(&r.publication_id, &r.version_id, i);
            if config.objects.size(&k).await? != Some(f.size) {
                return Err(ApiError::conflict("publication_upload_incomplete"));
            }
            let bytes = config
                .objects
                .get_asset(&k)
                .await?
                .ok_or_else(|| ApiError::conflict("publication_upload_incomplete"))?;
            if bytes.len() as u64 != f.size || format!("{:x}", Sha256::digest(&bytes)) != f.sha256 {
                return Err(ApiError::conflict("publication_upload_checksum_mismatch"));
            }
        }
        let mut tx = self.pool.begin().await?;
        let source = self
            .publication_runtime_row(&mut tx, workspace, credential, true)
            .await?;
        let row = lock(&mut tx, &r.publication_id).await?;
        runtime_owner(&row, &source)?;
        if row["visibility"] == "public" {
            return Err(ApiError::forbidden(
                "publication_public_update_requires_private",
            ));
        }
        let fp = digest(&r)?;
        if let Some(result) =
            receipt(&mut tx, &r.publication_id, &r.request_id, "commit", &fp).await?
        {
            tx.commit().await?;
            return serde_json::from_value(result)
                .map_err(|_| ApiError::unavailable("publication_receipt_invalid"));
        }
        let version=sqlx::query("SELECT state,base_revision FROM zuse_rust_publication_versions WHERE version_id=$1 AND publication_id=$2 FOR UPDATE").bind(&r.version_id).bind(&r.publication_id).fetch_one(&mut *tx).await?;
        if version.get::<String, _>("state") != "uploading"
            || version.get::<i64, _>("base_revision") != row["revision"].as_i64().unwrap()
        {
            return Err(ApiError::conflict("publication_revision_conflict"));
        }
        sqlx::query("UPDATE zuse_rust_publication_versions SET state='committed',committed_at=$2 WHERE version_id=$1").bind(&r.version_id).bind(now()).execute(&mut *tx).await?;
        let updated:Value=sqlx::query_scalar("UPDATE zuse_rust_publications SET active_version_id=$2,state='active',revision=revision+1,updated_at=$3 WHERE publication_id=$1 RETURNING to_jsonb(zuse_rust_publications)").bind(&r.publication_id).bind(&r.version_id).bind(now()).fetch_one(&mut *tx).await?;
        let result = public(&updated);
        audit(
            &mut tx,
            &r.publication_id,
            &r.request_id,
            "commit",
            &fp,
            workspace,
            &result,
        )
        .await?;
        tx.commit().await?;
        Ok(result)
    }
    pub async fn publication_list(
        &self,
        access: &Access,
        workspace: Option<&str>,
    ) -> Result<Value, ApiError> {
        self.publication_config()?;
        owner_active(&self.pool, &access.owner_id).await?;
        let rows:Vec<Value>=sqlx::query_scalar("SELECT to_jsonb(p) FROM zuse_rust_publications p WHERE owner_id=$1 AND ($2::text IS NULL OR workspace_id=$2) ORDER BY created_at DESC LIMIT 128").bind(&access.owner_id).bind(workspace).fetch_all(&self.pool).await?;
        Ok(
            json!({"publications":rows.iter().filter(|r|permission(r,access,false).is_ok()).map(public).collect::<Vec<_>>()}),
        )
    }
    pub async fn publication_runtime_list(
        &self,
        workspace: &str,
        credential: &str,
    ) -> Result<Value, ApiError> {
        self.publication_config()?;
        self.publication_runtime_scope(workspace, credential)
            .await?;
        let mut tx = self.pool.begin().await?;
        let source = self
            .publication_runtime_row(&mut tx, workspace, credential, false)
            .await?;
        owner_active_tx(&mut tx, source["account_id"].as_str().unwrap_or_default()).await?;
        let rows:Vec<Value>=sqlx::query_scalar("SELECT to_jsonb(p) FROM zuse_rust_publications p WHERE owner_id=$1 AND workspace_id=$2 ORDER BY created_at DESC LIMIT 128").bind(source["account_id"].as_str().unwrap_or_default()).bind(workspace).fetch_all(&mut *tx).await?;
        tx.commit().await?;
        Ok(json!({"publications":rows.iter().map(public).collect::<Vec<_>>()}))
    }
    pub async fn publication_get(
        &self,
        access: &Access,
        id: &str,
    ) -> Result<Publication, ApiError> {
        self.publication_config()?;
        let mut tx = self.pool.begin().await?;
        let row = lock(&mut tx, id).await?;
        permission(&row, access, false)?;
        tx.commit().await?;
        Ok(public(&row))
    }
    pub async fn publication_versions(&self, access: &Access, id: &str) -> Result<Value, ApiError> {
        self.publication_get(access, id).await?;
        let rows:Vec<Value>=sqlx::query_scalar("SELECT jsonb_build_object('id',version_id,'versionId',version_id,'state',state,'createdAt',created_at,'committedAt',committed_at,'sizeBytes',size_bytes,'totalBytes',size_bytes,'files',manifest) FROM zuse_rust_publication_versions WHERE publication_id=$1 ORDER BY created_at DESC LIMIT 128").bind(id).fetch_all(&self.pool).await?;
        Ok(json!({"versions":rows}))
    }
    pub async fn publication_mutate(
        &self,
        access: &Access,
        id: &str,
        r: MutationRequest,
        visibility: Option<Visibility>,
        recipients: Option<Vec<String>>,
    ) -> Result<Publication, ApiError> {
        self.publication_config()?;
        uuid(id)?;
        uuid(&r.request_id)?;
        let mut tx = self.pool.begin().await?;
        let row = lock(&mut tx, id).await?;
        permission(&row, access, true)?;
        let action = if visibility.is_some() {
            "visibility"
        } else {
            "unpublish"
        };
        let fp = digest(&(&r, &visibility, &recipients))?;
        if let Some(result) = receipt(&mut tx, id, &r.request_id, action, &fp).await? {
            tx.commit().await?;
            return serde_json::from_value(result)
                .map_err(|_| ApiError::unavailable("publication_receipt_invalid"));
        }
        if row["revision"].as_i64() != Some(r.expected_revision) {
            return Err(ApiError::conflict("publication_revision_conflict"));
        }
        if let Some(v) = &visibility {
            let route = self
                .publication_visibility_route(
                    row["owner_id"].as_str().unwrap(),
                    id,
                    v == &Visibility::Public,
                )
                .await?;
            if Some(route.hostname.as_str()) != row["hostname"].as_str() {
                return Err(ApiError::unavailable("publication_domain_mismatch"));
            }
            sqlx::query("UPDATE zuse_rust_publications SET access_audience=$2,access_team_domain=$3 WHERE publication_id=$1").bind(id).bind(&route.audience).bind(&route.team_domain).execute(&mut *tx).await?;
        }
        let result = mutate(
            &mut tx,
            &row,
            &access.actor.account_id,
            &r,
            visibility,
            recipients,
        )
        .await?;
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
        uuid(id)?;
        uuid(&r.request_id)?;
        self.publication_runtime_scope(workspace, credential)
            .await?;
        let mut tx = self.pool.begin().await?;
        let source = self
            .publication_runtime_row(&mut tx, workspace, credential, true)
            .await?;
        let row = lock(&mut tx, id).await?;
        runtime_owner(&row, &source)?;
        let result = mutate(&mut tx, &row, workspace, &r, None, None).await?;
        tx.commit().await?;
        Ok(result)
    }

    pub async fn publication_activate(
        &self,
        access: &Access,
        id: &str,
        r: ActivateRequest,
    ) -> Result<Publication, ApiError> {
        self.publication_config()?;
        uuid(id)?;
        uuid(&r.version_id)?;
        uuid(&r.request_id)?;
        let mut tx = self.pool.begin().await?;
        let row = lock(&mut tx, id).await?;
        permission(&row, access, true)?;
        let fp = digest(&r)?;
        if let Some(result) = receipt(&mut tx, id, &r.request_id, "activate", &fp).await? {
            tx.commit().await?;
            return serde_json::from_value(result)
                .map_err(|_| ApiError::unavailable("publication_receipt_invalid"));
        }
        if row["revision"].as_i64() != Some(r.expected_revision) {
            return Err(ApiError::conflict("publication_revision_conflict"));
        }
        let committed:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM zuse_rust_publication_versions WHERE publication_id=$1 AND version_id=$2 AND state='committed')").bind(id).bind(&r.version_id).fetch_one(&mut *tx).await?;
        if !committed {
            return Err(ApiError::conflict("publication_version_uncommitted"));
        }
        let updated:Value=sqlx::query_scalar("UPDATE zuse_rust_publications SET active_version_id=$2,state='active',revision=revision+1,updated_at=$3 WHERE publication_id=$1 RETURNING to_jsonb(zuse_rust_publications)").bind(id).bind(&r.version_id).bind(now()).fetch_one(&mut *tx).await?;
        let result = public(&updated);
        audit(
            &mut tx,
            id,
            &r.request_id,
            "activate",
            &fp,
            &access.actor.account_id,
            &result,
        )
        .await?;
        tx.commit().await?;
        Ok(result)
    }
    pub(crate) async fn publication_authorization_row(&self, id: &str) -> Result<Value, ApiError> {
        self.publication_config()?;
        uuid(id)?;
        let row:Value=sqlx::query_scalar("SELECT to_jsonb(p) FROM zuse_rust_publications p WHERE publication_id=$1 AND state='active'").bind(id).fetch_optional(&self.pool).await?.ok_or_else(||ApiError::not_found("publication_not_found"))?;
        owner_active(&self.pool, row["owner_id"].as_str().unwrap_or_default()).await?;
        Ok(row)
    }
    pub async fn publication_resolve(&self, host: &str, path: &str) -> Result<Value, ApiError> {
        self.publication_resolve_spa(host, path, false).await
    }
    pub async fn publication_resolve_spa(
        &self,
        host: &str,
        path: &str,
        spa: bool,
    ) -> Result<Value, ApiError> {
        let c = self.publication_config()?;
        if !hostname(host) || !host.ends_with(&format!(".{}", c.domain)) {
            return Err(ApiError::not_found("publication_not_found"));
        }
        let normalized = if path == "/" {
            "index.html".to_owned()
        } else {
            let p = path
                .strip_prefix('/')
                .ok_or_else(|| ApiError::bad_request("invalid_publication_path"))?;
            if let Some(p) = p.strip_suffix('/') {
                format!("{p}/index.html")
            } else {
                p.into()
            }
        };
        if !valid_path(&normalized) {
            return Err(ApiError::bad_request("invalid_publication_path"));
        }
        let row:Value=sqlx::query_scalar("SELECT to_jsonb(p)||jsonb_build_object('manifest',v.manifest) FROM zuse_rust_publications p JOIN zuse_rust_publication_versions v ON v.version_id=p.active_version_id AND v.publication_id=p.publication_id WHERE p.hostname=$1 AND p.state='active' AND v.state='committed'").bind(host).fetch_optional(&self.pool).await?.ok_or_else(||ApiError::not_found("publication_not_found"))?;
        owner_active(&self.pool, row["owner_id"].as_str().unwrap_or_default()).await?;
        let files: Vec<FileSpec> = serde_json::from_value(row["manifest"].clone())
            .map_err(|_| ApiError::unavailable("publication_manifest_invalid"))?;
        if normalized == "index.html"
            && !files.iter().any(|file| file.path == "index.html")
            && files.len() > 1
        {
            return Ok(
                json!({"publicationId":row["publication_id"],"versionId":row["active_version_id"],"revision":row["revision"],"visibility":row["visibility"],"ownerId":row["owner_id"],"accessAudience":row["access_audience"],"accessTeamDomain":row["access_team_domain"],"name":row["name"],"listing":files.iter().map(|file|json!({"path":file.path,"size":file.size,"contentType":file.content_type})).collect::<Vec<_>>()}),
            );
        }
        let (index, file) = files
            .iter()
            .enumerate()
            .find(|(_, f)| f.path == normalized)
            .or_else(|| {
                if normalized == "index.html" && files.len() == 1 {
                    files.iter().enumerate().next()
                } else {
                    None
                }
            })
            .or_else(|| {
                if spa
                    && !normalized
                        .rsplit('/')
                        .next()
                        .unwrap_or_default()
                        .contains('.')
                {
                    files
                        .iter()
                        .enumerate()
                        .find(|(_, f)| f.path == "index.html")
                } else {
                    None
                }
            })
            .ok_or_else(|| ApiError::not_found("publication_file_not_found"))?;
        Ok(
            json!({"publicationId":row["publication_id"],"versionId":row["active_version_id"],"revision":row["revision"],"visibility":row["visibility"],"storageKey":key(row["publication_id"].as_str().unwrap(),row["active_version_id"].as_str().unwrap(),index),"contentType":file.content_type,"path":file.path,"size":file.size,"sha256":file.sha256,"ownerId":row["owner_id"],"accessAudience":row["access_audience"],"accessTeamDomain":row["access_team_domain"]}),
        )
    }
}
async fn receipt(
    tx: &mut Transaction<'_, Postgres>,
    id: &str,
    request: &str,
    action: &str,
    fp: &str,
) -> Result<Option<Value>, ApiError> {
    let row:Option<(String,String,Value)>=sqlx::query_as("SELECT action,fingerprint,result FROM zuse_rust_publication_audit WHERE publication_id=$1 AND request_id=$2 AND action=$3").bind(id).bind(request).bind(action).fetch_optional(&mut **tx).await?;
    match row {
        Some((a, f, v)) if a == action && f == fp => Ok(Some(v)),
        Some(_) => Err(ApiError::conflict("publication_idempotency_conflict")),
        None => Ok(None),
    }
}
async fn audit(
    tx: &mut Transaction<'_, Postgres>,
    id: &str,
    request: &str,
    action: &str,
    fp: &str,
    actor: &str,
    result: &Publication,
) -> Result<(), ApiError> {
    sqlx::query("INSERT INTO zuse_rust_publication_audit(publication_id,request_id,action,fingerprint,actor_id,revision,result,created_at) VALUES($1,$2,$3,$4,$5,$6,$7,$8)").bind(id).bind(request).bind(action).bind(fp).bind(actor).bind(result.revision).bind(json!(result)).bind(now()).execute(&mut **tx).await?;
    Ok(())
}
async fn mutate(
    tx: &mut Transaction<'_, Postgres>,
    row: &Value,
    actor: &str,
    r: &MutationRequest,
    visibility: Option<Visibility>,
    recipients: Option<Vec<String>>,
) -> Result<Publication, ApiError> {
    if recipients.as_ref().is_some_and(|v| {
        v.len() > 64
            || v.iter().any(|s| {
                s.is_empty()
                    || s.len() > 128
                    || !s
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
            })
    }) {
        return Err(ApiError::bad_request("invalid_publication_recipients"));
    }
    let id = row["publication_id"].as_str().unwrap();
    let action = if visibility.is_some() {
        "visibility"
    } else {
        "unpublish"
    };
    let fp = digest(&(r, &visibility, &recipients))?;
    if let Some(result) = receipt(tx, id, &r.request_id, action, &fp).await? {
        return serde_json::from_value(result)
            .map_err(|_| ApiError::unavailable("publication_receipt_invalid"));
    }
    if row["revision"].as_i64() != Some(r.expected_revision) {
        return Err(ApiError::conflict("publication_revision_conflict"));
    }
    let mut updated: Value = if let Some(v) = visibility {
        sqlx::query_scalar("UPDATE zuse_rust_publications SET visibility=$2,revision=revision+1,updated_at=$3 WHERE publication_id=$1 RETURNING to_jsonb(zuse_rust_publications)").bind(id).bind(if v==Visibility::Public{"public"}else{"private"}).bind(now()).fetch_one(&mut **tx).await?
    } else {
        sqlx::query_scalar("UPDATE zuse_rust_publications SET state='unpublished',revision=revision+1,updated_at=$2 WHERE publication_id=$1 RETURNING to_jsonb(zuse_rust_publications)").bind(id).bind(now()).fetch_one(&mut **tx).await?
    };
    if let Some(recipients) = recipients {
        sqlx::query("UPDATE zuse_rust_publications SET recipients=$2 WHERE publication_id=$1")
            .bind(id)
            .bind(json!(recipients))
            .execute(&mut **tx)
            .await?;
        updated["recipients"] = json!(recipients);
    }
    let result = public(&updated);
    audit(tx, id, &r.request_id, action, &fp, actor, &result).await?;
    Ok(result)
}
#[cfg(test)]
mod tests;
