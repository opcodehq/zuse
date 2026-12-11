use crate::sharing::SharingPolicy;
use crate::{
    auth::{Identity, Membership, Principal},
    error::ApiError,
};
use axum::http::HeaderMap;
use serde::Serialize;
use serde_json::Value;

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Scope {
    Personal,
    Organization {
        #[serde(rename = "organizationId")]
        organization_id: String,
    },
}

impl Scope {
    pub fn parse(value: Option<&str>) -> Result<Self, ApiError> {
        match value {
            None | Some("personal") => Ok(Self::Personal),
            Some(value) => value
                .strip_prefix("organization:")
                .filter(|id| {
                    !id.is_empty()
                        && id.len() <= 128
                        && id
                            .bytes()
                            .all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-')
                })
                .map(|id| Self::Organization {
                    organization_id: id.to_owned(),
                })
                .ok_or_else(|| ApiError::bad_request("invalid_workspace_scope")),
        }
    }
}

#[derive(Clone, Copy)]
pub enum AccessKind {
    Content,
    Administration,
    Billing,
}

pub struct Access {
    pub actor: Principal,
    pub scope: Scope,
    pub owner_id: String,
    pub membership: Option<Membership>,
}

pub async fn authorize(
    identity: &dyn Identity,
    headers: &HeaderMap,
    kind: AccessKind,
    organizations_enabled: bool,
    organization_ids: &[String],
) -> Result<Access, ApiError> {
    let raw = headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .ok_or_else(|| ApiError::unauthorized("missing_bearer"))?;
    let (scheme, token) = raw
        .split_once(' ')
        .filter(|(scheme, token)| scheme.eq_ignore_ascii_case("bearer") && !token.is_empty())
        .ok_or_else(|| ApiError::unauthorized("missing_bearer"))?;
    let _ = scheme;
    let actor = identity.verify(token).await?;
    if headers.get_all("x-zuse-workspace").iter().count() > 1 {
        return Err(ApiError::bad_request("invalid_workspace_scope"));
    }
    let scope_header = headers
        .get("x-zuse-workspace")
        .map(|v| {
            v.to_str()
                .map_err(|_| ApiError::bad_request("invalid_workspace_scope"))
        })
        .transpose()?;
    let scope = Scope::parse(scope_header)?;
    let (owner_id, membership) = match &scope {
        Scope::Personal => (actor.account_id.clone(), None),
        Scope::Organization { organization_id } => {
            if !organizations_enabled || !organization_ids.contains(organization_id) {
                return Err(ApiError::forbidden("organization_workspaces_disabled"));
            }
            let member = identity
                .membership(&actor.account_id, organization_id)
                .await?;
            let allowed = member.role.slug == "admin"
                || (matches!(kind, AccessKind::Content) && member.role.slug == "member")
                || (matches!(kind, AccessKind::Billing) && member.role.slug == "billing");
            if !allowed {
                return Err(ApiError::forbidden("workspace_access_denied"));
            }
            (format!("organization:{organization_id}"), Some(member))
        }
    };
    Ok(Access {
        actor,
        scope,
        owner_id,
        membership,
    })
}

pub use crate::sharing::Permission;

impl Access {
    /// What this caller may do with a chat whose `request_config` carries its
    /// sharing policy.
    pub fn workspace_permission(
        &self,
        owner_id: &str,
        config: &Value,
    ) -> Result<Permission, ApiError> {
        let policy = || {
            serde_json::from_value::<SharingPolicy>(config["sharingPolicy"].clone())
                .ok()
                .filter(SharingPolicy::is_valid)
                .ok_or_else(|| ApiError::forbidden("workspace_sharing_policy_invalid"))
        };
        self.permission(owner_id, policy)
    }

    /// What this caller may do with one item in `owner_id`'s scope. The policy
    /// is read only for an ordinary organization member: the personal owner
    /// and organization admins can edit everything in their scope.
    pub fn permission(
        &self,
        owner_id: &str,
        policy: impl FnOnce() -> Result<SharingPolicy, ApiError>,
    ) -> Result<Permission, ApiError> {
        if owner_id != self.owner_id {
            return Err(ApiError::forbidden("workspace_access_denied"));
        }
        let Some(member) = &self.membership else {
            return Ok(Permission::Edit);
        };
        match member.role.slug.as_str() {
            "admin" => Ok(Permission::Edit),
            "member" => policy()?
                .permission_for(&self.actor.account_id, member)
                .ok_or_else(|| ApiError::forbidden("workspace_access_denied")),
            _ => Err(ApiError::forbidden("workspace_access_denied")),
        }
    }
}
