//! Durable user image builds. Provider IO never runs under a SQL lock: each
//! phase records that its effect was requested, calls the backend, then
//! commits the receipt under the build's lease. A lost reply is reconciled by
//! inspecting the original resources on the next tick.
use super::*;
use crate::managed_bases::ManagedBaseRelease;
use crate::providers::{
    boxd::Boxd,
    plugin::{ConfigError, ProviderConfig},
    prized::Prized,
};
use serde_json::json;
use sqlx::{PgPool, Postgres, Transaction};
use std::{
    collections::BTreeMap,
    sync::{Arc, OnceLock},
};

/// Saving a recipe waits this long so a burst of edits builds once.
pub const SAVE_DEBOUNCE_MS: i64 = 15_000;
const LEASE_MS: i64 = 120_000;
const RETRY_MS: i64 = 300_000;
/// Provider work beyond the script's own limit: boots, capture, verify.
const OVERHEAD_MS: i64 = 20 * 60 * 1000;

pub struct UserImageControl {
    pool: PgPool,
    last_schedule: std::sync::atomic::AtomicI64,
    ready: OnceLock<bool>,
    backends: OnceLock<BTreeMap<ProviderId, Arc<dyn UserImageBackend>>>,
    /// The staging owner pin that lets computers skip billing also lets that
    /// owner's image builds skip it, so staging behaves the same for both.
    staging_compute: OnceLock<Arc<crate::managed_bases::candidate::StagingBasePin>>,
    /// Makes repository snapshots for the `repositories` phase. Without one,
    /// images are built without repositories.
    repository_source: OnceLock<Arc<dyn super::repositories::RepositorySource>>,
}

pub(crate) async fn schema_ready_tx(tx: &mut Transaction<'_, Postgres>) -> Result<bool, ApiError> {
    Ok(sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM information_schema.columns WHERE table_schema=current_schema() AND table_name='cloud_machine_images' AND column_name='image_id')").fetch_one(&mut **tx).await?)
}

/// Queue a build of the account's current recipe on every provider the
/// account uses ([`used_providers_tx`]): recipe saves and "Rebuild now".
pub(crate) async fn enqueue_tx(
    tx: &mut Transaction<'_, Postgres>,
    owner: &str,
    reason: &str,
    not_before: i64,
    now: i64,
) -> Result<bool, ApiError> {
    let providers = used_providers_tx(tx, owner, now).await?;
    enqueue_on_tx(tx, owner, &providers, reason, not_before, now).await
}

/// The account's repository set changed (a repository added or removed):
/// queue a rebuild after the save debounce, so adding several repositories in
/// a row builds once. Nothing happens before the account has a machine
/// version, or where user images are not set up.
pub(crate) async fn enqueue_repositories_tx(
    tx: &mut Transaction<'_, Postgres>,
    owner: &str,
    now: i64,
) -> Result<bool, ApiError> {
    if !schema_ready_tx(tx).await? {
        return Ok(false);
    }
    enqueue_tx(tx, owner, "recipe", now + SAVE_DEBOUNCE_MS, now).await
}

/// Queue a build of the account's current recipe on these providers.
/// A waiting build is replaced, never duplicated: the newest recipe wins.
/// With no setup script and no repositories, waiting builds are superseded
/// and nothing is queued.
pub(crate) async fn enqueue_on_tx(
    tx: &mut Transaction<'_, Postgres>,
    owner: &str,
    providers: &[ProviderId],
    reason: &str,
    not_before: i64,
    now: i64,
) -> Result<bool, ApiError> {
    let latest: Option<(i64, Value)> = sqlx::query_as(
        "SELECT revision,recipe FROM cloud_machine_versions WHERE owner_id=$1 ORDER BY revision DESC LIMIT 1",
    )
    .bind(owner)
    .fetch_optional(&mut **tx)
    .await?;
    let repositories = super::has_repositories_tx(tx, owner).await?;
    let digest = latest.as_ref().and_then(|(_, recipe)| {
        serde_json::from_value::<MachineRecipe>(recipe.clone())
            .ok()
            .and_then(|recipe| image_digest_for(&recipe, repositories))
    });
    let (Some((revision, _)), Some(digest)) = (latest, digest) else {
        sqlx::query("UPDATE cloud_machine_images SET state='superseded',updated_at=$2 WHERE owner_id=$1 AND state='queued'")
            .bind(owner)
            .bind(now)
            .execute(&mut **tx)
            .await?;
        return Ok(false);
    };
    for provider in providers.iter().filter(|p| PROVIDERS.contains(p)) {
        sqlx::query("INSERT INTO cloud_machine_images(image_id,owner_id,provider,reason,state,recipe_revision,recipe_digest,next_attempt_at,created_at,updated_at) VALUES($1,$2,$3,$4,'queued',$5,$6,$7,$8,$8) ON CONFLICT(owner_id,provider) WHERE state='queued' DO UPDATE SET recipe_revision=EXCLUDED.recipe_revision,recipe_digest=EXCLUDED.recipe_digest,reason=CASE WHEN cloud_machine_images.reason='manual' THEN 'manual' ELSE EXCLUDED.reason END,next_attempt_at=CASE WHEN EXCLUDED.reason='recipe' THEN EXCLUDED.next_attempt_at ELSE least(cloud_machine_images.next_attempt_at,EXCLUDED.next_attempt_at) END,error_code=NULL,updated_at=EXCLUDED.updated_at")
            .bind(format!("uimg_{}", uuid::Uuid::new_v4().simple()))
            .bind(owner)
            .bind(provider.as_str())
            .bind(reason)
            .bind(revision)
            .bind(&digest)
            .bind(not_before)
            .bind(now)
            .execute(&mut **tx)
            .await?;
    }
    Ok(true)
}

/// Quick rebuilds after a setup script failed on the network, on top of the
/// failed build itself. They don't count toward the hourly pass's
/// `schedule::MAX_FAILED_ATTEMPTS`; a further network failure does.
pub const NETWORK_RETRIES: i64 = 2;
/// Wait before the first quick rebuild; doubles for the next one.
pub const NETWORK_RETRY_MS: i64 = 120_000;

/// SQL: network failures for these inputs (`$1` owner, `$2` provider, `$3`
/// base release, `$4` script digest, `$5` network code) since the account's
/// last "Rebuild now", that request included, other than image `$6`.
const EARLIER_NETWORK_FAILURES: &str = "SELECT count(*) FROM cloud_machine_images WHERE owner_id=$1 AND provider=$2 AND base_release_id=$3 AND recipe_digest=$4 AND state='failed' AND error_code=$5 AND image_id<>$6 AND created_at>=coalesce((SELECT max(created_at) FROM cloud_machine_images WHERE owner_id=$1 AND provider=$2 AND reason='manual' AND state<>'superseded'),0)";

/// A build whose setup failed on the network has just finished its cleanup:
/// queue a fresh build of the account's current recipe on a new builder after
/// a short backoff, at most [`NETWORK_RETRIES`] times for the same inputs.
/// Returns whether one was queued.
pub(crate) async fn retry_after_network_failure_tx(
    tx: &mut Transaction<'_, Postgres>,
    failed: &Value,
    now: i64,
) -> Result<bool, ApiError> {
    let field = |name: &str| failed[name].as_str();
    let (Some(image), Some(owner), Some(provider), Some(base), Some(digest), Some(reason)) = (
        field("image_id"),
        field("owner_id"),
        field("provider").and_then(provider_id),
        field("base_release_id"),
        field("recipe_digest"),
        field("reason"),
    ) else {
        return Ok(false);
    };
    let earlier: i64 = sqlx::query_scalar(EARLIER_NETWORK_FAILURES)
        .bind(owner)
        .bind(provider.as_str())
        .bind(base)
        .bind(digest)
        .bind(SETUP_NETWORK)
        .bind(image)
        .fetch_one(&mut **tx)
        .await?;
    if earlier >= NETWORK_RETRIES {
        return Ok(false);
    }
    // A retried "Rebuild now" still builds an image identical to the ready
    // one, but must not reset the failure count the way a new request does.
    let reason = if reason == "manual" {
        "refresh"
    } else {
        reason
    };
    let delay = NETWORK_RETRY_MS << earlier.clamp(0, 8);
    tracing::info!(image = %image, attempt = earlier + 1, "User image setup hit a network error; rebuilding");
    enqueue_on_tx(tx, owner, &[provider], reason, now + delay, now).await
}

/// The newest verified base a builder may start from, with its fresh-boot pins
/// (root bases) or its admitted runtime (home-directory bases).
pub(crate) fn base_from_row(row: &Value, provider: ProviderId) -> Option<ManagedBaseRelease> {
    if row["state"] != "verified" || row["runtime_manifest"].is_null() {
        return None;
    }
    let release: ManagedBaseRelease =
        serde_json::from_value(row["runtime_manifest"].clone()).ok()?;
    release.validate().ok()?;
    let admitted = release
        .manifest
        .command_admission
        .as_ref()
        .map(|c| c.runtime_sha256.as_str());
    let pinned = match release.initial_runtime_bootstrap.as_ref() {
        None => home_base(provider) && admitted.is_some(),
        Some(bootstrap) => {
            !home_base(provider)
                && bootstrap.valid(provider)
                && admitted.is_none_or(|sha| sha == bootstrap.runtime_sha256)
        }
    };
    if !pinned
        || release.provider != provider
        || row["release_id"] != release.release_id.as_str()
        || row["artifact_id"] != release.artifact_id.as_str()
        || row["architecture"] != release.architecture.as_str()
    {
        return None;
    }
    Some(release)
}

/// The runtime a base starts with: its fresh-boot pin, else (home-directory
/// bases) the manifest's admission receipt.
fn base_runtime_sha256(release: &ManagedBaseRelease) -> Option<String> {
    match &release.initial_runtime_bootstrap {
        Some(bootstrap) => Some(bootstrap.runtime_sha256.clone()),
        None => release
            .manifest
            .command_admission
            .as_ref()
            .map(|c| c.runtime_sha256.clone()),
    }
}

impl UserImageControl {
    pub fn from_pool(pool: PgPool) -> Self {
        Self {
            pool,
            last_schedule: std::sync::atomic::AtomicI64::new(0),
            ready: OnceLock::new(),
            backends: OnceLock::new(),
            staging_compute: OnceLock::new(),
            repository_source: OnceLock::new(),
        }
    }
    /// Install the producer of repository snapshots for image builds.
    pub fn install_repository_source(
        &self,
        source: Arc<dyn super::repositories::RepositorySource>,
    ) -> Result<(), ApiError> {
        self.repository_source
            .set(source)
            .map_err(|_| ApiError::conflict("user_image_repository_source_already_configured"))
    }
    /// Builds for this pin's owner on its provider skip the billing check, like
    /// computer creation does under `allow_staging_compute`.
    pub(crate) fn allow_staging_compute(
        &self,
        pin: Arc<crate::managed_bases::candidate::StagingBasePin>,
    ) {
        if pin.allow_staging_compute {
            let _ = self.staging_compute.set(pin);
        }
    }
    fn staging_compute(&self, owner: &str, provider: &str, now: i64) -> bool {
        self.staging_compute
            .get()
            .is_some_and(|pin| pin.applies(owner, provider) && pin.expires_at > now)
    }
    pub fn install(
        &self,
        backends: BTreeMap<ProviderId, Arc<dyn UserImageBackend>>,
    ) -> Result<(), ApiError> {
        if backends.keys().any(|p| !PROVIDERS.contains(p)) {
            return Err(ApiError::conflict("user_image_provider_not_supported"));
        }
        self.backends
            .set(backends)
            .map_err(|_| ApiError::conflict("user_image_builder_already_configured"))
    }
    pub fn configured(&self) -> bool {
        self.backends.get().is_some_and(|b| !b.is_empty())
    }
    fn backend(&self, provider: &str) -> Option<&Arc<dyn UserImageBackend>> {
        let provider = super::provider_id(provider)?;
        self.backends.get()?.get(&provider)
    }
    pub async fn available(&self) -> Result<bool, ApiError> {
        if let Some(ready) = self.ready.get() {
            return Ok(*ready);
        }
        let mut tx = self.pool.begin().await?;
        let ready = schema_ready_tx(&mut tx).await?;
        tx.commit().await?;
        // Only a present schema is cached; a later migration is picked up.
        if ready {
            let _ = self.ready.set(true);
        }
        Ok(ready)
    }

    /// One bounded unit of work: advance a running build, else start one.
    pub async fn work_once(&self, now: i64) -> Result<bool, ApiError> {
        if !self.available().await? || !self.configured() {
            return Ok(false);
        }
        if self.step_one(now).await? || self.start_one(now).await? || self.retire_one(now).await? {
            return Ok(true);
        }
        use std::sync::atomic::Ordering;
        let last = self.last_schedule.load(Ordering::Acquire);
        if now - last < super::schedule::SCHEDULE_INTERVAL_MS
            || self
                .last_schedule
                .compare_exchange(last, now, Ordering::AcqRel, Ordering::Acquire)
                .is_err()
        {
            return Ok(false);
        }
        self.schedule_one(now).await
    }
    pub(crate) fn mark_scheduled(&self, now: i64) {
        self.last_schedule
            .fetch_max(now, std::sync::atomic::Ordering::AcqRel);
    }
    pub(crate) fn pool(&self) -> &PgPool {
        &self.pool
    }

    async fn defer(
        tx: &mut Transaction<'_, Postgres>,
        id: &str,
        code: &str,
        at: i64,
        now: i64,
    ) -> Result<(), ApiError> {
        sqlx::query("UPDATE cloud_machine_images SET error_code=$2,next_attempt_at=$3,updated_at=$4 WHERE image_id=$1 AND state='queued'")
            .bind(id).bind(code).bind(at).bind(now).execute(&mut **tx).await?;
        Ok(())
    }

    /// Freeze a queued build against the current verified base and start it.
    async fn start_one(&self, now: i64) -> Result<bool, ApiError> {
        let mut tx = self.pool.begin().await?;
        let row: Option<Value> = sqlx::query_scalar("SELECT to_jsonb(q) FROM cloud_machine_images q WHERE q.state='queued' AND q.next_attempt_at<=$1 AND NOT EXISTS(SELECT 1 FROM cloud_machine_images a WHERE a.owner_id=q.owner_id AND a.state IN('building','cleaning','retiring')) ORDER BY q.next_attempt_at,q.image_id FOR UPDATE SKIP LOCKED LIMIT 1")
            .bind(now).fetch_optional(&mut *tx).await?;
        let Some(row) = row else {
            tx.commit().await?;
            return Ok(false);
        };
        let field = |name: &str| {
            row[name]
                .as_str()
                .map(str::to_owned)
                .ok_or_else(|| ApiError::unavailable("user_image_record_invalid"))
        };
        let (id, owner, provider_name) =
            (field("image_id")?, field("owner_id")?, field("provider")?);
        let reason = field("reason")?;
        let provider = super::provider_id(&provider_name)
            .ok_or_else(|| ApiError::unavailable("user_image_record_invalid"))?;
        let latest: Option<(i64, Value)> = sqlx::query_as("SELECT revision,recipe FROM cloud_machine_versions WHERE owner_id=$1 ORDER BY revision DESC LIMIT 1")
            .bind(&owner).fetch_optional(&mut *tx).await?;
        let recipe = latest
            .as_ref()
            .and_then(|(_, r)| serde_json::from_value::<MachineRecipe>(r.clone()).ok());
        let (Some((revision, _)), Some(recipe)) = (latest, recipe) else {
            sqlx::query("UPDATE cloud_machine_images SET state='superseded',updated_at=$2 WHERE image_id=$1")
                .bind(&id).bind(now).execute(&mut *tx).await?;
            tx.commit().await?;
            return Ok(true);
        };
        let repositories = super::has_repositories_tx(&mut tx, &owner).await?;
        // Without a setup script an account with repositories still gets an
        // image that carries them.
        let script = image_script(&recipe, repositories).map(str::to_owned);
        let (Some(script), Some(digest)) = (script, image_digest_for(&recipe, repositories)) else {
            sqlx::query("UPDATE cloud_machine_images SET state='superseded',updated_at=$2 WHERE image_id=$1")
                .bind(&id).bind(now).execute(&mut *tx).await?;
            tx.commit().await?;
            return Ok(true);
        };
        // The account stopped using this provider since the build was queued.
        if !used_providers_tx(&mut tx, &owner, now)
            .await?
            .contains(&provider)
        {
            sqlx::query("UPDATE cloud_machine_images SET state='superseded',error_code='user_image_provider_unused',updated_at=$2 WHERE image_id=$1")
                .bind(&id).bind(now).execute(&mut *tx).await?;
            tx.commit().await?;
            return Ok(true);
        }
        let Some(backend) = self.backend(&provider_name).cloned() else {
            // This deployment has no builder (credentials) for the provider:
            // drop the request rather than keep a build queued forever.
            sqlx::query("UPDATE cloud_machine_images SET state='superseded',error_code='user_image_provider_unavailable',updated_at=$2 WHERE image_id=$1")
                .bind(&id).bind(now).execute(&mut *tx).await?;
            tx.commit().await?;
            return Ok(true);
        };
        if self.staging_compute(&owner, &provider_name, now) {
        } else if let Err(error) =
            crate::billing::require_entitled_capacity(&mut tx, &owner, now).await
        {
            Self::defer(&mut tx, &id, error.code, now + RETRY_MS, now).await?;
            tx.commit().await?;
            return Ok(true);
        }
        let bases: Vec<Value> = sqlx::query_scalar("SELECT to_jsonb(b) FROM cloud_managed_bases b WHERE provider=$1 AND state='verified' AND runtime_manifest IS NOT NULL ORDER BY created_at DESC,release_id DESC LIMIT 8")
            .bind(&provider_name).fetch_all(&mut *tx).await?;
        // The repository set is frozen with the plan; later edits rebuild.
        let account_repositories =
            super::repositories::account_repositories_tx(&mut tx, &owner).await?;
        let Some(base) = bases.iter().find_map(|row| base_from_row(row, provider)) else {
            Self::defer(
                &mut tx,
                &id,
                "user_image_managed_base_unavailable",
                now + RETRY_MS,
                now,
            )
            .await?;
            tx.commit().await?;
            return Ok(true);
        };
        tx.commit().await?;
        // Provider read outside any lock.
        let version = match tokio::time::timeout(
            std::time::Duration::from_secs(30),
            backend.base_version(provider, &base.artifact_id),
        )
        .await
        {
            Ok(Ok(Some(version))) => version,
            Ok(Ok(None)) => {
                let mut tx = self.pool.begin().await?;
                Self::defer(
                    &mut tx,
                    &id,
                    "user_image_managed_base_invalid",
                    now + RETRY_MS,
                    now,
                )
                .await?;
                tx.commit().await?;
                return Ok(true);
            }
            _ => {
                let mut tx = self.pool.begin().await?;
                Self::defer(
                    &mut tx,
                    &id,
                    "user_image_provider_unavailable",
                    now + 30_000,
                    now,
                )
                .await?;
                tx.commit().await?;
                return Ok(true);
            }
        };
        let bootstrap = base.initial_runtime_bootstrap.clone();
        let runtime = base_runtime_sha256(&base)
            .ok_or_else(|| ApiError::unavailable("user_image_managed_base_invalid"))?;
        let identity = UserImageIdentity {
            version: 1,
            owner_id: owner.clone(),
            provider,
            architecture: base.architecture.clone(),
            base_release_id: base.release_id.clone(),
            base_artifact_id: base.artifact_id.clone(),
            base_artifact_version: version,
            base_runtime_sha256: runtime,
            recipe_digest: digest.clone(),
            repositories_digest: super::repositories::set_digest(&account_repositories),
        };
        let (planned_repositories, skipped_repositories) =
            super::repositories::select(&owner, &account_repositories);
        let plan = BuildPlan {
            version: 1,
            image_id: id.clone(),
            identity,
            setup_script: script,
            setup_timeout_seconds: recipe.setup_timeout_seconds,
            initial_runtime_bootstrap: bootstrap,
            repositories: planned_repositories,
            skipped_repositories,
        };
        plan.validate()?;
        let key = plan.identity.key()?;
        let mut tx = self.pool.begin().await?;
        let still: Option<(String, i64)> = sqlx::query_as(
            "SELECT state,recipe_revision FROM cloud_machine_images WHERE image_id=$1 FOR UPDATE",
        )
        .bind(&id)
        .fetch_optional(&mut *tx)
        .await?;
        let current: Option<i64> = sqlx::query_scalar(
            "SELECT max(revision) FROM cloud_machine_versions WHERE owner_id=$1",
        )
        .bind(&owner)
        .fetch_one(&mut *tx)
        .await?;
        if still.as_ref().is_none_or(|(state, _)| state != "queued") || current != Some(revision) {
            // Replaced or edited meanwhile; the next tick freezes the newest.
            tx.rollback().await?;
            return Ok(true);
        }
        let duplicate: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM cloud_machine_images WHERE owner_id=$1 AND identity_key=$2 AND state IN('ready','building'))")
            .bind(&owner).bind(&key).fetch_one(&mut *tx).await?;
        if duplicate && !matches!(reason.as_str(), "manual" | "refresh") {
            sqlx::query("UPDATE cloud_machine_images SET state='superseded',identity_key=$2,updated_at=$3 WHERE image_id=$1")
                .bind(&id).bind(&key).bind(now).execute(&mut *tx).await?;
            tx.commit().await?;
            return Ok(true);
        }
        let started = sqlx::query("UPDATE cloud_machine_images SET state='building',phase='allocate',recipe_revision=$2,recipe_digest=$3,architecture=$4,base_release_id=$5,base_artifact_id=$6,base_artifact_version=$7,base_runtime_sha256=$8,identity_key=$9,plan=$10,resources='{}'::jsonb,error_code=NULL,log_excerpt=NULL,started_at=$11,next_attempt_at=$11,lease_id=NULL,lease_expires_at=NULL,revision=revision+1,updated_at=$11 WHERE image_id=$1 AND state='queued'")
            .bind(&id).bind(revision).bind(&digest).bind(&plan.identity.architecture).bind(&plan.identity.base_release_id)
            .bind(&plan.identity.base_artifact_id).bind(&plan.identity.base_artifact_version).bind(&plan.identity.base_runtime_sha256)
            .bind(&key).bind(json!(plan)).bind(now).execute(&mut *tx).await;
        if started.is_ok() && repositories_ready_tx(&mut tx).await? {
            sqlx::query("UPDATE cloud_machine_images SET repositories_digest=$2,repositories=NULL WHERE image_id=$1")
                .bind(&id)
                .bind(&plan.identity.repositories_digest)
                .execute(&mut *tx)
                .await?;
        }
        match started {
            Ok(_) => {}
            Err(error)
                if error.as_database_error().and_then(|e| e.constraint())
                    == Some("cloud_machine_images_one_active") =>
            {
                tx.rollback().await?;
                return Ok(false);
            }
            Err(error) => return Err(error.into()),
        }
        tx.commit().await?;
        Ok(true)
    }

    async fn step_one(&self, now: i64) -> Result<bool, ApiError> {
        let started = std::time::Instant::now();
        let elapsed =
            |base: i64| base + i64::try_from(started.elapsed().as_millis()).unwrap_or(60_000);
        let lease = uuid::Uuid::new_v4().to_string();
        let row: Option<Value> = sqlx::query_scalar("WITH chosen AS(SELECT image_id FROM cloud_machine_images WHERE state IN('building','cleaning','retiring') AND next_attempt_at<=$1 AND (lease_id IS NULL OR lease_expires_at<=$1) ORDER BY next_attempt_at,image_id FOR UPDATE SKIP LOCKED LIMIT 1) UPDATE cloud_machine_images i SET lease_id=$2,lease_expires_at=$1+$3,revision=revision+1 FROM chosen c WHERE i.image_id=c.image_id RETURNING to_jsonb(i)")
            .bind(now).bind(&lease).bind(LEASE_MS).fetch_optional(&self.pool).await?;
        let Some(row) = row else { return Ok(false) };
        let invalid = || ApiError::unavailable("user_image_record_invalid");
        let id = row["image_id"].as_str().ok_or_else(invalid)?.to_owned();
        let state = row["state"].as_str().ok_or_else(invalid)?.to_owned();
        let plan: BuildPlan = serde_json::from_value(row["plan"].clone()).map_err(|_| invalid())?;
        plan.validate()?;
        if plan.image_id != id {
            return Err(invalid());
        }
        let release = |code: &'static str, at: i64| {
            let pool = self.pool.clone();
            let id = id.clone();
            let lease = lease.clone();
            async move {
                sqlx::query("UPDATE cloud_machine_images SET lease_id=NULL,lease_expires_at=NULL,next_attempt_at=$3,error_code=CASE WHEN state='building' THEN $4 ELSE error_code END,updated_at=$5 WHERE image_id=$1 AND lease_id=$2")
                    .bind(&id).bind(&lease).bind(at).bind(code).bind(now).execute(&pool).await?;
                Ok::<_, ApiError>(true)
            }
        };
        let Some(backend) = self.backend(plan.identity.provider.as_str()).cloned() else {
            return release("user_image_provider_unavailable", now + RETRY_MS).await;
        };
        let mut phase = row["phase"].as_str().ok_or_else(invalid)?.to_owned();
        let mut failure: Option<&'static str> = None;
        if state == "building" && phase != "publish" {
            let deadline = row["started_at"]
                .as_i64()
                .unwrap_or(now)
                .saturating_add(i64::from(plan.setup_timeout_seconds) * 1000 + OVERHEAD_MS);
            if now >= deadline {
                failure = Some("user_image_build_deadline");
            } else {
                // A build allocates billable machines; a lapsed entitlement or budget
                // withdrawal stops it
                // and cleanup still deletes whatever it already created.
                let capacity = if self.staging_compute(
                    &plan.identity.owner_id,
                    plan.identity.provider.as_str(),
                    now,
                ) {
                    Ok(())
                } else {
                    let mut tx = self.pool.begin().await?;
                    let capacity =
                        crate::billing::require_entitled_capacity(&mut tx, &plan.owner(), now)
                            .await;
                    tx.commit().await?;
                    capacity
                };
                if let Err(error) = capacity {
                    failure = Some(error.code);
                }
            }
        }
        if let Some(code) = failure {
            phase = "cleanup".into();
            sqlx::query("UPDATE cloud_machine_images SET state='cleaning',phase='cleanup',error_code=$3 WHERE image_id=$1 AND lease_id=$2")
                .bind(&id).bind(&lease).bind(code).execute(&self.pool).await?;
        }
        let mut resources = row["resources"].clone();
        if !resources.is_object() {
            return Err(invalid());
        }
        if !resources["effects"].is_object() {
            resources["effects"] = json!({});
        }
        let requested = resources["effects"][&phase]["requested"] == true;
        resources["effects"][&phase] = json!({"requested":true});
        let guarded: bool = sqlx::query_scalar("UPDATE cloud_machine_images SET resources=$3 WHERE image_id=$1 AND lease_id=$2 AND lease_expires_at>$4 RETURNING true")
            .bind(&id).bind(&lease).bind(&resources).bind(elapsed(now)).fetch_optional(&self.pool).await?.unwrap_or(false);
        if !guarded {
            return Ok(true);
        }
        let build = Build {
            image_id: id.clone(),
            owner_id: plan.owner(),
            plan: plan.clone(),
            phase: phase.clone(),
            resources: resources.clone(),
            artifact_id: row["artifact_id"].as_str().map(str::to_owned),
        };
        let mode = if requested {
            StepMode::Reconcile
        } else {
            StepMode::Begin
        };
        // The repository phase is the same for every backend: it only needs
        // the running builder. Its record is written with the phase advance.
        let mut baked: Option<super::repositories::ImageRepositories> = None;
        let outcome = if state == "building" && phase == "repositories" {
            tokio::time::timeout(
                std::time::Duration::from_secs(90),
                self.repositories_step(&backend, &build),
            )
            .await
            .map(|result| {
                result.map(|step| match step {
                    super::repositories::RepoStep::Pending => {
                        Step::Pending(build.resources["provider"].clone())
                    }
                    super::repositories::RepoStep::Done(record) => {
                        baked = Some(record);
                        Step::Advance {
                            phase: "sanitize".into(),
                            resources: build.resources["provider"].clone(),
                        }
                    }
                })
            })
        } else {
            tokio::time::timeout(
                std::time::Duration::from_secs(90),
                backend.step(&build, mode),
            )
            .await
        };
        // A backend that knows nothing of repositories advances setup straight
        // to sanitize; the repository phase always runs in between.
        let outcome = match outcome {
            Ok(Ok(Step::Advance {
                phase: next,
                resources,
            })) if phase == "setup" && next == "sanitize" => Ok(Ok(Step::Advance {
                phase: "repositories".into(),
                resources,
            })),
            other => other,
        };
        let finished = elapsed(now);
        let outcome = match outcome {
            Ok(Ok(outcome)) => outcome,
            Ok(Err(error)) => {
                tracing::warn!(code = error.code, image = %id, phase = %phase, "User image step deferred");
                return release("user_image_effect_outcome_uncertain", finished + 5_000).await;
            }
            Err(_) => {
                return release("user_image_effect_outcome_uncertain", finished + 5_000).await;
            }
        };
        let receipt = match &outcome {
            Step::Pending(v) => v,
            Step::Advance { resources, .. }
            | Step::Ready { resources, .. }
            | Step::Failed { resources, .. } => resources,
        };
        validate_resources(receipt)?;
        let mut tx = self.pool.begin().await?;
        if phase == "publish" && matches!(outcome, Step::Ready { .. }) {
            // Same registry lock admission takes: a base retired meanwhile
            // cannot gain a new image.
            let base: Option<Value> = sqlx::query_scalar(
                "SELECT to_jsonb(b) FROM zuse_rust_managed_base_admission_lock($1,$2) b",
            )
            .bind(plan.identity.provider.as_str())
            .bind(&plan.identity.base_release_id)
            .fetch_optional(&mut *tx)
            .await?;
            if base.as_ref().is_none_or(|b| {
                b["state"] != "verified"
                    || b["artifact_id"] != plan.identity.base_artifact_id.as_str()
            }) {
                sqlx::query("UPDATE cloud_machine_images SET state='cleaning',phase='cleanup',error_code='user_image_managed_base_retired',lease_id=NULL,lease_expires_at=NULL,next_attempt_at=$3,updated_at=$3 WHERE image_id=$1 AND lease_id=$2")
                    .bind(&id).bind(&lease).bind(finished).execute(&mut *tx).await?;
                tx.commit().await?;
                return Ok(true);
            }
        }
        let locked: Option<Value> = sqlx::query_scalar("SELECT to_jsonb(i) FROM cloud_machine_images i WHERE image_id=$1 AND lease_id=$2 AND lease_expires_at>$3 FOR UPDATE")
            .bind(&id).bind(&lease).bind(finished).fetch_optional(&mut *tx).await?;
        let Some(locked) = locked else {
            tx.rollback().await?;
            return Ok(true);
        };
        let current_state = locked["state"].as_str().unwrap_or_default().to_owned();
        let mut merged = resources;
        let mut set_artifact: Option<(String, Option<String>)> = None;
        let mut log: Option<String> = None;
        let (next_phase, next_state, error, wait) = match outcome {
            Step::Pending(value) => {
                merged["provider"] = value;
                (
                    phase.clone(),
                    current_state.clone(),
                    None,
                    if phase == "setup" { 10_000 } else { 2_000 },
                )
            }
            Step::Advance {
                phase: next,
                resources: value,
            } => {
                if super::next_phase(&phase) != Some(next.as_str()) {
                    return Err(ApiError::unavailable("user_image_phase_invalid"));
                }
                match phase.as_str() {
                    "cleanup" => {
                        if value["builderAbsent"] != true
                            || value["verifierAbsent"] != true
                            || value["unpublishedArtifactAbsent"] != true
                        {
                            return Err(ApiError::conflict("user_image_cleanup_not_verified"));
                        }
                    }
                    "retire" if value["artifactAbsent"] != true => {
                        return Err(ApiError::conflict("user_image_retirement_not_verified"));
                    }
                    _ => {}
                }
                merged["provider"] = value;
                let state = match next.as_str() {
                    "complete" => "failed".to_owned(),
                    "retired" => "retired".to_owned(),
                    _ => current_state.clone(),
                };
                (next, state, None, 0)
            }
            Step::Failed {
                code,
                log: output,
                resources: value,
            } => {
                merged["provider"] = value;
                log = output.map(|raw| log_excerpt(&raw));
                if current_state == "building" {
                    ("cleanup".to_owned(), "cleaning".to_owned(), Some(code), 0)
                } else {
                    // Cleanup and retirement only retry; they never fail over.
                    (phase.clone(), current_state.clone(), None, 30_000)
                }
            }
            Step::Ready {
                artifact_id,
                artifact_version,
                resources: value,
            } => {
                if phase != "publish"
                    || current_state != "building"
                    || !publication_valid(&plan, &value, &artifact_id)
                {
                    return Err(ApiError::conflict("user_image_publication_invalid"));
                }
                merged["provider"] = value;
                set_artifact = Some((artifact_id, artifact_version));
                ("complete".to_owned(), "ready".to_owned(), None, 0)
            }
        };
        if let Some(record) = baked.filter(|_| next_phase == "sanitize")
            && repositories_ready_tx(&mut tx).await?
        {
            sqlx::query("UPDATE cloud_machine_images SET repositories=$2 WHERE image_id=$1")
                .bind(&id)
                .bind(json!(record))
                .execute(&mut *tx)
                .await?;
        }
        if let Some((artifact, version)) = set_artifact {
            sqlx::query("UPDATE cloud_machine_images SET artifact_id=$2,artifact_version=$3,built_at=$4 WHERE image_id=$1")
                .bind(&id).bind(artifact).bind(version).bind(finished).execute(&mut *tx).await?;
        }
        sqlx::query("UPDATE cloud_machine_images SET phase=$3,state=$4,resources=$5,error_code=CASE WHEN $4='ready' THEN NULL ELSE coalesce($6,error_code) END,log_excerpt=coalesce($7,log_excerpt),retired_at=CASE WHEN $4='retired' THEN $8 ELSE retired_at END,next_attempt_at=$9,lease_id=NULL,lease_expires_at=NULL,updated_at=$8 WHERE image_id=$1 AND lease_id=$2")
            .bind(&id).bind(&lease).bind(&next_phase).bind(&next_state).bind(&merged).bind(error).bind(log)
            .bind(finished).bind(finished + wait).execute(&mut *tx).await?;
        if next_state == "failed" && locked["error_code"] == SETUP_NETWORK {
            retry_after_network_failure_tx(&mut tx, &locked, finished).await?;
        }
        tx.commit().await?;
        if next_state == "ready" {
            tracing::info!(image = %id, "User image published");
        }
        Ok(true)
    }
}

/// A published image leaves no builder or verifier behind. On a home-directory
/// base (Prized) the paused builder is the image itself, so it may remain only
/// as the published artifact.
pub(crate) fn publication_valid(plan: &BuildPlan, value: &Value, artifact_id: &str) -> bool {
    let builder_gone = value["builderAbsent"] == true
        || (home_base(plan.identity.provider) && value["builderId"] == artifact_id);
    builder_gone
        && value["verifierAbsent"] == true
        && !artifact_id.is_empty()
        && artifact_id != plan.identity.base_artifact_id
        && value["artifactId"] == artifact_id
}

/// Whether the repository columns (migration 0041) exist yet.
pub(crate) async fn repositories_ready_tx(
    tx: &mut Transaction<'_, Postgres>,
) -> Result<bool, ApiError> {
    Ok(sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM information_schema.columns WHERE table_schema=current_schema() AND table_name='cloud_machine_images' AND column_name='repositories')").fetch_one(&mut **tx).await?)
}

impl UserImageControl {
    async fn repositories_step(
        &self,
        backend: &Arc<dyn UserImageBackend>,
        build: &Build,
    ) -> Result<super::repositories::RepoStep, ApiError> {
        let plan = &build.plan;
        let source = self.repository_source.get().map(|s| s.as_ref());
        let guest = backend.builder_guest(build);
        match guest {
            Some(guest) => super::repositories::step(guest.as_ref(), source, build).await,
            None => {
                // This provider cannot bake repositories: record why and go on.
                let mut skipped = plan.skipped_repositories.clone();
                skipped.extend(plan.repositories.iter().map(|r| {
                    super::repositories::SkippedRepository {
                        project_id: r.project_id.clone(),
                        repository_identity: r.repository_identity.clone(),
                        reason: "provider_unsupported".into(),
                    }
                }));
                Ok(super::repositories::RepoStep::Done(
                    super::repositories::ImageRepositories {
                        version: 1,
                        baked: vec![],
                        skipped,
                    },
                ))
            }
        }
    }
}

impl BuildPlan {
    pub fn owner(&self) -> String {
        self.identity.owner_id.clone()
    }
}

impl crate::runtime::RuntimeControl {
    /// Background tick beside project preparation: never blocks lifecycle work.
    pub fn dispatch_user_images(self: &Arc<Self>, now: i64) {
        use std::sync::atomic::Ordering;
        if !self.user_image_control.configured()
            || self
                .user_image_inflight
                .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                .is_err()
        {
            return;
        }
        let runtime = self.clone();
        tokio::spawn(async move {
            struct Reset(Arc<crate::runtime::RuntimeControl>);
            impl Drop for Reset {
                fn drop(&mut self) {
                    self.0.user_image_inflight.store(false, Ordering::Release);
                }
            }
            let _reset = Reset(runtime.clone());
            match runtime.user_image_control.work_once(now).await {
                Ok(true) => crate::events::hint::send(),
                Err(error) => tracing::warn!(code = error.code, "User image build deferred"),
                _ => {}
            }
        });
    }
    /// Builders are on for each provider the worker has credentials for
    /// (Boxd, Prized), unless `ZUSE_CLOUD_USER_IMAGES=0`. Accounts on other
    /// providers use the managed base.
    pub async fn configure_user_images_from_env(&self) -> Result<bool, ApiError> {
        if std::env::var("ZUSE_CLOUD_USER_IMAGES").as_deref() == Ok("0")
            || !self.user_image_control.available().await?
        {
            return Ok(false);
        }
        let mut backends: BTreeMap<ProviderId, Arc<dyn UserImageBackend>> = BTreeMap::new();
        let invalid = || ApiError::unavailable("user_image_provider_invalid");
        // Each builder takes its provider's managed connection when it is set.
        let managed = |manifest| match ProviderConfig::managed(manifest) {
            Ok(config) => Ok(Some(config)),
            Err(ConfigError::Missing(_)) => Ok(None),
            Err(ConfigError::Empty(_) | ConfigError::Unknown) => Err(invalid()),
        };
        if let Some(config) = managed(&crate::providers::boxd::MANIFEST)? {
            let provider = Boxd::from_config(&config).map_err(|_| invalid())?;
            backends.insert(
                ProviderId::Boxd,
                Arc::new(super::boxd::BoxdUserImages::new(Arc::new(provider))),
            );
        }
        if let Some(config) = managed(&crate::providers::boat::MANIFEST)? {
            let provider =
                crate::providers::boat::Boat::from_config(&config).map_err(|_| invalid())?;
            backends.insert(
                ProviderId::Boat,
                Arc::new(super::boat::BoatUserImages::new(Arc::new(provider))),
            );
        }
        if let Some(config) = managed(&crate::providers::prized::MANIFEST)? {
            let provider = Prized::from_config(&config).map_err(|_| invalid())?;
            backends.insert(
                ProviderId::Prized,
                Arc::new(super::prized::PrizedUserImages::new(Arc::new(provider))),
            );
        }
        if backends.is_empty() {
            return Ok(false);
        }
        self.configure_user_images(backends)?;
        if let Some(pin) = &self.staging_candidate {
            self.user_image_control.allow_staging_compute(pin.clone());
        }
        Ok(true)
    }
    /// Bake the account's repositories into its user image, unless
    /// `ZUSE_CLOUD_USER_IMAGE_REPOSITORIES=0`. Public repositories are fetched
    /// anonymously; private ones with a token the API mints per repository.
    pub fn configure_user_image_repositories(self: &Arc<Self>) -> Result<bool, ApiError> {
        if std::env::var("ZUSE_CLOUD_USER_IMAGE_REPOSITORIES").as_deref() == Ok("0")
            || !self.user_image_control.configured()
        {
            return Ok(false);
        }
        let credentials: Arc<dyn super::repository_source::RepositoryCredentials> = Arc::new(
            crate::runtime::user_image_sources::WorkerImageAuthority::new(Arc::downgrade(self))?,
        );
        self.user_image_control.install_repository_source(Arc::new(
            super::repository_source::GitRepositorySource::new(Some(credentials)),
        ))?;
        Ok(true)
    }
    pub async fn work_user_images_once(&self, now: i64) -> Result<bool, ApiError> {
        self.user_image_control.work_once(now).await
    }
    /// Install the provider builders this deployment has credentials for.
    pub fn configure_user_images(
        &self,
        backends: BTreeMap<ProviderId, Arc<dyn UserImageBackend>>,
    ) -> Result<(), ApiError> {
        self.user_image_control.install(backends)
    }
}
