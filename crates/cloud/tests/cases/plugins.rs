use super::*;
use axum::{
    Json,
    extract::State,
    http::HeaderMap,
    response::{IntoResponse, Response},
    routing::{get, post},
};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use zuse_cloud::{
    crypto::MasterKey,
    plugins::{PluginConfig, PluginControl, egress::Policy},
};

#[derive(Clone, Default)]
struct Provider {
    origin: String,
    calls: Arc<AtomicUsize>,
    tokens: Arc<AtomicUsize>,
    reject_refresh: Arc<AtomicBool>,
    fail_calls: Arc<AtomicBool>,
    short_lived: Arc<AtomicBool>,
    transient_refresh: Arc<AtomicBool>,
    invalid_init: Arc<AtomicBool>,
    invalid_output: Arc<AtomicUsize>,
    invalid_output_schema: Arc<AtomicBool>,
    looping_catalog: Arc<AtomicBool>,
    catalog_size: Arc<AtomicUsize>,
    catalog_bytes: Arc<AtomicUsize>,
    requests: Arc<AtomicUsize>,
    revocations: Arc<AtomicUsize>,
    require_refresh: Arc<AtomicBool>,
    omit_refresh_token: Arc<AtomicBool>,
    block_refresh: Arc<AtomicBool>,
    refresh_started: Arc<tokio::sync::Notify>,
    release_refresh: Arc<tokio::sync::Notify>,
    block_list: Arc<AtomicBool>,
    list_started: Arc<tokio::sync::Notify>,
    release_list: Arc<tokio::sync::Notify>,
    streams: Arc<
        std::sync::Mutex<
            std::collections::HashMap<String, tokio::sync::mpsc::UnboundedSender<String>>,
        >,
    >,
}
async fn rpc(
    State(provider): State<Provider>,
    headers: HeaderMap,
    Json(input): Json<Value>,
) -> Response {
    provider.requests.fetch_add(1, Ordering::SeqCst);
    let authorization = headers
        .get("authorization")
        .and_then(|h| h.to_str().ok())
        .unwrap_or_default();
    if provider.reject_refresh.load(Ordering::SeqCst)
        || provider.require_refresh.load(Ordering::SeqCst)
        || !(authorization == "Bearer fixture-secret"
            || authorization.starts_with("Bearer fixture-secret-"))
    {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    if input.get("id").is_none() {
        return StatusCode::ACCEPTED.into_response();
    }
    let result = match input["method"].as_str().unwrap_or_default() {
        "initialize" => {
            if provider.invalid_init.load(Ordering::SeqCst) {
                return Json(json!({"jsonrpc":"2.0","id":input["id"],"result":{}})).into_response();
            }
            json!({"protocolVersion":"2025-06-18", "capabilities":{"tools":{}}, "serverInfo":{"name":"fixture", "version":"1"}})
        }
        "tools/list" => {
            if provider.block_list.load(Ordering::SeqCst) {
                provider.list_started.notify_one();
                provider.release_list.notified().await;
            }
            let count = provider.catalog_size.load(Ordering::SeqCst).max(1);
            let tools:Vec<_>=(0..count).map(|i|json!({"name":if count==1{"echo".to_owned()}else{format!("t{i:04}")},"description":if provider.catalog_bytes.load(Ordering::SeqCst)>0 {"x".repeat(provider.catalog_bytes.load(Ordering::SeqCst))}else{"Echo test".into()},"inputSchema":{"type":"object","required":["n"],"properties":{"n":{"type":"integer"}}},"outputSchema":{"type":"object","required":["value"],"properties":{"value":{"type":"string"}}},"annotations":{"readOnlyHint":false}})).collect();
            let mut tools = tools;
            if provider.invalid_output_schema.load(Ordering::SeqCst) {
                tools[0]["outputSchema"] =
                    json!({"type":"object","properties":{"value":{"$ref":"#/missing"}}});
            }
            let mut page = json!({"tools":tools});
            if provider.looping_catalog.load(Ordering::SeqCst) {
                page["nextCursor"] = json!("same");
            }
            page
        }
        "tools/call" => {
            provider.calls.fetch_add(1, Ordering::SeqCst);
            if provider.fail_calls.load(Ordering::SeqCst) {
                return StatusCode::BAD_GATEWAY.into_response();
            }
            if provider.invalid_output.load(Ordering::SeqCst) == 1 {
                json!({"content":"invalid-content","structuredContent":{"value":23}})
            } else if provider.invalid_output.load(Ordering::SeqCst) == 2 {
                json!({"content":[{"type":"text","text":"executed"}],"structuredContent":{"value":23}})
            } else {
                json!({"content":[{"type":"text","text":"executed"}],"structuredContent":{"value":"executed"},"isError":false})
            }
        }
        _ => json!({}),
    };
    Json(json!({"jsonrpc":"2.0", "id":input["id"], "result":result})).into_response()
}
async fn resource(State(p): State<Provider>) -> Json<Value> {
    Json(
        json!({"resource": format!("{}/mcp",p.origin), "authorization_servers":[p.origin], "scopes_supported":["read"]}),
    )
}
async fn metadata(State(p): State<Provider>) -> Json<Value> {
    Json(
        json!({"issuer":p.origin,"authorization_endpoint":format!("{}/authorize",p.origin),"token_endpoint":format!("{}/token",p.origin),"registration_endpoint":format!("{}/register",p.origin),"code_challenge_methods_supported":["S256"],"token_endpoint_auth_methods_supported":["none"],"authorization_response_iss_parameter_supported":true,"revocation_endpoint":format!("{}/revoke",p.origin)}),
    )
}
async fn token(State(p): State<Provider>) -> Response {
    let issued = p.tokens.fetch_add(1, Ordering::SeqCst);
    if p.transient_refresh.load(Ordering::SeqCst) {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    if p.reject_refresh.load(Ordering::SeqCst) {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"invalid_grant"})),
        )
            .into_response();
    }
    if issued > 0 && p.block_refresh.load(Ordering::SeqCst) {
        p.refresh_started.notify_one();
        p.release_refresh.notified().await;
    }
    p.require_refresh.store(false, Ordering::SeqCst);
    let mut value = json!({"access_token":format!("fixture-secret-{issued}"),"token_type":"Bearer","expires_in":if p.omit_refresh_token.load(Ordering::SeqCst)||p.short_lived.load(Ordering::SeqCst){30}else if issued==0{1}else{3600}});
    if !p.omit_refresh_token.load(Ordering::SeqCst) {
        value["refresh_token"] = json!(format!("refresh-secret-{issued}"));
    }
    Json(value).into_response()
}
async fn revoke(State(p): State<Provider>) -> Json<Value> {
    p.revocations.fetch_add(1, Ordering::SeqCst);
    Json(json!({}))
}
struct SseLifetime {
    provider: Provider,
    id: String,
}
impl Drop for SseLifetime {
    fn drop(&mut self) {
        self.provider.streams.lock().unwrap().remove(&self.id);
    }
}
async fn legacy_sse(State(provider): State<Provider>, headers: HeaderMap) -> Response {
    if headers.get("authorization").and_then(|h| h.to_str().ok()) != Some("Bearer fixture-secret") {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let id = Uuid::new_v4().to_string();
    let (sender, receiver) = tokio::sync::mpsc::unbounded_channel();
    sender
        .send(format!(
            "event: endpoint\ndata: {}/sse/messages?sid={id}\n\n",
            provider.origin
        ))
        .unwrap();
    provider.streams.lock().unwrap().insert(id.clone(), sender);
    let lifetime = SseLifetime { provider, id };
    let stream = futures::stream::unfold(
        (receiver, lifetime),
        |(mut receiver, lifetime)| async move {
            receiver.recv().await.map(|event| {
                (
                    Ok::<_, std::convert::Infallible>(event),
                    (receiver, lifetime),
                )
            })
        },
    );
    let mut response = Response::new(Body::from_stream(stream));
    response
        .headers_mut()
        .insert("content-type", "text/event-stream".parse().unwrap());
    response
}
async fn legacy_message(
    State(provider): State<Provider>,
    axum::extract::Query(query): axum::extract::Query<std::collections::HashMap<String, String>>,
    headers: HeaderMap,
    Json(input): Json<Value>,
) -> Response {
    let response = rpc(State(provider.clone()), headers, Json(input.clone())).await;
    if input.get("id").is_some() && response.status() == StatusCode::OK {
        let bytes = to_bytes(response.into_body(), 2_000_000).await.unwrap();
        if let Some(sender) = query
            .get("sid")
            .and_then(|id| provider.streams.lock().unwrap().get(id).cloned())
        {
            let _ = sender.send(format!(
                "event: message\ndata: {}\n\n",
                String::from_utf8_lossy(&bytes)
            ));
        }
    }
    StatusCode::ACCEPTED.into_response()
}
async fn send(
    app: &Router,
    path: &str,
    actor: &str,
    scope: &str,
    input: Value,
) -> (StatusCode, Value) {
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(path)
                .header("authorization", format!("Bearer {actor}"))
                .header("x-zuse-workspace", scope)
                .header("content-type", "application/json")
                .header("accept", "application/json, text/event-stream")
                .body(Body::from(input.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let body = to_bytes(response.into_body(), 2_000_000).await.unwrap();
    (status, serde_json::from_slice(&body).unwrap())
}

#[tokio::test]
#[ignore = "requires isolated localhost PostgreSQL"]
async fn native_plugins_store_credentials_execute_and_isolate_tenants() {
    credentials_execute_and_isolate(false).await;
}

async fn credentials_execute_and_isolate(listen: bool) {
    let (admin, pool, schema) = fixture().await;
    sqlx::raw_sql(zuse_cloud::plugins::MIGRATION)
        .execute(&pool)
        .await
        .unwrap();
    // Migration is safe to apply twice.
    sqlx::raw_sql(zuse_cloud::plugins::MIGRATION)
        .execute(&pool)
        .await
        .unwrap();
    PluginControl::migrate(&pool, &MasterKey::parse(&B64.encode([73; 32])).unwrap())
        .await
        .unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let p = Provider {
        origin: format!("http://{}", listener.local_addr().unwrap()),
        calls: Arc::new(AtomicUsize::new(0)),
        tokens: Arc::new(AtomicUsize::new(0)),
        reject_refresh: Arc::new(AtomicBool::new(false)),
        fail_calls: Arc::new(AtomicBool::new(false)),
        ..Default::default()
    };
    let upstream = Router::new()
        .route("/mcp", post(rpc))
        .route("/sse", get(legacy_sse))
        .route("/sse/messages", post(legacy_message))
        .route("/.well-known/oauth-protected-resource/mcp", get(resource))
        .route("/.well-known/oauth-authorization-server", get(metadata))
        .route(
            "/register",
            post(|| async {
                Json(json!({"client_id":"fixture-client","token_endpoint_auth_method":"none"}))
            }),
        )
        .route("/token", post(token))
        .route("/revoke", post(revoke))
        .with_state(p.clone());
    let task = tokio::spawn(async move { axum::serve(listener, upstream).await.unwrap() });
    let host = PluginControl::from_pool(pool.clone(), configuration()).unwrap();
    if listen {
        let wakeups = zuse_cloud::db::wake::Wakeups::listen_with(schema_connection(&schema).await)
            .await
            .unwrap();
        host.attach_wakeups(wakeups).await;
    }
    let signing = ed25519_dalek::SigningKey::from_bytes(&[74; 32]);
    let jwk = json!({"kty":"OKP","crv":"Ed25519","d":B64.encode([74;32]),"x":B64.encode(signing.verifying_key().as_bytes())});
    let runtime = Arc::new(zuse_cloud::runtime::RuntimeControl::from_pool(
        pool.clone(),
        MasterKey::parse(&B64.encode([75; 32])).unwrap(),
        zuse_cloud::tickets::TicketSigner::from_jwk(&jwk.to_string(), "https://api.test.example")
            .unwrap(),
    ));
    let app = router(
        AppState {
            store: Store::from_pool(pool.clone()).with_plugin_control(host.clone()),
            identity: Arc::new(TestIdentity),
            organizations_enabled: true,
            organization_ids: Arc::new(vec!["org-team".into()]),
            runtime: Some(runtime),
            gateway: Arc::new(zuse_cloud::gateway::Hub::default()),
        },
        vec![],
    );
    let tenant = "personal:user-alice";
    let add = json!({"action":"addServer","tenantId":tenant,"requestId":Uuid::new_v4().to_string(),"name":"Fixture","url":format!("{}/mcp",p.origin),"apiKey":{"header":"Authorization","value":"Bearer fixture-secret"}});
    let (status, attempt) = send(&app, "/v1/plugins", "alice", "personal", add.clone()).await;
    assert_eq!(status, StatusCode::OK, "{attempt}");
    assert_eq!(attempt["state"], "connected", "{attempt}");
    assert_eq!(
        send(&app, "/v1/plugins", "alice", "personal", add).await.1,
        attempt,
        "idempotent create"
    );
    let connection = attempt["connectionId"].as_str().unwrap();
    let sealed: String = sqlx::query_scalar(
        "SELECT executor_ref FROM zuse_plugin_connections WHERE tenant_id=$1 AND connection_id=$2",
    )
    .bind(tenant)
    .bind(connection)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(!sealed.contains("fixture-secret"));
    let (status, found) = send(
        &app,
        "/v1/plugins/tools",
        "alice",
        "personal",
        json!({"action":"search","query":"echo"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{found}");
    let address = found[0]["address"].as_str().unwrap();
    let call = json!({"action":"call","address":address,"arguments":{"n":1}});
    let (status, result) = send(&app, "/v1/plugins/tools", "alice", "personal", call.clone()).await;
    assert_eq!(status, StatusCode::OK, "{result}");
    assert_eq!(result["content"][0]["text"], "executed");
    assert_ne!(
        send(&app, "/v1/plugins/tools", "bob", "personal", call.clone())
            .await
            .0,
        StatusCode::OK
    );
    assert_eq!(p.calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        send(
            &app,
            "/v1/plugins",
            "bob",
            "personal",
            json!({"action":"list","tenantId":tenant})
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(send(&app,"/v1/plugins","alice","personal",json!({"action":"setEnabled","tenantId":tenant,"connectionId":connection,"enabled":false})).await.0,StatusCode::OK);
    assert_ne!(
        send(&app, "/v1/plugins/tools", "alice", "personal", call)
            .await
            .0,
        StatusCode::OK
    );
    let org_path = "/v1/organization-workspaces/org-team/v1/plugins";
    assert_eq!(
        send(
            &app,
            org_path,
            "member",
            "organization:org-team",
            json!({"action":"list","tenantId":"organization:org-team"})
        )
        .await
        .1["canManage"],
        false
    );
    assert_eq!(send(&app,org_path,"member","organization:org-team",json!({"action":"disconnect","tenantId":"organization:org-team","connectionId":connection})).await.0,StatusCode::FORBIDDEN);
    assert_eq!(
        send(
            &app,
            org_path,
            "admin",
            "personal",
            json!({"action":"list"})
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        send(
            &app,
            org_path,
            "admin",
            "organization:org-team",
            json!({"action":"list","tenantId":tenant})
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );

    // No supplied key makes the fixture challenge OAuth; redeem the callback ticket once.
    let (status,oauth)=send(&app,"/v1/plugins","alice","personal",json!({"action":"addServer","tenantId":tenant,"requestId":Uuid::new_v4().to_string(),"name":"OAuth fixture","url":format!("{}/mcp",p.origin),"returnTo":{"kind":"desktop","port":8976}})).await;
    assert_eq!(status, StatusCode::OK, "{oauth}");
    assert_eq!(oauth["state"], "pending", "{oauth}");
    let auth: reqwest::Url = oauth["authorizationUrl"].as_str().unwrap().parse().unwrap();
    let state = auth
        .query_pairs()
        .find(|(k, _)| k == "state")
        .unwrap()
        .1
        .into_owned();
    assert!(
        auth.query_pairs()
            .any(|(k, v)| k == "code_challenge_method" && v == "S256")
    );
    let query = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("state", &state)
        .append_pair("code", "fixture-code")
        .append_pair("iss", &p.origin)
        .finish();
    let target = host.callback(&query).await.unwrap();
    assert_eq!(target.port(), Some(8976));
    assert!(host.callback(&query).await.is_err(), "callback replay");
    let ticket = target
        .query_pairs()
        .find(|(k, _)| k == "plugin_ticket")
        .unwrap()
        .1
        .into_owned();
    let complete = json!({"action":"complete","tenantId":tenant,"ticket":ticket});
    assert_ne!(
        send(&app, "/v1/plugins", "bob", "personal", complete.clone())
            .await
            .0,
        StatusCode::OK
    );
    let (status, result) = send(&app, "/v1/plugins", "alice", "personal", complete.clone()).await;
    assert_eq!(status, StatusCode::OK, "{result}");
    assert_eq!(result["state"], "connected", "{result}");
    assert_ne!(
        send(&app, "/v1/plugins", "alice", "personal", complete)
            .await
            .0,
        StatusCode::OK
    );
    assert_eq!(p.tokens.load(Ordering::SeqCst), 1, "code exchanged once");
    let oauth_connection = result["connectionId"].as_str().unwrap();
    let (status, result) = send(
        &app,
        "/v1/plugins/tools",
        "alice",
        "personal",
        json!({"action":"search","query":"echo"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{result}");
    assert_eq!(
        p.tokens.load(Ordering::SeqCst),
        2,
        "SDK renewed short-lived grant"
    );
    let credentials: Vec<Vec<u8>> =
        sqlx::query_scalar("SELECT encrypted FROM executor_oauth_grants")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert!(!credentials.is_empty());
    assert!(
        credentials
            .iter()
            .all(|bytes| !String::from_utf8_lossy(bytes).contains("fixture-secret"))
    );

    // Runtime authentication derives its owner from the fenced workspace, ignoring tenant headers.
    use sha2::{Digest, Sha256};
    let runtime_hash: String = Sha256::digest(b"runtime-fixture")
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let at = chrono::Utc::now().timestamp_millis();
    sqlx::query("INSERT INTO zuse_rust_control_owners VALUES('workspace','ws-alice','rust',2,$1)")
        .bind(at)
        .execute(&pool)
        .await
        .unwrap();
    let config = json!({"runtimeGeneration":2,"runtimeRpcProtocol":"zuse-rpc-v1","runtimeCredentialExpiresAtMs":at+60_000,"runtimeBootstrapReceipt":{"workspaceId":"ws-alice","generation":2,"gatewayEpoch":2}});
    sqlx::query("UPDATE api_cloud_workspaces SET runtime_credential_hash=$1,request_config=$2,state='ready',desired_state='ready' WHERE workspace_id='ws-alice'").bind(runtime_hash).bind(&config).execute(&pool).await.unwrap();
    let runtime_path = "/v1/plugins/runtime/ws-alice/tools";
    let (status, list) = send(
        &app,
        runtime_path,
        "runtime-fixture",
        "organization:org-team",
        json!({"action":"list"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(
        list.as_array().unwrap().len(),
        1,
        "Only Alice's enabled OAuth connection"
    );
    assert_eq!(list[0]["connectionId"], oauth_connection);
    assert_eq!(
        send(
            &app,
            runtime_path,
            "alice",
            "personal",
            json!({"action":"list"})
        )
        .await
        .0,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        send(
            &app,
            "/v1/plugins/runtime/ws-bob/tools",
            "runtime-fixture",
            "personal",
            json!({"action":"list"})
        )
        .await
        .0,
        StatusCode::UNAUTHORIZED
    );
    sqlx::query("UPDATE api_cloud_workspaces SET request_config=jsonb_set(request_config,'{runtimeCredentialExpiresAtMs}',$1) WHERE workspace_id='ws-alice'").bind(json!(at-1)).execute(&pool).await.unwrap();
    assert_eq!(
        send(
            &app,
            runtime_path,
            "runtime-fixture",
            "personal",
            json!({"action":"list"})
        )
        .await
        .0,
        StatusCode::UNAUTHORIZED
    );
    sqlx::query("UPDATE api_cloud_workspaces SET request_config=$1,desired_state='deleted' WHERE workspace_id='ws-alice'").bind(config).execute(&pool).await.unwrap();
    assert_eq!(
        send(
            &app,
            runtime_path,
            "runtime-fixture",
            "personal",
            json!({"action":"list"})
        )
        .await
        .0,
        StatusCode::UNAUTHORIZED
    );

    // Schema can succeed while the next Call fails during fresh MCP setup.
    // Keep the safe evaluation details in the executor log, without a mutation.
    let address = format!(
        "tools.{}.user.{oauth_connection}.echo",
        oauth["pluginId"].as_str().unwrap()
    );
    let calls = p.calls.load(Ordering::SeqCst);
    let (status, result) = send(
        &app,
        "/v1/plugins/tools",
        "alice",
        "personal",
        json!({"action":"schema","address":address}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{result}");
    p.invalid_init.store(true, Ordering::SeqCst);
    let (_, result) = send(
        &app,
        "/v1/plugins/tools",
        "alice",
        "personal",
        json!({"action":"call","address":address,"arguments":{"n":1}}),
    )
    .await;
    assert_eq!(result["error"], "plugin_app_evaluation_failed", "{result}");
    assert_eq!(p.calls.load(Ordering::SeqCst), calls);
    p.invalid_init.store(false, Ordering::SeqCst);
    // Output validation failures instead map to ToolCallFailed in this SDK.
    p.invalid_output_schema.store(true, Ordering::SeqCst);
    let (status, result) = send(
        &app,
        "/v1/plugins/tools",
        "alice",
        "personal",
        json!({"action":"schema","address":address}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{result}");
    let (_, result) = send(
        &app,
        "/v1/plugins/tools",
        "alice",
        "personal",
        json!({"action":"call","address":address,"arguments":{"n":1}}),
    )
    .await;
    assert_eq!(result["error"], "plugin_tool_execution_failed", "{result}");
    assert_eq!(p.calls.load(Ordering::SeqCst), calls);
    p.invalid_output_schema.store(false, Ordering::SeqCst);
    // A valid schema with an invalid response fails after the provider ran.
    p.invalid_output.store(2, Ordering::SeqCst);
    let (_, result) = send(
        &app,
        "/v1/plugins/tools",
        "alice",
        "personal",
        json!({"action":"call","address":address,"arguments":{"n":1}}),
    )
    .await;
    assert_eq!(result["error"], "plugin_tool_execution_failed", "{result}");
    assert_eq!(p.calls.load(Ordering::SeqCst), calls + 1);
    p.invalid_output.store(0, Ordering::SeqCst);

    // A failure after the provider receives a mutation must not replay the call.
    p.fail_calls.store(true, Ordering::SeqCst);
    let calls = p.calls.load(Ordering::SeqCst);
    let address = format!(
        "tools.{}.user.{oauth_connection}.echo",
        oauth["pluginId"].as_str().unwrap()
    );
    let (status, result) = send(
        &app,
        "/v1/plugins/tools",
        "alice",
        "personal",
        json!({"action":"call","address":address,"arguments":{"n":1}}),
    )
    .await;
    assert_ne!(status, StatusCode::OK, "{result}");
    assert_eq!(
        p.calls.load(Ordering::SeqCst),
        calls + 1,
        "no mutation retries"
    );
    p.fail_calls.store(false, Ordering::SeqCst);

    p.reject_refresh.store(true, Ordering::SeqCst);
    // Discovery must publish the same reconnect state as a direct call.
    send(
        &app,
        "/v1/plugins/tools",
        "alice",
        "personal",
        json!({"action":"search","query":"echo"}),
    )
    .await;
    let discovered_state: String = sqlx::query_scalar(
        "SELECT state FROM zuse_plugin_connections WHERE tenant_id=$1 AND connection_id=$2",
    )
    .bind(tenant)
    .bind(oauth_connection)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(discovered_state, "needs-auth");
    sqlx::query("UPDATE zuse_plugin_connections SET state='connected' WHERE tenant_id=$1 AND connection_id=$2")
        .bind(tenant).bind(oauth_connection).execute(&pool).await.unwrap();

    assert_ne!(
        send(
            &app,
            "/v1/plugins/tools",
            "alice",
            "personal",
            json!({"action":"call","address":address,"arguments":{"n":1}})
        )
        .await
        .0,
        StatusCode::OK
    );
    let state: String = sqlx::query_scalar(
        "SELECT state FROM zuse_plugin_connections WHERE tenant_id=$1 AND connection_id=$2",
    )
    .bind(tenant)
    .bind(oauth_connection)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(state, "needs-auth");
    let (_,pending)=send(&app,"/v1/plugins","alice","personal",json!({"action":"connect","tenantId":tenant,"pluginId":oauth["pluginId"],"requestId":Uuid::new_v4().to_string(),"label":"Expires"})).await;
    assert_eq!(pending["state"], "pending", "{pending}");
    sqlx::query("UPDATE zuse_plugin_attempts SET expires_at=$1 WHERE attempt_id=$2")
        .bind(at - 1)
        .bind(pending["id"].as_str().unwrap())
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(host.sweep().await.unwrap(), 1);
    let (_, cancelled) = send(
        &app,
        "/v1/plugins",
        "alice",
        "personal",
        json!({"action":"poll","tenantId":tenant,"attemptId":pending["id"]}),
    )
    .await;
    assert_eq!(cancelled["state"], "cancelled");
    task.abort();
    pool.close().await;
    sqlx::raw_sql(&format!("DROP SCHEMA {schema} CASCADE"))
        .execute(&admin)
        .await
        .unwrap();
}

/// A separate connection on the test schema, standing in for another process.
async fn schema_connection(schema: &str) -> PgPool {
    let scope = schema.to_owned();
    PgPoolOptions::new()
        .max_connections(1)
        .after_connect(move |connection, _| {
            let scope = scope.clone();
            Box::pin(async move {
                sqlx::query(&format!("SET search_path = {scope}"))
                    .execute(connection)
                    .await?;
                Ok(())
            })
        })
        .connect(&std::env::var("ZUSE_CLOUD_TEST_DATABASE_URL").unwrap())
        .await
        .unwrap()
}

fn configuration() -> PluginConfig {
    PluginConfig {
        key: MasterKey::parse(&B64.encode([73; 32])).unwrap(),
        public_origin: "https://api.test.example".parse().unwrap(),
        app_origin: "https://app.test.example".parse().unwrap(),
        policy: Policy::Loopback,
    }
}

/// Personal and workspace plugins: sharing with a unique name, sign-in modes,
/// who may make a plugin personal or remove it, team chats that use only
/// workspace plugins, and a sharer leaving the workspace.
#[tokio::test]
#[ignore = "requires isolated localhost PostgreSQL"]
async fn native_plugins_share_with_workspace_and_keep_personal_plugins_out_of_team_chats() {
    let (admin_pool, pool, schema) = fixture().await;
    PluginControl::migrate(&pool, &configuration().key)
        .await
        .unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let p = Provider {
        origin: format!("http://{}", listener.local_addr().unwrap()),
        ..Default::default()
    };
    let upstream = Router::new().route("/mcp", post(rpc)).with_state(p.clone());
    let task = tokio::spawn(async move { axum::serve(listener, upstream).await.unwrap() });
    let host = PluginControl::from_pool(pool.clone(), configuration()).unwrap();
    let app = router(
        AppState {
            store: Store::from_pool(pool.clone()).with_plugin_control(host.clone()),
            identity: Arc::new(TestIdentity),
            organizations_enabled: true,
            organization_ids: Arc::new(vec!["org-team".into()]),
            runtime: None,
            gateway: Arc::new(zuse_cloud::gateway::Hub::default()),
        },
        vec!["https://app.test.example".parse().unwrap()],
    );
    let org = "organization:org-team";
    let org_path = "/v1/organization-workspaces/org-team/v1/plugins";
    let org_tools = "/v1/organization-workspaces/org-team/v1/plugins/tools";
    let key = json!({"header":"Authorization","value":"Bearer fixture-secret"});
    let add_personal = |actor: &'static str, name: &'static str| {
        let app = app.clone();
        let url = format!("{}/mcp", p.origin);
        let key = key.clone();
        async move {
            let tenant = format!("personal:user-{actor}");
            let (status, attempt) = send(&app, "/v1/plugins", actor, "personal", json!({"action":"addServer","tenantId":tenant,"requestId":Uuid::new_v4().to_string(),"name":name,"url":url,"apiKey":key})).await;
            assert_eq!(status, StatusCode::OK, "{attempt}");
            assert_eq!(attempt["state"], "connected", "{attempt}");
            attempt["connectionId"].as_str().unwrap().to_owned()
        }
    };
    let list = |actor: &'static str| {
        let app = app.clone();
        async move {
            let (status, snapshot) = send(
                &app,
                org_path,
                actor,
                org,
                json!({"action":"list","tenantId":org}),
            )
            .await;
            assert_eq!(status, StatusCode::OK, "{snapshot}");
            snapshot
        }
    };
    let row = |snapshot: &Value, label: &str| -> Value {
        snapshot["connections"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["label"] == label)
            .cloned()
            .unwrap_or(Value::Null)
    };
    let tool_labels = |actor: &'static str| {
        let app = app.clone();
        async move {
            let (status, tools) = send(&app, org_tools, actor, org, json!({"action":"list"})).await;
            assert_eq!(status, StatusCode::OK, "{tools}");
            tools
                .as_array()
                .unwrap()
                .iter()
                .map(|tool| {
                    format!(
                        "{}:{}",
                        tool["label"].as_str().unwrap(),
                        tool["owner"].as_str().unwrap()
                    )
                })
                .collect::<Vec<_>>()
        }
    };

    // An admin adds a workspace plugin directly; a member connects a personal one.
    let (status, team) = send(&app, org_path, "admin", org, json!({"action":"addServer","tenantId":org,"requestId":Uuid::new_v4().to_string(),"name":"Team tools","url":format!("{}/mcp",p.origin),"apiKey":key})).await;
    assert_eq!(team["state"], "connected", "{status} {team}");
    let mine = add_personal("member", "Fixture").await;
    let snapshot = list("member").await;
    assert_eq!(snapshot["canManage"], false);
    let personal = row(&snapshot, "Fixture");
    assert_eq!(personal["tenantId"], "personal:user-member");
    assert_eq!(personal["canShare"], true);
    assert_eq!(row(&snapshot, "Team tools")["owner"], "organization");
    // Members never add workspace plugins directly.
    assert_eq!(send(&app, org_path, "member", org, json!({"action":"addServer","tenantId":org,"requestId":Uuid::new_v4().to_string(),"name":"Direct","url":format!("{}/mcp",p.origin),"apiKey":key})).await.0, StatusCode::FORBIDDEN);

    // Names must be clear and unique in the workspace.
    let share = |label: &str, sign_in: &str, id: &str| json!({"action":"share","tenantId":org,"connectionId":id,"label":label,"signIn":sign_in});
    for (label, code) in [
        ("MCP", "plugin_name_generic"),
        ("  ", "plugin_name_required"),
        ("team TOOLS", "plugin_name_taken"),
    ] {
        let (status, body) =
            send(&app, org_path, "member", org, share(label, "shared", &mine)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert_eq!(body["error"], code);
    }
    // Only your own personal plugins can be shared.
    assert_ne!(
        send(
            &app,
            org_path,
            "admin",
            org,
            share("Stolen", "shared", &mine)
        )
        .await
        .0,
        StatusCode::OK
    );
    let sealed_before: String = sqlx::query_scalar(
        "SELECT executor_ref FROM zuse_plugin_connections WHERE connection_id=$1",
    )
    .bind(&mine)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        send(
            &app,
            org_path,
            "member",
            org,
            share("Fixture tools", "shared", &mine)
        )
        .await
        .0,
        StatusCode::OK
    );
    let (tenant, credential, shared_by, sealed): (String, String, String, String) = sqlx::query_as("SELECT tenant_id,credential_tenant,shared_by,executor_ref FROM zuse_plugin_connections WHERE connection_id=$1").bind(&mine).fetch_one(&pool).await.unwrap();
    assert_eq!(
        (tenant.as_str(), credential.as_str(), shared_by.as_str()),
        (org, "personal:user-member", "member-member")
    );
    assert_eq!(
        sealed, sealed_before,
        "the sign-in moves without re-encryption or exposure"
    );
    assert!(row(&list("member").await, "Fixture").is_null());

    // Everyone uses it with the sharer's sign-in; only the sharer or an admin
    // may make it personal and only admins remove it.
    let by_admin = row(&list("admin").await, "Fixture tools");
    assert_eq!(by_admin["sharedBy"]["membershipId"], "member-member");
    assert_eq!(by_admin["signIn"], "shared");
    assert_eq!(
        (
            by_admin["canUnshare"].clone(),
            by_admin["canRemove"].clone()
        ),
        (json!(true), json!(true))
    );
    let by_member = row(&list("member").await, "Fixture tools");
    assert_eq!(by_member["canUnshare"], true);
    assert!(by_member["canRemove"].is_null());
    assert_eq!(
        send(
            &app,
            org_path,
            "member",
            org,
            json!({"action":"disconnect","tenantId":org,"connectionId":mine})
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    let (_, found) = send(
        &app,
        org_tools,
        "admin",
        org,
        json!({"action":"search","query":"echo"}),
    )
    .await;
    let address = found
        .as_array()
        .unwrap()
        .iter()
        .find(|tool| tool["plugin"] == "Fixture tools")
        .unwrap()["address"]
        .clone();
    let (status, result) = send(
        &app,
        org_tools,
        "admin",
        org,
        json!({"action":"call","address":address,"arguments":{"n":1}}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{result}");
    assert_eq!(result["content"][0]["text"], "executed");

    // A team chat uses the workspace's plugins only: its creator's personal
    // plugins stay in their personal space, even with the same name.
    let admins = add_personal("admin", "fixture  TOOLS").await;
    let mut labels = tool_labels("admin").await;
    labels.sort();
    assert_eq!(labels, ["Fixture tools:workspace", "Team tools:workspace"]);
    let mut labels = tool_labels("member").await;
    labels.sort();
    assert_eq!(labels, ["Fixture tools:workspace", "Team tools:workspace"]);
    assert!(row(&list("admin").await, "Fixture tools")["shadowed"].is_null());
    assert_eq!(
        send(
            &app,
            "/v1/plugins",
            "admin",
            "personal",
            json!({"action":"disconnect","tenantId":"personal:user-admin","connectionId":admins})
        )
        .await
        .0,
        StatusCode::OK
    );

    // Make personal: it returns to the sharer with its sign-in.
    assert_eq!(
        send(
            &app,
            org_path,
            "member",
            org,
            json!({"action":"unshare","tenantId":org,"connectionId":mine})
        )
        .await
        .0,
        StatusCode::OK
    );
    let back = row(&list("member").await, "Fixture tools");
    assert_eq!(back["tenantId"], "personal:user-member");
    assert!(row(&list("admin").await, "Fixture tools").is_null());
    let (_, found) = send(
        &app,
        "/v1/plugins/tools",
        "member",
        "personal",
        json!({"action":"search","query":"echo"}),
    )
    .await;
    assert!(
        found
            .as_array()
            .unwrap()
            .iter()
            .any(|tool| tool["plugin"] == "Fixture tools"),
        "{found}"
    );

    // The sharer leaves: the plugin stays and needs connection until a member reconnects.
    assert_eq!(
        send(
            &app,
            org_path,
            "member",
            org,
            share("Fixture tools", "shared", &mine)
        )
        .await
        .0,
        StatusCode::OK
    );
    let mut connection = pool.acquire().await.unwrap();
    let changed = zuse_cloud::plugins::member_departed(
        &mut connection,
        org,
        "member-member",
        "user-member",
        chrono::Utc::now().timestamp_millis(),
    )
    .await
    .unwrap();
    assert!(changed >= 1);
    drop(connection);
    let left = row(&list("admin").await, "Fixture tools");
    assert_eq!(left["state"], "needs-auth");
    assert!(left["canUnshare"].is_null());
    assert!(
        !tool_labels("admin")
            .await
            .contains(&"Fixture tools:workspace".to_owned())
    );
    let (status, body) = send(
        &app,
        org_path,
        "admin",
        org,
        json!({"action":"unshare","tenantId":org,"connectionId":mine}),
    )
    .await;
    assert_eq!(
        (status, body["error"].clone()),
        (StatusCode::BAD_REQUEST, json!("plugin_sharer_left"))
    );
    let (status, attempt) = send(&app, org_path, "admin", org, json!({"action":"connect","tenantId":org,"pluginId":"ignored","label":"","requestId":Uuid::new_v4().to_string(),"apiKey":"Bearer fixture-secret","workspacePluginId":mine})).await;
    assert_eq!(
        (status, attempt["state"].clone()),
        (StatusCode::OK, json!("connected")),
        "{attempt}"
    );
    let reconnected = row(&list("member").await, "Fixture tools");
    assert_eq!(reconnected["state"], "connected");
    assert_eq!(reconnected["sharedBy"]["membershipId"], "member-member");
    assert_ne!(reconnected["id"], json!(mine));
    assert!(
        tool_labels("member")
            .await
            .contains(&"Fixture tools:workspace".to_owned())
    );
    let remaining: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM zuse_plugin_connections WHERE tenant_id=$1 AND label='Fixture tools'",
    )
    .bind(org)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(remaining, 1);

    // A failed executor acknowledgement preserves the old credential receipt
    // while the replacement serves. Recovery can retry it independently.
    sqlx::query("UPDATE zuse_plugin_revocations SET executor_ref='invalid-receipt' WHERE tenant_id=$1 AND connection_id=$2")
        .bind(org).bind(&mine).execute(&pool).await.unwrap();
    assert_eq!(host.sweep().await.unwrap(), 1);
    let still_pending: bool = sqlx::query_scalar("SELECT EXISTS(SELECT FROM zuse_plugin_revocations WHERE tenant_id=$1 AND connection_id=$2)")
        .bind(org).bind(&mine).fetch_one(&pool).await.unwrap();
    assert!(still_pending);
    assert!(
        tool_labels("admin")
            .await
            .contains(&"Fixture tools:workspace".to_owned())
    );
    sqlx::query("UPDATE zuse_plugin_revocations SET executor_ref=$3,retry_at=0 WHERE tenant_id=$1 AND connection_id=$2")
        .bind(org).bind(&mine).bind(&sealed_before).execute(&pool).await.unwrap();
    assert_eq!(host.sweep().await.unwrap(), 1);
    let still_pending: bool = sqlx::query_scalar("SELECT EXISTS(SELECT FROM zuse_plugin_revocations WHERE tenant_id=$1 AND connection_id=$2)")
        .bind(org).bind(&mine).fetch_one(&pool).await.unwrap();
    assert!(!still_pending);

    // Each member signs in: the sharer keeps their own sign-in, teammates connect theirs.
    let other = add_personal("member", "Other").await;
    assert_eq!(
        send(
            &app,
            org_path,
            "member",
            org,
            share("Each tools", "member", &other)
        )
        .await
        .0,
        StatusCode::OK
    );
    let entry = row(&list("member").await, "Each tools");
    assert_eq!(
        (
            entry["signIn"].clone(),
            entry["state"].clone(),
            entry["memberConnectionId"].clone()
        ),
        (json!("member"), json!("connected"), json!(other))
    );
    let for_admin = row(&list("admin").await, "Each tools");
    assert_eq!(for_admin["state"], "needs-auth");
    assert!(for_admin["memberConnectionId"].is_null());
    assert!(
        !tool_labels("admin")
            .await
            .contains(&"Each tools:workspace".to_owned())
    );
    assert!(
        tool_labels("member")
            .await
            .contains(&"Each tools:workspace".to_owned())
    );
    let entry_id = for_admin["id"].as_str().unwrap().to_owned();
    let (_, attempt) = send(&app, org_path, "admin", org, json!({"action":"connect","tenantId":org,"pluginId":"ignored","label":"","requestId":Uuid::new_v4().to_string(),"apiKey":"Bearer fixture-secret","workspacePluginId":entry_id})).await;
    assert_eq!(attempt["state"], "connected", "{attempt}");
    assert!(
        tool_labels("admin")
            .await
            .contains(&"Each tools:workspace".to_owned())
    );
    let admin_own = row(&list("admin").await, "Each tools")["memberConnectionId"]
        .as_str()
        .unwrap()
        .to_owned();
    // Hosted execution uses the verified member separately from the tenant.
    use zuse_cloud::plugins::PluginIdentity;
    use zuse_protocol::plugins::PluginToolRequest;
    let mut hosted = PluginIdentity {
        tenant: org.into(),
        subject: org.into(),
        member: Some("user-member".into()),
        personal: Some("user-member".into()),
    };
    let hosted_tools = host.tools(&hosted, PluginToolRequest::List).await.unwrap();
    assert!(
        hosted_tools
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["connectionId"] == other)
    );
    assert!(
        !hosted_tools
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["connectionId"] == admin_own)
    );
    let search = host
        .tools(
            &hosted,
            PluginToolRequest::Search {
                query: "echo".into(),
            },
        )
        .await
        .unwrap();
    let address = search
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["plugin"] == "Each tools")
        .unwrap()["address"]
        .as_str()
        .unwrap()
        .to_owned();
    let invoke = PluginToolRequest::Call {
        address,
        arguments: serde_json::from_value(json!({"n":1})).unwrap(),
    };
    assert_eq!(
        host.tools(&hosted, invoke.clone()).await.unwrap()["content"][0]["text"],
        "executed"
    );
    hosted.member = None;
    hosted.personal = None;
    assert!(host.tools(&hosted, invoke).await.is_err());

    // The member cannot remove the admin's sign-in; the admin disconnects their own.
    assert_ne!(
        send(
            &app,
            org_path,
            "member",
            org,
            json!({"action":"disconnect","tenantId":org,"connectionId":admin_own})
        )
        .await
        .0,
        StatusCode::OK
    );
    // Making it personal keeps the sharer's sign-in and ends teammates' sign-ins.
    assert_eq!(
        send(
            &app,
            org_path,
            "admin",
            org,
            json!({"action":"unshare","tenantId":org,"connectionId":entry_id})
        )
        .await
        .0,
        StatusCode::OK
    );
    assert!(row(&list("admin").await, "Each tools").is_null());
    assert_eq!(
        row(&list("member").await, "Each tools")["tenantId"],
        "personal:user-member"
    );
    let leftovers: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM zuse_plugin_connections WHERE tenant_id=$1 AND label='Each tools'",
    )
    .bind(org)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(leftovers, 0);

    // Reconnect and departure contend on the same tenant fence. The
    // replacement may complete first, but its grant must retire on departure.
    let parent = reconnected["id"].as_str().unwrap();
    sqlx::query("UPDATE zuse_plugin_connections SET state='needs-auth' WHERE tenant_id=$1 AND connection_id=$2")
        .bind(org).bind(parent).execute(&pool).await.unwrap();
    p.block_list.store(true, Ordering::SeqCst);
    let request = json!({"action":"connect","tenantId":org,"pluginId":"ignored","label":"",
        "requestId":Uuid::new_v4().to_string(),"apiKey":"Bearer fixture-secret","workspacePluginId":parent});
    let reconnect = tokio::spawn({
        let app = app.clone();
        async move { send(&app, org_path, "admin", org, request).await }
    });
    tokio::time::timeout(std::time::Duration::from_secs(5), p.list_started.notified())
        .await
        .unwrap();
    let departing = schema_connection(&schema).await;
    let mut departure = tokio::spawn(async move {
        let mut tx = departing.begin().await.unwrap();
        zuse_cloud::plugins::member_departed(
            &mut tx,
            org,
            "member-admin",
            "user-admin",
            chrono::Utc::now().timestamp_millis(),
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();
    });
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(50), &mut departure)
            .await
            .is_err()
    );
    p.block_list.store(false, Ordering::SeqCst);
    p.release_list.notify_one();
    let (status, completed) = reconnect.await.unwrap();
    assert_eq!(status, StatusCode::OK, "{completed}");
    departure.await.unwrap();
    let race = row(&list("member").await, "Fixture tools");
    assert_eq!(race["state"], "needs-auth", "{race}");
    let retired: bool = sqlx::query_scalar("SELECT EXISTS(SELECT FROM zuse_plugin_revocations WHERE tenant_id=$1 AND connection_id=$2 AND executor_ref IS NOT NULL)")
        .bind(org).bind(race["id"].as_str().unwrap()).fetch_one(&pool).await.unwrap();
    assert!(retired);
    assert!(
        !tool_labels("member")
            .await
            .contains(&"Fixture tools:workspace".to_owned())
    );
    // Admins remove any workspace plugin.
    let fixture_id = row(&list("admin").await, "Fixture tools")["id"].clone();
    assert_eq!(
        send(
            &app,
            org_path,
            "admin",
            org,
            json!({"action":"disconnect","tenantId":org,"connectionId":fixture_id})
        )
        .await
        .0,
        StatusCode::OK
    );
    assert!(row(&list("member").await, "Fixture tools").is_null());

    task.abort();
    pool.close().await;
    sqlx::raw_sql(&format!("DROP SCHEMA {schema} CASCADE"))
        .execute(&admin_pool)
        .await
        .unwrap();
}

#[tokio::test]
#[ignore = "requires isolated localhost PostgreSQL"]
async fn plugin_schema_preflight_rejects_missing_sharing_columns() {
    let (admin, pool, schema) = fixture().await;
    sqlx::raw_sql(zuse_cloud::plugins::MIGRATION)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::raw_sql(include_str!("../../migrations/0081_plugin_revocations.sql"))
        .execute(&pool)
        .await
        .unwrap();
    assert!(PluginControl::check_schema(&pool).await.is_err());
    sqlx::raw_sql(include_str!(
        "../../migrations/0084_workspace_plugin_sharing.sql"
    ))
    .execute(&pool)
    .await
    .unwrap();
    PluginControl::check_schema(&pool).await.unwrap();
    pool.close().await;
    sqlx::raw_sql(&format!("DROP SCHEMA {schema} CASCADE"))
        .execute(&admin)
        .await
        .unwrap();
}

/// Generated adapters use the same persisted connections and gateway on every host.
#[tokio::test]
#[ignore = "requires isolated localhost PostgreSQL"]
async fn native_plugins_generated_adapters_build_connect_restart_and_remove() {
    use zuse_cloud::plugins::{PluginActor, PluginIdentity};
    use zuse_protocol::plugins::{PluginRequest, PluginTenant, PluginToolRequest};
    let (admin, pool, schema) = fixture().await;
    PluginControl::migrate(&pool, &configuration().key)
        .await
        .unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let calls = Arc::new(AtomicUsize::new(0));
    let mutations = calls.clone();
    let upstream = Router::new()
        .route("/public", get(|| async { Json(json!({"public":true})) }))
        .route(
            "/health",
            get(|headers: HeaderMap| async move {
                if headers.get("authorization").and_then(|h| h.to_str().ok())
                    == Some("Bearer fixture-secret")
                {
                    StatusCode::OK
                } else {
                    StatusCode::UNAUTHORIZED
                }
            }),
        )
        .route(
            "/reports",
            post(move |headers: HeaderMap, Json(body): Json<Value>| {
                let mutations = mutations.clone();
                async move {
                    if headers.get("authorization").and_then(|h| h.to_str().ok())
                        != Some("Bearer fixture-secret")
                    {
                        return StatusCode::UNAUTHORIZED.into_response();
                    }
                    mutations.fetch_add(1, Ordering::SeqCst);
                    Json(json!({"received":body})).into_response()
                }
            }),
        );
    let server = tokio::spawn(async move { axum::serve(listener, upstream).await.unwrap() });
    let alice = PluginIdentity {
        tenant: "personal:user-alice".into(),
        subject: "user-alice".into(),
        member: Some("user-alice".into()),
        personal: None,
    };
    let bob = PluginIdentity {
        tenant: "personal:user-bob".into(),
        subject: "user-bob".into(),
        member: Some("user-bob".into()),
        personal: None,
    };
    let host = PluginControl::from_pool(pool.clone(), configuration()).unwrap();
    let adapter = json!({"origin":origin,"healthPath":"/health","apiKeyHeader":"Authorization","tools":[{"name":"create_report","description":"Create a report","method":"POST","path":"/reports","readOnly":false,"parameters":{"title":{"kind":"string","location":"body","required":true}}}],"fixtures":[{"tool":"create_report","arguments":{"title":"A"},"expected":{"url":format!("{origin}/reports"),"method":"POST","body":"{\"title\":\"A\"}"}}]});
    let create = json!({"action":"createAdapter","name":"Reports","adapter":adapter});
    let mut invalid = create.clone();
    invalid["adapter"]["fixtures"][0]["expected"]["url"] = json!("https://wrong.example/reports");
    let refused = host
        .tools(&alice, serde_json::from_value(invalid).unwrap())
        .await
        .unwrap();
    assert_eq!(refused["state"], "validationFailed");
    assert_eq!(refused["issue"], "fixture_mismatch");
    let drafts: i64 = sqlx::query_scalar("SELECT count(*) FROM zuse_plugin_servers")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(
        drafts, 0,
        "failed fixture tests must not store an installable draft"
    );
    let created = host
        .tools(&alice, serde_json::from_value(create.clone()).unwrap())
        .await
        .unwrap();
    assert_eq!(created["state"], "readyToConnect");
    assert_eq!(created["connected"], false);
    assert_eq!(created["testsPassed"], 1);
    // A cloud workspace's runtime speaks for its verified creator, not the organization owner.
    let workspace_creator = PluginIdentity {
        tenant: "organization:team".into(),
        subject: "organization:team".into(),
        member: Some("user-alice".into()),
        personal: Some("user-alice".into()),
    };
    assert_eq!(
        host.tools(
            &workspace_creator,
            serde_json::from_value(create.clone()).unwrap()
        )
        .await
        .unwrap(),
        created
    );
    let without_creator = PluginIdentity {
        member: None,
        ..workspace_creator
    };
    assert!(
        host.tools(
            &without_creator,
            serde_json::from_value(create.clone()).unwrap()
        )
        .await
        .is_err()
    );
    let organization_drafts: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM zuse_plugin_servers WHERE tenant_id='organization:team'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        organization_drafts, 0,
        "workspace creation must remain a personal draft"
    );

    assert_eq!(
        calls.load(Ordering::SeqCst),
        0,
        "build fixtures must never mutate the provider"
    );
    assert_eq!(
        host.tools(&alice, serde_json::from_value(create.clone()).unwrap())
            .await
            .unwrap(),
        created,
        "creation retries reconcile an immutable draft"
    );
    assert_eq!(
        host.tools(&alice, PluginToolRequest::List).await.unwrap(),
        json!([])
    );
    let tenant = || PluginTenant {
        id: alice.tenant.clone(),
        kind: "personal".into(),
        name: "Personal".into(),
    };
    let actor = || PluginActor {
        can_manage: true,
        ..Default::default()
    };
    let connect = json!({"action":"connect","tenantId":alice.tenant,"pluginId":created["pluginId"],"label":"Reports","requestId":Uuid::new_v4().to_string(),"apiKey":"Bearer fixture-secret"});
    let result = serde_json::to_value(
        host.request(
            &alice,
            tenant(),
            actor(),
            serde_json::from_value::<PluginRequest>(connect).unwrap(),
        )
        .await
        .unwrap(),
    )
    .unwrap();
    assert_eq!(result["state"], "connected", "{result}");
    assert_eq!(
        calls.load(Ordering::SeqCst),
        0,
        "activation uses only GET health and local discovery"
    );
    let search = host
        .tools(
            &alice,
            PluginToolRequest::Search {
                query: "create report".into(),
            },
        )
        .await
        .unwrap();
    let address = search[0]["address"].as_str().unwrap();
    let call = json!({"action":"call","address":address,"arguments":{"title":"Live"}});
    assert!(
        host.tools(&bob, serde_json::from_value(call.clone()).unwrap())
            .await
            .is_err()
    );
    assert!(
        host.tools(
            &alice,
            serde_json::from_value(
                json!({"action":"call","address":address,"arguments":{"title":12}})
            )
            .unwrap()
        )
        .await
        .is_err()
    );
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    drop(host);
    let restarted = PluginControl::from_pool(pool.clone(), configuration()).unwrap();
    let returned = restarted
        .tools(&alice, serde_json::from_value(call.clone()).unwrap())
        .await
        .unwrap();
    assert!(returned.to_string().contains("Live"), "{returned}");
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    // Editing a definition creates a separate unconnected revision.
    let mut changed = create;
    changed["adapter"]["tools"][0]["description"] = json!("Create a named report");
    let revision = restarted
        .tools(&alice, serde_json::from_value(changed).unwrap())
        .await
        .unwrap();
    assert_ne!(revision["pluginId"], created["pluginId"]);
    assert_eq!(
        restarted
            .tools(&alice, PluginToolRequest::List)
            .await
            .unwrap()
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let remove =
        json!({"action":"removeServer","tenantId":alice.tenant,"pluginId":created["pluginId"]});
    restarted
        .request(
            &alice,
            tenant(),
            actor(),
            serde_json::from_value(remove).unwrap(),
        )
        .await
        .unwrap();
    assert!(
        restarted
            .tools(&alice, serde_json::from_value(call).unwrap())
            .await
            .is_err()
    );
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    // Public adapters have no credential slot and need no MCP endpoint probe.
    let public = json!({"action":"createAdapter","name":"Public reports","adapter":{
        "origin":origin,"healthPath":"/public",
        "tools":[{"name":"read_public","description":"Read a public report","method":"GET","path":"/public","readOnly":true,"parameters":{}}],
        "fixtures":[{"tool":"read_public","arguments":{},"expected":{"url":format!("{origin}/public"),"method":"GET"}}]
    }});
    let public = restarted
        .tools(&alice, serde_json::from_value(public).unwrap())
        .await
        .unwrap();
    let installed = restarted.request(&alice,tenant(),actor(),serde_json::from_value(json!({"action":"connect","tenantId":alice.tenant,"pluginId":public["pluginId"],"requestId":Uuid::new_v4().to_string(),"label":"Public reports"})).unwrap()).await.unwrap();
    let installed = serde_json::to_value(installed).unwrap();
    assert_eq!(installed["state"], "connected", "{installed}");
    let found = restarted
        .tools(
            &alice,
            PluginToolRequest::Search {
                query: "read_public".into(),
            },
        )
        .await
        .unwrap();
    let read = json!({"action":"call","address":found[0]["address"],"arguments":{}});
    assert!(
        restarted
            .tools(&alice, serde_json::from_value(read.clone()).unwrap())
            .await
            .unwrap()
            .to_string()
            .contains("public")
    );
    restarted.request(&alice,tenant(),actor(),serde_json::from_value(json!({"action":"setEnabled","tenantId":alice.tenant,"connectionId":installed["connectionId"],"enabled":false})).unwrap()).await.unwrap();
    assert!(
        restarted
            .tools(&alice, serde_json::from_value(read).unwrap())
            .await
            .is_err()
    );
    drop(restarted);
    server.abort();
    pool.close().await;
    sqlx::raw_sql(&format!("DROP SCHEMA {schema} CASCADE"))
        .execute(&admin)
        .await
        .unwrap();
    admin.close().await;
}
