use crate::{
    auth::{Identity, Membership, Principal},
    error::ApiError,
};
use axum::http::HeaderMap;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use zuse_protocol::workspace_account::{WorkspaceId, WorkspaceRole};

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
    /// Read the `x-zuse-workspace` header. A missing header still means the
    /// caller's legacy personal space, so clients from before every account
    /// worked in a workspace keep working.
    pub fn parse(value: Option<&str>) -> Result<Self, ApiError> {
        let Some(value) = value else {
            return Ok(Self::Personal);
        };
        // Headers always carry the prefix; bare ids are for workspace lists.
        if value != WorkspaceId::LEGACY_PERSONAL && !value.starts_with("organization:") {
            return Err(ApiError::bad_request("invalid_workspace_scope"));
        }
        match WorkspaceId::parse(value) {
            Some(WorkspaceId::LegacyPersonal) => Ok(Self::Personal),
            Some(WorkspaceId::Organization(organization_id)) => {
                Ok(Self::Organization { organization_id })
            }
            None => Err(ApiError::bad_request("invalid_workspace_scope")),
        }
    }

    /// The workspace this scope addresses.
    pub fn workspace_id(&self) -> WorkspaceId {
        match self {
            Self::Personal => WorkspaceId::LegacyPersonal,
            Self::Organization { organization_id } => {
                WorkspaceId::Organization(organization_id.clone())
            }
        }
    }

    /// Interpret the persisted owner of a cloud computer.
    pub(crate) fn from_owner(owner: &str) -> Result<Self, ApiError> {
        if owner.starts_with("organization:") {
            Self::parse(Some(owner))
        } else {
            Ok(Self::Personal)
        }
    }

    pub(crate) fn organization_id(&self) -> Option<&str> {
        match self {
            Self::Personal => None,
            Self::Organization { organization_id } => Some(organization_id),
        }
    }
}

#[derive(Clone, Copy)]
pub enum AccessKind {
    Membership,
    Content,
    Administration,
    /// Workspace machine recipe, environment setup and shared secrets.
    Environment,
    Billing,
}

#[derive(Clone)]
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
    if token.starts_with(crate::tickets::INFERENCE_GRANT_PREFIX) {
        return Err(ApiError::unauthorized("inference_workload_grant_rejected"));
    }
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
            let member = organization_member(
                identity,
                organizations_enabled,
                &actor.account_id,
                organization_id,
            )
            .await?;
            let role = WorkspaceRole::parse(&member.role.slug)
                .ok_or_else(|| ApiError::forbidden("workspace_access_denied"))?;
            let allowed = match kind {
                AccessKind::Membership => true,
                AccessKind::Content => role.can_run(),
                AccessKind::Administration => role.can_manage(),
                AccessKind::Environment => role.can_edit_environment(),
                AccessKind::Billing => role.can_bill(),
            };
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

/// The one gate for organization workspaces.
///
/// Every team the actor actively belongs to gets an organization workspace
/// while the deployment enables them; there is no static allow-list. The
/// membership comes fresh from WorkOS, and each caller then checks the role
/// it needs. Billing (`workspace_plan`) and seats stay separate gates.
pub(crate) async fn organization_member(
    identity: &dyn Identity,
    organizations_enabled: bool,
    actor: &str,
    organization: &str,
) -> Result<Membership, ApiError> {
    if !organizations_enabled {
        return Err(ApiError::forbidden("organization_workspaces_disabled"));
    }
    let member = identity.membership(actor, organization).await?;
    if !active_member(&member, actor, organization) {
        return Err(ApiError::forbidden("organization_access_denied"));
    }
    Ok(member)
}

/// Every organization the actor may run work in, for lists that offer them:
/// the actor's active WorkOS memberships whose role can run.
pub(crate) async fn runnable_organizations(
    identity: &dyn Identity,
    organizations_enabled: bool,
    actor: &str,
) -> Result<Vec<Membership>, ApiError> {
    if !organizations_enabled {
        return Ok(vec![]);
    }
    let mut members: Vec<Membership> = identity
        .account_memberships(actor)
        .await?
        .into_iter()
        .filter(|m| {
            active_member(m, actor, &m.organization_id)
                && WorkspaceRole::parse(&m.role.slug).is_some_and(|role| role.can_run())
        })
        .collect();
    members.sort_by(|a, b| a.organization_id.cmp(&b.organization_id));
    members.dedup_by(|a, b| a.organization_id == b.organization_id);
    Ok(members)
}

fn active_member(member: &Membership, actor: &str, organization: &str) -> bool {
    member.status == "active"
        && member.user_id == actor
        && member.organization_id == organization
        && !organization.is_empty()
}

/// Fresh authority of a member acting through something other than a signed-in
/// request (a linked Slack or Discord identity, a pull request worker). Any
/// refusal reads as `denied`.
pub(crate) async fn member_access(
    identity: &dyn Identity,
    organizations_enabled: bool,
    account_id: &str,
    actor_id: &str,
    organization_id: Option<&str>,
    denied: &'static str,
) -> Result<Access, ApiError> {
    let deny = |error: ApiError| {
        if error.status == axum::http::StatusCode::FORBIDDEN {
            ApiError::forbidden(denied)
        } else {
            error
        }
    };
    let (scope, membership) = match organization_id {
        None if account_id == actor_id => (Scope::Personal, None),
        Some(id) if account_id == format!("organization:{id}") => {
            let member = organization_member(identity, organizations_enabled, actor_id, id)
                .await
                .map_err(deny)?;
            if !WorkspaceRole::parse(&member.role.slug).is_some_and(|role| role.can_run()) {
                return Err(ApiError::forbidden(denied));
            }
            (
                Scope::Organization {
                    organization_id: id.to_owned(),
                },
                Some(member),
            )
        }
        _ => return Err(ApiError::forbidden(denied)),
    };
    Ok(Access {
        actor: Principal {
            account_id: actor_id.to_owned(),
        },
        scope,
        owner_id: account_id.to_owned(),
        membership,
    })
}

/// Current authority of a member who linked an outside identity (Slack,
/// Discord), checked again each time that identity acts.
pub(crate) async fn for_member(
    app: &crate::routes::AppState,
    account_id: &str,
    actor_id: &str,
    organization_id: Option<&str>,
    denied: &'static str,
) -> Result<Access, ApiError> {
    member_access(
        app.identity.as_ref(),
        app.organizations_enabled,
        account_id,
        actor_id,
        organization_id,
        denied,
    )
    .await
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Permission {
    View,
    Edit,
}
impl Permission {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::View => "view",
            Self::Edit => "edit",
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Audience {
    Private,
    Organization,
}
impl Audience {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Private => "private",
            Self::Organization => "organization",
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Grant {
    pub membership_id: String,
    pub permission: Permission,
}
/// Durable `request_config.sharingPolicy`. Missing optional fields mean the
/// least privilege (private, no grants); present but malformed fields fail closed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SharingPolicy {
    #[serde(default = "private_audience")]
    pub audience: Audience,
    #[serde(default = "view_permission")]
    pub permission: Permission,
    pub creator_subject: String,
    pub creator_membership_id: String,
    #[serde(default)]
    pub grants: Vec<Grant>,
    #[serde(default)]
    pub revision: u64,
    /// Idempotency receipt of the change that produced `revision`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_change: Option<Value>,
}
fn private_audience() -> Audience {
    Audience::Private
}
fn view_permission() -> Permission {
    Permission::View
}
impl SharingPolicy {
    pub fn parse(config: &Value) -> Result<Self, ApiError> {
        let invalid = || ApiError::forbidden("workspace_sharing_policy_invalid");
        let raw = config.get("sharingPolicy").ok_or_else(invalid)?;
        if raw.get("audience").is_some_and(|a| a == "organization")
            && raw.get("permission").is_none()
        {
            return Err(invalid());
        }
        let policy: Self = serde_json::from_value(raw.clone()).map_err(|_| invalid())?;
        if policy.creator_subject.is_empty()
            || policy.creator_membership_id.is_empty()
            || policy.grants.iter().any(|g| {
                g.membership_id.is_empty() || g.membership_id == policy.creator_membership_id
            })
        {
            return Err(invalid());
        }
        Ok(policy)
    }
    /// Shared with anyone besides its creator.
    pub fn shared(&self) -> bool {
        self.audience == Audience::Organization || !self.grants.is_empty()
    }
    pub(crate) fn is_creator(&self, actor: &str, membership: &str) -> bool {
        self.creator_subject == actor && self.creator_membership_id == membership
    }
    /// The access a non-creator membership receives; `None` is no access.
    pub fn member_permission(&self, membership: &str) -> Option<Permission> {
        self.grants
            .iter()
            .filter(|g| g.membership_id == membership)
            .map(|g| g.permission)
            .chain((self.audience == Audience::Organization).then_some(self.permission))
            .max()
    }
}

/// Content, destructive lifecycle and accounting operations use the same
/// persisted scope, with separate authority for roles that can manage it.
#[derive(Clone, Copy)]
pub(crate) enum ChatOperation {
    Read,
    Write,
    Share,
    DeleteOrArchive,
    BridgeRead,
    BridgeEdit,
    Handoff,
    ReadAsset,
    WriteAsset,
    BillingView,
    AdminCleanup,
    /// Change an Intern (its settings, status, Slack channel) or delete it.
    /// On a team Intern only its owner may; teammates may message it.
    ManageIntern,
}

/// A verified sharing revision. Include the full typed policy so legacy
/// rows without a revision still fence concurrent policy writes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ChatRevision(SharingPolicy);

impl ChatRevision {
    pub(crate) fn matches(&self, row: &Value) -> bool {
        SharingPolicy::parse(&row["request_config"]).is_ok_and(|policy| policy == self.0)
    }

    pub(crate) fn has_other_editors(&self) -> bool {
        (self.0.audience == Audience::Organization && self.0.permission == Permission::Edit)
            || self
                .0
                .grants
                .iter()
                .any(|grant| grant.permission == Permission::Edit)
    }

    pub(crate) fn creator_subject(&self) -> &str {
        &self.0.creator_subject
    }

    pub(crate) fn creator_membership(&self) -> &str {
        &self.0.creator_membership_id
    }
}

fn deleted_without_policy(config: &Value) -> bool {
    config["rustDeleteOperation"]["phase"] == "deleted" && config.get("sharingPolicy").is_none()
}

/// The only settings [`WorkspaceChat::permission`] reads, as SQL: a query
/// over many computers sends these, never the whole of `request_config`.
pub(crate) const PERMISSION_CONFIG: &str = "jsonb_build_object('sharingPolicy',request_config->'sharingPolicy','computerPurpose',request_config->'computerPurpose','rustDeleteOperation',request_config->'rustDeleteOperation')";

pub(crate) struct WorkspaceChat<'a> {
    owner: &'a str,
    scope: Scope,
    config: &'a Value,
}

impl<'a> WorkspaceChat<'a> {
    pub(crate) fn from_config(owner: &'a str, config: &'a Value) -> Result<Self, ApiError> {
        Ok(Self {
            owner,
            scope: Scope::from_owner(owner)?,
            config,
        })
    }

    pub(crate) fn from_row(row: &'a Value) -> Result<Self, ApiError> {
        let owner = row["account_id"]
            .as_str()
            .ok_or_else(|| ApiError::not_found("cloud_workspace_not_found"))?;
        Self::from_config(owner, &row["request_config"])
    }

    pub(crate) fn owner(&self) -> &'a str {
        self.owner
    }

    pub(crate) fn scope(&self) -> &Scope {
        &self.scope
    }

    /// An Intern's computer in a team workspace. The whole team may talk to
    /// it (see [`Self::permission`]); only its owner manages it
    /// ([`ChatOperation::ManageIntern`]). It always works as its owner, the
    /// member who created it: their GitHub access, agent accounts and
    /// credits, whoever sent the message. The sender is only the author.
    /// A personal Intern stays its owner's alone.
    pub(crate) fn team_intern(&self) -> bool {
        self.scope.organization_id().is_some()
            && matches!(
                self.config[zuse_protocol::interns::COMPUTER_PURPOSE_FIELD].as_str(),
                Some(
                    zuse_protocol::interns::COMPUTER_PURPOSE
                        | zuse_protocol::interns::legacy::COMPUTER_PURPOSE
                )
            )
    }

    /// The person a computer's turns act as, given who sent the message they
    /// answer: the sender, except on a team Intern, which acts as its owner.
    pub(crate) fn acting_person(&self, sender: Option<String>) -> Result<Option<String>, ApiError> {
        if self.team_intern() {
            return self.runtime_actor().map(|owner| Some(owner.to_owned()));
        }
        Ok(sender)
    }

    pub(crate) fn runtime_actor(&self) -> Result<&'a str, ApiError> {
        self.config["rustActorId"]
            .as_str()
            .filter(|id| !id.is_empty())
            .ok_or_else(|| ApiError::conflict("github_task_actor_migration_required"))
    }

    pub(crate) fn revision(&self) -> Result<Option<ChatRevision>, ApiError> {
        match self.scope {
            Scope::Personal => Ok(None),
            // A tombstone written before deletion kept the sharing policy
            // no longer knows who could see the chat: it reads as gone for
            // everyone rather than as a broken policy.
            Scope::Organization { .. } => match SharingPolicy::parse(self.config) {
                Err(_) if deleted_without_policy(self.config) => {
                    Err(ApiError::not_found("cloud_workspace_not_found"))
                }
                parsed => parsed.map(ChatRevision).map(Some),
            },
        }
    }

    pub(crate) fn same_revision(&self, row: &Value) -> Result<bool, ApiError> {
        if row["account_id"].as_str() != Some(self.owner) {
            return Ok(false);
        }
        Ok(self
            .revision()?
            .is_none_or(|revision| revision.matches(row)))
    }

    fn check_scope(&self, access: &Access) -> Result<(), ApiError> {
        if access.owner_id != self.owner || access.scope != self.scope {
            return Err(ApiError::forbidden("workspace_access_denied"));
        }
        if self.scope == Scope::Personal
            && (access.membership.is_some() || access.actor.account_id != self.owner)
        {
            return Err(ApiError::forbidden("workspace_access_denied"));
        }
        Ok(())
    }

    pub(crate) fn permission(&self, access: &Access) -> Result<Permission, ApiError> {
        self.check_scope(access)?;
        match self.revision()? {
            None => Ok(Permission::Edit),
            Some(revision) => self.member_permission(access, &revision.0),
        }
    }

    fn member_permission(
        &self,
        access: &Access,
        policy: &SharingPolicy,
    ) -> Result<Permission, ApiError> {
        let membership = access
            .personal_membership()?
            .ok_or_else(|| ApiError::forbidden("workspace_access_denied"))?;
        // Every member may talk to a team Intern; its sharing policy only
        // keeps who created it.
        if policy.is_creator(&access.actor.account_id, membership) || self.team_intern() {
            return Ok(Permission::Edit);
        }
        policy
            .member_permission(membership)
            .ok_or_else(|| ApiError::forbidden("workspace_access_denied"))
    }

    pub(crate) fn creator(&self, access: &Access) -> Result<bool, ApiError> {
        self.check_scope(access)?;
        match self.revision()? {
            None => Ok(true),
            Some(revision) => Ok(access
                .personal_membership()?
                .is_some_and(|id| revision.0.is_creator(&access.actor.account_id, id))),
        }
    }

    pub(crate) fn authorize(
        &self,
        access: &Access,
        operation: ChatOperation,
    ) -> Result<(), ApiError> {
        self.authorize_at(access, operation, None).map(|_| ())
    }

    pub(crate) fn authorize_at(
        &self,
        access: &Access,
        operation: ChatOperation,
        expected: Option<&ChatRevision>,
    ) -> Result<Option<ChatRevision>, ApiError> {
        self.check_scope(access)?;
        if matches!(
            operation,
            ChatOperation::BillingView | ChatOperation::AdminCleanup
        ) {
            let allowed = self.scope == Scope::Personal
                || match operation {
                    ChatOperation::BillingView => {
                        access.workspace_role().is_some_and(WorkspaceRole::can_bill)
                    }
                    _ => access
                        .workspace_role()
                        .is_some_and(WorkspaceRole::can_manage),
                };
            return allowed
                .then_some(None)
                .ok_or_else(|| ApiError::forbidden("workspace_access_denied"));
        }
        let revision = self.revision()?;
        if expected.is_some() && revision.as_ref() != expected {
            return Err(ApiError::conflict("workspace_sharing_changed"));
        }
        let Some(policy) = revision.as_ref().map(|revision| &revision.0) else {
            return Ok(revision);
        };
        match operation {
            ChatOperation::Share
            | ChatOperation::DeleteOrArchive
            | ChatOperation::Handoff
            | ChatOperation::ManageIntern => {
                let membership = access
                    .personal_membership()?
                    .ok_or_else(|| ApiError::forbidden("workspace_access_denied"))?;
                if !policy.is_creator(&access.actor.account_id, membership) {
                    return Err(ApiError::forbidden("workspace_access_denied"));
                }
            }
            _ => {
                let permission = self.member_permission(access, policy)?;
                if permission == Permission::View {
                    match operation {
                        ChatOperation::BridgeEdit => {
                            return Err(ApiError::forbidden("bridge_chat_edit_required"));
                        }
                        ChatOperation::Write | ChatOperation::WriteAsset => {
                            return Err(ApiError::forbidden("workspace_access_denied"));
                        }
                        _ => {}
                    }
                }
            }
        }
        Ok(revision)
    }
}

impl Access {
    pub fn require_workspace_administration(&self) -> Result<(), ApiError> {
        let member = self
            .membership
            .as_ref()
            .ok_or_else(|| ApiError::forbidden("workspace_admin_required"))?;
        if member.status != "active"
            || member.user_id != self.actor.account_id
            || self.owner_id != format!("organization:{}", member.organization_id)
            || !WorkspaceRole::parse(&member.role.slug).is_some_and(|role| role.can_manage())
        {
            return Err(ApiError::forbidden("workspace_admin_required"));
        }
        Ok(())
    }
    /// The member this caller acts as on an organization computer, as the
    /// server attaches it to commands and records; `None` in a personal account.
    pub fn command_principal(&self) -> Option<zuse_protocol::cloud_commands::CommandPrincipal> {
        self.membership
            .as_ref()
            .map(|member| zuse_protocol::cloud_commands::CommandPrincipal {
                subject: self.actor.account_id.clone(),
                membership_id: member.id.clone(),
                organization_id: member.organization_id.clone(),
                role: member.role.slug.clone(),
            })
    }
    /// The caller's active membership role in this workspace; `None` in a
    /// personal account.
    pub fn workspace_role(&self) -> Option<WorkspaceRole> {
        let member = self.membership.as_ref()?;
        (member.status == "active"
            && member.user_id == self.actor.account_id
            && self.owner_id == format!("organization:{}", member.organization_id))
        .then(|| WorkspaceRole::parse(&member.role.slug))
        .flatten()
    }
    /// Whether the caller may change the shared machine recipe, environment
    /// setup and shared secrets. Personal accounts always may.
    pub fn can_edit_environment(&self) -> bool {
        match &self.scope {
            Scope::Personal => self.membership.is_none() && self.owner_id == self.actor.account_id,
            Scope::Organization { .. } => self
                .workspace_role()
                .is_some_and(WorkspaceRole::can_edit_environment),
        }
    }
    pub fn require_environment_editor(&self) -> Result<(), ApiError> {
        if self.can_edit_environment() {
            Ok(())
        } else {
            Err(ApiError::forbidden("workspace_environment_editor_required"))
        }
    }
    /// The caller's chat-capable membership ID when this is a workspace;
    /// personal settings (secrets, skills, instructions) are keyed by it so a
    /// re-invited person never inherits a former membership's values.
    pub fn personal_membership(&self) -> Result<Option<&str>, ApiError> {
        match &self.scope {
            Scope::Personal => Ok(None),
            Scope::Organization { .. } => {
                if !self.workspace_role().is_some_and(WorkspaceRole::can_run) {
                    return Err(ApiError::forbidden("workspace_access_denied"));
                }
                Ok(self.membership.as_ref().map(|m| m.id.as_str()))
            }
        }
    }
    /// The viewer's permission under the persisted sharing policy.
    pub fn workspace_permission(
        &self,
        owner_id: &str,
        config: &Value,
    ) -> Result<Permission, ApiError> {
        WorkspaceChat::from_config(owner_id, config)?.permission(self)
    }

    pub fn workspace_creator(&self, owner_id: &str, config: &Value) -> Result<bool, ApiError> {
        WorkspaceChat::from_config(owner_id, config)?.creator(self)
    }

    pub fn require_workspace_creator(
        &self,
        owner_id: &str,
        config: &Value,
    ) -> Result<(), ApiError> {
        WorkspaceChat::from_config(owner_id, config)?
            .authorize(self, ChatOperation::DeleteOrArchive)
    }
}

/// Whether a member may use the cloud bridge in workspace chat `owner_id`
/// with sharing `config`: Edit to have commands run on their computers or
/// to approve them (`edit`), any access to read their own requests. The
/// same rules as the chat itself: no administrator bypass, and billing
/// members never get chat access.
pub fn require_bridge(
    access: &Access,
    owner_id: &str,
    config: &Value,
    edit: bool,
) -> Result<(), ApiError> {
    WorkspaceChat::from_config(owner_id, config)?.authorize(
        access,
        if edit {
            ChatOperation::BridgeEdit
        } else {
            ChatOperation::BridgeRead
        },
    )
}

#[cfg(test)]
mod sharing_tests {
    use super::*;
    use crate::auth::{MembershipRole, Principal};
    use serde_json::json;
    fn access(role: &str, user: &str, membership: &str) -> Access {
        Access {
            actor: Principal {
                account_id: user.into(),
            },
            scope: Scope::Organization {
                organization_id: "team".into(),
            },
            owner_id: "organization:team".into(),
            membership: Some(Membership {
                id: membership.into(),
                user_id: user.into(),
                organization_id: "team".into(),
                status: "active".into(),
                role: MembershipRole { slug: role.into() },
            }),
        }
    }
    fn policy(audience: &str, permission: &str, grants: Value) -> Value {
        json!({"sharingPolicy":{"creatorSubject":"alice","creatorMembershipId":"alice-member","audience":audience,"permission":permission,"grants":grants,"revision":2}})
    }
    fn permission(a: &Access, config: &Value) -> Option<Permission> {
        a.workspace_permission("organization:team", config).ok()
    }
    #[test]
    fn operations_follow_role_sharing_and_the_active_revision() {
        let owner = "organization:team";
        for role in ["owner", "admin", "developer", "member", "billing"] {
            let content = role != "billing";
            for (audience, permission, grants, visible, writable) in [
                ("private", "view", json!([]), false, false),
                ("organization", "view", json!([]), true, false),
                ("organization", "edit", json!([]), true, true),
                (
                    "private",
                    "view",
                    json!([{"membershipId":"bob-member","permission":"edit"}]),
                    true,
                    true,
                ),
            ] {
                let config = policy(audience, permission, grants);
                let chat = WorkspaceChat::from_config(owner, &config).unwrap();
                let old = chat.revision().unwrap().unwrap();
                let mut changed = config.clone();
                changed["sharingPolicy"]["revision"] = json!(3);
                let changed = WorkspaceChat::from_config(owner, &changed).unwrap();
                let bob = access(role, "bob", "bob-member");
                for op in [
                    ChatOperation::Read,
                    ChatOperation::BridgeRead,
                    ChatOperation::ReadAsset,
                ] {
                    assert_eq!(chat.authorize(&bob, op).is_ok(), content && visible);
                }
                for op in [
                    ChatOperation::Write,
                    ChatOperation::BridgeEdit,
                    ChatOperation::WriteAsset,
                ] {
                    assert_eq!(
                        chat.authorize_at(&bob, op, Some(&old)).is_ok(),
                        content && writable
                    );
                    assert_eq!(
                        changed.authorize_at(&bob, op, Some(&old)).unwrap_err().code,
                        "workspace_sharing_changed"
                    );
                }
                for op in [
                    ChatOperation::Share,
                    ChatOperation::DeleteOrArchive,
                    ChatOperation::Handoff,
                ] {
                    assert!(chat.authorize(&bob, op).is_err());
                    assert_eq!(
                        chat.authorize(&access(role, "alice", "alice-member"), op)
                            .is_ok(),
                        content
                    );
                    assert!(
                        chat.authorize(&access(role, "alice", "rejoined"), op)
                            .is_err()
                    );
                }
                assert_eq!(
                    chat.authorize(&bob, ChatOperation::BillingView).is_ok(),
                    matches!(role, "owner" | "admin" | "billing")
                );
                assert_eq!(
                    chat.authorize(&bob, ChatOperation::AdminCleanup).is_ok(),
                    matches!(role, "owner" | "admin")
                );
            }
        }
    }

    #[test]
    fn inactive_or_replaced_grant_memberships_are_denied() {
        let config = policy(
            "private",
            "view",
            json!([{"membershipId":"bob-member","permission":"edit"}]),
        );
        let mut inactive = access("member", "bob", "bob-member");
        inactive.membership.as_mut().unwrap().status = "inactive".into();
        assert_eq!(permission(&inactive, &config), None);
        // A re-invited user has a new membership ID; the old grant stays void.
        assert_eq!(
            permission(&access("member", "bob", "bob-rejoined"), &config),
            None
        );
        let mut foreign = access("member", "bob", "bob-member");
        foreign.membership.as_mut().unwrap().organization_id = "other".into();
        assert_eq!(permission(&foreign, &config), None);
    }
    #[test]
    fn a_deleted_chat_without_its_policy_reads_as_not_found() {
        let tombstone = json!({"rustDeleteOperation":{"id":"op","phase":"deleted"}});
        for member in [
            access("member", "bob", "bob-member"),
            access("admin", "alice", "alice-member"),
        ] {
            let err = member
                .workspace_permission("organization:team", &tombstone)
                .unwrap_err();
            assert_eq!(err.code, "cloud_workspace_not_found");
            let err = member
                .require_workspace_creator("organization:team", &tombstone)
                .unwrap_err();
            assert_eq!(err.code, "cloud_workspace_not_found");
        }
        // A live chat missing its policy is still a broken policy, not gone.
        let live = json!({"rustDeleteOperation":{"id":"op","phase":"providers"}});
        let bob = access("member", "bob", "bob-member");
        assert_eq!(
            bob.workspace_permission("organization:team", &live)
                .unwrap_err()
                .code,
            "workspace_sharing_policy_invalid"
        );
    }
    #[test]
    fn malformed_policies_fail_closed() {
        let bob = access("member", "bob", "bob-member");
        let alice = access("admin", "alice", "alice-member");
        for config in [
            json!({}),
            json!({"sharingPolicy":null}),
            json!({"sharingPolicy":{"creatorSubject":"","creatorMembershipId":"alice-member"}}),
            json!({"sharingPolicy":{"creatorSubject":"alice","creatorMembershipId":"alice-member","audience":"everyone","permission":"edit","grants":[]}}),
            json!({"sharingPolicy":{"creatorSubject":"alice","creatorMembershipId":"alice-member","audience":"organization","grants":[]}}),
            json!({"sharingPolicy":{"creatorSubject":"alice","creatorMembershipId":"alice-member","audience":"private","permission":"admin","grants":[]}}),
            json!({"sharingPolicy":{"creatorSubject":"alice","creatorMembershipId":"alice-member","audience":"private","permission":"view","grants":[{"membershipId":"","permission":"edit"}]}}),
            json!({"sharingPolicy":{"creatorSubject":"alice","creatorMembershipId":"alice-member","audience":"private","permission":"view","grants":[{"membershipId":"bob-member","permission":"owner"}]}}),
            json!({"sharingPolicy":{"creatorSubject":"alice","creatorMembershipId":"alice-member","audience":"private","permission":"view","grants":{"bob-member":"edit"}}}),
        ] {
            assert_eq!(permission(&bob, &config), None, "{config}");
            assert_eq!(permission(&alice, &config), None, "{config}");
        }
        // Historical creator-only bindings remain private to their creator.
        let legacy = json!({"sharingPolicy":{"creatorSubject":"alice","creatorMembershipId":"alice-member"}});
        assert_eq!(permission(&alice, &legacy), Some(Permission::Edit));
        assert_eq!(permission(&bob, &legacy), None);
    }
    #[test]
    fn environment_editors_are_owners_admins_and_developers() {
        for (role, allowed) in [
            ("owner", true),
            ("admin", true),
            ("developer", true),
            ("member", false),
            ("billing", false),
        ] {
            let a = access(role, "alice", "alice-member");
            assert_eq!(a.can_edit_environment(), allowed, "{role}");
            assert_eq!(a.require_environment_editor().is_ok(), allowed, "{role}");
            assert_eq!(a.personal_membership().is_ok(), role != "billing", "{role}");
        }
        let mut inactive = access("developer", "alice", "alice-member");
        inactive.membership.as_mut().unwrap().status = "inactive".into();
        assert!(!inactive.can_edit_environment());
        let personal = Access {
            actor: Principal {
                account_id: "alice".into(),
            },
            scope: Scope::Personal,
            owner_id: "alice".into(),
            membership: None,
        };
        assert!(personal.can_edit_environment());
        assert_eq!(personal.personal_membership().unwrap(), None);
    }
    #[test]
    fn only_editors_run_or_approve_computer_commands() {
        let config = policy(
            "private",
            "view",
            json!([{"membershipId":"bob-member","permission":"view"},{"membershipId":"carol-member","permission":"edit"}]),
        );
        let bridge = |a: &Access, edit: bool| require_bridge(a, "organization:team", &config, edit);
        // The creator and an editor may have commands run and approve them.
        assert!(bridge(&access("member", "alice", "alice-member"), true).is_ok());
        assert!(bridge(&access("member", "carol", "carol-member"), true).is_ok());
        // A viewer reads only their own requests; never runs or approves.
        let viewer = access("member", "bob", "bob-member");
        assert!(bridge(&viewer, false).is_ok());
        assert_eq!(
            bridge(&viewer, true).unwrap_err().code,
            "bridge_chat_edit_required"
        );
        // Billing members, members without a share and administrators get
        // nothing, even read.
        for a in [
            access("billing", "carol", "carol-member"),
            access("member", "dave", "dave-member"),
            access("admin", "erin", "erin-member"),
        ] {
            assert!(bridge(&a, false).is_err());
            assert!(bridge(&a, true).is_err());
        }
        // Another workspace's chat is never reachable.
        assert!(
            require_bridge(
                &access("member", "alice", "alice-member"),
                "organization:other",
                &config,
                false
            )
            .is_err()
        );
    }
    #[test]
    fn personal_scope_is_owner_edit() {
        let a = Access {
            actor: Principal {
                account_id: "alice".into(),
            },
            scope: Scope::Personal,
            owner_id: "alice".into(),
            membership: None,
        };
        assert_eq!(
            a.workspace_permission("alice", &json!({})).ok(),
            Some(Permission::Edit)
        );
        assert!(a.workspace_creator("alice", &json!({})).unwrap());
        assert!(a.workspace_permission("bob", &json!({})).is_err());
    }
    /// The one rule for who may talk to an Intern: in a team every member may
    /// (and the Intern acts as its owner); a personal Intern is its owner's.
    #[test]
    fn every_team_member_may_talk_to_a_team_intern_which_acts_as_its_owner() {
        let owner = "organization:team";
        let mut intern = policy("private", "view", json!([]));
        intern["computerPurpose"] = json!("zapper");
        intern["rustActorId"] = json!("alice");
        let chat = |config| WorkspaceChat::from_config(owner, config).unwrap();
        let bob = access("member", "bob", "bob-member");
        assert!(chat(&intern).team_intern());
        assert_eq!(permission(&bob, &intern), Some(Permission::Edit));
        for operation in [
            ChatOperation::Read,
            ChatOperation::Write,
            ChatOperation::BridgeEdit,
        ] {
            chat(&intern).authorize(&bob, operation).unwrap();
        }
        // Only its owner changes, shares, deletes or hands it off.
        for operation in [
            ChatOperation::Share,
            ChatOperation::DeleteOrArchive,
            ChatOperation::Handoff,
            ChatOperation::ManageIntern,
        ] {
            assert!(chat(&intern).authorize(&bob, operation).is_err());
            chat(&intern)
                .authorize(&access("member", "alice", "alice-member"), operation)
                .unwrap();
        }
        assert!(!chat(&intern).creator(&bob).unwrap());
        // It acts as its owner whoever sent the message; a chat as its sender.
        assert_eq!(
            chat(&intern).acting_person(Some("bob".into())).unwrap(),
            Some("alice".into())
        );
        let private = policy("private", "view", json!([]));
        assert_eq!(
            chat(&private).acting_person(Some("bob".into())).unwrap(),
            Some("bob".into())
        );
        assert_eq!(permission(&bob, &private), None);
        // Billing members have no chat access, and other workspaces none at all.
        assert_eq!(
            permission(&access("billing", "carol", "carol-member"), &intern),
            None
        );
        let mut outsider = access("member", "eve", "eve-member");
        outsider.scope = Scope::Organization {
            organization_id: "other".into(),
        };
        outsider.owner_id = "organization:other".into();
        outsider.membership.as_mut().unwrap().organization_id = "other".into();
        assert!(outsider.workspace_permission(owner, &intern).is_err());
        // A personal Intern stays its owner's alone, and acts as its owner.
        let personal = json!({"computerPurpose": "zapper", "rustActorId": "alice"});
        let alice = Access {
            actor: Principal {
                account_id: "alice".into(),
            },
            scope: Scope::Personal,
            owner_id: "alice".into(),
            membership: None,
        };
        let mut bob_personal = alice.clone();
        bob_personal.actor.account_id = "bob".into();
        bob_personal.owner_id = "bob".into();
        assert_eq!(
            alice.workspace_permission("alice", &personal).ok(),
            Some(Permission::Edit)
        );
        assert!(
            bob_personal
                .workspace_permission("alice", &personal)
                .is_err()
        );
        assert!(bob.workspace_permission("alice", &personal).is_err());
        let personal_chat = WorkspaceChat::from_config("alice", &personal).unwrap();
        assert!(!personal_chat.team_intern());
        personal_chat
            .authorize(&alice, ChatOperation::ManageIntern)
            .unwrap();
        assert!(
            personal_chat
                .authorize(&bob_personal, ChatOperation::ManageIntern)
                .is_err()
        );
    }
    /// Machine time and limits of a team Intern's turns are its owner's.
    #[test]
    fn a_team_interns_turns_spend_for_its_owner() {
        let mut intern = json!({"account_id": "organization:team", "request_config": policy("private", "view", json!([]))});
        assert_eq!(
            crate::billing::turn_member(&intern, Some("bob-member")),
            Some("bob-member")
        );
        intern["request_config"]["computerPurpose"] = json!("zapper");
        assert_eq!(
            crate::billing::turn_member(&intern, Some("bob-member")),
            Some("alice-member")
        );
    }
}

#[cfg(test)]
mod team_gate_tests;
