//! Log why a chat's message or computer action was refused. Clients turn
//! some refusals into generic text, so without this a 4xx code on these
//! routes is lost. Logs only the code, workspace id and route template:
//! never a message, header or body. The gateway upgrade is included: a
//! runtime's first upgrade also commits its storage binding, and a refusal
//! there was otherwise invisible on the server. Backup chunk uploads are
//! included, with server errors too: older capture helpers report every
//! rejected upload as one generic failure. Runtime provider grants are
//! included with server errors as well: a runtime shows every failed grant as
//! "reconnecting", so the code here is the only record of why. The gateway
//! upgrade also logs server errors, which a desktop only sees as a closed
//! socket. Every logged route logs its server errors (at warn) as well as
//! its refusals: a desktop shows a 5xx only as "not confirmed", so this line
//! is the server's record of what failed.
//!
//! A request of the message routes also has an id ([`REQUEST`]): the
//! sender's own when it sent one, else one made here. Every log line of the
//! request carries it as `request` and the reply names it, so what an app
//! logged about a send finds what the server did with it.
use crate::error::ErrorCode;
use axum::{
    extract::{MatchedPath, Request},
    http::{HeaderMap, HeaderValue},
    middleware::Next,
    response::Response,
};
use tracing::Instrument;

/// The header that names one request of the message routes.
pub(super) const REQUEST: &str = "x-zuse-request";

/// The sender's id for its request when it is shaped like one (letters,
/// digits, `-` and `_`, at most 64), else a new one. Never logged otherwise.
fn request_id(headers: &HeaderMap) -> String {
    headers
        .get(REQUEST)
        .and_then(|value| value.to_str().ok())
        .filter(|id| {
            (1..=64).contains(&id.len())
                && id
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
        })
        .map_or_else(|| uuid::Uuid::new_v4().simple().to_string(), str::to_owned)
}

/// The message routes: submit, read and act.
fn names_requests(route: &str) -> bool {
    route
        .strip_prefix("/v1/cloud/workspaces/{id}/conversations/")
        .is_some_and(|rest| rest.contains("/messages"))
}

const ARCHIVE_OBJECT: &str = "archive/{operation}/{object}";
const GATEWAY: &str = "gateway";

/// The routes a chat's messages and computer actions go through.
fn logged(route: &str) -> bool {
    let Some(rest) = route.strip_prefix("/v1/cloud/workspaces/{id}/") else {
        return false;
    };
    let first = rest.split('/').next().unwrap_or_default();
    if rest == ARCHIVE_OBJECT || rest.starts_with("runtime/providers/") {
        return true;
    }
    matches!(
        first,
        "task-commands" | "computer-recreations" | "runtime-repairs" | "allocations" | "commands"
    ) || (first == "conversations" && rest.contains("/messages"))
        || matches!(
            rest,
            "pause" | "resume" | "archive" | "unarchive" | "delete" | "runtime/lifecycle" | GATEWAY
        )
}

pub(super) async fn log(request: Request, next: Next) -> Response {
    let route = request
        .extensions()
        .get::<MatchedPath>()
        .map(|path| path.as_str().to_owned())
        .filter(|route| logged(route));
    let Some(route) = route else {
        return next.run(request).await;
    };
    // Path segment 4 is `{id}` in every logged template.
    let workspace = request
        .uri()
        .path()
        .split('/')
        .nth(4)
        .unwrap_or_default()
        .to_owned();
    let named = names_requests(&route).then(|| request_id(request.headers()));
    let span = match &named {
        Some(id) => tracing::info_span!("request", request = %id),
        None => tracing::Span::none(),
    };
    let mut response = next.run(request).instrument(span.clone()).await;
    if let Some(id) = named.and_then(|id| HeaderValue::from_str(&id).ok()) {
        response.headers_mut().insert(REQUEST, id);
    }
    let _request = span.enter();
    let status = response.status();
    let code = response.extensions().get::<ErrorCode>().map_or("", |c| c.0);
    if status.is_server_error() {
        tracing::warn!(
            status = status.as_u16(),
            code,
            workspace = %workspace,
            route = %route,
            "Cloud workspace request failed"
        );
    } else if status.is_client_error() {
        tracing::info!(
            status = status.as_u16(),
            code,
            workspace = %workspace,
            route = %route,
            "Cloud workspace request refused"
        );
    }
    response
}

#[cfg(test)]
mod tests {
    use super::*;
    /// A request of the message routes is answered with its id: the sender's
    /// own when it is shaped like one, a new one otherwise. Other routes
    /// name none.
    #[tokio::test]
    async fn a_request_of_the_message_routes_is_answered_with_its_id() {
        use axum::{Router, body::Body, routing::get};
        use tower::ServiceExt;
        const MESSAGES: &str = "/v1/cloud/workspaces/{id}/conversations/{session}/messages";
        let app = Router::new()
            .route(MESSAGES, get(|| async { "" }))
            .route("/v1/cloud/workspaces/{id}/pause", get(|| async { "" }))
            .route_layer(axum::middleware::from_fn(log));
        let ask = |path: &'static str, sent: Option<&'static str>| {
            let app = app.clone();
            async move {
                let mut request = axum::http::Request::get(path);
                if let Some(sent) = sent {
                    request = request.header(REQUEST, sent);
                }
                let response = app.oneshot(request.body(Body::empty()).unwrap()).await;
                let id = response.unwrap().headers().get(REQUEST).cloned();
                id.map(|id| id.to_str().unwrap().to_owned())
            }
        };
        let messages = "/v1/cloud/workspaces/w/conversations/s/messages";
        assert_eq!(
            ask(messages, Some("send-7_a")).await.as_deref(),
            Some("send-7_a")
        );
        let made = ask(messages, None).await.expect("an id of the server's");
        assert_eq!(made.len(), 32);
        let replaced = ask(messages, Some("not an id")).await.unwrap();
        assert_ne!(replaced, "not an id");
        assert_eq!(ask("/v1/cloud/workspaces/w/pause", Some("p")).await, None);
        assert!(names_requests(
            "/v1/cloud/workspaces/{id}/conversations/{session}/messages/{message}/act"
        ));
        assert!(!names_requests(
            "/v1/cloud/workspaces/{id}/conversations/{session}/settings"
        ));
    }
    #[test]
    fn backup_chunk_uploads_are_logged() {
        assert!(logged(
            "/v1/cloud/workspaces/{id}/archive/{operation}/{object}"
        ));
        assert!(logged("/v1/cloud/workspaces/{id}/archive"));
        assert!(!logged("/v1/cloud/workspaces/{id}/archive/{operation}"));
        assert!(!logged(
            "/v1/cloud/workspaces/{id}/runtime/transcript-checkpoint"
        ));
    }
    #[test]
    fn provider_grants_gateway_and_task_commands_are_logged() {
        // Every logged route logs its server errors too.
        assert!(logged(
            "/v1/cloud/workspaces/{id}/runtime/providers/{provider}/grant"
        ));
        assert!(logged("/v1/cloud/workspaces/{id}/gateway"));
        assert!(logged("/v1/cloud/workspaces/{id}/task-commands"));
        assert!(logged(
            "/v1/cloud/workspaces/{id}/conversations/{session}/messages/{message}/act"
        ));
        assert!(!logged(
            "/v1/cloud/workspaces/{id}/conversations/{session}/settings"
        ));
        assert!(logged("/v1/cloud/workspaces/{id}/pause"));
    }
}
