//! Stable loopback credentials keep retained provider processes independent of grant renewal.
use super::*;
use axum::{
    Router,
    body::{Body, to_bytes},
    extract::{Request, State},
    http::{StatusCode, header},
    response::Response,
};
use futures::TryStreamExt;
pub(super) struct Endpoint {
    pub url: String,
    pub secret: Zeroizing<String>,
    task: tokio::task::JoinHandle<()>,
}
impl Drop for Endpoint {
    fn drop(&mut self) {
        self.task.abort();
    }
}
#[derive(Clone)]
struct Proxy {
    broker: std::sync::Weak<ProviderBroker>,
    secret: Arc<Zeroizing<String>>,
    client: reqwest::Client,
}
impl Endpoint {
    pub async fn start(broker: std::sync::Weak<ProviderBroker>) -> Result<Self> {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let url = format!("http://{}/v1", listener.local_addr()?);
        let secret = Zeroizing::new(format!(
            "{}{}",
            uuid::Uuid::new_v4().simple(),
            uuid::Uuid::new_v4().simple()
        ));
        let state = Proxy {
            broker,
            secret: Arc::new(Zeroizing::new(secret.to_string())),
            client: reqwest::Client::builder()
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .connect_timeout(std::time::Duration::from_secs(10))
                .timeout(std::time::Duration::from_secs(1800))
                .build()?,
        };
        let app = Router::new().fallback(forward).with_state(state);
        let task = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        Ok(Self { url, secret, task })
    }
}
async fn forward(State(state): State<Proxy>, request: Request) -> Result<Response, StatusCode> {
    let token = request
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .or_else(|| {
            request
                .headers()
                .get("x-api-key")
                .and_then(|value| value.to_str().ok())
        });
    if token != Some(state.secret.as_str()) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    let path = request
        .uri()
        .path()
        .trim_start_matches('/')
        .strip_prefix("v1/")
        .unwrap_or(request.uri().path().trim_start_matches('/'))
        .to_owned();
    if !matches!(
        path.as_str(),
        "models" | "messages" | "messages/count_tokens" | "responses" | "chat/completions"
    ) {
        return Err(StatusCode::NOT_FOUND);
    }
    if request.method() != axum::http::Method::GET && request.method() != axum::http::Method::POST {
        return Err(StatusCode::METHOD_NOT_ALLOWED);
    }
    let broker = state
        .broker
        .upgrade()
        .ok_or(StatusCode::SERVICE_UNAVAILABLE)?;
    let credential = broker
        .credential()
        .await
        .map_err(|_| StatusCode::UNAUTHORIZED)?;
    if credential.method != "proxy" {
        return Err(StatusCode::UNAUTHORIZED);
    }
    let mut url = broker
        .authority
        .model_proxy_url(
            broker.provider,
            credential
                .proxy_base_url
                .as_deref()
                .ok_or(StatusCode::UNAUTHORIZED)?,
        )
        .map_err(|_| StatusCode::UNAUTHORIZED)?;
    url.set_path(&format!("{}/{}", url.path(), path));
    let mut outgoing = state
        .client
        .request(request.method().clone(), url)
        .bearer_auth(credential.secret.as_str());
    for name in [
        "content-type",
        "anthropic-version",
        "anthropic-beta",
        "openai-beta",
    ] {
        if let Some(value) = request.headers().get(name) {
            outgoing = outgoing.header(name, value);
        }
    }
    let bytes = to_bytes(request.into_body(), 8 * 1024 * 1024)
        .await
        .map_err(|_| StatusCode::PAYLOAD_TOO_LARGE)?;
    let upstream = outgoing
        .body(bytes)
        .send()
        .await
        .map_err(|_| StatusCode::BAD_GATEWAY)?;
    let mut response = Response::builder().status(upstream.status());
    for name in ["content-type", "cache-control", "x-request-id"] {
        if let Some(value) = upstream.headers().get(name) {
            response = response.header(name, value);
        }
    }
    response
        .body(Body::from_stream(upstream.bytes_stream().map_err(|_| {
            std::io::Error::other("model_proxy_stream_interrupted")
        })))
        .map_err(|_| StatusCode::BAD_GATEWAY)
}
