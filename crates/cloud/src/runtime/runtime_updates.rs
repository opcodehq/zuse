//! Moving a computer to a newer guest runtime in place
//! (`internal-docs/cloud-runtime-updates.md`).
//!
//! ```text
//! runtime ── GET  …/runtime/update ─────────────▶ offer: target release + presigned URL
//! runtime ── POST …/runtime/update/attestation ─▶ committed: pin runtimeRelease and
//!                                                 replace stored capabilities
//!                                                 rolled-back/failed: count a failure
//! admission: message needs a missing capability ─▶ urgency now + RUNTIME_UPDATING,
//!                                                 or RUNTIME_UPDATE_UNAVAILABLE
//!            (client sent queueWhileWaiting)    ─▶ queued with that code instead;
//!                                                 a commit drains the queue at once
//! app ────── GET  …/runtime-update ─────────────▶ UpdateStatus
//! ```
//! The registry is operator-written (`crate::runtime_releases`); this module
//! only reads it and keeps the per-computer offer in `zuse_rust_runtime_updates`.
mod launcher;
use super::*;
use crate::runtime_releases::{self as registry, Channel, Release, Version};
use sqlx::PgConnection;
use zuse_protocol::cloud_runtime_updates as wire;

/// After this many failed attempts a release is not offered to that computer.
const MAX_FAILURES: i32 = 2;
/// No-progress deadline, including time asleep. Verified byte/phase progress
/// extends it; refreshing a URL or waking does not.
pub const IN_FLIGHT_DEADLINE_MS: i64 = 30 * 60_000;
/// A CLI bundle offer the computer never started downloading. A computer
/// downloads a bundle the moment it receives the offer and reports its first
/// bytes at once, so an offer with no bytes after this was never received
/// (its answer was lost, or the check timed out on the computer): it ends
/// here, and the next check offers it again under a new attempt, instead of
/// sitting "in flight" for the whole [`IN_FLIGHT_DEADLINE_MS`]. A runtime
/// offer may wait for an idle computer before downloading, so it keeps the
/// longer deadline.
pub const HARNESS_UNACKNOWLEDGED_MS: i64 = 3 * 60_000;
/// How often the worker applies `IN_FLIGHT_DEADLINE_MS` and
/// `HARNESS_UNACKNOWLEDGED_MS`.
pub const EXPIRY_SWEEP_MS: i64 = 60_000;
pub const TIMED_OUT: &str = "runtime_update_timed_out";
/// Status code when a newer runtime exists that the computer's base image
/// cannot cold-launch: recreating onto the current base is the update.
pub const REQUIRES_RECREATION: &str = "runtime_update_requires_recreation";

/// The attempt's error code when the server rolled its update back after a
/// launch that proved the image cannot run it (`launch_repair`).
pub const LAUNCH_ROLLED_BACK: &str = "runtime_update_launch_rolled_back";

/// Longest an update check waits for the computer's row lock. Well inside
/// the server's whole budget for a check
/// ([`wire::CHECK_SERVER_BUDGET_MS`]).
pub(super) const OFFER_LOCK_WAIT: std::time::Duration = std::time::Duration::from_millis(1_000);
/// The code an update check answers when it would have waited longer.
pub const CHECK_BUSY: &str = "computer_updates_busy";
/// A row-lock wait past [`OFFER_LOCK_WAIT`] reads as busy.
fn busy_on_lock_timeout(error: ApiError) -> ApiError {
    if error.code == super::ROW_LOCK_BUSY {
        ApiError::unavailable(CHECK_BUSY)
    } else {
        error
    }
}

/// Which channel this deployment follows and where artifacts are downloaded.
#[derive(Clone)]
pub struct RuntimeReleaseConfig {
    pub channel: Channel,
    pub canary_accounts: std::collections::BTreeSet<String>,
    pub links: Option<Arc<crate::objects::ArtifactLinks>>,
}
impl Default for RuntimeReleaseConfig {
    fn default() -> Self {
        Self {
            channel: Channel::Stable,
            canary_accounts: Default::default(),
            links: None,
        }
    }
}
impl RuntimeReleaseConfig {
    fn channel_for(&self, account: Option<&str>) -> Channel {
        if self.channel == Channel::Stable
            && account.is_some_and(|a| self.canary_accounts.contains(a))
        {
            Channel::Canary
        } else {
            self.channel
        }
    }
    pub fn from_env() -> anyhow::Result<Self> {
        Ok(Self {
            channel: Channel::from_env()?,
            canary_accounts: std::env::var("ZUSE_CLOUD_RUNTIME_CANARY_ACCOUNTS")
                .unwrap_or_default()
                .split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect(),
            links: crate::objects::ArtifactLinks::from_env()?.map(Arc::new),
        })
    }
}

struct Target {
    release: Release,
    failures: i32,
    error_code: Option<String>,
}
impl Target {
    fn exhausted(&self) -> bool {
        self.failures >= MAX_FAILURES
    }
}

/// The offer the server last made this computer.
struct Offer {
    update_id: String,
    target_sha256: String,
    urgency: String,
    state: String,
    error_code: Option<String>,
}
/// A report names the computer's current update attempt. Moving a
/// provisional pin back to the serving runtime needs only that: even after
/// an anonymous report closed the attempt, the named report from the
/// restored runtime still repairs the pin, while a stale report for an older
/// attempt (another id) and an anonymous one never touch it.
fn names_current_attempt(current: Option<&str>, reported: Option<&str>) -> bool {
    matches!((current, reported), (Some(current), Some(reported)) if current == reported)
}
async fn offer(conn: &mut PgConnection, id: &str, lock: bool) -> Result<Option<Offer>, ApiError> {
    let statement = if lock {
        "SELECT update_id,target_sha256,urgency,state,error_code FROM zuse_rust_runtime_updates WHERE workspace_id=$1 FOR UPDATE"
    } else {
        "SELECT update_id,target_sha256,urgency,state,error_code FROM zuse_rust_runtime_updates WHERE workspace_id=$1"
    };
    let row: Option<(String, String, String, String, Option<String>)> = sqlx::query_as(statement)
        .bind(id)
        .fetch_optional(conn)
        .await?;
    Ok(row.map(
        |(update_id, target_sha256, urgency, state, error_code)| Offer {
            update_id,
            target_sha256,
            urgency,
            state,
            error_code,
        },
    ))
}
fn in_flight(offer: &Offer, sha: &str) -> bool {
    offer.target_sha256 == sha && matches!(offer.state.as_str(), "pending" | "downloading")
}

/// The runtime this computer serves: its last committed update, else the
/// base's pinned runtime.
fn current_sha(config: &Value) -> Option<&str> {
    // A provisional pin (installed, not yet committed) already guides the
    // image checks of a retained start, but offers and status still judge
    // the computer by the runtime that last committed.
    let release = &config["runtimeRelease"];
    let field = if release["provisional"] == true {
        "previousSha256"
    } else {
        "sha256"
    };
    release[field]
        .as_str()
        .or_else(|| config["initialRuntimeBootstrap"]["runtimeSha256"].as_str())
        .filter(|s| registry::sha256_valid(s))
}

/// A fresh machine (allocation, restore, recreation, unarchive) boots the
/// base image's runtime; only a retained resume keeps an updated one. Drop
/// the pin so target selection judges the computer by its base runtime and
/// offers the update again.
pub(super) fn fresh_machine(config: &mut Value) {
    if let Some(config) = config.as_object_mut() {
        config.remove("runtimeRelease");
        config.remove("rustVerifiedRuntimeGate");
        for field in [
            "rustRuntimeGateRetryAfter",
            "rustRuntimeGateBootVerified",
            "rustRuntimeGateNeedsRecreation",
            "rustRuntimeGateAttempts",
            "rustRuntimeGateInstallerVersion",
            "rustRuntimeGateStatus",
            "rustRuntimeGateError",
        ] {
            config.remove(field);
        }
    }
}

fn short_code(code: &str) -> bool {
    !code.is_empty()
        && code.len() <= 64
        && code
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"_-".contains(&b))
}

/// Base manifest field (`runtime_manifest.manifest.<field>`) a base sets
/// once its harness gate accepts a runtime installed by a verified in-place
/// update. Bases without it require the runtime's `--version` to equal the
/// version its harness release was built for.
pub(crate) const HARNESS_COMPATIBILITY_FIELD: &str = "rustHarnessRuntimeCompatibilityVersion";

/// Which runtimes a computer's base image can cold-launch.
///
/// Every launch goes through the image's harness gate. Until the worker
/// confirms an upgrade on this machine the legacy gate refuses any runtime
/// whose `--version` differs from the harness release's `runtimeVersion`.
/// An in-place swap re-execs without that gate, so a computer updated to
/// another version keeps working until its first cold launch (a sleep
/// without memory, a reboot), which then fails every time. The harness
/// release is built for the base's own runtime (a fresh machine passes the
/// gate), so the base runtime's registered version is that `runtimeVersion`.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum HarnessGate {
    /// No managed base (nothing to judge) or a base whose gate accepts
    /// verified in-place updates.
    Any,
    /// Only this version (build metadata ignored) cold-launches.
    Version(Version),
    /// A managed base whose runtime is not in the registry: no version is
    /// known to be safe, so nothing is offered.
    Unknown,
}
impl HarnessGate {
    /// `base` is `None` without a managed base, else its compatibility field.
    pub(crate) fn of_base(base: Option<Option<&str>>, base_release: Option<&Release>) -> Self {
        let Some(compatibility) = base else {
            return Self::Any;
        };
        if compatibility
            .and_then(|v| v.parse::<i64>().ok())
            .is_some_and(|v| v >= 1)
        {
            return Self::Any;
        }
        match base_release.and_then(|r| Version::parse(&r.version)) {
            Some(version) => Self::Version(version),
            None => Self::Unknown,
        }
    }
    fn admits(&self, version: &str) -> bool {
        match self {
            Self::Any => true,
            Self::Version(base) => Version::parse(version).as_ref() == Some(base),
            Self::Unknown => false,
        }
    }
    /// The release to offer. A computer pinned to a runtime the gate refuses
    /// gets its base runtime back (the next cold launch would fail); anything
    /// else moves forward only to releases the gate admits.
    pub(crate) fn target(
        &self,
        pinned: Option<(&str, &Version, i64)>,
        base_release: Option<Release>,
        candidates: Vec<Release>,
    ) -> Option<Release> {
        if let (Self::Version(base), Some((sha, version, _)), Some(release)) =
            (self, pinned, base_release)
        {
            if version != base && release.sha256 != sha {
                return Some(release);
            }
        }
        registry::pick_target(
            pinned,
            candidates
                .into_iter()
                .filter(|r| self.admits(&r.version))
                .collect(),
        )
    }
    /// A newer release exists that this gate refuses. Swapping it in place
    /// would break the next cold launch, so only a recreation onto a newer
    /// base reaches it: the computer reports "needs recreation" instead of
    /// staying silently pinned (2026-12-10, a 0.27.10 base never learned of
    /// 0.27.19+).
    pub(crate) fn blocks_newer(
        &self,
        pinned: Option<(&str, &Version, i64)>,
        candidates: &[Release],
    ) -> bool {
        !matches!(self, Self::Any)
            && registry::pick_target(
                pinned,
                candidates
                    .iter()
                    .filter(|r| !self.admits(&r.version))
                    .cloned()
                    .collect(),
            )
            .is_some()
    }
}

/// What a computer can do about newer runtimes.
struct Resolution {
    /// The release to offer in place, if any.
    target: Option<Target>,
    /// A newer release exists that only a recreation onto a newer base can
    /// deliver ([`HarnessGate::blocks_newer`]).
    needs_recreation: bool,
    /// The release to offer once the launcher repair under way is done
    /// ([`launcher::repairing`]): nothing needs a recreation until it ends.
    after_repair: Option<Target>,
}

impl RuntimeControl {
    pub fn with_runtime_releases(mut self, config: RuntimeReleaseConfig) -> Self {
        self.runtime_releases = config;
        self
    }

    /// Newest release in this deployment's channel for the computer's
    /// architecture that is newer than what it runs now and that its base
    /// image can still cold-launch ([`HarnessGate`]). A computer pinned to a
    /// runtime its base cannot cold-launch is offered the base runtime back.
    /// Also says whether the base blocks a newer release.
    async fn runtime_resolution(
        &self,
        conn: &mut PgConnection,
        row: &Value,
        now: i64,
    ) -> Result<Resolution, ApiError> {
        let id = required(row, "workspace_id")?;
        let config = &row["request_config"];
        let base: Option<(String, Option<String>, Option<String>)> = match (
            row["provider"].as_str(),
            row["managed_release_id"].as_str(),
        ) {
            (Some(provider), Some(release)) => sqlx::query_as(&format!("SELECT architecture,runtime_manifest#>>'{{manifest,commandAdmission,runtimeSha256}}',runtime_manifest#>>'{{manifest,{HARNESS_COMPATIBILITY_FIELD}}}' FROM cloud_managed_bases WHERE provider=$1 AND release_id=$2"))
                .bind(provider)
                .bind(release)
                .fetch_optional(&mut *conn)
                .await?,
            _ => None,
        };
        let base_sha = base
            .as_ref()
            .and_then(|(_, sha, _)| sha.clone())
            .filter(|s| registry::sha256_valid(s));
        let current = current_sha(config)
            .map(str::to_owned)
            .or_else(|| base_sha.clone());
        let registered: Option<(String, String, i64)> = match &current {
            Some(sha) => sqlx::query_as(
                "SELECT version,architecture,created_at FROM zuse_rust_runtime_releases WHERE sha256=$1",
            )
            .bind(sha)
            .fetch_optional(&mut *conn)
            .await?,
            None => None,
        };
        let Some(architecture) = registered
            .as_ref()
            .map(|(_, arch, _)| arch.clone())
            .or_else(|| base.as_ref().map(|(arch, _, _)| arch.clone()))
        else {
            return Ok(Resolution {
                target: None,
                needs_recreation: false,
                after_repair: None,
            });
        };
        // The base runtime's registry row, in any state: it is what a fresh
        // machine of this base boots, so it stays installable even retired.
        let base_release: Option<Release> = match &base_sha {
            Some(sha) => sqlx::query_as::<_, registry::ReleaseRow>(&format!(
                "SELECT {} FROM zuse_rust_runtime_releases WHERE sha256=$1",
                registry::RELEASE_COLUMNS
            ))
            .bind(sha)
            .fetch_optional(&mut *conn)
            .await?
            .map(Release::from_row),
            None => None,
        };
        let gate = if launcher::confirmed(row) {
            HarnessGate::Any
        } else if row["managed_release_id"].is_string() && base.is_none() {
            HarnessGate::Unknown
        } else {
            HarnessGate::of_base(base.as_ref().map(|_| None), base_release.as_ref())
        };
        let rows: Vec<registry::ReleaseRow> = sqlx::query_as(&format!(
            "SELECT {} FROM zuse_rust_runtime_releases WHERE architecture=$1 AND state=ANY($2)",
            registry::RELEASE_COLUMNS
        ))
        .bind(&architecture)
        .bind(
            self.runtime_releases
                .channel_for(row["account_id"].as_str())
                .states(),
        )
        .fetch_all(&mut *conn)
        .await?;
        let candidates: Vec<Release> = rows
            .into_iter()
            .map(Release::from_row)
            .filter(|r| current.as_deref() != Some(r.sha256.as_str()))
            .collect();
        let version = registered
            .as_ref()
            .and_then(|(version, _, at)| Version::parse(version).map(|v| (v, *at)));
        let pinned = match (&current, &version) {
            (Some(sha), Some((version, at))) => Some((sha.as_str(), version, *at)),
            _ => None,
        };
        let needs_recreation = gate.blocks_newer(pinned, &candidates);
        let after_repair = if needs_recreation && launcher::repairing(row, now) {
            HarnessGate::Any.target(pinned, base_release.clone(), candidates.clone())
        } else {
            None
        };
        let target = gate.target(pinned, base_release, candidates);
        Ok(Resolution {
            target: Self::with_failures(conn, id, target).await?,
            needs_recreation,
            after_repair: Self::with_failures(conn, id, after_repair)
                .await?
                .filter(|target| !target.exhausted()),
        })
    }

    async fn with_failures(
        conn: &mut PgConnection,
        id: &str,
        release: Option<Release>,
    ) -> Result<Option<Target>, ApiError> {
        let Some(release) = release else {
            return Ok(None);
        };
        let failures: Option<(i32, Option<String>)> = sqlx::query_as("SELECT failures,error_code FROM zuse_rust_runtime_update_failures WHERE workspace_id=$1 AND sha256=$2")
            .bind(id)
            .bind(&release.sha256)
            .fetch_optional(&mut *conn)
            .await?;
        let (failures, error_code) = failures.unwrap_or((0, None));
        Ok(Some(Target {
            release,
            failures,
            error_code,
        }))
    }

    /// Record a rollback the server performed at launch
    /// ([`super::launch_repair::take_rollback`]) the way a guest's own
    /// `rolled-back` attestation is recorded: the pin follows the binary the
    /// computer now runs, the attempt counts one failure, and the offer reads
    /// `rolled-back`. The next update check then offers the target again
    /// under a new attempt, so the computer re-attempts the current runtime
    /// at its next idle point instead of staying on the old one unnoticed
    /// (2026-12-22: the pin kept saying 0.29.1 over a 0.28.6 binary). After
    /// [`MAX_FAILURES`] real incompatibilities it stops offering that release.
    pub(super) async fn record_launch_rollback(
        &self,
        id: &str,
        rollback: &super::launch_repair::Rollback,
        now: i64,
    ) -> Result<(), ApiError> {
        let mut tx = self.pool.begin().await?;
        let (row, _, _) = locked_workspace(&mut tx, id).await?;
        let mut config = row["request_config"].clone();
        let attempt = config["runtimeRelease"]["attemptId"]
            .as_str()
            .map(str::to_owned);
        // Only the pin the rollback undid moves; a newer pin stays.
        let repinned =
            config["runtimeRelease"]["sha256"].as_str() == Some(rollback.from_sha256.as_str());
        if repinned {
            if config["initialRuntimeBootstrap"]["runtimeSha256"].as_str()
                == Some(rollback.to_sha256.as_str())
            {
                if let Some(object) = config.as_object_mut() {
                    object.remove("runtimeRelease");
                }
            } else {
                config["runtimeRelease"] = json!({
                    "sha256": rollback.to_sha256,
                    "version": rollback.to_version,
                    "appliedAt": now,
                    "rolledBackFrom": rollback.from_sha256,
                });
            }
            sqlx::query("UPDATE api_cloud_workspaces SET request_config=$2,revision=revision+1,updated_at=GREATEST(updated_at+1,$3) WHERE workspace_id=$1")
                .bind(id)
                .bind(&config)
                .bind(now)
                .execute(&mut *tx)
                .await?;
        }
        let counted = super::update_attempts::failure(
            &mut tx,
            id,
            "runtime",
            attempt.as_deref(),
            LAUNCH_ROLLED_BACK,
            now,
        )
        .await?
        .is_some();
        sqlx::query("UPDATE zuse_rust_runtime_updates SET state='rolled-back',error_code=$3,urgency='background',attested_at=$4,updated_at=$4 WHERE workspace_id=$1 AND target_sha256=$2")
            .bind(id)
            .bind(&rollback.from_sha256)
            .bind(LAUNCH_ROLLED_BACK)
            .bind(now)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        tracing::warn!(
            workspace = %id,
            from = rollback.from_version.as_deref().unwrap_or("unknown"),
            to = rollback.to_version.as_deref().unwrap_or("unknown"),
            repinned,
            counted,
            code = LAUNCH_ROLLED_BACK,
            "Recorded a runtime rollback made at launch; the current runtime is offered again"
        );
        Ok(())
    }

    /// `GET /v1/cloud/workspaces/{id}/runtime/update` for the computer's runtime.
    #[tracing::instrument(name="cloud_runtime_request", skip_all, fields(workspace=%id, operation="runtime_update_offer"))]
    pub async fn runtime_update_offer(
        &self,
        id: &str,
        credential: &str,
        now: i64,
    ) -> Result<wire::UpdateOffer, ApiError> {
        self.runtime_scope_access(id, credential, now).await?;
        let mut conn = self.pool.acquire().await?;
        self.runtime_offer_on(&mut conn, id, credential, None, now)
            .await
    }

    /// The runtime half of an update check, for an authorized computer. The
    /// workspace lock it takes is bounded by [`OFFER_LOCK_WAIT`]: a check
    /// that would queue behind a long transaction on the computer's row
    /// answers busy instead, and the computer asks again shortly.
    pub(super) async fn runtime_offer_on(
        &self,
        conn: &mut sqlx::PgConnection,
        id: &str,
        credential: &str,
        launcher_verified: Option<bool>,
        now: i64,
    ) -> Result<wire::UpdateOffer, ApiError> {
        let mut tx = sqlx::Connection::begin(&mut *conn).await?;
        sqlx::query(&format!(
            "SET LOCAL lock_timeout = '{}ms'",
            OFFER_LOCK_WAIT.as_millis()
        ))
        .execute(&mut *tx)
        .await?;
        let (mut row, _, _) = locked_workspace_with(&mut tx, id, WorkspaceLock::Command)
            .await
            .map_err(busy_on_lock_timeout)?;
        mailbox::runtime_auth(&row, credential, now)?;
        // Written only now: a write locks the computer's row, and taking that
        // before its owner row deadlocks with a delete, which takes the owner
        // row first. The offer below reads the row as written.
        if let Some(verified) = launcher_verified
            && let Some(written) =
                Self::launcher_verification_on(&mut *tx, id, verified, now).await?
        {
            row = written;
        }
        if !super::capabilities::RuntimeCapabilities::recorded(&row).has(wire::CAPABILITY) {
            tx.commit().await?;
            return Ok(wire::UpdateOffer { directive: None });
        }
        let resolution = self.runtime_resolution(&mut tx, &row, now).await?;
        if resolution.needs_recreation
            && resolution.target.is_none()
            && resolution.after_repair.is_none()
        {
            // Polled at most every 10 minutes per running computer.
            tracing::info!(
                workspace = %id,
                code = REQUIRES_RECREATION,
                "Newer runtime needs a recreation onto a newer base"
            );
        }
        let target = match resolution.target {
            Some(target) if !target.exhausted() => target,
            // Nothing to offer still saves the launcher's report: without it
            // the repair never learns that this launcher needs it.
            _ => {
                tx.commit().await?;
                return Ok(wire::UpdateOffer { directive: None });
            }
        };
        let links = self
            .runtime_releases
            .links
            .as_ref()
            .ok_or_else(|| ApiError::unavailable("cloud_runtime_release_store_unavailable"))?;
        let (url, url_expires_at) = links.get_url(&target.release.artifact_key, now)?;
        let sha = &target.release.sha256;
        let prior = offer(&mut tx, id, true).await?;
        // The same in-flight attempt keeps its id and urgency; anything else
        // (a new target, or a retry after a failure) starts a new attempt.
        let (update_id, urgency) = match prior.as_ref().filter(|o| in_flight(o, sha)) {
            Some(o) => (o.update_id.clone(), o.urgency.clone()),
            None => (uuid::Uuid::new_v4().to_string(), "background".to_owned()),
        };
        sqlx::query("INSERT INTO zuse_rust_runtime_updates(workspace_id,update_id,target_sha256,urgency,state,error_code,offered_at,created_at,updated_at) VALUES($1,$2,$3,$4,'downloading',NULL,$5,$5,$5) ON CONFLICT(workspace_id) DO UPDATE SET update_id=EXCLUDED.update_id,target_sha256=EXCLUDED.target_sha256,urgency=EXCLUDED.urgency,state='downloading',error_code=CASE WHEN zuse_rust_runtime_updates.update_id=EXCLUDED.update_id THEN zuse_rust_runtime_updates.error_code END,offered_at=CASE WHEN zuse_rust_runtime_updates.update_id=EXCLUDED.update_id THEN COALESCE(zuse_rust_runtime_updates.offered_at,zuse_rust_runtime_updates.created_at) ELSE EXCLUDED.offered_at END,attested_at=NULL,updated_at=EXCLUDED.updated_at")
            .bind(id)
            .bind(&update_id)
            .bind(sha)
            .bind(&urgency)
            .bind(now)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        let compressed_size_bytes = u64::try_from(target.release.compressed_size_bytes)
            .map_err(|_| ApiError::unavailable("cloud_runtime_release_invalid"))?;
        Ok(wire::UpdateOffer {
            directive: Some(wire::UpdateDirective {
                update_id,
                urgency: if urgency == "now" {
                    wire::Urgency::Now
                } else {
                    wire::Urgency::Background
                },
                artifact: wire::RuntimeArtifact {
                    release: target.release.signed(),
                    signature: target.release.signature.clone(),
                    url,
                    compressed_size_bytes,
                    url_expires_at,
                },
            }),
        })
    }

    /// `POST /v1/cloud/workspaces/{id}/runtime/update/attestation`.
    #[tracing::instrument(name="cloud_runtime_request", skip_all, fields(workspace=%id, operation="runtime_update_attestation"))]
    pub async fn runtime_update_attest(
        &self,
        id: &str,
        credential: &str,
        attestation: wire::RuntimeAttestation,
        now: i64,
    ) -> Result<Value, ApiError> {
        let invalid = || ApiError::bad_request("invalid_runtime_attestation");
        if !registry::sha256_valid(&attestation.sha256)
            || attestation.version.is_empty()
            || attestation.version.len() > 64
            || !registry::names_valid(&attestation.capabilities)
            || attestation
                .previous_sha256
                .as_deref()
                .is_some_and(|s| !registry::sha256_valid(s))
            || attestation
                .error_code
                .as_deref()
                .is_some_and(|c| !short_code(c))
            || attestation.update_id.as_deref().is_some_and(|u| {
                u.is_empty()
                    || u.len() > 128
                    || !u
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
            })
        {
            return Err(invalid());
        }
        self.runtime_scope_access(id, credential, now).await?;
        let mut tx = self.pool.begin().await?;
        // Same exclusive workspace fence as bootstrap, which also writes the
        // stored capabilities.
        let (row, _, _) = locked_workspace(&mut tx, id).await?;
        mailbox::runtime_auth(&row, credential, now)?;
        if blocked(&row) || row["desired_state"] != "ready" {
            return Err(ApiError::unauthorized("workspace_runtime_fenced"));
        }
        let prior = offer(&mut tx, id, true).await?;
        let reported_id = attestation.update_id.clone().or_else(|| {
            prior
                .as_ref()
                .filter(|o| matches!(o.state.as_str(), "pending" | "downloading"))
                .map(|o| o.update_id.clone())
        });
        match attestation.outcome {
            wire::Outcome::Committed => {
                if !super::update_attempts::may_pin(
                    &mut tx,
                    id,
                    "runtime",
                    attestation.update_id.as_deref(),
                    &attestation.sha256,
                )
                .await?
                {
                    super::update_attempts::outcome(
                        &mut tx,
                        id,
                        "runtime",
                        attestation.update_id.as_deref(),
                        "committed",
                    )
                    .await?;
                    tx.commit().await?;
                    return Ok(json!({"recorded":true}));
                }
                let version: String = sqlx::query_scalar(
                    "SELECT version FROM zuse_rust_runtime_releases WHERE sha256=$1",
                )
                .bind(&attestation.sha256)
                .fetch_optional(&mut *tx)
                .await?
                .ok_or_else(|| ApiError::conflict("cloud_runtime_release_unknown"))?;
                let mut config = row["request_config"].clone();
                let current = current_sha(&config).map(str::to_owned);
                let pinned = config["runtimeRelease"].clone();
                let release = if pinned["sha256"] == attestation.sha256.as_str() {
                    // A repeated attestation (or the commit of a provisional
                    // install) keeps the original record, now confirmed.
                    let mut pinned = pinned;
                    if let Some(record) = pinned.as_object_mut() {
                        record.remove("provisional");
                    }
                    pinned
                } else {
                    json!({
                        "sha256": attestation.sha256,
                        "version": version,
                        "previousSha256": current.or(attestation.previous_sha256.clone()),
                        "appliedAt": now,
                    })
                };
                config["runtimeRelease"] = release;
                if let Some(attempt) = attestation.update_id.as_deref() {
                    config["runtimeRelease"]["attemptId"] = json!(attempt);
                }
                if config["runtimeBootstrapReceipt"].is_object() {
                    config["runtimeBootstrapReceipt"]["capabilities"] =
                        json!(attestation.capabilities);
                }
                if config["rustStorageEnrollment"]["capabilities"].is_array() {
                    config["rustStorageEnrollment"]["capabilities"] =
                        json!(attestation.capabilities);
                }
                sqlx::query("UPDATE api_cloud_workspaces SET request_config=$2,revision=revision+1,updated_at=GREATEST(updated_at+1,$3) WHERE workspace_id=$1")
                    .bind(id)
                    .bind(&config)
                    .bind(now)
                    .execute(&mut *tx)
                    .await?;
                let update_id = attestation
                    .update_id
                    .clone()
                    .or_else(|| prior.as_ref().map(|o| o.update_id.clone()))
                    .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
                sqlx::query("INSERT INTO zuse_rust_runtime_updates(workspace_id,update_id,target_sha256,urgency,state,attested_at,created_at,updated_at) VALUES($1,$2,$3,'background','committed',$4,$4,$4) ON CONFLICT(workspace_id) DO UPDATE SET update_id=EXCLUDED.update_id,target_sha256=EXCLUDED.target_sha256,urgency='background',state='committed',error_code=NULL,attested_at=EXCLUDED.attested_at,updated_at=EXCLUDED.updated_at")
                    .bind(id)
                    .bind(update_id)
                    .bind(&attestation.sha256)
                    .bind(now)
                    .execute(&mut *tx)
                    .await?;
                // Messages queued while it updated go out now.
                Self::resume_waiting_queues_tx(&mut tx, &row, now).await?;
            }
            wire::Outcome::Installed => {
                sqlx::query("UPDATE zuse_rust_update_attempts SET phase=2,progress_at=$3,deadline_at=$4 WHERE workspace_id=$1 AND component='runtime' AND update_id=$2 AND phase<2 AND state IN ('in-flight','expired')")
                    .bind(id).bind(attestation.update_id.as_deref()).bind(now).bind(now+IN_FLIGHT_DEADLINE_MS).execute(&mut *tx).await?;
                let version: String = sqlx::query_scalar(
                    "SELECT version FROM zuse_rust_runtime_releases WHERE sha256=$1",
                )
                .bind(&attestation.sha256)
                .fetch_optional(&mut *tx)
                .await?
                .ok_or_else(|| ApiError::conflict("cloud_runtime_release_unknown"))?;
                let mut config = row["request_config"].clone();
                // Only for the attempt still in flight, named by its id: a late
                // or anonymous report must not re-pin a rolled-back release.
                let in_flight = attestation.update_id.is_some()
                    && super::update_attempts::may_pin(
                        &mut tx,
                        id,
                        "runtime",
                        attestation.update_id.as_deref(),
                        &attestation.sha256,
                    )
                    .await?;
                if in_flight
                    && (config["runtimeRelease"]["sha256"] != attestation.sha256.as_str()
                        || (config["runtimeRelease"]["provisional"] == true
                            && config["runtimeRelease"]["attemptId"].as_str()
                                != attestation.update_id.as_deref()))
                {
                    let current = current_sha(&config).map(str::to_owned);
                    config["runtimeRelease"] = json!({
                        "sha256": attestation.sha256,
                        "version": version,
                        "previousSha256": current.or(attestation.previous_sha256.clone()),
                        "appliedAt": now,
                        "provisional": true,
                        "attemptId": attestation.update_id,
                    });
                    sqlx::query("UPDATE api_cloud_workspaces SET request_config=$2,revision=revision+1,updated_at=GREATEST(updated_at+1,$3) WHERE workspace_id=$1")
                        .bind(id)
                        .bind(&config)
                        .bind(now)
                        .execute(&mut *tx)
                        .await?;
                }
            }
            outcome @ (wire::Outcome::RolledBack | wire::Outcome::Failed) => {
                // The reporting runtime is the one serving: a provisional pin
                // to another binary follows it back, for the attempt in
                // flight only, named by its id (a stale or anonymous report
                // never touches a newer pin).
                let owns_attempt = names_current_attempt(
                    prior.as_ref().map(|o| o.update_id.as_str()),
                    attestation.update_id.as_deref(),
                ) || (attestation.update_id.is_some()
                    && row["request_config"]["runtimeRelease"]["attemptId"].as_str()
                        == attestation.update_id.as_deref());
                let mut config = row["request_config"].clone();
                if owns_attempt
                    && (config["runtimeRelease"]["provisional"] == true
                        || outcome == wire::Outcome::RolledBack)
                    && config["runtimeRelease"]["sha256"] != attestation.sha256.as_str()
                {
                    let base = config["initialRuntimeBootstrap"]["runtimeSha256"].clone();
                    if base == attestation.sha256.as_str() {
                        if let Some(object) = config.as_object_mut() {
                            object.remove("runtimeRelease");
                        }
                    } else {
                        config["runtimeRelease"] = json!({
                            "sha256": attestation.sha256,
                            "version": attestation.version,
                            "appliedAt": now,
                        });
                    }
                    sqlx::query("UPDATE api_cloud_workspaces SET request_config=$2,revision=revision+1,updated_at=GREATEST(updated_at+1,$3) WHERE workspace_id=$1")
                        .bind(id)
                        .bind(&config)
                        .bind(now)
                        .execute(&mut *tx)
                        .await?;
                }
                let (state, default_code) = match outcome {
                    wire::Outcome::RolledBack => ("rolled-back", "runtime_update_rolled_back"),
                    _ => ("failed", "runtime_update_failed"),
                };
                let code = attestation
                    .error_code
                    .clone()
                    .unwrap_or_else(|| default_code.to_owned());
                if super::update_attempts::failure(
                    &mut tx,
                    id,
                    "runtime",
                    reported_id.as_deref(),
                    &code,
                    now,
                )
                .await?
                .is_some()
                    && prior
                        .as_ref()
                        .is_some_and(|o| Some(o.update_id.as_str()) == reported_id.as_deref())
                {
                    sqlx::query("UPDATE zuse_rust_runtime_updates SET state=$2,error_code=$3,urgency='background',attested_at=$4,updated_at=$4 WHERE workspace_id=$1")
                        .bind(id).bind(state).bind(&code).bind(now).execute(&mut *tx).await?;
                }
            }
        }
        tx.commit().await?;
        if attestation.outcome == wire::Outcome::Committed {
            self.notify_task_drain();
        }
        Ok(json!({"recorded": true}))
    }

    /// A timeout records a failed attempt, not evidence of a bad release:
    /// sleeping twice must not permanently exclude a digest. Only explicit
    /// guest failures consume the retry budget. Never touch workspace state.
    pub async fn expire_runtime_updates(&self, now: i64) -> Result<u64, ApiError> {
        // Commit ledger expiry before locking latest-offer rows: their triggers
        // acquire ledger locks in the opposite order.
        sqlx::query("UPDATE zuse_rust_update_attempts SET state='expired' WHERE state='in-flight' AND (deadline_at<=$1 OR (component<>'runtime' AND bytes_downloaded=0 AND phase=0 AND progress_at<=$1-$2))")
            .bind(now).bind(HARNESS_UNACKNOWLEDGED_MS).execute(&self.pool).await?;
        let mut tx = self.pool.begin().await?;
        let runtime=sqlx::query("UPDATE zuse_rust_runtime_updates u SET state='failed',error_code=$2,urgency='background',updated_at=$1 FROM zuse_rust_update_attempts a WHERE a.workspace_id=u.workspace_id AND a.component='runtime' AND a.update_id=u.update_id AND a.state='expired' AND u.state IN ('pending','downloading')")
            .bind(now).bind(TIMED_OUT).execute(&mut *tx).await?.rows_affected();
        let harness=sqlx::query("UPDATE zuse_rust_harness_updates u SET state='failed',error_code='harness_update_timed_out',updated_at=$1 FROM zuse_rust_update_attempts a WHERE a.workspace_id=u.workspace_id AND a.component=u.agent AND a.update_id=u.update_id AND a.state='expired' AND u.state='offered'")
            .bind(now).execute(&mut *tx).await?.rows_affected();
        tx.commit().await?;
        if runtime + harness > 0 {
            self.notify_task_drain();
        }
        Ok(runtime + harness)
    }

    /// `GET /v1/cloud/workspaces/{id}/runtime-update` for an authorized user.
    pub async fn runtime_update_status(&self, row: &Value) -> Result<wire::UpdateStatus, ApiError> {
        let status = |state, update_id, error_code| wire::UpdateStatus {
            update_id,
            state,
            error_code,
        };
        let mut conn = self.pool.acquire().await?;
        // A computer that has not started yet updates from its base's runtime.
        if !super::capabilities::RuntimeCapabilities::of(&mut conn, row)
            .await?
            .has(wire::CAPABILITY)
        {
            return Ok(status(
                wire::UpdateState::Unavailable,
                None,
                Some("runtime_update_unsupported".into()),
            ));
        }
        let id = required(row, "workspace_id")?;
        let prior = offer(&mut conn, id, false).await?;
        let resolution = self
            .runtime_resolution(&mut conn, row, chrono::Utc::now().timestamp_millis())
            .await?;
        let Some(target) = resolution.target else {
            if resolution.after_repair.is_some() {
                // The server repairs the launcher and then offers the update:
                // there is nothing for the person to do.
                return Ok(status(wire::UpdateState::Pending, None, None));
            }
            if resolution.needs_recreation {
                // `Unavailable` is the app's "Update computer" (recreate).
                return Ok(status(
                    wire::UpdateState::Unavailable,
                    None,
                    Some(REQUIRES_RECREATION.into()),
                ));
            }
            if let Some((attempt, code)) =
                super::harness_updates::exhausted(&mut conn, id, None).await?
            {
                return Ok(status(
                    wire::UpdateState::Unavailable,
                    Some(attempt),
                    Some(code),
                ));
            }
            return Ok(match prior {
                Some(o)
                    if o.state == "committed"
                        && current_sha(&row["request_config"]) == Some(&o.target_sha256) =>
                {
                    status(wire::UpdateState::Committed, Some(o.update_id), None)
                }
                _ => status(wire::UpdateState::Current, None, None),
            });
        };
        if target.exhausted() {
            return Ok(status(
                wire::UpdateState::Unavailable,
                prior.map(|o| o.update_id),
                Some(
                    target
                        .error_code
                        .unwrap_or_else(|| "runtime_update_retries_exhausted".into()),
                ),
            ));
        }
        Ok(
            match prior.filter(|o| o.target_sha256 == target.release.sha256) {
                Some(o) => {
                    let state = match o.state.as_str() {
                        "downloading" => wire::UpdateState::Downloading,
                        "rolled-back" => wire::UpdateState::RolledBack,
                        "failed" => wire::UpdateState::Failed,
                        _ => wire::UpdateState::Pending,
                    };
                    status(state, Some(o.update_id), o.error_code)
                }
                None => status(wire::UpdateState::Pending, None, None),
            },
        )
    }

    /// A message needs `capability`, which this computer lacks. If a release
    /// that has it can be installed in place, ask the runtime to swap now and
    /// refuse the message with `RUNTIME_UPDATING`; otherwise
    /// `RUNTIME_UPDATE_UNAVAILABLE`. Nothing is enqueued either way.
    ///
    /// While the launcher repair is under way ([`launcher::repairing`]) the
    /// message waits too, with `RUNTIME_UPDATING`: the update follows by
    /// itself. When the repair gives up, the answer becomes
    /// `RUNTIME_UPDATE_UNAVAILABLE`, so no message waits forever.
    ///
    /// There is no server-to-runtime push over the gateway (it relays client
    /// frames only), so the runtime learns the urgency on its next poll.
    pub(in crate::runtime) async fn demand_runtime_update(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        row: &Value,
        capability: &str,
        now: i64,
    ) -> ApiError {
        self.demand_update(tx, row, capability, true, now).await
    }

    /// The same for a message that also runs, less well, on the current
    /// runtime: it waits only for an update that can be installed now.
    pub(in crate::runtime) async fn demand_runtime_update_if_ready(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        row: &Value,
        capability: &str,
        now: i64,
    ) -> ApiError {
        self.demand_update(tx, row, capability, false, now).await
    }

    async fn demand_update(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        row: &Value,
        capability: &str,
        await_repair: bool,
        now: i64,
    ) -> ApiError {
        let unavailable = || ApiError::conflict(wire::RUNTIME_UPDATE_UNAVAILABLE);
        // A computer whose runtime has not started updates from its base's.
        match super::capabilities::RuntimeCapabilities::of(&mut **tx, row).await {
            Ok(runtime) if runtime.has(wire::CAPABILITY) => {}
            Ok(_) => return unavailable(),
            Err(error) => return error,
        }
        let resolution = match self.runtime_resolution(tx, row, now).await {
            Ok(resolution) => resolution,
            Err(error) => return error,
        };
        let target = match resolution.target {
            Some(target) if !target.exhausted() && target.release.has(capability) => target,
            _ if await_repair
                && resolution
                    .after_repair
                    .as_ref()
                    .is_some_and(|target| target.release.has(capability)) =>
            {
                return ApiError::conflict(wire::RUNTIME_UPDATING);
            }
            _ => return unavailable(),
        };
        let Ok(id) = required(row, "workspace_id") else {
            return unavailable();
        };
        // The admission transaction rolls back with the rejection, so the
        // urgency is written on its own connection. The update table has no
        // reference to the locked workspace row.
        let written = tokio::time::timeout(
            Duration::from_secs(2),
            self.mark_update_now(id, &target.release.sha256, now),
        )
        .await;
        if !matches!(written, Ok(Ok(()))) {
            tracing::warn!(workspace = %id, "Runtime update urgency was not recorded");
        }
        ApiError::conflict(wire::RUNTIME_UPDATING)
    }
    async fn mark_update_now(&self, id: &str, sha: &str, now: i64) -> Result<(), ApiError> {
        let mut tx = self.pool.begin().await?;
        let prior = offer(&mut tx, id, true).await?;
        match prior.filter(|o| in_flight(o, sha)) {
            Some(_) => {
                sqlx::query("UPDATE zuse_rust_runtime_updates SET urgency='now',updated_at=$2 WHERE workspace_id=$1")
                    .bind(id)
                    .bind(now)
                    .execute(&mut *tx)
                    .await?;
            }
            None => {
                sqlx::query("INSERT INTO zuse_rust_runtime_updates(workspace_id,update_id,target_sha256,urgency,state,created_at,updated_at) VALUES($1,$2,$3,'now','pending',$4,$4) ON CONFLICT(workspace_id) DO UPDATE SET update_id=EXCLUDED.update_id,target_sha256=EXCLUDED.target_sha256,urgency='now',state='pending',created_at=EXCLUDED.created_at,error_code=NULL,offered_at=NULL,attested_at=NULL,updated_at=EXCLUDED.updated_at")
                    .bind(id)
                    .bind(uuid::Uuid::new_v4().to_string())
                    .bind(sha)
                    .bind(now)
                    .execute(&mut *tx)
                    .await?;
            }
        }
        tx.commit().await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn release(sha: char, version: &str, created_at: i64) -> Release {
        Release {
            sha256: sha.to_string().repeat(64),
            version: version.into(),
            architecture: "x86_64".into(),
            storage_formats: vec!["zuse-rust-engine-v1".into()],
            bootstrap_capabilities: vec![],
            signature: String::new(),
            artifact_key: String::new(),
            compressed_size_bytes: 1,
            created_at,
        }
    }
    fn v(value: &str) -> Version {
        Version::parse(value).unwrap()
    }

    /// REGRESSION GUARD (2026-11-24): a computer whose base harness gate
    /// expects 0.26.0 took 0.26.1 in place and later could not cold-launch.
    #[test]
    fn a_strict_base_is_only_offered_its_own_runtime_version() {
        let base = release('a', "0.26.0+gccca87b76e11", 10);
        let gate = HarnessGate::of_base(Some(None), Some(&base));
        assert_eq!(gate, HarnessGate::Version(v("0.26.0")));
        let rebuild = release('b', "0.26.0+g05af06ad7e0c", 20);
        let candidates = vec![
            release('c', "0.26.1+g7905b90747ca", 30),
            release('d', "0.27.8+g32bfcb0652bd", 40),
            rebuild.clone(),
        ];
        let version = v("0.26.0");
        let pinned = Some((base.sha256.as_str(), &version, 10));
        // Another build of the same version is fine; newer versions are not.
        assert_eq!(
            gate.target(pinned, Some(base.clone()), candidates.clone()),
            Some(rebuild)
        );
        let only_newer = vec![candidates[0].clone(), candidates[1].clone()];
        assert_eq!(gate.target(pinned, Some(base.clone()), only_newer), None);
    }

    #[test]
    fn a_computer_pinned_to_a_version_its_base_cannot_launch_is_offered_the_base_back() {
        let base = release('a', "0.26.0+gccca87b76e11", 10);
        let gate = HarnessGate::of_base(Some(None), Some(&base));
        let updated = release('c', "0.26.1+g7905b90747ca", 30);
        let version = v("0.26.1");
        let pinned = Some((updated.sha256.as_str(), &version, 30));
        // Downgrades are otherwise never offered; this one heals the computer.
        assert_eq!(
            gate.target(pinned, Some(base.clone()), vec![release('d', "0.27.8", 40)]),
            Some(base.clone())
        );
        // Without the base runtime in the registry there is nothing to offer.
        assert_eq!(
            gate.target(pinned, None, vec![release('d', "0.27.8", 40)]),
            None
        );
        // Back on the base runtime: current again, nothing to do.
        let base_version = v("0.26.0");
        let healed = Some((base.sha256.as_str(), &base_version, 10));
        assert_eq!(gate.target(healed, Some(base.clone()), vec![updated]), None);
    }

    /// REGRESSION GUARD (2026-12-10): a computer on a base shipping 0.27.10
    /// without the compatibility field was never offered 0.27.19+ and gave
    /// no sign of it. It must report that only a recreation updates it.
    #[test]
    fn a_strict_base_with_newer_releases_needs_recreation() {
        let base = release('a', "0.27.10+g22b8b1dc0000", 10);
        let gate = HarnessGate::of_base(Some(None), Some(&base));
        let version = v("0.27.10");
        let pinned = Some((base.sha256.as_str(), &version, 10));
        let newer = vec![release('c', "0.28.0", 30)];
        assert_eq!(gate.target(pinned, Some(base.clone()), newer.clone()), None);
        assert!(gate.blocks_newer(pinned, &newer));
        // A rebuild of its own version is still offered in place, and the
        // newer version stays blocked behind it.
        let rebuild = release('b', "0.27.10+g05af06ad7e0c", 20);
        let both = vec![rebuild.clone(), newer[0].clone()];
        assert_eq!(
            gate.target(pinned, Some(base.clone()), both.clone()),
            Some(rebuild)
        );
        assert!(gate.blocks_newer(pinned, &both));
        // Nothing newer than what it runs: current, no recreation.
        let older = vec![release('d', "0.27.8", 5)];
        assert!(!gate.blocks_newer(pinned, &older));
        assert!(!gate.blocks_newer(pinned, &[]));
    }

    #[test]
    fn a_compatible_base_never_needs_recreation_for_a_runtime() {
        let base = release('a', "0.27.10", 10);
        let gate = HarnessGate::of_base(Some(Some("1")), Some(&base));
        assert_eq!(gate, HarnessGate::Any);
        let version = v("0.27.10");
        let pinned = Some((base.sha256.as_str(), &version, 10));
        let newer = vec![release('c', "0.28.0", 30)];
        assert!(!gate.blocks_newer(pinned, &newer));
        assert_eq!(
            gate.target(pinned, Some(base.clone()), newer.clone()),
            Some(newer[0].clone())
        );
        // No managed base at all: also judged by nothing.
        assert!(!HarnessGate::of_base(None, None).blocks_newer(None, &newer));
    }

    #[test]
    fn a_base_whose_runtime_is_unregistered_needs_recreation_for_any_release() {
        let gate = HarnessGate::of_base(Some(None), None);
        assert_eq!(gate, HarnessGate::Unknown);
        let newer = vec![release('c', "0.28.0", 30)];
        assert_eq!(gate.target(None, None, newer.clone()), None);
        assert!(gate.blocks_newer(None, &newer));
        assert!(!gate.blocks_newer(None, &[]));
    }
}

#[cfg(test)]
mod review_canary_tests {
    use super::*;
    #[test]
    fn review_runtime_canary_only_reaches_selected_accounts() {
        let config = RuntimeReleaseConfig {
            canary_accounts: ["canary-account".into()].into(),
            ..Default::default()
        };
        assert_eq!(config.channel_for(Some("canary-account")), Channel::Canary);
        assert_eq!(config.channel_for(Some("other")), Channel::Stable);
        assert_eq!(config.channel_for(None), Channel::Stable);
        assert_eq!(Channel::Canary.states(), &["canary", "stable"]);
        assert!(Channel::Staging.states().contains(&"canary"));
        assert_eq!(
            registry::ReleaseState::parse("canary"),
            Some(registry::ReleaseState::Canary)
        );
    }
}
