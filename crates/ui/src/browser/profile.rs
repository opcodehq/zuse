//! Stable device-local browser storage, independent of chats and repositories.
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use zuse_protocol::{AuthState, WorkspaceScope};

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct BrowserProfile {
    pub root: PathBuf,
}

impl BrowserProfile {
    /// Native account profiles already include workspace, user and membership
    /// in their immutable runtime identity. Never reuse the historical local
    /// cookie store merely because their execution mode is still Local.
    pub fn for_runtime_profile(data_dir: &Path, profile_id: Option<&str>) -> Option<Self> {
        let profile_id = profile_id
            .filter(|id| id.len() == 64 && id.bytes().all(|byte| byte.is_ascii_hexdigit()))?;
        Some(Self::new(data_dir, &["workspace-runtime", profile_id]))
    }
    pub fn for_workspace(
        data_dir: &Path,
        scope: Option<WorkspaceScope>,
        auth: Option<&AuthState>,
        local_device_id: Option<&str>,
    ) -> Option<Self> {
        let scope = scope?;
        let scope_key = match scope {
            WorkspaceScope::Local => "local",
            WorkspaceScope::Synced => "synced",
            WorkspaceScope::Development => "development",
        };
        match scope {
            WorkspaceScope::Local => Some(Self::new(data_dir, &[scope_key, local_device_id?])),
            WorkspaceScope::Synced | WorkspaceScope::Development => {
                let AuthState::SignedIn { user, org_id } = auth? else {
                    return None;
                };
                Some(Self::new(
                    data_dir,
                    &[scope_key, &user.id, org_id.as_deref().unwrap_or("")],
                ))
            }
        }
    }

    fn new(data_dir: &Path, identity: &[&str]) -> Self {
        let mut hash = Sha256::new();
        hash.update(b"zuse-browser-profile-v1");
        for part in identity {
            hash.update((part.len() as u64).to_le_bytes());
            hash.update(part.as_bytes());
        }
        // Resolve aliases so windows using the same installation share a store.
        let data_dir = data_dir.canonicalize().unwrap_or_else(|_| {
            std::path::absolute(data_dir).unwrap_or_else(|_| data_dir.to_path_buf())
        });
        Self {
            root: data_dir
                .join("browser")
                .join(format!("{:x}", hash.finalize())),
        }
    }

    #[cfg(any(target_os = "macos", test))]
    pub fn data_store_identifier(&self) -> [u8; 16] {
        // Include the installation directory: fixtures and alternative data roots
        // must never open a real user's WKWebsiteDataStore.
        let mut hash = Sha256::new();
        hash.update(b"zuse-wkwebsite-data-store-v1");
        hash.update(self.root.as_os_str().as_encoded_bytes());
        let mut id: [u8; 16] = hash.finalize()[..16].try_into().unwrap();
        id[6] = (id[6] & 0x0f) | 0x80; // UUID v8, application-defined hash.
        id[8] = (id[8] & 0x3f) | 0x80;
        id
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runtime_cookie_stores_follow_membership_identity_and_preserve_legacy_local() {
        let data = tempfile::tempdir().unwrap();
        let id = |identity: &str| format!("{:x}", Sha256::digest(identity.as_bytes()));
        let alice = id("alice:workspace-one:membership-one");
        let original = BrowserProfile::for_runtime_profile(data.path(), Some(&alice)).unwrap();
        assert_eq!(
            original,
            BrowserProfile::for_runtime_profile(data.path(), Some(&alice)).unwrap()
        );
        for identity in [
            "bob:workspace-one:membership-two",
            "alice:workspace-two:membership-three",
            "alice:workspace-one:membership-reinvited",
        ] {
            let next =
                BrowserProfile::for_runtime_profile(data.path(), Some(&id(identity))).unwrap();
            assert_ne!(original.root, next.root);
            assert_ne!(
                original.data_store_identifier(),
                next.data_store_identifier()
            );
        }
        let legacy = BrowserProfile::for_workspace(
            data.path(),
            Some(WorkspaceScope::Local),
            None,
            Some("device"),
        )
        .unwrap();
        assert_eq!(
            legacy,
            BrowserProfile::new(data.path(), &["local", "device"])
        );
        assert_ne!(original.root, legacy.root);
        assert_ne!(
            original.data_store_identifier(),
            legacy.data_store_identifier()
        );
        assert!(BrowserProfile::for_runtime_profile(data.path(), None).is_none());
        assert!(BrowserProfile::for_runtime_profile(data.path(), Some("unresolved")).is_none());
    }

    #[test]
    fn identity_is_stable_and_scoped_to_account_organization_and_installation() {
        let root = tempfile::tempdir().unwrap();
        let make = |parts: &[&str]| BrowserProfile::new(root.path(), parts);
        let a = make(&["synced", "user-a", "org-a"]);
        assert_eq!(a, make(&["synced", "user-a", "org-a"]));
        for parts in [
            ["synced", "user-b", "org-a"],
            ["synced", "user-a", "org-b"],
            ["development", "user-a", "org-a"],
        ] {
            let b = make(&parts);
            assert_ne!(a.root, b.root);
            assert_ne!(a.data_store_identifier(), b.data_store_identifier());
        }
        let other = tempfile::tempdir().unwrap();
        let b = BrowserProfile::new(other.path(), &["synced", "user-a", "org-a"]);
        assert_ne!(a.data_store_identifier(), b.data_store_identifier());
        assert_ne!(make(&["ab", "c"]), make(&["a", "bc"]));
        assert!(
            make(&["../../outside"])
                .root
                .starts_with(root.path().canonicalize().unwrap().join("browser"))
        );
    }

    #[test]
    fn authenticated_profiles_follow_user_and_organization_not_device() {
        let root = tempfile::tempdir().unwrap();
        let make = |user: &str, org: Option<&str>, device: &str, scope| {
            let auth = AuthState::SignedIn {
                user: zuse_protocol::UserProfile {
                    id: user.into(),
                    email: "fixture@example.test".into(),
                    name: None,
                },
                org_id: org.map(str::to_owned),
            };
            BrowserProfile::for_workspace(root.path(), Some(scope), Some(&auth), Some(device))
                .unwrap()
        };
        let a = make("alice", Some("one"), "device-a", WorkspaceScope::Synced);
        assert_eq!(
            a,
            make("alice", Some("one"), "device-b", WorkspaceScope::Synced)
        );
        assert_ne!(
            a,
            make("bob", Some("one"), "device-a", WorkspaceScope::Synced)
        );
        assert_ne!(
            a,
            make("alice", Some("two"), "device-a", WorkspaceScope::Synced)
        );
        assert_ne!(a, make("alice", None, "device-a", WorkspaceScope::Synced));
        assert_ne!(
            a,
            make(
                "alice",
                Some("one"),
                "device-a",
                WorkspaceScope::Development
            )
        );
        assert!(
            BrowserProfile::for_workspace(
                root.path(),
                Some(WorkspaceScope::Synced),
                Some(&AuthState::SignedOut),
                Some("device-a")
            )
            .is_none()
        );
    }

    #[test]
    fn unresolved_identity_does_not_select_a_shared_persistent_profile() {
        let root = Path::new("/unused");
        assert!(BrowserProfile::for_workspace(root, None, None, None).is_none());
        assert!(
            BrowserProfile::for_workspace(root, Some(WorkspaceScope::Local), None, None).is_none()
        );
        assert!(
            BrowserProfile::for_workspace(root, Some(WorkspaceScope::Synced), None, Some("device"))
                .is_none()
        );
        let local = |device| {
            BrowserProfile::for_workspace(root, Some(WorkspaceScope::Local), None, Some(device))
        };
        assert_eq!(local("one"), local("one"));
        assert_ne!(local("one"), local("two"));
    }
}
