//! The one-time move from the old profile folders into workspace folders.
//!
//! Older builds kept data in three places: `orgs/dev-org/dev-user` (the
//! desktop app, signed in or not), `profiles/local` (`zuse serve`), and
//! `orgs/<org>/<user>/memberships/<membership>` (organization workspaces).
//! Every runtime now opens `workspaces/<workspace>/<membership>/`
//! (docs/adr/0001). This module moves each old folder there once:
//!
//! - every move is a same-filesystem rename, so it is atomic and nothing is
//!   copied or deleted;
//! - each old path is replaced by a pointer naming the new location (a
//!   symlink on Unix, so absolute paths older transcripts recorded still
//!   resolve; a small text file elsewhere);
//! - a target that already exists is never overwritten; the source stays;
//! - a marker file records the boot-time pass, so later boots do nothing.
//!
//! `orgs/dev-org/dev-user` belongs to whoever used this computer before. If
//! an account is signed in at the first boot it becomes that account's legacy
//! personal workspace; signed out, it becomes the local workspace. When
//! `profiles/local` already fills the local workspace, the old desktop folder
//! waits for the first account to open its personal workspace.
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::EngineError;
use crate::profile::{
    LEGACY_DEV_ORG, LEGACY_DEV_USER, LOCAL_MEMBERSHIP, ProfileWorkspace, WORKSPACES_DIR,
    workspace_folder,
};

/// Written once the boot-time pass finished.
pub const MARKER_FILE: &str = ".moved-from-profiles-v1.json";

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Marker {
    /// Every move made, old path → new path.
    moved: Vec<(PathBuf, PathBuf)>,
}

fn marker_path(data_dir: &Path) -> PathBuf {
    data_dir.join(WORKSPACES_DIR).join(MARKER_FILE)
}

fn legacy_desktop_folder(data_dir: &Path) -> PathBuf {
    data_dir
        .join("orgs")
        .join(LEGACY_DEV_ORG)
        .join(LEGACY_DEV_USER)
}

/// Move the old profile folders into workspace folders, once. `signed_in`
/// is the account saved on this computer, if any. Returns the moves made.
pub fn move_legacy_folders(
    data_dir: &Path,
    signed_in: Option<&str>,
) -> Result<Vec<(PathBuf, PathBuf)>, EngineError> {
    let marker = marker_path(data_dir);
    if marker.exists() {
        // Later boots only finish the deferred desktop folder.
        if let Some(user) = signed_in {
            return adopt_legacy_desktop_folder(data_dir, user)
                .map(|moved| moved.into_iter().collect());
        }
        return Ok(Vec::new());
    }
    let mut moved = Vec::new();
    let local = workspace_folder(data_dir, &ProfileWorkspace::Local, LOCAL_MEMBERSHIP);
    if let Some(step) = move_folder(&data_dir.join("profiles").join("local"), &local)? {
        moved.push(step);
    }
    moved.extend(move_organization_memberships(data_dir)?);
    let desktop = legacy_desktop_folder(data_dir);
    let desktop_target = match signed_in {
        Some(user) => workspace_folder(data_dir, &ProfileWorkspace::LegacyPersonal, user),
        None => local,
    };
    if let Some(step) = move_folder(&desktop, &desktop_target)? {
        moved.push(step);
    }
    write_marker(
        &marker,
        &Marker {
            moved: moved.clone(),
        },
    )?;
    Ok(moved)
}

/// A hosted computer has its own bound data directory. Preserve its old
/// computer/account folder before the guest opens the current profile layout.
pub fn move_legacy_cloud_folder(
    data_dir: &Path,
    computer: &str,
    account: &str,
) -> Result<(), EngineError> {
    let old = data_dir
        .join("orgs")
        .join(crate::profile::sanitize_path_id(computer))
        .join(crate::profile::sanitize_path_id(account));
    let profile = crate::EngineProfile::legacy_personal(data_dir, account);
    if std::fs::symlink_metadata(&old).is_ok_and(|m| m.is_dir())
        && std::fs::symlink_metadata(profile.store_root()).is_ok()
    {
        return Err(EngineError::Other(
            "cloud_profile_migration_target_exists".into(),
        ));
    }
    move_folder(&old, profile.store_root())?;
    Ok(())
}

/// The first account to open its personal workspace adopts the old desktop
/// folder if it is still in place.
pub fn adopt_legacy_desktop_folder(
    data_dir: &Path,
    user: &str,
) -> Result<Option<(PathBuf, PathBuf)>, EngineError> {
    let target = workspace_folder(data_dir, &ProfileWorkspace::LegacyPersonal, user);
    move_folder(&legacy_desktop_folder(data_dir), &target)
}

fn move_organization_memberships(data_dir: &Path) -> Result<Vec<(PathBuf, PathBuf)>, EngineError> {
    let mut moved = Vec::new();
    for org in real_dirs(&data_dir.join("orgs"))? {
        let Some(org_id) = file_name(&org) else {
            continue;
        };
        if org_id == LEGACY_DEV_ORG {
            continue;
        }
        let workspace = ProfileWorkspace::Organization(org_id);
        for user in real_dirs(&org)? {
            for membership in real_dirs(&user.join("memberships"))? {
                let Some(membership_id) = file_name(&membership) else {
                    continue;
                };
                let target = workspace_folder(data_dir, &workspace, &membership_id);
                if let Some(step) = move_folder(&membership, &target)? {
                    moved.push(step);
                }
            }
        }
    }
    Ok(moved)
}

/// Rename `from` to `to` and leave a pointer at `from`. Does nothing when
/// `from` is not a real directory (missing, or already a pointer) or `to`
/// already exists.
fn move_folder(from: &Path, to: &Path) -> Result<Option<(PathBuf, PathBuf)>, EngineError> {
    match std::fs::symlink_metadata(from) {
        Ok(metadata) if metadata.is_dir() => {}
        Ok(_) => return Ok(None),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    }
    if std::fs::symlink_metadata(to).is_ok() {
        tracing::warn!(
            from = %from.display(),
            to = %to.display(),
            "workspace folder already exists; leaving the old folder in place"
        );
        return Ok(None);
    }
    if let Some(parent) = to.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::rename(from, to).map_err(|error| {
        EngineError::Other(format!(
            "could not move {} to {}: {error}",
            from.display(),
            to.display()
        ))
    })?;
    if let Err(error) = leave_pointer(from, to) {
        // The data is already in its new place; a missing pointer only loses
        // the breadcrumb.
        tracing::warn!(%error, from = %from.display(), "could not leave a pointer to the moved folder");
    }
    tracing::info!(from = %from.display(), to = %to.display(), "moved profile folder into its workspace folder");
    Ok(Some((from.to_path_buf(), to.to_path_buf())))
}

#[cfg(unix)]
fn leave_pointer(from: &Path, to: &Path) -> std::io::Result<()> {
    std::os::unix::fs::symlink(to, from)
}

#[cfg(not(unix))]
fn leave_pointer(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::write(from, format!("Moved to {}\n", to.display()))
}

/// Where the pointer at `from` leads, if `from` was moved.
pub fn pointer_target(from: &Path) -> Option<PathBuf> {
    let metadata = std::fs::symlink_metadata(from).ok()?;
    if metadata.file_type().is_symlink() {
        return std::fs::read_link(from).ok();
    }
    if metadata.is_file() {
        let text = std::fs::read_to_string(from).ok()?;
        return text.trim().strip_prefix("Moved to ").map(PathBuf::from);
    }
    None
}

fn real_dirs(dir: &Path) -> Result<Vec<PathBuf>, EngineError> {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error.into()),
    };
    let mut dirs = Vec::new();
    for entry in entries {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            dirs.push(entry.path());
        }
    }
    dirs.sort();
    Ok(dirs)
}

fn file_name(path: &Path) -> Option<String> {
    path.file_name()?.to_str().map(str::to_owned)
}

fn write_marker(path: &Path, marker: &Marker) -> Result<(), EngineError> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut bytes = serde_json::to_vec_pretty(marker)
        .map_err(|error| EngineError::Other(format!("serialize workspace move: {error}")))?;
    bytes.push(b'\n');
    let temp = path.with_extension(format!("tmp-{}", std::process::id()));
    std::fs::write(&temp, bytes)?;
    std::fs::rename(&temp, path)?;
    Ok(())
}

#[cfg(test)]
mod tests;
