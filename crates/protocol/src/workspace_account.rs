//! Workspace ownership is independent of local/synced execution mode.
use serde::{Deserialize, Serialize};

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
