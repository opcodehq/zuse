//! First-launch move of the signed-in account's legacy personal space into
//! its own organization workspace (docs/adr/0001).
//!
//! When the signed-in account has no workspace selected (its legacy personal
//! space) and this computer has no record of a move for it, the engine asks
//! the cloud once, in the background, to move the space
//! (`POST /v1/workspaces/migrate-personal`). On success it records the result
//! and selects the returned workspace. The cloud refuses until it enables the
//! move, so this is inert until then. Offline or temporary refusals retry
//! later; nothing here blocks startup.
use crate::account::{Account, AccountError};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;
use zuse_protocol::entities::UserProfile;

/// Per-account record of finished moves, in the account folder.
const MARKER: &str = "personal-workspace-migration.json";
const FIRST_RETRY: Duration = Duration::from_secs(60);
const LAST_RETRY: Duration = Duration::from_secs(30 * 60);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "camelCase")]
enum Entry {
    #[serde(rename_all = "camelCase")]
    Migrated {
        organization_id: String,
        membership_id: String,
    },
    /// An operator rolled the move back; never ask again.
    Reversed,
}

/// What one attempt ended with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
    /// The space moved (now or earlier) and `organization` is selected.
    Migrated { organization: String },
    /// Nothing to do: signed out, a workspace is already selected, or this
    /// computer already recorded a move for the account.
    NotNeeded,
    /// The cloud has not enabled the move. Ask again on the next launch.
    Disabled,
    /// The cloud cannot move this account by itself yet (an operator batch
    /// will). Ask again on the next launch.
    Blocked,
    /// Offline, the cloud was unavailable, or a cloud computer is still
    /// running. Ask again soon.
    Retry,
}

fn marker_path(account_dir: &Path) -> PathBuf {
    account_dir.join(MARKER)
}
fn read_marker(account_dir: &Path) -> BTreeMap<String, Entry> {
    std::fs::read(marker_path(account_dir))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}
fn write_marker(account_dir: &Path, user: &str, entry: Entry) -> Result<(), AccountError> {
    let mut entries = read_marker(account_dir);
    entries.insert(user.to_owned(), entry);
    std::fs::create_dir_all(account_dir).map_err(|_| AccountError::Storage)?;
    let temporary = account_dir.join(format!(".{MARKER}-{}.tmp", uuid::Uuid::new_v4()));
    let bytes = serde_json::to_vec_pretty(&entries).map_err(|_| AccountError::Storage)?;
    std::fs::write(&temporary, bytes).map_err(|_| AccountError::Storage)?;
    std::fs::rename(&temporary, marker_path(account_dir)).map_err(|_| {
        let _ = std::fs::remove_file(&temporary);
        AccountError::Storage
    })
}

/// "<name>'s workspace", from the profile name or the email's local part.
pub(crate) fn workspace_name(user: &UserProfile) -> String {
    let base = user
        .name
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .or_else(|| {
            user.email
                .split('@')
                .next()
                .filter(|s| !s.trim().is_empty())
        });
    match base {
        Some(base) => {
            let suffix = "'s workspace";
            let room = 64 - suffix.chars().count();
            format!("{}{suffix}", base.chars().take(room).collect::<String>())
        }
        None => "My workspace".into(),
    }
}

/// One attempt for the signed-in account. `origin` is the cloud API origin
/// and `account_dir` the folder the account session lives in.
pub(crate) async fn run_once(
    account: &Account,
    http: &reqwest::Client,
    origin: &str,
    account_dir: &Path,
) -> Outcome {
    let Some(user) = account.status().user else {
        return Outcome::NotNeeded;
    };
    if account.selected_workspace().is_some() || read_marker(account_dir).contains_key(&user.id) {
        return Outcome::NotNeeded;
    }
    let credential = match account.credential().await {
        Ok(credential) => credential,
        Err(AccountError::SignedOut | AccountError::Changed) => return Outcome::NotNeeded,
        Err(_) => return Outcome::Retry,
    };
    if credential.subject != user.id {
        return Outcome::NotNeeded;
    }
    let response = match http
        .post(format!(
            "{}/v1/workspaces/migrate-personal",
            origin.trim_end_matches('/')
        ))
        .bearer_auth(&credential.access_token)
        .header(
            "x-zuse-workspace",
            zuse_protocol::workspace_account::WorkspaceId::LegacyPersonal.header_value(),
        )
        .json(&serde_json::json!({
            "name": workspace_name(&user),
            // Stable per account, so a retried request is the same request.
            "idempotencyKey": format!("personal-migration-{}", user.id),
        }))
        .timeout(REQUEST_TIMEOUT)
        .send()
        .await
    {
        Ok(response) => response,
        Err(_) => return Outcome::Retry,
    };
    let status = response.status();
    let body: serde_json::Value = response.json().await.unwrap_or_default();
    if !status.is_success() {
        return match (status.as_u16(), body["error"].as_str().unwrap_or("")) {
            (409, "personal_migration_reversed") => {
                match write_marker(account_dir, &user.id, Entry::Reversed) {
                    Ok(()) => Outcome::NotNeeded,
                    Err(_) => Outcome::Retry,
                }
            }
            (409, "personal_migration_computers_running") => Outcome::Retry,
            (403 | 404, _) => Outcome::Disabled,
            (408 | 429, _) => Outcome::Retry,
            (status, _) if status >= 500 => Outcome::Retry,
            _ => Outcome::Blocked,
        };
    }
    let (Some(organization), Some(membership)) = (
        body["workspace"]["id"].as_str().filter(|id| {
            matches!(
                zuse_protocol::workspace_account::WorkspaceId::parse(id),
                Some(zuse_protocol::workspace_account::WorkspaceId::Organization(
                    _
                ))
            )
        }),
        body["workspace"]["membershipId"]
            .as_str()
            .filter(|id| !id.is_empty()),
    ) else {
        return Outcome::Retry;
    };
    let organization = organization
        .strip_prefix("organization:")
        .unwrap_or(organization)
        .to_owned();
    if write_marker(
        account_dir,
        &user.id,
        Entry::Migrated {
            organization_id: organization.clone(),
            membership_id: membership.to_owned(),
        },
    )
    .is_err()
    {
        return Outcome::Retry;
    }
    // The native host follows the published selection to the new workspace.
    match account.publish_workspace_selection(
        &user.id,
        &zuse_protocol::workspace_account::WorkspaceId::Organization(organization.clone()),
        Some(membership),
    ) {
        Ok(()) => Outcome::Migrated { organization },
        // Signed out or switched while the request ran; the move stays
        // recorded and the workspace is in the switcher.
        Err(_) => Outcome::NotNeeded,
    }
}

/// Start the background move for this engine's account. Returns at once.
pub(crate) fn spawn(account: Account, data_dir: &Path) {
    let account_dir = data_dir.join("account");
    let origin = crate::api_origins::from_env().cloud;
    tokio::spawn(async move {
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(60))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        let mut changes = account.watch();
        let mut delay = FIRST_RETRY;
        // A disabled or blocked move waits for the next launch, unless
        // another account signs in.
        let mut paused_for: Option<String> = None;
        loop {
            let user = account.status().user.map(|user| user.id);
            let outcome = if user.is_some() && user == paused_for {
                Outcome::NotNeeded
            } else {
                run_once(&account, &http, &origin, &account_dir).await
            };
            match outcome {
                Outcome::Retry => {
                    tracing::debug!(?delay, "personal workspace move will retry");
                    tokio::select! {
                        _ = tokio::time::sleep(delay) => {}
                        changed = changes.changed() => if changed.is_err() { return },
                    }
                    delay = (delay * 2).min(LAST_RETRY);
                    continue;
                }
                Outcome::Disabled | Outcome::Blocked => paused_for = user,
                Outcome::Migrated { .. } | Outcome::NotNeeded => {}
            }
            delay = FIRST_RETRY;
            if changes.changed().await.is_err() {
                return;
            }
        }
    });
}

#[cfg(test)]
mod tests;
