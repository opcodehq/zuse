use super::*;
use zuse_protocol::publications::*;
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Filter {
    workspace_id: Option<String>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Resolve {
    hostname: String,
    path: String,
    #[serde(default)]
    spa: bool,
}
pub(super) fn register(router: Router<AppState>) -> Router<AppState> {
    router
        .route("/v1/cloud/publications", get(list))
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
async fn visibility(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(r): Json<VisibilityRequest>,
) -> Result<Json<Publication>, ApiError> {
    let access = state.access(&headers, AccessKind::Administration).await?;
    Ok(Json(
        runtime(&state)?
            .publication_mutate(
                &access,
                &id,
                MutationRequest {
                    request_id: r.request_id,
                    expected_revision: r.expected_revision,
                },
                Some(r.visibility),
                r.recipients,
            )
            .await?,
    ))
}
async fn unpublish(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(r): Json<MutationRequest>,
) -> Result<Json<Publication>, ApiError> {
    let access = state.access(&headers, AccessKind::Content).await?;
    Ok(Json(
        runtime(&state)?
            .publication_mutate(&access, &id, r, None, None)
            .await?,
    ))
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
async fn resolve(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(r): Json<Resolve>,
) -> Result<Json<Value>, ApiError> {
    use subtle::ConstantTimeEq;
    let control = runtime(&state)?;
    let c = control.publication_config()?;
    let token = runtime_bearer(&headers)?;
    if token.len() > 256 || !bool::from(token.as_bytes().ct_eq(c.edge_token.as_bytes())) {
        return Err(ApiError::unauthorized(
            "invalid_publication_service_credential",
        ));
    }
    Ok(Json(
        control
            .publication_resolve_spa(&r.hostname, &r.path, r.spa)
            .await?,
    ))
}

async fn activate(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(r): Json<ActivateRequest>,
) -> Result<Json<Publication>, ApiError> {
    let access = state.access(&headers, AccessKind::Content).await?;
    Ok(Json(
        runtime(&state)?
            .publication_activate(&access, &id, r)
            .await?,
    ))
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Authorize {
    publication_id: String,
    actor_id: String,
}
async fn authorize(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(r): Json<Authorize>,
) -> Result<Json<Value>, ApiError> {
    use subtle::ConstantTimeEq;
    let control = runtime(&state)?;
    let c = control.publication_config()?;
    let token = runtime_bearer(&headers)?;
    if token.len() > 256 || !bool::from(token.as_bytes().ct_eq(c.edge_token.as_bytes())) {
        return Err(ApiError::unauthorized(
            "invalid_publication_service_credential",
        ));
    }
    if r.actor_id.is_empty()
        || r.actor_id.len() > 128
        || !r
            .actor_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        return Err(ApiError::bad_request("invalid_publication_actor"));
    }
    crate::publications::owner_active(&control.pool, &r.actor_id).await?;
    let row = control
        .publication_authorization_row(&r.publication_id)
        .await?;
    let owner = row["owner_id"]
        .as_str()
        .ok_or_else(|| ApiError::forbidden("publication_access_denied"))?;
    if row["visibility"] == "public"
        || owner == r.actor_id
        || row["recipients"]
            .as_array()
            .is_some_and(|v| v.iter().any(|v| v.as_str() == Some(&r.actor_id)))
    {
        return Ok(Json(json!({"authorized":true,"revision":row["revision"]})));
    }
    if let Some(org) = owner.strip_prefix("organization:") {
        if !state.organizations_enabled || !state.organization_ids.iter().any(|id| id == org) {
            return Err(ApiError::forbidden("publication_access_denied"));
        }
        let membership = state.identity.membership(&r.actor_id, org).await?;
        if membership.status != "active" {
            return Err(ApiError::forbidden("publication_access_denied"));
        }
        let access = Access {
            actor: crate::auth::Principal {
                account_id: r.actor_id,
            },
            scope: crate::access::Scope::Organization {
                organization_id: org.into(),
            },
            owner_id: owner.into(),
            membership: Some(membership),
        };
        access.workspace_permission(owner, &row["source_policy"])?;
        return Ok(Json(json!({"authorized":true,"revision":row["revision"]})));
    }
    Err(ApiError::forbidden("publication_access_denied"))
}
