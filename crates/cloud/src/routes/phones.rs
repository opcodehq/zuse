//! Cloud phone API. Members use `/v1/cloud/phones`; a cloud computer uses
//! `/v1/cloud/workspaces/{workspace}/runtime/phones` with its runtime credential.
//! Registered only when [`crate::phones::FLAG`] is on; otherwise every path is 404.
use super::*;
use crate::phones::{Caller, Phones};
use zuse_protocol::cloud_phones::{ConnectRevylKey, StartPhone, UpdatePhoneSettings};

const BODY_LIMIT: usize = 64 * 1024;

pub(super) fn routes(app: Router<AppState>) -> Router<AppState> {
    app.route(
        "/v1/cloud/phones/settings",
        get(settings).post(update_settings),
    )
    .route(
        "/v1/cloud/phones/settings/revyl-key",
        post(connect_key).delete(disconnect_key),
    )
    .route("/v1/cloud/phones/devices", get(member_devices))
    .route("/v1/cloud/phones", post(member_start))
    .route("/v1/cloud/phones/{id}", get(member_get).delete(member_stop))
    .route("/v1/cloud/phones/{id}/screenshot", get(member_screenshot))
    .route("/v1/cloud/phones/{id}/actions/{action}", post(member_act))
    .route(
        "/v1/cloud/workspaces/{workspace}/runtime/phones/devices",
        get(runtime_devices),
    )
    .route(
        "/v1/cloud/workspaces/{workspace}/runtime/phones",
        post(runtime_start),
    )
    .route(
        "/v1/cloud/workspaces/{workspace}/runtime/phones/{id}",
        get(runtime_get).delete(runtime_stop),
    )
    .route(
        "/v1/cloud/workspaces/{workspace}/runtime/phones/{id}/screenshot",
        get(runtime_screenshot),
    )
    .route(
        "/v1/cloud/workspaces/{workspace}/runtime/phones/{id}/actions/{action}",
        post(runtime_act),
    )
    .layer(DefaultBodyLimit::max(BODY_LIMIT))
}

fn now() -> i64 {
    chrono::Utc::now().timestamp_millis()
}
fn control(state: &AppState) -> Result<&Arc<Phones>, ApiError> {
    state
        .store
        .phones
        .as_ref()
        .ok_or_else(|| ApiError::not_found("not_found"))
}
fn invalid() -> ApiError {
    ApiError::bad_request("cloud_phone_invalid")
}
async fn member(
    state: &AppState,
    headers: &HeaderMap,
    kind: AccessKind,
) -> Result<Caller, ApiError> {
    let access = state.access(headers, kind).await?;
    // Owners and admins manage workspace settings; Personal is always yours.
    let can_manage = access.membership.as_ref().is_none_or(|m| {
        zuse_protocol::workspace_account::WorkspaceRole::parse(&m.role.slug)
            .is_some_and(zuse_protocol::workspace_account::WorkspaceRole::can_manage)
    });
    Ok(Caller {
        owner: access.owner_id,
        actor: access.actor.account_id,
        workspace: None,
        can_manage,
    })
}
async fn runtime_caller(
    state: &AppState,
    headers: &HeaderMap,
    workspace: &str,
) -> Result<Caller, ApiError> {
    let runtime = state
        .runtime
        .as_ref()
        .ok_or_else(|| ApiError::unavailable("cloud_runtime_unavailable"))?;
    let owner = runtime
        .phone_owner(workspace, runtime_bearer(headers)?, now())
        .await?;
    Ok(Caller {
        owner,
        actor: format!("runtime:{workspace}"),
        workspace: Some(workspace.to_owned()),
        can_manage: false,
    })
}

async fn settings(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let caller = member(&state, &headers, AccessKind::Content).await?;
    Ok(Json(json!(
        control(&state)?.settings(&caller, now()).await?
    )))
}
async fn update_settings(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Result<Json<UpdatePhoneSettings>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let caller = member(&state, &headers, AccessKind::Administration).await?;
    let Json(request) = body.map_err(|_| invalid())?;
    let phones = control(&state)?;
    phones.update(&caller, request.enabled, now()).await?;
    Ok(Json(json!(phones.settings(&caller, now()).await?)))
}
async fn connect_key(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Result<Json<ConnectRevylKey>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let caller = member(&state, &headers, AccessKind::Administration).await?;
    let Json(request) = body.map_err(|_| invalid())?;
    let phones = control(&state)?;
    phones.connect_key(&caller, &request.api_key, now()).await?;
    Ok(Json(json!(phones.settings(&caller, now()).await?)))
}
async fn disconnect_key(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let caller = member(&state, &headers, AccessKind::Administration).await?;
    let phones = control(&state)?;
    phones.disconnect_key(&caller, now()).await?;
    Ok(Json(json!(phones.settings(&caller, now()).await?)))
}

async fn devices(state: &AppState, caller: Caller) -> Result<Json<Value>, ApiError> {
    let devices: Vec<Value> = control(state)?
        .devices(&caller)
        .await?
        .into_iter()
        .map(|t| json!({"platform":zuse_revyl::platform_key(t.platform),"model":t.model,"osVersion":t.os_version}))
        .collect();
    Ok(Json(json!({ "devices": devices })))
}
async fn start(
    state: &AppState,
    caller: Caller,
    body: Result<Json<StartPhone>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let Json(request) = body.map_err(|_| invalid())?;
    let phone = control(state)?.start(&caller, request, now()).await?;
    Ok(Json(json!({ "phone": phone })))
}
async fn phone(state: &AppState, caller: Caller, id: &str) -> Result<Json<Value>, ApiError> {
    Ok(Json(
        json!({ "phone": control(state)?.get(&caller, id).await? }),
    ))
}
async fn stop(state: &AppState, caller: Caller, id: &str) -> Result<Json<Value>, ApiError> {
    Ok(Json(
        json!({ "phone": control(state)?.stop(&caller, id, now()).await? }),
    ))
}
async fn screenshot(state: &AppState, caller: Caller, id: &str) -> Result<Response, ApiError> {
    let bytes = control(state)?.screenshot(&caller, id).await?;
    Ok((
        [
            (axum::http::header::CONTENT_TYPE, "image/png"),
            (axum::http::header::CACHE_CONTROL, "no-store"),
        ],
        bytes,
    )
        .into_response())
}
async fn act(
    state: &AppState,
    caller: Caller,
    id: &str,
    action: &str,
    body: Bytes,
) -> Result<Json<Value>, ApiError> {
    let body: Value = if body.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&body).map_err(|_| invalid())?
    };
    control(state)?.act(&caller, id, action, body).await?;
    Ok(Json(json!({ "ok": true })))
}

async fn member_devices(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let caller = member(&state, &headers, AccessKind::Content).await?;
    devices(&state, caller).await
}
async fn member_start(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Result<Json<StartPhone>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let caller = member(&state, &headers, AccessKind::Content).await?;
    start(&state, caller, body).await
}
async fn member_get(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let caller = member(&state, &headers, AccessKind::Content).await?;
    phone(&state, caller, &id).await
}
async fn member_stop(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let caller = member(&state, &headers, AccessKind::Content).await?;
    stop(&state, caller, &id).await
}
async fn member_screenshot(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    let caller = member(&state, &headers, AccessKind::Content).await?;
    screenshot(&state, caller, &id).await
}
async fn member_act(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((id, action)): Path<(String, String)>,
    body: Bytes,
) -> Result<Json<Value>, ApiError> {
    let caller = member(&state, &headers, AccessKind::Content).await?;
    act(&state, caller, &id, &action, body).await
}

async fn runtime_devices(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(workspace): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let caller = runtime_caller(&state, &headers, &workspace).await?;
    devices(&state, caller).await
}
async fn runtime_start(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(workspace): Path<String>,
    body: Result<Json<StartPhone>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let caller = runtime_caller(&state, &headers, &workspace).await?;
    start(&state, caller, body).await
}
async fn runtime_get(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((workspace, id)): Path<(String, String)>,
) -> Result<Json<Value>, ApiError> {
    let caller = runtime_caller(&state, &headers, &workspace).await?;
    phone(&state, caller, &id).await
}
async fn runtime_stop(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((workspace, id)): Path<(String, String)>,
) -> Result<Json<Value>, ApiError> {
    let caller = runtime_caller(&state, &headers, &workspace).await?;
    stop(&state, caller, &id).await
}
async fn runtime_screenshot(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((workspace, id)): Path<(String, String)>,
) -> Result<Response, ApiError> {
    let caller = runtime_caller(&state, &headers, &workspace).await?;
    screenshot(&state, caller, &id).await
}
async fn runtime_act(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((workspace, id, action)): Path<(String, String, String)>,
    body: Bytes,
) -> Result<Json<Value>, ApiError> {
    let caller = runtime_caller(&state, &headers, &workspace).await?;
    act(&state, caller, &id, &action, body).await
}
