use super::*;
use std::time::Duration;
use zuse_protocol::automation::*;
fn header<'a>(headers: &'a HeaderMap, key: &str) -> Result<&'a str, ApiError> {
    if headers.get_all(key).iter().count() != 1 {
        return Err(ApiError::bad_request("invalid_webhook_headers"));
    }
    headers
        .get(key)
        .and_then(|v| v.to_str().ok())
        .ok_or_else(|| ApiError::bad_request("invalid_webhook_headers"))
}
pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/v1/cloud/automations/cancel-launch",
            post(cancel_launch).layer(DefaultBodyLimit::max(4096)),
        )
        .route(
            "/v1/cloud/workspaces/{id}/runtime/automations",
            post(register).layer(DefaultBodyLimit::max(256 * 1024)),
        )
        .route(
            "/v1/cloud/workspaces/{id}/runtime/automation-events",
            get(events),
        )
        .route(
            "/v1/cloud/workspaces/{id}/runtime/sessions",
            post(sessions).layer(DefaultBodyLimit::max(32 * 1024)),
        )
        .route(
            "/v1/cloud/workspaces/{id}/runtime/activity",
            post(activity).layer(DefaultBodyLimit::max(1024)),
        )
        .route(
            "/v1/cloud/workspaces/{id}/runtime/automation-events/ack",
            post(ack).layer(DefaultBodyLimit::max(4096)),
        )
        .route(
            "/v1/cloud/workspaces/{id}/runtime/automation-events/result",
            post(result).layer(DefaultBodyLimit::max(128 * 1024)),
        )
        .route(
            "/v1/cloud/workspaces/{id}/runtime/automation-notifications",
            post(notifications).layer(DefaultBodyLimit::max(128 * 1024)),
        )
        .route(
            "/v1/cloud/automation-hooks/{workspace}/{automation}",
            post(webhook).layer(DefaultBodyLimit::max(64 * 1024)),
        )
        .route(
            "/v1/slack/events",
            post(slack).layer(DefaultBodyLimit::max(256 * 1024)),
        )
        .route(
            "/v1/cloud/automations/slack/events",
            post(slack).layer(DefaultBodyLimit::max(256 * 1024)),
        )
        .route(
            "/v1/cloud/automations/github/events",
            post(github).layer(DefaultBodyLimit::max(256 * 1024)),
        )
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Sessions {
    /// Each conversation with when it started on the computer.
    #[serde(default)]
    sessions: Option<Vec<SessionStart>>,
    /// Older computers send only IDs.
    #[serde(default)]
    session_ids: Vec<String>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SessionStart {
    session_id: String,
    created_at: i64,
}
/// Conversations the computer started itself; see `runtime_register_sessions`.
async fn sessions(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: Result<Json<Sessions>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let body = body
        .map_err(|_| ApiError::bad_request("cloud_task_session_invalid"))?
        .0;
    let sessions: Vec<(String, Option<i64>)> = match body.sessions {
        Some(sessions) => sessions
            .into_iter()
            .map(|s| (s.session_id, Some(s.created_at)))
            .collect(),
        None => body.session_ids.into_iter().map(|s| (s, None)).collect(),
    };
    Ok(Json(
        runtime(&state)?
            .runtime_register_sessions(
                &id,
                runtime_bearer(&headers)?,
                &sessions,
                chrono::Utc::now().timestamp_millis(),
            )
            .await?,
    ))
}
/// A turn the computer started itself is running; see `runtime_activity`.
async fn activity(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    runtime(&state)?
        .runtime_activity(
            &id,
            runtime_bearer(&headers)?,
            chrono::Utc::now().timestamp_millis(),
        )
        .await?;
    Ok(Json(json!({})))
}
async fn register(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: Result<Json<AutomationSnapshot>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(
        runtime(&state)?
            .automation_register(
                &id,
                runtime_bearer(&headers)?,
                body.map_err(|_| ApiError::bad_request("invalid_automation_request"))?
                    .0,
                chrono::Utc::now().timestamp_millis(),
            )
            .await?,
    ))
}
#[derive(Deserialize)]
struct Wait {
    #[serde(default)]
    wait_ms: u64,
}
async fn events(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Query(query): Query<Wait>,
) -> Result<Json<Value>, ApiError> {
    if query.wait_ms > 25_000 {
        return Err(ApiError::bad_request("invalid_automation_wait"));
    }
    let control = runtime(&state)?;
    let mut changes = control.mailbox_changes.subscribe();
    let deadline = tokio::time::Instant::now() + Duration::from_millis(query.wait_ms);
    loop {
        let events = control
            .automation_events(
                &id,
                runtime_bearer(&headers)?,
                chrono::Utc::now().timestamp_millis(),
            )
            .await?;
        if !events.is_empty() || tokio::time::Instant::now() >= deadline {
            return Ok(Json(json!({"events":events})));
        }
        tokio::select! {_=changes.recv()=>{},_=tokio::time::sleep_until(deadline)=>{}}
    }
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Ack {
    id: String,
    run_id: Option<String>,
    rejection: Option<String>,
}
async fn ack(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: Result<Json<Ack>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let p = body
        .map_err(|_| ApiError::bad_request("invalid_automation_request"))?
        .0;
    Ok(Json(
        runtime(&state)?
            .automation_ack(
                &id,
                runtime_bearer(&headers)?,
                &p.id,
                p.run_id.as_deref(),
                p.rejection.as_deref(),
                chrono::Utc::now().timestamp_millis(),
            )
            .await?,
    ))
}
async fn result(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: Result<Json<AutomationResult>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(
        runtime(&state)?
            .automation_result(
                &id,
                runtime_bearer(&headers)?,
                body.map_err(|_| ApiError::bad_request("invalid_automation_request"))?
                    .0,
                chrono::Utc::now().timestamp_millis(),
            )
            .await?,
    ))
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Notification {
    automation_id: String,
    run_id: String,
    text: String,
    status: AutomationRunStatus,
}
async fn notifications(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: Result<Json<Notification>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let p = body
        .map_err(|_| ApiError::bad_request("invalid_automation_request"))?
        .0;
    Ok(Json(
        runtime(&state)?
            .automation_notifications(
                &id,
                runtime_bearer(&headers)?,
                &p.automation_id,
                &p.run_id,
                &p.text,
                p.status,
                chrono::Utc::now().timestamp_millis(),
            )
            .await?,
    ))
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Hook {
    event_id: String,
    source: String,
    #[serde(default)]
    prompt: String,
    #[serde(default)]
    context: std::collections::BTreeMap<String, String>,
}
async fn webhook(
    State(state): State<AppState>,
    Path((workspace, automation)): Path<(String, String)>,
    headers: HeaderMap,
    body: Result<Json<Hook>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let p = body
        .map_err(|_| ApiError::bad_request("invalid_automation_request"))?
        .0;
    let event = AutomationDispatch {
        automation_id: automation.clone(),
        event_id: p.event_id,
        source: p.source,
        prompt: p.prompt,
        context: p.context,
    };
    Ok(Json(
        runtime(&state)?
            .automation_webhook(
                &workspace,
                &automation,
                runtime_bearer(&headers)?,
                event,
                chrono::Utc::now().timestamp_millis(),
            )
            .await?,
    ))
}
async fn slack(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(
        runtime(&state)?
            .automation_slack_ingress(
                header(&headers, "x-slack-request-timestamp")?,
                header(&headers, "x-slack-signature")?,
                &body,
                chrono::Utc::now().timestamp_millis(),
            )
            .await?,
    ))
}
async fn github(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(
        runtime(&state)?
            .automation_github_ingress(
                header(&headers, "x-github-event")?,
                header(&headers, "x-github-delivery")?,
                header(&headers, "x-hub-signature-256")?,
                &body,
                chrono::Utc::now().timestamp_millis(),
            )
            .await?,
    ))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CancelLaunch {
    run_id: String,
}
async fn cancel_launch(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Result<Json<CancelLaunch>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let access = state.access(&headers, AccessKind::Administration).await?;
    let p = body
        .map_err(|_| ApiError::bad_request("invalid_automation_request"))?
        .0;
    Ok(Json(
        runtime(&state)?
            .automation_cancel_launch(&access, &p.run_id, chrono::Utc::now().timestamp_millis())
            .await?,
    ))
}
