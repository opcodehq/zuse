//! One local/shared-volume guard across provider effects, verification and permanent cleanup.
use super::*;
use std::path::{Path, PathBuf};
/// Directory for archive verification scratch. Verification downloads the
/// whole backup, so it must be disk-backed: the containers' `/tmp` is a small
/// tmpfs. Unset (or not absolute) falls back to the system temp directory.
pub(crate) const SCRATCH_DIR_ENV: &str = "ZUSE_RECOVERY_SCRATCH_DIR";
/// Most bytes one verification may use, so a large backup cannot fill the
/// host disk. Unset means only free space limits it.
pub(crate) const SCRATCH_LIMIT_ENV: &str = "ZUSE_RECOVERY_SCRATCH_LIMIT_BYTES";
/// Free space kept beyond what a verification needs (the verifier's margin).
pub(crate) const SCRATCH_MARGIN: u64 = 64 * 1024 * 1024;
/// Archive chunk size: verification downloads at most this per manifest chunk.
pub(crate) const ARCHIVE_CHUNK: u64 = 4 * 1024 * 1024;
/// Least scratch any backup needs. Checked before a computer is woken for
/// capture, when the backup's size is not known yet.
pub(crate) const SCRATCH_FLOOR: u64 = 256 * 1024 * 1024;
/// Where verification scratch lives.
pub(crate) fn scratch_root() -> PathBuf {
    scratch_root_from(std::env::var_os(SCRATCH_DIR_ENV))
}
pub(crate) fn scratch_root_from(configured: Option<std::ffi::OsString>) -> PathBuf {
    configured
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .unwrap_or_else(std::env::temp_dir)
        .join("zuse-recovery-scratch")
}
/// The configured per-verification byte cap, if any.
pub(crate) fn scratch_limit() -> Option<u64> {
    #[cfg(test)]
    if let Some(limit) = TEST_SCRATCH_LIMIT.with(|limit| limit.get()) {
        return Some(limit);
    }
    scratch_limit_from(std::env::var(SCRATCH_LIMIT_ENV).ok().as_deref())
}
#[cfg(test)]
thread_local! {
    /// A per-test scratch cap (process environment is shared across tests).
    pub(crate) static TEST_SCRATCH_LIMIT: std::cell::Cell<Option<u64>> =
        const { std::cell::Cell::new(None) };
}
pub(crate) fn scratch_limit_from(value: Option<&str>) -> Option<u64> {
    value
        .and_then(|v| v.trim().parse::<u64>().ok())
        .filter(|v| *v > 0)
}
/// Bytes available to this process on the filesystem holding `path`.
pub(crate) fn free_bytes(path: &Path) -> std::io::Result<u64> {
    use std::os::unix::ffi::OsStrExt;
    let path = std::ffi::CString::new(path.as_os_str().as_bytes())
        .map_err(|_| std::io::Error::from(std::io::ErrorKind::InvalidInput))?;
    // SAFETY: statvfs only writes the zeroed struct we pass it.
    let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(path.as_ptr(), &mut stat) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok((stat.f_bavail as u64).saturating_mul(stat.f_frsize as u64))
}
/// Whether `needed` bytes fit: within free space (keeping the margin) and
/// within the cap. The error is the verifier's own code, so it is handled as
/// a full scratch disk (`archive-verification-scratch-full`).
pub(crate) fn scratch_fits(free: u64, limit: Option<u64>, needed: u64) -> Result<(), &'static str> {
    let usable = limit.map_or(free, |limit| free.min(limit));
    if usable >= needed.saturating_add(SCRATCH_MARGIN) {
        Ok(())
    } else {
        Err("recovery_scratch_insufficient")
    }
}
/// Bytes a verification of a backup with `chunks` chunks downloads.
pub(crate) fn verification_bytes(chunks: u64) -> u64 {
    chunks.saturating_mul(ARCHIVE_CHUNK)
}
/// Check the scratch directory can hold `needed` bytes before any work
/// starts. Logs sizes (never paths or names) when it cannot.
pub(crate) fn scratch_preflight(needed: u64) -> Result<(), &'static str> {
    scratch_preflight_in(&scratch_root(), scratch_limit(), needed)
}
pub(crate) fn scratch_preflight_in(
    root: &Path,
    limit: Option<u64>,
    needed: u64,
) -> Result<(), &'static str> {
    let free = std::fs::create_dir_all(root)
        .and_then(|()| {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(root, std::fs::Permissions::from_mode(0o700))
        })
        .and_then(|()| free_bytes(root))
        .map_err(|_| {
            tracing::warn!("Recovery scratch directory is unavailable");
            "recovery_scratch_unavailable"
        })?;
    scratch_fits(free, limit, needed).inspect_err(|_| {
        tracing::warn!(
            needed_bytes = needed,
            free_bytes = free,
            limit_bytes = limit,
            margin_bytes = SCRATCH_MARGIN,
            "Recovery scratch cannot hold this backup"
        );
    })
}
/// Scratch untouched for this long belongs to a dead run. A verification
/// writes continuously and finishes far sooner (its job lease is renewed
/// every 30 s, and the largest backup so far is about 1 GB).
pub(crate) const SCRATCH_STALE_AFTER: std::time::Duration =
    std::time::Duration::from_secs(6 * 60 * 60);
/// Remove verification scratch left by a worker that died mid-verification.
/// A workspace's directory is removed only while its lock is free in this
/// process AND nothing in it changed for `SCRATCH_STALE_AFTER`: the locks
/// live in this container's `/tmp`, so another worker container sharing the
/// scratch volume could be verifying it. Returns how many were removed.
pub(crate) fn sweep_stale_scratch() -> usize {
    sweep_stale_scratch_in(
        &scratch_root(),
        &effects_root().join("locks"),
        SCRATCH_STALE_AFTER,
    )
}
/// The newest modification time anywhere under `path` (symlinks not followed).
fn newest_change(path: &Path) -> Option<std::time::SystemTime> {
    let meta = std::fs::symlink_metadata(path).ok()?;
    let mut newest = meta.modified().ok()?;
    if meta.is_dir() {
        // Any entry that cannot be read makes the age unknown (kept).
        for entry in std::fs::read_dir(path).ok()? {
            newest = newest.max(newest_change(&entry.ok()?.path())?);
        }
    }
    Some(newest)
}
pub(crate) fn sweep_stale_scratch_in(
    scratch: &Path,
    locks: &Path,
    stale_after: std::time::Duration,
) -> usize {
    let Ok(entries) = std::fs::read_dir(scratch) else {
        return 0;
    };
    let mut removed = 0;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if name.len() != 64 || !name.bytes().all(|b| b.is_ascii_hexdigit()) {
            continue;
        }
        if !std::fs::symlink_metadata(entry.path()).is_ok_and(|meta| meta.is_dir()) {
            continue;
        }
        let Ok(_lock) = zuse_cloud_runtime::DataLock::acquire(&locks.join(name), None) else {
            continue;
        };
        // Unreadable or recently changed: leave it for a later start.
        let stale = newest_change(&entry.path())
            .and_then(|at| at.elapsed().ok())
            .is_some_and(|age| age >= stale_after);
        if !stale {
            continue;
        }
        if std::fs::remove_dir_all(entry.path()).is_ok() {
            removed += 1;
        }
    }
    removed
}
fn effects_root() -> PathBuf {
    std::env::temp_dir().join("zuse-cloud-effects")
}
pub(super) struct Guard {
    _lock: zuse_cloud_runtime::DataLock,
    data: PathBuf,
}
impl Guard {
    pub(super) fn acquire(workspace: &str) -> Result<Self, ApiError> {
        Self::acquire_in(workspace, &effects_root(), &scratch_root())
    }
    /// Locks stay under `root` (small, per process); verification data goes
    /// under `scratch`, which may be a disk-backed volume.
    pub(super) fn acquire_in(
        workspace: &str,
        root: &Path,
        scratch: &Path,
    ) -> Result<Self, ApiError> {
        let root = root.to_path_buf();
        let name = hash(workspace);
        let locks = root.join("locks").join(&name);
        for path in [&root, &root.join("locks"), &locks] {
            std::fs::create_dir_all(path).map_err(|_| failed())?;
            if std::fs::symlink_metadata(path)
                .map_err(|_| failed())?
                .file_type()
                .is_symlink()
            {
                return Err(failed());
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))
                    .map_err(|_| failed())?;
            }
        }
        let lock = zuse_cloud_runtime::DataLock::acquire(&locks, None)
            .map_err(|_| ApiError::conflict("cloud_workspace_effects_busy"))?;
        Ok(Self {
            _lock: lock,
            data: scratch.join(name),
        })
    }
    /// A fresh verification directory. Anything already in this workspace's
    /// scratch was left by a run that died (this guard holds the workspace
    /// lock), so it is removed first.
    pub(super) fn temp(&self) -> anyhow::Result<tempfile::TempDir> {
        if let Some(parent) = self.data.parent() {
            std::fs::create_dir_all(parent)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700))?;
            }
        }
        self.purge()
            .map_err(|_| anyhow::anyhow!("recovery_scratch_unavailable"))?;
        std::fs::create_dir(&self.data)?;
        anyhow::ensure!(
            !std::fs::symlink_metadata(&self.data)?
                .file_type()
                .is_symlink(),
            "verification_scratch_invalid"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&self.data, std::fs::Permissions::from_mode(0o700))?;
        }
        Ok(tempfile::tempdir_in(&self.data)?)
    }
    pub(super) fn purge(&self) -> Result<(), ApiError> {
        match std::fs::symlink_metadata(&self.data) {
            Ok(meta) if meta.file_type().is_symlink() => Err(failed()),
            Ok(_) => std::fs::remove_dir_all(&self.data).map_err(|_| failed()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(_) => Err(failed()),
        }
    }
}
/// How long an uncertain create (`unknown`, or a `pending` whose worker died)
/// may stay unresolved. After it, a create that is still not visible by its
/// exact name is treated as never accepted and may be dispatched again under
/// the same name. Far longer than one create call (60s HTTP + 15s token).
pub(crate) const UNRESOLVED_CREATE_WINDOW_MS: i64 = 3 * 60 * 1000;
/// Total time a first start may spend without a provider machine before the
/// workspace shows a visible failure with Retry and Delete.
pub(crate) const ALLOCATION_START_DEADLINE_MS: i64 = 10 * 60 * 1000;
/// An answer to a create, and only to a create, that proves no machine was
/// made: the request was refused for good (bad argument, permission, missing
/// snapshot) or for now (no room, too many requests). Journaled as
/// `rejected`, never `unknown`. Transport, timeout and other ambiguous
/// answers stay `unknown` and are reconciled by name.
pub(crate) fn definitely_not_created(error: &crate::providers::ProviderError) -> bool {
    matches!(
        error,
        crate::providers::ProviderError::Rejected
            | crate::providers::ProviderError::NotFound
            | crate::providers::ProviderError::RateLimited
    )
}
fn failed() -> ApiError {
    ApiError::unavailable("cloud_workspace_effects_storage_failed")
}
pub(super) async fn created_identity(
    pool: &PgPool,
    workspace: &str,
    operation: &str,
    name: &str,
) -> Result<Option<String>, ApiError> {
    let ready: bool =
        sqlx::query_scalar("SELECT to_regclass('zuse_rust_provider_creates') IS NOT NULL")
            .fetch_one(pool)
            .await?;
    if !ready {
        return Ok(None);
    }
    read_created_identity(pool, workspace, operation, name).await
}
async fn read_created_identity(
    pool: &PgPool,
    workspace: &str,
    operation: &str,
    name: &str,
) -> Result<Option<String>, ApiError> {
    let row:Option<(String,String,Option<String>)>=sqlx::query_as("SELECT workspace_id,machine_name,machine_id FROM zuse_rust_provider_creates WHERE operation_id=$1").bind(operation).fetch_optional(pool).await?;
    match row {
        Some((w, n, id)) if w == workspace && n == name => Ok(id),
        Some(_) => Err(ApiError::conflict(
            "cloud_provider_allocation_identity_conflict",
        )),
        None => Ok(None),
    }
}
/// Independent journal: it survives a caller's transaction rollback or lost create response.
pub(super) async fn creating(
    pool: &PgPool,
    workspace: &str,
    operation: &str,
    name: &str,
) -> Result<(), ApiError> {
    let ready: bool =
        sqlx::query_scalar("SELECT to_regclass('zuse_rust_provider_creates') IS NOT NULL")
            .fetch_one(pool)
            .await?;
    if ready {
        // Callers have just reconciled the exact name and found nothing. A
        // definite rejection, or an uncertain create older than the
        // resolution window, may be dispatched again under the same name.
        let now = chrono::Utc::now().timestamp_millis();
        let saved=sqlx::query("INSERT INTO zuse_rust_provider_creates(operation_id,workspace_id,machine_name,outcome,updated_at) VALUES($1,$2,$3,'pending',$4) ON CONFLICT(operation_id) DO UPDATE SET outcome='pending',updated_at=EXCLUDED.updated_at WHERE zuse_rust_provider_creates.workspace_id=EXCLUDED.workspace_id AND zuse_rust_provider_creates.machine_name=EXCLUDED.machine_name AND zuse_rust_provider_creates.machine_id IS NULL AND (zuse_rust_provider_creates.outcome='rejected' OR (zuse_rust_provider_creates.outcome IN ('unknown','pending') AND zuse_rust_provider_creates.updated_at<=$5))").bind(operation).bind(workspace).bind(name).bind(now).bind(now.saturating_sub(UNRESOLVED_CREATE_WINDOW_MS)).execute(pool).await?;
        if saved.rows_affected() != 1 {
            return Err(ApiError::unavailable(
                "cloud_provider_allocation_outcome_unknown",
            ));
        }
    }
    Ok(())
}
pub(super) async fn created(
    pool: &PgPool,
    operation: &str,
    result: &Result<crate::providers::Machine, crate::providers::ProviderError>,
) -> Result<(), ApiError> {
    let ready: bool =
        sqlx::query_scalar("SELECT to_regclass('zuse_rust_provider_creates') IS NOT NULL")
            .fetch_one(pool)
            .await?;
    if ready {
        write_created_result(pool, operation, result).await?;
    }
    Ok(())
}
async fn write_created_result(
    pool: &PgPool,
    operation: &str,
    result: &Result<crate::providers::Machine, crate::providers::ProviderError>,
) -> Result<(), ApiError> {
    let (state, id) = match result {
        Ok(m) => ("confirmed", Some(m.id.as_str())),
        Err(error) if definitely_not_created(error) => ("rejected", None),
        Err(_) => ("unknown", None),
    };
    sqlx::query("UPDATE zuse_rust_provider_creates SET outcome=$2,machine_id=COALESCE($3,machine_id),updated_at=$4 WHERE operation_id=$1").bind(operation).bind(state).bind(id).bind(chrono::Utc::now().timestamp_millis()).execute(pool).await?;
    Ok(())
}

impl RuntimeControl {
    pub(super) async fn allocation_created_identity(
        &self,
        workspace: &str,
        operation: &str,
        name: &str,
    ) -> Result<Option<String>, ApiError> {
        if self.startup_schema.get().is_some_and(|schema| schema.2) {
            read_created_identity(&self.pool, workspace, operation, name).await
        } else {
            created_identity(&self.pool, workspace, operation, name).await
        }
    }
    pub(super) async fn record_allocation_result(
        &self,
        operation: &str,
        result: &Result<crate::providers::Machine, crate::providers::ProviderError>,
    ) -> Result<(), ApiError> {
        // Cache table availability only. Read and persist the original receipt
        // on every call; no ownership, outcome or authorization is cached.
        if self.startup_schema.get().is_some_and(|schema| schema.2) {
            write_created_result(&self.pool, operation, result).await
        } else {
            created(&self.pool, operation, result).await
        }
    }
}
