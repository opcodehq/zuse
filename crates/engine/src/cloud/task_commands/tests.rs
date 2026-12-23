use super::*;
fn asset() -> Asset {
    Asset {
        asset_id: "asset-a".into(),
        mime_type: "text/plain".into(),
        original_name: "notes.txt".into(),
        size_bytes: 5,
        sha256: "fixture-digest".into(),
    }
}
fn run(cwd: &str, files: Vec<String>) -> Value {
    json!({"chatId":"session-a","cloudCommandId":"action-a","command":{"kind":"run","messageId":"user-a","request":{"prompt":zuse_protocol::message_attachments::with_attachments("inspect",&files),"harness":"codex","model":"model-a","reasoning":null,"modelOptions":{},"cwd":cwd,"sandbox":"workspace-write","autoApprove":false,"resume":null,"attachments":files,"worktree":null,"mcp":null}}})
}
#[test]
fn unresolved_machine_paths_and_unreviewed_queue_revisions_fail_closed() {
    assert!(
        normalize(
            methods::QUEUE_COMMAND,
            &run(".", vec!["/Users/test/secret.txt".into()])
        )
        .is_err()
    );
    // A chat whose folder the computer owns (a cloud Intern's own chat shows
    // its absolute folder there) runs in that folder: the path never leaves
    // this device, and the send is not refused.
    for owned in ["/home/zuse/.zuse-data/interns/z1", "/Users/test/repo", "~"] {
        let sent =
            serde_json::to_value(normalize(methods::QUEUE_COMMAND, &run(owned, vec![])).unwrap())
                .unwrap();
        assert_eq!(sent["action"]["payload"]["request"]["cwd"], ".", "{owned}");
    }
    assert!(normalize(methods::QUEUE_COMMAND, &run("../outside", vec![])).is_err());
    let relative = serde_json::to_value(
        normalize(methods::QUEUE_COMMAND, &run("packages/api", vec![])).unwrap(),
    )
    .unwrap();
    assert_eq!(
        relative["action"]["payload"]["request"]["cwd"],
        "packages/api"
    );

    let mut request = run(".", vec![]);
    request["command"]["request"]["mcp"] = json!({"command":"/Users/test/tool","args":[]});
    assert!(normalize(methods::QUEUE_COMMAND, &request).is_err());
}
#[test]
fn assets_roundtrip_without_local_paths() {
    let reference = asset_ref(&asset()).unwrap();
    assert!(parse_asset_ref(&reference).unwrap() == asset());
}
#[test]
fn admission_projection_is_not_a_runtime_checkpoint_and_uses_canonical_user_mid() {
    let row:Workspace=serde_json::from_value(json!({"workspaceId":"workspace-a","chatId":"thread-a","initialSessionId":"session-a","branch":"task/a","state":"provisioning","desiredState":"ready","statusCode":"allocating","revision":1})).unwrap();
    let head=admission_head(&row,&json!({"commandId":"launch:workspace-a","turnId":"turn:workspace-a","agent":"codex","model":"model-a","title":"task","runtimeMode":"approval-required","firstMessage":"inspect"}),1000,true).unwrap();
    assert_eq!(head.payload_format, "zuse-cloud-admission-v1");
    assert!(head.queue_paused);
    assert_eq!(head.runtime_generation, 0);
    let zuse_model::TranscriptFrame::Reset { reset } = head.transcript.frame else {
        panic!("admission must be a complete read-only projection")
    };
    assert_eq!(reset[0].id, "turn:workspace-a");
    assert_eq!(head.chat.thread_id.as_deref(), Some("thread-a"));
}
async fn sleeping_task_http_admission(wake: Option<wire::WakePolicy>) -> Value {
    let mut params = run(".", vec![]);
    if let Some(wake) = wake {
        params["wake"] = json!(wake);
    }
    admitted_while_asleep(params).await
}
/// What the server is sent when `QueueCommand` with `params` reaches a
/// sleeping cloud computer: one admission, and no connection to the computer.
async fn admitted_while_asleep(params: Value) -> Value {
    use axum::{
        Json, Router,
        routing::{get, post},
    };
    use futures::StreamExt;
    let admitted = Arc::new(std::sync::Mutex::new(Vec::<Value>::new()));
    let capture = admitted.clone();
    let app=Router::new().route("/v1/cloud/workspaces/workspace-a",get(||async{Json(json!({"workspaceId":"workspace-a","state":"paused","commandDeliveryMode":"server-admitted-v2","commandAdmissionVersion":2}))})).route("/v1/cloud/workspaces/workspace-a/task-commands",post(move|Json(body):Json<Value>|{let capture=capture.clone();async move{capture.lock().unwrap().push(body.clone());Json(json!({"commandId":body["commandId"],"durablyAdmitted":true,"state":"waiting-for-runtime"}))}}));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    let root = tempfile::tempdir().unwrap();
    let mut config = crate::auth::AuthConfig::new(&origin, root.path());
    config.workos_client_id = None;
    let auth = Auth::new(config);
    let account = auth.user_id().unwrap();
    let api = Arc::new(CloudApi::new(&origin).unwrap());
    assert!(api.environments.get(&account, "workspace-a").is_none());
    let reply = maybe_forward(
        api.clone(),
        auth,
        account.clone(),
        None,
        "workspace-a".into(),
        methods::QUEUE_COMMAND,
        params,
        17,
    )
    .await
    .unwrap()
    .unwrap();
    let zuse_rpc::RpcReply::Stream(mut stream) = reply else {
        panic!("forward reply must preserve RPC envelope")
    };
    assert_eq!(stream.next().await.unwrap()["ok"]["durablyAdmitted"], true);
    assert!(api.environments.get(&account, "workspace-a").is_none());
    assert_eq!(admitted.lock().unwrap().len(), 1);
    let recorded = admitted.lock().unwrap()[0].clone();
    server.abort();
    recorded
}
#[tokio::test]
async fn foreground_user_send_carries_explicit_wake_in_the_same_http_admission_without_guest_connection()
 {
    assert_eq!(
        sleeping_task_http_admission(Some(wire::WakePolicy::ExplicitResume)).await["wake"],
        "explicit-resume"
    );
}

#[test]
fn only_explicit_foreground_runs_request_wake_and_background_actions_preserve_sleep() {
    let mut foreground = run(".", vec![]);
    foreground["wake"] = json!("explicit-resume");
    let selected = normalize(methods::QUEUE_COMMAND, &foreground).unwrap();
    assert_eq!(
        serde_json::to_value(selected).unwrap()["wake"],
        "explicit-resume"
    );
    foreground["wake"] = Value::Null;
    assert_eq!(
        serde_json::to_value(normalize(methods::QUEUE_COMMAND, &foreground).unwrap()).unwrap()["wake"],
        "preserve-sleep"
    );
    foreground["wake"] = json!("invalid-wake");
    assert!(normalize(methods::QUEUE_COMMAND, &foreground).is_err());
    let session = json!({"chatId":"session-a","cloudCommandId":"background-command","wake":"explicit-resume","title":"Empty conversation"});
    assert_eq!(
        serde_json::to_value(normalize(methods::CREATE_THREAD_SESSION, &session).unwrap()).unwrap()
            ["wake"],
        "preserve-sleep"
    );
}

#[test]
fn workspace_payment_refusals_explain_upgrade_and_keep_the_queue() {
    assert!(
        action_failure_message(
            "workspace_plan_required",
            "http 402 workspace_plan_required"
        )
        .contains("paid plan")
    );
}

/// A failure the app has no sentence for still shows (and copies) its real
/// reason: the status and server code, or the error text itself.
#[test]
fn an_unknown_failure_keeps_its_original_reason() {
    let message = action_failure_message(
        "Cloud service is unavailable. Try again.",
        "http 503 workspace_gateway_reconnecting",
    );
    assert!(message.starts_with("The cloud didn't take that change."));
    assert!(
        message.ends_with("(http 503 workspace_gateway_reconnecting)"),
        "{message}"
    );
    let message = action_failure_message(
        "Cloud command mode is unsupported. Reopen this computer.",
        "Cloud command mode is unsupported. Reopen this computer.",
    );
    assert!(
        message.contains("Cloud command mode is unsupported"),
        "{message}"
    );
}

/// What `QueueCommand` on a cloud computer returns when the server answers
/// task-commands with `status` and `code`.
async fn queue_command_answered_with(
    status: u16,
    code: Option<&'static str>,
) -> zuse_rpc::RpcError {
    use axum::{
        Json, Router,
        routing::{get, post},
    };
    let attempts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counted = attempts.clone();
    let app=Router::new().route("/v1/cloud/workspaces/workspace-a",get(||async{Json(json!({"workspaceId":"workspace-a","state":"ready","commandDeliveryMode":"server-admitted-v2","commandAdmissionVersion":2}))})).route("/v1/cloud/workspaces/workspace-a/task-commands",post(move||{let counted=counted.clone();async move{
        counted.fetch_add(1,std::sync::atomic::Ordering::SeqCst);
        let body=code.map_or(json!({}),|code|json!({"error":code}));
        (axum::http::StatusCode::from_u16(status).unwrap(),Json(body))
    }}));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    let root = tempfile::tempdir().unwrap();
    let mut config = crate::auth::AuthConfig::new(&origin, root.path());
    config.workos_client_id = None;
    let auth = Auth::new(config);
    let account = auth.user_id().unwrap();
    let api = Arc::new(CloudApi::new(&origin).unwrap());
    let error = match maybe_forward(
        api,
        auth,
        account,
        None,
        "workspace-a".into(),
        methods::QUEUE_COMMAND,
        run(".", vec![]),
        17,
    )
    .await
    {
        Err(error) => error,
        Ok(_) => panic!("a refused command must not read as admitted"),
    };
    server.abort();
    assert!(attempts.load(std::sync::atomic::Ordering::SeqCst) >= 1);
    error
}

/// A deploy's 502/503, or a server error, admitted nothing: the app hears
/// "not reached" and sends the same command id again (`cloud_delivery`), while
/// a refusal with its own code stays final.
#[tokio::test]
async fn a_command_the_server_never_answered_is_reported_as_not_admitted() {
    let unreachable =
        zuse_rpc::RpcError::Capability(zuse_protocol::cloud_task_commands::TASK_UNREACHABLE.into());
    for (status, code) in [
        (502, None),
        (503, None),
        (503, Some("computer_updates_busy")),
        (500, None),
    ] {
        assert_eq!(
            queue_command_answered_with(status, code).await.to_string(),
            unreachable.to_string(),
            "{status} {code:?}"
        );
    }
    assert!(!matches!(
        queue_command_answered_with(409, Some("cloud_task_session_not_registered")).await,
        zuse_rpc::RpcError::Capability(code) if code == zuse_protocol::cloud_task_commands::TASK_UNREACHABLE
    ));
}

/// ZAP-47. A failure whose cause is already a sentence shows that sentence
/// alone, never wrapped in a generic one with nested parentheses (the owner
/// saw "Couldn't send … (The cloud action was not confirmed. … (The queue
/// changed. …))" on 2026-12-21).
#[test]
fn a_failure_reads_as_one_short_sentence() {
    let message = action_failure_message(
        "This queued message changed. Refresh the queue.",
        "This queued message changed. Refresh the queue.",
    );
    assert_eq!(message, "This queued message changed. Refresh the queue.");
    let coded = action_failure_message("x", "http 500 boom");
    assert_eq!(coded.matches('(').count(), 1, "{coded}");
}

/// 2026-12-22, prod, desktop 0.29.3: no image could be sent in a cloud
/// Intern's chat. The sent bubble's thumbnail read was refused while the file
/// uploaded, and any refused call forgot every file staged for that computer,
/// so the commit always answered "Attachment staging expired".
#[tokio::test]
async fn a_refused_call_leaves_an_upload_in_flight_alone() {
    use axum::{
        Json, Router,
        routing::{get, post},
    };
    use base64::engine::general_purpose::STANDARD;
    let app = Router::new()
        .route("/v1/cloud/workspaces/workspace-a", get(|| async {
            Json(json!({"workspaceId":"workspace-a","state":"ready","commandDeliveryMode":"server-admitted-v2","commandAdmissionVersion":2}))
        }))
        .route("/v1/cloud/workspaces/workspace-a/assets/chunks", post(|| async { Json(json!({})) }))
        .route("/v1/cloud/workspaces/workspace-a/assets/commit", post(|Json(body): Json<Value>| async move {
            Json(json!({"asset":{"assetId":"asset-a","mimeType":body["mimeType"],"originalName":body["originalName"],
                "sizeBytes":body["sizeBytes"],"sha256":body["sha256"]}}))
        }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    let root = tempfile::tempdir().unwrap();
    let mut config = crate::auth::AuthConfig::new(&origin, root.path());
    config.workos_client_id = None;
    let auth = Auth::new(config);
    let account = auth.user_id().unwrap();
    let api = Arc::new(CloudApi::new(&origin).unwrap());
    let call = |method: &'static str, params: Value| {
        maybe_forward(
            api.clone(),
            auth.clone(),
            account.clone(),
            None,
            "workspace-a".into(),
            method,
            params,
            17,
        )
    };
    call(
        methods::UPLOAD_CHUNK,
        json!({"uploadId":"file-a","seq":0,"data":STANDARD.encode(b"image")}),
    )
    .await
    .unwrap();
    assert!(
        call(
            methods::READ_ATTACHMENT_CHUNK,
            json!({"path":"pending/file-a/Image 1.png","offset":0}),
        )
        .await
        .is_err()
    );
    let committed = call(
        methods::UPLOAD_COMMIT,
        json!({"uploadId":"file-a","fileName":"Image 1.png"}),
    )
    .await;
    server.abort();
    if let Err(error) = committed {
        panic!("the staged file is still there: {error}");
    }
}

/// A cloud conversation's messages are sent, acted on and read as messages.
/// The engine's queue methods are refused for it before anything is sent,
/// never passed to a server or a computer's own queue.
#[tokio::test]
async fn a_queue_verb_for_a_cloud_conversation_is_refused() {
    let root = tempfile::tempdir().unwrap();
    // Nothing listens here: a refusal that reached the network would not
    // name the method.
    let origin = "http://127.0.0.1:9";
    let mut config = crate::auth::AuthConfig::new(origin, root.path());
    config.workos_client_id = None;
    let auth = Auth::new(config);
    let account = auth.user_id().unwrap();
    let api = Arc::new(CloudApi::new(origin).unwrap());
    for (method, params) in [
        (
            methods::QUEUE_MESSAGE,
            json!({"chatId":"session-a","cloudCommandId":"action-a","text":"later"}),
        ),
        (methods::WATCH_QUEUE, json!({"chatId":"session-a"})),
    ] {
        let refused = maybe_forward(
            api.clone(),
            auth.clone(),
            account.clone(),
            None,
            "workspace-a".into(),
            method,
            params,
            17,
        )
        .await;
        let Err(zuse_rpc::RpcError::Failed(message)) = refused else {
            panic!("{method} must be refused for a cloud conversation")
        };
        assert_eq!(
            message,
            format!("{method} is not supported for a cloud conversation.")
        );
    }
}

/// Stopping a turn still goes to the server as its own command.
#[tokio::test]
async fn an_interrupt_for_a_cloud_conversation_is_still_forwarded() {
    let sent = admitted_while_asleep(
        json!({"chatId":"session-a","cloudCommandId":"stop-a","command":{"kind":"interrupt"}}),
    )
    .await;
    assert_eq!(sent["commandId"], "stop-a");
    assert_eq!(sent["sessionId"], "session-a");
    assert_eq!(sent["action"]["type"], "submit");
    assert_eq!(sent["action"]["payload"]["kind"], "interrupt");
    assert_eq!(sent["wake"], "preserve-sleep");
}
