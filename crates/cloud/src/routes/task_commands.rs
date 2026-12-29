//! Authenticated API command plane. No handler acquires a runtime connection.
use super::*;
use crate::runtime::messages::refusal;
use axum::extract::rejection::QueryRejection;
use zuse_protocol::messages::{Act, ReadQuery, Receipt, Records, RefusalReason, Submit, Verb};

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
/// `queueWhileWaiting` ([`zuse_protocol::cloud_runtime_updates::QUEUE_WHILE_WAITING`])
/// is still sent by released apps. Every message waits for its computer now,
/// so it says nothing.
pub(super) async fn submit(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(request): Json<zuse_protocol::cloud_task_commands::Request>,
) -> Result<Json<Value>, ApiError> {
    let access = state.access(&headers, AccessKind::Content).await?;
    let session = request.session_id.clone();
    let response = match runtime(&state)?
        .released_app_submit(&id, &access, request, chrono::Utc::now().timestamp_millis())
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
pub(super) async fn settings(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((id, session)): Path<(String, String)>,
) -> Result<Json<zuse_protocol::messages::SettingsView>, ApiError> {
    let access = state.access(&headers, AccessKind::Content).await?;
    Ok(Json(
        runtime(&state)?
            .conversation_settings(&id, &access, &session)
            .await?,
    ))
}
/// A refusal is a reply whose body says so; anything else keeps the body
/// every other route answers with, which a sender reads as no answer.
pub(super) struct NotTaken(Response);
impl IntoResponse for NotTaken {
    fn into_response(self) -> Response {
        self.0
    }
}
fn not_taken(message: Option<&str>) -> impl FnOnce(ApiError) -> NotTaken + '_ {
    move |error| NotTaken(crate::runtime::messages::refusal::reply(error, message))
}
/// The asset ids of the files a message carries.
fn files_of(content: &zuse_protocol::messages::Content) -> Vec<String> {
    content
        .attachments
        .iter()
        .map(|file| file.asset_id.clone())
        .collect()
}
/// What every sender reads as malformed, never as a reason to send again.
fn malformed<T>(body: Result<Json<T>, JsonRejection>) -> Result<T, ApiError> {
    body.map(|Json(body)| body)
        .map_err(|_| ApiError::bad_request(crate::runtime::messages::refusal::MALFORMED))
}
fn after_message(state: &AppState, id: &str, session: &str, receipt: &Receipt) {
    if receipt.held_reason.as_deref() == Some(zuse_protocol::messages::held::COMPUTER_UPDATING) {
        // It waits until the update commits: ask the runtime to poll now.
        state.gateway.nudge_runtime_update(id);
    }
    if let Some(control) = &state.runtime {
        control.dispatch_task_drain(id, Some(session));
    }
}
/// `POST …/conversations/{session}/messages`.
pub(super) async fn message_submit(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((id, session)): Path<(String, String)>,
    body: Result<Json<Submit>, JsonRejection>,
) -> Result<Json<Receipt>, NotTaken> {
    let access = state
        .access(&headers, AccessKind::Content)
        .await
        .map_err(not_taken(None))?;
    let submit = malformed(body).map_err(not_taken(None))?;
    let message = submit.message_id.clone();
    let files = files_of(&submit.content);
    let control = runtime(&state).map_err(not_taken(Some(&message)))?;
    let receipt = match control
        .message_submit(
            &id,
            &access,
            &session,
            submit,
            chrono::Utc::now().timestamp_millis(),
        )
        .await
    {
        Ok(receipt) => receipt,
        Err(error) => {
            let refusal = control.refusal(&id, &error, Some(&message), &files).await;
            return Err(NotTaken(refusal::reply_with(error, refusal)));
        }
    };
    after_message(&state, &id, &session, &receipt);
    Ok(Json(receipt))
}
/// `POST …/conversations/{session}/messages/{message}/act`.
pub(super) async fn message_act(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((id, session, message)): Path<(String, String, String)>,
    body: Result<Json<Act>, JsonRejection>,
) -> Result<Json<Receipt>, NotTaken> {
    let access = state
        .access(&headers, AccessKind::Content)
        .await
        .map_err(not_taken(None))?;
    let act = malformed(body).map_err(not_taken(Some(&message)))?;
    let control = runtime(&state).map_err(not_taken(Some(&message)))?;
    let receipt = match control
        .message_act(
            &id,
            &access,
            &session,
            &message,
            &act,
            chrono::Utc::now().timestamp_millis(),
        )
        .await
    {
        Ok(receipt) => receipt,
        Err(error) => {
            let files = match &act.verb {
                Verb::Edit { content } => files_of(content),
                // The files the message already has, when one of them is
                // why it can't run again.
                _ if refusal::refusal_of(&error, None)
                    .is_some_and(|refusal| refusal.reason == RefusalReason::FileMissing) =>
                {
                    let named = ReadQuery {
                        since: None,
                        ids: Some(message.clone()),
                        limit: None,
                    };
                    control
                        .message_records(&id, &access, &session, &named)
                        .await
                        .ok()
                        .and_then(|read| read.records.into_iter().next())
                        .map(|record| {
                            record
                                .input
                                .attachments
                                .into_iter()
                                .map(|file| file.asset_id)
                                .collect()
                        })
                        .unwrap_or_default()
                }
                _ => vec![],
            };
            let refusal = control.refusal(&id, &error, Some(&message), &files).await;
            return Err(NotTaken(refusal::reply_with(error, refusal)));
        }
    };
    after_message(&state, &id, &session, &receipt);
    Ok(Json(receipt))
}
/// `GET …/conversations/{session}/messages?since=&ids=&limit=`.
pub(super) async fn message_records(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((id, session)): Path<(String, String)>,
    query: Result<Query<ReadQuery>, QueryRejection>,
) -> Result<Json<Records>, NotTaken> {
    let access = state
        .access(&headers, AccessKind::Content)
        .await
        .map_err(not_taken(None))?;
    let Query(query) = query
        .map_err(|_| ApiError::bad_request(crate::runtime::messages::refusal::MALFORMED))
        .map_err(not_taken(None))?;
    Ok(Json(
        runtime(&state)
            .map_err(not_taken(None))?
            .message_records(&id, &access, &session, &query)
            .await
            .map_err(not_taken(None))?,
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

/// A turn the computer started itself; see `self_started_turn`.
pub(super) async fn self_started(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(turn): Json<crate::runtime::messages::SelfStarted>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(
        runtime(&state)?
            .self_started_turn(
                &id,
                runtime_bearer(&headers)?,
                &turn,
                chrono::Utc::now().timestamp_millis(),
            )
            .await?,
    ))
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

pub(super) async fn run_progress(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(report): Json<zuse_protocol::phone_progress::CloudRuns>,
) -> Result<Json<Value>, ApiError> {
    let now = chrono::Utc::now().timestamp_millis();
    let followed = runtime(&state)?
        .runs_came_further(&id, runtime_bearer(&headers)?, &report, now)
        .await?;
    Ok(Json(json!({"followed": followed})))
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
