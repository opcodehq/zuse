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
use crate::error::ErrorCode;
use axum::{
    extract::{MatchedPath, Request},
    middleware::Next,
    response::Response,
};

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
    let response = next.run(request).await;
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
