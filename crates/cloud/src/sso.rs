//! Single sign-on of a workspace: what Zuse stores and what it enforces.
//!
//! The directory holds the domains and the connection to the identity
//! provider. Zuse holds one row per workspace: whether single sign-on is
//! required, whether people may join by it, and a copy of the verified
//! domains.
//!
//! When it is required, a member whose email is on a verified domain reaches
//! the workspace only with a session that came through the workspace's own
//! connection ([`signed_in_through`]). Everyone else, and every other
//! workspace, is unaffected:
//!
//! - Members on other domains (a contractor) sign in as before.
//! - An owner always reaches the workspace's settings, so a broken
//!   connection can be fixed or the requirement turned off.
//! - Work on a member's own computer never waits on it
//!   ([`AppState::access_on_own_computer`]).
use crate::{
    access::{Access, AccessKind},
    audit::{self, Event},
    error::ApiError,
    routes::{AppState, workspace_security},
};
use axum::http::HeaderMap;
use serde_json::json;
use std::{
    collections::{BTreeMap, HashMap},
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

/// Migration 0125 is not installed: nobody has set anything up.
pub(crate) fn not_installed(error: &sqlx::Error) -> bool {
    error
        .as_database_error()
        .and_then(|error| error.code())
        .is_some_and(|code| code == "42P01")
}

pub(crate) async fn policy(pool: &sqlx::PgPool, organization: &str) -> Result<Policy, ApiError> {
    Ok(policies(pool, &[organization.to_owned()])
        .await?
        .remove(organization)
        .unwrap_or_default())
}

/// The saved rows of `organizations`, in one query: this runs on every
/// request about a workspace.
pub(crate) async fn policies(
    pool: &sqlx::PgPool,
    organizations: &[String],
) -> Result<HashMap<String, Policy>, ApiError> {
    type Row = (String, bool, bool, String, Vec<String>, i64);
    let rows: Vec<Row> = match sqlx::query_as(
        "SELECT organization_id,required,auto_join,default_role,domains,revision FROM zuse_workspace_sso WHERE organization_id=ANY($1)",
    )
    .bind(organizations)
    .fetch_all(pool)
    .await
    {
        Err(error) if not_installed(&error) => vec![],
        rows => rows?,
    };
    Ok(rows
        .into_iter()
        .map(
            |(organization, required, auto_join, default_role, domains, revision)| {
                let policy = Policy {
                    required,
                    auto_join,
                    default_role,
                    domains,
                    revision,
                };
                (organization, policy)
            },
        )
        .collect())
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

/// The workspace whose identity provider vouched for the caller when this
/// session began, or `None` when nothing proves one.
///
/// A session can move to another workspace later, so its current one proves
/// nothing. The proof is what the directory reported at the sign-in: a session
/// that began in the workspace, right after the workspace's connection let the
/// same person in. Both reports are stored as they happen and never change.
pub(crate) async fn signed_in_through(
    state: &AppState,
    headers: &HeaderMap,
    account: &str,
) -> Result<Option<String>, ApiError> {
    let Some(token) = bearer(headers) else {
        return Ok(None);
    };
    let Some((session, began)) = state.identity.sso_session(account, token).await? else {
        return Ok(None);
    };
    let known = proof(state, account, &session).await?;
    if known.is_some() || began < chrono::Utc::now().timestamp_millis() - workspace_security::RECENT
    {
        return Ok(known);
    }
    // Someone who signed in seconds ago: the reports are not copied yet. The
    // requests that wait here together share one look, by session.
    static LOOKS: tokio::sync::Mutex<BTreeMap<String, Instant>> =
        tokio::sync::Mutex::const_new(BTreeMap::new());
    const QUIET: Duration = Duration::from_secs(10);
    const PAUSE: Duration = Duration::from_millis(if cfg!(test) { 1 } else { 700 });
    let mut looks = LOOKS.lock().await;
    looks.retain(|_, at| at.elapsed() < QUIET);
    let known = proof(state, account, &session).await?;
    if known.is_some() || looks.contains_key(&session) {
        return Ok(known);
    }
    for attempt in 0..3 {
        if attempt > 0 {
            tokio::time::sleep(PAUSE).await;
        }
        workspace_security::copy_recent_sign_ins(state).await?;
        let known = proof(state, account, &session).await?;
        if known.is_some() {
            return Ok(known);
        }
    }
    // Only a finished look counts: one whose caller hung up settled nothing.
    looks.insert(session, Instant::now());
    Ok(None)
}

/// The last connection that let `account` in before `session` began counts,
/// and only when the session began in that same workspace.
async fn proof(state: &AppState, account: &str, session: &str) -> Result<Option<String>, ApiError> {
    let proof = sqlx::query_scalar(
        "SELECT s.organization_id FROM zuse_workspace_sso_sign_ins s WHERE s.session_id=$1 AND s.account_id=$2
          AND s.organization_id=(SELECT v.organization_id FROM zuse_workspace_sso_sign_ins v
           WHERE v.account_id=s.account_id AND v.session_id IS NULL AND v.at BETWEEN s.at-$3 AND s.at+$4
           ORDER BY v.at DESC,v.event_id DESC LIMIT 1)",
    )
    .bind(session)
    .bind(account)
    // From the identity provider's answer to the session: usually a second.
    .bind(600_000_i64)
    .bind(2_000_i64)
    .fetch_optional(&state.store.pool)
    .await;
    match proof {
        Err(error) if not_installed(&error) => Ok(None),
        proof => Ok(proof?),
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
    let through = signed_in_through(state, headers, account).await;
    if matches!(&through, Ok(Some(proven)) if proven == organization) {
        return Ok(false);
    }
    // An address that was never confirmed says nothing about the person, so
    // it does not get them past the requirement.
    let covered = verified_email(state, account)
        .await?
        .is_none_or(|email| policy.covers(&email));
    if covered {
        // Nobody could say how they signed in: not a refusal, but no entry.
        through?;
    }
    Ok(covered)
}

tokio::task_local! {
    static OPEN_CONNECTION: ();
}

/// Checks a connection that is already open. A refusal closes it and is not in
/// the audit log: after signing in again, the old session's connection ends
/// like this, and nobody was kept out.
pub(crate) async fn recheck<T>(check: impl Future<Output = T>) -> T {
    OPEN_CONNECTION.scope((), check).await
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
    let is_owner = access
        .membership
        .as_ref()
        .is_some_and(|member| member.role.slug == "owner");
    let owner = is_owner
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
            // An owner's visit is one entry, `sso.owner_access`.
            let open = OPEN_CONNECTION.try_with(|_| ()).is_ok();
            if !is_owner && !open && first_in_a_while(&format!("refused:{organization}:{account}"))
            {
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

/// Whether `key` was not seen for an hour, remembering it now. Clients ask
/// again every few seconds; an hour of that is one entry.
fn first_in_a_while(key: &str) -> bool {
    const HOUR: Duration = Duration::from_secs(3600);
    static SEEN: OnceLock<Mutex<HashMap<String, Instant>>> = OnceLock::new();
    let mut seen = SEEN
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if seen.get(key).is_some_and(|at| at.elapsed() < HOUR) {
        return false;
    }
    if seen.len() > 4096 {
        seen.retain(|_, at| at.elapsed() < HOUR);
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
