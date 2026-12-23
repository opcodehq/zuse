//! Single sign-on of a workspace: what Zuse stores and what it enforces.
//!
//! The directory holds the domains and the connection to the identity
//! provider. Zuse holds one row per workspace: whether single sign-on is
//! required, whether people may join by it, and a copy of the verified
//! domains.
//!
//! When it is required, a member whose email is on a verified domain reaches
//! the workspace only with a session that came through the workspace's own
//! connection. Everyone else, and every other workspace, is unaffected:
//!
//! - Members on other domains (a contractor) sign in as before.
//! - An owner always reaches the workspace's settings, so a broken
//!   connection can be fixed or the requirement turned off.
//! - Work on a member's own computer never waits on it
//!   ([`AppState::access_on_own_computer`]).
use crate::{
    access::{Access, AccessKind},
    audit::{self, Event},
    auth::SignIn,
    error::ApiError,
    routes::AppState,
};
use axum::http::HeaderMap;
use serde_json::json;
use std::{
    collections::HashMap,
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};

/// Told to a member who has to sign in again, through the connection.
pub const REQUIRED: &str = "workspace_sso_required";

/// The workspace's row; the default when nothing was saved.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Policy {
    pub required: bool,
    pub auto_join: bool,
    pub default_role: String,
    pub domains: Vec<String>,
    pub revision: i64,
}

impl Default for Policy {
    fn default() -> Self {
        Self {
            required: false,
            auto_join: false,
            default_role: "member".into(),
            domains: vec![],
            revision: 0,
        }
    }
}

impl Policy {
    /// Whether `email` is on a verified domain. Subdomains are their own domains.
    pub fn covers(&self, email: &str) -> bool {
        email.rsplit_once('@').is_some_and(|(_, domain)| {
            self.domains
                .iter()
                .any(|verified| verified.eq_ignore_ascii_case(domain))
        })
    }
}

pub(crate) async fn installed(pool: &sqlx::PgPool) -> Result<bool, ApiError> {
    Ok(
        sqlx::query_scalar("SELECT to_regclass('zuse_workspace_sso') IS NOT NULL")
            .fetch_one(pool)
            .await?,
    )
}

pub(crate) async fn policy(pool: &sqlx::PgPool, organization: &str) -> Result<Policy, ApiError> {
    if !installed(pool).await? {
        return Ok(Policy::default());
    }
    let row: Option<(bool, bool, String, Vec<String>, i64)> = sqlx::query_as(
        "SELECT required,auto_join,default_role,domains,revision FROM zuse_workspace_sso WHERE organization_id=$1",
    )
    .bind(organization)
    .fetch_optional(pool)
    .await?;
    Ok(row
        .map(
            |(required, auto_join, default_role, domains, revision)| Policy {
                required,
                auto_join,
                default_role,
                domains,
                revision,
            },
        )
        .unwrap_or_default())
}

/// Keep the copy of the verified domains current. Without any left, nobody
/// is covered and nobody can join, so both choices turn off.
pub(crate) async fn save_domains(
    pool: &sqlx::PgPool,
    organization: &str,
    domains: &[String],
    actor: &str,
) -> Result<(), ApiError> {
    sqlx::query(
        "INSERT INTO zuse_workspace_sso(organization_id,domains,revision,updated_by,updated_at) VALUES($1,$2,1,$3,$4)
         ON CONFLICT(organization_id) DO UPDATE SET domains=EXCLUDED.domains,
          required=zuse_workspace_sso.required AND cardinality(EXCLUDED.domains)>0,
          auto_join=zuse_workspace_sso.auto_join AND cardinality(EXCLUDED.domains)>0,
          revision=zuse_workspace_sso.revision+1,updated_by=EXCLUDED.updated_by,updated_at=EXCLUDED.updated_at
         WHERE zuse_workspace_sso.domains IS DISTINCT FROM EXCLUDED.domains",
    )
    .bind(organization)
    .bind(domains)
    .bind(actor)
    .bind(chrono::Utc::now().timestamp_millis())
    .execute(pool)
    .await?;
    Ok(())
}

fn bearer(headers: &HeaderMap) -> Option<&str> {
    headers
        .get("authorization")?
        .to_str()
        .ok()?
        .split_once(' ')
        .map(|(_, token)| token)
}

/// How the caller signed in, when the identity service says.
pub(crate) async fn sign_in(
    state: &AppState,
    headers: &HeaderMap,
    account: &str,
) -> Result<Option<SignIn>, ApiError> {
    match bearer(headers) {
        Some(token) => state.identity.sign_in(account, token).await,
        None => Ok(None),
    }
}

/// Verified email of `account`, remembered for five minutes.
pub(crate) async fn verified_email(
    state: &AppState,
    account: &str,
) -> Result<Option<String>, ApiError> {
    const TTL: Duration = Duration::from_secs(300);
    static CACHE: OnceLock<Mutex<HashMap<String, (Option<String>, Instant)>>> = OnceLock::new();
    let cache = CACHE.get_or_init(Default::default);
    if let Some((email, at)) = cache.lock().unwrap_or_else(|e| e.into_inner()).get(account)
        && at.elapsed() < TTL
    {
        return Ok(email.clone());
    }
    let user = state
        .store
        .workspace_directory
        .as_deref()
        .ok_or_else(|| ApiError::unavailable("organizations_not_configured"))?
        .user(account)
        .await?;
    let email = user["email"]
        .as_str()
        .filter(|email| {
            !email.is_empty() && user["id"] == account && user["email_verified"] == true
        })
        .map(str::to_owned);
    let mut cache = cache.lock().unwrap_or_else(|e| e.into_inner());
    if cache.len() > 4096 {
        cache.retain(|_, (_, at)| at.elapsed() < TTL);
    }
    cache.insert(account.to_owned(), (email.clone(), Instant::now()));
    Ok(email)
}

/// Whether the caller still has to sign in through the workspace's
/// connection.
pub(crate) async fn missing(
    state: &AppState,
    headers: &HeaderMap,
    account: &str,
    organization: &str,
    policy: &Policy,
) -> Result<bool, ApiError> {
    if !policy.required {
        return Ok(false);
    }
    if sign_in(state, headers, account)
        .await?
        .is_some_and(|session| session.sso_organization.as_deref() == Some(organization))
    {
        return Ok(false);
    }
    // An address that was never confirmed says nothing about the person, so
    // it does not get them past the requirement.
    Ok(verified_email(state, account)
        .await?
        .is_none_or(|email| policy.covers(&email)))
}

/// The requirement, checked on every request about a workspace.
pub(crate) async fn enforce(
    state: &AppState,
    headers: &HeaderMap,
    access: &Access,
    kind: AccessKind,
) -> Result<(), ApiError> {
    let Some(organization) = access.scope.organization_id() else {
        return Ok(());
    };
    let policy = policy(&state.store.pool, organization).await?;
    if !policy.required {
        return Ok(());
    }
    let owner = access
        .membership
        .as_ref()
        .is_some_and(|member| member.role.slug == "owner")
        && matches!(
            kind,
            AccessKind::Membership | AccessKind::Administration | AccessKind::Billing
        );
    let account = &access.actor.account_id;
    match missing(state, headers, account, organization, &policy).await {
        Ok(false) => Ok(()),
        Ok(true) if owner => {
            if first_in_a_while(&format!("owner:{organization}:{account}")) {
                audit::record(state, access, Event::new("sso.owner_access")).await;
            }
            Ok(())
        }
        // The identity service is down: an owner still gets to the settings.
        Err(_) if owner => Ok(()),
        Ok(true) => {
            if first_in_a_while(&format!("refused:{organization}:{account}")) {
                audit::record(
                    state,
                    access,
                    Event::new("signin.refused").detail(json!({"code": REQUIRED})),
                )
                .await;
            }
            Err(ApiError::forbidden(REQUIRED))
        }
        Err(error) => Err(error),
    }
}

/// Clients ask again every few seconds; an hour of that is one entry.
fn first_in_a_while(key: &str) -> bool {
    const QUIET: Duration = Duration::from_secs(3600);
    static SEEN: OnceLock<Mutex<HashMap<String, Instant>>> = OnceLock::new();
    let mut seen = SEEN
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if seen.get(key).is_some_and(|at| at.elapsed() < QUIET) {
        return false;
    }
    if seen.len() > 4096 {
        seen.retain(|_, at| at.elapsed() < QUIET);
    }
    seen.insert(key.to_owned(), Instant::now());
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_domain_covers_its_own_addresses_only() {
        let policy = Policy {
            domains: vec!["acme.example".into()],
            ..Policy::default()
        };
        assert!(policy.covers("ada@acme.example"));
        assert!(policy.covers("ada@ACME.example"));
        assert!(!policy.covers("ada@eng.acme.example"));
        assert!(!policy.covers("ada@notacme.example"));
        assert!(!policy.covers("acme.example"));
    }
}
