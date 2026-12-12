//! Moving a cloud chat to a connected device. The app (owner-scoped) creates,
//! claims, completes or fails a handoff; the computer (runtime credential)
//! gets signed links for its checkpoint parts. Bodies are metadata only.
//! A device's chat moving to a computer is the mirror: the app creates and
//! commits (uploading through signed links), the computer claims and
//! completes.
use super::*;
use zuse_protocol::cloud_handoff as wire;

fn now() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

pub(super) fn routes(app: Router<AppState>) -> Router<AppState> {
    app.route(
        "/v1/cloud/workspaces/{id}/handoffs",
        post(create).layer(DefaultBodyLimit::max(4096)),
    )
    .route(
        "/v1/cloud/workspaces/{id}/sessions/{session}/handoff",
        get(latest),
    )
    .route(
        "/v1/cloud/workspaces/{id}/handoffs/to-cloud",
        post(create_to_cloud).layer(DefaultBodyLimit::max(8192)),
    )
    .route(
        "/v1/cloud/handoffs/{handoff}/commit",
        post(commit).layer(DefaultBodyLimit::max(1024)),
    )
    .route(
        "/v1/cloud/workspaces/{id}/runtime/handoffs/{handoff}/claim",
        post(runtime_claim).layer(DefaultBodyLimit::max(1024)),
    )
    .route(
        "/v1/cloud/workspaces/{id}/runtime/handoffs/{handoff}/complete",
        post(runtime_complete).layer(DefaultBodyLimit::max(4096)),
    )
    .route("/v1/cloud/handoffs/{handoff}", get(status))
    .route(
        "/v1/cloud/handoffs/{handoff}/claim",
        post(claim).layer(DefaultBodyLimit::max(4096)),
    )
    .route(
        "/v1/cloud/handoffs/{handoff}/complete",
        post(complete).layer(DefaultBodyLimit::max(4096)),
    )
    .route(
        "/v1/cloud/handoffs/{handoff}/fail",
        post(fail).layer(DefaultBodyLimit::max(4096)),
    )
    .route(
        "/v1/cloud/workspaces/{id}/runtime/handoffs/{handoff}/upload",
        post(runtime_upload).layer(DefaultBodyLimit::max(8192)),
    )
    .route(
        "/v1/cloud/workspaces/{id}/runtime/handoffs/{handoff}/commit",
        post(runtime_commit).layer(DefaultBodyLimit::max(1024)),
    )
    .route(
        "/v1/cloud/workspaces/{id}/runtime/handoffs/{handoff}/fail",
        post(runtime_fail).layer(DefaultBodyLimit::max(4096)),
    )
}

async fn create(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(body): Json<wire::Create>,
) -> Result<Json<wire::Handoff>, ApiError> {
    let access = state.access(&headers, AccessKind::Content).await?;
    Ok(Json(
        runtime(&state)?
            .handoff_create(&id, &access, body, now())
            .await?,
    ))
}

async fn create_to_cloud(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(body): Json<wire::CreateToCloud>,
) -> Result<Json<wire::Started>, ApiError> {
    let access = state.access(&headers, AccessKind::Content).await?;
    Ok(Json(
        runtime(&state)?
            .handoff_create_to_cloud(&id, &access, body, now())
            .await?,
    ))
}

async fn commit(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(handoff): Path<String>,
) -> Result<Json<wire::Handoff>, ApiError> {
    let access = state.access(&headers, AccessKind::Content).await?;
    Ok(Json(
        runtime(&state)?
            .handoff_commit(&handoff, &access, now())
            .await?,
    ))
}

async fn runtime_claim(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((id, handoff)): Path<(String, String)>,
) -> Result<Json<wire::Claimed>, ApiError> {
    let credential = runtime_bearer(&headers)?;
    Ok(Json(
        runtime(&state)?
            .runtime_handoff_claim(&id, credential, &handoff, now())
            .await?,
    ))
}

async fn runtime_complete(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((id, handoff)): Path<(String, String)>,
    Json(body): Json<wire::RuntimeComplete>,
) -> Result<Json<wire::Handoff>, ApiError> {
    let credential = runtime_bearer(&headers)?;
    Ok(Json(
        runtime(&state)?
            .runtime_handoff_complete(&id, credential, &handoff, body, now())
            .await?,
    ))
}

async fn latest(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((id, session)): Path<(String, String)>,
) -> Result<Json<Option<wire::Handoff>>, ApiError> {
    let access = state.access(&headers, AccessKind::Content).await?;
    Ok(Json(
        runtime(&state)?
            .handoff_latest(&id, &session, &access)
            .await?,
    ))
}

async fn status(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(handoff): Path<String>,
) -> Result<Json<wire::Handoff>, ApiError> {
    let access = state.access(&headers, AccessKind::Content).await?;
    Ok(Json(runtime(&state)?.handoff_get(&handoff, &access).await?))
}

async fn claim(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(handoff): Path<String>,
    Json(body): Json<wire::Claim>,
) -> Result<Json<wire::Claimed>, ApiError> {
    let access = state.access(&headers, AccessKind::Content).await?;
    Ok(Json(
        runtime(&state)?
            .handoff_claim(&handoff, &access, body, now())
            .await?,
    ))
}

async fn complete(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(handoff): Path<String>,
    Json(body): Json<wire::Complete>,
) -> Result<Json<wire::Handoff>, ApiError> {
    let access = state.access(&headers, AccessKind::Content).await?;
    Ok(Json(
        runtime(&state)?
            .handoff_complete(&handoff, &access, body, now())
            .await?,
    ))
}

async fn fail(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(handoff): Path<String>,
    Json(body): Json<wire::Fail>,
) -> Result<Json<wire::Handoff>, ApiError> {
    let access = state.access(&headers, AccessKind::Content).await?;
    Ok(Json(
        runtime(&state)?
            .handoff_fail(&handoff, &access, body, now())
            .await?,
    ))
}

async fn runtime_upload(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((id, handoff)): Path<(String, String)>,
    Json(body): Json<wire::UploadStart>,
) -> Result<Json<wire::Links>, ApiError> {
    let credential = runtime_bearer(&headers)?;
    Ok(Json(
        runtime(&state)?
            .runtime_handoff_upload(&id, credential, &handoff, body, now())
            .await?,
    ))
}

async fn runtime_commit(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((id, handoff)): Path<(String, String)>,
) -> Result<Json<wire::Handoff>, ApiError> {
    let credential = runtime_bearer(&headers)?;
    Ok(Json(
        runtime(&state)?
            .runtime_handoff_commit(&id, credential, &handoff, now())
            .await?,
    ))
}

async fn runtime_fail(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((id, handoff)): Path<(String, String)>,
    Json(body): Json<wire::Fail>,
) -> Result<Json<wire::Handoff>, ApiError> {
    let credential = runtime_bearer(&headers)?;
    Ok(Json(
        runtime(&state)?
            .runtime_handoff_fail(&id, credential, &handoff, body, now())
            .await?,
    ))
}
