//! Authenticated API command plane. No handler acquires a runtime connection.
use super::*;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct QueueQuery {
    session_id: String,
}
#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SessionsQuery {
    after_created_at: Option<i64>,
    after_session_id: Option<String>,
}
#[derive(Default, Deserialize)]
pub(super) struct AssetQuery {
    offset: Option<usize>,
}
/// See [`zuse_protocol::cloud_runtime_updates::QUEUE_WHILE_WAITING`].
#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SubmitQuery {
    #[serde(default)]
    queue_while_waiting: bool,
}

pub(super) async fn submit(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Query(query): Query<SubmitQuery>,
    Json(request): Json<zuse_protocol::cloud_task_commands::Request>,
) -> Result<Json<Value>, ApiError> {
    let access = state.access(&headers, AccessKind::Content).await?;
    let session = request.session_id.clone();
    let options = crate::runtime::task_commands::Submit {
        queue_while_waiting: query.queue_while_waiting,
        slack: false,
        agent: false,
    };
    let response = match runtime(&state)?
        .task_command_submit_with(
            &id,
            &access,
            request,
            options,
            chrono::Utc::now().timestamp_millis(),
        )
        .await
    {
        Ok(response)
            if response["waitingFor"] == zuse_protocol::cloud_runtime_updates::RUNTIME_UPDATING =>
        {
            // Queued until the update commits: ask the runtime to poll now.
            state.gateway.nudge_runtime_update(&id);
            response
        }
        Ok(response) => response,
        Err(error) => {
            // Only returned for computers that support in-place updates.
            if error.code == zuse_protocol::cloud_runtime_updates::RUNTIME_UPDATING {
                state.gateway.nudge_runtime_update(&id);
            }
            return Err(error);
        }
    };
    if let Some(control) = &state.runtime {
        control.dispatch_task_drain(&id, Some(&session));
    }
    Ok(Json(response))
}
pub(super) async fn queue(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Query(query): Query<QueueQuery>,
) -> Result<Json<Value>, ApiError> {
    let access = state.access(&headers, AccessKind::Content).await?;
    Ok(Json(
        runtime(&state)?
            .task_command_queue(&id, &access, &query.session_id)
            .await?,
    ))
}
pub(super) async fn status(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((id, command)): Path<(String, String)>,
) -> Result<Json<Value>, ApiError> {
    let access = state.access(&headers, AccessKind::Content).await?;
    Ok(Json(
        runtime(&state)?
            .task_command_status(&id, &access, &command)
            .await?,
    ))
}
pub(super) async fn sessions(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Query(query): Query<SessionsQuery>,
) -> Result<Json<Value>, ApiError> {
    let access = state.access(&headers, AccessKind::Content).await?;
    let after = match (query.after_created_at, query.after_session_id) {
        (None, None) => None,
        (Some(at), Some(id)) => Some((at, id)),
        _ => return Err(ApiError::bad_request("cloud_task_session_cursor_invalid")),
    };
    Ok(Json(
        runtime(&state)?
            .task_command_sessions(&id, &access, after)
            .await?,
    ))
}
pub(super) async fn progress(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(report): Json<zuse_protocol::cloud_task_commands::Progress>,
) -> Result<Json<Value>, ApiError> {
    let response = runtime(&state)?
        .task_command_progress(
            &id,
            runtime_bearer(&headers)?,
            &report,
            chrono::Utc::now().timestamp_millis(),
        )
        .await?;
    if let Some(control) = &state.runtime {
        control.dispatch_task_drain(&id, None);
    }
    Ok(Json(response))
}

pub(super) async fn background_work(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(report): Json<zuse_protocol::cloud_task_commands::BackgroundWork>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(
        runtime(&state)?
            .background_work_report(
                &id,
                runtime_bearer(&headers)?,
                &report,
                chrono::Utc::now().timestamp_millis(),
            )
            .await?,
    ))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct ResumeUsage {
    session_id: String,
    message_id: String,
}

pub(super) async fn resume_usage(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(source): Json<ResumeUsage>,
) -> Result<Json<Value>, ApiError> {
    runtime(&state)?
        .authorize_usage_resume(
            &id,
            runtime_bearer(&headers)?,
            &source.session_id,
            &source.message_id,
            chrono::Utc::now().timestamp_millis(),
        )
        .await?;
    Ok(Json(json!({"authorized":true})))
}
/// The models the computer's signed-in agent advertises (Antigravity).
pub(super) async fn advertised_models(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    body: Result<Json<zuse_protocol::cloud_catalog::AdvertisedModels>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let Json(report) = body.map_err(|_| ApiError::bad_request("invalid_advertised_models"))?;
    let changed = runtime(&state)?
        .record_advertised_models(
            &id,
            runtime_bearer(&headers)?,
            &report,
            chrono::Utc::now().timestamp_millis(),
        )
        .await?;
    Ok(Json(json!({"recorded":true,"changed":changed})))
}
pub(super) async fn asset_chunk(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(chunk): Json<zuse_protocol::cloud_assets::Chunk>,
) -> Result<Json<Value>, ApiError> {
    let access = state.access(&headers, AccessKind::Content).await?;
    Ok(Json(
        runtime(&state)?
            .workspace_asset_chunk(&id, &access, chunk, chrono::Utc::now().timestamp_millis())
            .await?,
    ))
}
pub(super) async fn asset_commit(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(commit): Json<zuse_protocol::cloud_assets::Commit>,
) -> Result<Json<Value>, ApiError> {
    let access = state.access(&headers, AccessKind::Content).await?;
    Ok(Json(
        runtime(&state)?
            .workspace_asset_commit(&id, &access, commit, chrono::Utc::now().timestamp_millis())
            .await?,
    ))
}
/// Signed links for uploading one file's parts straight to object storage.
pub(super) async fn asset_upload_start(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(start): Json<zuse_protocol::cloud_assets::DirectStart>,
) -> Result<Json<zuse_protocol::cloud_assets::DirectUpload>, ApiError> {
    let access = state.access(&headers, AccessKind::Content).await?;
    Ok(Json(
        runtime(&state)?
            .workspace_asset_direct_start(
                &id,
                &access,
                start,
                chrono::Utc::now().timestamp_millis(),
            )
            .await?,
    ))
}
/// Record a file whose parts were uploaded straight to object storage.
pub(super) async fn asset_upload_commit(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(commit): Json<zuse_protocol::cloud_assets::Commit>,
) -> Result<Json<Value>, ApiError> {
    let access = state.access(&headers, AccessKind::Content).await?;
    Ok(Json(
        runtime(&state)?
            .workspace_asset_direct_commit(
                &id,
                &access,
                commit,
                chrono::Utc::now().timestamp_millis(),
            )
            .await?,
    ))
}
/// Drop an upload no message took (its chip left the draft before Send).
pub(super) async fn asset_upload_discard(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(discard): Json<zuse_protocol::cloud_assets::DirectDiscard>,
) -> Result<Json<Value>, ApiError> {
    let access = state.access(&headers, AccessKind::Content).await?;
    Ok(Json(
        runtime(&state)?
            .workspace_asset_direct_discard(
                &id,
                &access,
                discard,
                chrono::Utc::now().timestamp_millis(),
            )
            .await?,
    ))
}
pub(super) async fn asset_read(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((id, asset)): Path<(String, String)>,
    Query(query): Query<AssetQuery>,
) -> Result<Json<Value>, ApiError> {
    let access = state.access(&headers, AccessKind::Content).await?;
    Ok(Json(
        runtime(&state)?
            .workspace_asset_read(&id, &access, &asset, query.offset.unwrap_or(0))
            .await?,
    ))
}

pub(super) async fn catalog(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let access = state.access(&headers, AccessKind::Content).await?;
    let mut value = runtime(&state)?
        .task_model_catalog(&id, &access, chrono::Utc::now().timestamp_millis())
        .await?;
    // Offers narrowed to this chat's computer, paid by the member's
    // connections in this workspace or by credits.
    if let Some(installed) = value
        .as_object_mut()
        .and_then(|value| value.remove("offerCatalog"))
        .and_then(|catalog| serde_json::from_value(catalog).ok())
        && let Ok(connections) = state
            .store
            .agent_connections(&access.owner_id, &access.actor.account_id)
            .await
    {
        value["offers"] = serde_json::to_value(crate::managed_bases::offers::for_chat(
            &installed,
            &connections,
        ))
        .unwrap_or(Value::Null);
    }
    state.gateway.nudge_runtime_update(&id);
    Ok(Json(value))
}
