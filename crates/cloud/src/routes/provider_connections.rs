//! An account's own provider accounts. Registered only when
//! [`crate::provider_connections::FLAG`] is on; otherwise every path is 404.
//! Responses never carry secret values.
use super::*;
use crate::provider_connections::{CreateConnection, ProviderConnections, RotateConnection};

/// Field values are capped at 4 KiB each and 16 fields.
const BODY_LIMIT: usize = 80 * 1024;

pub(super) fn routes(app: Router<AppState>) -> Router<AppState> {
    app.route(
        "/v1/cloud/provider-connections",
        get(list)
            .post(create)
            .layer(DefaultBodyLimit::max(BODY_LIMIT)),
    )
    .route(
        "/v1/cloud/provider-connections/{id}/rotate",
        post(rotate).layer(DefaultBodyLimit::max(BODY_LIMIT)),
    )
    .route(
        "/v1/cloud/provider-connections/{id}",
        axum::routing::delete(remove),
    )
}

fn now() -> i64 {
    chrono::Utc::now().timestamp_millis()
}
fn control(state: &AppState) -> Result<&ProviderConnections, ApiError> {
    state
        .store
        .provider_connections
        .as_deref()
        .ok_or_else(|| ApiError::not_found("not_found"))
}
fn invalid() -> ApiError {
    ApiError::bad_request("invalid_provider_connection")
}

async fn list(State(state): State<AppState>, headers: HeaderMap) -> Result<Json<Value>, ApiError> {
    let access = state.access(&headers, AccessKind::Content).await?;
    let connections = control(&state)?;
    Ok(Json(json!({
        "connections": connections.list(&access.owner_id).await?,
        "providers": connections.catalog(),
    })))
}

async fn create(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Result<Json<CreateConnection>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let access = state.access(&headers, AccessKind::Administration).await?;
    let Json(request) = body.map_err(|_| invalid())?;
    Ok(Json(
        control(&state)?
            .create(&access.owner_id, request, now())
            .await?,
    ))
}

async fn rotate(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    body: Result<Json<RotateConnection>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let access = state.access(&headers, AccessKind::Administration).await?;
    let Json(request) = body.map_err(|_| invalid())?;
    Ok(Json(
        control(&state)?
            .rotate(&access.owner_id, &id, request, now())
            .await?,
    ))
}

async fn remove(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let access = state.access(&headers, AccessKind::Administration).await?;
    control(&state)?
        .remove(&access.owner_id, &id, now())
        .await?;
    Ok(Json(json!({"ok": true})))
}
