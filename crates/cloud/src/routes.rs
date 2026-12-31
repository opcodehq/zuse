mod account_events;
#[cfg(test)]
mod account_events_test;
mod automations;
pub(crate) mod body_deadline;
mod bridge_approvals;
mod bridge_computers;
mod bridge_proof;
mod bridge_tasks;
#[cfg(test)]
mod bridge_tests;
pub(crate) mod chat_sharing;
mod cloud_orchestration;
mod drive;
mod github_organizations;
mod github_pull_request_links;
mod handoffs;
mod interns;
mod machine_setup;
mod phones;
mod previews;
mod provider_connections;
mod publications;
mod recreations;
mod refusal_log;
mod task_commands;
pub(crate) mod workspace_administration;
mod workspace_automations;
mod workspace_defaults;
pub(crate) mod workspace_members;
pub(crate) mod workspace_model_controls;
mod workspace_models;
use crate::{
    access::{self, Access, AccessKind},
    archive,
    auth::Identity,
    error::ApiError,
    gateway::Hub,
    runtime::{BootstrapAck, BootstrapRequest, RenewRequest, RuntimeControl},
    store::{Store, computers::Which},
};
use axum::{
    Json, Router,
    body::Bytes,
    extract::{DefaultBodyLimit, Path, Query, State, WebSocketUpgrade, rejection::JsonRejection},
    http::{HeaderMap, HeaderValue, Method, StatusCode, header},
    middleware,
    response::{IntoResponse, Response},
    routing::{get, post},
};
pub(crate) use bridge_tasks::quiet::Quiet;
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;
use tower_http::cors::CorsLayer;
pub(crate) use workspace_models::scoped as workspace_scoped;

#[derive(Clone)]
pub struct AppState {
    pub store: Store,
    pub identity: Arc<dyn Identity>,
    pub organizations_enabled: bool,
    pub runtime: Option<Arc<RuntimeControl>>,
    pub gateway: Arc<Hub>,
}

impl AppState {
    pub(crate) async fn access(
        &self,
        headers: &HeaderMap,
        kind: AccessKind,
    ) -> Result<Access, ApiError> {
        let access = self.setup_access(headers, kind).await?;
        let Some(member) = &access.membership else {
            return Ok(access);
        };
        if matches!(kind, AccessKind::Content) {
            // Native configured servers apply the same departure/enrollment gate
            // to fresh history and settings as to execution, membership and seat
            // included. Without that authority they are checked here.
            if let Some(runtime) = self
                .runtime
                .as_ref()
                .filter(|r| r.scope_authority_configured())
            {
                runtime.scope_admission(&access).await?;
            } else if let access::Scope::Organization { organization_id } = &access.scope {
                workspace_members::require_content_membership(
                    &self.store.pool,
                    organization_id,
                    &member.id,
                )
                .await?;
                workspace_members::require_workspace_seat(
                    &self.store.pool,
                    organization_id,
                    &member.id,
                    chrono::Utc::now().timestamp_millis(),
                )
                .await?;
            }
        }
        Ok(access)
    }
    async fn setup_access(
        &self,
        headers: &HeaderMap,
        kind: AccessKind,
    ) -> Result<Access, ApiError> {
        let access = access::authorize(
            self.identity.as_ref(),
            headers,
            kind,
            self.organizations_enabled,
        )
        .await?;
        Ok(access)
    }
}

/// Dedicated relay listener: no account, billing, credential or lifecycle HTTP API.
/// Ticket issuance remains the responsibility of the compatible control-plane API.
pub fn gateway_router(state: AppState, origins: Vec<HeaderValue>) -> Router {
    let origins = Arc::new(origins);
    let gateway_origins = origins.clone();
    Router::new()
        .route("/healthz", get(health))
        .route("/readyz", get(ready))
        .route(
            "/v1/cloud/workspaces/{id}/gateway",
            get(move |state, path, query, headers: HeaderMap, ws| {
                let origins = gateway_origins.clone();
                async move { gateway_upgrade(state, path, query, headers, ws, origins).await }
            }),
        )
        .layer(middleware::map_response(private_response))
        .layer(
            CorsLayer::new()
                .allow_origin(origins.as_ref().clone())
                .allow_methods([Method::GET])
                .allow_headers([header::AUTHORIZATION]),
        )
        .with_state(state)
}

#[cfg(test)]
mod gateway_listener_tests {
    use super::*;
    use axum::{body::Body, http::Request};
    use tower::ServiceExt;

    struct UnusedIdentity;
    #[async_trait::async_trait]
    impl Identity for UnusedIdentity {
        async fn verify(&self, _: &str) -> Result<crate::auth::Principal, ApiError> {
            panic!("HTTP account authentication must not be reachable on the relay listener")
        }
        async fn membership(&self, _: &str, _: &str) -> Result<crate::auth::Membership, ApiError> {
            panic!("HTTP organization lookup must not be reachable on the relay listener")
        }
    }

    #[tokio::test]
    async fn gateway_listener_excludes_control_plane_routes() {
        let pool = sqlx::postgres::PgPoolOptions::new()
            .connect_lazy("postgres://unused:unused@127.0.0.1:1/unused")
            .unwrap();
        let app = gateway_router(
            AppState {
                store: Store::from_pool(pool),
                identity: Arc::new(UnusedIdentity),
                organizations_enabled: false,
                runtime: None,
                gateway: Arc::new(Hub::default()),
            },
            vec![],
        );
        for (method, path) in [
            ("GET", "/v1/cloud/context"),
            ("GET", "/v1/cloud/workspaces"),
            ("POST", "/v1/cloud/workspaces"),
            ("POST", "/v1/cloud/workspaces/test/gateway/ticket"),
            ("POST", "/v1/cloud/workspaces/test/runtime/bootstrap"),
            ("POST", "/v1/cloud/workspaces/test/resume"),
            ("GET", "/v1/cloud/billing/summary"),
        ] {
            let response = app
                .clone()
                .oneshot(
                    Request::builder()
                        .method(method)
                        .uri(path)
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::NOT_FOUND, "{method} {path}");
        }
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/healthz")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
        let response = app
            .oneshot(
                Request::builder()
                    .uri("/v1/cloud/workspaces/test/gateway")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        // The WebSocket route is registered but rejects a request without upgrade headers.
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    }
}

pub fn router(state: AppState, origins: Vec<HeaderValue>) -> Router {
    let github_webhook_gate = body_deadline::webhook_gate();
    let origins = Arc::new(origins);
    let gateway_origins = origins.clone();
    let event_origins = origins.clone();
    let account_events = state.store.events.clone();
    let cors = CorsLayer::new()
        .allow_origin(origins.as_ref().clone())
        .allow_methods(
            if state.runtime.is_some()
                || state.store.devices.is_some()
                || state.store.billing_writes_enabled()
                || state.store.project_writes_enabled()
                || state.store.image_writes_enabled()
                || state.store.connections.is_some()
                || state.store.computers.is_some()
                || state.store.plugins.is_some()
                || state.store.provider_connections.is_some()
                || state.store.inference.is_some()
            {
                vec![Method::GET, Method::POST, Method::PUT, Method::DELETE]
            } else {
                vec![Method::GET]
            },
        )
        .allow_headers([
            header::AUTHORIZATION,
            header::CONTENT_TYPE,
            header::HeaderName::from_static("x-zuse-request-id"),
            header::HeaderName::from_static(refusal_log::REQUEST),
            header::HeaderName::from_static("x-zuse-chat-id"),
            header::HeaderName::from_static("dpop"),
            header::HeaderName::from_static("x-zuse-workspace"),
            header::HeaderName::from_static("x-zuse-device-id"),
            header::HeaderName::from_static("mcp-protocol-version"),
            header::HeaderName::from_static("mcp-session-id"),
            header::HeaderName::from_static("last-event-id"),
            header::IF_NONE_MATCH,
        ])
        .expose_headers([
            header::ETAG,
            header::HeaderName::from_static(refusal_log::REQUEST),
        ]);
    let mut app = Router::new()
        .route(
            "/v1/cloud/events/ticket",
            post(account_events::ticket).layer(DefaultBodyLimit::max(4096)),
        )
        .route(
            "/v1/cloud/events",
            get(move |state, headers, ws| {
                let origins = event_origins.clone();
                async move { account_events::upgrade(state, headers, ws, origins).await }
            }),
        )
        .merge(automations::routes())
        .merge(drive::routes())
        .merge(interns::routes())
        .merge(crate::shared_chats::routes())
        .route("/healthz", get(health))
        .route("/readyz", get(ready))
        .route(
            "/v1/account",
            get(account_deletion_impact).delete(delete_account),
        )
        .route("/v1/environments", get(environments))
        .route(
            "/v1/client/environment-links",
            post(native_link).layer(DefaultBodyLimit::max(32768)),
        )
        .route(
            "/v1/client/environment-link-challenges",
            post(native_link_challenge),
        )
        .route(
            "/v1/client/environment-unlink",
            post(native_unlink).layer(DefaultBodyLimit::max(4096)),
        )
        .route(
            "/v1/environments/{id}/heartbeat",
            post(native_heartbeat).layer(DefaultBodyLimit::max(32768)),
        )
        .route(
            "/v1/environments/{id}/connect",
            post(native_connect).layer(DefaultBodyLimit::max(4096)),
        )
        .route(
            "/v1/mobile/devices",
            post(register_native_device).layer(DefaultBodyLimit::max(8192)),
        )
        .route(
            "/v1/client/dpop-token",
            post(device_access_token).layer(DefaultBodyLimit::max(4096)),
        )
        .route(
            "/v1/cloud/workspaces/{workspace}/chats/{chat}/computer-results/{request}",
            axum::routing::delete(bridge_tasks::cancel),
        )
        .route(
            "/v1/cloud/workspaces/{workspace}/runtime/computer-tasks",
            post(bridge_tasks::runtime_tasks).layer(DefaultBodyLimit::max(24 * 1024)),
        )
        .route(
            "/v1/cloud/bridge/host-task",
            post(bridge_tasks::host).layer(DefaultBodyLimit::max(524288)),
        )
        .route(
            "/v1/cloud/workspaces/{workspace}/chats/{chat}/computer-tasks",
            get(bridge_tasks::list)
                .post(bridge_tasks::request)
                .layer(DefaultBodyLimit::max(24 * 1024)),
        )
        .route(
            "/v1/cloud/workspaces/{workspace}/chats/{chat}/computer-results",
            get(bridge_tasks::results),
        )
        .route(
            "/v1/cloud/workspaces/{workspace}/chats/{chat}/computer-owners",
            get(bridge_tasks::owners),
        )
        .route(
            "/v1/cloud/bridge/computers",
            get(bridge_computers::list)
                .post(bridge_computers::enroll)
                .layer(DefaultBodyLimit::max(2048)),
        )
        .route(
            "/v1/cloud/bridge/computers/{device}",
            axum::routing::delete(bridge_computers::forget)
                .patch(bridge_computers::rename)
                .layer(DefaultBodyLimit::max(1024)),
        )
        .route(
            "/v1/cloud/workspaces/{workspace}/chats/{chat}/attached-computers",
            get(bridge_computers::attached),
        )
        .route(
            "/v1/cloud/workspaces/{workspace}/chats/{chat}/device-approvals",
            get(bridge_approvals::pending),
        )
        .route(
            "/v1/cloud/workspaces/{workspace}/chats/{chat}/device-approvals/{request}",
            post(bridge_approvals::decide).layer(DefaultBodyLimit::max(1024)),
        )
        .route(
            "/v1/cloud/workspaces/{workspace}/chats/{chat}/attached-computers/{device}",
            axum::routing::put(bridge_computers::attach).delete(bridge_approvals::detach),
        )
        .route(
            "/v1/cloud/bridge/primary",
            post(bridge_computers::claim_primary).layer(DefaultBodyLimit::max(1024)),
        )
        .route(
            "/v1/cloud/workspaces/{workspace}/chats/{chat}/primary-computer",
            get(bridge_computers::primary).delete(bridge_computers::clear_primary),
        )
        .route(
            "/v1/cloud/bridge/computers/{device}/always-allow",
            axum::routing::delete(bridge_approvals::revoke_always),
        )
        .route("/v1/cloud/context", get(context))
        .route("/v1/cloud/capabilities", get(computer_capabilities))
        .route(
            "/v1/cloud/projects/{project}/secrets",
            get(list_workload_secrets).post(save_workload_secret),
        )
        .route(
            "/v1/cloud/projects/{project}/secrets/{secret}",
            axum::routing::delete(revoke_workload_secret),
        )
        .route(
            "/v1/cloud/workspaces/{id}/runtime/workload-secrets/grant",
            post(workload_secret_grant),
        )
        .route("/v1/cloud/agents", get(agent_connections))
        .route(
            "/v1/cloud/agents/configure",
            post(configure_agent_connection).layer(DefaultBodyLimit::max(40000)),
        )
        .route("/v1/cloud/agents/login", post(start_agent_login))
        .route(
            "/v1/cloud/agents/operations/{id}",
            get(agent_login_operation).delete(cancel_agent_login),
        )
        .route(
            "/v1/cloud/agents/operations/{id}/code",
            post(submit_agent_login_code).layer(DefaultBodyLimit::max(8192)),
        )
        .route(
            "/v1/cloud/agents/{id}",
            axum::routing::delete(disconnect_agent),
        )
        .route(
            "/v1/cloud/projects/{id}/environment/preparation",
            get(project_environment_preparation),
        )
        .route(
            "/v1/cloud/projects/{id}/environment/preparations/{request}/authorize",
            post(authorize_project_preparation),
        )
        .route(
            "/v1/cloud/projects/{id}/environment/preparations/{request}/source-credential",
            post(project_preparation_source_credential),
        )
        .route(
            "/v1/cloud/machine",
            get(machine)
                .put(save_machine)
                .layer(DefaultBodyLimit::max(1536 * 1024)),
        )
        .route("/v1/cloud/machine/rebuild", post(rebuild_machine))
        .route(
            "/v1/cloud/machine/setup-proposals/{id}",
            get(machine_setup::proposal),
        )
        .route(
            "/v1/cloud/machine/setup-proposals/{id}/apply",
            post(machine_setup::apply).layer(DefaultBodyLimit::max(1024)),
        )
        .route(
            "/v1/cloud/machine/setup-proposals/{id}/discard",
            post(machine_setup::discard).layer(DefaultBodyLimit::max(1024)),
        )
        .route(
            "/v1/cloud/workspaces/{workspace}/runtime/machine-setup",
            post(machine_setup::runtime_request).layer(DefaultBodyLimit::max(160 * 1024)),
        )
        .route(
            "/v1/cloud/machine/images/{image}/repositories/{project}/source-credential",
            post(user_image_source_credential),
        )
        .route(
            "/v1/cloud/projects/{id}/environment",
            get(project_environment)
                .put(save_project_environment)
                .layer(DefaultBodyLimit::max(256 * 1024)),
        )
        .route(
            "/v1/cloud/launch-assets/chunk",
            post(launch_asset_chunk).layer(DefaultBodyLimit::max(800_000)),
        )
        .route(
            "/v1/cloud/launch-assets/commit",
            post(launch_asset_commit).layer(DefaultBodyLimit::max(8192)),
        )
        .route(
            "/v1/cloud/workspaces/{id}/runtime/attachments/{asset}",
            get(runtime_asset),
        )
        .route(
            "/v1/cloud/workspaces/{id}/allocation-scope",
            post(allocation_scope),
        )
        .route(
            "/v1/cloud/workspaces/{id}/allocation-source",
            post(private_project_allocation_source),
        )
        .route(
            "/v1/cloud/workspaces/{id}/worker-effect-scope",
            post(worker_effect_scope),
        )
        .merge(github_organizations::routes())
        .merge(workspace_members::routes())
        .merge(chat_sharing::routes())
        .merge(workspace_administration::routes())
        .merge(workspace_models::routes())
        .merge(workspace_model_controls::routes())
        .merge(workspace_automations::routes())
        .merge(workspace_defaults::routes())
        .route("/v1/cloud/github", get(github_catalog))
        .route("/v1/cloud/github/install", post(github_install))
        .route("/v1/cloud/github/connect", get(github_connect))
        .route("/v1/cloud/github/callback", get(github_callback))
        .route("/v1/cloud/github/setup", get(github_setup))
        .route("/v1/cloud/github/browser", get(github_browser_page))
        .route(
            "/v1/cloud/github/browser/identity",
            post(github_browser_identity).layer(DefaultBodyLimit::max(4096)),
        )
        .route(
            "/v1/cloud/github/browser/select",
            post(github_browser_select).layer(DefaultBodyLimit::max(4096)),
        )
        .route("/v1/cloud/github/status", get(github_status))
        .route(
            "/v1/cloud/github/confirm",
            post(github_confirm).layer(DefaultBodyLimit::max(4096)),
        )
        .route(
            "/v1/cloud/github/select",
            post(github_select).layer(DefaultBodyLimit::max(4096)),
        )
        .route(
            "/v1/cloud/github/cancel",
            post(github_cancel).layer(DefaultBodyLimit::max(4096)),
        )
        .route("/v1/cloud/github/disconnect", post(github_disconnect))
        .route(
            "/v1/cloud/github/remove",
            post(github_remove).layer(DefaultBodyLimit::max(4096)),
        )
        .merge(github_pull_request_links::routes())
        .route(
            "/v1/cloud/github/pull-requests",
            post(github_pull_request).layer(DefaultBodyLimit::max(70 * 1024)),
        )
        .route(
            "/v1/cloud/github/reviews",
            post(github_code_review).layer(DefaultBodyLimit::max(1024 * 1024)),
        )
        .route(
            "/v1/cloud/workspaces/{id}/runtime/github/grant",
            post(runtime_github_grant).layer(DefaultBodyLimit::max(24 * 1024)),
        )
        .route(
            "/v1/cloud/github/webhook",
            post(github_webhook)
                .layer(DefaultBodyLimit::max(
                    crate::github::native::GITHUB_WEBHOOK_BODY_LIMIT,
                ))
                // This outer layer admits a bounded number of deliveries and
                // puts a total deadline on reading each body.
                .layer(middleware::from_fn_with_state(
                    github_webhook_gate,
                    body_deadline::github_webhook_admission,
                )),
        )
        .route("/v1/cloud/image", get(image_status))
        .route(
            "/v1/cloud/image/delete",
            post(image_delete).layer(DefaultBodyLimit::max(4096)),
        )
        .route(
            "/v1/cloud/image/build",
            post(image_build).layer(DefaultBodyLimit::max(4096)),
        )
        .route(
            "/v1/cloud/projects",
            get(project_list)
                .post(project_connect)
                .layer(DefaultBodyLimit::max(160_000)),
        )
        .route(
            "/v1/cloud/projects/{id}",
            axum::routing::delete(project_remove),
        )
        .route("/v1/inference/models", get(crate::inference::models))
        .route(
            "/v1/inference/responses",
            post(crate::inference::responses)
                .layer(DefaultBodyLimit::max(crate::inference::BODY_LIMIT)),
        )
        // Workspace-scoped aliases verify the workload grant's billing owner.
        .route(
            "/v1/workspaces/{organization}/inference/models",
            get(crate::inference::workspace_models),
        )
        .route(
            "/v1/workspaces/{organization}/inference/responses",
            post(crate::inference::workspace_responses)
                .layer(DefaultBodyLimit::max(crate::inference::BODY_LIMIT)),
        )
        // The user's own computer: Unlimited models on the account's
        // add-on, with the member's session. Never credit models.
        .route(
            "/v1/inference/local/models",
            get(crate::inference::local_models),
        )
        .route(
            "/v1/inference/local/responses",
            post(crate::inference::local_responses)
                .layer(DefaultBodyLimit::max(crate::inference::BODY_LIMIT)),
        )
        .route(
            "/v1/workspaces/{organization}/inference/local/models",
            get(crate::inference::workspace_local_models),
        )
        .route(
            "/v1/workspaces/{organization}/inference/local/responses",
            post(crate::inference::workspace_local_responses)
                .layer(DefaultBodyLimit::max(crate::inference::BODY_LIMIT)),
        )
        .route("/v1/billing/entitlements", get(entitlements))
        .route("/v1/billing/portal", post(billing_portal))
        .route("/v1/billing/prepaid", get(prepaid_balance))
        .route("/v1/billing/models/usage", get(hosted_model_usage))
        .route(
            "/v1/billing/prepaid/checkout",
            post(prepaid_checkout).layer(DefaultBodyLimit::max(4096)),
        )
        .route("/v1/billing/prepaid/complete", get(prepaid_complete))
        .route(
            "/v1/billing/checkout",
            post(billing_checkout).layer(DefaultBodyLimit::max(4096)),
        )
        .route("/v1/billing/checkout/complete", get(checkout_complete))
        .route(
            "/v1/billing/start-plan",
            get(plan_start_page)
                .post(plan_start)
                .layer(DefaultBodyLimit::max(20 * 1024)),
        )
        .route(
            "/v1/billing/webhook",
            post(billing_webhook).layer(DefaultBodyLimit::max(1024 * 1024)),
        )
        .route(
            "/v1/billing/webhook/{provider}",
            post(billing_webhook_provider).layer(DefaultBodyLimit::max(1024 * 1024)),
        )
        .route("/v1/cloud/billing/summary", get(billing_summary))
        .route("/v1/cloud/billing/usage", get(billing_usage))
        .route("/v1/cloud/agent-usage", get(agent_usage))
        .route(
            "/v1/cloud/billing/cap",
            post(billing_cap).layer(DefaultBodyLimit::max(4096)),
        )
        .route(
            "/v1/cloud/billing/member-limits",
            get(member_limits_get)
                .post(member_limits_post)
                .layer(DefaultBodyLimit::max(131_072)),
        )
        .route("/v1/cloud/workspaces", get(workspaces))
        .route("/v1/cloud/workspaces/{id}", get(workspace))
        .route(
            "/v1/cloud/workspaces/{id}/rename",
            post(workspace_rename).layer(DefaultBodyLimit::max(4096)),
        )
        .route(
            "/v1/cloud/workspaces/{id}/model-catalog",
            get(task_commands::catalog),
        )
        .route(
            "/v1/cloud/workspaces/{id}/task-commands",
            post(task_commands::submit).layer(DefaultBodyLimit::max(256 * 1024)),
        )
        .route(
            "/v1/cloud/workspaces/{id}/task-commands/queue",
            get(task_commands::queue),
        )
        .route(
            "/v1/cloud/workspaces/{id}/task-commands/{command}",
            get(task_commands::status),
        )
        .route(
            "/v1/cloud/workspaces/{id}/sessions",
            get(task_commands::sessions),
        )
        .route(
            "/v1/cloud/workspaces/{id}/conversations/{session}/settings",
            get(task_commands::settings),
        )
        .route(
            "/v1/cloud/workspaces/{id}/conversations/{session}/messages",
            get(task_commands::message_records)
                .post(task_commands::message_submit)
                .layer(DefaultBodyLimit::max(256 * 1024)),
        )
        .route(
            "/v1/cloud/workspaces/{id}/conversations/{session}/messages/{message}/act",
            post(task_commands::message_act).layer(DefaultBodyLimit::max(256 * 1024)),
        )
        .route(
            "/v1/cloud/workspaces/{id}/assets/chunks",
            post(task_commands::asset_chunk).layer(DefaultBodyLimit::max(768 * 1024)),
        )
        .route(
            "/v1/cloud/workspaces/{id}/assets/commit",
            post(task_commands::asset_commit).layer(DefaultBodyLimit::max(16 * 1024)),
        )
        .route(
            "/v1/cloud/workspaces/{id}/assets/uploads",
            post(task_commands::asset_upload_start).layer(DefaultBodyLimit::max(4 * 1024)),
        )
        .route(
            "/v1/cloud/workspaces/{id}/assets/uploads/commit",
            post(task_commands::asset_upload_commit).layer(DefaultBodyLimit::max(16 * 1024)),
        )
        .route(
            "/v1/cloud/workspaces/{id}/assets/uploads/discard",
            post(task_commands::asset_upload_discard).layer(DefaultBodyLimit::max(4 * 1024)),
        )
        .route(
            "/v1/cloud/workspaces/{id}/assets/{asset}/chunks",
            get(task_commands::asset_read),
        )
        .route(
            "/v1/cloud/workspaces/{id}/sessions/{session}/task-history",
            get(task_history),
        )
        .route(
            "/v1/cloud/workspaces/{id}/preparation-logs",
            get(preparation_logs),
        )
        .route(
            "/v1/cloud/workspaces/{id}/tool-output",
            get(tool_output_read),
        )
        .route(
            "/v1/cloud/workspaces/{id}/archive-status",
            get(archive_status),
        );
    app = publications::routes(previews::routes(app));
    if state.store.phones.is_some() {
        app = phones::routes(app);
    }
    if state.store.provider_connections.is_some() {
        app = provider_connections::routes(app);
    }
    if state.store.transcripts_enabled() {
        app = app
            .route(
                "/v1/cloud/workspaces/{id}/sessions/{session}/transcript-checkpoint",
                get(transcript_checkpoint),
            )
            .route(
                "/v1/cloud/workspaces/{id}/sessions/{session}/transcript-message-page",
                get(transcript_page),
            );
    }
    if state
        .runtime
        .as_ref()
        .is_some_and(|runtime| runtime.creation_enabled())
    {
        app = app.route(
            "/v1/cloud/workspaces",
            post(workspace_create).layer(DefaultBodyLimit::max(256 * 1024)),
        );
    }
    if state.runtime.is_some() {
        app = handoffs::routes(app);
        app = app
            .route("/v1/cloud/workspaces/{id}/delete", post(workspace_delete))
            .route(
                "/v1/cloud/workspaces/{id}/computer-recreations",
                post(recreations::start).layer(DefaultBodyLimit::max(4096)),
            )
            .route(
                "/v1/cloud/workspaces/{id}/computer-recreations/{operation}",
                get(recreations::status),
            )
            .route(
                "/v1/cloud/workspaces/{id}/computer-recreations/{operation}/retry",
                post(recreations::retry).layer(DefaultBodyLimit::max(4096)),
            )
            .route(
                "/v1/cloud/workspaces/{id}/runtime-repairs",
                post(runtime_repair_start).layer(DefaultBodyLimit::max(4096)),
            )
            .route(
                "/v1/cloud/workspaces/{id}/runtime-repairs/{operation}",
                get(runtime_repair_status),
            )
            .route(
                "/v1/cloud/workspaces/{id}/runtime-repairs/{operation}/resolve",
                post(runtime_repair_resolve).layer(DefaultBodyLimit::max(4096)),
            )
            .route(
                "/v1/cloud/workspaces/{id}/allocations/{operation}/retry",
                post(allocation_retry).layer(DefaultBodyLimit::max(4096)),
            )
            .route(
                "/v1/cloud/workspaces/{id}/runtime-repairs/{operation}/retry",
                post(runtime_repair_retry).layer(DefaultBodyLimit::max(4096)),
            )
            .route(
                "/v1/cloud/workspaces/{id}/archive/{operation}/{object}",
                get(archive_object_get)
                    .put(archive_object_put)
                    .layer(DefaultBodyLimit::max(crate::runtime::recovery::WIRE_LIMIT)),
            )
            .route(
                "/v1/cloud/workspaces/{id}/runtime/orchestration",
                post(cloud_orchestration::handle).layer(DefaultBodyLimit::max(1024 * 1024)),
            )
            .route(
                "/v1/cloud/workspaces/{id}/runtime/transcript-checkpoint",
                post(transcript_upload)
                    .layer(DefaultBodyLimit::max(crate::transcript::HEAD_LIMIT + 4096)),
            )
            .route(
                "/v1/cloud/workspaces/{id}/runtime/transcript-message-page",
                post(transcript_page_upload)
                    .layer(DefaultBodyLimit::max(crate::transcript::PAGE_LIMIT + 4096)),
            )
            .route(
                "/v1/cloud/workspaces/{id}/pause",
                post(workspace_pause).layer(DefaultBodyLimit::max(4096)),
            )
            .route(
                "/v1/cloud/workspaces/{id}/archive",
                post(workspace_archive).layer(DefaultBodyLimit::max(4096)),
            )
            .route(
                "/v1/cloud/workspaces/{id}/unarchive",
                post(workspace_unarchive).layer(DefaultBodyLimit::max(4096)),
            )
            .route(
                "/v1/cloud/workspaces/{id}/resume",
                post(workspace_resume).layer(DefaultBodyLimit::max(4096)),
            )
            .route(
                "/v1/cloud/workspaces/{id}/runtime/lifecycle",
                post(runtime_lifecycle).layer(DefaultBodyLimit::max(4096)),
            )
            .route(
                "/v1/cloud/workspaces/{id}/runtime/updates/swap",
                post(computer_update_swap).layer(DefaultBodyLimit::max(1024)),
            )
            .route(
                "/v1/cloud/workspaces/{id}/runtime/updates",
                post(computer_updates).layer(DefaultBodyLimit::max(16 * 1024)),
            )
            .route(
                "/v1/cloud/workspaces/{id}/runtime/updates/progress",
                post(computer_update_progress).layer(DefaultBodyLimit::max(16 * 1024)),
            )
            .route(
                "/v1/cloud/workspaces/{id}/runtime/update",
                get(runtime_update_offer),
            )
            .route(
                "/v1/cloud/workspaces/{id}/runtime/update/attestation",
                post(runtime_update_attestation).layer(DefaultBodyLimit::max(16 * 1024)),
            )
            .route(
                "/v1/cloud/workspaces/{id}/runtime-update",
                get(runtime_update_status),
            )
            .route(
                "/v1/cloud/workspaces/{id}/runtime/harness-updates",
                post(harness_update_poll).layer(DefaultBodyLimit::max(16 * 1024)),
            )
            .route(
                "/v1/cloud/workspaces/{id}/runtime/harness-updates/attestation",
                post(harness_update_attestation).layer(DefaultBodyLimit::max(16 * 1024)),
            )
            .route(
                "/v1/cloud/workspaces/{id}/runtime/providers/{provider}/grant",
                post(provider_grant).layer(DefaultBodyLimit::max(24 * 1024)),
            )
            .route(
                "/v1/cloud/workspaces/{id}/commands/watch",
                get(command_watch),
            )
            .route(
                "/v1/cloud/workspaces/{id}/commands/{command}",
                get(command_status).delete(command_cancel),
            )
            .route("/v1/cloud/workspaces/{id}/data-key", get(command_data_key))
            .route(
                "/v1/cloud/workspaces/{id}/runtime/commands/progress",
                post(task_commands::progress).layer(DefaultBodyLimit::max(16 * 1024)),
            )
            .route(
                "/v1/cloud/workspaces/{id}/runtime/commands/self-started",
                post(task_commands::self_started).layer(DefaultBodyLimit::max(512 * 1024)),
            )
            .route(
                "/v1/cloud/workspaces/{id}/runtime/background-work",
                post(task_commands::background_work).layer(DefaultBodyLimit::max(4096)),
            )
            .route(
                "/v1/cloud/workspaces/{id}/runtime/run-progress",
                post(task_commands::run_progress).layer(DefaultBodyLimit::max(128 * 1024)),
            )
            .route(
                "/v1/cloud/workspaces/{id}/runtime/agent-models",
                post(task_commands::advertised_models).layer(DefaultBodyLimit::max(64 * 1024)),
            )
            .route(
                "/v1/cloud/workspaces/{id}/runtime/commands/usage-resume",
                post(task_commands::resume_usage).layer(DefaultBodyLimit::max(4096)),
            )
            .route(
                "/v1/cloud/workspaces/{id}/runtime/commands/lease",
                post(command_lease).layer(DefaultBodyLimit::max(4096)),
            )
            .route(
                "/v1/cloud/workspaces/{id}/runtime/commands/ack",
                post(command_ack).layer(DefaultBodyLimit::max(
                    zuse_protocol::cloud_commands::MAX_ENVELOPE_BYTES,
                )),
            )
            .route(
                "/v1/cloud/workspaces/{id}/runtime/storage/enroll",
                post(runtime_storage).layer(DefaultBodyLimit::max(4096)),
            )
            .route(
                "/v1/cloud/workspaces/{id}/ready",
                post(runtime_ready).layer(DefaultBodyLimit::max(4096)),
            )
            .route(
                "/v1/cloud/workspaces/{id}/runtime/preparation/ingress",
                post(runtime_preparation_ingress).layer(DefaultBodyLimit::max(4096)),
            )
            .route(
                "/v1/cloud/workspaces/{id}/runtime/preparation",
                post(runtime_preparation).layer(DefaultBodyLimit::max(128 * 1024)),
            )
            .route(
                "/v1/cloud/workspaces/{id}/runtime/tool-output",
                post(tool_output_upload).layer(DefaultBodyLimit::max(256 * 1024)),
            )
            .route(
                "/v1/cloud/workspaces/{id}/gateway/ticket",
                post(gateway_ticket).layer(DefaultBodyLimit::max(1024)),
            )
            .route(
                "/v1/cloud/workspaces/{id}/gateway",
                get(move |state, path, query, headers: HeaderMap, ws| {
                    let origins = gateway_origins.clone();
                    async move { gateway_upgrade(state, path, query, headers, ws, origins).await }
                }),
            )
            .route(
                "/v1/cloud/workspaces/{id}/runtime/bootstrap",
                post(runtime_bootstrap).layer(DefaultBodyLimit::max(64 * 1024)),
            )
            .route(
                "/v1/cloud/workspaces/{id}/runtime/credentials/renew",
                post(runtime_renew).layer(DefaultBodyLimit::max(24 * 1024)),
            )
            .route(
                "/v1/cloud/workspaces/{id}/runtime/bootstrap/ack",
                post(runtime_ack).layer(DefaultBodyLimit::max(4096)),
            );
    }
    // Plugin routes stay outside the account-event wake: tool calls are POSTs
    // but change no account state other clients render. They also keep their
    // own streaming bodies, so the body deadline applies only to this router.
    app.route_layer(middleware::from_fn(refusal_log::log))
        .layer(middleware::from_fn(body_deadline::body_deadline))
        .layer(middleware::from_fn(
            move |request: axum::extract::Request, next: middleware::Next| {
                let events = account_events.clone();
                async move {
                    let changed = matches!(
                        *request.method(),
                        Method::POST | Method::PUT | Method::DELETE | Method::PATCH
                    );
                    let response = next.run(request).await;
                    if changed && response.status().is_success() {
                        if let Some(events) = events {
                            events.wake();
                        }
                    }
                    response
                }
            },
        ))
        .merge(crate::plugins::routes::router(origins.clone()))
        .layer(middleware::from_fn(mark_uncompressible))
        .layer(
            tower_http::compression::CompressionLayer::new()
                .compress_when(cloud_compression_predicate()),
        )
        .layer(middleware::map_response(private_response))
        .layer(cors)
        .with_state(state)
}

#[derive(Clone, Copy)]
struct SkipCompression;

fn should_skip_compression_path(path: &str) -> bool {
    const EXCLUDED_FRAGMENTS: &[&str] = &[
        "/data-key",
        "/workload-secrets",
        "/source-credential",
        "/grant",
        "/bootstrap",
        "/dpop-token",
        "/ticket",
        "/credentials",
        "/archive/",
        "/assets/",
        "/auth",
        "/gateway",
        "/events",
        "/watch",
        "/providers/",
        "/agents/",
        "/plugins/",
        "/webhook",
        "/oauth",
    ];
    EXCLUDED_FRAGMENTS
        .iter()
        .any(|fragment| path.contains(fragment))
}

async fn mark_uncompressible(request: axum::extract::Request, next: middleware::Next) -> Response {
    let skip = should_skip_compression_path(request.uri().path());
    let mut response = next.run(request).await;
    if skip {
        response.extensions_mut().insert(SkipCompression);
    }
    response
}

fn cloud_compression_predicate() -> impl tower_http::compression::Predicate {
    use tower_http::compression::predicate::{NotForContentType, Predicate, SizeAbove};
    SizeAbove::new(256)
        .and(NotForContentType::GRPC)
        .and(NotForContentType::IMAGES)
        .and(NotForContentType::SSE)
        .and(
            |status: StatusCode,
             _version: axum::http::Version,
             headers: &HeaderMap,
             extensions: &axum::http::Extensions| {
                !matches!(
                    status,
                    StatusCode::NOT_MODIFIED
                        | StatusCode::NO_CONTENT
                        | StatusCode::SWITCHING_PROTOCOLS
                ) && !status.is_informational()
                    && !headers.contains_key(header::CONTENT_ENCODING)
                    && extensions.get::<SkipCompression>().is_none()
            },
        )
}

fn compute_weak_etag(body: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(body);
    let mut out = String::with_capacity(36);
    out.push_str("W/\"");
    for byte in &digest[..16] {
        use std::fmt::Write;
        let _ = write!(&mut out, "{byte:02x}");
    }
    out.push('"');
    out
}

fn normalize_etag(tag: &str) -> &str {
    let trimmed = tag.trim();
    trimmed
        .strip_prefix("W/")
        .or_else(|| trimmed.strip_prefix("w/"))
        .unwrap_or(trimmed)
}

fn etag_matches(headers: &HeaderMap, current: &str) -> bool {
    let current_norm = normalize_etag(current);
    headers.get_all(header::IF_NONE_MATCH).iter().any(|value| {
        value.to_str().is_ok_and(|raw| {
            raw.split(',').any(|candidate| {
                let candidate = candidate.trim();
                candidate == "*" || normalize_etag(candidate) == current_norm
            })
        })
    })
}

fn conditional_json_response(headers: &HeaderMap, value: &Value) -> Result<Response, ApiError> {
    let body = serde_json::to_vec(value)
        .map_err(|_| ApiError::unavailable("response_serialization_failed"))?;
    let etag = compute_weak_etag(&body);
    let etag_header = HeaderValue::from_str(&etag)
        .map_err(|_| ApiError::unavailable("response_serialization_failed"))?;
    if etag_matches(headers, &etag) {
        return Ok((StatusCode::NOT_MODIFIED, [(header::ETAG, etag_header)]).into_response());
    }
    Ok((
        StatusCode::OK,
        [
            (
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/json"),
            ),
            (header::ETAG, etag_header),
        ],
        body,
    )
        .into_response())
}

async fn private_response(mut response: Response) -> Response {
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response.headers_mut().insert(
        header::HeaderName::from_static("x-content-type-options"),
        HeaderValue::from_static("nosniff"),
    );
    response
}

async fn health(State(state): State<AppState>) -> Json<Value> {
    Json(
        json!({"status":"ok","service":"zuse-cloud-api","version":env!("CARGO_PKG_VERSION"),"mode":mode(&state)}),
    )
}
/// How long a passed check of every table and tool stands. Tables don't go
/// away under a running server, and the check is some twenty-five statements,
/// asked for every 30 seconds.
const CHECKED_FOR: std::time::Duration = std::time::Duration::from_secs(300);

async fn ready(State(state): State<AppState>) -> Result<Json<Value>, ApiError> {
    let checked = || {
        state
            .store
            .checked
            .lock()
            .unwrap_or_else(|e| e.into_inner())
    };
    let known = checked().is_some_and(|at| at.elapsed() < CHECKED_FOR);
    if known {
        sqlx::query("SELECT 1").execute(&state.store.pool).await?;
    } else {
        state.store.ready().await?;
        if let Some(runtime) = &state.runtime {
            runtime.ready().await?;
        }
        *checked() = Some(std::time::Instant::now());
    }
    Ok(Json(json!({"status":"ready","mode":mode(&state)})))
}
fn mode(state: &AppState) -> &'static str {
    if state.runtime.is_some() {
        "runtime-control"
    } else {
        "read-only"
    }
}

async fn gateway_ticket(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Result<Json<Value>, ApiError> {
    let access = state.access(&headers, AccessKind::Content).await?;
    // Use the catalog authorization first so other owners remain indistinguishable.
    state.store.workspace(&access, &id).await?;
    let body: Value = if body.is_empty() {
        json!({})
    } else {
        serde_json::from_slice(&body)
            .map_err(|_| ApiError::bad_request("invalid_workspace_gateway_protocol"))?
    };
    if !body.is_object() {
        return Err(ApiError::bad_request("invalid_workspace_gateway_protocol"));
    }
    let protocol = match body.get("protocol") {
        None => zuse_protocol::cloud_gateway::PROTOCOL,
        Some(value) => value
            .as_str()
            .ok_or_else(|| ApiError::bad_request("invalid_workspace_gateway_protocol"))?,
    };
    let device = headers
        .get("x-zuse-device-id")
        .map(|v| {
            v.to_str()
                .map_err(|_| ApiError::bad_request("invalid_device_id"))
        })
        .transpose()?
        .unwrap_or(&access.actor.account_id);
    let control = state
        .runtime
        .as_ref()
        .ok_or_else(|| ApiError::unavailable("cloud_runtime_disabled"))?;
    Ok(Json(
        control
            .gateway_ticket(
                &id,
                &access,
                protocol,
                body.get("rpcProtocol")
                    .map(|p| {
                        p.as_str()
                            .ok_or_else(|| ApiError::bad_request("invalid_workspace_rpc_protocol"))
                    })
                    .transpose()?,
                device,
                chrono::Utc::now().timestamp_millis(),
            )
            .await?,
    ))
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GatewayQuery {
    compression: Option<String>,
}

async fn gateway_upgrade(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Query(query): Query<GatewayQuery>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
    origins: Arc<Vec<HeaderValue>>,
) -> Result<Response, ApiError> {
    // Cookies and forwarded gateway headers never grant authority. Browser origins
    // must be explicitly configured; native guests carry no Origin header.
    if headers
        .get(header::ORIGIN)
        .is_some_and(|origin| !origins.contains(origin))
    {
        return Err(ApiError::forbidden("workspace_gateway_origin_rejected"));
    }
    let values: Vec<_> = headers
        .get(header::SEC_WEBSOCKET_PROTOCOL)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .split(',')
        .map(str::trim)
        .collect();
    if values.len() != 2
        || ![
            zuse_protocol::cloud_gateway::PROTOCOL,
            zuse_protocol::cloud_gateway::PENDING_PROTOCOL,
            zuse_protocol::cloud_gateway::LEGACY_PROTOCOL,
            zuse_protocol::cloud_gateway::RUST_PROTOCOL,
        ]
        .contains(&values[0])
    {
        return Err(ApiError::unauthorized("workspace_gateway_rejected"));
    }
    let control = state
        .runtime
        .as_ref()
        .ok_or_else(|| ApiError::unavailable("cloud_runtime_disabled"))?
        .clone();
    let storage = headers
        .get(zuse_protocol::cloud::STARTUP_BIND_HEADER)
        .map(|value| {
            if value.as_bytes().len() > 4096 {
                return Err(ApiError::bad_request("invalid_runtime_storage_binding"));
            }
            serde_json::from_slice::<zuse_protocol::cloud::CloudStorageEnrollment>(value.as_bytes())
                .map_err(|_| ApiError::bad_request("invalid_runtime_storage_binding"))
        })
        .transpose()?;
    let grant = control
        .gateway_authorize_with_storage(
            &id,
            values[0],
            values[1],
            chrono::Utc::now().timestamp_millis(),
            storage,
        )
        .await?;
    let permit = state.gateway.permit()?;
    let room = state.gateway.room(control, &grant).await?;
    let max_frame = if grant.protocol == zuse_protocol::cloud_gateway::LEGACY_PROTOCOL {
        zuse_protocol::cloud_gateway::MAX_FRAME * 4 / 3 + 1024
    } else {
        zuse_protocol::cloud_gateway::MAX_FRAME
    };
    let compressed = query.compression.as_deref()
        == Some(zuse_protocol::cloud_gateway::DEFLATE_STREAM_V1)
        && grant.protocol == zuse_protocol::cloud_gateway::RUST_PROTOCOL;
    let mut response = ws
        .protocols([grant.protocol.clone()])
        .max_message_size(max_frame)
        .max_frame_size(max_frame)
        .on_upgrade(move |socket| room.serve_with_compression(grant, socket, permit, compressed));
    if compressed {
        response.headers_mut().insert(
            axum::http::HeaderName::from_static(zuse_protocol::cloud_gateway::COMPRESSION_HEADER),
            HeaderValue::from_static(zuse_protocol::cloud_gateway::DEFLATE_STREAM_V1),
        );
    }
    Ok(response)
}
async fn runtime_storage(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: Result<Json<zuse_protocol::cloud::CloudStorageEnrollment>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let Json(request) =
        body.map_err(|_| ApiError::bad_request("invalid_runtime_storage_request"))?;
    let runtime = state
        .runtime
        .as_ref()
        .ok_or_else(|| ApiError::unavailable("cloud_runtime_disabled"))?;
    Ok(Json(
        runtime
            .enroll_storage(
                &id,
                runtime_bearer(&headers)?,
                request,
                chrono::Utc::now().timestamp_millis(),
            )
            .await?,
    ))
}
async fn runtime_ready(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: Result<Json<zuse_protocol::cloud::CloudRuntimeReady>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let Json(request) = body.map_err(|_| ApiError::bad_request("invalid_runtime_ready_request"))?;
    let runtime = state
        .runtime
        .as_ref()
        .ok_or_else(|| ApiError::unavailable("cloud_runtime_disabled"))?;
    Ok(Json(
        runtime
            .ready_launch(
                &id,
                runtime_bearer(&headers)?,
                request,
                chrono::Utc::now().timestamp_millis(),
            )
            .await?,
    ))
}
async fn runtime_preparation(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: Result<Json<zuse_protocol::cloud_computers::RuntimePreparationUpdate>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let Json(request) =
        body.map_err(|_| ApiError::bad_request("invalid_runtime_preparation_request"))?;
    let runtime = state
        .runtime
        .as_ref()
        .ok_or_else(|| ApiError::unavailable("cloud_runtime_disabled"))?;
    Ok(Json(
        runtime
            .preparation_update(
                &id,
                runtime_bearer(&headers)?,
                request,
                chrono::Utc::now().timestamp_millis(),
            )
            .await?,
    ))
}
async fn runtime_bootstrap(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: Result<Json<BootstrapRequest>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let token = runtime_bearer(&headers)?;
    let Json(request) =
        body.map_err(|_| ApiError::bad_request("invalid_runtime_bootstrap_request"))?;
    let runtime = state
        .runtime
        .as_ref()
        .ok_or_else(|| ApiError::unavailable("cloud_runtime_disabled"))?;
    Ok(Json(
        runtime
            .bootstrap(&id, token, request, chrono::Utc::now().timestamp_millis())
            .await?,
    ))
}
async fn runtime_renew(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: Result<Json<RenewRequest>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let token = runtime_bearer(&headers)?;
    let Json(request) =
        body.map_err(|_| ApiError::bad_request("invalid_runtime_renewal_request"))?;
    let runtime = state
        .runtime
        .as_ref()
        .ok_or_else(|| ApiError::unavailable("cloud_runtime_disabled"))?;
    Ok(Json(
        runtime
            .renew(&id, token, request, chrono::Utc::now().timestamp_millis())
            .await?,
    ))
}
async fn runtime_ack(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: Result<Json<BootstrapAck>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let token = runtime_bearer(&headers)?;
    let Json(request) =
        body.map_err(|_| ApiError::bad_request("invalid_runtime_bootstrap_request"))?;
    let runtime = state
        .runtime
        .as_ref()
        .ok_or_else(|| ApiError::unavailable("cloud_runtime_disabled"))?;
    runtime
        .acknowledge(&id, token, request, chrono::Utc::now().timestamp_millis())
        .await?;
    Ok(Json(json!({"acknowledged":true})))
}
pub(crate) fn runtime_bearer(headers: &HeaderMap) -> Result<&str, ApiError> {
    headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split_once(' '))
        .filter(|(scheme, token)| {
            scheme.eq_ignore_ascii_case("bearer") && !token.is_empty() && token.len() <= 512
        })
        .map(|(_, token)| token)
        .ok_or_else(|| ApiError::unauthorized("workspace_runtime_rejected"))
}
pub(crate) fn merged_launch_catalog(
    catalogs: &std::collections::BTreeMap<String, zuse_protocol::cloud_catalog::CloudAgentCatalog>,
) -> zuse_protocol::cloud_catalog::CloudAgentCatalog {
    let mut seen = std::collections::HashSet::new();
    let providers = catalogs
        .values()
        .flat_map(|c| &c.providers)
        .filter(|p| seen.insert(p.id))
        .cloned()
        .collect();
    zuse_protocol::cloud_catalog::CloudAgentCatalog { providers }
}
async fn context(State(state): State<AppState>, headers: HeaderMap) -> Result<Response, ApiError> {
    let access = state.access(&headers, AccessKind::Content).await?;
    let mut projects = state.store.launch_projects(&access.owner_id).await?;
    if let Some(github) = state
        .store
        .native_github()
        .filter(|g| g.enabled(&access.owner_id))
    {
        let catalog = github.catalog(&access).await?;
        crate::github::native::mark_project_access(&mut projects, &catalog);
    }
    let mut connection_metadata = Vec::new();
    let connections = if state.store.connections.is_some() {
        let connections = available_agent_connections(&state, &access).await?;
        for connection in &connections {
            let mut value = serde_json::to_value(connection)
                .map_err(|_| ApiError::unavailable("agent_connection_metadata_invalid"))?;
            // Older apps rank `personal` (the member's own) before
            // `organization` (shared with the workspace).
            value["connectionScope"] = json!(if connection.owner
                == Some(zuse_protocol::cloud_connections::ConnectionOwner::Shared)
            {
                "organization"
            } else {
                "personal"
            });
            connection_metadata.push(value);
        }
        Some(connections)
    } else {
        None
    };
    let (provider_catalogs, provider_offers) = if let Some(connections) = &connections {
        let launch = state
            .store
            .launch_offers_for(&access.owner_id, connections)
            .await?;
        (Some(launch.catalogs), Some(launch.offers))
    } else {
        (None, None)
    };
    let catalog = if let Some(catalogs) = &provider_catalogs {
        merged_launch_catalog(catalogs)
    } else {
        crate::model_catalog::launch_catalog()
    };
    let provider_catalogs = serde_json::to_value(provider_catalogs)
        .map_err(|_| ApiError::unavailable("agent_catalog_invalid"))?;
    let capabilities = state
        .store
        .computer_capabilities_for_actor(
            &access.owner_id,
            &access.actor.account_id,
            chrono::Utc::now().timestamp_millis(),
        )
        .await?;
    let command_admission_version = match &state.runtime {
        Some(runtime) => {
            runtime
                .launch_command_admission_version(&access.owner_id)
                .await?
        }
        None => None,
    };
    // A new chat's first-message files may still be uploading when it is
    // created: its first turn waits for them (server-admitted chats only).
    let launch_attachment_hold_version = match (&state.runtime, command_admission_version) {
        (Some(runtime), Some(_)) if runtime.launch_attachment_hold_available().await? => {
            Some(zuse_protocol::cloud_assets::LAUNCH_ATTACHMENT_HOLD_VERSION)
        }
        _ => None,
    };
    // How many files a new chat's first message may carry: what the runtime
    // a new computer boots takes.
    let launch_attachment_limit = match (&state.runtime, command_admission_version) {
        (Some(runtime), Some(_)) => runtime.launch_attachment_limit().await?,
        _ => zuse_protocol::cloud_assets::LEGACY_MAX_ASSETS,
    };
    conditional_json_response(
        &headers,
        &json!({"actor":access.actor,"scope":access.scope,"ownerId":access.owner_id,"accountEvents":state.store.events.is_some(),"projects":projects,"agentCatalog":catalog,"providerAgentCatalogs":provider_catalogs,"providerOffers":provider_offers,"computerCapabilities":capabilities,"commandAdmissionVersion":command_admission_version,"launchAttachmentHoldVersion":launch_attachment_hold_version,"launchAttachmentLimit":launch_attachment_limit,"agentConnections":if connections.is_some(){json!(connection_metadata)}else{Value::Null}}),
    )
}

async fn available_agent_connections(
    state: &AppState,
    access: &Access,
) -> Result<Vec<zuse_protocol::cloud_connections::AgentConnection>, ApiError> {
    // The member's own connections in this workspace and the ones shared
    // with every member. Another member's connection is never listed, and a
    // member's connections in other workspaces stay there.
    state
        .store
        .agent_connections(&access.owner_id, &access.actor.account_id)
        .await
}

async fn agent_connections(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let access = state.access(&headers, AccessKind::Content).await?;
    let connections = available_agent_connections(&state, &access).await?;
    let failed = state
        .store
        .failed_sign_ins(&access.owner_id, &access.actor.account_id)
        .await?;
    let payload = json!({"connections":connections,"failedSignIns":failed,"supportsDeviceReconnect":true,"supportsCredentialReconfiguration":true});
    conditional_json_response(&headers, &payload)
}

/// Who may manage a connection row: its member manages their own, the
/// workspace's admins manage shared ones, and nobody manages another
/// member's.
#[derive(Debug, PartialEq, Eq)]
enum ConnectionManager {
    Member,
    Administrator,
}
fn connection_manager(
    owner: &str,
    member: Option<&str>,
    access: &Access,
) -> Result<ConnectionManager, ApiError> {
    match crate::connections::holding(owner, member, &access.owner_id, &access.actor.account_id) {
        crate::connections::Holding::Own => Ok(ConnectionManager::Member),
        crate::connections::Holding::Shared => Ok(ConnectionManager::Administrator),
        crate::connections::Holding::Other => {
            Err(ApiError::forbidden("agent_connection_not_owned"))
        }
    }
}

// IDs are globally unique; caller-supplied scope never selects an owner.
// Returns the row's workspace owner and its member (`None` when shared).
async fn agent_connection_holder(
    state: &AppState,
    headers: &HeaderMap,
    id: &str,
    operation: bool,
) -> Result<(String, Option<String>), ApiError> {
    let access = state.access(headers, AccessKind::Content).await?;
    let sql = if operation {
        "SELECT o.owner_id,c.member_id FROM cloud_auth_operations o JOIN cloud_agent_connections c ON c.connection_id=o.connection_id AND c.owner_id=o.owner_id WHERE o.operation_id=$1 AND o.owner_id IN($2,$3)"
    } else {
        "SELECT owner_id,member_id FROM cloud_agent_connections WHERE connection_id=$1 AND owner_id IN($2,$3)"
    };
    let row: Option<(String, Option<String>)> = sqlx::query_as(sql)
        .bind(id)
        .bind(&access.actor.account_id)
        .bind(&access.owner_id)
        .fetch_optional(&state.store.pool)
        .await?;
    let missing = || {
        // An unknown or foreign sign-in operation is indistinguishable from a missing one.
        if operation {
            ApiError::not_found("agent_login_not_found")
        } else {
            ApiError::forbidden("agent_connection_not_owned")
        }
    };
    let (owner, member) = row.ok_or_else(missing)?;
    match connection_manager(&owner, member.as_deref(), &access) {
        Ok(ConnectionManager::Member) => {}
        Ok(ConnectionManager::Administrator) => {
            state.access(headers, AccessKind::Administration).await?;
        }
        Err(_) => return Err(missing()),
    }
    Ok((owner, member))
}
async fn agent_connection_owner(
    state: &AppState,
    headers: &HeaderMap,
    id: &str,
    operation: bool,
) -> Result<String, ApiError> {
    Ok(agent_connection_holder(state, headers, id, operation)
        .await?
        .0)
}

/// Where a new connection goes: the member's own row in this workspace, or
/// (API keys only, for admins) a row shared with every member. A legacy
/// personal space is always the account's own.
fn new_connection_owner(
    requested: Option<zuse_protocol::cloud_connections::ConnectionOwner>,
    method: zuse_protocol::cloud_connections::ConnectionMethod,
    organization: bool,
) -> Result<zuse_protocol::cloud_connections::ConnectionOwner, ApiError> {
    use zuse_protocol::cloud_connections::ConnectionOwner;
    let owner = requested.unwrap_or(ConnectionOwner::default_for(method));
    if !owner.allows(method) {
        return Err(ApiError::bad_request("shared_connections_must_be_api_keys"));
    }
    Ok(if organization {
        owner
    } else {
        ConnectionOwner::Member
    })
}

async fn configure_agent_connection(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Result<Json<zuse_protocol::cloud_connections::ConfigureConnection>, JsonRejection>,
) -> Result<Json<zuse_protocol::cloud_connections::AgentConnection>, ApiError> {
    let Json(mut request) = body.map_err(|_| ApiError::bad_request("invalid_agent_connection"))?;
    use zuse_protocol::cloud_connections::ConnectionOwner;
    let control = state
        .store
        .connections
        .as_ref()
        .ok_or_else(|| ApiError::unavailable("cloud_agent_connection_writes_disabled"))?;
    let access = state.access(&headers, AccessKind::Content).await?;
    // Replacing a credential keeps the row where it is; only the people who
    // may manage that row can replace it.
    let (owner, ownership) = if let Some(id) = request.connection_id.clone() {
        let (owner, member) = agent_connection_holder(&state, &headers, &id, false).await?;
        let ownership = if member.is_some() {
            ConnectionOwner::Member
        } else {
            ConnectionOwner::Shared
        };
        (owner, ownership)
    } else {
        let ownership = new_connection_owner(
            request.owner,
            request.method,
            access.scope.organization_id().is_some(),
        )?;
        if ownership == ConnectionOwner::Shared {
            state.access(&headers, AccessKind::Administration).await?;
        }
        (access.owner_id.clone(), ownership)
    };
    request.owner = Some(ownership);
    let mut connection = control
        .configure(
            &owner,
            &access.actor.account_id,
            request,
            chrono::Utc::now().timestamp_millis(),
        )
        .await?;
    connection.owner = Some(ownership);
    Ok(Json(connection))
}
async fn start_agent_login(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Result<Json<zuse_protocol::cloud_connections::StartConnectionLogin>, JsonRejection>,
) -> Result<Json<zuse_protocol::cloud_connections::LoginOperation>, ApiError> {
    let Json(request) = body.map_err(|_| ApiError::bad_request("invalid_device_login"))?;
    // An interactive sign-in is always the member's own connection in this
    // workspace, keyed by (workspace, member).
    if request.owner == Some(zuse_protocol::cloud_connections::ConnectionOwner::Shared) {
        return Err(ApiError::bad_request("shared_connections_must_be_api_keys"));
    }
    let access = state.access(&headers, AccessKind::Content).await?;
    let owner = match &request.connection_id {
        // Signing an existing row in again keeps it where it is, and only
        // its own member may.
        Some(id) => match agent_connection_holder(&state, &headers, id, false).await? {
            (owner, Some(member)) if member == access.actor.account_id => owner,
            _ => return Err(ApiError::forbidden("agent_connection_not_owned")),
        },
        None => access.owner_id.clone(),
    };
    let control = state
        .store
        .connections
        .as_ref()
        .ok_or_else(|| ApiError::unavailable("cloud_agent_connection_writes_disabled"))?;
    Ok(Json(
        control
            .start_login(
                &owner,
                &access.actor.account_id,
                request,
                chrono::Utc::now().timestamp_millis(),
            )
            .await?,
    ))
}
async fn agent_login_operation(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<zuse_protocol::cloud_connections::LoginOperation>, ApiError> {
    let owner = agent_connection_owner(&state, &headers, &id, true).await?;
    let control = state
        .store
        .connections
        .as_ref()
        .ok_or_else(|| ApiError::unavailable("cloud_agent_connection_writes_disabled"))?;
    Ok(Json(
        control
            .operation(&owner, &id, chrono::Utc::now().timestamp_millis())
            .await?,
    ))
}
async fn submit_agent_login_code(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    body: Result<Json<zuse_protocol::cloud_connections::SubmitLoginCode>, JsonRejection>,
) -> Result<Json<zuse_protocol::cloud_connections::LoginOperation>, ApiError> {
    // Interactive sign-ins are the member's own: only the person who started
    // one may finish it, in the workspace they started it in.
    let access = state.access(&headers, AccessKind::Content).await?;
    let Json(request) = body.map_err(|_| ApiError::bad_request("invalid_login_code"))?;
    let owner = agent_connection_owner(&state, &headers, &id, true).await?;
    let control = state
        .store
        .connections
        .as_ref()
        .ok_or_else(|| ApiError::unavailable("cloud_agent_connection_writes_disabled"))?;
    Ok(Json(
        control
            .submit_code(
                &owner,
                &access.actor.account_id,
                &id,
                request,
                chrono::Utc::now().timestamp_millis(),
            )
            .await?,
    ))
}
async fn cancel_agent_login(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<zuse_protocol::cloud_connections::LoginOperation>, ApiError> {
    let owner = agent_connection_owner(&state, &headers, &id, true).await?;
    let control = state
        .store
        .connections
        .as_ref()
        .ok_or_else(|| ApiError::unavailable("cloud_agent_connection_writes_disabled"))?;
    Ok(Json(
        control
            .cancel(&owner, &id, chrono::Utc::now().timestamp_millis())
            .await?,
    ))
}
async fn disconnect_agent(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let owner = agent_connection_owner(&state, &headers, &id, false).await?;
    let control = state
        .store
        .connections
        .as_ref()
        .ok_or_else(|| ApiError::unavailable("cloud_agent_connection_writes_disabled"))?;
    control
        .disconnect(&owner, &id, chrono::Utc::now().timestamp_millis())
        .await?;
    Ok(Json(json!({"ok":true})))
}

#[cfg(test)]
mod agent_connection_owner_tests {
    use super::*;
    use crate::auth::{Membership, MembershipRole, Principal};
    use zuse_protocol::cloud_connections::{ConnectionMethod, ConnectionOwner};

    fn member(actor: &str) -> Access {
        Access {
            actor: Principal {
                account_id: actor.into(),
            },
            scope: crate::access::Scope::Organization {
                organization_id: "team".into(),
            },
            owner_id: "organization:team".into(),
            membership: Some(Membership {
                id: format!("membership-{actor}"),
                user_id: actor.into(),
                organization_id: "team".into(),
                status: "active".into(),
                role: MembershipRole {
                    slug: "member".into(),
                },
            }),
        }
    }

    #[test]
    fn members_manage_their_own_rows_and_admins_the_shared_ones() {
        let a = member("user-a");
        assert_eq!(
            connection_manager("organization:team", Some("user-a"), &a).unwrap(),
            ConnectionManager::Member
        );
        assert_eq!(
            connection_manager("organization:team", None, &a).unwrap(),
            ConnectionManager::Administrator
        );
        // Another member's row: not listed, not usable, not removable.
        assert_eq!(
            connection_manager("organization:team", Some("user-b"), &a)
                .unwrap_err()
                .code,
            "agent_connection_not_owned"
        );
        // Their own row from before member connections stays theirs.
        assert_eq!(
            connection_manager("user-a", Some("user-a"), &a).unwrap(),
            ConnectionManager::Member
        );
    }

    #[test]
    fn subscriptions_connect_inside_an_organization_as_the_members_own() {
        assert_eq!(
            new_connection_owner(None, ConnectionMethod::SetupToken, true).unwrap(),
            ConnectionOwner::Member
        );
        assert_eq!(
            new_connection_owner(None, ConnectionMethod::ApiKey, true).unwrap(),
            ConnectionOwner::Shared
        );
        assert_eq!(
            new_connection_owner(
                Some(ConnectionOwner::Member),
                ConnectionMethod::ApiKey,
                true
            )
            .unwrap(),
            ConnectionOwner::Member
        );
        assert_eq!(
            new_connection_owner(
                Some(ConnectionOwner::Shared),
                ConnectionMethod::SetupToken,
                true
            )
            .unwrap_err()
            .code,
            "shared_connections_must_be_api_keys"
        );
        // A legacy personal space (older apps send no workspace) keeps every
        // row as the account's own.
        assert_eq!(
            new_connection_owner(None, ConnectionMethod::ApiKey, false).unwrap(),
            ConnectionOwner::Member
        );
    }
}

async fn computer_capabilities(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let access = state.access(&headers, AccessKind::Content).await?;
    let mut capabilities = state
        .store
        .computer_capabilities_for_actor(
            &access.owner_id,
            &access.actor.account_id,
            chrono::Utc::now().timestamp_millis(),
        )
        .await?;
    if !state
        .runtime
        .as_ref()
        .is_some_and(|runtime| runtime.creation_enabled_for(&access.owner_id))
    {
        capabilities.can_allocate = false;
        capabilities
            .allocation_blockers
            .push("cloud_workspace_creation_disabled".into());
    }
    let payload = serde_json::to_value(&capabilities)
        .map_err(|_| ApiError::unavailable("response_serialization_failed"))?;
    conditional_json_response(&headers, &payload)
}
async fn machine(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<zuse_protocol::cloud_computers::MachineVersion>, ApiError> {
    let access = state.access(&headers, AccessKind::Content).await?;
    Ok(Json(state.store.machine_for(&access).await?))
}
async fn save_machine(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Result<Json<zuse_protocol::cloud_computers::SaveMachine>, JsonRejection>,
) -> Result<Json<zuse_protocol::cloud_computers::MachineVersion>, ApiError> {
    // The shared recipe needs an environment editor (owner, admin or
    // developer); personal skills and instructions any chat-capable member.
    let access = state.access(&headers, AccessKind::Content).await?;
    let Json(request) = body.map_err(|_| ApiError::bad_request("invalid_machine_recipe"))?;
    Ok(Json(
        state
            .store
            .save_machine_scoped(&access, request, chrono::Utc::now().timestamp_millis())
            .await?,
    ))
}
async fn rebuild_machine(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<zuse_protocol::cloud_computers::MachineVersion>, ApiError> {
    let access = state.access(&headers, AccessKind::Environment).await?;
    Ok(Json(
        state
            .store
            .rebuild_machine_scoped(&access, chrono::Utc::now().timestamp_millis())
            .await?,
    ))
}
async fn project_environment(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<zuse_protocol::cloud_computers::EnvironmentVersion>, ApiError> {
    let access = state.access(&headers, AccessKind::Content).await?;
    let mut version = state
        .store
        .project_environment(&access.owner_id, &id)
        .await?;
    version.can_edit = access.can_edit_environment();
    version.history = state
        .store
        .project_environment_history(&access.owner_id, &id)
        .await?;
    Ok(Json(version))
}
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PreparationAuthorizationQuery {
    github_user_id: Option<i64>,
}
async fn authorize_project_preparation(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((id, request)): Path<(String, String)>,
    axum::extract::Query(query): axum::extract::Query<PreparationAuthorizationQuery>,
) -> Result<StatusCode, ApiError> {
    let proof = headers
        .get("authorization")
        .and_then(|h| h.to_str().ok())
        .and_then(|h| h.strip_prefix("Bearer "))
        .ok_or_else(|| ApiError::unauthorized("project_preparation_scope_denied"))?;
    let runtime = state
        .runtime
        .as_ref()
        .ok_or_else(|| ApiError::unavailable("project_preparation_authority_unavailable"))?;
    let now = chrono::Utc::now().timestamp_millis();
    if let Some(source_proof) = headers.get("x-zuse-project-source-proof") {
        let source_proof = source_proof
            .to_str()
            .map_err(|_| ApiError::forbidden("project_cache_source_grant_invalid"))?;
        let user = query
            .github_user_id
            .ok_or_else(|| ApiError::forbidden("project_cache_source_grant_invalid"))?;
        runtime
            .revalidate_project_source(&id, &request, proof, now, user, source_proof)
            .await?;
    } else {
        runtime
            .authorize_project_preparation_user(&id, &request, proof, now, query.github_user_id)
            .await?;
    }
    Ok(StatusCode::NO_CONTENT)
}
async fn project_preparation_source_credential(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((id, request)): Path<(String, String)>,
) -> Result<impl IntoResponse, ApiError> {
    let proof = headers
        .get("authorization")
        .and_then(|h| h.to_str().ok())
        .and_then(|h| h.strip_prefix("Bearer "))
        .ok_or_else(|| ApiError::unauthorized("project_preparation_scope_denied"))?;
    let grant = state
        .runtime
        .as_ref()
        .ok_or_else(|| ApiError::unavailable("project_preparation_authority_unavailable"))?
        .project_preparation_source_credential(
            &id,
            &request,
            proof,
            chrono::Utc::now().timestamp_millis(),
        )
        .await?;
    Ok((
        [(axum::http::header::CACHE_CONTROL, "no-store")],
        Json(grant),
    ))
}
/// Worker-only: a fetch token for one private repository of a user image in
/// its repository phase. The bearer is a short-lived worker proof, not a user.
async fn user_image_source_credential(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((image, project)): Path<(String, String)>,
) -> Result<impl IntoResponse, ApiError> {
    let proof = headers
        .get("authorization")
        .and_then(|h| h.to_str().ok())
        .and_then(|h| h.strip_prefix("Bearer "))
        .ok_or_else(|| ApiError::unauthorized("user_image_source_scope_denied"))?;
    let grant = state
        .runtime
        .as_ref()
        .ok_or_else(|| ApiError::unavailable("user_image_source_authority_unavailable"))?
        .user_image_source_credential(
            &image,
            &project,
            proof,
            chrono::Utc::now().timestamp_millis(),
        )
        .await?;
    Ok((
        [(axum::http::header::CACHE_CONTROL, "no-store")],
        Json(grant),
    ))
}
async fn private_project_allocation_source(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<impl IntoResponse, ApiError> {
    let proof = headers
        .get("authorization")
        .and_then(|h| h.to_str().ok())
        .and_then(|h| h.strip_prefix("Bearer "))
        .ok_or_else(|| ApiError::unauthorized("project_cache_source_authorization_revoked"))?;
    let source = state
        .runtime
        .as_ref()
        .ok_or_else(|| ApiError::unavailable("project_cache_source_authority_unavailable"))?
        .private_project_allocation_source(&id, proof, chrono::Utc::now().timestamp_millis())
        .await?;
    Ok((
        [(axum::http::header::CACHE_CONTROL, "no-store")],
        Json(source),
    ))
}
async fn project_environment_preparation(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let access = state.access(&headers, AccessKind::Content).await?;
    Ok(Json(
        state
            .store
            .project_preparation(&access.owner_id, &id)
            .await?,
    ))
}
async fn save_project_environment(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    body: Result<Json<zuse_protocol::cloud_computers::SaveEnvironment>, JsonRejection>,
) -> Result<Json<zuse_protocol::cloud_computers::EnvironmentVersion>, ApiError> {
    let access = state.access(&headers, AccessKind::Environment).await?;
    let Json(request) = body.map_err(|_| ApiError::bad_request("invalid_environment_recipe"))?;
    Ok(Json(
        state
            .store
            .save_project_environment_scoped(
                &access,
                &id,
                request,
                chrono::Utc::now().timestamp_millis(),
            )
            .await?,
    ))
}
#[derive(Deserialize)]
struct EntitlementQuery {
    #[serde(default)]
    subscription_status_only: bool,
}

async fn entitlements(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<EntitlementQuery>,
) -> Result<Json<Value>, ApiError> {
    if query.subscription_status_only {
        let access = state.access(&headers, AccessKind::Membership).await?;
        let now = chrono::Utc::now().timestamp_millis();
        let mut conn = state.store.pool.acquire().await?;
        let ent =
            crate::billing::workspace_plan::entitlement(&mut conn, &access.owner_id, now).await?;
        return Ok(Json(json!({
            "subscribed": ent.subscription_visible,
            "canRunCloud": ent.can_run_cloud,
            "canUseCredits": ent.can_use_credits,
            "executionBlock": ent.execution_block,
        })));
    }
    let access = state.access(&headers, AccessKind::Billing).await?;
    Ok(Json(
        json!({"entitlements":state.store.entitlements(&access.owner_id).await?,"catalog":state.store.plan_catalog(&access.owner_id).await?}),
    ))
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WorkspaceQuery {
    project_id: Option<String>,
    /// `chats=true` ([`zuse_protocol::interns::CHATS_ONLY_QUERY`]): sent by
    /// every app that tells an Intern's rows from chats. The list never holds
    /// an Intern computer; an Intern thread computer is listed only to these.
    #[serde(default)]
    chats: bool,
    /// [`zuse_protocol::interns::ARCHIVED_QUERY`].
    archived: Option<bool>,
}
async fn native_link(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Result<Json<Value>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let access = state.access(&headers, AccessKind::Content).await?;
    if !matches!(access.scope, access::Scope::Personal) {
        return Err(ApiError::forbidden("environment_scope_not_supported"));
    }
    let authority = state
        .store
        .devices
        .as_ref()
        .ok_or_else(|| ApiError::unavailable("device_authority_disabled"))?;
    let Json(body) = body.map_err(|_| ApiError::bad_request("invalid_environment_link"))?;
    Ok(Json(authority.link(&access.actor.account_id, &body).await?))
}

async fn native_unlink(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Result<Json<Value>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let access = state.access(&headers, AccessKind::Content).await?;
    if !matches!(access.scope, access::Scope::Personal) {
        return Err(ApiError::forbidden("environment_scope_not_supported"));
    }
    let authority = state
        .store
        .devices
        .as_ref()
        .ok_or_else(|| ApiError::unavailable("device_authority_disabled"))?;
    let Json(body) = body.map_err(|_| ApiError::bad_request("invalid_environment_id"))?;
    Ok(Json(
        authority.unlink(&access.actor.account_id, &body).await?,
    ))
}

async fn native_link_challenge(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let access = state.access(&headers, AccessKind::Content).await?;
    if !matches!(access.scope, access::Scope::Personal) {
        return Err(ApiError::forbidden("environment_scope_not_supported"));
    }
    let authority = state
        .store
        .devices
        .as_ref()
        .ok_or_else(|| ApiError::unavailable("device_authority_disabled"))?;
    Ok(Json(
        authority.link_challenge(&access.actor.account_id).await?,
    ))
}

async fn native_heartbeat(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: Result<Json<Value>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let token = runtime_bearer(&headers)?;
    if !token.starts_with("zenv_") {
        return Err(ApiError::unauthorized("invalid_environment_credential"));
    }
    let authority = state
        .store
        .devices
        .as_ref()
        .ok_or_else(|| ApiError::unavailable("device_authority_disabled"))?;
    let Json(body) = body.map_err(|_| ApiError::bad_request("invalid_heartbeat"))?;
    Ok(Json(authority.heartbeat(&id, token, &body).await?))
}

async fn native_connect(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: Result<Json<Value>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let (_, token) = headers
        .get(header::AUTHORIZATION)
        .and_then(|h| h.to_str().ok())
        .and_then(|h| h.split_once(' '))
        .filter(|(scheme, token)| scheme.eq_ignore_ascii_case("DPoP") && !token.is_empty())
        .ok_or_else(|| ApiError::unauthorized("missing_device_token"))?;
    let proof = headers
        .get("dpop")
        .and_then(|h| h.to_str().ok())
        .ok_or_else(|| ApiError::unauthorized("missing_dpop"))?;
    let authority = state
        .store
        .devices
        .as_ref()
        .ok_or_else(|| ApiError::unavailable("device_authority_disabled"))?;
    let Json(body) = body.map_err(|_| ApiError::bad_request("invalid_connection_request"))?;
    if body["requireManaged"] != true || body["wireProtocolVersion"] != 1 {
        return Err(ApiError::bad_request("managed_protocol_required"));
    }
    Ok(Json(authority.connect(&id, token, proof).await?))
}

async fn register_native_device(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Result<Json<Value>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let authorization = headers
        .get(header::AUTHORIZATION)
        .and_then(|h| h.to_str().ok())
        .and_then(|h| h.split_once(' '))
        .filter(|(scheme, token)| scheme.eq_ignore_ascii_case("DPoP") && !token.is_empty())
        .ok_or_else(|| ApiError::unauthorized("missing_device_token"))?;
    let proof = headers
        .get("dpop")
        .and_then(|h| h.to_str().ok())
        .ok_or_else(|| ApiError::unauthorized("missing_dpop"))?;
    let authority = state
        .store
        .devices
        .as_ref()
        .ok_or_else(|| ApiError::unavailable("device_authority_disabled"))?;
    let Json(body) = body.map_err(|_| ApiError::bad_request("invalid_device"))?;
    Ok(Json(
        authority.register(authorization.1, proof, &body).await?,
    ))
}

async fn device_access_token(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let access = state.access(&headers, AccessKind::Content).await?;
    if !matches!(access.scope, access::Scope::Personal) {
        return Err(ApiError::forbidden("device_scope_not_supported"));
    }
    let proof = headers
        .get("dpop")
        .and_then(|v| v.to_str().ok())
        .ok_or_else(|| ApiError::unauthorized("missing_dpop"))?;
    let authority = state
        .store
        .devices
        .as_ref()
        .ok_or_else(|| ApiError::unavailable("device_authority_disabled"))?;
    Ok(Json(authority.mint(&access.actor.account_id, proof).await?))
}

async fn environments(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let access = state.access(&headers, AccessKind::Content).await?;
    // Organization sharing needs its own audience policy; never infer visibility
    // from organization membership alone.
    if !matches!(access.scope, access::Scope::Personal) {
        return Err(ApiError::forbidden("environment_scope_not_supported"));
    }
    let payload =
        json!({"environments": state.store.personal_environments(&access.actor.account_id).await?});
    conditional_json_response(&headers, &payload)
}

async fn workspaces(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<WorkspaceQuery>,
) -> Result<Response, ApiError> {
    let access = state.access(&headers, AccessKind::Content).await?;
    let which = if query.archived == Some(false) {
        Which::Open
    } else {
        Which::All
    };
    let payload = json!({"workspaces":state.store.workspaces(&access, query.project_id.as_deref(), query.chats, which).await?});
    conditional_json_response(&headers, &payload)
}
async fn workspace_rename(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    body: Result<Json<Value>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let access = state.access(&headers, AccessKind::Content).await?;
    if state.runtime.is_none() {
        return Err(ApiError::unavailable("cloud_runtime_writes_disabled"));
    }
    let Json(body) = body.map_err(|_| ApiError::bad_request("invalid_cloud_chat_title"))?;
    let title = body["title"]
        .as_str()
        .map(str::trim)
        .filter(|title| {
            !title.is_empty()
                && title.chars().count() <= 200
                && !title.chars().any(char::is_control)
        })
        .ok_or_else(|| ApiError::bad_request("invalid_cloud_chat_title"))?;
    Ok(Json(
        state
            .store
            .rename_workspace(&access, &id, title)
            .await?
            .public(),
    ))
}

async fn workspace(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let access = state.access(&headers, AccessKind::Content).await?;
    let workspace = state.store.workspace(&access, &id).await?;
    let mut public = crate::runtime::task_history::workspace_public_view(
        &access,
        &workspace.row,
        state.runtime.as_deref(),
    )
    .await?;
    if let Some(sharing) = chat_sharing::row_sharing(&access, &workspace.row["request_config"]) {
        let mut rows = [sharing];
        chat_sharing::name_creators(state.store.workspace_directory.as_deref(), &mut rows).await;
        let [(sharing, _)] = rows;
        public["sharing"] = sharing;
    }
    Ok(Json(public))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TaskHistoryQuery {
    before_sequence: Option<i64>,
    cache_projection: Option<bool>,
    include_workspace: Option<bool>,
    projection_only: Option<bool>,
    known_generation: Option<i64>,
    known_epoch: Option<String>,
    known_version: Option<i64>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ToolOutputQuery {
    blob_ref: String,
    offset: usize,
    limit: usize,
}
async fn tool_output_read(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Query(query): Query<ToolOutputQuery>,
) -> Result<Json<Value>, ApiError> {
    let access = state.access(&headers, AccessKind::Content).await?;
    Ok(Json(
        runtime(&state)?
            .tool_output_read(&access, &id, &query.blob_ref, query.offset, query.limit)
            .await?,
    ))
}
async fn tool_output_upload(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(chunk): Json<zuse_cloud_runtime::tool_output::ToolOutputChunk>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(
        runtime(&state)?
            .tool_output_upload(
                &id,
                runtime_bearer(&headers)?,
                chunk,
                chrono::Utc::now().timestamp_millis(),
            )
            .await?,
    ))
}
async fn preparation_logs(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let access = state.access(&headers, AccessKind::Content).await?;
    Ok(Json(runtime(&state)?.preparation_logs(&access, &id).await?))
}
async fn agent_usage(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<zuse_protocol::usage::SummaryRequest>,
) -> Result<Json<zuse_protocol::usage::ScopedSummary>, ApiError> {
    use zuse_protocol::workspace_account::WorkspaceRole;
    let access = state.access(&headers, AccessKind::Membership).await?;
    let team = access.workspace_role().is_some_and(WorkspaceRole::can_bill)
        && query.machine_id.is_none()
        && query.thread_id.is_none()
        && query.chat_id.is_none();
    let mut report = if access.workspace_role() == Some(WorkspaceRole::Billing) {
        if !team {
            return Err(ApiError::not_found("cloud_workspace_not_found"));
        }
        zuse_usage::aggregate::scoped_summary(&[], &query, false, chrono::Utc::now())
    } else {
        let access = state.access(&headers, AccessKind::Content).await?;
        let store = &state.store;
        // What one chat cost is asked with every message: the archived chats
        // are only read when it is one of them.
        let rows = |which| {
            store
                .account_computers
                .rows(&store.pool, &access.owner_id, which)
        };
        let mut computers = rows(Which::Open).await?;
        if query.machine_id.as_ref().is_none_or(|id| {
            !computers
                .iter()
                .any(|row| row["workspace_id"].as_str() == Some(id.as_str()))
        }) {
            computers = rows(Which::All).await?;
        }
        runtime(&state)?
            .agent_usage(&access, &query, &computers)
            .await?
    };
    if team {
        report.team_minutes = Some(workspace_members::team_usage(&state, &access).await?);
    }
    Ok(Json(report))
}
async fn task_history(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((id, session)): Path<(String, String)>,
    Query(query): Query<TaskHistoryQuery>,
) -> Result<Json<Value>, ApiError> {
    let access = state.access(&headers, AccessKind::Content).await?;
    Ok(Json(
        runtime(&state)?
            .task_history_with_options(
                &access,
                &id,
                &session,
                query.before_sequence,
                query.cache_projection == Some(true),
                crate::runtime::task_history::TaskHistoryOptions {
                    include_workspace: query.include_workspace == Some(true),
                    projection_only: query.projection_only == Some(true),
                    known_generation: query.known_generation,
                    known_epoch: query.known_epoch,
                    known_version: query.known_version,
                },
            )
            .await?,
    ))
}
async fn archive_status(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let access = state.access(&headers, AccessKind::Content).await?;
    let workspace = state.store.workspace(&access, &id).await?;
    Ok(Json(
        serde_json::to_value(archive::status(&workspace.row))
            .map_err(|_| ApiError::unavailable("archive_status_invalid"))?,
    ))
}

async fn command_status(
    State(state): State<AppState>,
    Path((id, command)): Path<(String, String)>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    command_item(state, id, command, headers, false).await
}
async fn command_cancel(
    State(state): State<AppState>,
    Path((id, command)): Path<(String, String)>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    command_item(state, id, command, headers, true).await
}
async fn command_item(
    state: AppState,
    id: String,
    command: String,
    headers: HeaderMap,
    cancel: bool,
) -> Result<Json<Value>, ApiError> {
    let access = state.access(&headers, AccessKind::Content).await?;
    state.store.workspace(&access, &id).await?;
    let runtime = state
        .runtime
        .as_ref()
        .ok_or_else(|| ApiError::unavailable("cloud_runtime_disabled"))?;
    Ok(Json(
        runtime
            .command_status(
                &id,
                &access,
                &command,
                cancel,
                chrono::Utc::now().timestamp_millis(),
            )
            .await?,
    ))
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CommandWatchQuery {
    #[serde(default)]
    after_revision: i64,
    wait_ms: Option<u32>,
}
async fn command_watch(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Query(query): Query<CommandWatchQuery>,
) -> Result<Json<Value>, ApiError> {
    let access = state.access(&headers, AccessKind::Content).await?;
    state.store.workspace(&access, &id).await?;
    let runtime = state
        .runtime
        .as_ref()
        .ok_or_else(|| ApiError::unavailable("cloud_runtime_disabled"))?;
    let wait = query
        .wait_ms
        .unwrap_or(zuse_protocol::cloud_commands::WATCH_MAX_WAIT_MS);
    if wait > zuse_protocol::cloud_commands::WATCH_MAX_WAIT_MS {
        return Err(ApiError::bad_request("invalid_mailbox_wait"));
    }
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_millis(wait.into());
    let mut events = runtime.mailbox_changes.subscribe();
    loop {
        let page = runtime
            .command_watch(&id, &access, query.after_revision)
            .await?;
        if !page["changes"].as_array().is_some_and(|v| v.is_empty())
            || page["resetRequired"] == true
            || tokio::time::Instant::now() >= deadline
        {
            return Ok(Json(page));
        }
        tokio::select! { _=events.recv()=>{}, _=tokio::time::sleep_until(deadline.min(tokio::time::Instant::now()+runtime.mailbox_recheck()))=>{} }
    }
}
async fn command_data_key(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let access = state.access(&headers, AccessKind::Content).await?;
    state.store.workspace(&access, &id).await?;
    let runtime = state
        .runtime
        .as_ref()
        .ok_or_else(|| ApiError::unavailable("cloud_runtime_disabled"))?;
    Ok(Json(runtime.command_data_key(&id, &access).await?))
}
/// Names the member behind each workspace command so the computer can record
/// who sent a message. Display only; the authenticated `actor` is unchanged.
async fn attach_command_authors(
    state: &AppState,
    page: &mut zuse_protocol::cloud_commands::LeasePage,
) {
    let Some(directory) = state.store.workspace_directory.as_deref() else {
        return;
    };
    let users = unnamed_command_senders(page);
    if users.is_empty() {
        return;
    }
    let profiles = chat_sharing::cached_profiles(directory, users).await;
    name_command_senders(page, |subject| {
        profiles.get(subject).map(|profile| profile.author())
    });
}
/// The member behind a command, whatever way it came in: a Slack message on a
/// team computer is named by its linked member like an app message.
fn command_sender(lease: &zuse_protocol::cloud_commands::RuntimeLease) -> Option<String> {
    zuse_protocol::cloud_commands::command_principal(lease.command.actor.as_ref())
        .map(|principal| principal.subject)
}
fn unnamed_command_senders(page: &zuse_protocol::cloud_commands::LeasePage) -> Vec<String> {
    page.leases
        .iter()
        .chain(&page.expired)
        .filter(|lease| lease.command.author.is_none())
        .filter_map(command_sender)
        .collect()
}
fn name_command_senders(
    page: &mut zuse_protocol::cloud_commands::LeasePage,
    author_of: impl Fn(&str) -> Option<Value>,
) {
    for lease in page.leases.iter_mut().chain(page.expired.iter_mut()) {
        if lease.command.author.is_none()
            && let Some(author) = command_sender(lease).and_then(|subject| author_of(&subject))
        {
            lease.command.author = Some(author);
        }
    }
}
#[cfg(test)]
#[test]
fn slack_and_app_senders_are_named_by_their_member() {
    let lease = |actor: Value| -> zuse_protocol::cloud_commands::RuntimeLease {
        serde_json::from_value(json!({"command":{"protocolVersion":3,"workspaceId":"ws","sessionId":"s","commandId":"c","kind":"messages.send","fingerprint":"f","schemaVersion":1,"keyVersion":1,"destructionFence":0,"createdAt":0,"iv":"","ciphertext":"","dependencies":[],"actor":actor},"workspaceSequence":1,"leaseToken":"t","leaseDeadline":1,"runtimeGeneration":1,"providerSandboxId":"m","storageIncarnationId":"d"})).unwrap()
    };
    let member =
        json!({"subject":"alice","membershipId":"m","organizationId":"org","role":"member"});
    let mut page: zuse_protocol::cloud_commands::LeasePage = serde_json::from_value(
        json!({"leases":[],"nonterminalCount":0,"mailboxRevision":0,"fenceRequired":false}),
    )
    .unwrap();
    page.leases = vec![
        lease(json!({"kind":"slack","member":member})),
        lease(member),
        lease(json!({"kind":"slack"})),
    ];
    assert_eq!(unnamed_command_senders(&page), ["alice", "alice"]);
    name_command_senders(&mut page, |subject| {
        (subject == "alice").then(|| json!({"name":"Alice Doe"}))
    });
    let names: Vec<_> = page
        .leases
        .iter()
        .map(|lease| lease.command.author.clone())
        .collect();
    assert_eq!(
        names,
        [
            Some(json!({"name":"Alice Doe"})),
            Some(json!({"name":"Alice Doe"})),
            None
        ]
    );
}

async fn command_lease(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: Result<Json<zuse_protocol::cloud_commands::LeaseRequest>, JsonRejection>,
) -> Result<Json<zuse_protocol::cloud_commands::LeasePage>, ApiError> {
    let Json(request) =
        body.map_err(|_| ApiError::bad_request("cloud_mailbox_revision_invalid"))?;
    let runtime = state
        .runtime
        .as_ref()
        .ok_or_else(|| ApiError::unavailable("cloud_runtime_disabled"))?;
    let credential = runtime_bearer(&headers)?;
    let wait = request.wait_ms.unwrap_or(0);
    if wait > zuse_protocol::cloud_commands::WATCH_MAX_WAIT_MS {
        return Err(ApiError::bad_request("invalid_mailbox_wait"));
    }
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_millis(wait.into());
    let mut events = runtime.mailbox_changes.subscribe();
    let mut authorized: Option<zuse_protocol::cloud_commands::LeasePage> = None;
    loop {
        let mut page = match runtime
            .command_lease(
                &id,
                credential,
                &request,
                chrono::Utc::now().timestamp_millis(),
            )
            .await
        {
            Ok(page) => page,
            // A recheck fenced after this request already authenticated, most
            // often because the runtime renewed its credential while the
            // poll was waiting. End the poll with the last authorized (empty)
            // page; the next poll authenticates afresh and sees any fence.
            Err(error) => match authorized {
                Some(page) if error.code == "workspace_runtime_fenced" => return Ok(Json(page)),
                _ => return Err(error),
            },
        };
        attach_command_authors(&state, &mut page).await;
        if !page.leases.is_empty()
            || !page.settings.is_empty()
            || page.swap_retry_after_ms.is_some()
            || page.fence_required
            || request
                .after_revision
                .is_some_and(|v| v != page.mailbox_revision)
            || tokio::time::Instant::now() >= deadline
        {
            return Ok(Json(page));
        }
        authorized = Some(page);
        tokio::select! {_=events.recv()=>{},_=tokio::time::sleep_until(deadline.min(tokio::time::Instant::now()+runtime.mailbox_recheck()))=>{}}
    }
}
async fn command_ack(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: Result<Json<zuse_protocol::cloud_commands::RuntimeAcknowledgment>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let Json(request) = body.map_err(|_| ApiError::bad_request("invalid_runtime_command_ack"))?;
    let runtime = state
        .runtime
        .as_ref()
        .ok_or_else(|| ApiError::unavailable("cloud_runtime_disabled"))?;
    Ok(Json(
        runtime
            .command_ack(
                &id,
                runtime_bearer(&headers)?,
                &request,
                chrono::Utc::now().timestamp_millis(),
            )
            .await?,
    ))
}

async fn workspace_create(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Result<Json<crate::runtime::creation::CreateWorkspace>, JsonRejection>,
) -> Result<Response, ApiError> {
    let access = state.access(&headers, AccessKind::Content).await?;
    let Json(body) = body.map_err(|_| ApiError::bad_request("invalid_cloud_workspace_request"))?;
    let runtime = state
        .runtime
        .as_ref()
        .ok_or_else(|| ApiError::unavailable("cloud_runtime_writes_disabled"))?;
    let (response, created) = runtime
        .create_workspace(&access, body, chrono::Utc::now().timestamp_millis())
        .await?;
    let id = response["workspace"]["workspaceId"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    let mut response = (
        if created {
            StatusCode::CREATED
        } else {
            StatusCode::OK
        },
        Json(response),
    )
        .into_response();
    if created {
        response.headers_mut().insert(
            "x-zuse-reconcile-cloud-workspace",
            HeaderValue::from_str(&id)
                .map_err(|_| ApiError::unavailable("cloud_workspace_response_invalid"))?,
        );
    }
    Ok(response)
}

async fn provider_grant(
    State(state): State<AppState>,
    Path((id, provider)): Path<(String, String)>,
    headers: HeaderMap,
    body: Result<Json<zuse_protocol::cloud_auth::ProviderGrantRequest>, JsonRejection>,
) -> Result<Json<zuse_protocol::cloud_auth::SealedProviderGrant>, ApiError> {
    let provider = serde_json::from_value(serde_json::json!(provider))
        .map_err(|_| ApiError::not_found("cloud_provider_not_found"))?;
    let Json(body) = body.map_err(|_| ApiError::bad_request("invalid_provider_grant_request"))?;
    let credential = runtime_bearer(&headers)?;
    let runtime = state
        .runtime
        .as_ref()
        .ok_or_else(|| ApiError::unavailable("cloud_runtime_writes_disabled"))?;
    Ok(Json(
        runtime
            .provider_grant(
                &id,
                credential,
                provider,
                body,
                chrono::Utc::now().timestamp_millis(),
            )
            .await?,
    ))
}

async fn workspace_action(
    state: AppState,
    headers: HeaderMap,
    request: zuse_protocol::cloud_lifecycle::ActionRequest,
    action: zuse_protocol::cloud_lifecycle::Action,
) -> Result<Response, ApiError> {
    let access = state.access(&headers, AccessKind::Content).await?;
    state
        .store
        .workspace(&access, &request.workspace_id)
        .await?;
    let runtime = state
        .runtime
        .as_ref()
        .ok_or_else(|| ApiError::unavailable("cloud_runtime_disabled"))?;
    let workspace = runtime
        .lifecycle_action(
            &request.workspace_id,
            &access,
            action,
            request.command_id.as_deref(),
            chrono::Utc::now().timestamp_millis(),
        )
        .await?;
    let mut response = Json(workspace).into_response();
    response.headers_mut().insert(
        "x-zuse-reconcile-cloud-workspace",
        HeaderValue::from_str(&request.workspace_id)
            .map_err(|_| ApiError::bad_request("invalid_workspace_id"))?,
    );
    Ok(response)
}
macro_rules! lifecycle_action_route {
    ($name:ident, $action:ident) => {
        async fn $name(
            State(state): State<AppState>,
            Path(id): Path<String>,
            headers: HeaderMap,
            body: Result<Json<zuse_protocol::cloud_lifecycle::ActionRequest>, JsonRejection>,
        ) -> Result<Response, ApiError> {
            let Json(request) =
                body.map_err(|_| ApiError::bad_request("invalid_cloud_workspace_action"))?;
            if id != request.workspace_id {
                return Err(ApiError::bad_request("workspace_id_mismatch"));
            }
            workspace_action(
                state,
                headers,
                request,
                zuse_protocol::cloud_lifecycle::Action::$action,
            )
            .await
        }
    };
}
lifecycle_action_route!(workspace_pause, Pause);
lifecycle_action_route!(workspace_archive, Archive);
lifecycle_action_route!(workspace_unarchive, Unarchive);
lifecycle_action_route!(workspace_resume, Resume);
async fn runtime_lifecycle(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: Result<Json<zuse_protocol::cloud_lifecycle::RuntimeRequest>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let Json(request) =
        body.map_err(|_| ApiError::bad_request("invalid_runtime_lifecycle_request"))?;
    let runtime = state
        .runtime
        .as_ref()
        .ok_or_else(|| ApiError::unavailable("cloud_runtime_disabled"))?;
    Ok(Json(
        runtime
            .lifecycle_runtime(
                &id,
                runtime_bearer(&headers)?,
                request,
                chrono::Utc::now().timestamp_millis(),
            )
            .await?,
    ))
}

async fn runtime_update_offer(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<zuse_protocol::cloud_runtime_updates::UpdateOffer>, ApiError> {
    let runtime = state
        .runtime
        .as_ref()
        .ok_or_else(|| ApiError::unavailable("cloud_runtime_disabled"))?;
    Ok(Json(
        runtime
            .runtime_update_offer(
                &id,
                runtime_bearer(&headers)?,
                chrono::Utc::now().timestamp_millis(),
            )
            .await?,
    ))
}
async fn runtime_update_attestation(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: Result<Json<zuse_protocol::cloud_runtime_updates::RuntimeAttestation>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let Json(attestation) =
        body.map_err(|_| ApiError::bad_request("invalid_runtime_attestation"))?;
    let runtime = state
        .runtime
        .as_ref()
        .ok_or_else(|| ApiError::unavailable("cloud_runtime_disabled"))?;
    Ok(Json(
        runtime
            .runtime_update_attest(
                &id,
                runtime_bearer(&headers)?,
                attestation,
                chrono::Utc::now().timestamp_millis(),
            )
            .await?,
    ))
}
async fn harness_update_poll(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: Result<Json<zuse_protocol::cloud_harness_updates::HarnessPoll>, JsonRejection>,
) -> Result<Json<zuse_protocol::cloud_harness_updates::HarnessOffer>, ApiError> {
    let Json(poll) = body.map_err(|_| ApiError::bad_request("invalid_harness_poll"))?;
    let runtime = state
        .runtime
        .as_ref()
        .ok_or_else(|| ApiError::unavailable("cloud_runtime_disabled"))?;
    Ok(Json(
        runtime
            .harness_update_poll(
                &id,
                runtime_bearer(&headers)?,
                poll,
                chrono::Utc::now().timestamp_millis(),
            )
            .await?,
    ))
}
async fn harness_update_attestation(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: Result<Json<zuse_protocol::cloud_harness_updates::HarnessAttestation>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let Json(attestation) =
        body.map_err(|_| ApiError::bad_request("invalid_harness_attestation"))?;
    let runtime = state
        .runtime
        .as_ref()
        .ok_or_else(|| ApiError::unavailable("cloud_runtime_disabled"))?;
    Ok(Json(
        runtime
            .harness_update_attest(
                &id,
                runtime_bearer(&headers)?,
                attestation,
                chrono::Utc::now().timestamp_millis(),
            )
            .await?,
    ))
}
async fn runtime_update_status(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<zuse_protocol::cloud_runtime_updates::UpdateStatus>, ApiError> {
    let access = state.access(&headers, AccessKind::Content).await?;
    let workspace = state.store.workspace(&access, &id).await?;
    let runtime = state
        .runtime
        .as_ref()
        .ok_or_else(|| ApiError::unavailable("cloud_runtime_disabled"))?;
    Ok(Json(runtime.runtime_update_status(&workspace.row).await?))
}

async fn transcript_get(
    state: AppState,
    id: String,
    session: String,
    headers: HeaderMap,
    query: crate::transcript::ReadQuery,
    page: bool,
) -> Result<Json<Value>, ApiError> {
    let access = state.access(&headers, AccessKind::Content).await?;
    Ok(Json(
        state
            .store
            .transcript_read(&access, &id, &session, query, page)
            .await?,
    ))
}
macro_rules! transcript_read_route {
    ($name:ident,$page:literal) => {
        async fn $name(
            State(state): State<AppState>,
            Path((id, session)): Path<(String, String)>,
            headers: HeaderMap,
            Query(query): Query<crate::transcript::ReadQuery>,
        ) -> Result<Json<Value>, ApiError> {
            transcript_get(state, id, session, headers, query, $page).await
        }
    };
}
transcript_read_route!(transcript_checkpoint, false);
transcript_read_route!(transcript_page, true);
macro_rules! transcript_write_route {
    ($name:ident,$page:literal) => {
        async fn $name(
            State(state): State<AppState>,
            Path(id): Path<String>,
            headers: HeaderMap,
            body: Result<Json<crate::transcript::Upload>, JsonRejection>,
        ) -> Result<Json<Value>, ApiError> {
            let Json(body) =
                body.map_err(|_| ApiError::bad_request("invalid_transcript_upload"))?;
            let control = state
                .runtime
                .as_ref()
                .ok_or_else(|| ApiError::unavailable("cloud_runtime_disabled"))?;
            Ok(Json(
                control
                    .transcript_upload(
                        &id,
                        runtime_bearer(&headers)?,
                        body,
                        $page,
                        chrono::Utc::now().timestamp_millis(),
                    )
                    .await?,
            ))
        }
    };
}
transcript_write_route!(transcript_upload, false);
transcript_write_route!(transcript_page_upload, true);

async fn archive_object_get(
    State(state): State<AppState>,
    Path((id, operation, object)): Path<(String, String, String)>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let token = headers
        .get(header::AUTHORIZATION)
        .and_then(|h| h.to_str().ok())
        .and_then(|s| s.strip_prefix("Bearer "))
        .ok_or_else(|| ApiError::unauthorized("workspace_archive_capability_invalid"))?;
    let runtime = state
        .runtime
        .as_ref()
        .ok_or_else(|| ApiError::unavailable("cloud_runtime_disabled"))?;
    let bytes = runtime
        .archive_object(
            &id,
            &operation,
            &object,
            token,
            None,
            chrono::Utc::now().timestamp_millis(),
        )
        .await?
        .ok_or_else(|| ApiError::not_found("workspace_archive_object_missing"))?;
    Ok((
        [
            (header::CONTENT_TYPE, "text/plain"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        bytes,
    )
        .into_response())
}
async fn archive_object_put(
    State(state): State<AppState>,
    Path((id, operation, object)): Path<(String, String, String)>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let token = headers
        .get(header::AUTHORIZATION)
        .and_then(|h| h.to_str().ok())
        .and_then(|s| s.strip_prefix("Bearer "))
        .ok_or_else(|| ApiError::unauthorized("workspace_archive_capability_invalid"))?;
    let runtime = state
        .runtime
        .as_ref()
        .ok_or_else(|| ApiError::unavailable("cloud_runtime_disabled"))?;
    runtime
        .archive_object(
            &id,
            &operation,
            &object,
            token,
            Some(body.to_vec()),
            chrono::Utc::now().timestamp_millis(),
        )
        .await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

async fn account_deletion_impact(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let deletions = state
        .store
        .account_deletions
        .as_ref()
        .ok_or_else(|| ApiError::unavailable("account_deletion_unavailable"))?;
    let actor = state
        .identity
        .verify(account_deletion_bearer(&headers)?)
        .await?;
    Ok(Json(
        json!({"workspaces": deletions.workspace_impacts(&state, &actor.account_id).await?}),
    ))
}

/// Asks for the signed-in person's account to be permanently deleted. Answers
/// once that is certain to happen; clearing their computers takes longer.
async fn delete_account(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let accepted = || (StatusCode::ACCEPTED, Json(json!({"cleanupPending":true}))).into_response();
    let deletions = state
        .store
        .account_deletions
        .as_ref()
        .ok_or_else(|| ApiError::unavailable("account_deletion_unavailable"))?;
    let token = account_deletion_bearer(&headers)?;
    let account = match state.identity.verify(token).await {
        Ok(principal) => principal.account_id,
        // Asked before, and the first answer may have been lost.
        Err(error) if error.code == crate::account_deletion::DELETED => return Ok(accepted()),
        Err(error) => return Err(error),
    };
    deletions
        .request(&state, &account, chrono::Utc::now().timestamp_millis())
        .await?;
    state.identity.refuse(&account);
    Ok(accepted())
}

fn account_deletion_bearer(headers: &HeaderMap) -> Result<&str, ApiError> {
    headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split_once(' '))
        .filter(|(scheme, token)| scheme.eq_ignore_ascii_case("bearer") && !token.is_empty())
        .map(|(_, token)| token)
        .ok_or_else(|| ApiError::unauthorized("missing_bearer"))
}

async fn workspace_delete(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: Result<Json<zuse_protocol::cloud_lifecycle::ActionRequest>, JsonRejection>,
) -> Result<Response, ApiError> {
    let Json(body) = body.map_err(|_| ApiError::bad_request("invalid_cloud_workspace_action"))?;
    if body.workspace_id != id {
        return Err(ApiError::bad_request("workspace_id_mismatch"));
    }
    let access = state.access(&headers, AccessKind::Content).await?;
    state.store.workspace(&access, &id).await?;
    let control = state
        .runtime
        .as_ref()
        .ok_or_else(|| ApiError::unavailable("cloud_runtime_disabled"))?;
    let value = control
        .delete_workspace(
            &id,
            &access,
            body.command_id.as_deref(),
            chrono::Utc::now().timestamp_millis(),
        )
        .await?;
    Ok(([("x-zuse-reconcile-cloud-workspace", id)], Json(value)).into_response())
}

async fn billing_summary(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<zuse_protocol::cloud_billing::BillingSummary>, ApiError> {
    let access = state.access(&headers, AccessKind::Billing).await?;
    Ok(Json(
        state
            .store
            .billing_summary(&access.owner_id, chrono::Utc::now().timestamp_millis())
            .await?,
    ))
}
#[derive(Deserialize)]
struct BillingUsageQuery {
    cursor: Option<String>,
    limit: Option<f64>,
}
async fn billing_usage(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<BillingUsageQuery>,
) -> Result<Json<zuse_protocol::cloud_billing::BillingUsagePage>, ApiError> {
    let access = state.access(&headers, AccessKind::Billing).await?;
    let limit = query.limit.unwrap_or(50.);
    if !limit.is_finite() {
        return Err(ApiError::bad_request("invalid_billing_limit"));
    }
    Ok(Json(
        state
            .store
            .billing_usage(
                &access.owner_id,
                query.cursor.as_deref(),
                limit.trunc().clamp(1., 100.) as usize,
                chrono::Utc::now().timestamp_millis(),
            )
            .await?,
    ))
}
async fn billing_cap(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Result<Json<zuse_protocol::cloud_billing::BillingCapRequest>, JsonRejection>,
) -> Result<Json<zuse_protocol::cloud_billing::BillingSummary>, ApiError> {
    let access = state.access(&headers, AccessKind::Billing).await?;
    let Json(body) = body.map_err(|_| ApiError::bad_request("invalid_billing_cap"))?;
    Ok(Json(
        state
            .store
            .billing_set_cap(
                &access.owner_id,
                body,
                chrono::Utc::now().timestamp_millis(),
            )
            .await?,
    ))
}

/// Per-member monthly machine-minute limits. Reading and changing them both
/// need billing access: owners, admins and billing members.
async fn member_limits_get(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<zuse_protocol::cloud_billing::MemberLimits>, ApiError> {
    let access = state.access(&headers, AccessKind::Billing).await?;
    Ok(Json(
        state
            .store
            .member_limits(&access.owner_id, chrono::Utc::now().timestamp_millis())
            .await?,
    ))
}
async fn member_limits_post(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Result<Json<zuse_protocol::cloud_billing::MemberLimitsUpdate>, JsonRejection>,
) -> Result<Json<zuse_protocol::cloud_billing::MemberLimits>, ApiError> {
    let access = state.access(&headers, AccessKind::Billing).await?;
    let Json(body) = body.map_err(|_| ApiError::bad_request("invalid_member_limits"))?;
    Ok(Json(
        state
            .store
            .set_member_limits(
                &access.owner_id,
                &access.actor.account_id,
                body,
                chrono::Utc::now().timestamp_millis(),
            )
            .await?,
    ))
}

async fn billing_portal(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let access = state.access(&headers, AccessKind::Billing).await?;
    Ok(Json(
        json!({"portalUrl":state.store.billing_portal(&access.owner_id).await?}),
    ))
}

async fn billing_webhook(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(
        state
            .store
            .billing_webhook(None, &headers, &body, chrono::Utc::now().timestamp_millis())
            .await?,
    ))
}
async fn billing_webhook_provider(
    State(state): State<AppState>,
    Path(provider): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(
        state
            .store
            .billing_webhook(
                Some(&provider),
                &headers,
                &body,
                chrono::Utc::now().timestamp_millis(),
            )
            .await?,
    ))
}

async fn billing_checkout(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Result<Json<zuse_protocol::cloud_billing::BillingCheckoutRequest>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let access = state.access(&headers, AccessKind::Billing).await?;
    let Json(body) = body.map_err(|_| ApiError::bad_request("invalid_machine_offer"))?;
    let url = state
        .store
        .billing_checkout_with_key(
            &access.owner_id,
            &body.offer_id,
            chrono::Utc::now().timestamp_millis(),
            body.idempotency_key.as_deref(),
        )
        .await?;
    Ok(Json(json!({"checkoutUrl":url})))
}
#[derive(Deserialize)]
struct CheckoutReturn {
    t: Option<String>,
    checkout_id: Option<String>,
}
async fn checkout_complete(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<CheckoutReturn>,
) -> Response {
    let now = chrono::Utc::now().timestamp_millis();
    let summary = state
        .store
        .checkout_receipt(query.t.as_deref(), query.checkout_id.as_deref(), now)
        .await;
    let first_week = query
        .t
        .as_deref()
        .is_some_and(|ticket| state.store.checkout_was_first_week(ticket, now));
    if let (Some(ticket), Some(receipt), Some(campaign)) = (
        query.t.as_deref(),
        summary.as_ref(),
        crate::billing::Campaign::from_headers(&headers, now),
    ) {
        // The receipt matters more than knowing which link led to it.
        if let Err(error) = state
            .store
            .record_campaign(ticket, receipt, &campaign, now)
            .await
        {
            tracing::warn!(code = error.code, "Campaign not recorded");
        }
    }
    use zuse_browser_page::{Amount, Payment, Receipt, ReceiptAction};
    let amount = summary.as_ref().map(|summary| Amount {
        cents: summary.amount_cents,
        currency: &summary.currency,
    });
    let reference = summary
        .as_ref()
        .map(|summary| order_reference(&summary.checkout_id));
    let (payment, status, message, hint) = match summary.as_ref().map(|s| s.status.as_str()) {
        Some("active" | "paid") if first_week => (
            Payment::Confirmed,
            "Paid. Your week is on",
            "Payment received. Your first week is running: go back to Zuse and start a cloud chat. There is nothing else to press or pay.",
            "Cloud continues at the monthly price after 7 days. Cancel before then in Settings, Billing.",
        ),
        Some("active") => (
            Payment::Confirmed,
            "Subscription active",
            "Your subscription is active. Zuse picks it up automatically — return to Zuse and refresh Cloud.",
            "Open the billing portal from Zuse for your payment receipt and taxes.",
        ),
        Some("paid") => (
            Payment::Confirmed,
            "Payment confirmed",
            "Return to Zuse and refresh Cloud to see your subscription. You can close this tab.",
            "Provisioning starts automatically once payment is confirmed.",
        ),
        Some("failed") => (
            Payment::Failed,
            "Checkout was not completed",
            "This checkout did not complete. Return to Zuse to start checkout again.",
            "Nothing was charged.",
        ),
        _ => (
            Payment::Pending,
            "Payment confirmation pending",
            "We're waiting for the payment to confirm. Return to Zuse and refresh Cloud once it does.",
            "You can close this tab. Zuse picks up the payment automatically.",
        ),
    };
    let setup_call_url = std::env::var("ZUSE_SETUP_CALL_URL")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| s.starts_with("https://"))
        .unwrap_or_else(|| zuse_protocol::cloud_billing::plans::SETUP_CALL_URL.into());
    let html = zuse_browser_page::receipt(&Receipt {
        payment,
        status,
        product: if first_week {
            "Zuse Cloud, first week"
        } else {
            "Zuse Cloud subscription"
        },
        amount: if payment == Payment::Failed {
            None
        } else {
            amount
        },
        reference: reference.as_deref(),
        message,
        hint,
        action: (payment != Payment::Failed).then_some(ReceiptAction {
            label: "Book your 1-on-1 setup call",
            href: &setup_call_url,
        }),
    });
    browser_page_response(html)
}

#[derive(Deserialize)]
struct PlanStartQuery {
    t: String,
}
/// Asks before the first week ends early: opening this never charges.
async fn plan_start_page(
    State(state): State<AppState>,
    Query(query): Query<PlanStartQuery>,
) -> Response {
    use zuse_browser_page::{Action, Card, Tone, card, money};
    let now = chrono::Utc::now().timestamp_millis();
    let offer = match state.store.plan_start_offer(&query.t, now).await {
        Ok(Some(offer)) => offer,
        Ok(None) => return plan_start_nothing(),
        Err(error) => return plan_start_failed(&error),
    };
    let price = money(offer.cents, &offer.currency);
    let end = chrono::DateTime::from_timestamp_millis(offer.week_ends_at)
        .map(|end| end.format("%b %-d, %H:%M UTC").to_string())
        .unwrap_or_default();
    let title = format!("Pay {price} now?");
    let description = "You don't have to. Your first week is already paid and running, and the monthly plan starts by itself when it ends. Paying now ends the week today.";
    let pay = format!("Pay {price} now");
    browser_page_response(card(&Card {
        facts: vec![
            ("First week", format!("Paid, on until {end}")),
            ("Due now", format!("{price} a month, plus tax if any")),
        ],
        actions: vec![Action::Form {
            label: &pay,
            action: "/v1/billing/start-plan",
            fields: vec![("t", query.t.clone())],
            pending: "Paying…",
        }],
        hint: Some("To keep your first week, close this page. Nothing is charged."),
        ..Card::notice("Billing", "Not charged", Tone::Waiting, &title, description)
    }))
}
async fn plan_start(
    State(state): State<AppState>,
    axum::Form(form): axum::Form<PlanStartQuery>,
) -> Response {
    use crate::billing::PlanStart;
    use zuse_browser_page::{Action, Amount, Card, Payment, Receipt, Tone, card};
    let now = chrono::Utc::now().timestamp_millis();
    match state.store.start_plan(&form.t, now).await {
        Ok(Some(PlanStart::Paid { cents, currency })) => {
            browser_page_response(zuse_browser_page::receipt(&Receipt {
                payment: Payment::Confirmed,
                status: "Paid. Cloud is on",
                product: "Zuse Cloud, one month",
                amount: Some(Amount {
                    cents,
                    currency: &currency,
                }),
                reference: None,
                message: "Payment received. Your monthly plan is running: go back to Zuse and carry on.",
                hint: "You can close this page. Receipts are in Settings, Billing, Manage subscription.",
                action: None,
            }))
        }
        Ok(Some(PlanStart::Unpaid { pay_url })) => browser_page_response(card(&Card {
            actions: vec![Action::Link {
                label: "Pay another way",
                href: &pay_url,
                external: false,
            }],
            hint: Some("To keep your first week, close this page."),
            ..Card::notice(
                "Billing",
                "Not charged",
                Tone::Failure,
                "The payment didn't go through",
                "Nothing was charged, and your first week is still on.",
            )
        })),
        Ok(None) => plan_start_nothing(),
        Err(error) => plan_start_failed(&error),
    }
}
fn plan_start_nothing() -> Response {
    use zuse_browser_page::{Card, Tone, card};
    browser_page_response(card(&Card::notice(
        "Billing",
        "Nothing to pay",
        Tone::Success,
        "There is nothing to pay here",
        "Your first week is over or the monthly plan already started. Settings, Billing in Zuse shows your plan.",
    )))
}
fn plan_start_failed(error: &ApiError) -> Response {
    use zuse_browser_page::{Card, Tone, card};
    let expired = error.code == "invalid_checkout_ticket";
    let mut response = browser_page_response(card(&Card::notice(
        "Billing",
        if expired { "Expired" } else { "Try again" },
        Tone::Failure,
        if expired {
            "This page has expired"
        } else {
            "Billing didn't answer"
        },
        "Open Settings, Billing in Zuse to see your plan before you try again.",
    )));
    *response.status_mut() = error.status;
    response
}

/// A short, quotable order reference: the checkout id's last eight
/// alphanumerics, uppercased.
fn order_reference(checkout_id: &str) -> String {
    let tail: Vec<char> = checkout_id
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .collect();
    tail[tail.len().saturating_sub(8)..]
        .iter()
        .collect::<String>()
        .to_ascii_uppercase()
}

/// Headers for the standalone browser pages that billing returns land on.
fn browser_page_response(html: String) -> Response {
    (
        [
            (header::CONTENT_TYPE, "text/html; charset=utf-8"),
            (header::CACHE_CONTROL, "no-store"),
            (
                header::CONTENT_SECURITY_POLICY,
                zuse_browser_page::content_security_policy(),
            ),
            (header::REFERRER_POLICY, "no-referrer"),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        ],
        html,
    )
        .into_response()
}

async fn prepaid_balance(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<zuse_protocol::cloud_billing::PrepaidBalance>, ApiError> {
    let access = state.access(&headers, AccessKind::Billing).await?;
    Ok(Json(state.store.prepaid_balance(&access.owner_id).await?))
}
#[derive(Deserialize)]
struct ModelUsageQuery {
    cursor: Option<String>,
    limit: Option<usize>,
}
async fn hosted_model_usage(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ModelUsageQuery>,
) -> Result<Json<Value>, ApiError> {
    let access = state.access(&headers, AccessKind::Billing).await?;
    Ok(Json(
        state
            .store
            .hosted_model_usage(
                &access.owner_id,
                query.cursor.as_deref(),
                query.limit.unwrap_or(50),
            )
            .await?,
    ))
}
async fn prepaid_checkout(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Result<Json<zuse_protocol::cloud_billing::PrepaidCheckoutRequest>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let access = state.access(&headers, AccessKind::Billing).await?;
    let Json(body) = body.map_err(|_| ApiError::bad_request("invalid_prepaid_amount"))?;
    Ok(Json(
        json!({"checkoutUrl":state.store.prepaid_checkout_with_key(&access.owner_id,body.amount_cents,chrono::Utc::now().timestamp_millis(),body.idempotency_key.as_deref()).await?}),
    ))
}
async fn prepaid_complete() -> Response {
    browser_page_response(zuse_browser_page::receipt(&zuse_browser_page::Receipt {
        payment: zuse_browser_page::Payment::Pending,
        status: "Thanks for your purchase",
        product: "Zuse credits",
        amount: None,
        reference: None,
        message: "Your balance updates once payment is confirmed. Return to Zuse and refresh Cloud to see your credits.",
        hint: "Credits apply automatically to future Zuse invoices, including subscriptions.",
        action: None,
    }))
}

async fn project_list(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<zuse_protocol::cloud_projects::ProjectList>, ApiError> {
    let access = state.access(&headers, AccessKind::Content).await?;
    Ok(Json(state.store.project_list(&access.owner_id).await?))
}
fn project_create_precondition(headers: &HeaderMap) -> Result<bool, ApiError> {
    let values: Vec<_> = headers.get_all(header::IF_NONE_MATCH).iter().collect();
    if values.is_empty() {
        return Ok(false);
    }
    if values.len() == 1 && values[0].to_str().ok().map(str::trim) == Some("*") {
        return Ok(true);
    }
    Err(ApiError::bad_request(
        "cloud_project_create_precondition_invalid",
    ))
}
async fn project_connect(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Result<Json<zuse_protocol::cloud_projects::ProjectConnectRequest>, JsonRejection>,
) -> Result<
    (
        StatusCode,
        Json<zuse_protocol::cloud_projects::CloudProject>,
    ),
    ApiError,
> {
    let access = state.access(&headers, AccessKind::Administration).await?;
    let Json(request) = body.map_err(|_| ApiError::bad_request("invalid_request"))?;
    Ok((
        StatusCode::CREATED,
        Json(
            state
                .store
                .project_connect_conditionally(
                    &access.owner_id,
                    request,
                    chrono::Utc::now().timestamp_millis(),
                    project_create_precondition(&headers)?,
                )
                .await?,
        ),
    ))
}
async fn project_remove(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<zuse_protocol::cloud_projects::CloudProject>, ApiError> {
    let access = state.access(&headers, AccessKind::Administration).await?;
    Ok(Json(
        state
            .store
            .project_remove(&access.owner_id, &id, chrono::Utc::now().timestamp_millis())
            .await?,
    ))
}

async fn github_catalog(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let access = state.setup_access(&headers, AccessKind::Content).await?;
    if let Some(native) = state
        .store
        .github_native
        .as_ref()
        .filter(|g| g.enabled(&access.owner_id))
    {
        if native.connection_state(&access).await? == "connected" {
            if let Some(runtime) = state
                .runtime
                .as_ref()
                .filter(|r| r.scope_authority_configured())
            {
                runtime.scope_admission(&access).await?;
            }
        }
        let mut catalog = serde_json::to_value(native.catalog(&access).await?)
            .map_err(|_| ApiError::unavailable("cloud_github_unavailable"))?;
        catalog["nativeAuthority"] = json!(true);
        catalog["connectionState"] = json!(native.connection_state(&access).await?);
        return conditional_json_response(&headers, &catalog);
    }
    let bearer = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split_once(' '))
        .map(|(_, token)| token)
        .ok_or_else(|| ApiError::unauthorized("missing_bearer"))?;
    let github = state
        .store
        .github
        .as_ref()
        .ok_or_else(|| ApiError::unavailable("cloud_github_unavailable"))?;
    let catalog = serde_json::to_value(github.catalog(&access, bearer).await?)
        .map_err(|_| ApiError::unavailable("cloud_github_unavailable"))?;
    conditional_json_response(&headers, &catalog)
}

async fn github_install(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let access = state.setup_access(&headers, AccessKind::Content).await?;
    if let Some(native) = state
        .store
        .github_native
        .as_ref()
        .filter(|g| g.enabled(&access.owner_id))
    {
        return Ok(Json(native.begin(&access).await?));
    }
    let bearer = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split_once(' '))
        .map(|(_, token)| token)
        .ok_or_else(|| ApiError::unauthorized("missing_bearer"))?;
    let github = state
        .store
        .github
        .as_ref()
        .ok_or_else(|| ApiError::unavailable("cloud_github_unavailable"))?;
    Ok(Json(github.install(&access, bearer).await?))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ImageQuery {
    provider_id: Option<String>,
}
async fn image_status(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ImageQuery>,
) -> Result<Json<Value>, ApiError> {
    let access = state.access(&headers, AccessKind::Content).await?;
    if query.provider_id.as_deref().is_some_and(|p| p != "boxd") {
        return Err(ApiError::conflict("cloud_provider_unavailable"));
    }
    let logs = access
        .membership
        .as_ref()
        .is_none_or(|m| m.role.slug == "admin" || m.role.slug == "owner");
    Ok(Json(
        state.store.image_status(&access.owner_id, logs).await?,
    ))
}
async fn image_build(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Result<Json<zuse_protocol::cloud_projects::ImageBuildRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let access = state.access(&headers, AccessKind::Administration).await?;
    let Json(request) = body.map_err(|_| ApiError::bad_request("invalid_image_build_request"))?;
    let control = state
        .store
        .images
        .as_ref()
        .ok_or_else(|| ApiError::unavailable("cloud_image_writes_disabled"))?;
    if !control.config.legacy_builds {
        return Err(ApiError::conflict("cloud_image_builds_retired"));
    }
    // Check writer ownership before calling the legacy authorization authority.
    control.owned(&access.owner_id).await?.rollback().await?;
    let private:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM api_cloud_projects WHERE account_id=$1 AND included=true AND visibility='private')").bind(&access.owner_id).fetch_one(&control.pool).await?;
    let github = if private {
        if std::env::var("GITHUB_APP_ID")
            .unwrap_or_default()
            .is_empty()
            || std::env::var("GITHUB_APP_PRIVATE_KEY")
                .unwrap_or_default()
                .is_empty()
        {
            return Err(ApiError::unavailable("image_github_grants_not_configured"));
        }
        let bearer = headers
            .get(header::AUTHORIZATION)
            .and_then(|h| h.to_str().ok())
            .and_then(|h| h.split_once(' '))
            .map(|(_, token)| token)
            .ok_or_else(|| ApiError::unauthorized("missing_bearer"))?;
        Some(
            state
                .store
                .github
                .as_ref()
                .ok_or_else(|| ApiError::unavailable("cloud_github_unavailable"))?
                .catalog(&access, bearer)
                .await?,
        )
    } else {
        None
    };
    Ok((
        StatusCode::ACCEPTED,
        Json(
            state
                .store
                .image_build(
                    &access,
                    request,
                    github,
                    chrono::Utc::now().timestamp_millis(),
                )
                .await?,
        ),
    ))
}

async fn image_delete(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Result<Json<zuse_protocol::cloud_projects::ImageDeleteRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let access = state.access(&headers, AccessKind::Administration).await?;
    let Json(request) = body.map_err(|_| ApiError::bad_request("invalid_image_delete_request"))?;
    state
        .store
        .images
        .as_ref()
        .ok_or_else(|| ApiError::unavailable("cloud_image_writes_disabled"))?
        .delete_image(
            &access.owner_id,
            &request.snapshot_id,
            chrono::Utc::now().timestamp_millis(),
        )
        .await?;
    Ok((
        StatusCode::ACCEPTED,
        Json(state.store.image_status(&access.owner_id, true).await?),
    ))
}

async fn launch_asset_chunk(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Result<Json<zuse_protocol::cloud_assets::Chunk>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let access = state.access(&headers, AccessKind::Content).await?;
    let Json(body) = body.map_err(|_| ApiError::bad_request("invalid_launch_asset"))?;
    Ok(Json(
        runtime(&state)?
            .launch_asset_chunk(&access, body, chrono::Utc::now().timestamp_millis())
            .await?,
    ))
}
async fn launch_asset_commit(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Result<Json<zuse_protocol::cloud_assets::Commit>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let access = state.access(&headers, AccessKind::Content).await?;
    let Json(body) = body.map_err(|_| ApiError::bad_request("invalid_launch_asset"))?;
    Ok(Json(
        runtime(&state)?
            .launch_asset_commit(&access, body, chrono::Utc::now().timestamp_millis())
            .await?,
    ))
}
async fn runtime_asset(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((id, asset)): Path<(String, String)>,
    Query(query): Query<RuntimeAssetQuery>,
) -> Result<Json<zuse_protocol::cloud_assets::Download>, ApiError> {
    let credential = runtime_bearer(&headers)?;
    Ok(Json(
        runtime(&state)?
            .runtime_asset_with(
                &id,
                credential,
                &asset,
                chrono::Utc::now().timestamp_millis(),
                query.links.is_some_and(|v| v == "1"),
            )
            .await?,
    ))
}
/// `?links=1`: the computer fetches directly uploaded files from object
/// storage itself.
#[derive(Deserialize)]
struct RuntimeAssetQuery {
    links: Option<String>,
}

fn runtime(state: &AppState) -> Result<&RuntimeControl, ApiError> {
    state
        .runtime
        .as_deref()
        .ok_or_else(|| ApiError::unavailable("cloud_runtime_disabled"))
}

#[derive(Deserialize)]
struct GithubStateQuery {
    state: String,
    /// Set by the waiting-for-approval page so its reloads keep waiting.
    #[serde(default)]
    requested: Option<String>,
    /// Set after the browser handed its code to the app, to wait for it.
    #[serde(default)]
    handoff: Option<String>,
    /// The Zuse app's loopback port for the code handoff (connect only).
    #[serde(default)]
    port: Option<u16>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GithubOperationQuery {
    operation_id: String,
}
fn github_browser(headers: &HeaderMap) -> Option<&str> {
    headers
        .get(header::COOKIE)?
        .to_str()
        .ok()?
        .split(';')
        .find_map(|part| {
            let (name, value) = part.trim().split_once('=')?;
            (name == "__Host-zuse-github").then_some(value)
        })
}
fn native_github(state: &AppState) -> Result<&crate::github::native::NativeGithub, ApiError> {
    state
        .store
        .github_native
        .as_deref()
        .ok_or_else(|| ApiError::unavailable("github_native_disabled"))
}
async fn github_connect(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<GithubStateQuery>,
) -> Result<Response, ApiError> {
    let (url, browser) = native_github(&state)?
        .browser_start(&query.state, github_browser(&headers))
        .await?;
    let mut response = axum::response::Redirect::temporary(&url).into_response();
    response.headers_mut().insert(
        header::SET_COOKIE,
        HeaderValue::from_str(&format!(
            "__Host-zuse-github={browser}; Path=/; Secure; HttpOnly; SameSite=Lax; Max-Age=600"
        ))
        .map_err(|_| ApiError::unavailable("github_cookie_unavailable"))?,
    );
    // Which loopback port the app that opened this link listens on, so the
    // confirmation page hands its code to that app.
    if let Some(port) = query
        .port
        .filter(|port| crate::github::native::RETURN_PORTS.contains(port))
    {
        response.headers_mut().append(
            header::SET_COOKIE,
            HeaderValue::from_str(&format!(
                "__Host-zuse-github-port={port}; Path=/; Secure; HttpOnly; SameSite=Lax; Max-Age=600"
            ))
            .map_err(|_| ApiError::unavailable("github_cookie_unavailable"))?,
        );
    }
    response.headers_mut().insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    Ok(response)
}
/// The app's loopback port from the connect link, when it gave one.
fn github_return_port(headers: &HeaderMap) -> Option<u16> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(';'))
        .find_map(|part| {
            let (name, value) = part.trim().split_once('=')?;
            (name == "__Host-zuse-github-port").then_some(value)
        })
        .and_then(|value| value.parse().ok())
        .filter(|port| crate::github::native::RETURN_PORTS.contains(port))
}
async fn github_callback(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<crate::github::native::Callback>,
) -> Result<Response, ApiError> {
    native_github(&state)?
        .callback(&query, github_browser(&headers))
        .await?;
    Ok(github_browser_response(
        github_page(&state, &query.state, &headers).await?,
    ))
}
/// Every browser page names the initiating Zuse account, so a visitor who
/// opened someone else's link can see whose account it would connect to.
async fn github_page(
    state: &AppState,
    query_state: &str,
    headers: &HeaderMap,
) -> Result<String, ApiError> {
    let github = native_github(state)?;
    let browser = github_browser(headers);
    let account = github_account_label(state, github, query_state, browser).await;
    let hint = crate::github::native::SetupHint {
        return_port: github_return_port(headers),
        ..Default::default()
    };
    github
        .browser_page_after(query_state, browser, account.as_deref(), hint)
        .await
}
async fn github_account_label(
    state: &AppState,
    github: &crate::github::native::NativeGithub,
    query_state: &str,
    browser: Option<&str>,
) -> Option<String> {
    let actor = github.browser_actor(query_state, browser).await.ok()?;
    match state.identity.account_label(&actor).await {
        Ok(label) => label,
        Err(error) => {
            tracing::warn!(code = error.code, "Zuse account label unavailable");
            None
        }
    }
}
fn github_browser_response(html: String) -> Response {
    let mut response = axum::response::Html(html).into_response();
    response.headers_mut().insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(zuse_browser_page::content_security_policy()),
    );
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    // no-referrer serializes Origin as null on native form POSTs. Keep the
    // exact origin check while excluding OAuth codes/state paths from referrers.
    response.headers_mut().insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("strict-origin"),
    );
    response
}
async fn github_browser_page(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<GithubStateQuery>,
) -> Result<Response, ApiError> {
    let github = native_github(&state)?;
    let browser = github_browser(&headers);
    let account = github_account_label(&state, github, &query.state, browser).await;
    let hint = crate::github::native::SetupHint {
        requested: query.requested.is_some(),
        handoff: query.handoff.is_some(),
        return_port: github_return_port(&headers),
        ..Default::default()
    };
    Ok(github_browser_response(
        github
            .browser_page_after(&query.state, browser, account.as_deref(), hint)
            .await?,
    ))
}
async fn github_browser_access(
    state: &AppState,
    transaction: crate::github::native::BrowserTransaction,
) -> Result<Access, ApiError> {
    let actor = crate::auth::Principal {
        account_id: transaction.actor,
    };
    let (scope, membership) = if transaction.owner == actor.account_id {
        (access::Scope::Personal, None)
    } else {
        let organization_id = transaction
            .owner
            .strip_prefix("organization:")
            .ok_or_else(|| ApiError::forbidden("github_browser_scope_mismatch"))?;
        let member = access::organization_member(
            state.identity.as_ref(),
            state.organizations_enabled,
            &actor.account_id,
            organization_id,
        )
        .await?;
        if !zuse_protocol::workspace_account::WorkspaceRole::parse(&member.role.slug)
            .is_some_and(|role| role.can_run())
        {
            return Err(ApiError::forbidden("workspace_access_denied"));
        }
        (
            access::Scope::Organization {
                organization_id: organization_id.to_owned(),
            },
            Some(member),
        )
    };
    Ok(Access {
        actor,
        scope,
        owner_id: transaction.owner,
        membership,
    })
}
async fn github_browser_select(
    State(state): State<AppState>,
    headers: HeaderMap,
    axum::Form(selection): axum::Form<crate::github::native::BrowserSelection>,
) -> Result<Response, ApiError> {
    let github = native_github(&state)?;
    if !headers
        .get(header::ORIGIN)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|origin| github.browser_origin_matches(origin))
    {
        return Err(ApiError::forbidden("github_browser_origin_mismatch"));
    }
    let transaction = github
        .confirm_browser(&selection, github_browser(&headers))
        .await?;
    if transaction.confirmation {
        // A fresh GitHub identity links only after the initiating app enters
        // the code this page shows; this browser cannot finish it alone.
        return Ok(github_browser_response(
            github_page(&state, &selection.state, &headers).await?,
        ));
    }
    let operation_id = transaction.operation_id.clone();
    let access = github_browser_access(&state, transaction).await?;
    if let Err(error) = github
        .select(
            &access,
            &crate::github::native::Selection {
                operation_id,
                installation_id: selection.installation_id,
            },
        )
        .await
    {
        let mut response =
            github_browser_response(github.browser_failure_page(&selection.state, error.code));
        *response.status_mut() = error.status;
        return Ok(response);
    }
    if let Some(joining) = state.store.github_organization_authority() {
        joining.notify_dispatch();
    }
    // Conflict checks and cloud-chat deliveries the webhook may have queued.
    crate::github::native::wake_pull_request_worker();
    Ok(github_browser_response(
        github_page(&state, &selection.state, &headers).await?,
    ))
}
async fn github_status(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<GithubOperationQuery>,
) -> Result<Json<Value>, ApiError> {
    let access = state.setup_access(&headers, AccessKind::Content).await?;
    Ok(Json(
        native_github(&state)?
            .operation(&access, &query.operation_id)
            .await?,
    ))
}
async fn github_confirm(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<crate::github::native::AppConfirmation>,
) -> Result<StatusCode, ApiError> {
    let access = state.setup_access(&headers, AccessKind::Content).await?;
    native_github(&state)?
        .confirm_app(&access, &request)
        .await?;
    if let Some(joining) = state.store.github_organization_authority() {
        joining.notify_dispatch();
    }
    Ok(StatusCode::NO_CONTENT)
}
async fn github_select(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(selection): Json<crate::github::native::Selection>,
) -> Result<StatusCode, ApiError> {
    let access = state.setup_access(&headers, AccessKind::Content).await?;
    native_github(&state)?.select(&access, &selection).await?;
    if let Some(joining) = state.store.github_organization_authority() {
        joining.notify_dispatch();
    }
    Ok(StatusCode::NO_CONTENT)
}
async fn github_cancel(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(query): Json<GithubOperationQuery>,
) -> Result<StatusCode, ApiError> {
    let access = state.setup_access(&headers, AccessKind::Content).await?;
    native_github(&state)?
        .cancel(&access, &query.operation_id)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct GithubInstallationRemoval {
    installation_id: i64,
}
async fn github_remove(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<GithubInstallationRemoval>,
) -> Result<Json<Value>, ApiError> {
    let access = state.setup_access(&headers, AccessKind::Content).await?;
    Ok(Json(
        native_github(&state)?
            .remove_installation(&access, request.installation_id)
            .await?,
    ))
}
async fn github_disconnect(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<StatusCode, ApiError> {
    let access = state.setup_access(&headers, AccessKind::Content).await?;
    native_github(&state)?.disconnect(&access).await?;
    Ok(StatusCode::NO_CONTENT)
}
async fn github_webhook(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<StatusCode, ApiError> {
    let get = |name: &str| {
        headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
    };
    native_github(&state)?
        .webhook(
            get("x-hub-signature-256"),
            get("x-github-delivery"),
            get("x-github-event"),
            &body,
        )
        .await?;
    if let Some(joining) = state.store.github_organization_authority() {
        joining.notify_dispatch();
    }
    Ok(StatusCode::NO_CONTENT)
}

async fn runtime_github_grant(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(request): Json<crate::runtime::github::GitGrantRequest>,
) -> Result<Json<Value>, ApiError> {
    let credential = runtime_bearer(&headers)?;
    let runtime = state
        .runtime
        .as_ref()
        .ok_or_else(|| ApiError::unavailable("cloud_runtime_writes_disabled"))?;
    Ok(Json(
        runtime
            .github_grant(
                native_github(&state)?,
                &id,
                credential,
                request,
                chrono::Utc::now().timestamp_millis(),
            )
            .await?,
    ))
}
#[derive(Deserialize)]
struct GithubPullRequest {
    #[serde(default)]
    draft: bool,
    repository: String,
    title: String,
    head: String,
    base: String,
    #[serde(default)]
    body: String,
}
async fn github_pull_request(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<GithubPullRequest>,
) -> Result<Json<Value>, ApiError> {
    let access = state.access(&headers, AccessKind::Content).await?;
    Ok(Json(
        native_github(&state)?
            .create_pull_request(
                &access,
                &request.repository,
                &request.title,
                &request.head,
                &request.base,
                &request.body,
                request.draft,
            )
            .await?,
    ))
}

/// A Zuse Review run on the user's device, posted as the Zuse GitHub App.
async fn github_code_review(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(plan): Json<crate::github::native::ReviewPlan>,
) -> Result<Json<Value>, ApiError> {
    let access = state.access(&headers, AccessKind::Content).await?;
    Ok(Json(
        native_github(&state)?
            .post_code_review(&access, &plan)
            .await?,
    ))
}

async fn allocation_scope(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<StatusCode, ApiError> {
    let runtime = state
        .runtime
        .as_ref()
        .ok_or_else(|| ApiError::unavailable("cloud_runtime_writes_disabled"))?;
    runtime
        .authorize_allocation_scope(
            &id,
            runtime_bearer(&headers)?,
            chrono::Utc::now().timestamp_millis(),
        )
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn list_workload_secrets(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(project): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let access = state.access(&headers, AccessKind::Content).await?;
    let runtime = state
        .runtime
        .as_ref()
        .ok_or_else(|| ApiError::unavailable("cloud_runtime_disabled"))?;
    Ok(Json(runtime.workload_secrets(&access, &project).await?))
}
async fn save_workload_secret(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(project): Path<String>,
    body: Result<Json<crate::runtime::workload_secrets::SaveWorkloadSecret>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    // Shared secrets need an environment editor, personal ones only a
    // chat-capable member; checked by the vault.
    let access = state.access(&headers, AccessKind::Content).await?;
    let Json(request) = body.map_err(|_| ApiError::bad_request("invalid_workload_secret"))?;
    let runtime = state
        .runtime
        .as_ref()
        .ok_or_else(|| ApiError::unavailable("cloud_runtime_disabled"))?;
    Ok(Json(
        runtime
            .save_workload_secret(
                &access,
                &project,
                request,
                chrono::Utc::now().timestamp_millis(),
            )
            .await?,
    ))
}
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SecretRevision {
    expected_revision: i64,
}
async fn revoke_workload_secret(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((project, secret)): Path<(String, String)>,
    Query(revision): Query<SecretRevision>,
) -> Result<Json<Value>, ApiError> {
    let access = state.access(&headers, AccessKind::Content).await?;
    let runtime = state
        .runtime
        .as_ref()
        .ok_or_else(|| ApiError::unavailable("cloud_runtime_disabled"))?;
    Ok(Json(
        runtime
            .revoke_workload_secret(
                &access,
                &project,
                &secret,
                revision.expected_revision,
                chrono::Utc::now().timestamp_millis(),
            )
            .await?,
    ))
}
async fn workload_secret_grant(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    body: Result<Json<crate::runtime::workload_secrets::WorkloadGrantRequest>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let credential = runtime_bearer(&headers)?;
    let Json(request) =
        body.map_err(|_| ApiError::bad_request("invalid_workload_grant_request"))?;
    let runtime = state
        .runtime
        .as_ref()
        .ok_or_else(|| ApiError::unavailable("cloud_runtime_disabled"))?;
    Ok(Json(
        runtime
            .workload_grant(
                &id,
                credential,
                request,
                chrono::Utc::now().timestamp_millis(),
            )
            .await?,
    ))
}

async fn github_browser_identity(
    State(state): State<AppState>,
    headers: HeaderMap,
    axum::Form(query): axum::Form<GithubStateQuery>,
) -> Result<Response, ApiError> {
    let github = native_github(&state)?;
    if !headers
        .get(header::ORIGIN)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|origin| github.browser_origin_matches(origin))
    {
        return Err(ApiError::forbidden("github_browser_origin_mismatch"));
    }
    let transaction = github
        .confirm_identity_browser(&query.state, github_browser(&headers))
        .await?;
    if transaction.confirmation {
        return Ok(github_browser_response(
            github_page(&state, &query.state, &headers).await?,
        ));
    }
    let operation = transaction.operation_id.clone();
    let access = github_browser_access(&state, transaction).await?;
    github.finalize_identity(&access, &operation).await?;
    if let Some(joining) = state.store.github_organization_authority() {
        joining.notify_dispatch();
    }
    Ok(github_browser_response(
        github_page(&state, &query.state, &headers).await?,
    ))
}

async fn worker_effect_scope(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<StatusCode, ApiError> {
    let runtime = state
        .runtime
        .as_ref()
        .ok_or_else(|| ApiError::unavailable("cloud_runtime_writes_disabled"))?;
    runtime
        .authorize_worker_effect_scope(
            &id,
            runtime_bearer(&headers)?,
            chrono::Utc::now().timestamp_millis(),
        )
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn github_setup(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<crate::github::native::organizations::SetupCallback>,
) -> Result<Response, ApiError> {
    if let Some(legacy) = &state.store.github {
        if let Some(url) =
            crate::github::native::organizations::legacy_setup_forward(legacy, &query)?
        {
            return Ok(axum::response::Redirect::temporary(url.as_str()).into_response());
        }
    }
    Ok(github_browser_response(
        if let Some(github) = &state.store.github_native {
            let browser = github_browser(&headers);
            let account = match query.state.as_deref().filter(|s| s.len() == 64) {
                Some(query_state) => {
                    github_account_label(&state, github, query_state, browser).await
                }
                None => None,
            };
            github
                .setup_result(
                    &query,
                    browser,
                    account.as_deref(),
                    github_return_port(&headers),
                )
                .await
        } else {
            crate::github::native::organizations::setup_notice()
        },
    ))
}

async fn runtime_repair_start(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(body): Json<crate::runtime::repair::Start>,
) -> Result<Json<Value>, ApiError> {
    let access = state.access(&headers, AccessKind::Content).await?;
    let runtime = state
        .runtime
        .as_ref()
        .ok_or_else(|| ApiError::unavailable("cloud_runtime_writes_disabled"))?;
    Ok(Json(
        runtime
            .restart_runtime(&id, &access, body, chrono::Utc::now().timestamp_millis())
            .await?,
    ))
}
async fn runtime_repair_status(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((id, operation)): Path<(String, String)>,
) -> Result<Json<Value>, ApiError> {
    let access = state.access(&headers, AccessKind::Content).await?;
    let runtime = state
        .runtime
        .as_ref()
        .ok_or_else(|| ApiError::unavailable("cloud_runtime_writes_disabled"))?;
    Ok(Json(
        runtime
            .runtime_repair_status(&id, &operation, &access)
            .await?,
    ))
}
async fn runtime_repair_resolve(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((id, operation)): Path<(String, String)>,
    Json(body): Json<crate::runtime::repair::Resolve>,
) -> Result<Json<Value>, ApiError> {
    let access = state.access(&headers, AccessKind::Content).await?;
    let runtime = state
        .runtime
        .as_ref()
        .ok_or_else(|| ApiError::unavailable("cloud_runtime_writes_disabled"))?;
    Ok(Json(
        runtime
            .resolve_runtime_repair(
                &id,
                &operation,
                &access,
                body,
                chrono::Utc::now().timestamp_millis(),
            )
            .await?,
    ))
}
async fn runtime_repair_retry(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((id, operation)): Path<(String, String)>,
) -> Result<Json<Value>, ApiError> {
    let access = state.access(&headers, AccessKind::Content).await?;
    let runtime = state
        .runtime
        .as_ref()
        .ok_or_else(|| ApiError::unavailable("cloud_runtime_writes_disabled"))?;
    Ok(Json(
        runtime
            .retry_runtime_repair(
                &id,
                &operation,
                &access,
                chrono::Utc::now().timestamp_millis(),
            )
            .await?,
    ))
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RuntimePreparationIngress {
    operation_id: String,
}
async fn runtime_preparation_ingress(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: Result<Json<RuntimePreparationIngress>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let Json(body) =
        body.map_err(|_| ApiError::bad_request("invalid_runtime_preparation_ingress"))?;
    let runtime = state
        .runtime
        .as_ref()
        .ok_or_else(|| ApiError::unavailable("cloud_runtime_disabled"))?;
    Ok(Json(
        runtime
            .preparation_ingress(
                &id,
                runtime_bearer(&headers)?,
                &body.operation_id,
                chrono::Utc::now().timestamp_millis(),
            )
            .await?,
    ))
}

async fn allocation_retry(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((id, operation)): Path<(String, String)>,
    Json(body): Json<crate::runtime::allocation::rejection::Retry>,
) -> Result<Json<Value>, ApiError> {
    let access = state.access(&headers, AccessKind::Content).await?;
    let runtime = state
        .runtime
        .as_ref()
        .ok_or_else(|| ApiError::unavailable("cloud_runtime_writes_disabled"))?;
    Ok(Json(
        runtime
            .retry_allocation(
                &id,
                &operation,
                &access,
                body,
                chrono::Utc::now().timestamp_millis(),
            )
            .await?,
    ))
}

#[cfg(test)]
mod task_history_query_tests {
    use super::*;

    #[test]
    fn task_history_query_deserializes_1rtt_and_known_cursor_params() {
        let axum::extract::Query(query): axum::extract::Query<TaskHistoryQuery> =
            axum::extract::Query::try_from_uri(
                &"/v1/cloud/workspaces/ws/sessions/s/task-history?cacheProjection=true&includeWorkspace=true&projectionOnly=true&knownGeneration=3&knownEpoch=ep-1&knownVersion=9&beforeSequence=42"
                    .parse::<axum::http::Uri>()
                    .unwrap(),
            )
            .unwrap();
        assert_eq!(query.cache_projection, Some(true));
        assert_eq!(query.include_workspace, Some(true));
        assert_eq!(query.projection_only, Some(true));
        assert_eq!(query.known_generation, Some(3));
        assert_eq!(query.known_epoch.as_deref(), Some("ep-1"));
        assert_eq!(query.known_version, Some(9));
        assert_eq!(query.before_sequence, Some(42));
    }
}

#[cfg(test)]
mod http_compression_and_etag_tests {
    use super::*;
    use crate::auth::{Identity, Membership, Principal};
    use sqlx::postgres::PgPoolOptions;
    use tower::ServiceExt;

    struct RejectIdentity;
    #[async_trait::async_trait]
    impl Identity for RejectIdentity {
        async fn verify(&self, _token: &str) -> Result<Principal, ApiError> {
            Err(ApiError::unauthorized("test_unauthorized"))
        }
        async fn membership(&self, _actor: &str, _org: &str) -> Result<Membership, ApiError> {
            Err(ApiError::forbidden("test_forbidden"))
        }
    }

    #[tokio::test]
    async fn gzip_compresses_workspace_lists_skips_secret_routes_and_304_etag_works() {
        let rows: Vec<Value> = (0..30)
            .map(|i| {
                json!({
                    "workspaceId": format!("ws-{i:04}"),
                    "projectId": "proj-main",
                    "title": format!("Cloud workspace task {i}: implement wire optimization and caching"),
                    "branch": format!("nbr/task-{i}"),
                    "state": "paused",
                    "desiredState": "paused",
                    "providerId": "boxd",
                    "rpcProtocol": "zuse-rpc-v1",
                    "updatedAt": 1733700000000i64 + i * 1000,
                })
            })
            .collect();
        let payload = json!({ "workspaces": rows });
        let raw_len = serde_json::to_vec(&payload).unwrap().len();

        let state_payload = payload.clone();
        let capabilities_payload = json!({
            "canAllocate": true,
            "allocationBlockers": [],
            "defaultHarness": "claude-code",
            "defaultModel": "claude-opus-4-6",
            "padding": "capability-metadata-entry ".repeat(20),
        });
        let environments_payload = json!({
            "environments": rows.iter().take(10).cloned().collect::<Vec<_>>()
        });
        let app = Router::new()
            .route(
                "/v1/cloud/workspaces",
                get(move |headers: HeaderMap| {
                    let value = state_payload.clone();
                    async move { conditional_json_response(&headers, &value) }
                }),
            )
            .route(
                "/v1/cloud/capabilities",
                get(move |headers: HeaderMap| {
                    let value = capabilities_payload.clone();
                    async move { conditional_json_response(&headers, &value) }
                }),
            )
            .route(
                "/v1/environments",
                get(move |headers: HeaderMap| {
                    let value = environments_payload.clone();
                    async move { conditional_json_response(&headers, &value) }
                }),
            )
            .route(
                "/v1/cloud/workspaces/ws-1/data-key",
                get(|| async {
                    Json(json!({
                        "key": "secret-data-key-material-must-never-be-compressed",
                        "padding": "a".repeat(512),
                    }))
                }),
            )
            .layer(middleware::from_fn(mark_uncompressible))
            .layer(
                tower_http::compression::CompressionLayer::new()
                    .compress_when(cloud_compression_predicate()),
            )
            .layer(middleware::map_response(private_response));

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server_task = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        // Raw client (no_gzip) inspects exact compressed bytes on the wire.
        let wire_client = reqwest::Client::builder()
            .no_proxy()
            .no_gzip()
            .build()
            .unwrap();
        let first = wire_client
            .get(format!("http://{addr}/v1/cloud/workspaces"))
            .header(header::ACCEPT_ENCODING, "gzip")
            .send()
            .await
            .unwrap();
        assert_eq!(first.status(), reqwest::StatusCode::OK);
        assert_eq!(first.headers()[header::CONTENT_ENCODING], "gzip");
        assert_eq!(first.headers()[header::CACHE_CONTROL], "no-store");
        let etag = first.headers()[header::ETAG].to_str().unwrap().to_owned();
        assert!(etag.starts_with("W/\""));
        let gz_bytes = first.bytes().await.unwrap();
        assert!(
            gz_bytes.len() * 100 <= raw_len * 30,
            "expected >70% gzip reduction: raw={raw_len} gz={}",
            gz_bytes.len()
        );

        // Conditional request returns 304 Not Modified with 0 body bytes and no Content-Encoding.
        let not_modified = wire_client
            .get(format!("http://{addr}/v1/cloud/workspaces"))
            .header(header::ACCEPT_ENCODING, "gzip")
            .header(header::IF_NONE_MATCH, &etag)
            .send()
            .await
            .unwrap();
        assert_eq!(not_modified.status(), reqwest::StatusCode::NOT_MODIFIED);
        assert!(
            not_modified
                .headers()
                .get(header::CONTENT_ENCODING)
                .is_none()
        );
        assert_eq!(not_modified.bytes().await.unwrap().len(), 0);

        // Strong-quoted tag match and comma-separated header match also work.
        let strong = etag.strip_prefix("W/").unwrap();
        let multi = wire_client
            .get(format!("http://{addr}/v1/cloud/workspaces"))
            .header(header::IF_NONE_MATCH, format!("\"other\", {strong}"))
            .send()
            .await
            .unwrap();
        assert_eq!(multi.status(), reqwest::StatusCode::NOT_MODIFIED);

        // Secret/key route must NEVER be compressed even when >256 bytes and Accept-Encoding: gzip.
        let secret_res = wire_client
            .get(format!("http://{addr}/v1/cloud/workspaces/ws-1/data-key"))
            .header(header::ACCEPT_ENCODING, "gzip")
            .send()
            .await
            .unwrap();
        assert_eq!(secret_res.status(), reqwest::StatusCode::OK);
        assert!(secret_res.headers().get(header::CONTENT_ENCODING).is_none());

        for path in ["/v1/cloud/capabilities", "/v1/environments"] {
            let initial = wire_client
                .get(format!("http://{addr}{path}"))
                .header(header::ACCEPT_ENCODING, "gzip")
                .send()
                .await
                .unwrap();
            assert_eq!(initial.status(), reqwest::StatusCode::OK, "{path}");
            assert_eq!(
                initial.headers()[header::CONTENT_ENCODING],
                "gzip",
                "{path}"
            );
            let tag = initial.headers()[header::ETAG].to_str().unwrap().to_owned();
            assert!(tag.starts_with("W/\""), "{path}");
            assert!(!initial.bytes().await.unwrap().is_empty(), "{path}");

            let revalidated = wire_client
                .get(format!("http://{addr}{path}"))
                .header(header::ACCEPT_ENCODING, "gzip")
                .header(header::IF_NONE_MATCH, &tag)
                .send()
                .await
                .unwrap();
            assert_eq!(
                revalidated.status(),
                reqwest::StatusCode::NOT_MODIFIED,
                "{path}"
            );
            assert!(
                revalidated
                    .headers()
                    .get(header::CONTENT_ENCODING)
                    .is_none(),
                "{path}"
            );
            assert_eq!(revalidated.bytes().await.unwrap().len(), 0, "{path}");
        }

        eprintln!(
            "NBR PR2 measurement (server): /v1/cloud/workspaces raw={raw_len} B -> gzip={} B ({:.1}% reduction), 304=0 B",
            gz_bytes.len(),
            (1.0 - gz_bytes.len() as f64 / raw_len as f64) * 100.0
        );

        server_task.abort();
    }

    #[tokio::test]
    async fn etag_check_never_bypasses_authorization() {
        let pool = PgPoolOptions::new()
            .connect_lazy("postgres://127.0.0.1:1/unused")
            .unwrap();
        let store = Store {
            machines: std::sync::Arc::new(crate::db::held::Held::new(1 << 20)),
            account_computers: Default::default(),
            bases: Default::default(),
            checked: Default::default(),
            account_deletions: None,
            staging_candidate: None,
            events: None,
            connections: None,
            computers: None,
            devices: None,
            plugins: None,
            provider_connections: None,
            inference_writer: None,
            inference: None,
            boundless: None,
            phones: None,
            shared_chats: None,
            images: None,
            github: None,
            github_joining: None,
            github_native: None,
            projects: None,
            project_templates: Default::default(),
            billing: None,
            pool,
            transcripts: None,
            workspace_writer: None,
            workspace_directory: None,
        };
        let state = AppState {
            store,
            identity: Arc::new(RejectIdentity),
            organizations_enabled: false,
            runtime: None,
            gateway: Arc::new(Hub::default()),
        };
        let app = router(state, vec![]);
        for uri in [
            "/v1/cloud/workspaces",
            "/v1/cloud/capabilities",
            "/v1/cloud/agents",
            "/v1/cloud/github",
            "/v1/environments",
        ] {
            let res = app
                .clone()
                .oneshot(
                    axum::http::Request::builder()
                        .uri(uri)
                        .header(header::IF_NONE_MATCH, "*")
                        .body(axum::body::Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(res.status(), StatusCode::UNAUTHORIZED, "{uri}");
        }
    }
}

async fn computer_updates(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(poll): Json<zuse_protocol::cloud_runtime_updates::UpdatePoll>,
) -> Result<Json<zuse_protocol::cloud_runtime_updates::ComputerUpdates>, ApiError> {
    let runtime = state
        .runtime
        .as_ref()
        .ok_or_else(|| ApiError::unavailable("cloud_runtime_disabled"))?;
    let credential = runtime_bearer(&headers)?;
    Ok(Json(
        runtime
            .computer_updates(&id, credential, poll, chrono::Utc::now().timestamp_millis())
            .await?,
    ))
}
async fn computer_update_progress(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(progress): Json<Vec<zuse_protocol::cloud_runtime_updates::UpdateProgress>>,
) -> Result<Json<Value>, ApiError> {
    let runtime = state
        .runtime
        .as_ref()
        .ok_or_else(|| ApiError::unavailable("cloud_runtime_disabled"))?;
    Ok(Json(
        runtime
            .update_progress(
                &id,
                runtime_bearer(&headers)?,
                progress,
                chrono::Utc::now().timestamp_millis(),
            )
            .await?,
    ))
}

async fn computer_update_swap(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    let runtime = state
        .runtime
        .as_ref()
        .ok_or_else(|| ApiError::unavailable("cloud_runtime_disabled"))?;
    let credential = runtime_bearer(&headers)?;
    let now = chrono::Utc::now().timestamp_millis();
    if let Some(token) = body["release"].as_str() {
        return Ok(Json(
            runtime.end_update_swap(&id, credential, token, now).await?,
        ));
    }
    let component = body["component"]
        .as_str()
        .ok_or_else(|| ApiError::bad_request("invalid_swap_component"))?;
    Ok(Json(
        serde_json::to_value(
            runtime
                .begin_update_swap(&id, credential, component, now)
                .await?,
        )
        .map_err(|_| ApiError::unavailable("swap_serialization_failed"))?,
    ))
}
