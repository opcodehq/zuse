use super::*;
// Append inside cloud/hosted.rs only after the backend source freeze is released.
#[cfg(test)]
mod hosted_controller_tests {
    use super::*;
    use axum::{
        Router,
        extract::{Request, State},
        response::IntoResponse,
    };
    use std::sync::Mutex;

    type Observed = Arc<Mutex<Vec<(String, String, Option<String>, String)>>>;
    async fn backend(
        State(observed): State<Observed>,
        request: Request,
    ) -> axum::response::Response {
        let method = request.method().as_str().to_owned();
        let path = request.uri().path().to_owned();
        let token = request
            .headers()
            .get("authorization")
            .and_then(|h| h.to_str().ok())
            .unwrap_or("");
        let user = token
            .split('.')
            .nth(1)
            .and_then(|payload| {
                use base64::Engine;
                base64::engine::general_purpose::URL_SAFE_NO_PAD
                    .decode(payload)
                    .ok()
            })
            .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
            .and_then(|v| v["sub"].as_str().map(str::to_owned))
            .unwrap_or_default();
        let org = request
            .headers()
            .get("x-zuse-workspace")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("organization:"))
            .map(str::to_owned);
        observed
            .lock()
            .unwrap()
            .push((method, path.clone(), org.clone(), user.clone()));
        if org.as_deref() == Some("org-a") && user != "actor-a" {
            return axum::http::StatusCode::FORBIDDEN.into_response();
        }
        if path == "/v1/workspaces" {
            let workspaces = if user == "actor-a" {
                json!([{"id":"org-a"}])
            } else {
                json!([])
            };
            return axum::Json(json!({"workspaces":workspaces})).into_response();
        }
        if path == "/v1/cloud/workspaces/workspace/task-commands" {
            let bytes = axum::body::to_bytes(request.into_body(), 128 * 1024)
                .await
                .unwrap();
            let request: Value = serde_json::from_slice(&bytes).unwrap();
            return axum::Json(json!({"durablyAdmitted":true,"commandId":request["commandId"]}))
                .into_response();
        }
        if path == "/v1/cloud/workspaces/workspace" {
            return axum::Json(json!({"workspace":{"workspaceId":"workspace","chatId":"session","initialSessionId":"session","branch":"retained-branch","state":"paused","desiredState":"paused","statusCode":"paused","revision":1,"rpcProtocol":"zuse-rpc-v1"}})).into_response();
        }
        if path == "/v1/cloud/workspaces/workspace/sessions/session/task-history" {
            return axum::Json(json!({"source":"runtime","head":{"schemaVersion":1,"payloadFormat":"zuse-cloud-admission-v1","workspaceId":"workspace","sessionId":"session","runtimeGeneration":1,"cursor":{"epoch":"epoch","version":1},"chat":{"id":"session","deviceId":"runtime","archived":false,"createdAt":"2026-01-01T00:00:00Z","threadId":"thread"},"conversations":[],"transcript":{"reset":[]},"queue":[],"queuePaused":false}})).into_response();
        }
        axum::Json(json!({"accountId":user,"projects":[],"workspaces":[],"organizationId":org}))
            .into_response()
    }
    fn controller(origin: &str, actor: &str) -> Arc<Controller> {
        let account = Account::ephemeral_fixture(origin, origin, "public-staging-client").unwrap();
        account.fixture_install(actor);
        let (scope, receiver) = watch::channel((None, None));
        let auth = CloudIdentity::hosted(account.clone(), receiver);
        Arc::new(Controller {
            account,
            api: Arc::new(CloudApi::hosted(origin).unwrap()),
            auth,
            scope,
            controller_id: format!("controller-{actor}"),
            requests: Arc::new(Semaphore::new(32)),
            login_slots: Arc::new(Semaphore::new(4)),
            shared_requests: Arc::new(Semaphore::new(32)),
            shared_controls: Arc::new(Semaphore::new(4)),
            control_requests: Arc::new(Semaphore::new(2)),
            last_login: Mutex::new(None),
            plugins: Default::default(),
            closed: CancellationToken::new(),
        })
    }
    #[tokio::test]
    async fn simultaneous_cloud_actors_use_explicit_api_and_scopes_without_local_fallback() {
        let observed: Observed = Arc::default();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let router = Router::new().fallback(backend).with_state(observed.clone());
        let task = tokio::spawn(async move {
            axum::serve(listener, router).await.unwrap();
        });
        let a = controller(&origin, "actor-a");
        let b = controller(&origin, "actor-b");
        let (ra, rb) = tokio::join!(
            a.handle(
                methods::CLOUD_CONTEXT,
                json!({"expectedAccountId":"actor-a"})
            ),
            b.handle(
                methods::CLOUD_CONTEXT,
                json!({"expectedAccountId":"actor-b"})
            )
        );
        assert!(ra.is_ok() && rb.is_ok());
        a.handle(methods::SELECT_ORG, json!({"organizationId":"org-a"}))
            .await
            .unwrap();
        assert!(
            b.handle(methods::SELECT_ORG, json!({"organizationId":"org-a"}))
                .await
                .is_err()
        );
        assert_eq!(a.current(), (Some("actor-a".into()), Some("org-a".into())));
        assert_eq!(b.current(), (Some("actor-b".into()), None));
        let RpcReply::Value(history) = a.handle(methods::CLOUD_HISTORY,json!({"workspaceId":"workspace","sessionId":"session","incremental":true,"expectedAccountId":"actor-a","expectedOrganizationId":"org-a"})).await.unwrap() else {panic!("expected saved history")};
        assert_eq!(history["head"]["sessionId"], "session");
        assert_eq!(history["workspace"]["state"], "paused");
        let before = observed.lock().unwrap().len();
        assert!(
            b.handle(
                methods::CLOUD_CONTEXT,
                json!({"expectedAccountId":"actor-a"})
            )
            .await
            .is_err()
        );
        for method in [
            "ReadFile",
            "CreateTerminal",
            "RunCommand",
            "GetWorkspaceState",
        ] {
            assert!(a.handle(method, json!({})).await.is_err());
        }
        assert_eq!(observed.lock().unwrap().len(), before);
        assert!(observed.lock().unwrap().iter().all(|row| row.0 == "GET"
            && (row.1 == "/v1/cloud/context"
                // Selecting a workspace confirms membership with a read of its
                // team and finds it in the account's workspace list.
                || row.1 == "/v1/workspace/team"
                || row.1 == "/v1/workspaces"
                || row.1.starts_with("/v1/cloud/workspaces/workspace"))));
        assert!(
            observed
                .lock()
                .unwrap()
                .iter()
                .any(|row| row.3 == "actor-a")
        );
        assert!(
            observed
                .lock()
                .unwrap()
                .iter()
                .any(|row| row.3 == "actor-b")
        );
        task.abort();
        let _ = task.await;
    }
    /// `(verb, path, workspace header, actor, body)` of each request the API got.
    type Calls = Arc<Mutex<Vec<(String, String, String, String, Value)>>>;
    const SLACK: &str = "https://slack-return.example";
    async fn account_api(State(calls): State<Calls>, request: Request) -> axum::response::Response {
        let (parts, incoming) = request.into_parts();
        let header = |name: &str| {
            parts
                .headers
                .get(name)
                .and_then(|v| v.to_str().ok())
                .unwrap_or_default()
                .to_owned()
        };
        let actor = {
            use base64::Engine;
            let token = header("authorization");
            base64::engine::general_purpose::URL_SAFE_NO_PAD
                .decode(token.split('.').nth(1).unwrap_or_default())
                .ok()
                .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
                .and_then(|v| v["sub"].as_str().map(str::to_owned))
                .unwrap_or_default()
        };
        let scope = header("x-zuse-workspace");
        let verb = parts.method.as_str().to_owned();
        let path = parts.uri.path().to_owned();
        let bytes = axum::body::to_bytes(incoming, 64 * 1024).await.unwrap();
        let body: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        calls
            .lock()
            .unwrap()
            .push((verb, path.clone(), scope, actor.clone(), body.clone()));
        if path == "/v1/workspaces" {
            return axum::Json(json!({"workspaces":[{"id":"org-a"},{"id":"org-b"}]}))
                .into_response();
        }
        if path == "/v1/organizations" {
            return axum::Json(json!([
                {"id":"org-a","name":"Team A","role":"owner"},
                {"id":"org-b","name":"Team B","role":"owner"},
            ]))
            .into_response();
        }
        if path.ends_with("/v1/plugins") {
            return axum::Json(match body["action"].as_str() {
                Some("list") => json!({"kind":"snapshot","canManage":true,"tenants":[],
                    "tenantId":body["tenantId"],"endpoint":"https://plugins.example",
                    "catalog":[],"connections":[]}),
                Some("connect" | "poll") => json!({"kind":"attempt","id":"attempt",
                    "connectionId":"connection","state":"pending",
                    "authorizationUrl":"https://provider.example/authorize","expiresAt":1.0}),
                _ => json!({"kind":"ok"}),
            })
            .into_response();
        }
        if path == "/v1/cloud/slack/connect" {
            return axum::Json(json!({"url":body["model"]})).into_response();
        }
        axum::Json(json!({"accountId":actor})).into_response()
    }
    /// A session signed in as `actor-a` and working in `org-a`.
    async fn team_session() -> (Arc<Controller>, Calls, tokio::task::JoinHandle<()>) {
        let calls: Calls = Arc::default();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let router = Router::new()
            .fallback(account_api)
            .with_state(calls.clone());
        let task = tokio::spawn(async move {
            axum::serve(listener, router).await.unwrap();
        });
        let mut session = controller(&origin, "actor-a");
        let mut api = CloudApi::hosted(&origin).unwrap();
        api.slack_origin = Some(url::Url::parse(SLACK).unwrap().origin());
        Arc::get_mut(&mut session).unwrap().api = Arc::new(api);
        session
            .handle(methods::SELECT_ORG, json!({"organizationId":"org-a"}))
            .await
            .unwrap();
        calls.lock().unwrap().clear();
        (session, calls, task)
    }
    fn named(mut params: Value, account: &str, organization: Option<&str>) -> Value {
        params["expectedAccountId"] = json!(account);
        params["expectedOrganizationId"] = json!(organization);
        params
    }
    async fn value(session: &Controller, method: &str, params: Value) -> Result<Value, RpcError> {
        match session.handle(method, params).await? {
            RpcReply::Value(value) => Ok(value),
            _ => panic!("{method} replied with a stream"),
        }
    }

    #[tokio::test]
    async fn workspace_management_reaches_the_sessions_account_and_workspace() {
        use methods as m;
        let (session, calls, task) = team_session().await;
        let proposal = "msp_0123456789abcdef0123456789abcdef";
        let proposal_path = format!("/v1/cloud/machine/setup-proposals/{proposal}");
        let apply_path = format!("{proposal_path}/apply");
        let discard_path = format!("{proposal_path}/discard");
        for (method, params, verb, path) in [
            (
                m::CLOUD_MODEL_POLICY,
                json!({}),
                "GET",
                "/v1/workspace/model-policy",
            ),
            (
                m::CLOUD_MODEL_POLICY_UPDATE,
                json!({}),
                "PUT",
                "/v1/workspace/model-policy",
            ),
            (
                m::CLOUD_MODEL_PREFERENCES,
                json!({}),
                "GET",
                "/v1/workspace/model-preferences",
            ),
            (
                m::CLOUD_MODEL_PREFERENCES_UPDATE,
                json!({"connectionId":"c"}),
                "PUT",
                "/v1/workspace/model-preferences/c",
            ),
            (
                m::CLOUD_WORKSPACE_NAME_UPDATE,
                json!({"name":"Team"}),
                "POST",
                "/v1/workspace/rename",
            ),
            (
                m::CLOUD_WORKSPACE_DEFAULTS_UPDATE,
                json!({}),
                "PUT",
                "/v1/workspace/defaults",
            ),
            (
                m::CLOUD_WORKSPACE_DELETION,
                json!({}),
                "GET",
                "/v1/workspace/deletion",
            ),
            (
                m::CLOUD_WORKSPACE_DELETION_REQUEST,
                json!({}),
                "POST",
                "/v1/workspace/deletion",
            ),
            (
                m::CLOUD_WORKSPACE_AUTOMATIONS,
                json!({}),
                "GET",
                "/v1/workspace/automations",
            ),
            (
                m::CLOUD_WORKSPACE_AUTOMATION_SAVE,
                json!({"automationId":"a"}),
                "POST",
                "/v1/workspace/automations/a",
            ),
            (
                m::CLOUD_WORKSPACE_AUTOMATION_TRIGGER,
                json!({"automationId":"a"}),
                "POST",
                "/v1/workspace/automations/a/events",
            ),
            (
                m::CLOUD_WORKSPACE_AUTOMATION_RUNS,
                json!({"automationId":"a"}),
                "GET",
                "/v1/workspace/automations/a/runs",
            ),
            (
                m::CLOUD_WORKSPACE_RENAME,
                json!({"workspaceId":"w","title":"T"}),
                "POST",
                "/v1/cloud/workspaces/w/rename",
            ),
            (
                m::CLOUD_CHAT_SHARING,
                json!({"workspaceId":"w"}),
                "GET",
                "/v1/cloud/workspaces/w/sharing",
            ),
            (
                m::CLOUD_CHAT_SHARING_UPDATE,
                json!({"workspaceId":"w"}),
                "POST",
                "/v1/cloud/workspaces/w/sharing",
            ),
            (
                m::CLOUD_GITHUB_INSTALL,
                json!({"action":"disconnect"}),
                "POST",
                "/v1/cloud/github/disconnect",
            ),
            (
                m::CLOUD_AGENT_LOGIN_CODE,
                json!({"operationId":"op","code":"4/0abcdefghijklmnop"}),
                "POST",
                "/v1/cloud/agents/operations/op/code",
            ),
            (
                m::CLOUD_AGENT_DISCONNECT,
                json!({"connectionId":"c"}),
                "DELETE",
                "/v1/cloud/agents/c",
            ),
            (
                m::CLOUD_PROJECT_ENVIRONMENT,
                json!({"projectId":"p"}),
                "GET",
                "/v1/cloud/projects/p/environment",
            ),
            (
                m::CLOUD_PROJECT_SECRETS,
                json!({"projectId":"p"}),
                "GET",
                "/v1/cloud/projects/p/secrets",
            ),
            (
                m::CLOUD_PROJECT_SECRET_SAVE,
                json!({"projectId":"p"}),
                "POST",
                "/v1/cloud/projects/p/secrets",
            ),
            (
                m::CLOUD_PROJECT_SECRET_REVOKE,
                json!({"projectId":"p","secretId":"s","expectedRevision":1}),
                "DELETE",
                "/v1/cloud/projects/p/secrets/s",
            ),
            (m::CLOUD_MACHINE, json!({}), "GET", "/v1/cloud/machine"),
            (
                m::CLOUD_PROVIDER_CONNECTIONS,
                json!({}),
                "GET",
                "/v1/cloud/provider-connections",
            ),
            (
                m::CLOUD_PROVIDER_CONNECTION_CREATE,
                json!({"provider":"instabox","label":"My Instabox","fields":{"api_key":"k"}}),
                "POST",
                "/v1/cloud/provider-connections",
            ),
            (
                m::CLOUD_PROVIDER_CONNECTION_ROTATE,
                json!({"connectionId":"pconn_1","fields":{"api_key":"k2"}}),
                "POST",
                "/v1/cloud/provider-connections/pconn_1/rotate",
            ),
            (
                m::CLOUD_PROVIDER_CONNECTION_DELETE,
                json!({"connectionId":"pconn_1"}),
                "DELETE",
                "/v1/cloud/provider-connections/pconn_1",
            ),
            (
                m::CLOUD_MACHINE_REBUILD,
                json!({}),
                "POST",
                "/v1/cloud/machine/rebuild",
            ),
            (
                m::CLOUD_MACHINE_SETUP_PROPOSAL,
                json!({"proposalId":proposal}),
                "GET",
                proposal_path.as_str(),
            ),
            (
                m::CLOUD_MACHINE_SETUP_APPLY,
                json!({"proposalId":proposal}),
                "POST",
                apply_path.as_str(),
            ),
            (
                m::CLOUD_MACHINE_SETUP_DISCARD,
                json!({"proposalId":proposal}),
                "POST",
                discard_path.as_str(),
            ),
            (m::CLOUD_IMAGE, json!({}), "GET", "/v1/cloud/image"),
            (
                m::CLOUD_IMAGE_DELETE,
                json!({"snapshotId":"i"}),
                "POST",
                "/v1/cloud/image/delete",
            ),
            (
                m::CLOUD_INTERNS,
                json!({"workspaceId":"w"}),
                "GET",
                "/v1/cloud/workspaces/w/zappers",
            ),
            (
                m::CLOUD_INTERN_COMPUTERS,
                json!({}),
                "GET",
                "/v1/cloud/zapper-computers",
            ),
            (
                m::CLOUD_INTERN_COMPUTER_DELETE,
                json!({"internId":"z"}),
                "DELETE",
                "/v1/cloud/zapper-computers/z",
            ),
            (
                m::CLOUD_COMPUTER_CONTROL,
                json!({"action":"list"}),
                "GET",
                "/v1/cloud/bridge/computers",
            ),
            (
                m::SLACK_CONNECTIONS,
                json!({"workspaceId":"organization:org-a"}),
                "GET",
                "/v1/cloud/slack",
            ),
            (
                m::SLACK_CONFIRM,
                json!({"workspaceId":"organization:org-a","pendingId":"p","accept":true}),
                "POST",
                "/v1/cloud/slack/confirm",
            ),
            (
                m::SLACK_DISCONNECT,
                json!({"teamId":"t","slackUserId":"u"}),
                "POST",
                "/v1/cloud/slack/disconnect",
            ),
        ] {
            calls.lock().unwrap().clear();
            value(&session, method, named(params, "actor-a", Some("org-a")))
                .await
                .unwrap_or_else(|error| panic!("{method}: {error}"));
            let seen = calls.lock().unwrap();
            assert_eq!(seen.len(), 1, "{method}");
            let call = &seen[0];
            assert_eq!(
                (call.2.as_str(), call.3.as_str()),
                ("organization:org-a", "actor-a"),
                "{method}"
            );
            assert_eq!((call.0.as_str(), call.1.as_str()), (verb, path), "{method}");
            assert!(call.4.get("expectedAccountId").is_none(), "{method}");
        }
        task.abort();
    }

    #[tokio::test]
    async fn every_served_method_refuses_another_scope_and_a_signed_out_browser() {
        let (session, calls, task) = team_session().await;
        let signed_out = controller(session.api.origin.as_str().trim_end_matches('/'), "actor-a");
        signed_out.account.sign_out().unwrap();
        for row in methods::METHODS.iter().filter(|row| row.hosted) {
            let method = row.name;
            for params in [
                json!({}),
                json!({"expectedAccountId":"actor-a"}),
                named(json!({}), "actor-b", Some("org-a")),
                named(json!({}), "actor-a", Some("org-b")),
                named(json!({}), "actor-a", None),
            ] {
                let Err(error) = session.handle(method, params).await else {
                    panic!("{method} served another scope");
                };
                assert!(
                    error.to_string().contains("Your account changed"),
                    "{method}: {error}"
                );
            }
            let Err(error) = signed_out
                .handle(method, named(json!({}), "actor-a", None))
                .await
            else {
                panic!("{method} served a signed-out browser");
            };
            assert!(error.to_string().contains("Sign in"), "{method}: {error}");
        }
        for method in [
            methods::CLOUD_CLEANUP_MIRROR,
            methods::CLOUD_LOCAL_TERMINAL,
            methods::CLOUD_SYNC_CONFIGURE,
            methods::CLOUD_CHECKOUT_SYNC_CONFIGURE,
            methods::PLUGIN_TOOLS,
            methods::SLACK_CHAT_LINK_CREATE,
            methods::UPLOAD_CHUNK,
        ] {
            assert!(
                session
                    .handle(method, named(json!({}), "actor-a", Some("org-a")))
                    .await
                    .is_err(),
                "{method}"
            );
        }
        assert!(calls.lock().unwrap().is_empty());
        task.abort();
    }

    #[tokio::test]
    async fn slack_links_open_only_on_this_deployments_addresses() {
        let (session, calls, task) = team_session().await;
        let own = format!("{}slack/oauth/start?state=s", session.api.origin);
        // The fixture returns the requested model as the link.
        let connect = |link: &str| {
            named(
                json!({"workspaceId":"organization:org-a","projectId":"p","agent":"codex","model":link}),
                "actor-a",
                Some("org-a"),
            )
        };
        for link in [own.as_str(), &format!("{SLACK}/slack/oauth/start?state=s")] {
            let reply = value(&session, methods::SLACK_CONNECT, connect(link))
                .await
                .unwrap_or_else(|error| panic!("{link}: {error}"));
            assert_eq!(reply["data"]["url"], *link);
        }
        for link in [
            "https://foreign.example/slack/oauth/start?state=s",
            "http://slack-return.example/slack/oauth/start?state=s",
            "https://slack-return.example:8443/slack/oauth/start?state=s",
            "https://slack-return.example.foreign.example/slack/oauth/start",
            "https://user@slack-return.example/slack/oauth/start",
            "https://slack-return.example/elsewhere",
        ] {
            assert!(
                value(&session, methods::SLACK_CONNECT, connect(link))
                    .await
                    .is_err(),
                "{link}"
            );
        }
        calls.lock().unwrap().clear();
        for workspace in ["personal", "organization:org-b"] {
            let params = named(json!({"workspaceId":workspace}), "actor-a", Some("org-a"));
            assert!(
                value(&session, methods::SLACK_CONNECTIONS, params)
                    .await
                    .is_err()
            );
        }
        assert!(calls.lock().unwrap().is_empty());
        task.abort();
    }

    #[cfg(feature = "test-support")]
    #[tokio::test]
    async fn plugins_stay_in_the_sessions_account_and_workspace() {
        let (session, calls, task) = team_session().await;
        let list = value(&session, methods::PLUGINS, json!({"action":"list"}))
            .await
            .unwrap();
        assert_eq!(list["kind"], "snapshot");
        assert_eq!(list["tenantId"], "organization:org-a");
        // Another membership is offered only after the session selects it.
        let tenants: Vec<&str> = list["tenants"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["id"].as_str().unwrap())
            .collect();
        assert_eq!(tenants, ["personal:actor-a", "organization:org-a"]);

        let personal = json!({"action":"list","tenantId":"personal:actor-a"});
        let selected = value(&session, methods::SELECT_PLUGIN_WORKSPACE, personal)
            .await
            .unwrap();
        assert_eq!(selected["tenantId"], "personal:actor-a");

        calls.lock().unwrap().clear();
        let connect = json!({"action":"connect","tenantId":"organization:org-a",
            "pluginId":"linear","label":"Linear","requestId":"r"});
        let attempt = value(&session, methods::PLUGINS, connect.clone())
            .await
            .unwrap();
        assert_eq!(
            attempt["authorizationUrl"],
            "https://provider.example/authorize"
        );
        for action in [
            json!({"action":"setEnabled","tenantId":"organization:org-a","connectionId":"c","enabled":false}),
            json!({"action":"disconnect","tenantId":"organization:org-a","connectionId":"c"}),
            json!({"action":"complete","tenantId":"personal:actor-a","ticket":"t"}),
        ] {
            let done = value(&session, methods::PLUGINS, action).await.unwrap();
            assert_eq!(done["kind"], "ok");
        }
        {
            let seen = calls.lock().unwrap();
            assert_eq!(seen[0].1, "/v1/organization-workspaces/org-a/v1/plugins");
            assert_eq!(seen[0].4["returnTo"], json!({"kind":"web"}));
            assert!(seen.iter().all(|call| call.3 == "actor-a"));
            assert_eq!(seen[3].2, "personal");
        }

        calls.lock().unwrap().clear();
        let mut desktop = connect.clone();
        desktop["returnTo"] = json!({"kind":"desktop","port":8976});
        for refused in [
            json!({"action":"list","tenantId":"organization:org-b"}),
            json!({"action":"list","tenantId":"personal:actor-b"}),
            json!({"action":"disconnect","tenantId":"personal:actor-b","connectionId":"c"}),
            json!({"action":"addLocalServer","tenantId":"personal:actor-a","requestId":"r","name":"Files","command":"files"}),
            json!({"action":"disconnect","tenantId":"personal:actor-a","connectionId":"local-files"}),
            desktop,
            named(json!({"action":"list"}), "actor-b", Some("org-a")),
            named(json!({"action":"list"}), "actor-a", Some("org-b")),
        ] {
            assert!(
                value(&session, methods::PLUGINS, refused.clone())
                    .await
                    .is_err(),
                "{refused}"
            );
        }
        for refused in [json!({"action":"list"}), connect] {
            assert!(
                value(&session, methods::SELECT_PLUGIN_WORKSPACE, refused)
                    .await
                    .is_err()
            );
        }
        let other = controller(session.api.origin.as_str().trim_end_matches('/'), "actor-b");
        let theirs = value(&other, methods::PLUGINS, json!({"action":"list"}))
            .await
            .unwrap();
        assert_eq!(theirs["tenantId"], "personal:actor-b");
        other.account.sign_out().unwrap();
        calls.lock().unwrap().clear();
        assert!(
            value(&other, methods::PLUGINS, json!({"action":"list"}))
                .await
                .is_err()
        );
        assert!(calls.lock().unwrap().is_empty());
        task.abort();
    }
    /// A conversation of 70 messages: 64 in its saved head and 6 in a page.
    async fn long_history(runtime: bool) -> (Arc<Controller>, tokio::task::JoinHandle<()>) {
        use base64::Engine;
        let encoded = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode([42; 32]);
        let key = zuse_cloud_projection::TranscriptKey::parse(&encoded).unwrap();
        let entries = |range: std::ops::Range<i64>| -> Vec<Value> {
            range
                .map(|n| json!({"id":format!("m{n}"),"role":"user","parts":[],"createdAt":n,"deviceId":"device"}))
                .collect()
        };
        let head = json!({"schemaVersion":1,"payloadFormat":zuse_cloud_projection::FORMAT,"workspaceId":"workspace","sessionId":"session","runtimeGeneration":1,"cursor":{"epoch":"epoch","version":1},"chat":{"id":"session","deviceId":"runtime","archived":false,"createdAt":"2026-01-01T00:00:00Z"},"conversations":[],"transcript":{"reset":entries(6..70)},"queue":[],"queuePaused":false,"olderMessageSequence":6});
        let cursor: zuse_cloud_projection::Cursor =
            serde_json::from_value(head["cursor"].clone()).unwrap();
        let sealed = key
            .seal("workspace", "session", &cursor, None, &head)
            .unwrap();
        let checkpoint = json!({"checkpoint":{"metadata":{"payloadFormat":zuse_cloud_projection::FORMAT,"workspaceId":"workspace","sessionId":"session","cursor":cursor,"runtimeGeneration":1,"ciphertextSha256":sealed.ciphertext_sha256,"ciphertextBytes":sealed.ciphertext.len()},"ciphertext":sealed.ciphertext,"transcriptKey":encoded}});
        let page = json!({"schemaVersion":1,"payloadFormat":zuse_cloud_projection::FORMAT,"workspaceId":"workspace","sessionId":"session","runtimeGeneration":1,"cursor":cursor,"beforeSequence":6,"entries":entries(0..6),"olderMessageSequence":null});
        let sealed = key
            .seal("workspace", "session", &cursor, Some(6), &page)
            .unwrap();
        let page = json!({"page":{"payloadFormat":zuse_cloud_projection::FORMAT,"beforeSequence":6,"ciphertextSha256":sealed.ciphertext_sha256,"ciphertext":sealed.ciphertext,"transcriptKey":encoded}});
        let mut saved = if runtime {
            json!({"source":"runtime","head":head})
        } else {
            json!({"source":"object-fallback","reason":"legacy_history"})
        };
        saved["registeredConversations"] = json!([{"id":"just-registered"}]);
        let answer = move |request: Request| {
            let body = match request.uri().path().rsplit('/').next().unwrap() {
                "task-history" => saved.clone(),
                "transcript-checkpoint" => checkpoint.clone(),
                "transcript-message-page" => page.clone(),
                "workspace" => {
                    json!({"workspace":{"workspaceId":"workspace","chatId":"session","initialSessionId":"session","branch":"b","state":"paused","desiredState":"paused","statusCode":"paused","revision":1,"rpcProtocol":"zuse-rpc-v1"}})
                }
                _ => json!({}),
            };
            async move { axum::Json(body) }
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let task = tokio::spawn(async move {
            axum::serve(listener, Router::new().fallback(answer))
                .await
                .unwrap();
        });
        (controller(&origin, "actor-a"), task)
    }
    /// The transcript of a long conversation is put together from its pages;
    /// the conversations registered on the server still come with it.
    #[tokio::test]
    async fn every_reply_of_a_long_history_carries_the_registered_conversations() {
        for runtime in [true, false] {
            let (session, task) = long_history(runtime).await;
            for (shown, more) in [
                (70, json!({})),
                (64, json!({"incremental":true})),
                (
                    6,
                    json!({"beforeSequence":6,"cursor":{"epoch":"epoch","version":1}}),
                ),
            ] {
                // A runtime read answers a page itself; only the fallback opens one.
                if runtime && shown == 6 {
                    continue;
                }
                let mut params = json!({"workspaceId":"workspace","sessionId":"session","expectedAccountId":"actor-a"});
                for (name, value) in more.as_object().unwrap() {
                    params[name] = value.clone();
                }
                let reply = value(&session, methods::CLOUD_HISTORY, params)
                    .await
                    .unwrap();
                let case = format!("runtime={runtime} {more}");
                assert_eq!(
                    reply["head"]["transcript"]["reset"]
                        .as_array()
                        .unwrap()
                        .len(),
                    shown,
                    "{case}"
                );
                assert_eq!(
                    reply["registeredConversations"][0]["id"], "just-registered",
                    "{case}"
                );
            }
            task.abort();
        }
    }
    #[test]
    fn hosted_denial_and_logout_do_not_read_or_purge_native_encrypted_cache() {
        const CHILD: &str = "ZUSE_HOSTED_NATIVE_CACHE_ISOLATION_CHILD";
        if std::env::var_os(CHILD).is_none() {
            let directory = tempfile::tempdir().unwrap();
            let output=std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact","cloud::hosted::hosted_tests::hosted_controller_tests::hosted_denial_and_logout_do_not_read_or_purge_native_encrypted_cache","--nocapture"])
                .env(CHILD,"1").env("ZUSE_CLOUD_HISTORY_CACHE_ROOT",directory.path()).output().unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stdout)
            );
            return;
        }
        tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(async {
            use zuse_cloud_projection::{TranscriptKey,reader::Reader};
            use base64::Engine;
            let listener=tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let origin=format!("http://{}",listener.local_addr().unwrap());
            let task=tokio::spawn(async move {axum::serve(listener,Router::new().fallback(||async{axum::http::StatusCode::UNAUTHORIZED})).await.unwrap();});
            let root=std::path::PathBuf::from(std::env::var_os("ZUSE_CLOUD_HISTORY_CACHE_ROOT").unwrap());
            let reader=Reader::new(&origin).unwrap().with_scope("personal").unwrap().with_page_cache(&root,"actor-a").unwrap();
            let encoded=base64::engine::general_purpose::URL_SAFE_NO_PAD.encode([42;32]);
            let key=TranscriptKey::parse(&encoded).unwrap();
            let head:zuse_model::cloud::Head=serde_json::from_value(json!({"schemaVersion":1,"payloadFormat":zuse_cloud_projection::FORMAT,"workspaceId":"workspace","sessionId":"session","runtimeGeneration":1,"cursor":{"epoch":"epoch","version":1},"chat":{"id":"session","deviceId":"device","archived":true,"createdAt":"2026-01-01T00:00:00Z"},"conversations":[],"transcript":{"reset":[]},"queue":[],"queuePaused":false})).unwrap();
            let sealed=key.seal("workspace","session",&head.cursor,None,&head).unwrap();
            reader.cache_projection("native-key",&json!({"workspaceId":"workspace","sessionId":"session","cursor":head.cursor,"beforeSequence":null,"ciphertext":sealed.ciphertext,"transcriptKey":encoded})).unwrap();
            assert!(reader.cached_head("native-key","workspace","session").unwrap().is_some());
            let controller=controller(&origin,"actor-a");
            let RpcReply::Value(provisional)=controller.handle(methods::CLOUD_HISTORY,json!({"workspaceId":"workspace","sessionId":"session","expectedAccountId":"actor-a","cacheOnly":true})).await.unwrap()else{panic!("expected hosted cache-only reply")};
            assert!(provisional["head"].is_null());
            assert!(controller.handle(methods::CLOUD_HISTORY,json!({"workspaceId":"workspace","sessionId":"session","expectedAccountId":"actor-a"})).await.is_err());
            controller.handle(methods::CLOUD_ACCOUNT_SIGN_OUT,json!({})).await.unwrap();
            assert!(reader.cached_head("native-key","workspace","session").unwrap().is_some());
            task.abort();let _=task.await;
        });
    }
}
