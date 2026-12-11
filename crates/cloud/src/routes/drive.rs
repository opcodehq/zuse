//! The scope Drive (see `crate::drive`). Every call acts in the caller's scope
//! from `X-Zuse-Workspace`; items outside it read as not found.
use super::*;
use zuse_protocol::drive as wire;

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/v1/drive/items", get(list))
        .route(
            "/v1/drive/folders",
            post(create_folder).layer(DefaultBodyLimit::max(4 * 1024)),
        )
        .route(
            "/v1/drive/uploads",
            post(start_upload).layer(DefaultBodyLimit::max(4 * 1024)),
        )
        .route(
            "/v1/drive/uploads/commit",
            post(commit_upload).layer(DefaultBodyLimit::max(4 * 1024)),
        )
        .route(
            "/v1/drive/items/{id}",
            post(change)
                .delete(delete)
                .layer(DefaultBodyLimit::max(4 * 1024)),
        )
        .route("/v1/drive/items/{id}/content", get(content))
        .route(
            "/v1/drive/items/{id}/sharing",
            axum::routing::put(share).layer(DefaultBodyLimit::max(64 * 1024)),
        )
}

fn now() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Parent {
    parent_id: Option<String>,
}
async fn list(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<Parent>,
) -> Result<Json<Vec<wire::Item>>, ApiError> {
    let access = state.access(&headers, AccessKind::Content).await?;
    Ok(Json(
        runtime(&state)?
            .drive()?
            .list(&access, query.parent_id.as_deref())
            .await?,
    ))
}
async fn create_folder(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<wire::NewFolder>,
) -> Result<Json<wire::Item>, ApiError> {
    let access = state.access(&headers, AccessKind::Content).await?;
    Ok(Json(
        runtime(&state)?
            .drive()?
            .create_folder(&access, request, now())
            .await?,
    ))
}
async fn start_upload(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<wire::StartUpload>,
) -> Result<Json<wire::Upload>, ApiError> {
    let access = state.access(&headers, AccessKind::Content).await?;
    Ok(Json(
        runtime(&state)?
            .drive()?
            .start_upload(&access, request, now())
            .await?,
    ))
}
async fn commit_upload(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<wire::Commit>,
) -> Result<Json<wire::Item>, ApiError> {
    let access = state.access(&headers, AccessKind::Content).await?;
    Ok(Json(
        runtime(&state)?
            .drive()?
            .commit_upload(&access, request, now())
            .await?,
    ))
}
async fn change(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(request): Json<wire::Change>,
) -> Result<Json<wire::Item>, ApiError> {
    let access = state.access(&headers, AccessKind::Content).await?;
    Ok(Json(
        runtime(&state)?
            .drive()?
            .change(&access, &id, request, now())
            .await?,
    ))
}
async fn delete(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    let access = state.access(&headers, AccessKind::Content).await?;
    runtime(&state)?
        .drive()?
        .delete(&access, &id, now())
        .await?;
    Ok(StatusCode::NO_CONTENT)
}
#[derive(Deserialize)]
struct Version {
    version: Option<u64>,
}
async fn content(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Query(query): Query<Version>,
) -> Result<Json<wire::Content>, ApiError> {
    let access = state.access(&headers, AccessKind::Content).await?;
    Ok(Json(
        runtime(&state)?
            .drive()?
            .content(&access, &id, query.version, now())
            .await?,
    ))
}
async fn share(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(policy): Json<Option<crate::sharing::SharingPolicy>>,
) -> Result<Json<wire::Item>, ApiError> {
    let access = state.access(&headers, AccessKind::Content).await?;
    Ok(Json(
        runtime(&state)?
            .drive()?
            .share(&access, &id, policy, now())
            .await?,
    ))
}
