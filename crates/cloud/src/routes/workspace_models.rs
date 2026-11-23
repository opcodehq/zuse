//! Native BYOK transport. Only fixed provider APIs receive decrypted API keys.
//! Membership and authority leases are renewed independently of stream traffic.
#[cfg(test)]
mod fixture_tests;
use super::*;
use futures::StreamExt;
use std::{
    collections::BTreeMap,
    sync::OnceLock,
    time::{Duration, Instant},
};
use tokio::sync::Mutex;

type CatalogCache = BTreeMap<(String, String, i64), (Instant, Vec<Value>)>;
static CATALOGS: OnceLock<Mutex<CatalogCache>> = OnceLock::new();
fn target(provider: &str, operation: &str) -> Result<&'static str, ApiError> {
    match (provider, operation) {
        ("claude", "messages") => Ok("https://api.anthropic.com/v1/messages"),
        ("claude", "count-tokens") => Ok("https://api.anthropic.com/v1/messages/count_tokens"),
        ("codex", "responses") => Ok("https://api.openai.com/v1/responses"),
        ("grok", "chat-completions") => Ok("https://api.x.ai/v1/chat/completions"),
        ("grok", "responses") => Ok("https://api.x.ai/v1/responses"),
        _ => Err(ApiError::bad_request("invalid_native_model_operation")),
    }
}
fn operation(provider: &str) -> Result<&'static str, ApiError> {
    match provider {
        "claude" => Ok("messages"),
        "codex" => Ok("responses"),
        "grok" => Ok("chat-completions"),
        _ => Err(ApiError::bad_request("invalid_native_model_provider")),
    }
}
fn http() -> Result<reqwest::Client, ApiError> {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(1800))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|_| ApiError::unavailable("native_model_transport_unavailable"))
}
fn scoped(mut headers: HeaderMap, organization: &str) -> Result<HeaderMap, ApiError> {
    let scope = format!("organization:{organization}");
    access::Scope::parse(Some(&scope))?;
    if headers.get_all("x-zuse-workspace").iter().count() > 1
        || headers
            .get("x-zuse-workspace")
            .is_some_and(|h| h.to_str().ok() != Some(scope.as_str()))
    {
        return Err(ApiError::bad_request("native_model_scope_mismatch"));
    }
    headers.insert(
        "x-zuse-workspace",
        HeaderValue::from_str(&scope)
            .map_err(|_| ApiError::bad_request("invalid_workspace_scope"))?,
    );
    Ok(headers)
}
fn proxy_token(headers: &HeaderMap) -> Option<&str> {
    headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .or_else(|| headers.get("x-api-key").and_then(|v| v.to_str().ok()))
        .filter(|token| token.starts_with("zuse-model."))
}
async fn proxy_claims(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<Option<(Access, Value)>, ApiError> {
    let Some(token) = proxy_token(headers) else {
        return Ok(None);
    };
    let runtime = state
        .runtime
        .as_ref()
        .ok_or_else(|| ApiError::unavailable("model_proxy_unavailable"))?;
    runtime
        .model_proxy_access(token, chrono::Utc::now().timestamp_millis())
        .await
        .map(Some)
}
async fn authorize(state: &AppState, headers: &HeaderMap) -> Result<Access, ApiError> {
    let access = if let Some((access, _)) = proxy_claims(state, headers).await? {
        if headers
            .get("x-zuse-workspace")
            .and_then(|v| v.to_str().ok())
            .is_some_and(|scope| scope != access.owner_id)
        {
            return Err(ApiError::forbidden("native_model_scope_mismatch"));
        }
        access
    } else {
        state.access(headers, AccessKind::Content).await?
    };
    if !matches!(access.scope, access::Scope::Organization { .. }) {
        return Err(ApiError::bad_request("workspace_scope_required"));
    }
    state
        .store
        .require_workspace_platform(
            &access.owner_id,
            if proxy_token(headers).is_some() {
                "hosted-compute"
            } else {
                "own-machines"
            },
            chrono::Utc::now().timestamp_millis(),
        )
        .await?;
    state
        .store
        .require_workspace_platform(
            &access.owner_id,
            "byok",
            chrono::Utc::now().timestamp_millis(),
        )
        .await?;
    Ok(access)
}
pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/v1/runtime/models/{provider}/{*operation}",
            post(runtime_infer).get(runtime_models),
        )
        .route("/v1/workspace/model-connections", get(selected_catalog))
        .route(
            "/v1/workspaces/{organization}/model-connections",
            get(catalog),
        )
        .route(
            "/v1/workspaces/{organization}/models/{provider}/{operation}",
            post(infer),
        )
        .layer(DefaultBodyLimit::max(16 * 1024 * 1024))
}
async fn runtime_models(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((provider, op)): Path<(String, String)>,
) -> Result<Json<Value>, ApiError> {
    let (access, claims) = proxy_claims(&state, &headers)
        .await?
        .ok_or_else(|| ApiError::unauthorized("model_proxy_required"))?;
    if claims["provider"] != provider || op != "models" {
        return Err(ApiError::forbidden("model_proxy_provider_mismatch"));
    }
    let organization = access
        .owner_id
        .strip_prefix("organization:")
        .ok_or_else(|| ApiError::forbidden("workspace_scope_required"))?
        .to_owned();
    let inventory = catalog(State(state), headers, Path(organization)).await?.0;
    let mut rows = Vec::new();
    for connection in inventory["connections"].as_array().into_iter().flatten() {
        for model in connection["models"].as_array().into_iter().flatten() {
            rows.push(json!({"id":model["id"],"object":"model","display_name":model["label"],"owned_by":provider,"api_backend":if provider=="claude"{"messages"}else{"responses"}}));
        }
    }
    Ok(Json(json!({"object":"list","data":rows})))
}
async fn runtime_infer(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((provider, operation)): Path<(String, String)>,
    Json(body): Json<Value>,
) -> Result<Response, ApiError> {
    let (access, claims) = proxy_claims(&state, &headers)
        .await?
        .ok_or_else(|| ApiError::unauthorized("model_proxy_required"))?;
    if claims["provider"] != provider {
        return Err(ApiError::forbidden("model_proxy_provider_mismatch"));
    }
    let op = match operation.as_str() {
        "messages" => "messages",
        "messages/count_tokens" if provider == "claude" => "count-tokens",
        "responses" => "responses",
        "chat/completions" => "chat-completions",
        _ => return Err(ApiError::bad_request("invalid_native_model_operation")),
    }
    .to_owned();
    let control = state
        .store
        .connections
        .as_ref()
        .ok_or_else(|| ApiError::unavailable("model_proxy_unavailable"))?;
    let binding = control
        .proxy_bindings(&access.actor.account_id, &access.owner_id)
        .await?
        .into_iter()
        .find(|b| {
            Some(b.id.as_str()) == claims["connection"].as_str()
                && Some(b.owner.as_str()) == claims["connectionOwner"].as_str()
        })
        .ok_or_else(|| ApiError::forbidden("model_proxy_connection_changed"))?;
    let routed = if binding.endpoint.is_some() {
        format!("custom-{}", binding.id)
    } else {
        provider
    };
    let upstream = if binding.endpoint.is_some() {
        ""
    } else {
        target(&routed, &op)?
    };
    let org = access
        .owner_id
        .strip_prefix("organization:")
        .ok_or_else(|| ApiError::forbidden("workspace_scope_required"))?
        .to_owned();
    infer_to(
        state,
        headers,
        org,
        routed,
        op,
        ChatQuery {
            chat_id: claims["task"].as_str().unwrap_or("").to_owned(),
            connection_id: Some(binding.id),
            authority_epoch: claims["epoch"].as_i64(),
        },
        body,
        upstream,
    )
    .await
}
async fn selected_catalog(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let access = authorize(&state, &headers).await?;
    let access::Scope::Organization { organization_id } = access.scope else {
        unreachable!()
    };
    catalog(State(state), headers, Path(organization_id)).await
}
async fn catalog(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(organization): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let headers = scoped(headers, &organization)?;
    let access = authorize(&state, &headers).await?;
    let control = state
        .store
        .connections
        .as_ref()
        .ok_or_else(|| ApiError::unavailable("cloud_agent_connection_writes_disabled"))?;
    let runtime = proxy_claims(&state, &headers).await?;
    let mut connections = vec![];
    for binding in control
        .proxy_bindings(&access.actor.account_id, &access.owner_id)
        .await?
    {
        if runtime.as_ref().is_some_and(|(_, c)| {
            Some(binding.id.as_str()) != c["connection"].as_str()
                || Some(binding.owner.as_str()) != c["connectionOwner"].as_str()
        }) {
            continue;
        }
        let owner = binding.owner.clone();
        let id = binding.id.clone();
        let provider = if binding.endpoint.is_some() {
            format!("custom-{id}")
        } else {
            binding.agent.clone()
        };
        let protocol = if let Some(protocol) = binding.protocol.as_deref() {
            protocol
        } else {
            operation(&provider)?
        };
        let credential = control.native_api_key(&owner, &id, &binding.agent).await?;
        if credential.authority_epoch != binding.epoch {
            return Err(ApiError::conflict("native_model_connection_changed"));
        }
        let cache_key = (owner.clone(), id.clone(), credential.authority_epoch);
        let cached = CATALOGS
            .get_or_init(Default::default)
            .lock()
            .await
            .get(&cache_key)
            .filter(|(until, _)| *until > Instant::now())
            .map(|(_, models)| models.clone());
        let models = if let Some(models) = cached {
            models
        } else {
            let (client, url) = if let Some(endpoint) = binding.endpoint.as_deref() {
                super::workspace_model_controls::gateway(endpoint, "models").await?
            } else {
                (
                    http()?,
                    match provider.as_str() {
                        "claude" => "https://api.anthropic.com/v1/models?limit=100",
                        "codex" => "https://api.openai.com/v1/models",
                        _ => "https://api.x.ai/v1/models",
                    }
                    .to_string(),
                )
            };
            if control
                .native_api_key(&owner, &id, &binding.agent)
                .await?
                .authority_epoch
                != binding.epoch
            {
                return Err(ApiError::conflict("native_model_connection_changed"));
            }
            authorize(&state, &headers).await?;
            let response = request(
                client.get(url),
                if protocol == "messages" {
                    "claude"
                } else {
                    "other"
                },
                &credential.secret,
            )?
            .send()
            .await
            .map_err(|_| ApiError::unavailable("native_model_catalog_unavailable"))?;
            if !response.status().is_success() {
                return Err(ApiError::unavailable("native_model_catalog_unavailable"));
            }
            let mut body = vec![];
            let mut stream = response.bytes_stream();
            while let Some(chunk) = stream.next().await {
                let chunk =
                    chunk.map_err(|_| ApiError::unavailable("native_model_catalog_unavailable"))?;
                if body.len() + chunk.len() > 2 * 1024 * 1024 {
                    return Err(ApiError::unavailable("native_model_catalog_too_large"));
                }
                body.extend_from_slice(&chunk)
            }
            let value: Value = serde_json::from_slice(&body)
                .map_err(|_| ApiError::unavailable("native_model_catalog_unavailable"))?;
            let models = model_rows(&provider, &value)?;
            let mut cache = CATALOGS.get_or_init(Default::default).lock().await;
            cache.retain(|_, (until, _)| *until > Instant::now());
            if cache.len() >= 512 {
                cache.clear();
            }
            cache.insert(
                cache_key,
                (Instant::now() + Duration::from_secs(60), models.clone()),
            );
            models
        };
        let mut permitted = Vec::new();
        for model in models {
            if super::workspace_model_controls::model_allowed(
                &control.pool,
                &access.owner_id,
                &owner,
                &id,
                model["id"].as_str().unwrap_or(""),
            )
            .await?
            {
                permitted.push(model);
            }
        }
        if permitted.is_empty() {
            continue;
        }
        connections.push(json!({"id":id,"provider":provider,"authorityEpoch":credential.authority_epoch,"endpoint":format!("/v1/workspaces/{organization}/models/{provider}/{protocol}"),"protocol":protocol,"models":permitted,"owner":if owner==access.actor.account_id{"personal"}else{"workspace"}}));
    }
    authorize(&state, &headers).await?;
    Ok(Json(
        json!({"workspaceId":organization,"userId":access.actor.account_id,"connections":connections}),
    ))
}
fn model_rows(provider: &str, value: &Value) -> Result<Vec<Value>, ApiError> {
    let rows = value["data"]
        .as_array()
        .ok_or_else(|| ApiError::unavailable("native_model_catalog_invalid"))?;
    Ok(rows
        .iter()
        .take(1024)
        .filter_map(|row| {
            let id = row["id"].as_str().filter(|id| {
                !id.is_empty()
                    && id.len() <= 200
                    && id
                        .split('/')
                        .all(|part| !part.is_empty() && part != "." && part != "..")
                    && id.bytes().all(|b| {
                        b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':' | b'/')
                    })
            })?;
            let eligible = match provider {
                "claude" => id.starts_with("claude-"),
                "codex" => {
                    id.starts_with("gpt-")
                        || id.starts_with("chatgpt-")
                        || id.starts_with("o1")
                        || id.starts_with("o3")
                        || id.starts_with("o4")
                }
                "grok" => id.starts_with("grok-"),
                _ => provider.starts_with("custom-"),
            };
            if !eligible
                || [
                    "embedding",
                    "image",
                    "imagine",
                    "video",
                    "audio",
                    "realtime",
                    "transcribe",
                    "tts",
                ]
                .iter()
                .any(|term| id.contains(term))
            {
                return None;
            }
            Some(json!({"id":id,"label":row["display_name"].as_str().unwrap_or(id)}))
        })
        .collect())
}
fn beta_headers(headers: &HeaderMap) -> Result<Vec<(&'static str, String)>, ApiError> {
    let mut result = Vec::new();
    for name in ["anthropic-beta", "openai-beta"] {
        if headers.get_all(name).iter().count() > 1 {
            return Err(ApiError::bad_request("native_model_invalid_beta_header"));
        }
        if let Some(value) = headers.get(name) {
            let value = value
                .to_str()
                .map_err(|_| ApiError::bad_request("native_model_invalid_beta_header"))?;
            if value.is_empty()
                || value.len() > 1024
                || !value.is_ascii()
                || value.split(',').any(|flag| {
                    let flag = flag.trim_matches(' ');
                    flag.is_empty()
                        || !flag.bytes().all(|b| {
                            b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'=')
                        })
                })
            {
                return Err(ApiError::bad_request("native_model_invalid_beta_header"));
            }
            result.push((name, value.to_owned()));
        }
    }
    Ok(result)
}
fn request(
    builder: reqwest::RequestBuilder,
    provider: &str,
    key: &str,
) -> Result<reqwest::RequestBuilder, ApiError> {
    if provider == "claude" {
        let mut value = reqwest::header::HeaderValue::from_str(key)
            .map_err(|_| ApiError::unavailable("native_model_credential_invalid"))?;
        value.set_sensitive(true);
        Ok(builder
            .header("x-api-key", value)
            .header("anthropic-version", "2023-06-01"))
    } else {
        Ok(builder.bearer_auth(key))
    }
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ChatQuery {
    chat_id: String,
    #[serde(default)]
    connection_id: Option<String>,
    #[serde(default)]
    authority_epoch: Option<i64>,
}
pub(super) async fn bind_chat(
    state: &AppState,
    access: &Access,
    organization: &str,
    chat: &str,
) -> Result<(), ApiError> {
    if access.owner_id != format!("organization:{organization}")
        || !matches!(&access.scope,access::Scope::Organization{organization_id} if organization_id==organization)
    {
        return Err(ApiError::forbidden("native_chat_scope_mismatch"));
    }
    if chat.is_empty()
        || chat.len() > 200
        || !chat
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':'))
    {
        return Err(ApiError::bad_request("invalid_native_chat_identity"));
    }
    let member = access
        .membership
        .as_ref()
        .filter(|m| !m.id.is_empty())
        .ok_or_else(|| ApiError::forbidden("native_chat_membership_required"))?;
    let pool = state
        .store
        .workspace_writer
        .as_ref()
        .ok_or_else(|| ApiError::unavailable("workspace_writes_disabled"))?;
    let mut tx = pool.begin().await?;
    sqlx::query("INSERT INTO zuse_workspace_native_chats(organization_id,creator_user_id,chat_id,creator_membership_id,created_at) VALUES($1,$2,$3,$4,$5) ON CONFLICT DO NOTHING").bind(organization).bind(&access.actor.account_id).bind(chat).bind(&member.id).bind(chrono::Utc::now().timestamp_millis()).execute(&mut *tx).await?;
    let creator:String=sqlx::query_scalar("SELECT creator_membership_id FROM zuse_workspace_native_chats WHERE organization_id=$1 AND creator_user_id=$2 AND chat_id=$3 FOR SHARE").bind(organization).bind(&access.actor.account_id).bind(chat).fetch_one(&mut *tx).await?;
    if creator != member.id {
        return Err(ApiError::forbidden("native_chat_membership_changed"));
    }
    tx.commit().await?;
    Ok(())
}
async fn infer(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((organization, provider, op)): Path<(String, String, String)>,
    Query(chat): Query<ChatQuery>,
    Json(body): Json<Value>,
) -> Result<Response, ApiError> {
    let upstream = if provider.starts_with("custom-") {
        ""
    } else {
        target(&provider, &op)?
    };
    infer_to(
        state,
        headers,
        organization,
        provider,
        op,
        chat,
        body,
        upstream,
    )
    .await
}
// Production callers pass only target()'s fixed URL; tests may supply a loopback server.
async fn infer_to(
    state: AppState,
    headers: HeaderMap,
    organization: String,
    provider: String,
    op: String,
    chat: ChatQuery,
    body: Value,
    upstream: &str,
) -> Result<Response, ApiError> {
    if !provider.starts_with("custom-") {
        target(&provider, &op)?;
    }

    let headers = scoped(headers, &organization)?;
    let access = authorize(&state, &headers).await?;
    let runtime = proxy_claims(&state, &headers).await?;
    if let Some((_, claims)) = &runtime {
        if claims["task"] != chat.chat_id {
            return Err(ApiError::forbidden("model_proxy_chat_mismatch"));
        }
    } else {
        bind_chat(&state, &access, &organization, &chat.chat_id).await?;
    }
    let control = state
        .store
        .connections
        .as_ref()
        .ok_or_else(|| ApiError::unavailable("cloud_agent_connection_writes_disabled"))?
        .clone();
    let model = body["model"]
        .as_str()
        .filter(|m| !m.is_empty())
        .ok_or_else(|| ApiError::bad_request("native_model_required"))?
        .to_owned();
    let binding = if let Some((_, claims)) = runtime {
        let binding = control
            .proxy_bindings(&access.actor.account_id, &access.owner_id)
            .await?
            .into_iter()
            .find(|b| {
                Some(b.id.as_str()) == claims["connection"].as_str()
                    && Some(b.owner.as_str()) == claims["connectionOwner"].as_str()
                    && Some(b.agent.as_str()) == claims["provider"].as_str()
            })
            .ok_or_else(|| ApiError::forbidden("model_proxy_connection_changed"))?;
        if !super::workspace_model_controls::model_allowed(
            &control.pool,
            &access.owner_id,
            &binding.owner,
            &binding.id,
            &model,
        )
        .await?
        {
            return Err(ApiError::forbidden("workspace_model_restricted"));
        }
        binding
    } else {
        control
            .resolve_proxy(
                &access.actor.account_id,
                &access.owner_id,
                &provider,
                &model,
            )
            .await?
    };
    let owner = binding.owner;
    let id = binding.id;
    if chat
        .connection_id
        .as_deref()
        .is_some_and(|selected| selected != id)
        || chat
            .authority_epoch
            .is_some_and(|epoch| epoch != binding.epoch)
        || (binding.endpoint.is_some() && chat.authority_epoch.is_none())
    {
        return Err(ApiError::conflict("native_model_connection_changed"));
    }
    let (client, url) = if let Some(endpoint) = binding.endpoint.as_deref() {
        if binding.protocol.as_deref() != Some(op.as_str())
            && !(op == "count-tokens" && binding.protocol.as_deref() == Some("messages"))
        {
            return Err(ApiError::bad_request("invalid_native_model_operation"));
        }
        super::workspace_model_controls::gateway(endpoint, &op).await?
    } else {
        (http()?, upstream.to_owned())
    };
    let agent = binding.agent;
    let credential = control.native_api_key(&owner, &id, &agent).await?;
    let epoch = credential.authority_epoch;
    if epoch != binding.epoch {
        return Err(ApiError::conflict("native_model_connection_changed"));
    }
    let mut outgoing = request(
        client.post(url),
        if matches!(op.as_str(), "messages" | "count-tokens") {
            "claude"
        } else {
            "other"
        },
        &credential.secret,
    )?;
    for (name, value) in beta_headers(&headers)? {
        outgoing = outgoing.header(name, value);
    }
    let send = outgoing.json(&body).send();
    let original_membership = access.membership.as_ref().map(|m| m.id.clone());
    let response = await_upstream(send, || async {
        match authorize(&state, &headers).await {
            Ok(current)
                if current.membership.as_ref().map(|m| m.id.clone()) == original_membership =>
            {
                control
                    .native_api_key(&owner, &id, &agent)
                    .await
                    .is_ok_and(|key| key.authority_epoch == epoch)
                    && super::workspace_model_controls::model_allowed(
                        &control.pool,
                        &access.owner_id,
                        &owner,
                        &id,
                        &model,
                    )
                    .await
                    .unwrap_or(false)
            }
            _ => false,
        }
    })
    .await?;
    let response = accepted_upstream(response)?;
    let membership_id = access.membership.as_ref().map(|m| m.id.clone());
    let refreshed = authorize(&state, &headers).await?;
    if refreshed.actor.account_id != access.actor.account_id
        || refreshed.membership.as_ref().map(|m| m.id.clone()) != membership_id
        || control
            .native_api_key(&owner, &id, &agent)
            .await?
            .authority_epoch
            != epoch
    {
        return Err(ApiError::forbidden("native_model_authority_changed"));
    }
    let content_type = response
        .headers()
        .get("content-type")
        .and_then(|h| h.to_str().ok())
        .filter(|h| h.starts_with("text/event-stream") || h.starts_with("application/json"))
        .unwrap_or("application/json")
        .to_owned();
    let source = response
        .bytes_stream()
        .map(|chunk| chunk.map_err(|_| std::io::Error::other("native_model_stream_interrupted")))
        .boxed();
    let workspace = access.owner_id.clone();
    let stream = leased_stream(
        source,
        move || {
            let state = state.clone();
            let headers = headers.clone();
            let control = control.clone();
            let owner = owner.clone();
            let id = id.clone();
            let agent = agent.clone();
            let model = model.clone();
            let workspace = workspace.clone();
            let membership_id = membership_id.clone();
            async move {
                match authorize(&state, &headers).await {
                    Ok(current)
                        if current.membership.as_ref().map(|m| m.id.clone()) == membership_id =>
                    {
                        control
                            .native_api_key(&owner, &id, &agent)
                            .await
                            .is_ok_and(|key| key.authority_epoch == epoch)
                            && super::workspace_model_controls::model_allowed(
                                &control.pool,
                                &workspace,
                                &owner,
                                &id,
                                &model,
                            )
                            .await
                            .unwrap_or(false)
                    }
                    _ => false,
                }
            }
        },
        Duration::from_secs(5),
    );
    Ok((
        [
            (header::CONTENT_TYPE, content_type),
            (header::CACHE_CONTROL, "no-store".into()),
        ],
        axum::body::Body::from_stream(stream),
    )
        .into_response())
}
fn accepted_upstream(response: reqwest::Response) -> Result<reqwest::Response, ApiError> {
    if !response.status().is_success() {
        return Err(ApiError::new(
            if response.status().is_client_error() {
                axum::http::StatusCode::BAD_REQUEST
            } else {
                axum::http::StatusCode::BAD_GATEWAY
            },
            "native_model_upstream_rejected",
        ));
    }
    Ok(response)
}
async fn await_upstream<F, V, A>(send: F, mut valid: V) -> Result<reqwest::Response, ApiError>
where
    F: std::future::Future<Output = Result<reqwest::Response, reqwest::Error>>,
    V: FnMut() -> A,
    A: std::future::Future<Output = bool>,
{
    let mut lease = tokio::time::interval(Duration::from_secs(5));
    lease.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let deadline = tokio::time::sleep(Duration::from_secs(120));
    tokio::pin!(send, deadline);
    loop {
        tokio::select! {
            _=lease.tick()=>if !tokio::time::timeout(Duration::from_secs(10),valid()).await.unwrap_or(false){return Err(ApiError::forbidden("native_model_authority_expired"))},
            response=&mut send=>return response.map_err(|_|ApiError::unavailable("native_model_upstream_unavailable")),
            _=&mut deadline=>return Err(ApiError::unavailable("native_model_upstream_header_timeout")),
        }
    }
}
fn leased_stream<S, V, F>(
    source: S,
    valid: V,
    lease: Duration,
) -> impl futures::Stream<Item = Result<Bytes, std::io::Error>>
where
    S: futures::Stream<Item = Result<Bytes, std::io::Error>> + Unpin + Send + 'static,
    V: FnMut() -> F + Send + 'static,
    F: std::future::Future<Output = bool> + Send + 'static,
{
    let mut interval = tokio::time::interval(lease);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    futures::stream::unfold(
        (source, interval, false, valid),
        |(mut source, mut interval, closed, mut valid)| async move {
            if closed {
                return None;
            }
            loop {
                tokio::select! {
                    _=interval.tick()=>if !tokio::time::timeout(Duration::from_secs(10),valid()).await.unwrap_or(false) {return Some((Err(std::io::Error::other("native_model_authority_expired")),(source,interval,true,valid)))} ,
                    chunk=source.next()=>return chunk.map(|chunk|{let closed=chunk.is_err();(chunk,(source,interval,closed,valid))}),
                }
            }
        },
    )
}
#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn authority_revocation_closes_a_silent_upstream_without_waiting_for_chunks() {
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };
        let checks = Arc::new(AtomicUsize::new(0));
        let observed = checks.clone();
        let stream = leased_stream(
            futures::stream::pending::<Result<Bytes, std::io::Error>>(),
            move || {
                let checks = checks.clone();
                async move { checks.fetch_add(1, Ordering::SeqCst) == 0 }
            },
            Duration::from_millis(10),
        );
        futures::pin_mut!(stream);
        let item = tokio::time::timeout(Duration::from_secs(1), stream.next())
            .await
            .unwrap()
            .unwrap();
        assert!(item.is_err());
        assert!(observed.load(Ordering::SeqCst) >= 2);
        assert!(stream.next().await.is_none());
    }
    #[tokio::test]
    async fn client_cancellation_drops_upstream_immediately() {
        use std::sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        };
        struct Pending(Arc<AtomicBool>);
        impl futures::Stream for Pending {
            type Item = Result<Bytes, std::io::Error>;
            fn poll_next(
                self: std::pin::Pin<&mut Self>,
                _: &mut std::task::Context<'_>,
            ) -> std::task::Poll<Option<Self::Item>> {
                std::task::Poll::Pending
            }
        }
        impl Drop for Pending {
            fn drop(&mut self) {
                self.0.store(true, Ordering::SeqCst);
            }
        }
        let dropped = Arc::new(AtomicBool::new(false));
        let stream = leased_stream(
            Pending(dropped.clone()),
            || async { true },
            Duration::from_secs(5),
        );
        drop(stream);
        assert!(dropped.load(Ordering::SeqCst));
    }
    #[tokio::test]
    async fn upstream_http_error_never_forwards_echoed_key_or_sensitive_headers() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        let task = tokio::spawn(async move {
            axum::serve(
                listener,
                Router::new().route(
                    "/",
                    get(|| async {
                        (
                            axum::http::StatusCode::BAD_REQUEST,
                            [
                                ("set-cookie", "fixture-secret"),
                                ("www-authenticate", "fixture-secret"),
                            ],
                            "provider echoed fixture-secret",
                        )
                    }),
                ),
            )
            .await
            .unwrap()
        });
        let response = http().unwrap().get(url).send().await.unwrap();
        let error = accepted_upstream(response).unwrap_err().into_response();
        assert!(!error.headers().contains_key("set-cookie"));
        assert!(!error.headers().contains_key("www-authenticate"));
        let body = axum::body::to_bytes(error.into_body(), 4096).await.unwrap();
        assert!(!String::from_utf8_lossy(&body).contains("fixture-secret"));
        task.abort();
    }
    #[tokio::test]
    #[ignore = "requires explicit isolated localhost PostgreSQL"]
    async fn native_chat_binding_is_workspace_user_and_membership_private() {
        let url = std::env::var("ZUSE_CLOUD_TEST_DATABASE_URL").unwrap();
        assert!(matches!(
            reqwest::Url::parse(&url).unwrap().host_str(),
            Some("127.0.0.1" | "localhost")
        ));
        let admin = sqlx::PgPool::connect(&url).await.unwrap();
        let schema = format!("native_chats_{}", uuid::Uuid::new_v4().simple());
        sqlx::raw_sql(&format!("CREATE SCHEMA {schema}"))
            .execute(&admin)
            .await
            .unwrap();
        let mut url = reqwest::Url::parse(&url).unwrap();
        url.query_pairs_mut()
            .append_pair("options", &format!("-csearch_path={schema}"));
        let pool = sqlx::PgPool::connect(url.as_str()).await.unwrap();
        sqlx::raw_sql(include_str!(
            "../../migrations/0067_workspace_memberships.sql"
        ))
        .execute(&pool)
        .await
        .unwrap();
        struct Identity;
        #[async_trait::async_trait]
        impl crate::auth::Identity for Identity {
            async fn verify(&self, _: &str) -> Result<crate::auth::Principal, ApiError> {
                unreachable!()
            }
            async fn membership(
                &self,
                _: &str,
                _: &str,
            ) -> Result<crate::auth::Membership, ApiError> {
                unreachable!()
            }
        }
        let state = AppState {
            store: crate::store::Store::from_pool(pool.clone()),
            identity: std::sync::Arc::new(Identity),
            organizations_enabled: true,
            organization_ids: std::sync::Arc::new(vec![]),
            runtime: None,
            gateway: std::sync::Arc::new(crate::gateway::Hub::default()),
        };
        let access = |org: &str, user: &str, member: &str| Access {
            actor: crate::auth::Principal {
                account_id: user.into(),
            },
            scope: access::Scope::Organization {
                organization_id: org.into(),
            },
            owner_id: format!("organization:{org}"),
            membership: Some(crate::auth::Membership {
                id: member.into(),
                user_id: user.into(),
                organization_id: org.into(),
                status: "active".into(),
                role: crate::auth::MembershipRole {
                    slug: "member".into(),
                },
            }),
        };
        bind_chat(
            &state,
            &access("team", "alice", "membership-one"),
            "team",
            "chat",
        )
        .await
        .unwrap();
        bind_chat(
            &state,
            &access("team", "alice", "membership-one"),
            "team",
            "chat",
        )
        .await
        .unwrap();
        assert_eq!(
            bind_chat(
                &state,
                &access("team", "alice", "membership-new"),
                "team",
                "chat"
            )
            .await
            .unwrap_err()
            .code,
            "native_chat_membership_changed"
        );
        bind_chat(
            &state,
            &access("team", "bob", "membership-bob"),
            "team",
            "chat",
        )
        .await
        .unwrap();
        bind_chat(
            &state,
            &access("other", "alice", "membership-other"),
            "other",
            "chat",
        )
        .await
        .unwrap();
        assert!(
            bind_chat(
                &state,
                &access("team", "alice", "membership-one"),
                "other",
                "chat"
            )
            .await
            .is_err()
        );
        pool.close().await;
        sqlx::raw_sql(&format!("DROP SCHEMA {schema} CASCADE"))
            .execute(&admin)
            .await
            .unwrap();
        admin.close().await;
    }
    #[test]
    fn destinations_cannot_be_selected_by_caller() {
        assert!(target("claude", "responses").is_err());
        assert!(target("https://evil.invalid", "messages").is_err());
        assert!(target("codex", "../messages").is_err());
        assert_eq!(
            target("grok", "chat-completions").unwrap(),
            "https://api.x.ai/v1/chat/completions"
        );
    }
    #[test]
    fn only_bounded_ascii_beta_flags_are_forwarded() {
        let mut headers = HeaderMap::new();
        headers.insert(
            "anthropic-beta",
            HeaderValue::from_static("claude-code-2025-02-19, interleaved-thinking-2025-05-14"),
        );
        headers.insert("openai-beta", HeaderValue::from_static("responses=v1"));
        headers.insert("cookie", HeaderValue::from_static("private"));
        headers.insert("authorization", HeaderValue::from_static("Bearer private"));
        let selected = beta_headers(&headers).unwrap();
        assert_eq!(selected.len(), 2);
        assert!(
            selected
                .iter()
                .all(|(n, _)| matches!(*n, "anthropic-beta" | "openai-beta"))
        );
        for value in [
            "",
            ",",
            "flag;authorization=secret",
            "flag\tvalue",
            "flag,,other",
        ] {
            let mut h = HeaderMap::new();
            h.insert(
                "anthropic-beta",
                HeaderValue::from_bytes(value.as_bytes()).unwrap(),
            );
            assert!(beta_headers(&h).is_err());
        }
        let mut h = HeaderMap::new();
        h.insert(
            "openai-beta",
            HeaderValue::from_str(&"a".repeat(1025)).unwrap(),
        );
        assert!(beta_headers(&h).is_err());
        h.insert("openai-beta", HeaderValue::from_bytes(&[255]).unwrap());
        assert!(beta_headers(&h).is_err());
        headers.append("openai-beta", HeaderValue::from_static("other=v1"));
        assert!(beta_headers(&headers).is_err());
    }
    #[test]
    fn path_scope_rejects_conflicting_or_duplicate_headers() {
        let mut h = HeaderMap::new();
        h.insert(
            "x-zuse-workspace",
            HeaderValue::from_static("organization:other"),
        );
        assert!(scoped(h, "team").is_err());
        assert!(scoped(HeaderMap::new(), "../../other").is_err());
        let h = scoped(HeaderMap::new(), "team").unwrap();
        assert_eq!(h["x-zuse-workspace"], "organization:team");
    }
    #[test]
    fn catalog_excludes_nontext_and_unsafe_identifiers() {
        let rows=model_rows("codex",&json!({"data":[{"id":"gpt-example"},{"id":"gpt-image-1"},{"id":"gpt-../../evil"},{"id":"text-embedding-3"}]})).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["id"], "gpt-example");
    }
}
