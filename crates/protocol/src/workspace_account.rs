//! Workspace ownership is independent of local/synced execution mode.
//! Every account works inside a workspace: see docs/adr/0001.
use serde::{Deserialize, Serialize};

pub const WORKSPACE_PLAN_REQUIRED: &str = "workspace_plan_required";

/// The engine's reply when the cloud has team workspaces turned off. Clients
/// match it to hide workspace creation instead of showing an error.
pub const WORKSPACES_UNAVAILABLE: &str = "Team workspaces aren't available on this server yet.";

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum WorkspaceRole {
    Owner,
    Admin,
    /// A member who may also edit the workspace machine recipe, environment
    /// setup and shared secrets. No billing or member management.
    Developer,
    Billing,
    Member,
}

impl WorkspaceRole {
    pub fn parse(slug: &str) -> Option<Self> {
        match slug {
            "owner" => Some(Self::Owner),
            "admin" => Some(Self::Admin),
            "developer" => Some(Self::Developer),
            "billing" => Some(Self::Billing),
            "member" => Some(Self::Member),
            _ => None,
        }
    }
    pub fn can_manage(self) -> bool {
        matches!(self, Self::Owner | Self::Admin)
    }
    pub fn can_bill(self) -> bool {
        self.can_manage() || self == Self::Billing
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Owner => "owner",
            Self::Admin => "admin",
            Self::Developer => "developer",
            Self::Billing => "billing",
            Self::Member => "member",
        }
    }
    /// Machine recipe, environment setup and shared secrets of the workspace.
    pub fn can_edit_environment(self) -> bool {
        self.can_manage() || self == Self::Developer
    }
    pub fn can_run(self) -> bool {
        self != Self::Billing
    }
    pub fn billable_seat(self) -> bool {
        self.can_run()
    }
}

/// The id a workspace is addressed by, in requests and in workspace lists.
///
/// Every account works inside a workspace (docs/adr/0001). Accounts that
/// existed before that still own data under their account id; until each is
/// migrated into an organization, that space is addressed as the legacy
/// workspace [`WorkspaceId::LEGACY_PERSONAL`].
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum WorkspaceId {
    /// The signed-in account's pre-workspace space, owned by its account id.
    LegacyPersonal,
    Organization(String),
}

impl WorkspaceId {
    pub const LEGACY_PERSONAL: &'static str = "personal";
    const ORGANIZATION_PREFIX: &'static str = "organization:";

    /// Parse a workspace header or list id: `personal`, `organization:<id>`,
    /// or a bare organization id as workspace lists return it.
    pub fn parse(value: &str) -> Option<Self> {
        if value == Self::LEGACY_PERSONAL {
            return Some(Self::LegacyPersonal);
        }
        let id = value
            .strip_prefix(Self::ORGANIZATION_PREFIX)
            .unwrap_or(value);
        (!id.is_empty()
            && id.len() <= 128
            && id
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-'))
        .then(|| Self::Organization(id.to_owned()))
    }

    /// The `x-zuse-workspace` header value naming this workspace.
    pub fn header_value(&self) -> String {
        match self {
            Self::LegacyPersonal => Self::LEGACY_PERSONAL.to_owned(),
            Self::Organization(id) => format!("{}{id}", Self::ORGANIZATION_PREFIX),
        }
    }

    pub fn organization_id(&self) -> Option<&str> {
        match self {
            Self::LegacyPersonal => None,
            Self::Organization(id) => Some(id),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ChatOwnership {
    pub workspace_id: String,
    pub creator_user_id: String,
    pub creator_membership_id: String,
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn workspace_ids_round_trip_through_headers_and_list_ids() {
        let org = WorkspaceId::parse("organization:org_01ABC").unwrap();
        assert_eq!(org, WorkspaceId::Organization("org_01ABC".into()));
        assert_eq!(WorkspaceId::parse("org_01ABC"), Some(org.clone()));
        assert_eq!(org.header_value(), "organization:org_01ABC");
        assert_eq!(org.organization_id(), Some("org_01ABC"));

        let legacy = WorkspaceId::parse("personal").unwrap();
        assert_eq!(legacy, WorkspaceId::LegacyPersonal);
        assert_eq!(legacy.header_value(), "personal");
        assert_eq!(legacy.organization_id(), None);

        for bad in [
            "",
            "organization:",
            "organization:a b",
            "org/1",
            &"x".repeat(129),
        ] {
            assert_eq!(WorkspaceId::parse(bad), None, "{bad:?}");
        }
    }
    #[test]
    fn billing_members_do_not_receive_content_or_seats() {
        assert!(WorkspaceRole::Billing.can_bill());
        assert!(!WorkspaceRole::Billing.can_run());
        assert!(!WorkspaceRole::Billing.billable_seat());
        assert!(WorkspaceRole::Owner.can_manage());
        assert!(!WorkspaceRole::Member.can_bill());
        assert!(WorkspaceRole::parse("unknown").is_none());
    }
    #[test]
    fn developers_run_chats_and_edit_the_environment_only() {
        let developer = WorkspaceRole::parse("developer").unwrap();
        assert_eq!(developer, WorkspaceRole::Developer);
        assert_eq!(developer.as_str(), "developer");
        assert_eq!(serde_json::to_value(developer).unwrap(), "developer");
        assert!(developer.can_run());
        assert!(developer.billable_seat());
        assert!(developer.can_edit_environment());
        assert!(!developer.can_manage());
        assert!(!developer.can_bill());
        for role in [WorkspaceRole::Owner, WorkspaceRole::Admin] {
            assert!(role.can_edit_environment());
        }
        for role in [WorkspaceRole::Member, WorkspaceRole::Billing] {
            assert!(!role.can_edit_environment());
        }
        for role in [
            WorkspaceRole::Owner,
            WorkspaceRole::Admin,
            WorkspaceRole::Developer,
            WorkspaceRole::Billing,
            WorkspaceRole::Member,
        ] {
            assert_eq!(WorkspaceRole::parse(role.as_str()), Some(role));
        }
    }
}
