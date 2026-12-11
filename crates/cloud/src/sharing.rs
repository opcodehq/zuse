//! Who in an organization can view or edit one shared thing. Chats keep this
//! policy in `request_config.sharingPolicy`; Drive items and Zappers use the
//! same type. A personal scope has one member, so it never consults a policy.
use crate::auth::Membership;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Permission {
    View,
    Edit,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Audience {
    /// Only the creator and members with a grant.
    Private,
    /// Every member, with `permission`; grants can raise it for one member.
    Organization,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Grant {
    pub membership_id: String,
    pub permission: Permission,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SharingPolicy {
    pub audience: Audience,
    pub permission: Permission,
    pub creator_subject: String,
    pub creator_membership_id: String,
    pub grants: Vec<Grant>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<u64>,
}

impl SharingPolicy {
    /// A new item is private to the member who created it.
    pub fn private(creator_subject: &str, creator_membership_id: &str) -> Self {
        Self {
            audience: Audience::Private,
            permission: Permission::View,
            creator_subject: creator_subject.to_owned(),
            creator_membership_id: creator_membership_id.to_owned(),
            grants: vec![],
            revision: Some(1),
        }
    }

    /// A policy naming nobody can't be evaluated, so it grants nothing.
    pub fn is_valid(&self) -> bool {
        !self.creator_subject.is_empty()
            && !self.creator_membership_id.is_empty()
            && self.grants.iter().all(|g| !g.membership_id.is_empty())
    }

    /// What one ordinary member may do. Admins are decided by the caller.
    pub fn permission_for(&self, account_id: &str, member: &Membership) -> Option<Permission> {
        if self.creator_subject == account_id && self.creator_membership_id == member.id {
            return Some(Permission::Edit);
        }
        self.grants
            .iter()
            .filter(|g| g.membership_id == member.id)
            .map(|g| g.permission)
            .chain((self.audience == Audience::Organization).then_some(self.permission))
            .max()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::{Membership, MembershipRole};

    fn member(id: &str) -> Membership {
        Membership {
            id: id.into(),
            user_id: String::new(),
            organization_id: "org".into(),
            status: "active".into(),
            role: MembershipRole {
                slug: "member".into(),
            },
        }
    }

    #[test]
    fn private_items_belong_to_their_creator_and_grantees() {
        let mut policy = SharingPolicy::private("alice", "m-alice");
        assert_eq!(
            policy.permission_for("alice", &member("m-alice")),
            Some(Permission::Edit)
        );
        assert_eq!(policy.permission_for("bob", &member("m-bob")), None);
        // Same account through another membership is not the creator.
        assert_eq!(policy.permission_for("alice", &member("m-other")), None);
        policy.grants.push(Grant {
            membership_id: "m-bob".into(),
            permission: Permission::View,
        });
        assert_eq!(
            policy.permission_for("bob", &member("m-bob")),
            Some(Permission::View)
        );
    }

    #[test]
    fn organization_audience_shares_with_everyone_and_grants_raise_it() {
        let mut policy = SharingPolicy::private("alice", "m-alice");
        policy.audience = Audience::Organization;
        assert_eq!(
            policy.permission_for("carol", &member("m-carol")),
            Some(Permission::View)
        );
        policy.grants.push(Grant {
            membership_id: "m-carol".into(),
            permission: Permission::Edit,
        });
        assert_eq!(
            policy.permission_for("carol", &member("m-carol")),
            Some(Permission::Edit)
        );
    }

    #[test]
    fn the_wire_shape_matches_stored_chat_policies() {
        let stored = serde_json::json!({"audience":"private","permission":"view","creatorSubject":"a","creatorMembershipId":"m","grants":[{"membershipId":"g","permission":"edit"}],"revision":3});
        let policy: SharingPolicy = serde_json::from_value(stored.clone()).unwrap();
        assert!(policy.is_valid());
        assert_eq!(serde_json::to_value(&policy).unwrap(), stored);
        let empty = SharingPolicy::private("", "m");
        assert!(!empty.is_valid());
    }
}
