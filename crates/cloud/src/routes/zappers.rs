//! Zappers living on cloud computers: the computer publishes read-only copies
//! (see `runtime::zapper_snapshots`); people read them while it sleeps.
use super::*;
use zuse_protocol::zappers::ZapperSnapshot;

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/v1/cloud/workspaces/{id}/runtime/zappers",
            post(publish).layer(DefaultBodyLimit::max(16 * 1024 * 1024)),
        )
        .route("/v1/cloud/workspaces/{id}/zappers", get(read))
        .route(
            "/v1/cloud/workspaces/{id}/runtime/zappers/{zapper}/files",
            // JSON escapes each byte of a 1 MiB text file to at most six bytes.
            post(files).layer(DefaultBodyLimit::max(6 * 1024 * 1024 + 64 * 1024)),
        )
}

#[derive(Deserialize)]
struct Publish {
    zappers: Vec<ZapperSnapshot>,
}
async fn publish(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: Result<Json<Publish>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let body = body.map_err(|_| ApiError::bad_request("zapper_snapshot_invalid"))?;
    Ok(Json(
        runtime(&state)?
            .runtime_publish_zappers(
                &id,
                runtime_bearer(&headers)?,
                body.0.zappers,
                chrono::Utc::now().timestamp_millis(),
            )
            .await?,
    ))
}
async fn read(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<Vec<ZapperSnapshot>>, ApiError> {
    let access = state.access(&headers, AccessKind::Content).await?;
    Ok(Json(
        runtime(&state)?.workspace_zappers(&id, &access).await?,
    ))
}
/// A Zapper's files on Drive; see `runtime::zapper_files`.
async fn files(
    State(state): State<AppState>,
    Path((id, zapper)): Path<(String, String)>,
    headers: HeaderMap,
    body: Result<Json<crate::runtime::zapper_files::Request>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let body = body.map_err(|_| ApiError::bad_request("zapper_file_invalid"))?;
    Ok(Json(
        runtime(&state)?
            .runtime_zapper_files(
                &id,
                runtime_bearer(&headers)?,
                &zapper,
                body.0,
                chrono::Utc::now().timestamp_millis(),
            )
            .await?,
    ))
}
