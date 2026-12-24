//! The audit log of a workspace: who changed what, when and from where.
//!
//! A route records a change with one line after it succeeded:
//!
//! ```ignore
//! audit::record(&state, &access, Event::new("billing.cap.update").detail(json!({"capMicros": cap}))).await;
//! ```
//!
//! [`record_on`] does the same inside the caller's transaction. Entries are
//! append-only (migration 0125) and kept for [`RETENTION`].
//!
//! `detail` holds ids, names, roles, numbers and flags. Never a secret value,
//! a token, a chat title or message text: every admin can read and export it.
use crate::{access::Access, error::ApiError, routes::AppState};
use axum::{
    extract::Request,
    http::{HeaderMap, header},
    middleware::Next,
    response::Response,
};
use serde_json::{Value, json};
use std::time::Duration;

/// How long an entry is kept. The migration's trigger refuses to delete a
/// younger one, so change both together.
pub const RETENTION: Duration = Duration::from_secs(365 * 24 * 60 * 60);

/// The proxy's header with the caller's address, e.g. `x-forwarded-for`.
/// Unset: no address is recorded, because a caller could have written it.
pub const CLIENT_IP_HEADER: &str = "ZUSE_CLOUD_CLIENT_IP_HEADER";

/// Where a request came from.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Origin {
    pub ip: Option<String>,
    pub client: Option<String>,
}

tokio::task_local! {
    static ORIGIN: Origin;
}

impl Origin {
    fn of(headers: &HeaderMap, ip_header: Option<&str>) -> Self {
        // The last address is the one the nearest proxy saw; earlier ones
        // are whatever the caller sent.
        let ip = ip_header
            .and_then(|name| headers.get_all(name).iter().next_back())
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.rsplit(',').next())
            .and_then(|value| value.trim().parse::<std::net::IpAddr>().ok())
            .map(|ip| ip.to_string());
        let client = headers
            .get(header::USER_AGENT)
            .and_then(|value| value.to_str().ok())
            .and_then(client_name);
        Self { ip, client }
    }
}

/// A user agent short enough to keep, without control characters.
pub(crate) fn client_name(agent: &str) -> Option<String> {
    let name: String = agent
        .chars()
        .filter(|c| !c.is_control())
        .take(200)
        .collect();
    (!name.trim().is_empty()).then(|| name.trim().to_owned())
}

/// The client as people know it: "Chrome on macOS", "Zuse 0.29.4". The export
/// has the user agent as it was sent.
pub(crate) fn client_label(agent: &str) -> String {
    let first = |names: &[(&'static str, &'static str)]| {
        names
            .iter()
            .find(|(mark, _)| agent.contains(mark))
            .map(|(_, name)| *name)
    };
    if !agent.starts_with("Mozilla/") {
        // "Zuse/0.29.4 (macos)": the name and version.
        let product = agent.split_whitespace().next().unwrap_or(agent);
        return product.replacen('/', " ", 1);
    }
    let browser = first(&[
        ("Edg/", "Edge"),
        ("OPR/", "Opera"),
        ("Firefox/", "Firefox"),
        ("FxiOS/", "Firefox"),
        ("CriOS/", "Chrome"),
        ("Chrome/", "Chrome"),
        ("Safari/", "Safari"),
    ])
    .unwrap_or("Browser");
    match first(&[
        ("Windows", "Windows"),
        ("iPhone", "iOS"),
        ("iPad", "iOS"),
        ("Android", "Android"),
        ("Mac OS X", "macOS"),
        ("Linux", "Linux"),
    ]) {
        Some(system) => format!("{browser} on {system}"),
        None => browser.to_owned(),
    }
}

/// Router layer: keeps the request's origin for entries its handler records.
pub(crate) async fn origin_layer(request: Request, next: Next) -> Response {
    static HEADER: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    let name = HEADER.get_or_init(|| {
        std::env::var(CLIENT_IP_HEADER)
            .ok()
            .map(|name| name.trim().to_ascii_lowercase())
            .filter(|name| !name.is_empty())
    });
    let origin = Origin::of(request.headers(), name.as_deref());
    ORIGIN.scope(origin, next.run(request)).await
}

/// One entry. `action` is `group.thing.verb`; the group is what the log's
/// filter offers (see [`GROUPS`]).
#[derive(Clone, Debug)]
pub(crate) struct Event {
    action: String,
    target: String,
    reason: String,
    detail: Value,
}

/// What an entry says, in the past tense and without its subject: "Invited
/// ada@example.com". Every client and the export show this text.
pub(crate) fn summary(action: &str, detail: &Value) -> String {
    let text = |key: &str| detail[key].as_str().filter(|text| !text.is_empty());
    let name = |or: &str| text("name").unwrap_or(or).to_owned();
    let role = |key: &str| match text(key) {
        Some("owner") => "Owner",
        Some("admin") => "Admin",
        Some("developer") => "Developer",
        Some("billing") => "Billing",
        _ => "Member",
    };
    let dollars =
        |key: &str, per: f64| format!("${:.2}", detail[key].as_f64().unwrap_or(0.0) / per);
    let method = match text("method").unwrap_or("") {
        "sso" => "single sign-on",
        "oauth" => "a connected account",
        "password" => "a password",
        "magic_auth" => "an email code",
        "passkey" => "a passkey",
        "mfa" => "a second factor",
        _ => "another method",
    };
    match action {
        "signin.succeeded" => format!("Signed in with {method}"),
        "signin.failed" => format!("Failed to sign in with {method}"),
        "signin.refused" => "Refused: not signed in with single sign-on".into(),
        "workspace.invitation.create" => format!("Invited {}", name("someone")),
        "workspace.invitation.resend" => {
            format!("Sent the invitation to {} again", name("someone"))
        }
        "workspace.invitation.revoke" => format!("Cancelled the invitation to {}", name("someone")),
        "workspace.member.join" if text("via") == Some("sso") => {
            format!("Joined as {} with single sign-on", role("role"))
        }
        "workspace.member.join" => format!("Joined as {}", role("role")),
        "workspace.member.leave" => "Left the workspace".into(),
        "workspace.member.remove" => format!("Removed {}", name("a member")),
        "workspace.member.role" => format!(
            "Changed {} from {} to {}",
            name("a member"),
            role("from"),
            role("role")
        ),
        "sso.domain.add" => format!("Added the domain {}", name("")),
        "sso.domain.verified" => format!("Verified the domain {}", name("")),
        "sso.domain.failed" => format!("Couldn't verify the domain {}", name("")),
        "sso.domain.remove" => format!("Removed the domain {}", name("")),
        "sso.setup.open" => "Opened identity provider setup".into(),
        "sso.connection.active" => format!("Turned on the connection {}", name("")),
        "sso.connection.inactive" => format!("Turned off the connection {}", name("")),
        "sso.connection.deleted" => format!("Deleted the connection {}", name("")),
        "sso.require.on" => "Required single sign-on".into(),
        "sso.require.off" if detail["lastDomainRemoved"] == true => {
            "Stopped requiring single sign-on: no verified domain is left".into()
        }
        "sso.require.off" => "Stopped requiring single sign-on".into(),
        "sso.join.update" if detail["autoJoin"] == true => {
            format!("Let people join as {} with single sign-on", role("role"))
        }
        "sso.join.update" => "Stopped people joining with single sign-on".into(),
        "sso.owner_access" => "Opened settings as an owner without single sign-on".into(),
        "computer.create" => "Created a cloud computer".into(),
        "computer.delete" => "Deleted a cloud computer".into(),
        "computer.replace" => "Replaced a cloud computer".into(),
        "computer.pause" => "Paused a member's cloud computer".into(),
        "computer.archive" => "Archived a member's cloud computer".into(),
        "secret.create" => format!("Added the secret {}", name("")),
        "secret.update" => format!("Changed the secret {}", name("")),
        "secret.delete" => "Deleted a secret".into(),
        "connection.agent.save" => format!("Connected {}", text("provider").unwrap_or("an agent")),
        "connection.agent.remove" => "Disconnected an agent".into(),
        "connection.provider.create" => "Added a computer provider".into(),
        "connection.provider.rotate" => "Replaced a computer provider's key".into(),
        "connection.provider.remove" => "Removed a computer provider".into(),
        "connection.plugin.connect" => format!("Connected the plugin {}", name("")),
        "connection.plugin.add" => format!("Added the plugin server {}", name("")),
        "connection.plugin.remove" => "Removed a plugin server".into(),
        "connection.plugin.disconnect" => "Disconnected a plugin".into(),
        "connection.plugin.rename" => format!("Renamed a plugin to {}", name("")),
        "connection.plugin.enable" => "Turned on a plugin".into(),
        "connection.plugin.disable" => "Turned off a plugin".into(),
        "connection.plugin.share" => format!("Shared the plugin {}", name("")),
        "connection.plugin.unshare" => "Stopped sharing a plugin".into(),
        "connection.github.remove" => "Removed a GitHub installation".into(),
        "connection.github.disconnect" => "Disconnected GitHub".into(),
        "connection.slack.connect" => "Connected Slack".into(),
        "connection.slack.disconnect" => "Disconnected Slack".into(),
        "connection.discord.connect" => "Connected Discord".into(),
        "connection.discord.disconnect" => "Disconnected Discord".into(),
        "billing.cap.update" => format!("Set the overage limit to {}", dollars("capMicros", 1e6)),
        "billing.member_limits.update" => "Changed member limits".into(),
        "billing.portal.open" => "Opened the billing portal".into(),
        "billing.checkout.start" => "Started a plan checkout".into(),
        "billing.credits.start" => {
            format!("Started buying {} of credit", dollars("amountCents", 100.0))
        }
        "workspace.rename" => format!("Renamed the workspace to {}", name("")),
        "workspace.defaults.update" if text("newChatSharing") == Some("private") => {
            "Made new chats private".into()
        }
        "workspace.defaults.update" => "Shared new chats with the workspace".into(),
        "workspace.chat.sharing" => "Changed who can open a chat".into(),
        "workspace.deletion.request" => "Asked to delete the workspace".into(),
        "workspace.deletion.closed" => "Finished deleting the workspace".into(),
        "settings.models.update" => "Changed the model policy".into(),
        "settings.machine.update" => "Changed the shared machine setup".into(),
        "settings.environment.update" => "Changed a repository's environment".into(),
        "settings.project.connect" => format!("Connected the repository {}", name("")),
        "settings.project.remove" => format!("Removed the repository {}", name("")),
        "settings.automation.save" => format!("Saved the automation {}", name("")),
        "settings.github_joining.update" if detail["enabled"] == true => {
            "Let GitHub organization members join".into()
        }
        "settings.github_joining.update" => "Stopped GitHub organization members joining".into(),
        "settings.audit.export" => "Exported the audit log".into(),
        // An entry from a newer server, or one nobody wrote a sentence for.
        other => match text("name") {
            Some(name) => format!("{other} {name}"),
            None => other.to_owned(),
        },
    }
    .trim_end()
    .to_owned()
}

/// The first parts of `action` an admin can filter by, with the prefixes
/// each one covers. Clients show them in this order.
pub(crate) const GROUPS: &[(&str, &[&str])] = &[
    ("signin", &["signin."]),
    ("members", &["workspace.member.", "workspace.invitation."]),
    ("sso", &["sso."]),
    ("computers", &["computer."]),
    ("secrets", &["secret."]),
    ("connections", &["connection."]),
    ("billing", &["billing."]),
    (
        "settings",
        &[
            "settings.",
            "workspace.rename",
            "workspace.defaults.",
            "workspace.chat.",
            "workspace.deletion.",
        ],
    ),
];

/// What a filter group is called.
pub(crate) fn group_label(group: &str) -> &'static str {
    match group {
        "signin" => "Sign-ins",
        "members" => "Members",
        "sso" => "Single sign-on",
        "computers" => "Computers",
        "secrets" => "Secrets",
        "connections" => "Connections",
        "billing" => "Billing",
        _ => "Settings",
    }
}

impl Event {
    pub fn new(action: impl Into<String>) -> Self {
        Self {
            action: action.into(),
            target: String::new(),
            reason: String::new(),
            detail: json!({}),
        }
    }
    /// The id of what changed.
    pub fn target(mut self, target: impl Into<String>) -> Self {
        self.target = target.into();
        self
    }
    /// What an admin would call the target: a member's email, a secret's
    /// name, a domain.
    pub fn named(mut self, name: impl Into<String>) -> Self {
        self.detail["name"] = json!(name.into());
        self
    }
    pub fn detail(mut self, detail: Value) -> Self {
        if let (Some(all), Value::Object(more)) = (self.detail.as_object_mut(), detail) {
            all.extend(more);
        }
        self
    }
    pub fn reason(mut self, reason: impl Into<String>) -> Self {
        self.reason = reason.into();
        self
    }
}

/// Who did it: a member, or something outside the workspace.
struct Actor<'a> {
    id: &'a str,
    membership: &'a str,
    label: Option<&'a str>,
}

/// Record a change `access` made to its workspace. A failure is logged and
/// never undoes or fails the change. Nothing is written for a request that
/// is not about a workspace.
pub(crate) async fn record(state: &AppState, access: &Access, event: Event) {
    let Some(organization) = access.scope.organization_id() else {
        return;
    };
    let membership = access.membership.as_ref().map_or("", |m| m.id.as_str());
    let account = &access.actor.account_id;
    record_by(state, organization, account, membership, event).await;
}

/// [`record`] for a route that authorized the caller without an [`Access`].
pub(crate) async fn record_by(
    state: &AppState,
    organization: &str,
    account: &str,
    membership: &str,
    event: Event,
) {
    let Some(pool) = &state.store.workspace_writer else {
        return;
    };
    let action = event.action.clone();
    let actor = Actor {
        id: account,
        membership,
        label: None,
    };
    let written = async {
        let mut conn = pool.acquire().await?;
        let origin = ORIGIN.try_with(Clone::clone).unwrap_or_default();
        let now = chrono::Utc::now().timestamp_millis();
        insert(&mut conn, organization, actor, event, origin, now, None).await
    };
    if let Err(error) = written.await {
        tracing::error!(code = error.code, action, "Audit entry was not written");
    }
}

/// [`record`] on the caller's connection, so the entry and the change commit
/// together.
pub(crate) async fn record_on(
    conn: &mut sqlx::PgConnection,
    access: &Access,
    event: Event,
) -> Result<(), ApiError> {
    let Some(organization) = access.scope.organization_id() else {
        return Ok(());
    };
    let actor = Actor {
        id: &access.actor.account_id,
        membership: access.membership.as_ref().map_or("", |m| m.id.as_str()),
        label: None,
    };
    let origin = ORIGIN.try_with(Clone::clone).unwrap_or_default();
    let now = chrono::Utc::now().timestamp_millis();
    insert(conn, organization, actor, event, origin, now, None).await
}

/// Copy an event the directory reported (a sign-in, a connection an identity
/// provider's admin turned on). `source` makes copying it again a no-op.
pub(crate) async fn record_reported(
    conn: &mut sqlx::PgConnection,
    organization: &str,
    actor: (&str, Option<&str>),
    event: Event,
    origin: Origin,
    at: i64,
    source: &str,
) -> Result<(), ApiError> {
    let actor = Actor {
        id: actor.0,
        membership: "",
        label: actor.1,
    };
    insert(conn, organization, actor, event, origin, at, Some(source)).await
}

async fn insert(
    conn: &mut sqlx::PgConnection,
    organization: &str,
    actor: Actor<'_>,
    event: Event,
    origin: Origin,
    at: i64,
    source: Option<&str>,
) -> Result<(), ApiError> {
    match schema(conn).await? {
        Schema::Missing => return Ok(()),
        // Migration 0125 is not installed yet: what the older table holds.
        Schema::Basic => {
            sqlx::query("INSERT INTO zuse_workspace_audit_events(organization_id,actor_id,actor_membership_id,action,target_id,reason,created_at) VALUES($1,$2,$3,$4,$5,$6,$7)")
                .bind(organization).bind(actor.id).bind(actor.membership)
                .bind(&event.action).bind(&event.target).bind(&event.reason).bind(at)
                .execute(conn).await?;
        }
        Schema::Current => {
            sqlx::query("INSERT INTO zuse_workspace_audit_events(organization_id,actor_id,actor_membership_id,action,target_id,reason,created_at,actor_label,ip,client,detail,source_id) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12) ON CONFLICT DO NOTHING")
                .bind(organization).bind(actor.id).bind(actor.membership)
                .bind(&event.action).bind(&event.target).bind(&event.reason).bind(at)
                .bind(actor.label).bind(origin.ip).bind(origin.client).bind(&event.detail).bind(source)
                .execute(conn).await?;
        }
    }
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Schema {
    Missing,
    Basic,
    Current,
}

pub(crate) async fn schema(conn: &mut sqlx::PgConnection) -> Result<Schema, ApiError> {
    let (basic, current): (bool, bool) = sqlx::query_as(
        "SELECT to_regclass('zuse_workspace_audit_events') IS NOT NULL,to_regclass('zuse_workspace_sso') IS NOT NULL",
    )
    .fetch_one(conn)
    .await?;
    Ok(match (basic, current) {
        (false, _) => Schema::Missing,
        (true, false) => Schema::Basic,
        (true, true) => Schema::Current,
    })
}

/// Drop entries past [`RETENTION`], a batch at a time.
pub(crate) async fn forget_old(pool: &sqlx::PgPool, now: i64) -> Result<u64, ApiError> {
    if schema(&mut *pool.acquire().await?).await? != Schema::Current {
        return Ok(0);
    }
    // A minute of slack, so the trigger's clock never disagrees.
    let before = now - RETENTION.as_millis() as i64 - 60_000;
    Ok(sqlx::query("DELETE FROM zuse_workspace_audit_events WHERE event_id IN (SELECT event_id FROM zuse_workspace_audit_events WHERE created_at<$1 ORDER BY created_at LIMIT 5000)")
        .bind(before)
        .execute(pool)
        .await?
        .rows_affected())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_client_reads_as_people_know_it() {
        for (agent, label) in [
            (
                "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0 Safari/537.36",
                "Chrome on macOS",
            ),
            (
                "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0 Safari/537.36 Edg/140.0",
                "Edge on Windows",
            ),
            (
                "Mozilla/5.0 (iPhone; CPU iPhone OS 18_0 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.0 Mobile/15E148 Safari/604.1",
                "Safari on iOS",
            ),
            ("Zuse/0.29.4 (macos)", "Zuse 0.29.4"),
            ("curl", "curl"),
        ] {
            assert_eq!(client_label(agent), label);
        }
    }

    #[test]
    fn the_address_comes_from_the_configured_proxy_header_only() {
        let mut headers = HeaderMap::new();
        headers.insert("x-forwarded-for", "10.0.0.1, 203.0.113.9".parse().unwrap());
        headers.insert(header::USER_AGENT, "Zuse/0.29.4 (macos)".parse().unwrap());
        assert_eq!(Origin::of(&headers, None).ip, None);
        let origin = Origin::of(&headers, Some("x-forwarded-for"));
        assert_eq!(origin.ip.as_deref(), Some("203.0.113.9"));
        assert_eq!(origin.client.as_deref(), Some("Zuse/0.29.4 (macos)"));
        headers.insert("x-forwarded-for", "not an address".parse().unwrap());
        assert_eq!(Origin::of(&headers, Some("x-forwarded-for")).ip, None);
    }
}
