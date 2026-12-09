use super::*;
use crate::runtime::preview_controls::{
    AccessRequest, ConfigureRequest, RuntimeConfigureRequest, StopRequest,
};
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct WakeRequest {
    request_id: String,
}
pub(super) fn register(router: Router<AppState>) -> Router<AppState> {
    router
        .route("/v1/cloud/workspaces/{id}/previews", get(list))
        .route("/v1/cloud/workspaces/{id}/previews/access", post(access))
        .route(
            "/v1/cloud/workspaces/{id}/previews/{service}/configure",
            post(configure),
        )
        .route(
            "/v1/cloud/workspaces/{id}/previews/{service}/wake",
            post(wake),
        )
        .route(
            "/v1/cloud/workspaces/{id}/previews/{service}/stop",
            post(stop),
        )
        .route(
            "/v1/cloud/workspaces/{id}/runtime/previews/startup",
            get(startup),
        )
        .route(
            "/v1/cloud/workspaces/{id}/runtime/previews/configure",
            post(runtime_configure),
        )
}
async fn list(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let access = state.access(&headers, AccessKind::Content).await?;
    Ok(Json(runtime(&state)?.preview_list(&id, &access).await?))
}
async fn configure(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((id, service)): Path<(String, String)>,
    Json(r): Json<ConfigureRequest>,
) -> Result<Json<Value>, ApiError> {
    let access = state.access(&headers, AccessKind::Content).await?;
    Ok(Json(
        runtime(&state)?
            .preview_configure(&id, &service, &access, r)
            .await?,
    ))
}
async fn access(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(r): Json<AccessRequest>,
) -> Result<Json<Value>, ApiError> {
    let access = state.access(&headers, AccessKind::Administration).await?;
    Ok(Json(
        runtime(&state)?.preview_access(&id, &access, r).await?,
    ))
}
async fn stop(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((id, service)): Path<(String, String)>,
    Json(r): Json<StopRequest>,
) -> Result<Json<Value>, ApiError> {
    let access = state.access(&headers, AccessKind::Content).await?;
    Ok(Json(
        runtime(&state)?
            .preview_stop(&id, &service, &access, r)
            .await?,
    ))
}
async fn wake(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((id, service)): Path<(String, String)>,
    Json(r): Json<WakeRequest>,
) -> Result<Json<Value>, ApiError> {
    let access = state.access(&headers, AccessKind::Content).await?;
    Ok(Json(
        runtime(&state)?
            .preview_wake(&id, &service, &access, &r.request_id)
            .await?,
    ))
}
async fn startup(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(
        runtime(&state)?
            .preview_startup(&id, runtime_bearer(&headers)?)
            .await?,
    ))
}
async fn runtime_configure(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(r): Json<RuntimeConfigureRequest>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(
        runtime(&state)?
            .preview_runtime_configure(&id, runtime_bearer(&headers)?, r)
            .await?,
    ))
}
