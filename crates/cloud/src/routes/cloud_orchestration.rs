//! Agent operations reuse the public command authority after runtime-scoped authorization.
use super::*;
use crate::runtime::ThreadRequest;
use zuse_protocol::cloud_orchestration::{Action, Request};
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Envelope {
    chat_id: String,
    request: Request,
}
pub(super) async fn handle(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(mut envelope): Json<Envelope>,
) -> Result<Response, ApiError> {
    let control = runtime(&state)?;
    if envelope.request.workspace_id.is_empty() {
        envelope.request.workspace_id = id.clone();
    }
    let now = chrono::Utc::now().timestamp_millis();
    let (access, source, config) = control
        .orchestration_authorize(
            &id,
            runtime_bearer(&headers)?,
            &envelope.chat_id,
            &envelope.request,
            now,
        )
        .await
        // An agent's hand-off that is refused must show in the logs, not
        // only in the agent's transcript (2026-12-21 logged nothing).
        .inspect_err(|error| {
            tracing::warn!(
                workspace = %id,
                chat = %envelope.chat_id,
                target = %envelope.request.workspace_id,
                status = error.status.as_u16(),
                code = error.code,
                "Cloud orchestration refused"
            )
        })?;
    let target = &envelope.request.workspace_id;
    let mut result = match envelope.request.action {
        Action::CreateThread {
            request_id,
            prompt,
            branch,
            intern,
            model,
            reasoning,
        } => {
            if target != source["workspace_id"].as_str().unwrap_or_default() {
                return Err(ApiError::bad_request(
                    "cloud_orchestration_create_source_required",
                ));
            }
            if let Some(link) = &intern {
                control.validate_intern_thread(&id, link).await?;
            }
            let request = ThreadRequest {
                request_id: &request_id,
                prompt: &prompt,
                branch,
                intern_thread: intern.as_ref(),
                model: model.as_ref(),
                reasoning,
            };
            let prior = control
                .orchestration_prior_thread(&access.owner_id, &source, &envelope.chat_id, &request)
                .await?;
            let (value, created) = match prior {
                Some(value) => (value, false),
                None => {
                    let usable = if request.chooses() {
                        Some(thread_models(&state, control, &access, &source).await?)
                    } else {
                        None
                    };
                    control
                        .orchestration_create_thread(
                            &access,
                            &source,
                            &config,
                            &envelope.chat_id,
                            runtime_bearer(&headers)?,
                            &request,
                            usable.as_ref(),
                            now,
                        )
                        .await
                        .inspect_err(|error| {
                            tracing::warn!(
                                workspace = %id,
                                chat = %envelope.chat_id,
                                harness = model.as_ref().map(|m| m.harness.as_str()),
                                model = model.as_ref().and_then(|m| m.model.as_deref()),
                                code = error.code,
                                "Intern thread not started"
                            )
                        })?
                }
            };
            // An Intern's worker reports each finished turn to its coordinator.
            if let Some(link) = &intern {
                let child = value["workspace"]["workspaceId"]
                    .as_str()
                    .ok_or_else(|| ApiError::unavailable("cloud_workspace_response_invalid"))?;
                control
                    .link_intern_thread(&id, child, link, &request_id, now)
                    .await?;
            }
            let mut response = Json(value.clone()).into_response();
            if created {
                let workspace = value["workspace"]["workspaceId"]
                    .as_str()
                    .ok_or_else(|| ApiError::unavailable("cloud_workspace_response_invalid"))?;
                response.headers_mut().insert(
                    "x-zuse-reconcile-cloud-workspace",
                    HeaderValue::from_str(workspace)
                        .map_err(|_| ApiError::unavailable("cloud_workspace_response_invalid"))?,
                );
            }
            return Ok(response);
        }
        Action::ArchiveThread { request_id } => {
            if control.intern_thread_of(&id, target).await?.is_none() {
                return Err(ApiError::forbidden(
                    "cloud_orchestration_archive_target_invalid",
                ));
            }
            control
                .lifecycle_action(
                    target,
                    &access,
                    zuse_protocol::cloud_lifecycle::Action::Archive,
                    Some(&request_id),
                    now,
                )
                .await?
        }
        Action::Discover { after_workspace_id } => {
            control
                .orchestration_discover(&access, after_workspace_id.as_deref())
                .await?
        }
        Action::Context => {
            // Only the chat's own computer starts threads.
            let usable = if source["workspace_id"] == target.as_str() {
                Some(thread_models(&state, control, &access, &source).await?)
            } else {
                None
            };
            control
                .orchestration_context(target, &access, &source, &config, usable.as_ref())
                .await?
        }
        Action::Sessions {
            after_created_at,
            after_session_id,
        } => {
            let after = match (after_created_at, after_session_id) {
                (None, None) => None,
                (Some(at), Some(id)) => Some((at, id)),
                _ => return Err(ApiError::bad_request("cloud_task_session_cursor_invalid")),
            };
            control
                .task_command_sessions(target, &access, after)
                .await?
        }
        Action::Submit { mut request } => {
            attribute(&mut request, &id, &envelope.chat_id);
            let session = request.session_id.clone();
            let response = match control
                .orchestration_submit(
                    target,
                    &access,
                    &source,
                    &envelope.chat_id,
                    &config,
                    runtime_bearer(&headers)?,
                    request,
                    now,
                )
                .await
            {
                Ok(response) => {
                    if response["waitingFor"]
                        == zuse_protocol::cloud_runtime_updates::RUNTIME_UPDATING
                    {
                        state.gateway.nudge_runtime_update(target);
                    }
                    response
                }
                Err(error) => {
                    if error.code == zuse_protocol::cloud_runtime_updates::RUNTIME_UPDATING {
                        state.gateway.nudge_runtime_update(target);
                    }
                    return Err(error);
                }
            };
            if let Some(control) = &state.runtime {
                control.dispatch_task_drain(target, Some(&session));
            }
            response
        }
        Action::Status { command_id } => {
            control
                .task_command_status(target, &access, &command_id)
                .await?
        }
        Action::Queue { session_id } => {
            control
                .task_command_queue(target, &access, &session_id)
                .await?
        }
        Action::Transcript {
            session_id,
            epoch,
            version,
            before_sequence,
        } => {
            let page = before_sequence.is_some();
            let encrypted = state
                .store
                .transcript_read(
                    &access,
                    target,
                    &session_id,
                    crate::transcript::ReadQuery {
                        epoch,
                        version,
                        before_sequence,
                        format: Some(zuse_cloud_projection::FORMAT.into()),
                    },
                    page,
                )
                .await?;
            let mut transcript = crate::runtime::cloud_orchestration_transcript::decode(
                target,
                &session_id,
                encrypted,
                page,
            )?;
            transcript["stops"] = json!(control.chat_stops(target, &session_id).await?);
            transcript
        }
    };
    if let Some(object) = result.as_object_mut() {
        object.insert("workspaceId".into(), json!(target));
    }
    Ok(Json(result).into_response())
}

/// What a thread started from this computer can run on now, for the member
/// it works for. Read fresh: a sign-in or a plan may have changed since the
/// computer was created.
async fn thread_models(
    state: &AppState,
    control: &crate::runtime::RuntimeControl,
    access: &Access,
    source: &Value,
) -> Result<zuse_protocol::thread_launch::ThreadModels, ApiError> {
    let connections = available_agent_connections(state, access).await?;
    let launch = state
        .store
        .launch_offers_for(&access.owner_id, &connections)
        .await?;
    control.orchestration_thread_models(source, &launch).await
}

fn attribute(
    request: &mut zuse_protocol::cloud_task_commands::Request,
    workspace: &str,
    chat: &str,
) {
    use zuse_protocol::{
        cloud_task_commands::Action as Command, session_commands::SessionCommandPayload as Payload,
    };
    let text = match &mut request.action {
        Command::Queue { input, .. } | Command::Edit { input, .. } => Some(&mut input.text),
        Command::Submit {
            payload: Payload::Run { request, .. },
            ..
        } => Some(&mut request.prompt),
        Command::Submit {
            payload: Payload::Steer { prompt, .. },
            ..
        } => Some(prompt),
        _ => None,
    };
    if let Some(text) = text {
        *text = format!("[Message from cloud workspace {workspace}, session {chat}.]\n\n{text}");
    }
}
