//! HTTP and OAuth adapters. The engine owns grants, scope checks and tool execution.
use super::*;
use axum::{
    Form,
    body::Bytes,
    extract::DefaultBodyLimit,
    response::{Html, Redirect},
};
use serde_json::{Value, json};
use std::{collections::HashMap, sync::Mutex};
use zuse_protocol::phone_relay::{AppReply, AppRequest};

pub(super) const REQUEST_LIMIT: usize = 128 * 1024;

#[derive(Default)]
pub(super) struct Requests {
    running: Mutex<HashMap<(String, String), tokio::task::AbortHandle>>,
}

pub(super) fn routes() -> Router<BrowserServer> {
    Router::new()
        .route("/mcp", post(request).get(no_stream))
        .route("/mcp/connect", get(connections).post(manage))
        .route("/mcp/sign-in.js", get(sign_in_script))
        .route(
            "/.well-known/oauth-protected-resource",
            get(resource_metadata),
        )
        .route(
            "/.well-known/oauth-protected-resource/mcp",
            get(resource_metadata),
        )
        .route(
            "/.well-known/oauth-authorization-server",
            get(authorization_metadata),
        )
        .route("/mcp/oauth/register", post(register))
        .route("/mcp/oauth/authorize", get(authorize).post(approve))
        .route("/mcp/oauth/token", post(token))
        .layer(DefaultBodyLimit::max(REQUEST_LIMIT))
}

/// Answers a request that came over Zuse Relay, at this computer's address
/// there. Nothing that takes the owner's key is reachable this way: the owner
/// answers in Zuse instead, see `ask`.
pub(super) async fn through_relay(
    mut server: BrowserServer,
    address: String,
    request: AppRequest,
    body: Bytes,
) -> Option<(AppReply, Bytes)> {
    server.public_origin = Some(address);
    let routes = Router::new()
        .route("/mcp", post(self::request))
        .route(
            "/.well-known/oauth-protected-resource/mcp",
            get(resource_metadata),
        )
        .route(
            "/.well-known/oauth-authorization-server",
            get(authorization_metadata),
        )
        .route("/mcp/oauth/register", post(register))
        .route("/mcp/oauth/token", post(token))
        .route("/mcp/oauth/ask", post(ask))
        .with_state(server);
    let mut incoming = axum::http::Request::builder()
        .method(request.method.as_str())
        .uri(request.path);
    let headers = [
        ("authorization", request.authorization),
        ("content-type", request.content_type),
        ("mcp-protocol-version", request.mcp_protocol_version),
    ];
    for (name, value) in headers {
        if let Some(value) = value {
            incoming = incoming.header(name, value);
        }
    }
    let incoming = incoming.body(axum::body::Body::from(body)).ok()?;
    let Ok(reply) = tower::ServiceExt::oneshot(routes, incoming).await;
    let head = AppReply {
        status: reply.status().as_u16(),
        www_authenticate: reply
            .headers()
            .get(header::WWW_AUTHENTICATE)
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned),
    };
    let body = axum::body::to_bytes(reply.into_body(), usize::MAX)
        .await
        .ok()?;
    Some((head, body))
}
/// Puts an app's request in front of the owner, and tells how it stands.
async fn ask(
    State(server): State<BrowserServer>,
    headers: HeaderMap,
    Json(input): Json<Value>,
) -> Response {
    let issuer = match origin(&server, &headers) {
        Ok(value) => value,
        Err(status) => return status.into_response(),
    };
    let params = if let Some(waiting) = input["waiting"].as_str() {
        json!({"action":"asked","waiting":waiting})
    } else {
        let Ok(request) = serde_json::from_value(input["request"].clone()) else {
            return error(StatusCode::BAD_REQUEST, "invalid_request");
        };
        if let Err(status) = validate_authorization(&server, &issuer, &request).await {
            return error(status, "invalid_request");
        }
        json!({"action":"ask","request":request})
    };
    match call(&server, "ExternalMcpOAuth", params).await {
        Ok(value) => Json(value).into_response(),
        Err(status) => error(status, "invalid_request"),
    }
}

fn origin(server: &BrowserServer, headers: &HeaderMap) -> Result<String, StatusCode> {
    if headers.get_all(header::ORIGIN).iter().count() > 1 {
        return Err(StatusCode::FORBIDDEN);
    }
    if headers.contains_key(header::ORIGIN) && !server.valid_origin(headers) {
        return Err(StatusCode::FORBIDDEN);
    }
    if let Some(origin) = &server.public_origin {
        return Ok(origin.clone());
    }
    let host = headers
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .ok_or(StatusCode::BAD_REQUEST)?;
    let uri = url::Url::parse(&format!("http://{host}")).map_err(|_| StatusCode::BAD_REQUEST)?;
    if !matches!(uri.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"))
        || uri.port() == Some(0)
        || !uri.username().is_empty()
        || uri.password().is_some()
        || uri.path() != "/"
        || uri.query().is_some()
        || uri.fragment().is_some()
    {
        return Err(StatusCode::FORBIDDEN);
    }
    Ok(format!(
        "{}://{host}",
        if server.secure_transport {
            "https"
        } else {
            "http"
        }
    ))
}
fn error(status: StatusCode, code: &str) -> Response {
    (
        status,
        [(header::CACHE_CONTROL, "no-store")],
        Json(json!({"error":code})),
    )
        .into_response()
}
fn unauthorized(origin: &str) -> Response {
    let mut response = error(StatusCode::UNAUTHORIZED, "invalid_token");
    response.headers_mut().insert(
        header::WWW_AUTHENTICATE,
        format!("Bearer resource_metadata=\"{origin}/.well-known/oauth-protected-resource/mcp\"")
            .parse()
            .unwrap(),
    );
    response
}
/// The runtime host serves only calls bound to the workspace in front, as the
/// app's own clients are; a plain engine reports no binding and needs none.
async fn bound(service: &dyn RpcService, mut params: Value) -> Value {
    if let Ok(zuse_rpc::RpcReply::Value(info)) = service
        .handle(zuse_rpc::methods::ENGINE_INFO, json!({}))
        .await
        && let Some(binding) = info["capabilities"]
            .as_array()
            .into_iter()
            .flatten()
            .find_map(|value| value.as_str()?.strip_prefix("workspace-runtime-binding:"))
    {
        params["_zuseProfile"] = json!(binding);
    }
    params
}
async fn call(server: &BrowserServer, method: &str, params: Value) -> Result<Value, StatusCode> {
    let params = bound(server.service.as_ref(), params).await;
    match server.service.handle(method, params).await {
        Ok(zuse_rpc::RpcReply::Value(value)) => Ok(value),
        Err(zuse_rpc::RpcError::Capability(_)) => Err(StatusCode::UNAUTHORIZED),
        _ => Err(StatusCode::BAD_REQUEST),
    }
}
async fn no_stream(State(server): State<BrowserServer>, headers: HeaderMap) -> Response {
    match origin(&server, &headers) {
        Ok(_) => StatusCode::METHOD_NOT_ALLOWED.into_response(),
        Err(status) => status.into_response(),
    }
}
async fn request(
    State(server): State<BrowserServer>,
    headers: HeaderMap,
    Json(input): Json<Value>,
) -> Response {
    let issuer = match origin(&server, &headers) {
        Ok(value) => value,
        Err(status) => return status.into_response(),
    };
    let Some(token) = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .filter(|v| v.len() == 64)
    else {
        return unauthorized(&issuer);
    };
    if input["jsonrpc"] != "2.0" || !input.is_object() || !input["method"].is_string() {
        return error(StatusCode::BAD_REQUEST, "invalid_request");
    }
    let method = input["method"].as_str().unwrap_or("");
    if method != "initialize"
        && headers.get("mcp-protocol-version").is_some_and(|version| {
            !matches!(
                version.to_str(),
                Ok("2025-06-18" | "2025-03-26" | "2024-11-05")
            )
        })
    {
        return error(StatusCode::BAD_REQUEST, "unsupported_protocol_version");
    }
    if !input
        .get("id")
        .is_some_and(|id| id.is_string() || id.is_number())
    {
        // Authenticate notifications too. A notification cannot perform a tool call.
        if input.get("id").is_some() || !method.starts_with("notifications/") {
            return error(StatusCode::BAD_REQUEST, "invalid_request");
        }
        if call(&server, "ExternalMcpRequest", json!({"token":token,"resource":format!("{issuer}/mcp"),"request":{"jsonrpc":"2.0","id":0,"method":"ping"}})).await.is_err() { return unauthorized(&issuer); }
        if method == "notifications/cancelled" {
            let key = (token.to_owned(), input["params"]["requestId"].to_string());
            if let Ok(mut running) = server.mcp.running.lock()
                && let Some(task) = running.remove(&key)
            {
                task.abort();
            }
        }
        return StatusCode::ACCEPTED.into_response();
    }
    let key = (token.to_owned(), input["id"].to_string());
    let (start, ready) = tokio::sync::oneshot::channel();
    let service = server.service.clone();
    let requests = server.mcp.clone();
    let task_key = key.clone();
    let token = token.to_owned();
    let resource = format!("{issuer}/mcp");
    let shutdown = server.shutdown.clone();
    // A dropped HTTP connection does not retry or cancel an accepted operation.
    let task = {
        let Ok(mut running) = server.mcp.running.lock() else {
            return StatusCode::SERVICE_UNAVAILABLE.into_response();
        };
        running.retain(|_, task| !task.is_finished());
        if running.len() >= 64 || running.contains_key(&key) {
            return error(StatusCode::TOO_MANY_REQUESTS, "request_limit");
        }
        let task = server.connections.spawn(async move {
            let _ = ready.await;
            let params = bound(
                service.as_ref(),
                json!({"token":token,"resource":resource,"request":input}),
            )
            .await;
            let reply = tokio::select! {
                reply = service.handle("ExternalMcpRequest", params) => reply,
                _ = shutdown.cancelled() => Err(zuse_rpc::RpcError::Closed),
            };
            if let Ok(mut running) = requests.running.lock() {
                running.remove(&task_key);
            }
            reply
        });
        running.insert(key, task.abort_handle());
        task
    };
    let _ = start.send(());
    match task.await {
        Ok(Ok(zuse_rpc::RpcReply::Value(reply))) => {
            ([(header::CACHE_CONTROL, "no-store")], Json(reply)).into_response()
        }
        Ok(Err(zuse_rpc::RpcError::Capability(code))) if code == "mcp.invalid_token" => {
            unauthorized(&issuer)
        }
        Ok(Err(zuse_rpc::RpcError::Capability(_))) => error(StatusCode::FORBIDDEN, "access_denied"),
        Err(_) => error(StatusCode::BAD_REQUEST, "request_cancelled"),
        _ => error(StatusCode::BAD_REQUEST, "invalid_request"),
    }
}
async fn resource_metadata(State(server): State<BrowserServer>, headers: HeaderMap) -> Response {
    match origin(&server, &headers) {
        Ok(issuer) => Json(json!({"resource":format!("{issuer}/mcp"),"authorization_servers":[issuer],"scopes_supported":["read","execute"],"bearer_methods_supported":["header"]})).into_response(),
        Err(status) => status.into_response(),
    }
}
async fn authorization_metadata(
    State(server): State<BrowserServer>,
    headers: HeaderMap,
) -> Response {
    match origin(&server, &headers) {
        Ok(issuer) => Json(json!({"issuer":issuer,"authorization_endpoint":format!("{issuer}/mcp/oauth/authorize"),"token_endpoint":format!("{issuer}/mcp/oauth/token"),
            "registration_endpoint":format!("{issuer}/mcp/oauth/register"),"response_types_supported":["code"],"grant_types_supported":["authorization_code"],
            "token_endpoint_auth_methods_supported":["none"],"code_challenge_methods_supported":["S256"],"scopes_supported":["read","execute"]})).into_response(),
        Err(status) => status.into_response(),
    }
}
async fn register(
    State(server): State<BrowserServer>,
    headers: HeaderMap,
    Json(input): Json<Value>,
) -> Response {
    if let Err(status) = origin(&server, &headers) {
        return status.into_response();
    }
    match call(
        &server,
        "ExternalMcpOAuth",
        json!({"action":"register","input":input}),
    )
    .await
    {
        Ok(client) => (StatusCode::CREATED, Json(client)).into_response(),
        Err(status) => error(status, "invalid_client_metadata"),
    }
}
async fn token(
    State(server): State<BrowserServer>,
    headers: HeaderMap,
    Form(input): Form<HashMap<String, String>>,
) -> Response {
    let issuer = match origin(&server, &headers) {
        Ok(value) => value,
        Err(status) => return status.into_response(),
    };
    if input.get("resource").map(String::as_str) != Some(format!("{issuer}/mcp").as_str()) {
        return error(StatusCode::BAD_REQUEST, "invalid_target");
    }
    match call(
        &server,
        "ExternalMcpOAuth",
        json!({"action":"exchange","input":input}),
    )
    .await
    {
        Ok(value) => (
            [
                (header::CACHE_CONTROL, "no-store"),
                (header::PRAGMA, "no-cache"),
            ],
            Json(value),
        )
            .into_response(),
        Err(status) => error(status, "invalid_grant"),
    }
}
fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}
fn page(title: &str, body: String) -> Response {
    ([(header::CACHE_CONTROL,"no-store"),(header::X_FRAME_OPTIONS,"DENY"),(header::CONTENT_SECURITY_POLICY,"default-src 'none'; style-src 'unsafe-inline'; form-action 'self'; frame-ancestors 'none'; base-uri 'none'")],
        Html(format!("<!doctype html><html lang=\"en\"><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><title>{}</title><style>body{{font:16px/1.6 system-ui;max-width:640px;margin:48px auto;padding:24px;color:#172c25}}label{{display:block;padding:8px 0}}button{{padding:10px 20px;margin:12px 0}}code{{overflow-wrap:anywhere}}fieldset{{margin:20px 0;border:1px solid #bacac0}}a{{color:#17583e}}</style><h1>{}</h1>{body}</html>", escape(title), escape(title)))).into_response()
}
/// The owner credential stays in the URL fragment until exchanged for an
/// HttpOnly cookie. Clear it before any asynchronous work or navigation.
async fn sign_in_script() -> Response {
    (
        [
            (header::CONTENT_TYPE, "text/javascript"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        include_str!("mcp-sign-in.js"),
    )
        .into_response()
}

/// The sign-in page, when the browser is not this computer's owner.
fn sign_in_page(title: &str, body: String) -> Response {
    let mut response = page(
        title,
        format!("{body}<script src=\"/mcp/sign-in.js\" defer></script>"),
    );
    response.headers_mut().insert(header::CONTENT_SECURITY_POLICY,
        "default-src 'none'; script-src 'self'; connect-src 'self'; style-src 'unsafe-inline'; form-action 'self'; frame-ancestors 'none'; base-uri 'none'".parse().unwrap());
    response
}
fn owner(server: &BrowserServer, headers: &HeaderMap) -> Option<Response> {
    (!server.authorized(headers)).then(|| sign_in_page("Sign in to this computer", "<p id=\"sign-in-status\">Open Manage connections in Zuse's device settings, or open this computer's private browser link and reload this page.</p>".into()))
}

async fn projects(server: &BrowserServer) -> Result<String, StatusCode> {
    let computers = call(server, "ManageMcpConnections", json!({"action":"choices"})).await?;
    let mut html = String::new();
    let mut index = 0;
    for computer in computers.as_array().into_iter().flatten() {
        let name = if computer["local"] == true {
            "This computer"
        } else {
            computer["name"].as_str().unwrap_or("Another computer")
        };
        html.push_str(&format!("<fieldset><legend>{}</legend>", escape(name)));
        for project in computer["projects"].as_array().into_iter().flatten() {
            let id = project["id"].as_str().ok_or(StatusCode::BAD_REQUEST)?;
            let label = project["name"]
                .as_str()
                .or(project["path"].as_str())
                .unwrap_or(id);
            html.push_str(&format!(
                "<label><input type=\"checkbox\" name=\"project_{index}\" value=\"{}\"> {}</label>",
                escape(id),
                escape(label)
            ));
            index += 1;
        }
        html.push_str("</fieldset>");
    }
    Ok(html)
}
async fn validate_authorization(
    server: &BrowserServer,
    issuer: &str,
    input: &HashMap<String, String>,
) -> Result<Value, StatusCode> {
    if input.get("resource").map(String::as_str) != Some(format!("{issuer}/mcp").as_str())
        || input.get("response_type").map(String::as_str) != Some("code")
        || input.get("code_challenge_method").map(String::as_str) != Some("S256")
        || input.get("code_challenge").is_none_or(|s| s.len() != 43)
        || input.get("state").is_some_and(|s| s.len() > 2048)
        || input.get("scope").is_some_and(|s| {
            s.split_whitespace()
                .any(|scope| !matches!(scope, "read" | "execute"))
        })
    {
        return Err(StatusCode::BAD_REQUEST);
    }
    call(server, "ExternalMcpOAuth", json!({"action":"client","clientId":input.get("client_id"),"redirectUri":input.get("redirect_uri")})).await
}
async fn authorize(
    State(server): State<BrowserServer>,
    headers: HeaderMap,
    Query(input): Query<HashMap<String, String>>,
) -> Response {
    let issuer = match origin(&server, &headers) {
        Ok(value) => value,
        Err(status) => return status.into_response(),
    };
    let client = match validate_authorization(&server, &issuer, &input).await {
        Ok(value) => value,
        Err(status) => return error(status, "invalid_request"),
    };
    if let Some(response) = owner(&server, &headers) {
        return response;
    }
    let choices = match projects(&server).await {
        Ok(value) => value,
        Err(status) => return status.into_response(),
    };
    let hidden = escape(&serde_json::to_string(&input).unwrap());
    let execution = if input
        .get("scope")
        .is_some_and(|s| s.split_whitespace().any(|s| s == "execute"))
    {
        "<label><input type=\"checkbox\" name=\"execute\" value=\"true\"> Also allow starting, messaging and stopping conversations. New work requires normal approvals.</label>"
    } else {
        ""
    };
    let mut response = page(
        "Connect another app",
        format!(
            "<p><b>{}</b> is requesting access through this computer.</p><p>Select projects on this computer or your other computers. Access starts read-only.</p><form method=\"post\"><input type=\"hidden\" name=\"request\" value=\"{hidden}\">{choices}{execution}<p>Access expires after 30 days. You can revoke it at any time.</p><button>Connect</button></form><p><a href=\"/mcp/connect\">Manage connections</a></p>",
            escape(client["clientName"].as_str().unwrap_or("External app"))
        ),
    );
    // Browsers also apply form-action to the registered callback redirect.
    if let Some(callback) = input
        .get("redirect_uri")
        .and_then(|value| url::Url::parse(value).ok())
    {
        let policy = format!(
            "default-src 'none'; style-src 'unsafe-inline'; form-action 'self' {}; frame-ancestors 'none'; base-uri 'none'",
            callback.origin().ascii_serialization()
        );
        if let Ok(policy) = policy.parse() {
            response
                .headers_mut()
                .insert(header::CONTENT_SECURITY_POLICY, policy);
        }
    }
    response
}
async fn approve(
    State(server): State<BrowserServer>,
    headers: HeaderMap,
    Form(input): Form<HashMap<String, String>>,
) -> Response {
    let issuer = match origin(&server, &headers) {
        Ok(value) => value,
        Err(status) => return status.into_response(),
    };
    if !server.valid_origin(&headers) || !server.authorized(&headers) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let request: HashMap<String, String> = match input
        .get("request")
        .and_then(|s| serde_json::from_str(s).ok())
    {
        Some(value) => value,
        None => return error(StatusCode::BAD_REQUEST, "invalid_request"),
    };
    if let Err(status) = validate_authorization(&server, &issuer, &request).await {
        return error(status, "invalid_request");
    }
    let execute = input.get("execute").is_some_and(|s| s == "true");
    if execute
        && !request
            .get("scope")
            .is_some_and(|s| s.split_whitespace().any(|s| s == "execute"))
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    let projects: Vec<_> = input
        .iter()
        .filter(|(k, _)| k.starts_with("project_"))
        .map(|(_, v)| v)
        .collect();
    match call(
        &server,
        "ManageMcpConnections",
        json!({"action":"authorize","request":request,"projects":projects,"execute":execute}),
    )
    .await
    {
        Ok(value) => {
            let mut target = match value["redirectUri"]
                .as_str()
                .and_then(|v| url::Url::parse(v).ok())
            {
                Some(value) => value,
                None => return StatusCode::BAD_REQUEST.into_response(),
            };
            target
                .query_pairs_mut()
                .append_pair("code", value["code"].as_str().unwrap_or(""));
            if let Some(state) = request.get("state") {
                target.query_pairs_mut().append_pair("state", state);
            }
            Redirect::to(target.as_str()).into_response()
        }
        Err(status) => error(status, "invalid_request"),
    }
}
async fn connections(State(server): State<BrowserServer>, headers: HeaderMap) -> Response {
    let issuer = match origin(&server, &headers) {
        Ok(value) => value,
        Err(status) => return status.into_response(),
    };
    if let Some(response) = owner(&server, &headers) {
        return response;
    }
    let grants = match call(&server, "ManageMcpConnections", json!({"action":"list"})).await {
        Ok(value) => value,
        Err(status) => return status.into_response(),
    };
    let mut body = format!(
        "<p>Add this MCP URL in your other app and choose OAuth authentication.</p><p><code>{}/mcp</code></p><p>An app can be granted projects on this computer and on your other computers signed in to the same account.</p><h2>Connected apps</h2>",
        escape(&issuer)
    );
    if url::Url::parse(&issuer)
        .ok()
        .is_some_and(|url| matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]")))
    {
        body.push_str("<p>This local URL works only for apps on this computer. For a hosted assistant, configure browser access with a reachable trusted HTTPS address.</p>");
    }
    for grant in grants.as_array().into_iter().flatten() {
        let projects = grant["projects"].as_array().map_or(0, Vec::len);
        body.push_str(&format!("<form method=\"post\"><input type=\"hidden\" name=\"id\" value=\"{}\"><p><b>{}</b><br>{} access. {} projects.</p><button>Revoke</button></form>",escape(grant["id"].as_str().unwrap_or("")),escape(grant["name"].as_str().unwrap_or("")),if grant["execute"] == true {"Read and execution"} else {"Read-only"},projects));
    }
    sign_in_page("Use Zuse in another app", body)
}
async fn manage(
    State(server): State<BrowserServer>,
    headers: HeaderMap,
    Form(input): Form<HashMap<String, String>>,
) -> Response {
    if origin(&server, &headers).is_err()
        || !server.valid_origin(&headers)
        || !server.authorized(&headers)
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    match call(
        &server,
        "ManageMcpConnections",
        json!({"action":"revoke","id":input.get("id")}),
    )
    .await
    {
        Ok(_) => Redirect::to("/mcp/connect").into_response(),
        Err(status) => status.into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{body::Body, http::Request};
    use tower::ServiceExt;
    use zuse_rpc::{RpcError, RpcReply};

    /// Answers like the runtime host: unbound calls are refused.
    struct WorkspaceHost;
    #[async_trait::async_trait]
    impl RpcService for WorkspaceHost {
        async fn handle(&self, method: &str, params: Value) -> Result<RpcReply, RpcError> {
            if method == zuse_rpc::methods::ENGINE_INFO {
                return RpcReply::value(
                    &json!({"capabilities":["workspace-runtime-binding:front"]}),
                );
            }
            if params["_zuseProfile"] != "front" {
                return Err(RpcError::Failed("Workspace changed".into()));
            }
            RpcReply::value(&json!({"client_id":"app"}))
        }
    }

    #[tokio::test]
    async fn oauth_registration_reaches_the_workspace_in_front() {
        let app = BrowserServer::new(Arc::new(WorkspaceHost), "a".repeat(64), None)
            .unwrap()
            .router(std::path::PathBuf::from("missing-fixture-assets"));
        let request = Request::builder()
            .method("POST")
            .uri("/mcp/oauth/register")
            .header("host", "localhost:27656")
            .header("content-type", "application/json")
            .body(Body::from(
                json!({"client_name":"App","redirect_uris":["http://127.0.0.1:1/cb"]}).to_string(),
            ))
            .unwrap();
        assert_eq!(
            app.oneshot(request).await.unwrap().status(),
            StatusCode::CREATED
        );
    }
}
