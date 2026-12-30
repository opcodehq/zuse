//! Other apps reaching a computer's MCP server. The relay passes on a fixed
//! set of requests and answers with nothing but JSON: phones run the web app
//! from this same address, so no computer may put a page of its own here. The
//! one page is the relay's, and only shows a code.
//!
//! Unlike a phone's session this is ordinary HTTPS, which the relay could
//! read. The computer checks every request against what its owner allowed.
use super::{
    broker::RelayBroker,
    exchange::{self, Frame},
};
use axum::{
    Router,
    body::Bytes,
    extract::{DefaultBodyLimit, Path, State, ws::Message},
    http::{HeaderMap, HeaderValue, Method, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use futures::{SinkExt, StreamExt};
use std::time::Duration;
use zuse_protocol::phone_relay::{APPS_PATH, AppReply, AppRequest, ToHost};

const REQUEST_LIMIT: usize = 128 * 1024;
const REPLY_LIMIT: usize = 16 * 1024 * 1024;
/// A tool may wait for an agent's turn.
const LONGEST: Duration = Duration::from_secs(15 * 60);
const PING: Duration = Duration::from_secs(25);

pub(super) fn routes() -> Router<RelayBroker> {
    let at = |path: &str| format!("{APPS_PATH}/{{address}}{path}");
    let known = |name: &str, end: &str| format!("/.well-known/{name}{APPS_PATH}/{{address}}{end}");
    let resource = "oauth-protected-resource";
    let server = "oauth-authorization-server";
    let mut router = Router::new()
        .route(&at("/mcp"), post(pass::<Mcp>))
        .route(&at("/mcp/oauth/register"), post(pass::<Register>))
        .route(&at("/mcp/oauth/token"), post(pass::<Token>))
        .route(&at("/mcp/oauth/ask"), post(pass::<Ask>))
        .route(&at("/mcp/oauth/authorize"), get(page))
        .route("/apps-connect.js", get(script));
    // Apps look for these in either place.
    for path in [
        at("/.well-known/oauth-protected-resource"),
        at("/.well-known/oauth-protected-resource/mcp"),
        known(resource, ""),
        known(resource, "/mcp"),
    ] {
        router = router.route(&path, get(pass::<Resource>));
    }
    for path in [
        at("/.well-known/oauth-authorization-server"),
        known(server, ""),
    ] {
        router = router.route(&path, get(pass::<Server>));
    }
    router.layer(DefaultBodyLimit::max(REQUEST_LIMIT))
}

/// Where a request goes on the computer.
trait Target: Send + 'static {
    const PATH: &'static str;
}
macro_rules! target {
    ($($name:ident $path:literal)*) => {$(
        struct $name;
        impl Target for $name { const PATH: &'static str = $path; }
    )*};
}
target! {
    Mcp "/mcp"
    Register "/mcp/oauth/register"
    Token "/mcp/oauth/token"
    Ask "/mcp/oauth/ask"
    Resource "/.well-known/oauth-protected-resource/mcp"
    Server "/.well-known/oauth-authorization-server"
}

async fn pass<T: Target>(
    State(broker): State<RelayBroker>,
    Path(address): Path<String>,
    method: Method,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let text = |name: header::HeaderName| Some(headers.get(name)?.to_str().ok()?.to_owned());
    let request = AppRequest {
        method: method.to_string(),
        path: T::PATH.into(),
        authorization: text(header::AUTHORIZATION),
        content_type: text(header::CONTENT_TYPE),
        mcp_protocol_version: text(header::HeaderName::from_static("mcp-protocol-version")),
    };
    let passed = tokio::select! { biased;
        _ = broker.shutdown.cancelled() => Err(StatusCode::SERVICE_UNAVAILABLE),
        passed = tokio::time::timeout(LONGEST, broker.pass_request(&address, request, body)) => {
            passed.unwrap_or(Err(StatusCode::GATEWAY_TIMEOUT))
        }
    };
    let (reply, body) = match passed {
        Ok(reply) => reply,
        Err(status) => return status.into_response(),
    };
    let status = StatusCode::from_u16(reply.status)
        .ok()
        .filter(|status| {
            status.is_success() || status.is_client_error() || status.is_server_error()
        })
        .unwrap_or(StatusCode::BAD_GATEWAY);
    let mut response = (
        status,
        [
            (header::CONTENT_TYPE, "application/json"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        body,
    )
        .into_response();
    if let Some(value) = reply
        .www_authenticate
        .and_then(|value| HeaderValue::from_str(&value).ok())
    {
        response
            .headers_mut()
            .insert(header::WWW_AUTHENTICATE, value);
    }
    response
}
impl RelayBroker {
    async fn pass_request(
        &self,
        address: &str,
        request: AppRequest,
        body: Bytes,
    ) -> Result<(AppReply, Bytes), StatusCode> {
        let gone = StatusCode::SERVICE_UNAVAILABLE;
        let busy = StatusCode::TOO_MANY_REQUESTS;
        let _permit = self
            .sessions
            .clone()
            .try_acquire_owned()
            .map_err(|_| busy)?;
        let host = self.hub().apps.get(address).copied().ok_or(gone)?;
        let (account, _call, answered) =
            self.call(host, address, |call| ToHost::Request { call })?;
        let _place = account
            .sessions
            .clone()
            .try_acquire_owned()
            .map_err(|_| busy)?;
        let socket = Self::answered(answered).await?;
        if !account.take(body.len()) {
            return Err(busy);
        }
        let (to, from) = socket.split();
        let mut to = Box::pin(to.with(|frame| {
            futures::future::ready(Ok::<_, axum::Error>(match frame {
                Frame::Head(text) => Message::Text(text.into()),
                Frame::Body(piece) => Message::Binary(piece),
                Frame::Alive => Message::Ping(Bytes::new()),
            }))
        }));
        let mut from = from.map(|message| match message.ok()? {
            Message::Text(text) => Some(Frame::Head(text.as_str().to_owned())),
            Message::Binary(piece) => Some(Frame::Body(piece)),
            Message::Ping(_) | Message::Pong(_) => Some(Frame::Alive),
            Message::Close(_) => None,
        });
        let failed = StatusCode::BAD_GATEWAY;
        exchange::write(&mut to, &request, body)
            .await
            .ok_or(failed)?;
        let mut ping = tokio::time::interval(PING);
        let keep = async {
            loop {
                ping.tick().await;
                // Reading notices when the computer is gone.
                let _ = to.send(Frame::Alive).await;
            }
        };
        let reply = tokio::select! {
            reply = exchange::read(&mut from, REPLY_LIMIT) => reply,
            () = keep => None,
        };
        let (reply, body): (AppReply, Bytes) = reply.ok_or(failed)?;
        account.take(body.len());
        Ok((reply, body))
    }
}

/// Asks the computer, shows the code, and goes back to the app once the
/// owner has answered there. Nothing the computer sends is shown as HTML.
async fn page() -> Response {
    (
        [
            (header::CACHE_CONTROL, "no-store"),
            (header::X_FRAME_OPTIONS, "DENY"),
            (header::CONTENT_TYPE, "text/html; charset=utf-8"),
            (
                header::CONTENT_SECURITY_POLICY,
                "default-src 'none'; script-src 'self'; connect-src 'self'; style-src 'unsafe-inline'; form-action 'none'; frame-ancestors 'none'; base-uri 'none'",
            ),
        ],
        include_str!("connect.html"),
    )
        .into_response()
}
async fn script() -> Response {
    (
        [
            (header::CONTENT_TYPE, "text/javascript"),
            (header::CACHE_CONTROL, "no-cache"),
        ],
        include_str!("connect.js"),
    )
        .into_response()
}
