//! Durable Postgres + AES-256-GCM storage for per-workspace Boundless keys
//! and the upstream credential adapter for managed inference.
use super::{
    API_URL_ENV, BoundlessClient, BoundlessError, DEFAULT_API_URL, INFERENCE_KEY_ENV,
    INFERENCE_URL_ENV, PLAN_MAP_ENV, PROVISIONING_KEY_ENV, PingStatus, ProvisioningBackend,
    UsageReport,
    coverage::{Coverage, DEFAULT_UNLIMITED_MODELS, UNLIMITED_MODELS_ENV, parse_allow_list},
    default_plan_map, parse_plan_map, schema_present, validate_origin_url,
};
use crate::{crypto::MasterKey, error::ApiError};
use sqlx::PgPool;
use std::{
    collections::{BTreeMap, HashMap},
    sync::Arc,
    time::Duration,
};
use tokio::sync::Mutex;
use zeroize::Zeroizing;

pub(crate) fn aad_context(account_id: &str) -> String {
    format!("boundless-key:{account_id}")
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

pub struct BoundlessControl {
    pub(crate) pool: PgPool,
    master: Arc<MasterKey>,
    pub(crate) backend: Arc<dyn ProvisioningBackend>,
    pub(crate) plan_map: BTreeMap<String, String>,
    inference_url: String,
    /// Which models the plans cover ([`super::coverage`]).
    pub(crate) coverage: Coverage,
    /// Optional team inference key (`BOUNDLESS_INFERENCE_KEY`), used only to
    /// read the live model list. Requests never run on it.
    team_key: Option<Zeroizing<String>>,
    /// Whether a provisioning key is configured: per-account keys. Without
    /// one, plan requests run on `team_key` ("team key mode").
    provisioning: bool,
    /// Per-account in-process lock to avoid duplicate lazy provisioning races
    /// without holding Postgres transactions open across external HTTP calls.
    provision_locks: Mutex<HashMap<String, Arc<Mutex<()>>>>,
}

impl BoundlessControl {
    /// Returns `Ok(None)` (feature off) when neither
    /// `BOUNDLESS_PROVISIONING_KEY` nor `BOUNDLESS_INFERENCE_KEY` is set.
    ///
    /// With a provisioning key, each subscribed account gets its own virtual
    /// user and key. With only the team inference key ("team key mode"),
    /// subscribed accounts' covered models run on the team key, stamped with
    /// the billing owner; per-account keys take over once a provisioning key
    /// is configured.
    pub fn from_env(pool: PgPool) -> anyhow::Result<Option<Self>> {
        let env = |name: &str| {
            std::env::var(name)
                .ok()
                .filter(|v| !v.trim().is_empty())
                .map(|v| Zeroizing::new(v.trim().to_owned()))
        };
        let provisioning_key = env(PROVISIONING_KEY_ENV);
        let team_key = env(INFERENCE_KEY_ENV);
        if provisioning_key.is_none() && team_key.is_none() {
            return Ok(None);
        }
        let api_url = match std::env::var(API_URL_ENV) {
            Ok(raw) if !raw.trim().is_empty() => validate_origin_url(&raw, API_URL_ENV)?,
            _ => DEFAULT_API_URL.to_owned(),
        };
        let inference_url = match std::env::var(INFERENCE_URL_ENV) {
            Ok(url) if !url.trim().is_empty() => validate_origin_url(&url, INFERENCE_URL_ENV)?,
            _ => format!("{api_url}/v1/responses"),
        };
        let master = if provisioning_key.is_some() {
            let encryption_key = std::env::var("CLOUD_DATA_ENCRYPTION_KEY").map_err(|_| {
                anyhow::anyhow!(
                    "CLOUD_DATA_ENCRYPTION_KEY is required when {PROVISIONING_KEY_ENV} is set"
                )
            })?;
            MasterKey::parse(&encryption_key)
                .map_err(|_| anyhow::anyhow!("Invalid CLOUD_DATA_ENCRYPTION_KEY"))?
        } else {
            // Team key mode stores no per-account keys: a throwaway key.
            let mut bytes = [0u8; 32];
            bytes[..16].copy_from_slice(uuid::Uuid::new_v4().as_bytes());
            bytes[16..].copy_from_slice(uuid::Uuid::new_v4().as_bytes());
            use base64::Engine as _;
            MasterKey::parse(&base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes))
                .map_err(|_| anyhow::anyhow!("Invalid generated encryption key"))?
        };
        let plan_map = match std::env::var(PLAN_MAP_ENV) {
            Ok(raw) if !raw.trim().is_empty() => parse_plan_map(&raw)?,
            _ => default_plan_map(),
        };
        let allowed = match std::env::var(UNLIMITED_MODELS_ENV) {
            Ok(raw) => parse_allow_list(&raw),
            Err(_) => parse_allow_list(DEFAULT_UNLIMITED_MODELS),
        };
        let coverage = Coverage::new(allowed, &inference_url)?;
        let (backend, provisioning): (Arc<dyn ProvisioningBackend>, bool) = match provisioning_key {
            Some(key) => (
                Arc::new(BoundlessClient::new(api_url, key.to_string())?),
                true,
            ),
            None => (Arc::new(super::NoProvisioning), false),
        };
        let mut control =
            Self::with_backend(pool, Arc::new(master), backend, plan_map, inference_url)?
                .with_coverage(coverage, team_key);
        control.provisioning = provisioning;
        Ok(Some(control))
    }

    pub fn new(
        pool: PgPool,
        master: Arc<MasterKey>,
        client: BoundlessClient,
        plan_map: BTreeMap<String, String>,
        inference_url: String,
    ) -> anyhow::Result<Self> {
        Self::with_backend(pool, master, Arc::new(client), plan_map, inference_url)
    }

    pub fn with_backend(
        pool: PgPool,
        master: Arc<MasterKey>,
        backend: Arc<dyn ProvisioningBackend>,
        plan_map: BTreeMap<String, String>,
        inference_url: String,
    ) -> anyhow::Result<Self> {
        let coverage = Coverage::new(parse_allow_list(DEFAULT_UNLIMITED_MODELS), &inference_url)?;
        Ok(Self {
            pool,
            master,
            backend,
            plan_map,
            inference_url,
            coverage,
            team_key: None,
            provisioning: true,
            provision_locks: Mutex::new(HashMap::new()),
        })
    }

    pub fn with_coverage(
        mut self,
        coverage: Coverage,
        team_key: Option<Zeroizing<String>>,
    ) -> Self {
        self.coverage = coverage;
        self.team_key = team_key;
        self
    }

    pub fn inference_url(&self) -> &str {
        &self.inference_url
    }

    pub fn mapped_plan(&self, offer_id: &str) -> Option<&str> {
        self.plan_map.get(offer_id).map(String::as_str)
    }

    /// Check Provisioning API reachability, key validity, and virtual-user cap.
    pub async fn ping(&self) -> Result<PingStatus, ApiError> {
        self.backend
            .ping()
            .await
            .map_err(BoundlessError::into_api_error)
    }

    /// Spawn the background outbox sync worker owned by this module. Team
    /// key mode has nothing upstream to sync.
    pub fn spawn_sync_loop(self: Arc<Self>) {
        if !self.provisioning {
            return;
        }
        tokio::spawn(async move {
            let mut interval = tokio::time::interval(Duration::from_secs(30));
            loop {
                interval.tick().await;
                if let Err(error) = self.drain_sync_jobs(now_ms()).await {
                    tracing::warn!(code = error.code, "Boundless subscription sync deferred");
                }
            }
        });
    }

    pub(crate) fn encrypt_key(&self, account_id: &str, key: &str) -> Result<String, ApiError> {
        self.master
            .seal_api(&aad_context(account_id), key)
            .map_err(|_| ApiError::unavailable("boundless_key_encryption_failed"))
    }

    pub(crate) fn decrypt_key(
        &self,
        account_id: &str,
        ciphertext: &str,
    ) -> Result<Zeroizing<String>, ApiError> {
        let bytes = self
            .master
            .open_api(&aad_context(account_id), ciphertext)
            .map_err(|_| ApiError::unavailable("boundless_key_decryption_failed"))?;
        let text = String::from_utf8(bytes.to_vec())
            .map_err(|_| ApiError::unavailable("boundless_key_decryption_failed"))?;
        Ok(Zeroizing::new(text))
    }

    async fn account_lock(&self, account_id: &str) -> Arc<Mutex<()>> {
        let mut locks = self.provision_locks.lock().await;
        // Evict idle locks so the map stays bounded.
        locks.retain(|k, v| k == account_id || Arc::strong_count(v) > 1);
        locks
            .entry(account_id.to_owned())
            .or_insert_with(|| Arc::new(Mutex::new(())))
            .clone()
    }

    async fn load_existing(
        &self,
        account_id: &str,
    ) -> Result<Option<(String, Option<String>, Option<String>, String)>, ApiError> {
        Ok(sqlx::query_as(
            "SELECT boundless_user_id, boundless_key_id, encrypted_api_key, status
             FROM zuse_boundless_accounts
             WHERE account_id = $1",
        )
        .bind(account_id)
        .fetch_optional(&self.pool)
        .await?)
    }

    /// Resolve a per-workspace Boundless key for an active Boundless add-on
    /// subscription. Returns `Ok(None)` when the workspace has no mapped
    /// Boundless add-on (allowing Stage 1 team-key fallback when configured).
    /// Suspended workspaces always return `Err(403)`. If a previously deleted
    /// workspace re-subscribes to an active add-on, a fresh virtual user is
    /// provisioned cleanly.
    pub async fn resolve_active_key(
        &self,
        account_id: &str,
    ) -> Result<Option<Zeroizing<String>>, ApiError> {
        // Fast path: already active with an encrypted key.
        if let Some((_, _, enc, status)) = self.load_existing(account_id).await? {
            match status.as_str() {
                "active" | "canceling" => {
                    if let Some(ciphertext) = enc {
                        return self.decrypt_key(account_id, &ciphertext).map(Some);
                    }
                }
                "suspended" => return Err(ApiError::forbidden("boundless_account_suspended")),
                _ => {}
            }
        }

        // Slow path: serialize per account and re-check before calling Boundless.
        let lock = self.account_lock(account_id).await;
        let _guard = lock.lock().await;

        let existing = self.load_existing(account_id).await?;
        if let Some((_, _, enc, status)) = &existing {
            match status.as_str() {
                "active" | "canceling" => {
                    if let Some(ciphertext) = enc {
                        return self.decrypt_key(account_id, ciphertext).map(Some);
                    }
                }
                "suspended" => return Err(ApiError::forbidden("boundless_account_suspended")),
                _ => {}
            }
        }

        let now = now_ms();
        let mut conn = self.pool.acquire().await?;
        let Some(addon_offer) =
            crate::billing::workspace_plan::active_boundless_addon(&mut conn, account_id, now)
                .await?
        else {
            return Ok(None);
        };
        drop(conn);

        let Some(boundless_plan) = self.mapped_plan(&addon_offer).map(str::to_owned) else {
            return Ok(None);
        };

        // 1. Create or fetch idempotent virtual user on Boundless.
        // If the previous virtual user was deleted (e.g. customer left and later
        // re-subscribed), create a fresh virtual user with a new idempotency key.
        let (user_id, generation) = match existing {
            Some((id, _, _, status)) if status != "deleted" => (id, "init".to_owned()),
            existing_deleted => {
                let tag = if existing_deleted.is_some() {
                    format!("reinit-{now}")
                } else {
                    "init".to_owned()
                };
                let user = self
                    .backend
                    .create_or_get_user(
                        account_id,
                        Some(account_id),
                        None,
                        Some(&format!("user:{account_id}:{tag}")),
                    )
                    .await
                    .map_err(BoundlessError::into_api_error)?;
                sqlx::query(
                    "INSERT INTO zuse_boundless_accounts
                       (account_id, boundless_user_id, status, created_at, updated_at)
                     VALUES ($1, $2, 'provisioning', $3, $3)
                     ON CONFLICT (account_id) DO UPDATE
                     SET boundless_user_id = EXCLUDED.boundless_user_id,
                         boundless_key_id = NULL,
                         encrypted_api_key = NULL,
                         status = 'provisioning',
                         updated_at = EXCLUDED.updated_at",
                )
                .bind(account_id)
                .bind(&user.id)
                .bind(now)
                .execute(&self.pool)
                .await?;
                (user.id, tag)
            }
        };

        // 2. Assign Boundless subscription plan (must happen before minting keys).
        let sub = self
            .backend
            .set_subscription(
                &user_id,
                &boundless_plan,
                false,
                Some(&format!("{generation}-sub:{account_id}:{boundless_plan}")),
            )
            .await
            .map_err(BoundlessError::into_api_error)?;

        // 3. Mint an inference key (returned once).
        let minted = self
            .backend
            .mint_key(
                &user_id,
                Some("zuse-relay"),
                None,
                None,
                Some(&format!("{generation}-key:{account_id}")),
            )
            .await
            .map_err(BoundlessError::into_api_error)?;

        // 4. Encrypt & persist.
        let encrypted = self.encrypt_key(account_id, minted.key.as_str())?;
        let concurrency = sub.limits.as_ref().and_then(|l| l.concurrency);
        let synced = now_ms();
        sqlx::query(
            "UPDATE zuse_boundless_accounts
             SET boundless_key_id = $2,
                 encrypted_api_key = $3,
                 plan_id = $4,
                 status = 'active',
                 concurrency_limit = $5,
                 current_period_end = $6,
                 updated_at = $7,
                 last_synced_at = $7
             WHERE account_id = $1",
        )
        .bind(account_id)
        .bind(&minted.id)
        .bind(&encrypted)
        .bind(&sub.plan)
        .bind(concurrency)
        .bind(&sub.current_period_end)
        .bind(synced)
        .execute(&self.pool)
        .await?;

        Ok(Some(minted.key))
    }

    /// Zero-downtime key rotation: mint new key, persist encrypted, then revoke old key.
    pub async fn rotate_key(&self, account_id: &str) -> Result<(), ApiError> {
        let lock = self.account_lock(account_id).await;
        let _guard = lock.lock().await;

        let Some((user_id, old_key_id, _, status)) = self.load_existing(account_id).await? else {
            return Err(ApiError::not_found("boundless_account_not_found"));
        };
        if status == "deleted" {
            return Err(ApiError::forbidden("account_deleted"));
        }

        let rotation_id = uuid::Uuid::new_v4();
        let minted = self
            .backend
            .mint_key(
                &user_id,
                Some("zuse-relay"),
                None,
                None,
                Some(&format!("rotate-mint:{account_id}:{rotation_id}")),
            )
            .await
            .map_err(BoundlessError::into_api_error)?;
        let encrypted = self.encrypt_key(account_id, minted.key.as_str())?;
        let now = now_ms();

        sqlx::query(
            "UPDATE zuse_boundless_accounts
             SET boundless_key_id = $2,
                 encrypted_api_key = $3,
                 updated_at = $4,
                 last_synced_at = $4
             WHERE account_id = $1",
        )
        .bind(account_id)
        .bind(&minted.id)
        .bind(&encrypted)
        .bind(now)
        .execute(&self.pool)
        .await?;

        if let Some(old_id) = old_key_id {
            if let Err(err) = self
                .backend
                .revoke_key(
                    &user_id,
                    &old_id,
                    Some(&format!("rotate-revoke:{account_id}:{old_id}")),
                )
                .await
            {
                tracing::warn!(
                    code = err.code(),
                    "Failed to revoke previous Boundless key after rotation"
                );
            }
        }
        Ok(())
    }

    /// Immediately suspend or unsuspend an account at the Zuse proxy seam.
    pub async fn set_suspended(&self, account_id: &str, suspended: bool) -> Result<(), ApiError> {
        let target = if suspended { "suspended" } else { "active" };
        sqlx::query(
            "UPDATE zuse_boundless_accounts
             SET status = $2, updated_at = $3
             WHERE account_id = $1 AND status <> 'deleted'",
        )
        .bind(account_id)
        .bind(target)
        .bind(now_ms())
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Delete the virtual user on Boundless (cancels plan at period end and revokes
    /// all keys) and scrub stored ciphertext in Postgres. Safe to call repeatedly.
    pub async fn delete_account(&self, account_id: &str) -> Result<(), ApiError> {
        let mut conn = self.pool.acquire().await?;
        if !schema_present(&mut conn, "zuse_boundless_accounts").await? {
            return Ok(());
        }
        drop(conn);
        let Some((user_id, _, _, status)) = self.load_existing(account_id).await? else {
            return Ok(());
        };
        if status == "deleted" {
            return Ok(());
        }
        self.backend
            .delete_user(
                &user_id,
                Some(&format!("delete-user:{account_id}:{user_id}")),
            )
            .await
            .map_err(BoundlessError::into_api_error)?;
        let now = now_ms();
        sqlx::query(
            "UPDATE zuse_boundless_accounts
             SET status = 'deleted',
                 boundless_key_id = NULL,
                 encrypted_api_key = NULL,
                 updated_at = $2,
                 last_synced_at = $2
             WHERE account_id = $1",
        )
        .bind(account_id)
        .bind(now)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Fetch Boundless usage report for an account, if provisioned.
    pub async fn usage(
        &self,
        account_id: &str,
        from: Option<&str>,
        to: Option<&str>,
        group_by: Option<&str>,
    ) -> Result<Option<UsageReport>, ApiError> {
        let Some((user_id, _, _, status)) = self.load_existing(account_id).await? else {
            return Ok(None);
        };
        if status == "deleted" {
            return Ok(None);
        }
        self.backend
            .get_usage(&user_id, from, to, group_by)
            .await
            .map(Some)
            .map_err(BoundlessError::into_api_error)
    }

    /// Fetch paginated team-wide usage across all virtual users (`GET /v1/provisioning/usage`).
    pub async fn team_usage(
        &self,
        from: Option<&str>,
        to: Option<&str>,
        group_by: Option<&str>,
        limit: Option<u32>,
        cursor: Option<&str>,
    ) -> Result<serde_json::Value, ApiError> {
        self.backend
            .get_team_usage(from, to, group_by, limit, cursor)
            .await
            .map_err(BoundlessError::into_api_error)
    }
}

impl BoundlessControl {
    /// Whether `owner` has a live plan on Boundless to run on now: a paid
    /// add-on that maps to a plan, and no billing hold. Shared by the
    /// picker's marks and by routing, so both answer the same question.
    async fn plan_active(&self, owner: &str) -> Result<bool, ApiError> {
        let mut conn = self.pool.acquire().await?;
        if !schema_present(&mut conn, "zuse_boundless_accounts").await? {
            return Ok(false);
        }
        let addon =
            crate::billing::workspace_plan::active_boundless_addon(&mut conn, owner, now_ms())
                .await?;
        drop(conn);
        if addon
            .as_deref()
            .and_then(|offer| self.mapped_plan(offer))
            .is_none()
        {
            return Ok(false);
        }
        let suspended = self
            .load_existing(owner)
            .await?
            .is_some_and(|(_, _, _, status)| status == "suspended");
        Ok(!suspended)
    }

    /// Read the live model list when it is stale, with the team inference key
    /// or else the account's own key.
    async fn refresh_coverage(&self, account_key: Option<&str>) {
        if let Some(key) = self.team_key.as_deref().map(String::as_str).or(account_key) {
            self.coverage.refresh(key).await;
        }
    }
}

/// Routing for managed inference: a model the plans cover, for an account
/// with a live add-on, runs on that account's Boundless key. Everything else
/// (closed models, unknown models, no add-on, billing hold) runs on credits.
#[async_trait::async_trait]
impl crate::inference::PlanUpstream for BoundlessControl {
    async fn covered(
        &self,
        owner: &str,
        models: &[&str],
    ) -> Result<std::collections::BTreeSet<String>, ApiError> {
        if !models.iter().any(|model| self.coverage.covers(model))
            || !self.plan_active(owner).await?
        {
            return Ok(Default::default());
        }
        self.refresh_coverage(None).await;
        Ok(models
            .iter()
            .filter(|model| self.coverage.covers(model))
            .map(|model| (*model).to_owned())
            .collect())
    }

    async fn credential(
        &self,
        owner: &str,
        model: &str,
    ) -> Result<Option<crate::inference::PlanCredential>, ApiError> {
        // Closed and unknown models stop here, before any lookup or call.
        if !self.coverage.covers(model) || !self.plan_active(owner).await? {
            return Ok(None);
        }
        // A provisioning failure is an error here; `Inference::route` then
        // runs the turn on credits so a paying account is never stranded.
        let key = if self.provisioning {
            let Some(key) = self.resolve_active_key(owner).await? else {
                return Ok(None);
            };
            key
        } else {
            match &self.team_key {
                Some(key) => key.clone(),
                None => return Ok(None),
            }
        };
        self.refresh_coverage(Some(key.as_str())).await;
        let Some(upstream) = self.coverage.upstream(model) else {
            return Ok(None);
        };
        Ok(Some(crate::inference::PlanCredential {
            key,
            endpoint: self.inference_url.clone(),
            model: upstream,
        }))
    }
}
