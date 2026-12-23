//! Project automation receipts feed the existing runtime, billing and command admission.
use super::*;
use crate::runtime::automations::workspace::{self, Cron};
use hmac::{Hmac, Mac};
use sha2::Sha256;
use zuse_protocol::workspace_automation::{
    AutomationDefinition as Definition, AutomationTrigger as Trigger,
};
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Save {
    expected_revision: i64,
    definition: Option<Definition>,
    #[serde(default)]
    disable: bool,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Fire {
    event_id: String,
    #[serde(default)]
    payload: Value,
}
fn worker_enabled(state: &AppState) -> bool {
    workspace::enabled()
        && state
            .runtime
            .as_ref()
            .is_some_and(|runtime| runtime.automations_enabled())
}
fn require_worker(enabled: bool) -> Result<(), ApiError> {
    if enabled {
        Ok(())
    } else {
        Err(ApiError::unavailable("automation_worker_disabled"))
    }
}
fn now() -> i64 {
    chrono::Utc::now().timestamp_millis()
}
fn org(a: &Access) -> Result<&str, ApiError> {
    match &a.scope {
        access::Scope::Organization { organization_id } => Ok(organization_id),
        _ => Err(ApiError::bad_request("workspace_scope_required")),
    }
}
fn key(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 200
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b'.' | b':'))
}
fn pool(s: &AppState) -> Result<&sqlx::PgPool, ApiError> {
    s.store
        .workspace_writer
        .as_ref()
        .ok_or_else(|| ApiError::unavailable("automation_writes_disabled"))
}
pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/v1/workspace/automations", get(list))
        .route("/v1/workspace/automations/{id}", post(save))
        .route("/v1/workspace/automations/{id}/events", post(fire))
        .route("/v1/workspace/automations/{id}/runs", get(runs))
        .route("/v1/workspace-intake/{provider}", post(intake))
        .layer(DefaultBodyLimit::max(256 * 1024))
}
async fn list(State(s): State<AppState>, headers: HeaderMap) -> Result<Json<Value>, ApiError> {
    let a = s.access(&headers, AccessKind::Content).await?;
    let membership = a
        .personal_membership()?
        .ok_or_else(|| ApiError::bad_request("workspace_scope_required"))?;
    let admin = a.workspace_role().is_some_and(|role| role.can_manage());
    let rows: Vec<Value> = sqlx::query_scalar(
        "SELECT jsonb_build_object('automationId',a.automation_id,'revision',a.revision,
            'definition',CASE WHEN a.actor_user_id=$2 AND a.creator_membership_id=$3 THEN a.definition END,
            'canEdit',a.actor_user_id=$2 AND a.creator_membership_id=$3,
            'canDisable',$4 AND a.enabled,'enabled',a.enabled,'nextDueAt',r.next_run_at)
         FROM zuse_workspace_automations a LEFT JOIN zuse_rust_automation_registrations r
           ON r.workspace_id=$5 AND r.automation_id=a.automation_id
         WHERE a.organization_id=$1 AND ($4 OR (a.actor_user_id=$2 AND a.creator_membership_id=$3))
         ORDER BY a.automation_id",
    )
    .bind(org(&a)?).bind(&a.actor.account_id).bind(membership).bind(admin).bind(&a.owner_id)
    .fetch_all(pool(&s)?).await?;
    Ok(Json(
        json!({"automations":rows,"workerEnabled":worker_enabled(&s)}),
    ))
}
async fn save(
    State(s): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(body): Json<Save>,
) -> Result<Json<Value>, ApiError> {
    let a = s.access(&headers, AccessKind::Content).await?;
    let organization = org(&a)?;
    if !key(&id) || body.expected_revision < 0 {
        return Err(ApiError::bad_request("invalid_automation"));
    }
    let at = now();
    if !body.disable {
        crate::billing::workspace_plan::require_plan(
            &mut *pool(&s)?.acquire().await?,
            &a.owner_id,
            at,
        )
        .await?;
    }
    if body.disable {
        a.require_workspace_administration()?;
        let mut tx = pool(&s)?.begin().await?;
        let revision: i64 = sqlx::query_scalar(
            "UPDATE zuse_workspace_automations SET enabled=false,revision=revision+1,updated_at=$4
             WHERE organization_id=$1 AND automation_id=$2 AND revision=$3 RETURNING revision",
        )
        .bind(organization)
        .bind(&id)
        .bind(body.expected_revision)
        .bind(at)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| ApiError::conflict("automation_revision_or_actor_changed"))?;
        workspace::register(&mut tx, &a.owner_id, &id, revision, false, None, at).await?;
        tx.commit().await?;
        return Ok(Json(json!({"automationId":id,"revision":revision})));
    }
    let mut d = body
        .definition
        .ok_or_else(|| ApiError::bad_request("invalid_automation"))?;
    if d.name.trim().is_empty() || d.name.len() > 128 {
        return Err(ApiError::bad_request("invalid_automation"));
    }
    if d.enabled {
        require_worker(worker_enabled(&s))?;
    }
    d.task.idempotency_key = "automation-validation".into();
    if d.task.fork_source.is_some() || !d.task.attachments.is_empty() {
        return Err(ApiError::bad_request(
            "automation_template_assets_not_supported",
        ));
    }
    let exists:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM api_cloud_projects WHERE project_id=$1 AND account_id=$2 AND state<>'deleted')").bind(&d.task.project_id).bind(&a.owner_id).fetch_one(pool(&s)?).await?;
    if !exists {
        return Err(ApiError::forbidden("automation_project_not_owned"));
    }
    let actor = a.actor.account_id.clone();
    let member = s.identity.membership(&actor, organization).await?;
    eligible(&member, organization, &actor, None)?;
    let due = match &d.trigger {
        Trigger::Cron { expression } => Some(Cron::parse(expression)?.next(now())?),
        Trigger::Slack { .. } => return Err(ApiError::bad_request("workspace_slack_unavailable")),
        Trigger::Linear {
            organization: external,
            team,
        } => {
            binding("linear", external, organization)?;
            if !key(team) {
                return Err(ApiError::bad_request("invalid_intake_team"));
            }
            None
        }
        Trigger::Event { name } => {
            if !key(name) {
                return Err(ApiError::bad_request("invalid_automation_event"));
            }
            None
        }
        _ => None,
    };
    let creator_name = if let Some(directory) = &s.store.workspace_directory {
        super::chat_sharing::cached_profiles(directory, [actor.clone()])
            .await
            .get(&actor)
            .map(|profile| profile.name().to_owned())
    } else {
        None
    };
    let creator_name = creator_name.unwrap_or_else(|| "Workspace member".into());
    let mut tx = pool(&s)?.begin().await?;
    let changed=sqlx::query("INSERT INTO zuse_workspace_automations(automation_id,organization_id,project_id,actor_user_id,creator_membership_id,creator_name,revision,enabled,definition,created_at,updated_at) SELECT $1,$2,$3,$4,$5,$10,1,$6,$7,$8,$8 WHERE $9=0 OR EXISTS(SELECT 1 FROM zuse_workspace_automations WHERE automation_id=$1) ON CONFLICT(automation_id) DO UPDATE SET revision=zuse_workspace_automations.revision+1,enabled=EXCLUDED.enabled,creator_name=EXCLUDED.creator_name,definition=EXCLUDED.definition,updated_at=EXCLUDED.updated_at WHERE zuse_workspace_automations.organization_id=$2 AND zuse_workspace_automations.revision=$9 AND zuse_workspace_automations.project_id=$3 AND zuse_workspace_automations.actor_user_id=$4 AND zuse_workspace_automations.creator_membership_id=$5")
 .bind(&id).bind(organization).bind(&d.task.project_id).bind(&actor).bind(&member.id).bind(d.enabled).bind(serde_json::to_value(&d).unwrap()).bind(at).bind(body.expected_revision).bind(creator_name).execute(&mut *tx).await?.rows_affected();
    if changed != 1 {
        return Err(ApiError::conflict("automation_revision_or_actor_changed"));
    }
    workspace::register(
        &mut tx,
        &a.owner_id,
        &id,
        body.expected_revision + 1,
        d.enabled,
        due,
        at,
    )
    .await?;
    let event = Event::new("settings.automation.save")
        .target(&id)
        .named(&d.name)
        .detail(json!({"enabled": d.enabled}));
    audit::record_on(&mut tx, &a, event).await?;
    tx.commit().await?;
    Ok(Json(
        json!({"automationId":id,"revision":body.expected_revision+1}),
    ))
}
fn eligible(
    m: &crate::auth::Membership,
    org: &str,
    user: &str,
    pinned: Option<&str>,
) -> Result<(), ApiError> {
    if m.organization_id != org
        || m.user_id != user
        || m.status != "active"
        || pinned.is_some_and(|id| id != m.id)
        || !zuse_protocol::workspace_account::WorkspaceRole::parse(&m.role.slug)
            .is_some_and(|role| role.can_run())
    {
        return Err(ApiError::forbidden("automation_run_as_not_eligible"));
    }
    Ok(())
}
async fn enqueue(
    s: &AppState,
    row: &Value,
    event: &str,
    payload: &Value,
) -> Result<String, ApiError> {
    require_worker(worker_enabled(s))?;
    if !key(event) {
        return Err(ApiError::bad_request("invalid_automation_event"));
    }
    runtime(s)?
        .enqueue_workspace_automation(row, event, payload, now())
        .await
}

async fn fire(
    State(s): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(body): Json<Fire>,
) -> Result<Json<Value>, ApiError> {
    let a = s.access(&headers, AccessKind::Content).await?;
    let row:Value=sqlx::query_scalar("SELECT to_jsonb(a) FROM zuse_workspace_automations a WHERE automation_id=$1 AND organization_id=$2 AND enabled AND actor_user_id=$3 AND creator_membership_id=$4").bind(id).bind(org(&a)?).bind(&a.actor.account_id).bind(a.personal_membership()?).fetch_optional(pool(&s)?).await?.ok_or_else(||ApiError::forbidden("automation_unavailable"))?;
    let d: Definition = serde_json::from_value(row["definition"].clone())
        .map_err(|_| ApiError::unavailable("automation_definition_invalid"))?;
    if !matches!(d.trigger, Trigger::OnDemand | Trigger::Event { .. }) {
        return Err(ApiError::bad_request("automation_trigger_mismatch"));
    }
    let id = enqueue(&s, &row, &body.event_id, &body.payload).await?;
    Ok(Json(json!({"runId":id,"state":"pending"})))
}
async fn runs(
    State(s): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let a = s.access(&headers, AccessKind::Content).await?;
    let rows: Vec<Value> = sqlx::query_scalar(
        "SELECT jsonb_build_object('runId',r.id,'revision',r.revision,
            'state',CASE r.state WHEN 'rejected' THEN 'blocked' ELSE r.state END,
            'attempt',r.attempts,'errorCode',r.error_code,'createdAt',r.created_at)
         FROM zuse_rust_automation_events r JOIN zuse_workspace_automations a USING(automation_id)
         WHERE a.automation_id=$1 AND a.organization_id=$2 AND r.workspace_id=$3
           AND a.actor_user_id=$4 AND a.creator_membership_id=$5 ORDER BY r.created_at DESC LIMIT 100",
    )
    .bind(id).bind(org(&a)?).bind(&a.owner_id).bind(&a.actor.account_id)
    .bind(a.personal_membership()?).fetch_all(pool(&s)?).await?;
    Ok(Json(json!({"runs":rows})))
}
fn binding(provider: &str, external: &str, org: &str) -> Result<(), ApiError> {
    let name = format!("ZUSE_{}_WORKSPACE_BINDINGS", provider.to_ascii_uppercase());
    let map: Value = std::env::var(name)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or(Value::Null);
    if map[external].as_str() != Some(org) {
        return Err(ApiError::forbidden("intake_installation_not_bound"));
    }
    Ok(())
}
fn signed(secret: &str, signature: &str, body: &[u8]) -> bool {
    let Some(bytes) = decode_hex(signature) else {
        return false;
    };
    let Ok(mut mac) = Hmac::<Sha256>::new_from_slice(secret.as_bytes()) else {
        return false;
    };
    mac.update(body);
    mac.verify_slice(&bytes).is_ok()
}
fn decode_hex(s: &str) -> Option<Vec<u8>> {
    if s.len() != 64 || !s.is_ascii() {
        return None;
    }
    (0..64)
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok())
        .collect()
}
async fn intake(
    State(s): State<AppState>,
    Path(provider): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<Value>, ApiError> {
    let event: Value =
        serde_json::from_slice(&body).map_err(|_| ApiError::bad_request("invalid_intake_event"))?;
    let header = |name: &str| {
        headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
    };
    let (external, event_id) = match provider.as_str() {
        "linear" => {
            let secret = std::env::var("ZUSE_LINEAR_WEBHOOK_SECRET")
                .map_err(|_| ApiError::unavailable("intake_not_configured"))?;
            if secret.len() < 16 {
                return Err(ApiError::unavailable("intake_not_configured"));
            }
            if !signed(&secret, header("linear-signature"), &body) {
                return Err(ApiError::unauthorized("invalid_intake_signature"));
            }
            let ts = event["webhookTimestamp"].as_i64().unwrap_or(0);
            if now().abs_diff(ts) > 60_000 {
                return Err(ApiError::unauthorized("intake_event_expired"));
            }
            (
                event["organizationId"].as_str().unwrap_or(""),
                header("linear-delivery"),
            )
        }
        _ => return Err(ApiError::bad_request("unsupported_intake_provider")),
    };
    if !key(external) || !key(event_id) {
        return Err(ApiError::bad_request("invalid_intake_identity"));
    }
    let map: Value = std::env::var(format!(
        "ZUSE_{}_WORKSPACE_BINDINGS",
        provider.to_ascii_uppercase()
    ))
    .ok()
    .and_then(|v| serde_json::from_str(&v).ok())
    .unwrap_or(Value::Null);
    let organization = map[external]
        .as_str()
        .ok_or_else(|| ApiError::forbidden("intake_installation_not_bound"))?;
    let rows: Vec<Value> = sqlx::query_scalar(
        "SELECT to_jsonb(a) FROM zuse_workspace_automations a WHERE organization_id=$1 AND enabled",
    )
    .bind(organization)
    .fetch_all(pool(&s)?)
    .await?;
    let mut ids = vec![];
    for row in rows {
        let d: Definition = serde_json::from_value(row["definition"].clone())
            .map_err(|_| ApiError::unavailable("automation_definition_invalid"))?;
        let matches = match d.trigger {
            Trigger::Linear {
                organization: external_org,
                team,
            } => {
                provider == "linear" && external_org == external && event["data"]["teamId"] == team
            }
            _ => false,
        };
        if matches {
            ids.push(enqueue(&s, &row, &format!("{provider}:{event_id}"), &event).await?);
        }
    }
    Ok(Json(json!({"accepted":true,"runIds":ids})))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cron_utc_steps_and_day_or_semantics() {
        let cron = Cron::parse("*/15 9-17 * * 1-5").unwrap();
        let at = chrono::DateTime::parse_from_rfc3339("2026-11-11T09:00:00Z")
            .unwrap()
            .timestamp_millis();
        assert_eq!(cron.next(at).unwrap(), at + 15 * 60_000);
        assert!(Cron::parse("*/0 * * * *").is_err());
        assert!(Cron::parse("0 24 * * *").is_err());
        let cron = Cron::parse("0 0 1 * 1").unwrap();
        assert!(
            cron.matches(
                chrono::DateTime::parse_from_rfc3339("2026-11-02T00:00:00Z")
                    .unwrap()
                    .to_utc()
            )
        );
    }
    #[test]
    fn intake_signatures_are_exact_and_constant_time_verified() {
        let mut mac = Hmac::<Sha256>::new_from_slice(b"fixture").unwrap();
        mac.update(b"payload");
        let sig = format!("{:x}", mac.finalize().into_bytes());
        assert!(signed("fixture", &sig, b"payload"));
        assert!(!signed("fixture", &sig, b"changed"));
        assert!(!signed("fixture", "☃", b"payload"));
    }
}
