//! Log why a chat's message or computer action was refused. Clients turn
//! some refusals into generic text, so without this a 4xx code on these
//! routes is lost. Logs only the code, workspace id and route template:
//! never a message, header or body.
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
        "pause" | "resume" | "archive" | "unarchive" | "delete" | "runtime/lifecycle"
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

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn logs_message_and_computer_action_routes_only() {
        for route in [
            "/v1/cloud/workspaces/{id}/task-commands",
            "/v1/cloud/workspaces/{id}/task-commands/{command}",
            "/v1/cloud/workspaces/{id}/resume",
            "/v1/cloud/workspaces/{id}/pause",
            "/v1/cloud/workspaces/{id}/runtime/lifecycle",
            "/v1/cloud/workspaces/{id}/computer-recreations/{operation}/retry",
        ] {
            assert!(logged(route), "{route}");
        }
        for route in [
            "/v1/cloud/workspaces",
            "/v1/cloud/workspaces/{id}",
            "/v1/cloud/workspaces/{id}/archive/{operation}/{object}",
            "/v1/cloud/workspaces/{id}/runtime/update",
            "/v1/cloud/billing/summary",
        ] {
            assert!(!logged(route), "{route}");
        }
    }

    #[tokio::test]
    async fn a_refusal_keeps_its_code_for_the_log() {
        use axum::{Router, body::Body, routing::post};
        use tower::ServiceExt;
        let app = Router::new()
            .route(
                "/v1/cloud/workspaces/{id}/task-commands",
                post(|| async {
                    Err::<(), _>(crate::error::ApiError::forbidden("cloud_usage_hold"))
                }),
            )
            .route_layer(axum::middleware::from_fn(log));
        let response = app
            .oneshot(
                Request::post("/v1/cloud/workspaces/workspace_a/task-commands")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), axum::http::StatusCode::FORBIDDEN);
        assert_eq!(
            response.extensions().get::<ErrorCode>().map(|c| c.0),
            Some("cloud_usage_hold")
        );
    }
}
