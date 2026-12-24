//! Single sign-on settings of a workspace: its domains, the connection to
//! its identity provider and what is required of members.
//!
//! The directory owns domains and connections. An admin sets the connection
//! up in the directory's own setup pages, opened with a link that works for
//! a few minutes; certificates and client secrets never pass through Zuse.
use super::*;
use crate::{
    audit::{Origin, client_name, record_reported},
    github::native::organizations::{Directory, WorkosDirectory},
    sso::{self, Policy},
};
use reqwest::Method;

/// The directory's setup links stop working after this long.
const LINK_LIFETIME_MS: i64 = 5 * 60 * 1000;

/// Addresses anyone can have. The directory refuses them too.
const PUBLIC_DOMAINS: &[&str] = &[
    "aol.com",
    "duck.com",
    "fastmail.com",
    "gmail.com",
    "gmx.com",
    "gmx.net",
    "googlemail.com",
    "hey.com",
    "hotmail.com",
    "icloud.com",
    "live.com",
    "mail.com",
    "me.com",
    "msn.com",
    "outlook.com",
    "pm.me",
    "proton.me",
    "protonmail.com",
    "qq.com",
    "yahoo.com",
    "yandex.com",
    "zoho.com",
];

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NewDomain {
    domain: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct DomainAction {
    domain_id: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Update {
    required: bool,
    auto_join: bool,
    /// Role of people who join by single sign-on: `member` or `developer`.
    default_role: String,
    /// The revision the caller read; `0` when nothing was saved yet.
    expected_revision: i64,
}

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/v1/workspace/security", get(read).put(update))
        .route("/v1/workspace/security/domains", post(add_domain))
        .route("/v1/workspace/security/domains/verify", post(verify_domain))
        .route("/v1/workspace/security/domains/remove", post(remove_domain))
        .route("/v1/workspace/security/portal", post(portal))
        .layer(DefaultBodyLimit::max(4096))
}

pub(super) fn organization(access: &Access) -> Result<&str, ApiError> {
    access
        .scope
        .organization_id()
        .ok_or_else(|| ApiError::bad_request("workspace_scope_required"))
}

fn directory(state: &AppState) -> Result<&WorkosDirectory, ApiError> {
    workspace_members::directory(state)
}

/// The admin and the pool, once the migration is installed.
async fn admin(state: &AppState, headers: &HeaderMap) -> Result<(Access, sqlx::PgPool), ApiError> {
    let access = state.access(headers, AccessKind::Administration).await?;
    organization(&access)?;
    let pool = state
        .store
        .workspace_writer
        .clone()
        .ok_or_else(|| ApiError::unavailable("workspace_writes_disabled"))?;
    if !sso::installed(&pool).await? {
        return Err(ApiError::unavailable("workspace_security_unavailable"));
    }
    Ok((access, pool))
}

/// The TXT record that proves a domain.
fn record(domain: &Value) -> Value {
    let Some(token) = domain["verification_token"]
        .as_str()
        .filter(|token| !token.is_empty())
    else {
        return Value::Null;
    };
    let prefix = domain["verification_prefix"]
        .as_str()
        .filter(|prefix| !prefix.is_empty())
        .unwrap_or("verification_token");
    json!({"type": "TXT", "name": domain["domain"], "value": format!("{prefix}={token}")})
}

fn verified(domains: &[Value]) -> Vec<String> {
    let mut names: Vec<String> = domains
        .iter()
        .filter(|domain| domain["state"] == "verified")
        .filter_map(|domain| domain["domain"].as_str())
        .map(str::to_ascii_lowercase)
        .collect();
    names.sort();
    names.dedup();
    names
}

async fn domains(api: &WorkosDirectory, organization: &str) -> Result<Vec<Value>, ApiError> {
    let row = api
        .request(
            Method::GET,
            api.endpoint(&["organizations", organization]),
            None,
        )
        .await?;
    // An answer that leaves something out must not read as "no domains": that
    // would turn the requirement off.
    let complete = |domain: &Value| {
        ["id", "domain", "state"]
            .iter()
            .all(|key| domain[*key].as_str().is_some_and(|text| !text.is_empty()))
    };
    row["domains"]
        .as_array()
        .filter(|domains| row["id"] == organization && domains.iter().all(complete))
        .cloned()
        .ok_or_else(|| ApiError::unavailable("organizations_invalid_response"))
}

/// The connection members sign in with: the active one, or the one being
/// set up.
async fn connection(api: &WorkosDirectory, organization: &str) -> Result<Option<Value>, ApiError> {
    let mut url = api.endpoint(&["connections"]);
    url.query_pairs_mut()
        .append_pair("organization_id", organization)
        .append_pair("limit", "100");
    let page = api.request(Method::GET, url, None).await?;
    let mut rows: Vec<&Value> = page["data"]
        .as_array()
        .ok_or_else(|| ApiError::unavailable("organizations_invalid_response"))?
        .iter()
        .filter(|row| row["organization_id"] == organization)
        .collect();
    rows.sort_by_key(|row| row["state"] != "active");
    Ok(rows.first().map(|row| {
        json!({
            "id": row["id"],
            "name": row["name"],
            "type": row["connection_type"],
            "state": row["state"],
        })
    }))
}

/// Store the verified domains when the directory has other ones.
async fn sync_domains(
    state: &AppState,
    pool: &sqlx::PgPool,
    organization: &str,
    domains: &[Value],
    actor: &str,
) -> Result<Policy, ApiError> {
    let names = verified(domains);
    let policy = sso::policy(pool, organization).await?;
    if policy.domains == names {
        return Ok(policy);
    }
    sso::save_domains(pool, organization, &names, actor).await?;
    let saved = sso::policy(pool, organization).await?;
    if policy.required && !saved.required {
        let event = Event::new("sso.require.off").detail(json!({"lastDomainRemoved": true}));
        audit::record_by(state, organization, actor, "", event).await;
    }
    Ok(saved)
}

async fn view(
    state: &AppState,
    headers: &HeaderMap,
    access: &Access,
    pool: &sqlx::PgPool,
) -> Result<Value, ApiError> {
    let api = directory(state)?;
    let org = organization(access)?;
    let account = &access.actor.account_id;
    let domains = domains(api, org).await?;
    let connection = connection(api, org).await?;
    let policy = sync_domains(state, pool, org, &domains, account).await?;
    let signed_in = sso::signed_in_through(state, headers, account)
        .await
        .ok()
        .flatten()
        .is_some_and(|proven| proven == org);
    let domains: Vec<Value> = domains
        .iter()
        .map(|domain| {
            json!({
                "id": domain["id"],
                "domain": domain["domain"],
                "state": domain["state"],
                "record": record(domain),
            })
        })
        .collect();
    Ok(json!({
        "domains": domains,
        "connection": connection,
        "required": policy.required,
        "autoJoin": policy.auto_join,
        "defaultRole": policy.default_role,
        "revision": policy.revision,
        "signedInWithSso": signed_in,
    }))
}

async fn read(State(state): State<AppState>, headers: HeaderMap) -> Result<Json<Value>, ApiError> {
    let (access, pool) = admin(&state, &headers).await?;
    Ok(Json(view(&state, &headers, &access, &pool).await?))
}

async fn update(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<Update>,
) -> Result<Json<Value>, ApiError> {
    let (access, pool) = admin(&state, &headers).await?;
    let org = organization(&access)?;
    if !["member", "developer"].contains(&body.default_role.as_str())
        || !(0..i64::MAX).contains(&body.expected_revision)
    {
        return Err(ApiError::bad_request("workspace_security_invalid"));
    }
    let api = directory(&state)?;
    let before = sync_domains(
        &state,
        &pool,
        org,
        &domains(api, org).await?,
        &access.actor.account_id,
    )
    .await?;
    if (body.required || body.auto_join) && before.domains.is_empty() {
        return Err(ApiError::conflict("workspace_domain_required"));
    }
    // Only turning it on needs a working connection: with a broken one, an
    // admin must still be able to change everything else.
    if body.required
        && !before.required
        && connection(api, org)
            .await?
            .is_none_or(|connection| connection["state"] != "active")
    {
        return Err(ApiError::conflict("workspace_sso_connection_required"));
    }
    let mut tx = pool.begin().await?;
    super::workspace_administration::lock_open(&mut tx, org).await?;
    let saved = sqlx::query(
        "INSERT INTO zuse_workspace_sso(organization_id,required,auto_join,default_role,domains,revision,updated_by,updated_at)
         SELECT $1,$2,$3,$4,$5,1,$6,$7 WHERE $8=0 OR EXISTS(SELECT 1 FROM zuse_workspace_sso WHERE organization_id=$1)
         ON CONFLICT(organization_id) DO UPDATE SET required=EXCLUDED.required,auto_join=EXCLUDED.auto_join,default_role=EXCLUDED.default_role,
          revision=zuse_workspace_sso.revision+1,updated_by=EXCLUDED.updated_by,updated_at=EXCLUDED.updated_at
         WHERE zuse_workspace_sso.revision=$8",
    )
    .bind(org)
    .bind(body.required)
    .bind(body.auto_join)
    .bind(&body.default_role)
    .bind(&before.domains)
    .bind(&access.actor.account_id)
    .bind(chrono::Utc::now().timestamp_millis())
    .bind(body.expected_revision)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if saved != 1 {
        return Err(ApiError::conflict("workspace_security_changed"));
    }
    if body.required != before.required {
        let action = if body.required {
            "sso.require.on"
        } else {
            "sso.require.off"
        };
        audit::record_on(&mut tx, &access, Event::new(action)).await?;
    }
    if body.auto_join != before.auto_join || body.default_role != before.default_role {
        let event = Event::new("sso.join.update")
            .detail(json!({"autoJoin": body.auto_join, "role": body.default_role}));
        audit::record_on(&mut tx, &access, event).await?;
    }
    tx.commit().await?;
    Ok(Json(view(&state, &headers, &access, &pool).await?))
}

/// A bare domain name, lowercase. International names use their ASCII form.
fn domain_name(input: &str) -> Result<String, ApiError> {
    let name = input.trim().trim_start_matches('@').to_ascii_lowercase();
    let label = |label: &str| {
        !label.is_empty()
            && label.len() <= 63
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
    };
    if name.len() > 253 || !name.contains('.') || !name.split('.').all(label) {
        return Err(ApiError::bad_request("workspace_domain_invalid"));
    }
    if PUBLIC_DOMAINS.contains(&name.as_str()) {
        return Err(ApiError::bad_request("workspace_domain_public"));
    }
    Ok(name)
}

async fn add_domain(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<NewDomain>,
) -> Result<Json<Value>, ApiError> {
    let (access, pool) = admin(&state, &headers).await?;
    let org = organization(&access)?;
    super::workspace_administration::require_open(&pool, org).await?;
    let name = domain_name(&body.domain)?;
    let api = directory(&state)?;
    if domains(api, org).await?.iter().any(|d| {
        d["domain"]
            .as_str()
            .is_some_and(|known| known.eq_ignore_ascii_case(&name))
    }) {
        return Ok(Json(view(&state, &headers, &access, &pool).await?));
    }
    let added = api
        .request(
            Method::POST,
            api.endpoint(&["organization_domains"]),
            Some(json!({"organization_id": org, "domain": name})),
        )
        .await
        .map_err(|error| match error.status {
            StatusCode::CONFLICT => ApiError::conflict("workspace_domain_taken"),
            StatusCode::BAD_REQUEST => ApiError::bad_request("workspace_domain_refused"),
            _ => error,
        })?;
    let event = Event::new("sso.domain.add")
        .target(added["id"].as_str().unwrap_or(""))
        .named(&name);
    audit::record(&state, &access, event).await;
    Ok(Json(view(&state, &headers, &access, &pool).await?))
}

/// The domain with `id`, only when it is this workspace's.
async fn own_domain(api: &WorkosDirectory, org: &str, id: &str) -> Result<Value, ApiError> {
    let not_found = || ApiError::not_found("workspace_domain_not_found");
    if id.is_empty() || id.len() > 256 {
        return Err(not_found());
    }
    domains(api, org)
        .await?
        .into_iter()
        .find(|domain| domain["id"] == id)
        .ok_or_else(not_found)
}

/// Look the record up again now. The directory also keeps looking on its own.
async fn verify_domain(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<DomainAction>,
) -> Result<Json<Value>, ApiError> {
    let (access, pool) = admin(&state, &headers).await?;
    let api = directory(&state)?;
    let domain = own_domain(api, organization(&access)?, &body.domain_id).await?;
    if domain["state"] != "verified" {
        let checked = api
            .request(
                Method::POST,
                api.endpoint(&["organization_domains", &body.domain_id, "verify"]),
                None,
            )
            .await?;
        if checked["state"] == "verified" {
            let event = Event::new("sso.domain.verified")
                .target(&body.domain_id)
                .named(domain["domain"].as_str().unwrap_or(""));
            audit::record(&state, &access, event).await;
        }
    }
    Ok(Json(view(&state, &headers, &access, &pool).await?))
}

async fn remove_domain(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<DomainAction>,
) -> Result<Json<Value>, ApiError> {
    let (access, pool) = admin(&state, &headers).await?;
    let org = organization(&access)?;
    let api = directory(&state)?;
    let domain = own_domain(api, org, &body.domain_id).await?;
    api.request(
        Method::DELETE,
        api.endpoint(&["organization_domains", &body.domain_id]),
        None,
    )
    .await?;
    let event = Event::new("sso.domain.remove")
        .target(&body.domain_id)
        .named(domain["domain"].as_str().unwrap_or(""));
    audit::record(&state, &access, event).await;
    Ok(Json(view(&state, &headers, &access, &pool).await?))
}

/// A link to the directory's setup pages for this workspace.
async fn portal(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let (access, pool) = admin(&state, &headers).await?;
    let org = organization(&access)?;
    super::workspace_administration::require_open(&pool, org).await?;
    let api = directory(&state)?;
    let answer = api
        .request(
            Method::POST,
            api.endpoint(&["portal", "generate_link"]),
            Some(json!({"organization": org, "intent": "sso"})),
        )
        .await?;
    let url = answer["link"]
        .as_str()
        .filter(|link| {
            link.starts_with("https://")
                || (cfg!(any(test, feature = "local-acceptance"))
                    && link.starts_with("http://127.0.0.1:"))
        })
        .ok_or_else(|| ApiError::unavailable("organizations_invalid_response"))?;
    audit::record(&state, &access, Event::new("sso.setup.open")).await;
    let expires = chrono::Utc::now().timestamp_millis() + LINK_LIFETIME_MS;
    Ok(Json(json!({"url": url, "expiresAt": expires})))
}

/// Add the caller to the workspace whose identity provider they just signed
/// in with, when its admins allow it. Whether anything changed; a failure is
/// logged and leaves them out until the next listing.
pub(super) async fn join_by_sign_in(
    state: &AppState,
    headers: &HeaderMap,
    account: &str,
    workspaces: &[Value],
) -> bool {
    match try_join(state, headers, account, workspaces).await {
        Ok(joined) => joined,
        Err(error) => {
            tracing::warn!(code = error.code, "Joining by single sign-on deferred");
            false
        }
    }
}

async fn try_join(
    state: &AppState,
    headers: &HeaderMap,
    account: &str,
    workspaces: &[Value],
) -> Result<bool, ApiError> {
    let Some(pool) = &state.store.workspace_writer else {
        return Ok(false);
    };
    // Most requests stop here, before anything is asked of the directory.
    let open: Vec<String> = match sqlx::query_scalar(
        "SELECT domain FROM zuse_workspace_sso,unnest(domains) domain WHERE auto_join",
    )
    .fetch_all(pool)
    .await
    {
        Err(error) if sso::not_installed(&error) => return Ok(false),
        open => open?,
    };
    if open.is_empty() {
        return Ok(false);
    }
    let Some(email) = sso::verified_email(state, account).await? else {
        return Ok(false);
    };
    if !email
        .rsplit_once('@')
        .is_some_and(|(_, domain)| open.iter().any(|name| name.eq_ignore_ascii_case(domain)))
    {
        return Ok(false);
    }
    let Some(organization) = sso::signed_in_through(state, headers, account).await? else {
        return Ok(false);
    };
    if workspaces
        .iter()
        .any(|row| row["id"] == organization.as_str())
    {
        return Ok(false);
    }
    let policy = sso::policy(pool, &organization).await?;
    if !policy.auto_join || !policy.covers(&email) {
        return Ok(false);
    }
    super::workspace_administration::require_open(pool, &organization).await?;
    // Someone an admin removed, or who left, comes back by invitation only.
    if table_installed(pool, "zuse_workspace_member_changes").await?
        && sqlx::query_scalar::<_, bool>("SELECT EXISTS(SELECT 1 FROM zuse_workspace_member_changes WHERE organization_id=$1 AND target_user_id=$2 AND desired_role IS NULL)")
            .bind(&organization)
            .bind(account)
            .fetch_one(pool)
            .await?
    {
        return Ok(false);
    }
    let api = directory(state)?;
    // An invitation or a suspended membership is decided elsewhere.
    if api
        .members(&organization)
        .await?
        .iter()
        .any(|member| member.user_id == account)
    {
        return Ok(false);
    }
    let created = api
        .request(
            Method::POST,
            api.endpoint(&["user_management", "organization_memberships"]),
            Some(json!({"organization_id": organization, "user_id": account, "role_slug": policy.default_role})),
        )
        .await?;
    let membership = created["id"].as_str().unwrap_or("");
    let event = Event::new("workspace.member.join")
        .target(membership)
        .named(&email)
        .detail(json!({"role": policy.default_role, "via": "sso"}));
    audit::record_by(state, &organization, account, membership, event).await;
    Ok(true)
}

async fn table_installed(pool: &sqlx::PgPool, table: &str) -> Result<bool, ApiError> {
    Ok(sqlx::query_scalar("SELECT to_regclass($1) IS NOT NULL")
        .bind(table)
        .fetch_one(pool)
        .await?)
}

/// How often the directory's events are read.
const POLL_MS: i64 = 30_000;
const EVENTS: &[&str] = &[
    "authentication.sso_succeeded",
    "authentication.sso_failed",
    "authentication.oauth_succeeded",
    "authentication.oauth_failed",
    "authentication.password_succeeded",
    "authentication.password_failed",
    "authentication.magic_auth_succeeded",
    "authentication.magic_auth_failed",
    "authentication.passkey_succeeded",
    "authentication.passkey_failed",
    "authentication.mfa_failed",
    "connection.activated",
    "connection.deactivated",
    "connection.deleted",
    "organization_domain.verified",
    "organization_domain.verification_failed",
    "session.created",
];
/// What proves that a session came through a workspace's connection.
const PROOF_EVENTS: &[&str] = &["authentication.sso_succeeded", "session.created"];

/// Keep what an event says about a single sign-on, for
/// [`sso::signed_in_through`]: that a connection let someone in, or that a
/// session began and in which workspace.
async fn remember_sign_in(pool: &sqlx::PgPool, event: &Value) -> Result<(), ApiError> {
    let data = &event["data"];
    let (organization, session) = match event["event"].as_str() {
        Some("authentication.sso_succeeded") => (&data["sso"]["organization_id"], None),
        Some("session.created") => (&data["organization_id"], data["id"].as_str()),
        _ => return Ok(()),
    };
    let (Some(id), Some(account), Some(organization), Some(at)) = (
        event["id"].as_str(),
        data["user_id"].as_str(),
        organization.as_str(),
        event_time(event),
    ) else {
        return Ok(());
    };
    if event["event"] == "session.created" && session.is_none() {
        return Ok(());
    }
    sqlx::query("INSERT INTO zuse_workspace_sso_sign_ins(event_id,account_id,organization_id,session_id,at) VALUES($1,$2,$3,$4,$5) ON CONFLICT DO NOTHING")
        .bind(id)
        .bind(account)
        .bind(organization)
        .bind(session)
        .bind(at)
        .execute(pool)
        .await?;
    Ok(())
}

/// How far back a look for a sign-in that was not copied yet goes, in ms.
pub(crate) const RECENT: i64 = 10 * 60_000;

/// Read the sign-ins of the last minutes now, for someone whose session is
/// newer than the last regular read.
pub(crate) async fn copy_recent_sign_ins(state: &AppState) -> Result<(), ApiError> {
    let (Some(pool), Some(api)) = (
        &state.store.workspace_writer,
        state.store.workspace_directory.as_deref(),
    ) else {
        return Ok(());
    };
    let started = chrono::Utc::now().timestamp_millis() - RECENT;
    let mut after: Option<String> = None;
    for _ in 0..10 {
        let page = events(api, PROOF_EVENTS, after.as_deref(), started).await?;
        let rows = page["data"]
            .as_array()
            .ok_or_else(|| ApiError::unavailable("organizations_invalid_response"))?;
        for event in rows {
            remember_sign_in(pool, event).await?;
        }
        after = rows
            .last()
            .and_then(|event| event["id"].as_str())
            .map(str::to_owned);
        if after.is_none() || page["list_metadata"]["after"].is_null() {
            break;
        }
    }
    Ok(())
}

impl AppState {
    /// Copy sign-ins and identity provider changes from the directory into
    /// the audit logs they belong to, and drop entries past their retention.
    /// Called every few seconds by every API server; one of them at a time
    /// does the work.
    pub async fn follow_workspace_security(&self) -> Result<(), ApiError> {
        let (Some(pool), Some(api)) = (
            &self.store.workspace_writer,
            self.store.workspace_directory.as_deref(),
        ) else {
            return Ok(());
        };
        if !self.organizations_enabled || !sso::installed(pool).await? {
            return Ok(());
        }
        let now = chrono::Utc::now().timestamp_millis();
        // The log starts when this first runs: earlier sign-ins are not copied.
        sqlx::query("INSERT INTO zuse_workspace_event_cursor(started_at,updated_at) VALUES($1,0) ON CONFLICT DO NOTHING")
            .bind(now)
            .execute(pool)
            .await?;
        let turn: Option<(Option<String>, i64)> = sqlx::query_as(
            "UPDATE zuse_workspace_event_cursor SET updated_at=$1 WHERE updated_at<=$1-$2 RETURNING after_id,started_at",
        )
        .bind(now)
        .bind(POLL_MS)
        .fetch_optional(pool)
        .await?;
        let Some((mut after, started)) = turn else {
            return Ok(());
        };
        audit::forget_old(pool, now).await?;
        // A session that is a year old signs in again.
        sqlx::query("DELETE FROM zuse_workspace_sso_sign_ins WHERE at<$1")
            .bind(now - audit::RETENTION.as_millis() as i64)
            .execute(pool)
            .await?;
        // A busy half minute continues in the next turn.
        for _ in 0..10 {
            let page = match events(api, EVENTS, after.as_deref(), started).await {
                // The directory forgot that event (it keeps them 30 days).
                Err(error) if error.status == StatusCode::BAD_REQUEST && after.is_some() => {
                    tracing::warn!("Directory event cursor expired; continuing from now");
                    sqlx::query(
                        "UPDATE zuse_workspace_event_cursor SET after_id=NULL,started_at=$1",
                    )
                    .bind(now)
                    .execute(pool)
                    .await?;
                    return Ok(());
                }
                page => page?,
            };
            let rows = page["data"]
                .as_array()
                .ok_or_else(|| ApiError::unavailable("organizations_invalid_response"))?;
            for event in rows {
                let Err(error) = self.copy_event(pool, api, event).await else {
                    continue;
                };
                // Tried again next turn, but one event nobody can place must
                // not hold up the rest for long.
                if event_time(event).is_some_and(|at| at > now - 3_600_000) {
                    return Err(error);
                }
                tracing::warn!(code = error.code, "Directory event skipped");
            }
            let Some(last) = rows.last().and_then(|event| event["id"].as_str()) else {
                return Ok(());
            };
            sqlx::query("UPDATE zuse_workspace_event_cursor SET after_id=$1")
                .bind(last)
                .execute(pool)
                .await?;
            after = Some(last.to_owned());
            if page["list_metadata"]["after"].is_null() {
                return Ok(());
            }
        }
        Ok(())
    }

    async fn copy_event(
        &self,
        pool: &sqlx::PgPool,
        api: &WorkosDirectory,
        event: &Value,
    ) -> Result<(), ApiError> {
        let (Some(id), Some(kind)) = (event["id"].as_str(), event["event"].as_str()) else {
            return Ok(());
        };
        remember_sign_in(pool, event).await?;
        let data = &event["data"];
        let at = event_time(event).unwrap_or_else(|| chrono::Utc::now().timestamp_millis());
        if let Some(sign_in) = kind.strip_prefix("authentication.") {
            let (method, result) = sign_in.rsplit_once('_').unwrap_or((sign_in, ""));
            let mut entry =
                Event::new(format!("signin.{result}")).detail(json!({"method": method}));
            if let Some(code) = data["error"]["code"].as_str() {
                entry = entry.detail(json!({"code": code}));
            }
            let origin = Origin {
                ip: data["ip_address"].as_str().map(str::to_owned),
                client: data["user_agent"].as_str().and_then(client_name),
            };
            let user = data["user_id"].as_str().unwrap_or("");
            let email = data["email"].as_str();
            for organization in sign_in_workspaces(pool, data).await? {
                record_reported(
                    &mut *pool.acquire().await?,
                    &organization,
                    (user, email),
                    entry.clone(),
                    origin.clone(),
                    at,
                    id,
                )
                .await?;
            }
            return Ok(());
        }
        let subject = match &data["organization_domain"] {
            Value::Null => data,
            nested => nested,
        };
        let Some(organization) = subject["organization_id"].as_str() else {
            return Ok(());
        };
        let (action, name) = match kind {
            "connection.activated" => ("sso.connection.active", &subject["name"]),
            "connection.deactivated" => ("sso.connection.inactive", &subject["name"]),
            "connection.deleted" => ("sso.connection.deleted", &subject["name"]),
            "organization_domain.verified" => ("sso.domain.verified", &subject["domain"]),
            "organization_domain.verification_failed" => ("sso.domain.failed", &subject["domain"]),
            _ => return Ok(()),
        };
        if action == "sso.domain.verified" {
            // Verified while nobody had the settings open.
            match domains(api, organization).await {
                Ok(domains) => {
                    sync_domains(self, pool, organization, &domains, "").await?;
                }
                Err(error) if error.status == StatusCode::NOT_FOUND => {}
                Err(error) => return Err(error),
            }
        }
        let entry = Event::new(action)
            .target(subject["id"].as_str().unwrap_or(""))
            .named(name.as_str().unwrap_or(""));
        record_reported(
            &mut *pool.acquire().await?,
            organization,
            ("", None),
            entry,
            Origin::default(),
            at,
            id,
        )
        .await
    }
}

/// The workspaces a sign-in is about: the one whose connection was used, and
/// the one that verified the domain of the address. Signing in to Zuse any
/// other way is nobody else's business, so a contractor's client does not see
/// it.
async fn sign_in_workspaces(pool: &sqlx::PgPool, data: &Value) -> Result<Vec<String>, ApiError> {
    let domain = data["email"]
        .as_str()
        .and_then(|email| email.rsplit_once('@'))
        .map(|(_, domain)| domain.to_ascii_lowercase());
    let mut workspaces: Vec<String> =
        sqlx::query_scalar("SELECT organization_id FROM zuse_workspace_sso WHERE $1=ANY(domains)")
            .bind(domain)
            .fetch_all(pool)
            .await?;
    if let Some(through) = data["sso"]["organization_id"].as_str()
        && !workspaces.iter().any(|known| known == through)
    {
        workspaces.push(through.to_owned());
    }
    Ok(workspaces)
}

pub(crate) fn event_time(event: &Value) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(event["created_at"].as_str()?)
        .ok()
        .map(|at| at.timestamp_millis())
}

async fn events(
    api: &WorkosDirectory,
    kinds: &[&str],
    after: Option<&str>,
    started: i64,
) -> Result<Value, ApiError> {
    let mut url = api.endpoint(&["events"]);
    {
        let mut query = url.query_pairs_mut();
        for event in kinds {
            query.append_pair("events", event);
        }
        query.append_pair("limit", "100");
        match after {
            Some(after) => query.append_pair("after", after),
            None => query.append_pair(
                "range_start",
                &chrono::DateTime::from_timestamp_millis(started)
                    .unwrap_or_default()
                    .to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
            ),
        };
    }
    api.request(Method::GET, url, None).await
}

#[cfg(test)]
mod tests;
