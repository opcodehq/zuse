//! Pull requests owned by chats: claim, release, list, event settings, and the
//! inbox the hosting engine reads when a `pull-request` hint arrives.
use super::*;
use zuse_protocol::pull_request_links::{ClaimRequest, EventPolicy};
use zuse_protocol::pull_request_settings::{
    GitIdentitySettings, PullRequestPolicyOverrides, PullRequestPolicySettings,
};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SavePersonalSettings {
    #[serde(default)]
    personal_git: GitIdentitySettings,
    #[serde(default)]
    personal_overrides: PullRequestPolicyOverrides,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SaveOrgSettings {
    #[serde(default)]
    org_defaults: PullRequestPolicySettings,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Release {
    chat_key: String,
    repository: String,
    number: u64,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Policy {
    chat_key: String,
    repository: String,
    number: u64,
    policy: EventPolicy,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Ack {
    sequences: Vec<i64>,
}

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/v1/cloud/github/pull-requests/read", post(read))
        .route("/v1/cloud/github/pull-requests/owned", get(owned))
        .route("/v1/cloud/github/pull-requests/claim", post(claim))
        .route("/v1/cloud/github/pull-requests/release", post(release))
        .route("/v1/cloud/github/pull-requests/policy", post(policy))
        .route("/v1/cloud/github/pull-requests/inbox", get(inbox))
        .route("/v1/cloud/github/pull-requests/inbox/ack", post(ack))
        .route("/v1/cloud/github/pull-requests/mentions", get(mentions))
        .route(
            "/v1/cloud/github/pull-requests/mentions/ack",
            post(ack_mentions),
        )
        .route("/v1/cloud/github/settings", get(get_settings))
        .route(
            "/v1/cloud/github/settings/personal",
            post(save_personal_settings).put(save_personal_settings),
        )
        .route(
            "/v1/cloud/github/settings/org",
            post(save_org_settings).put(save_org_settings),
        )
        .layer(DefaultBodyLimit::max(32 * 1024))
}

async fn read(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<crate::github::native::PullRequestRead>,
) -> Result<Json<Value>, ApiError> {
    let access = state.access(&headers, AccessKind::Content).await?;
    native_github(&state)?
        .read_pull_request(&access, request)
        .await
        .map(Json)
}

async fn owned(State(state): State<AppState>, headers: HeaderMap) -> Result<Json<Value>, ApiError> {
    let access = state.access(&headers, AccessKind::Content).await?;
    let owned = native_github(&state)?.owned_pull_requests(&access).await?;
    Ok(Json(json!({ "pullRequests": owned })))
}

async fn claim(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<ClaimRequest>,
) -> Result<Json<Value>, ApiError> {
    let access = state.access(&headers, AccessKind::Content).await?;
    let owned = native_github(&state)?
        .claim_pull_request(&access, &request)
        .await?;
    Ok(Json(json!({ "pullRequest": owned })))
}

async fn release(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<Release>,
) -> Result<Json<Value>, ApiError> {
    let access = state.access(&headers, AccessKind::Content).await?;
    native_github(&state)?
        .release_pull_request(
            &access,
            &request.chat_key,
            &request.repository,
            request.number,
        )
        .await?;
    Ok(Json(json!({ "released": true })))
}

async fn policy(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<Policy>,
) -> Result<Json<Value>, ApiError> {
    let access = state.access(&headers, AccessKind::Content).await?;
    let owned = native_github(&state)?
        .set_pull_request_policy(
            &access,
            &request.chat_key,
            &request.repository,
            request.number,
            &request.policy,
        )
        .await?;
    Ok(Json(json!({ "pullRequest": owned })))
}

async fn inbox(State(state): State<AppState>, headers: HeaderMap) -> Result<Json<Value>, ApiError> {
    let access = state.access(&headers, AccessKind::Content).await?;
    let events = native_github(&state)?.pull_request_inbox(&access).await?;
    Ok(Json(json!({ "events": events })))
}

async fn ack(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<Ack>,
) -> Result<Json<Value>, ApiError> {
    let access = state.access(&headers, AccessKind::Content).await?;
    let acked = native_github(&state)?
        .ack_pull_request_inbox(&access, &request.sequences)
        .await?;
    Ok(Json(json!({ "acked": acked })))
}

async fn mentions(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let access = state.access(&headers, AccessKind::Content).await?;
    let mentions = native_github(&state)?
        .pull_request_mentions(&access)
        .await?;
    Ok(Json(json!({ "mentions": mentions })))
}

async fn ack_mentions(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<Ack>,
) -> Result<Json<Value>, ApiError> {
    let access = state.access(&headers, AccessKind::Content).await?;
    let acked = native_github(&state)?
        .ack_pull_request_mentions(&access, &request.sequences)
        .await?;
    Ok(Json(json!({ "acked": acked })))
}

async fn get_settings(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let access = state.access(&headers, AccessKind::Membership).await?;
    let bundle = native_github(&state)?.get_git_pr_settings(&access).await?;
    Ok(Json(serde_json::to_value(bundle).map_err(|_| {
        ApiError::unavailable("github_pr_settings_unavailable")
    })?))
}

async fn save_personal_settings(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<SavePersonalSettings>,
) -> Result<Json<Value>, ApiError> {
    let access = state.access(&headers, AccessKind::Membership).await?;
    let bundle = native_github(&state)?
        .save_personal_git_pr_settings(&access, request.personal_git, request.personal_overrides)
        .await?;
    Ok(Json(serde_json::to_value(bundle).map_err(|_| {
        ApiError::unavailable("github_pr_settings_unavailable")
    })?))
}

async fn save_org_settings(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<SaveOrgSettings>,
) -> Result<Json<Value>, ApiError> {
    let access = state.access(&headers, AccessKind::Administration).await?;
    let bundle = native_github(&state)?
        .save_org_git_pr_settings(&access, request.org_defaults)
        .await?;
    Ok(Json(serde_json::to_value(bundle).map_err(|_| {
        ApiError::unavailable("github_pr_settings_unavailable")
    })?))
}
