use super::*;
use crate::runtime::publications::Change;
use zuse_protocol::publications::*;
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Filter {
    workspace_id: Option<String>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Resolve {
    hostname: String,
    path: String,
    #[serde(default)]
    spa: bool,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Authorize {
    publication_id: String,
    actor_id: String,
}
pub(super) fn routes(app: Router<AppState>) -> Router<AppState> {
    app.route("/v1/cloud/publications", get(list))
        .route("/v1/cloud/publications/resolve", post(resolve))
        .route("/v1/cloud/publications/authorize", post(authorize))
        .route("/v1/cloud/publications/{id}/activate", post(activate))
        .route("/v1/cloud/publications/{id}", get(detail))
        .route("/v1/cloud/publications/{id}/versions", get(versions))
        .route("/v1/cloud/publications/{id}/visibility", post(visibility))
        .route("/v1/cloud/publications/{id}/unpublish", post(unpublish))
        .route(
            "/v1/cloud/workspaces/{id}/runtime/publications",
            get(runtime_list),
        )
        .route(
            "/v1/cloud/workspaces/{id}/runtime/publications/begin",
            post(begin),
        )
        .route(
            "/v1/cloud/workspaces/{id}/runtime/publications/commit",
            post(commit),
        )
        .route(
            "/v1/cloud/workspaces/{workspace}/runtime/publications/{id}/unpublish",
            post(runtime_unpublish),
        )
        .route(
            "/v1/cloud/workspaces/{workspace}/runtime/publications/{id}/visibility",
            post(runtime_visibility),
        )
}
async fn list(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(filter): Query<Filter>,
) -> Result<Json<Value>, ApiError> {
    let access = state.access(&headers, AccessKind::Content).await?;
    Ok(Json(
        runtime(&state)?
            .publication_list(&access, filter.workspace_id.as_deref())
            .await?,
    ))
}
async fn detail(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Publication>, ApiError> {
    let access = state.access(&headers, AccessKind::Content).await?;
    Ok(Json(runtime(&state)?.publication_get(&access, &id).await?))
}
async fn versions(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let access = state.access(&headers, AccessKind::Content).await?;
    Ok(Json(
        runtime(&state)?.publication_versions(&access, &id).await?,
    ))
}
async fn change(
    state: &AppState,
    headers: &HeaderMap,
    kind: AccessKind,
    id: &str,
    r: MutationRequest,
    change: Change,
) -> Result<Json<Publication>, ApiError> {
    let access = state.access(headers, kind).await?;
    Ok(Json(
        runtime(state)?
            .publication_change(&access, id, r, change)
            .await?,
    ))
}
async fn visibility(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(r): Json<VisibilityRequest>,
) -> Result<Json<Publication>, ApiError> {
    let request = MutationRequest {
        request_id: r.request_id,
        expected_revision: r.expected_revision,
    };
    let visibility = Change::Visibility {
        visibility: r.visibility,
        recipients: r.recipients,
    };
    change(
        &state,
        &headers,
        AccessKind::Administration,
        &id,
        request,
        visibility,
    )
    .await
}
async fn unpublish(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(r): Json<MutationRequest>,
) -> Result<Json<Publication>, ApiError> {
    change(
        &state,
        &headers,
        AccessKind::Content,
        &id,
        r,
        Change::Unpublish,
    )
    .await
}
async fn activate(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(r): Json<ActivateRequest>,
) -> Result<Json<Publication>, ApiError> {
    let request = MutationRequest {
        request_id: r.request_id,
        expected_revision: r.expected_revision,
    };
    let version = Change::Activate {
        version_id: r.version_id,
    };
    change(&state, &headers, AccessKind::Content, &id, request, version).await
}
async fn runtime_list(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(
        runtime(&state)?
            .publication_runtime_list(&id, runtime_bearer(&headers)?)
            .await?,
    ))
}
async fn begin(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(r): Json<BeginRequest>,
) -> Result<Json<BeginResponse>, ApiError> {
    Ok(Json(
        runtime(&state)?
            .publication_begin(&id, runtime_bearer(&headers)?, r)
            .await?,
    ))
}
async fn commit(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(r): Json<CommitRequest>,
) -> Result<Json<Publication>, ApiError> {
    Ok(Json(
        runtime(&state)?
            .publication_commit(&id, runtime_bearer(&headers)?, r)
            .await?,
    ))
}
async fn runtime_unpublish(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((workspace, id)): Path<(String, String)>,
    Json(r): Json<MutationRequest>,
) -> Result<Json<Publication>, ApiError> {
    Ok(Json(
        runtime(&state)?
            .publication_runtime_unpublish(&workspace, runtime_bearer(&headers)?, &id, r)
            .await?,
    ))
}
async fn runtime_visibility(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((workspace, id)): Path<(String, String)>,
    Json(r): Json<RuntimeVisibilityRequest>,
) -> Result<Json<Publication>, ApiError> {
    Ok(Json(
        runtime(&state)?
            .publication_runtime_visibility(&workspace, runtime_bearer(&headers)?, &id, r)
            .await?,
    ))
}
async fn resolve(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(r): Json<Resolve>,
) -> Result<Json<Value>, ApiError> {
    let control = runtime(&state)?;
    control.publication_edge(runtime_bearer(&headers)?)?;
    Ok(Json(
        control
            .publication_resolve(&r.hostname, &r.path, r.spa)
            .await?,
    ))
}
async fn authorize(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(r): Json<Authorize>,
) -> Result<Json<Value>, ApiError> {
    let control = runtime(&state)?;
    control.publication_edge(runtime_bearer(&headers)?)?;
    Ok(Json(
        control
            .publication_authorize(&r.publication_id, &r.actor_id)
            .await?,
    ))
}
