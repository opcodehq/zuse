//! Zappers living on cloud computers: the computer publishes read-only copies
//! (see `runtime::zapper_snapshots`); people read them while it sleeps.
use super::*;
use zuse_protocol::zappers::ZapperSnapshot;

// JSON escapes each byte of a 1 MiB text file to at most six bytes.
const FILE_BODY_BYTES: usize = 6 * 1024 * 1024 + 64 * 1024;

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/v1/cloud/workspaces/{id}/runtime/zappers",
            post(publish).layer(DefaultBodyLimit::max(16 * 1024 * 1024)),
        )
        .route("/v1/cloud/workspaces/{id}/zappers", get(read))
        .route(
            "/v1/cloud/workspaces/{id}/runtime/zappers/{zapper}/files",
            post(files).layer(DefaultBodyLimit::max(FILE_BODY_BYTES)),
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

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{body::Body, http::Request};
    use tower::ServiceExt as _;

    #[tokio::test]
    async fn file_body_accepts_supported_text_with_maximum_json_escaping() {
        let router = Router::new().route(
            "/",
            post(|Json(_): Json<crate::runtime::zapper_files::Request>| async { "accepted" })
                .layer(DefaultBodyLimit::max(FILE_BODY_BYTES)),
        );
        let body = serde_json::to_vec(&json!({
            "op": "write", "commandId": "migration", "path": "NOTES.md",
            "content": "\u{1}".repeat(1024 * 1024), "expectedVersion": 0
        }))
        .unwrap();
        assert!(body.len() > 2 * 1024 * 1024);
        let response = router
            .oneshot(
                Request::post("/")
                    .header("content-type", "application/json")
                    .body(Body::from(body))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), axum::http::StatusCode::OK);
    }
}
