//! Log why a chat's message or computer action was refused. Clients turn
//! some refusals into generic text, so without this a 4xx code on these
//! routes is lost. Logs only the code, workspace id and route template:
//! never a message, header or body. The gateway upgrade is included: a
//! runtime's first upgrade also commits its storage binding, and a refusal
//! there was otherwise invisible on the server.
use crate::error::ErrorCode;
use axum::{
    extract::{MatchedPath, Request},
    middleware::Next,
    response::Response,
};

/// The routes a chat's messages and computer actions go through.
fn logged(route: &str) -> bool {
    let Some(rest) = route.strip_prefix("/v1/cloud/workspaces/{id}/") else {
        return false;
    };
    let first = rest.split('/').next().unwrap_or_default();
    matches!(
        first,
        "task-commands" | "computer-recreations" | "runtime-repairs" | "allocations" | "commands"
    ) || matches!(
        rest,
        "pause" | "resume" | "archive" | "unarchive" | "delete" | "runtime/lifecycle" | "gateway"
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
    if response.status().is_client_error() {
        let code = response.extensions().get::<ErrorCode>().map_or("", |c| c.0);
        tracing::info!(
            status = response.status().as_u16(),
            code,
            workspace = %workspace,
            route = %route,
            "Cloud workspace request refused"
        );
    }
    response
}
