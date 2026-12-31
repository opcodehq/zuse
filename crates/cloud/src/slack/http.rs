use super::*;
use axum::{
    Form, Json,
    body::Bytes,
    extract::{Query, State},
    http::{HeaderMap, HeaderValue, header},
    response::{Html, IntoResponse, Redirect, Response},
};
use hmac::{Hmac, Mac};
use sha2::Sha256;

pub(super) fn verify(
    secret: &str,
    headers: &HeaderMap,
    body: &[u8],
    seconds: i64,
) -> Result<(), ApiError> {
    let timestamp = headers
        .get("x-slack-request-timestamp")
        .and_then(|h| h.to_str().ok())
        .ok_or_else(invalid)?;
    let parsed = timestamp.parse::<i64>().map_err(|_| invalid())?;
    if seconds.abs_diff(parsed) > 300 {
        return Err(ApiError::unauthorized("slack_request_expired"));
    }
    let signature = headers
        .get("x-slack-signature")
        .and_then(|h| h.to_str().ok())
        .and_then(|v| v.strip_prefix("v0="))
        .filter(|v| v.len() == 64 && v.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or_else(invalid)?;
    let mut bytes = [0u8; 32];
    for (index, byte) in bytes.iter_mut().enumerate() {
        *byte =
            u8::from_str_radix(&signature[index * 2..index * 2 + 2], 16).map_err(|_| invalid())?;
    }
    let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).map_err(|_| invalid())?;
    mac.update(format!("v0:{timestamp}:").as_bytes());
    mac.update(body);
    mac.verify_slice(&bytes)
        .map_err(|_| ApiError::unauthorized("invalid_slack_signature"))
}

pub(super) fn event(body: &Value, bot: &str) -> Option<Event> {
    if body["type"] != "event_callback" {
        return None;
    }
    let ev = &body["event"];
    if ev["bot_id"].as_str().is_some_and(|id| !id.is_empty())
        || ev["subtype"].as_str().is_some_and(|v| v != "file_share")
    {
        return None;
    }
    let string = |v: &Value| {
        v.as_str()
            .filter(|s| !s.is_empty() && s.len() <= 256)
            .map(str::to_owned)
    };
    let team = string(&body["team_id"])?;
    let id = string(&body["event_id"])?;
    let channel = string(&ev["channel"])?;
    let user = string(&ev["user"])?;
    let ts = string(&ev["ts"])?;
    let text = ev["text"].as_str().unwrap_or("");
    if ev["type"] != "app_mention"
        && !(ev["type"] == "message"
            && ev["channel_type"] == "im"
            && (ev["thread_ts"].is_null() || text.contains(&format!("<@{bot}>"))))
    {
        return None;
    }
    let mut files = vec![];
    super::attachments::add(&mut files, super::attachments::attached(ev));
    // Slack's own limit is in characters; a long message in a script that
    // takes several bytes per character still reaches the agent whole.
    let too_large = text.chars().count() > super::context::MESSAGE_CHARS;
    Some(Event {
        result_message: None,
        result_command: None,
        intern: None,
        intern_routes: Vec::new(),
        persona: None,
        team,
        id,
        channel,
        user,
        ts: ts.clone(),
        thread: string(&ev["thread_ts"]).unwrap_or(ts),
        text: if too_large {
            String::new()
        } else {
            text.into()
        },
        files,
        too_large,
        generation: String::new(),
        revision: String::new(),
        workspace_member: false,
        source: None,
        workspace: None,
        session: None,
        progress_ts: None,
        replacement_for: None,
        result: None,
        submitted_at: None,
        context: vec![],
        context_cursor: None,
        context_omitted: 0,
        acknowledged: false,
        status_at: None,
        succeeded: false,
        asked: None,
        customize: false,
    })
}
/// A plain reply in a Slack thread, without a mention. In channels a mention
/// arrives as its own `app_mention` event and in direct messages [`event`]
/// already takes it, so only unmentioned replies come through here. A reply
/// that mentions someone else is for them, not Zuse.
pub(super) fn followup(body: &Value, bot: &str) -> Option<Event> {
    let ev = &body["event"];
    if ev["type"] != "message"
        || !matches!(
            ev["channel_type"].as_str(),
            Some("channel" | "group" | "im")
        )
        || ev["subtype"]
            .as_str()
            .is_some_and(|v| v != "file_share" && v != "thread_broadcast")
        || ev["text"]
            .as_str()
            .is_some_and(|text| text.contains(&format!("<@{bot}>")))
        // A reply to someone else is between people, not a request.
        || ev["text"]
            .as_str()
            .is_some_and(|text| super::mentions::addressed_to_others(text, bot))
    {
        return None;
    }
    let mut mention = body.clone();
    mention["event"]["type"] = json!("app_mention");
    if let Some(event) = mention["event"].as_object_mut() {
        event.remove("subtype");
    }
    event(&mention, bot).filter(|event| event.thread != event.ts)
}
pub(super) async fn events(
    State(s): State<Slack>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<Value>, ApiError> {
    verify(&s.config.signing_secret, &headers, &body, now() / 1000)?;
    let value: Value = serde_json::from_slice(&body).map_err(|_| invalid())?;
    if value["type"] == "url_verification" {
        return Ok(Json(
            json!({"challenge":value["challenge"].as_str().ok_or_else(invalid)?}),
        ));
    }
    // A Slack app has one event URL. Preserve legacy automation admission when
    // that app moves here; its durable inbox deduplicates Slack retries.
    if let Some(runtime) = &s.app.runtime {
        if runtime
            .automations
            .as_ref()
            .and_then(|settings| settings.slack_signing_secret.as_ref())
            .is_some_and(|secret| secret.as_str() == s.config.signing_secret)
        {
            // Automations are a side consumer of this event URL. Their failure
            // (for example an old installation record that no longer opens)
            // must never refuse the event: that would drop every mention and
            // reply for the workspace while Slack gives up retrying.
            if let Err(error) = runtime
                .automation_slack_ingress(
                    headers
                        .get("x-slack-request-timestamp")
                        .and_then(|v| v.to_str().ok())
                        .ok_or_else(invalid)?,
                    headers
                        .get("x-slack-signature")
                        .and_then(|v| v.to_str().ok())
                        .ok_or_else(invalid)?,
                    &body,
                    now(),
                )
                .await
            {
                tracing::warn!(
                    team = value["team_id"].as_str().unwrap_or(""),
                    code = error.code,
                    "Slack automation intake failed; the event still reaches Zuse"
                );
            }
        }
    }
    if value["event"]["type"] == "app_uninstalled" {
        if let Some(team) = value["team_id"].as_str() {
            let mut tx = s.pool.begin().await?;
            sqlx::query("DELETE FROM zuse_rust_slack_members WHERE team_id=$1")
                .bind(team)
                .execute(&mut *tx)
                .await?;
            sqlx::query("DELETE FROM zuse_rust_slack_installs WHERE team_id=$1")
                .bind(team)
                .execute(&mut *tx)
                .await?;
            tx.commit().await?;
        }
        return Ok(Json(json!({})));
    }
    let installation: Option<(String, String)> = sqlx::query_as(
        "SELECT generation,bot_user_id FROM zuse_rust_slack_installs WHERE team_id=$1",
    )
    .bind(value["team_id"].as_str().unwrap_or(""))
    .fetch_optional(&s.pool)
    .await?;
    let Some((generation, bot)) = installation else {
        return Ok(Json(json!({})));
    };
    s.note_answer(&value, &bot).await?;
    // Replies in a linked chat's thread go to that chat, not a new Slack task.
    let intern_event = s.intern_event(&value, &bot).await?;
    if intern_event.is_none() && s.intercept_linked_reply(&value, &bot).await? {
        return Ok(Json(json!({})));
    }
    let event = match intern_event.or_else(|| event(&value, &bot)) {
        Some(event) => Some(event),
        None => s.task_followup(&value, &bot).await?,
    };
    if let Some(mut event) = event {
        event.generation = generation;
        event.revision = sqlx::query_scalar(
            "SELECT revision FROM zuse_rust_slack_members WHERE team_id=$1 AND user_id=$2",
        )
        .bind(&event.team)
        .bind(&event.user)
        .fetch_optional(&s.pool)
        .await?
        .unwrap_or_default();
        let payload = s.seal(&job_context(&event.team, &event.id), &event)?;
        sqlx::query("INSERT INTO zuse_rust_slack_jobs(team_id,event_id,payload,next_at,created_at,channel_id,message_ts,thread_ts) VALUES($1,$2,$3,$4,$4,$5,$6,$7) ON CONFLICT DO NOTHING").bind(&event.team).bind(&event.id).bind(payload).bind(now()).bind(&event.channel).bind(&event.ts).bind(&event.thread).execute(&s.pool).await?;
    }
    Ok(Json(json!({})))
}

impl Slack {
    /// Replies in a Slack task's thread from the person who started it
    /// continue that task without mentioning Zuse again. Anyone else still
    /// mentions Zuse, so side conversations in the thread stay private.
    async fn task_followup(&self, body: &Value, bot: &str) -> Result<Option<Event>, ApiError> {
        let Some(event) = followup(body, bot) else {
            return Ok(None);
        };
        // Whose account the task runs on, when this is a task's thread.
        let thread: Option<(Option<String>, bool)> = sqlx::query_as("SELECT (SELECT m.user_id FROM zuse_rust_slack_members m WHERE m.team_id=t.team_id AND m.account_id=t.account_id AND m.actor_id=t.actor_id LIMIT 1),t.workspace_id IS NOT NULL FROM zuse_rust_slack_threads t WHERE t.team_id=$1 AND t.channel_id=$2 AND t.thread_ts=$3 AND t.zapper_id IS NULL")
            .bind(&event.team).bind(&event.channel).bind(&event.thread)
            .fetch_optional(&self.pool).await?;
        // Nobody's anymore once that member left.
        let Some((Some(owner), launched)) = thread else {
            return Ok(None);
        };
        // A teammate's task runs on somebody else's account, so the request
        // that launched it says who started it.
        let starter = self
            .thread_starter(&event, launched)
            .await?
            .unwrap_or(owner);
        Ok((starter == event.user).then_some(event))
    }
    /// Who sent the request that launched this thread's chat; before one
    /// did, who sent its first. `None` once that request is forgotten: a later
    /// one says nothing about who started the thread.
    async fn thread_starter(
        &self,
        event: &Event,
        launched: bool,
    ) -> Result<Option<String>, ApiError> {
        let sent: Vec<(String, String)> = sqlx::query_as("SELECT event_id,payload FROM zuse_rust_slack_jobs WHERE team_id=$1 AND channel_id=$2 AND thread_ts=$3 ORDER BY sequence LIMIT 20")
            .bind(&event.team).bind(&event.channel).bind(&event.thread)
            .fetch_all(&self.pool).await?;
        let mut sent = sent.into_iter().filter_map(|(id, payload)| {
            self.open::<Event>(&job_context(&event.team, &id), &payload)
                .ok()
        });
        let starter = sent.find(|request| !launched || request.result_command.is_some());
        Ok(starter.map(|request| request.user))
    }
}

#[derive(Serialize, Deserialize)]
struct Pending {
    member: Member,
}
/// How long a finished Slack sign-in waits for confirmation in Zuse.
const PENDING_TTL_MS: i64 = 30 * 60 * 1000;
#[derive(Deserialize)]
pub(super) struct OAuthQuery {
    /// Missing when Slack's own app page reinstalled the app.
    #[serde(default)]
    state: Option<String>,
    code: Option<String>,
}
#[derive(Deserialize)]
pub(super) struct StartQuery {
    state: String,
}
fn cookie(value: &str) -> Result<HeaderValue, ApiError> {
    HeaderValue::from_str(&format!(
        "zuse_slack={value}; Path=/slack/oauth; HttpOnly; Secure; SameSite=Lax; Max-Age=600"
    ))
    .map_err(|_| invalid())
}
pub(super) fn public_base(s: &Slack) -> String {
    s.config.public_base().into()
}

pub(super) async fn connections(
    State(s): State<Slack>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let access = s.access(&headers).await?;
    let rows:Vec<(String,String,String,Value,Option<String>)>=sqlx::query_as("SELECT m.team_id,i.team_name,m.user_id,m.settings,i.granted_scopes FROM zuse_rust_slack_members m JOIN zuse_rust_slack_installs i USING(team_id) WHERE m.account_id=$1 AND m.actor_id=$2 ORDER BY i.team_name").bind(&access.owner_id).bind(&access.actor.account_id).fetch_all(&s.pool).await?;
    let connections=rows.into_iter().map(|(team,name,user,settings,granted)|{
        let missing = missing_scopes(granted.as_deref());
        json!({"teamId":team,"teamName":name,"slackUserId":user,"projectId":settings["projectId"],"agent":settings["agent"],"model":settings["model"],"needsReconnect":!missing.is_empty(),"missingScopes":missing})
    }).collect::<Vec<_>>();
    // Sign-ins finished in a browser, waiting for this account to confirm them.
    let pending_rows:Vec<(String,String,String,String,Option<String>)>=sqlx::query_as("SELECT p.pending_id,p.team_id,i.team_name,p.user_id,p.user_name FROM zuse_rust_slack_pending p JOIN zuse_rust_slack_installs i USING(team_id) WHERE p.account_id=$1 AND p.actor_id=$2 AND p.expires_at>$3 ORDER BY p.expires_at DESC").bind(&access.owner_id).bind(&access.actor.account_id).bind(now()).fetch_all(&s.pool).await?;
    let pending=pending_rows.into_iter().map(|(id,team,name,user,user_name)|json!({"pendingId":id,"teamId":team,"teamName":name,"slackUserId":user,"slackUserName":user_name})).collect::<Vec<_>>();
    let mut workspaces = vec![json!({"id":"personal","name":"Personal"})];
    for member in crate::access::runnable_organizations(
        s.app.identity.as_ref(),
        s.app.organizations_enabled,
        &access.actor.account_id,
    )
    .await?
    {
        let id = member.organization_id;
        // A display-name lookup failure must not hide every other
        // workspace and connection; show the organization ID instead.
        let name = s
            .app
            .identity
            .organization_name(&id)
            .await
            .unwrap_or_else(|_| id.clone());
        workspaces.push(json!({"id":format!("organization:{id}"),"name":name}))
    }
    let workspace_id = match &access.scope {
        crate::access::Scope::Personal => "personal".to_owned(),
        crate::access::Scope::Organization { organization_id } => {
            format!("organization:{organization_id}")
        }
    };
    Ok(Json(
        json!({"workspaceId":workspace_id,"executionAvailable":true,"workspaces":workspaces,"connections":connections,"pending":pending,"projects":s.app.store.launch_projects(&access.owner_id).await?,"catalog":s.launch_catalog(&access).await?}),
    ))
}
pub(super) async fn connect(
    State(s): State<Slack>,
    headers: HeaderMap,
    Json(settings): Json<ConnectRequest>,
) -> Result<Json<Value>, ApiError> {
    let access = s.access(&headers).await?;
    if let Some(workspace) = &settings.workspace_id {
        let expected = match &access.scope {
            crate::access::Scope::Personal => "personal".to_owned(),
            crate::access::Scope::Organization { organization_id } => {
                format!("organization:{organization_id}")
            }
        };
        if *workspace != expected {
            return Err(ApiError::forbidden("slack_workspace_mismatch"));
        }
    }
    if access.membership.is_some() && access.require_workspace_administration().is_err() {
        let installed: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM zuse_rust_slack_installs WHERE scope_owner=$1)",
        )
        .bind(&access.owner_id)
        .fetch_one(&s.pool)
        .await?;
        if !installed {
            return Err(ApiError::forbidden("workspace_admin_required"));
        }
    }
    s.check_settings(
        &access,
        &settings.project_id,
        &settings.agent,
        &settings.model,
    )
    .await?;
    let organization_id = match access.scope {
        crate::access::Scope::Personal => None,
        crate::access::Scope::Organization { organization_id } => Some(organization_id),
    };
    let state = nonce();
    let payload = s.seal(
        &format!("slack-oauth:{}", hash(&state)),
        &Pending {
            member: Member {
                account_id: access.owner_id,
                actor_id: access.actor.account_id,
                organization_id,
                settings,
                revision: nonce(),
            },
        },
    )?;
    sqlx::query("INSERT INTO zuse_rust_slack_oauth(state_hash,browser_hash,payload,expires_at) VALUES($1,'',$2,$3)").bind(hash(&state)).bind(payload).bind(now()+600_000).execute(&s.pool).await?;
    Ok(Json(
        json!({"url":format!("{}/slack/oauth/start?state={state}",public_base(&s))}),
    ))
}
pub(super) async fn start(
    State(s): State<Slack>,
    Query(q): Query<StartQuery>,
) -> Result<Response, ApiError> {
    let browser = nonce();
    let updated=sqlx::query("UPDATE zuse_rust_slack_oauth SET browser_hash=$2 WHERE state_hash=$1 AND browser_hash='' AND expires_at>$3").bind(hash(&q.state)).bind(hash(&browser)).bind(now()).execute(&s.pool).await?.rows_affected();
    if updated != 1 {
        return Err(ApiError::unauthorized("slack_oauth_expired"));
    }
    let payload: String =
        sqlx::query_scalar("SELECT payload FROM zuse_rust_slack_oauth WHERE state_hash=$1")
            .bind(hash(&q.state))
            .fetch_one(&s.pool)
            .await?;
    let pending: Pending = s.open(&format!("slack-oauth:{}", hash(&q.state)), &payload)?;
    let workspace = pending
        .member
        .organization_id
        .as_deref()
        .unwrap_or("Personal");
    let html = zuse_browser_page::card(&zuse_browser_page::Card {
        facts: vec![
            ("Zuse account", pending.member.actor_id.clone()),
            ("Workspace", workspace.to_owned()),
            ("Repository", pending.member.settings.project_id.clone()),
        ],
        actions: vec![zuse_browser_page::Action::Form {
            label: "Choose Slack workspace",
            action: "/slack/oauth/authorize",
            fields: vec![("state", q.state.clone())],
            pending: "Opening Slack…",
        }],
        hint: Some("Close this page to cancel."),
        ..zuse_browser_page::Card::notice(
            "Slack",
            "Connect",
            zuse_browser_page::Tone::Waiting,
            "Connect Slack to Zuse",
            "Tasks from your Slack member will use this account’s repository access and cloud usage.",
        )
    });
    let mut response = Html(html).into_response();
    response
        .headers_mut()
        .insert(header::SET_COOKIE, cookie(&browser)?);
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    // no-referrer makes browsers send `Origin: null` on this page's form POST,
    // which the authorize origin check rejects. strict-origin still keeps the
    // OAuth state out of referrers.
    response
        .headers_mut()
        .insert("referrer-policy", HeaderValue::from_static("strict-origin"));
    // The form's POST redirects to Slack's authorize page.
    response.headers_mut().insert(
        "content-security-policy",
        HeaderValue::from_str(&zuse_browser_page::content_security_policy_redirecting_to(
            "https://slack.com",
        ))
        .map_err(|_| invalid())?,
    );
    Ok(response)
}
#[derive(Deserialize)]
pub(super) struct Authorize {
    state: String,
}
pub(super) async fn authorize(
    State(s): State<Slack>,
    headers: HeaderMap,
    Form(q): Form<Authorize>,
) -> Result<Response, ApiError> {
    if headers.get(header::ORIGIN).and_then(|v| v.to_str().ok()) != Some(public_base(&s).as_str()) {
        return Err(ApiError::forbidden("slack_oauth_origin_mismatch"));
    }
    let browser = headers
        .get(header::COOKIE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| {
            v.split(';')
                .find_map(|v| v.trim().strip_prefix("zuse_slack="))
        })
        .ok_or_else(|| ApiError::unauthorized("slack_oauth_browser_mismatch"))?;
    let updated=sqlx::query("UPDATE zuse_rust_slack_oauth SET authorized=true WHERE state_hash=$1 AND browser_hash=$2 AND authorized=false AND expires_at>$3").bind(hash(&q.state)).bind(hash(browser)).bind(now()).execute(&s.pool).await?.rows_affected();
    if updated != 1 {
        return Err(ApiError::unauthorized("slack_oauth_expired"));
    }
    let mut url =
        reqwest::Url::parse("https://slack.com/oauth/v2/authorize").map_err(|_| invalid())?;
    url.query_pairs_mut()
        .append_pair("client_id", &s.config.client_id)
        .append_pair("redirect_uri", &s.config.redirect_uri)
        .append_pair("state", &q.state)
        .append_pair("scope", &BOT_SCOPES.join(","));
    Ok(Redirect::to(url.as_str()).into_response())
}
pub(super) async fn callback(
    State(s): State<Slack>,
    headers: HeaderMap,
    Query(q): Query<OAuthQuery>,
) -> Result<Response, ApiError> {
    // Slack's own "Reinstall to Workspace" lands here without a sign-in
    // Zuse started; nothing can be linked to an account from it.
    let Some(state) = q.state.filter(|v| !v.is_empty()) else {
        return Ok(finish_in_zuse(axum::http::StatusCode::OK));
    };
    let Some(browser) = headers
        .get(header::COOKIE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| {
            v.split(';')
                .find_map(|v| v.trim().strip_prefix("zuse_slack="))
        })
    else {
        return Ok(finish_in_zuse(axum::http::StatusCode::UNAUTHORIZED));
    };
    let payload:Option<String>=sqlx::query_scalar("DELETE FROM zuse_rust_slack_oauth WHERE state_hash=$1 AND browser_hash=$2 AND authorized=true AND expires_at>$3 RETURNING payload").bind(hash(&state)).bind(hash(browser)).bind(now()).fetch_optional(&s.pool).await?;
    let Some(payload) = payload else {
        return Ok(finish_in_zuse(axum::http::StatusCode::UNAUTHORIZED));
    };
    let pending: Pending = s.open(&format!("slack-oauth:{}", hash(&state)), &payload)?;
    let access = s.member_access(&pending.member).await?;
    let code = q
        .code
        .ok_or_else(|| ApiError::bad_request("slack_oauth_cancelled"))?;
    let response = s
        .http
        .post(format!("{}/oauth.v2.access", s.api_origin))
        .form(&[
            ("client_id", s.config.client_id.as_str()),
            ("client_secret", s.config.client_secret.as_str()),
            ("code", code.as_str()),
            ("redirect_uri", s.config.redirect_uri.as_str()),
        ])
        .send()
        .await
        .map_err(|_| unavailable())?;
    if !response.status().is_success() {
        return Err(unavailable());
    }
    let value: Value = serde_json::from_slice(&crate::auth::bounded_body(response).await?)
        .map_err(|_| unavailable())?;
    if value["ok"] != true {
        return Err(unavailable());
    }
    let field = |v: &Value| {
        v.as_str()
            .filter(|v| !v.is_empty() && v.len() < 4096)
            .map(str::to_owned)
            .ok_or_else(unavailable)
    };
    let team = field(&value["team"]["id"])?;
    let team_name = field(&value["team"]["name"])?;
    let user = field(&value["authed_user"]["id"])?;
    let bot = field(&value["bot_user_id"])?;
    let token = field(&value["access_token"])?;
    // Slack returns the install's bot scopes, comma-separated.
    let granted = value["scope"]
        .as_str()
        .filter(|v| v.len() < 4096)
        .map(str::to_owned);
    let credentials = s.seal(
        &format!("slack-install:{team}"),
        &json!({"token":token,"installer":user}),
    )?;
    let mut tx = s.pool.begin().await?;
    // Serialize first installation and reconnects, including competing tenants.
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,0))")
        .bind(format!("slack-install:{team}"))
        .execute(&mut *tx)
        .await?;
    let owner: Option<Option<String>> = sqlx::query_scalar(
        "SELECT scope_owner FROM zuse_rust_slack_installs WHERE team_id=$1 FOR UPDATE",
    )
    .bind(&team)
    .fetch_optional(&mut *tx)
    .await?;
    let install = installation_access(&access, owner.as_ref().and_then(|v| v.as_deref()))?;
    if owner.is_none() || install {
        sqlx::query("INSERT INTO zuse_rust_slack_installs(team_id,team_name,bot_user_id,credentials,generation,scope_owner,granted_scopes) VALUES($1,$2,$3,$4,$5,$6,$7) ON CONFLICT(team_id) DO UPDATE SET team_name=EXCLUDED.team_name,bot_user_id=EXCLUDED.bot_user_id,credentials=EXCLUDED.credentials,scope_owner=EXCLUDED.scope_owner,granted_scopes=EXCLUDED.granted_scopes,generation=CASE WHEN zuse_rust_slack_installs.bot_user_id=EXCLUDED.bot_user_id THEN zuse_rust_slack_installs.generation ELSE EXCLUDED.generation END").bind(&team).bind(team_name).bind(bot).bind(credentials).bind(nonce()).bind(&access.owner_id).bind(granted).execute(&mut *tx).await?;
    } else {
        // A member reconnecting the tenant's install keeps its credentials,
        // but the bot's scopes Slack reports are the install's own.
        sqlx::query("UPDATE zuse_rust_slack_installs SET granted_scopes=$2 WHERE team_id=$1 AND bot_user_id=$3")
            .bind(&team).bind(granted).bind(bot).execute(&mut *tx).await?;
    }
    // Reconnect: this Slack user is already linked to the Zuse account that
    // started the sign-in, so there is nobody new to confirm. The fresh
    // install above is the whole change; the link keeps its settings.
    let linked: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM zuse_rust_slack_members WHERE team_id=$1 AND user_id=$2 AND account_id=$3 AND actor_id=$4)")
        .bind(&team).bind(&user).bind(&pending.member.account_id).bind(&pending.member.actor_id)
        .fetch_one(&mut *tx).await?;
    if linked {
        sqlx::query("DELETE FROM zuse_rust_slack_pending WHERE team_id=$1 AND user_id=$2 AND account_id=$3 AND actor_id=$4")
            .bind(&team).bind(&user).bind(&pending.member.account_id).bind(&pending.member.actor_id)
            .execute(&mut *tx).await?;
        tx.commit().await?;
        return Ok(browser_page(
            zuse_browser_page::Card {
                hint: Some("You can close this tab."),
                ..zuse_browser_page::Card::notice(
                    "Slack",
                    "Reconnected",
                    zuse_browser_page::Tone::Success,
                    "Slack reconnected",
                    "Zuse has Slack's latest permissions. Your repository, agent and model stay the same.",
                )
            },
            axum::http::StatusCode::OK,
            true,
        ));
    }
    // The browser that finished Slack sign-in is not proof of who asked for it:
    // a leaked start link could be completed by someone else. Hold the link
    // until the Zuse account that started it confirms this Slack user and
    // workspace from inside Zuse. Existing links stay untouched until then.
    let user_name = s
        .api(&token, "users.info", json!({"user":user}))
        .await
        .ok()
        .and_then(|v| {
            v["user"]["profile"]["display_name"]
                .as_str()
                .filter(|v| !v.is_empty())
                .or(v["user"]["real_name"].as_str())
                .map(str::to_owned)
        });
    let member = pending.member;
    // A newer sign-in for the same Slack user replaces an unconfirmed one.
    sqlx::query("DELETE FROM zuse_rust_slack_pending WHERE team_id=$1 AND user_id=$2 AND account_id=$3 AND actor_id=$4")
        .bind(&team).bind(&user).bind(&member.account_id).bind(&member.actor_id)
        .execute(&mut *tx).await?;
    let pending_id = nonce();
    sqlx::query("INSERT INTO zuse_rust_slack_pending(pending_id,team_id,user_id,user_name,account_id,actor_id,payload,expires_at) VALUES($1,$2,$3,$4,$5,$6,$7,$8)")
        .bind(&pending_id).bind(&team).bind(&user).bind(user_name)
        .bind(&member.account_id).bind(&member.actor_id)
        .bind(s.seal(&format!("slack-pending:{pending_id}"), &member)?)
        .bind(now() + PENDING_TTL_MS)
        .execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(browser_page(
        zuse_browser_page::Card {
            hint: Some("Nothing runs from Slack until you confirm. You can close this tab."),
            ..zuse_browser_page::Card::notice(
                "Slack",
                "Confirm in Zuse",
                zuse_browser_page::Tone::Waiting,
                "One more step",
                "Return to Zuse and open Settings → Cloud. Confirm this Slack user and workspace there to finish connecting.",
            )
        },
        axum::http::StatusCode::OK,
        true,
    ))
}
/// Slack sent the browser back without a sign-in this browser started here,
/// such as a reinstall from Slack's app page. Point at the in-app flow.
fn finish_in_zuse(status: axum::http::StatusCode) -> Response {
    browser_page(
        zuse_browser_page::Card {
            hint: Some("You can close this tab."),
            ..zuse_browser_page::Card::notice(
                "Slack",
                "Finish in Zuse",
                zuse_browser_page::Tone::Waiting,
                "Finish in Zuse",
                "Open Settings → Cloud → Slack in Zuse and click Reconnect to update Slack's permissions.",
            )
        },
        status,
        false,
    )
}
/// A no-store browser page for the end of Slack sign-in. A finished sign-in
/// also clears its cookie.
fn browser_page(
    card: zuse_browser_page::Card<'_>,
    status: axum::http::StatusCode,
    clear_cookie: bool,
) -> Response {
    let mut response = (status, Html(zuse_browser_page::card(&card))).into_response();
    response.headers_mut().insert(
        "content-security-policy",
        HeaderValue::from_static(zuse_browser_page::content_security_policy()),
    );
    if let Some(cookie) = clear_cookie.then(|| cookie("").ok()).flatten() {
        response.headers_mut().insert(header::SET_COOKIE, cookie);
    }
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
        .headers_mut()
        .insert("referrer-policy", HeaderValue::from_static("no-referrer"));
    response
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Confirm {
    pending_id: String,
    accept: bool,
}
/// Accept or decline a finished Slack sign-in. Only the Zuse account and actor
/// that started it can act on it, and access is rechecked before linking.
pub(super) async fn confirm(
    State(s): State<Slack>,
    headers: HeaderMap,
    Json(q): Json<Confirm>,
) -> Result<Json<Value>, ApiError> {
    let access = s.access(&headers).await?;
    let mut tx = s.pool.begin().await?;
    let row:Option<(String,String,String)>=sqlx::query_as("DELETE FROM zuse_rust_slack_pending WHERE pending_id=$1 AND account_id=$2 AND actor_id=$3 AND expires_at>$4 RETURNING team_id,user_id,payload").bind(&q.pending_id).bind(&access.owner_id).bind(&access.actor.account_id).bind(now()).fetch_optional(&mut *tx).await?;
    let (team, user, payload) =
        row.ok_or_else(|| ApiError::not_found("slack_confirmation_expired"))?;
    if !q.accept {
        tx.commit().await?;
        return Ok(Json(json!({"confirmed":false})));
    }
    let member: Member = s.open(&format!("slack-pending:{}", q.pending_id), &payload)?;
    s.member_access(&member).await?;
    let owner: Option<String> = sqlx::query_scalar(
        "SELECT scope_owner FROM zuse_rust_slack_installs WHERE team_id=$1 FOR UPDATE",
    )
    .bind(&team)
    .fetch_one(&mut *tx)
    .await?;
    if owner.as_deref() != Some(member.account_id.as_str()) {
        return Err(ApiError::conflict("slack_team_bound_to_another_workspace"));
    }
    sqlx::query("INSERT INTO zuse_rust_slack_members(team_id,user_id,account_id,actor_id,organization_id,settings,revision) VALUES($1,$2,$3,$4,$5,$6,$7) ON CONFLICT(team_id,user_id) DO UPDATE SET account_id=EXCLUDED.account_id,actor_id=EXCLUDED.actor_id,organization_id=EXCLUDED.organization_id,settings=EXCLUDED.settings,revision=EXCLUDED.revision").bind(&team).bind(&user).bind(member.account_id).bind(member.actor_id).bind(member.organization_id).bind(serde_json::to_value(member.settings).map_err(|_|invalid())?).bind(member.revision).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(Json(json!({"confirmed":true})))
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Disconnect {
    team_id: String,
    slack_user_id: String,
}
pub(super) async fn disconnect(
    State(s): State<Slack>,
    headers: HeaderMap,
    Json(q): Json<Disconnect>,
) -> Result<Json<Value>, ApiError> {
    let access = s.access(&headers).await?;
    sqlx::query("DELETE FROM zuse_rust_slack_members WHERE team_id=$1 AND user_id=$2 AND account_id=$3 AND actor_id=$4").bind(q.team_id).bind(q.slack_user_id).bind(access.owner_id).bind(access.actor.account_id).execute(&s.pool).await?;
    Ok(Json(json!({"disconnected":true})))
}

/// Change the repository, agent and model this member's Slack links start
/// new threads with. Threads already started keep theirs.
pub(super) async fn update(
    State(s): State<Slack>,
    headers: HeaderMap,
    Json(q): Json<zuse_protocol::slack::UpdateRequest>,
) -> Result<Json<Value>, ApiError> {
    let access = s.access(&headers).await?;
    if let Some(workspace) = &q.workspace_id
        && *workspace != workspace_scope(&access)
    {
        return Err(ApiError::forbidden("slack_workspace_mismatch"));
    }
    s.check_settings(&access, &q.project_id, &q.agent, &q.model)
        .await?;
    let settings = serde_json::to_value(ConnectRequest {
        workspace_id: None,
        project_id: q.project_id,
        agent: q.agent,
        model: q.model,
    })
    .map_err(|_| invalid())?;
    let updated = sqlx::query(
        "UPDATE zuse_rust_slack_members SET settings=$3 WHERE account_id=$1 AND actor_id=$2",
    )
    .bind(&access.owner_id)
    .bind(&access.actor.account_id)
    .bind(settings)
    .execute(&s.pool)
    .await?
    .rows_affected();
    Ok(Json(json!({"updated":updated})))
}
fn workspace_scope(access: &Access) -> String {
    match &access.scope {
        crate::access::Scope::Personal => "personal".to_owned(),
        crate::access::Scope::Organization { organization_id } => {
            format!("organization:{organization_id}")
        }
    }
}

/// Members may link an existing installation; only administrators install it.
pub(super) fn installation_access(access: &Access, owner: Option<&str>) -> Result<bool, ApiError> {
    if owner.is_some_and(|owner| owner != access.owner_id) {
        return Err(ApiError::conflict("slack_team_bound_to_another_workspace"));
    }
    let admin = access.membership.is_none() || access.require_workspace_administration().is_ok();
    if owner.is_none() && !admin {
        return Err(ApiError::forbidden("workspace_admin_required"));
    }
    Ok(admin)
}
