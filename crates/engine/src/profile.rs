//! Workspace profile identity and storage boundaries.
//!
//! Every runtime opens one workspace folder,
//! `{data_dir}/workspaces/<workspace>/<membership>/` (docs/adr/0001). Stores,
//! journals, and uploads live there. Repositories, worktrees, UI settings,
//! local agent logins, and the device id stay device-scoped.

use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use uuid::Uuid;
use zuse_protocol::WorkspaceScope;
use zuse_protocol::workspace_account::WorkspaceId;

use crate::EngineError;

const LOCAL_PROFILE_FILE: &str = "local-profile.json";
const LEGACY_UPLOADS_DIR: &str = "uploads";
const LEGACY_UPLOADS_OWNER_FILE: &str = "legacy-uploads-owner.json";
/// Where every workspace folder lives under the data dir.
pub const WORKSPACES_DIR: &str = "workspaces";
/// The membership folder of the signed-out workspace.
pub(crate) const LOCAL_MEMBERSHIP: &str = "local";
/// The identity older desktop builds stored their only folder under.
pub(crate) const LEGACY_DEV_ORG: &str = "dev-org";
pub(crate) const LEGACY_DEV_USER: &str = "dev-user";

pub(crate) fn desktop_profile_id(path: &Path) -> String {
    use sha2::{Digest, Sha256};
    format!("{:x}", Sha256::digest(path.to_string_lossy().as_bytes()))
}

/// The workspace a runtime's folder belongs to.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ProfileWorkspace {
    /// Signed out: the one workspace that only exists on this computer.
    Local,
    /// A signed-in account's legacy personal space ([`WorkspaceId::LegacyPersonal`]).
    LegacyPersonal,
    /// An organization workspace, by organization id.
    Organization(String),
    /// A cloud computer's runtime, by the workspace id its bootstrap names.
    /// Its folder keeps the path computers already store their chats under.
    Hosted(String),
}

impl ProfileWorkspace {
    pub fn from_id(id: &WorkspaceId) -> Self {
        match id {
            WorkspaceId::LegacyPersonal => Self::LegacyPersonal,
            WorkspaceId::Organization(org) => Self::Organization(org.clone()),
        }
    }

    /// The folder name under `workspaces/`: `local`, `personal`, or `org_<id>`.
    pub fn folder_key(&self) -> String {
        match self {
            Self::Local => "local".into(),
            Self::LegacyPersonal => WorkspaceId::LEGACY_PERSONAL.into(),
            Self::Organization(org) => format!("org_{}", sanitize_path_id(org)),
            Self::Hosted(id) => format!("hosted_{}", sanitize_path_id(id)),
        }
    }

    /// The id this workspace's rows are owned by: `local`, `personal`, or
    /// the organization id.
    pub fn owner_id(&self) -> &str {
        match self {
            Self::Local => "local",
            Self::LegacyPersonal => WorkspaceId::LEGACY_PERSONAL,
            Self::Organization(org) | Self::Hosted(org) => org,
        }
    }

    pub fn organization_id(&self) -> Option<&str> {
        match self {
            Self::Organization(org) => Some(org),
            _ => None,
        }
    }
}

/// A resolved, immutable identity and storage boundary for one engine runtime.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EngineProfile {
    workspace: ProfileWorkspace,
    membership: String,
    device_root: PathBuf,
    store_root: PathBuf,
    uploads_root: PathBuf,
    user_id: String,
    durable_command_commits: bool,
    managed_recovery: bool,
    preparation_pending: bool,
}

impl EngineProfile {
    /// The folder for `membership` in `workspace`,
    /// `{data_dir}/workspaces/<workspace>/<membership>/`, acted in by
    /// `user_id` (the stable local id when signed out).
    pub fn new(
        data_dir: &Path,
        workspace: ProfileWorkspace,
        membership: &str,
        user_id: &str,
    ) -> Self {
        let store_root = workspace_folder(data_dir, &workspace, membership);
        Self {
            workspace,
            membership: membership.to_owned(),
            device_root: data_dir.to_path_buf(),
            uploads_root: store_root.join("uploads"),
            store_root,
            user_id: user_id.to_owned(),
            durable_command_commits: false,
            managed_recovery: false,
            preparation_pending: false,
        }
    }

    /// The signed-out workspace (`workspaces/local/local`), acted in by this
    /// installation's stable local identity.
    pub fn local(data_dir: &Path) -> Result<Self, EngineError> {
        let profile_id = load_or_create_local_profile_id(data_dir)?;
        Ok(Self::new(
            data_dir,
            ProfileWorkspace::Local,
            LOCAL_MEMBERSHIP,
            &profile_id,
        ))
    }

    /// A cloud computer's runtime: `{data_dir}/orgs/<workspace>/<account>/`,
    /// where computers already keep their chats.
    pub fn hosted(data_dir: &Path, workspace_id: &str, account_id: &str) -> Self {
        let store_root = data_dir
            .join("orgs")
            .join(sanitize_path_id(workspace_id))
            .join(sanitize_path_id(account_id));
        Self {
            workspace: ProfileWorkspace::Hosted(workspace_id.to_owned()),
            membership: account_id.to_owned(),
            device_root: data_dir.to_path_buf(),
            uploads_root: store_root.join("uploads"),
            store_root,
            user_id: account_id.to_owned(),
            durable_command_commits: false,
            managed_recovery: false,
            preparation_pending: false,
        }
    }

    /// A signed-in account's legacy personal space. Each account has its own
    /// folder, keyed by its user id, so it is the account's membership.
    pub fn legacy_personal(data_dir: &Path, user_id: &str) -> Self {
        Self::new(data_dir, ProfileWorkspace::LegacyPersonal, user_id, user_id)
    }

    /// The (workspace, membership) an account selects to open this folder;
    /// `None` for the local workspace, which is open while signed out.
    pub(crate) fn selection(&self) -> Option<(String, String)> {
        (self.workspace != ProfileWorkspace::Local).then(|| {
            (
                self.workspace.owner_id().to_owned(),
                self.membership.clone(),
            )
        })
    }

    /// The server-verified membership of an organization workspace.
    pub(crate) fn membership_id(&self) -> Option<String> {
        self.workspace
            .organization_id()
            .map(|_| self.membership.clone())
    }

    /// Hosted admission receipts require the command queue/claims to reach stable storage.
    pub fn with_durable_command_commits(mut self) -> Self {
        self.durable_command_commits = true;
        self
    }
    /// Managed computers recover receipts and retained context, never blindly
    /// redispatch the last prompt after an uncertain process interruption.
    pub fn with_managed_recovery(mut self) -> Self {
        self.managed_recovery = true;
        self
    }
    pub(crate) fn managed_recovery(&self) -> bool {
        self.managed_recovery
    }
    pub fn with_preparation_pending(mut self) -> Self {
        self.preparation_pending = true;
        self
    }
    pub(crate) fn preparation_pending(&self) -> bool {
        self.preparation_pending
    }
    pub(crate) fn durable_command_commits(&self) -> bool {
        self.durable_command_commits
    }

    /// Creator provenance exists only in organization workspaces, which carry
    /// a server-verified membership.
    pub(crate) fn chat_ownership(&self) -> Option<zuse_protocol::ChatOwnership> {
        Some(zuse_protocol::ChatOwnership {
            workspace_id: self.workspace.organization_id()?.to_owned(),
            creator_user_id: self.user_id.clone(),
            creator_membership_id: self.membership.clone(),
        })
    }

    /// Every runtime keeps its data on this computer; the protocol still
    /// reports a scope for older clients (see [`WorkspaceScope`]).
    pub fn scope(&self) -> WorkspaceScope {
        WorkspaceScope::Local
    }

    pub fn workspace(&self) -> &ProfileWorkspace {
        &self.workspace
    }

    pub fn device_root(&self) -> &Path {
        &self.device_root
    }

    pub fn store_root(&self) -> &Path {
        &self.store_root
    }

    pub fn uploads_root(&self) -> &Path {
        &self.uploads_root
    }

    /// The owning workspace's id: `local`, `personal`, or the organization id.
    pub fn org_id(&self) -> &str {
        self.workspace.owner_id()
    }

    pub fn user_id(&self) -> &str {
        &self.user_id
    }

    /// Claim the historical device-global uploads cache for one account.
    ///
    /// Legacy transcript entries persist absolute paths under `{data_dir}/uploads`,
    /// so moving the directory would break them. The first account to open its
    /// legacy personal space after upgrade becomes its durable owner and may
    /// read it as a compatibility fallback. New writes always use
    /// [`Self::uploads_root`], and other accounts never receive the fallback root.
    pub(crate) fn claim_legacy_uploads_root(&self) -> Result<Option<PathBuf>, EngineError> {
        if self.workspace != ProfileWorkspace::LegacyPersonal {
            return Ok(None);
        }

        let legacy_root = self.device_root.join(LEGACY_UPLOADS_DIR);
        let metadata = match std::fs::metadata(&legacy_root) {
            Ok(metadata) => metadata,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(err) => return Err(err.into()),
        };
        if !metadata.is_dir() {
            return Err(EngineError::Other(format!(
                "invalid legacy uploads cache {}: expected a directory",
                legacy_root.display()
            )));
        }

        let owner_path = self.device_root.join(LEGACY_UPLOADS_OWNER_FILE);
        let expected = LegacyUploadsOwner {
            org_id: self.org_id().to_owned(),
            user_id: self.user_id.clone(),
        };
        let owner = match read_legacy_uploads_owner(&owner_path) {
            Ok(owner) if owner.org_id == LEGACY_DEV_ORG && owner.user_id == LEGACY_DEV_USER => {
                // Older desktop builds claimed it for their one shared folder,
                // which now belongs to the first account to open its personal
                // space (see `workspace_folders`).
                replace_legacy_uploads_owner(&owner_path, &expected)?;
                read_legacy_uploads_owner(&owner_path).map_err(ProfileReadError::into_engine)?
            }
            Ok(owner) => owner,
            Err(ProfileReadError::Missing) => {
                publish_legacy_uploads_owner(&owner_path, &expected)?;
                read_legacy_uploads_owner(&owner_path).map_err(ProfileReadError::into_engine)?
            }
            Err(ProfileReadError::Engine(err)) => return Err(err),
        };

        Ok((owner == expected).then_some(legacy_root))
    }
}

/// `{data_dir}/workspaces/<workspace>/<membership>`.
pub(crate) fn workspace_folder(
    data_dir: &Path,
    workspace: &ProfileWorkspace,
    membership: &str,
) -> PathBuf {
    data_dir
        .join(WORKSPACES_DIR)
        .join(workspace.folder_key())
        .join(sanitize_path_id(membership))
}

fn replace_legacy_uploads_owner(
    path: &Path,
    owner: &LegacyUploadsOwner,
) -> Result<(), EngineError> {
    let mut bytes = serde_json::to_vec_pretty(owner)
        .map_err(|err| EngineError::Other(format!("serialize legacy uploads owner: {err}")))?;
    bytes.push(b'\n');
    let temp_path = path.with_file_name(format!(
        ".{LEGACY_UPLOADS_OWNER_FILE}.tmp-{}-{}",
        std::process::id(),
        Uuid::new_v4()
    ));
    let result = (|| -> Result<(), EngineError> {
        let mut temp = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp_path)?;
        temp.write_all(&bytes)?;
        temp.sync_all()?;
        std::fs::rename(&temp_path, path)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temp_path);
    }
    result
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LocalProfileFile {
    id: Uuid,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LegacyUploadsOwner {
    org_id: String,
    user_id: String,
}

fn load_or_create_local_profile_id(data_dir: &Path) -> Result<String, EngineError> {
    std::fs::create_dir_all(data_dir)?;
    let path = data_dir.join(LOCAL_PROFILE_FILE);
    match read_local_profile_id(&path) {
        Ok(id) => return Ok(id),
        Err(ProfileReadError::Missing) => {}
        Err(ProfileReadError::Engine(err)) => return Err(err),
    }

    let id = Uuid::new_v4();
    let mut bytes = serde_json::to_vec_pretty(&LocalProfileFile { id })
        .map_err(|err| EngineError::Other(format!("serialize local profile: {err}")))?;
    bytes.push(b'\n');

    // Publish a fully-written same-directory file without replacing a profile
    // another process may have created concurrently.
    let temp_path = data_dir.join(format!(
        ".{LOCAL_PROFILE_FILE}.tmp-{}-{}",
        std::process::id(),
        Uuid::new_v4()
    ));
    let write_result = (|| -> Result<(), EngineError> {
        let mut temp = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp_path)?;
        temp.write_all(&bytes)?;
        temp.sync_all()?;
        Ok(())
    })();
    if let Err(err) = write_result {
        let _ = std::fs::remove_file(&temp_path);
        return Err(err);
    }

    let publish_result = std::fs::hard_link(&temp_path, &path);
    let _ = std::fs::remove_file(&temp_path);
    match publish_result {
        Ok(()) => Ok(id.to_string()),
        Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
            read_local_profile_id(&path).map_err(ProfileReadError::into_engine)
        }
        Err(err) => Err(err.into()),
    }
}

enum ProfileReadError {
    Missing,
    Engine(EngineError),
}

impl ProfileReadError {
    fn into_engine(self) -> EngineError {
        match self {
            Self::Missing => EngineError::Other("local profile disappeared during creation".into()),
            Self::Engine(err) => err,
        }
    }
}

fn read_local_profile_id(path: &Path) -> Result<String, ProfileReadError> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Err(ProfileReadError::Missing);
        }
        Err(err) => return Err(ProfileReadError::Engine(err.into())),
    };
    let profile: LocalProfileFile = serde_json::from_slice(&bytes).map_err(|err| {
        ProfileReadError::Engine(EngineError::Other(format!(
            "invalid local profile {}: {err}",
            path.display()
        )))
    })?;
    if profile.id.is_nil() {
        return Err(ProfileReadError::Engine(EngineError::Other(format!(
            "invalid local profile {}: id must not be nil",
            path.display()
        ))));
    }
    Ok(profile.id.to_string())
}

fn read_legacy_uploads_owner(path: &Path) -> Result<LegacyUploadsOwner, ProfileReadError> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Err(ProfileReadError::Missing);
        }
        Err(err) => return Err(ProfileReadError::Engine(err.into())),
    };
    serde_json::from_slice(&bytes).map_err(|err| {
        ProfileReadError::Engine(EngineError::Other(format!(
            "invalid legacy uploads owner {}: {err}",
            path.display()
        )))
    })
}

fn publish_legacy_uploads_owner(
    path: &Path,
    owner: &LegacyUploadsOwner,
) -> Result<(), EngineError> {
    let mut bytes = serde_json::to_vec_pretty(owner)
        .map_err(|err| EngineError::Other(format!("serialize legacy uploads owner: {err}")))?;
    bytes.push(b'\n');
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(LEGACY_UPLOADS_OWNER_FILE);
    let temp_path = path.with_file_name(format!(
        ".{file_name}.tmp-{}-{}",
        std::process::id(),
        Uuid::new_v4()
    ));
    let write_result = (|| -> Result<(), EngineError> {
        let mut temp = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp_path)?;
        temp.write_all(&bytes)?;
        temp.sync_all()?;
        Ok(())
    })();
    if let Err(err) = write_result {
        let _ = std::fs::remove_file(&temp_path);
        return Err(err);
    }

    let publish_result = std::fs::hard_link(&temp_path, path);
    let _ = std::fs::remove_file(&temp_path);
    match publish_result {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
        Err(err) => Err(err.into()),
    }
}

/// Filesystem-safe form of an org, user, or membership id.
pub(crate) fn sanitize_path_id(id: &str) -> String {
    id.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hosted_profile_preserves_enrolled_paths_without_fabricating_membership() {
        let dir = tempfile::tempdir().unwrap();
        let profile = EngineProfile::hosted(dir.path(), "computer", "account");
        assert_eq!(
            profile.store_root(),
            dir.path().join("orgs/computer/account")
        );
        assert_eq!(
            profile.uploads_root(),
            dir.path().join("orgs/computer/account/uploads")
        );
        assert_eq!(profile.user_id(), "account");
        assert!(profile.chat_ownership().is_none());
    }

    #[test]
    fn only_organization_workspaces_stamp_ownership() {
        let root = tempfile::tempdir().unwrap();
        assert!(
            EngineProfile::local(root.path())
                .unwrap()
                .chat_ownership()
                .is_none()
        );
        assert!(
            EngineProfile::legacy_personal(root.path(), "user")
                .chat_ownership()
                .is_none()
        );
        let profile = EngineProfile::new(
            root.path(),
            ProfileWorkspace::Organization("org".into()),
            "membership-current",
            "user",
        );
        assert_eq!(
            profile.chat_ownership(),
            Some(zuse_protocol::ChatOwnership {
                workspace_id: "org".into(),
                creator_user_id: "user".into(),
                creator_membership_id: "membership-current".into()
            })
        );
    }

    #[test]
    fn every_workspace_and_membership_has_its_own_folder() {
        let root = tempfile::tempdir().unwrap();
        let org = |org: &str, membership: &str| {
            EngineProfile::new(
                root.path(),
                ProfileWorkspace::Organization(org.into()),
                membership,
                "alice",
            )
        };
        assert_eq!(
            org("org_01ABC", "m1").store_root(),
            root.path().join("workspaces/org_org_01ABC/m1")
        );
        assert_ne!(
            org("org-a", "m1").store_root(),
            org("org-a", "m2").store_root()
        );
        assert_ne!(
            org("org-a", "m1").store_root(),
            org("org-b", "m1").store_root()
        );
        let alice = EngineProfile::legacy_personal(root.path(), "user_alice");
        let bob = EngineProfile::legacy_personal(root.path(), "user_bob");
        assert_eq!(
            alice.store_root(),
            root.path().join("workspaces/personal/user_alice")
        );
        assert_ne!(alice.store_root(), bob.store_root());
        let local = EngineProfile::local(root.path()).unwrap();
        assert_eq!(
            local.store_root(),
            root.path().join("workspaces/local/local")
        );
        assert_eq!(local.uploads_root(), local.store_root().join("uploads"));
        assert_eq!(local.scope(), WorkspaceScope::Local);
        assert_eq!(org("org-a", "m1").org_id(), "org-a");
        assert_eq!(alice.org_id(), "personal");
    }

    #[test]
    fn hosted_profile_preserves_enrolled_storage() {
        let root = tempfile::tempdir().unwrap();
        let profile = EngineProfile::hosted(root.path(), "computer-1", "organization:team");
        assert_eq!(
            profile.store_root(),
            root.path().join("orgs/computer-1/organization_team")
        );
        assert_eq!(profile.uploads_root(), profile.store_root().join("uploads"));
        assert_eq!(profile.org_id(), "computer-1");
        assert_eq!(profile.user_id(), "organization:team");
        assert!(profile.chat_ownership().is_none());
    }

    #[test]
    fn local_profile_id_is_stable_and_not_the_dev_identity() {
        let dir = tempfile::tempdir().unwrap();
        let first = EngineProfile::local(dir.path()).unwrap();
        let second = EngineProfile::local(dir.path()).unwrap();

        assert!(!first.user_id().is_empty());
        assert_ne!(first.user_id(), "dev-user");
        assert_eq!(first.user_id(), second.user_id());
        assert!(Uuid::parse_str(first.user_id()).is_ok());
    }

    #[test]
    fn legacy_uploads_are_claimed_by_only_one_account() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("uploads")).unwrap();
        let first = EngineProfile::legacy_personal(dir.path(), "user-a");
        let second = EngineProfile::legacy_personal(dir.path(), "user-b");
        let org = EngineProfile::new(
            dir.path(),
            ProfileWorkspace::Organization("org".into()),
            "m",
            "user-a",
        );

        assert_eq!(org.claim_legacy_uploads_root().unwrap(), None);
        assert_eq!(
            first.claim_legacy_uploads_root().unwrap(),
            Some(dir.path().join("uploads"))
        );
        assert_eq!(second.claim_legacy_uploads_root().unwrap(), None);
        assert_eq!(
            first.claim_legacy_uploads_root().unwrap(),
            Some(dir.path().join("uploads"))
        );
    }

    #[test]
    fn the_old_desktop_claim_passes_to_the_first_personal_space() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("uploads")).unwrap();
        std::fs::write(
            dir.path().join(LEGACY_UPLOADS_OWNER_FILE),
            r#"{"orgId":"dev-org","userId":"dev-user"}"#,
        )
        .unwrap();
        let first = EngineProfile::legacy_personal(dir.path(), "user-a");
        let second = EngineProfile::legacy_personal(dir.path(), "user-b");
        assert_eq!(
            first.claim_legacy_uploads_root().unwrap(),
            Some(dir.path().join("uploads"))
        );
        assert_eq!(second.claim_legacy_uploads_root().unwrap(), None);
    }
}
