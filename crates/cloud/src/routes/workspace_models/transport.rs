use super::*;

// Production callers pass only target()'s fixed URL; tests may supply a loopback server.
pub(super) async fn infer_to(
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
        let binding = control.resolve_bound_proxy(&access, &claims).await?;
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
pub(super) fn accepted_upstream(
    response: reqwest::Response,
) -> Result<reqwest::Response, ApiError> {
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
pub(super) async fn await_upstream<F, V, A>(
    send: F,
    mut valid: V,
) -> Result<reqwest::Response, ApiError>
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
pub(super) fn leased_stream<S, V, F>(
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
