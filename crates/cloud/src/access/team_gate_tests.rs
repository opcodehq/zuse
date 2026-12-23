//! TEAM-1: every team the actor actively belongs to gets organization
//! workspaces. There is no static allow-list; WorkOS membership is the gate.
//!
//! Regression for 2026-12-20: a team created through the app's own setup got
//! `organization_workspaces_disabled` from Slack settings (and previews, the
//! pull request worker, ...) because only `ZUSE_CLOUD_ORGANIZATION_IDS` was
//! consulted there.
use super::*;
use crate::auth::{Membership, MembershipRole};
use axum::http::{HeaderValue, StatusCode};

/// `team-setup` was created through the app's team setup, `team-workos` only
/// exists in WorkOS. Neither appears in any configuration.
struct Directory;

fn row(user: &str, org: &str, status: &str, role: &str) -> Membership {
    Membership {
        id: format!("m-{user}-{org}"),
        user_id: user.into(),
        organization_id: org.into(),
        status: status.into(),
        role: MembershipRole { slug: role.into() },
    }
}

fn rows() -> Vec<Membership> {
    vec![
        row("alice", "team-setup", "active", "owner"),
        row("alice", "team-workos", "active", "member"),
        row("alice", "team-left", "inactive", "member"),
        row("alice", "team-billing", "active", "billing"),
        row("carol", "team-setup", "active", "member"),
    ]
}

#[async_trait::async_trait]
impl Identity for Directory {
    async fn verify(&self, token: &str) -> Result<Principal, ApiError> {
        Ok(Principal {
            account_id: token.into(),
        })
    }
    async fn membership(&self, account: &str, organization: &str) -> Result<Membership, ApiError> {
        // Same contract as WorkOS: only an active membership is returned.
        rows()
            .into_iter()
            .find(|m| {
                m.user_id == account && m.organization_id == organization && m.status == "active"
            })
            .ok_or_else(|| ApiError::forbidden("organization_access_denied"))
    }
    async fn account_memberships(&self, account: &str) -> Result<Vec<Membership>, ApiError> {
        Ok(rows()
            .into_iter()
            .filter(|m| m.user_id == account)
            .collect())
    }
}

fn headers(actor: &str, org: &str) -> HeaderMap {
    let mut headers = HeaderMap::new();
    headers.insert(
        "authorization",
        HeaderValue::from_str(&format!("Bearer {actor}")).unwrap(),
    );
    headers.insert(
        "x-zuse-workspace",
        HeaderValue::from_str(&format!("organization:{org}")).unwrap(),
    );
    headers
}

fn app(enabled: bool) -> crate::routes::AppState {
    let pool = sqlx::postgres::PgPoolOptions::new()
        .connect_lazy("postgres://unused:unused@127.0.0.1:1/unused")
        .unwrap();
    crate::routes::AppState {
        store: crate::store::Store::from_pool(pool),
        identity: std::sync::Arc::new(Directory),
        organizations_enabled: enabled,
        runtime: None,
        gateway: std::sync::Arc::new(crate::gateway::Hub::default()),
    }
}

#[tokio::test]
async fn every_team_the_actor_belongs_to_gets_org_workspaces_without_an_allow_list() {
    let state = app(true);
    for org in ["team-setup", "team-workos"] {
        // Signed-in HTTP routes, and Slack settings (`Slack::access`).
        let access = authorize(
            &Directory,
            &headers("alice", org),
            AccessKind::Content,
            true,
        )
        .await
        .unwrap_or_else(|e| panic!("{org}: {}", e.code));
        assert_eq!(access.owner_id, format!("organization:{org}"));
        // Routes pass the same gate, then read whether the team requires
        // single sign-on. There is no database here, so that is where it ends.
        let routed = state
            .access(&headers("alice", org), AccessKind::Membership)
            .await;
        assert_eq!(
            routed.err().map(|e| e.code),
            Some("cloud_database_unavailable")
        );
        // A linked Slack identity acting later.
        let slack = for_member(
            &state,
            &format!("organization:{org}"),
            "alice",
            Some(org),
            "slack_workspace_access_denied",
        )
        .await
        .unwrap_or_else(|e| panic!("{org}: {}", e.code));
        assert_eq!(slack.actor.account_id, "alice");
        // The pull request worker's call, as it makes it.
        let account = format!("organization:{org}");
        let worker = member_access(
            &Directory,
            true,
            &account,
            "alice",
            account.strip_prefix("organization:"),
            "workspace_access_denied",
        )
        .await
        .unwrap_or_else(|e| panic!("{org}: {}", e.code));
        assert!(worker.membership.is_some());
    }
    // Lists that offer workspaces (Slack settings, plugins): every active team
    // whose role can run, and nothing else.
    let listed: Vec<String> = runnable_organizations(&Directory, true, "alice")
        .await
        .unwrap()
        .into_iter()
        .map(|m| m.organization_id)
        .collect();
    assert_eq!(listed, ["team-setup", "team-workos"]);
}

#[tokio::test]
async fn non_members_and_departed_members_are_refused() {
    let state = app(true);
    for (actor, org) in [
        ("bob", "team-setup"),
        ("carol", "team-workos"),
        ("alice", "team-left"),
    ] {
        let error = authorize(&Directory, &headers(actor, org), AccessKind::Content, true)
            .await
            .err()
            .unwrap_or_else(|| panic!("{actor} entered {org}"));
        assert_eq!(error.status, StatusCode::FORBIDDEN);
        assert_eq!(error.code, "organization_access_denied");
        let error = for_member(
            &state,
            &format!("organization:{org}"),
            actor,
            Some(org),
            "slack_workspace_access_denied",
        )
        .await
        .err()
        .unwrap();
        assert_eq!(error.code, "slack_workspace_access_denied");
    }
    // A billing-only member has membership access but never runs work.
    let error = authorize(
        &Directory,
        &headers("alice", "team-billing"),
        AccessKind::Content,
        true,
    )
    .await
    .err()
    .unwrap();
    assert_eq!(error.code, "workspace_access_denied");
    let error = member_access(
        &Directory,
        true,
        "organization:team-billing",
        "alice",
        Some("team-billing"),
        "workspace_access_denied",
    )
    .await
    .err()
    .unwrap();
    assert_eq!(error.code, "workspace_access_denied");
    // A linked identity can't act for a different workspace than its own.
    let error = member_access(
        &Directory,
        true,
        "organization:team-workos",
        "alice",
        Some("team-setup"),
        "slack_workspace_access_denied",
    )
    .await
    .err()
    .unwrap();
    assert_eq!(error.code, "slack_workspace_access_denied");
}

#[tokio::test]
async fn organization_workspaces_off_refuses_every_team() {
    let state = app(false);
    for org in ["team-setup", "team-workos"] {
        let error = authorize(
            &Directory,
            &headers("alice", org),
            AccessKind::Content,
            false,
        )
        .await
        .err()
        .unwrap();
        assert_eq!(error.code, "organization_workspaces_disabled");
        let error = state
            .access(&headers("alice", org), AccessKind::Membership)
            .await
            .err()
            .unwrap();
        assert_eq!(error.code, "organization_workspaces_disabled");
        let error = for_member(
            &state,
            &format!("organization:{org}"),
            "alice",
            Some(org),
            "slack_workspace_access_denied",
        )
        .await
        .err()
        .unwrap();
        assert_eq!(error.code, "slack_workspace_access_denied");
    }
    assert!(
        runnable_organizations(&Directory, false, "alice")
            .await
            .unwrap()
            .is_empty()
    );
}
