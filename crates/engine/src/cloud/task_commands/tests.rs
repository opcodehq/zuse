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
    assert!(
        normalize(
            methods::SEND_QUEUED_MESSAGE_NOW,
            &json!({"cloudCommandId":"action-a","chatId":"session-a","id":"queued-a"})
        )
        .is_err()
    );
    let result=normalize(methods::MOVE_QUEUED_MESSAGE,&json!({"cloudCommandId":"action-a","chatId":"session-a","id":"queued-a","revision":7,"toIndex":2})).unwrap();
    assert_eq!(
        serde_json::to_value(result).unwrap()["action"],
        json!({"type":"move","queueId":"queued-a","revision":7,"toIndex":2})
    );
}
#[test]
fn queued_identity_survives_promotion_and_assets_roundtrip_without_local_paths() {
    let reference = asset_ref(&asset()).unwrap();
    assert!(parse_asset_ref(&reference).unwrap() == asset());
    let request=normalize(methods::QUEUE_MESSAGE,&json!({"cloudCommandId":"action-a","chatId":"session-a","text":"later","attachments":[reference],"holdForTurnEnd":true})).unwrap();
    let value = serde_json::to_value(request).unwrap();
    assert_eq!(value["action"]["queueId"], value["action"]["messageId"]);
    assert_eq!(value["action"]["holdForTurnEnd"], true);
    let page=queue_page(json!({"items":[{"id":"q","text":"later","revision":8,"attachments":[asset()],"editing":{"actorId":"someone","deviceId":"phone","expiresAt":12}}]}),0).unwrap();
    assert!(
        page["items"][0]["attachments"][0]
            .as_str()
            .unwrap()
            .starts_with(ASSET_PREFIX)
    );
    assert_eq!(page["items"][0]["deliveryGate"]["kind"], "editing");
    assert_eq!(page["items"][0]["deliveryGate"]["ownerDeviceId"], "phone");
    assert_eq!(page["items"][0]["revision"], 8);
}
#[test]
fn lease_receipt_binds_reviewed_revision_text_and_exact_asset_refs() {
    let page = queue_page(
        json!({"items":[{"id":"q","text":"original","revision":3,"attachments":[asset()]}]}),
        0,
    )
    .unwrap();
    let value = local_reply(
        methods::BEGIN_QUEUED_MESSAGE_EDIT,
        &json!({"id":"q","revision":3}),
        json!({"id":"q","revision":3,"leaseId":"lease-a","expiresAt":9000}),
        Some(&page),
    )
    .unwrap();
    assert_eq!(value["text"], "original");
    assert_eq!(
        value["baseTextHash"],
        format!("{:x}", Sha256::digest(b"original"))
    );
    assert!(zuse_protocol::presentation::queue_edit_lease(&value).is_some());
    assert!(
        local_reply(
            methods::BEGIN_QUEUED_MESSAGE_EDIT,
            &json!({"id":"q","revision":2}),
            json!({"leaseId":"lease-a","expiresAt":9000}),
            Some(&page)
        )
        .is_err()
    );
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
    let mut params = run(".", vec![]);
    if let Some(wake) = wake {
        params["wake"] = json!(wake);
    }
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
    for (method, extra) in [
        (methods::QUEUE_MESSAGE, json!({"text":"background"})),
        (
            methods::UPDATE_QUEUED_MESSAGE,
            json!({"id":"queued-row","revision":1,"text":"edited"}),
        ),
        (
            methods::CREATE_THREAD_SESSION,
            json!({"title":"Empty conversation"}),
        ),
    ] {
        let mut params = json!({"chatId":"session-a","cloudCommandId":"background-command","wake":"explicit-resume"});
        params
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        assert_eq!(
            serde_json::to_value(normalize(method, &params).unwrap()).unwrap()["wake"],
            "preserve-sleep"
        );
    }
}

#[test]
fn queued_row_steer_is_explicit_and_only_startup_refusals_retry_briefly() {
    let mut p = json!({"cloudCommandId":"steer-row","chatId":"session-a","id":"q","revision":1});
    let request = normalize(methods::STEER_QUEUED_MESSAGE_NOW, &p).unwrap();
    assert!(matches!(
        request.action,
        wire::Action::SteerNow { explicit: true, .. }
    ));
    let mut legacy = serde_json::to_value(&request).unwrap();
    legacy["action"].as_object_mut().unwrap().remove("explicit");
    let legacy: wire::Request = serde_json::from_value(legacy).unwrap();
    assert!(matches!(
        legacy.action,
        wire::Action::SteerNow {
            explicit: false,
            ..
        }
    ));
    assert!(
        serde_json::to_value(&legacy).unwrap()["action"]
            .get("explicit")
            .is_none()
    );
    p["explicit"] = json!(false);
    assert!(matches!(
        normalize(methods::STEER_QUEUED_MESSAGE_NOW, &p)
            .unwrap()
            .action,
        wire::Action::SteerNow {
            explicit: false,
            ..
        }
    ));
    let elapsed = std::time::Duration::from_secs;
    assert!(retry_starting_steer(
        &request.action,
        Some("cloud_task_steer_turn_required"),
        elapsed(0)
    ));
    assert!(retry_starting_steer(
        &request.action,
        Some("cloud_task_steer_turn_required"),
        elapsed(9)
    ));
    assert!(!retry_starting_steer(
        &request.action,
        Some("cloud_task_steer_turn_required"),
        elapsed(10)
    ));
    assert!(!retry_starting_steer(
        &request.action,
        Some("cloud_task_steer_turn_changed"),
        elapsed(0)
    ));
    assert!(!retry_starting_steer(
        &wire::Action::SendNow {
            queue_id: "q".into(),
            revision: 1
        },
        Some("cloud_task_steer_turn_required"),
        elapsed(0)
    ));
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
    assert!(
        refusal_message("workspace_plan_required")
            .unwrap()
            .contains("paid plan")
    );
    assert_eq!(
        queue_hold_message("workspace_plan_required"),
        Some("Waiting: this workspace needs a paid plan")
    );
}

#[test]
fn queued_steer_refusals_explain_the_next_action() {
    for (code, fragment) in [
        ("cloud_task_steer_turn_required", "still starting"),
        ("cloud_task_steer_turn_changed", "turn changed"),
        ("cloud_task_queue_author_review_required", "Edit and save"),
        (
            "cloud_task_active_selection_unavailable",
            "settings are unavailable",
        ),
        ("cloud_task_steer_harness_changed", "different agent"),
    ] {
        let reason = format!("http 409 {code}");
        let message = action_failure_message(code, &reason);
        assert!(message.contains(fragment), "{code}: {message}");
        assert!(!message.contains("not confirmed"));
        assert!(message.ends_with(&format!("({reason})")), "{message}");
    }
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
    // A sentence that already is the reason is not repeated.
    let selection = "This server cannot save the selected agent with queued messages yet.";
    assert_eq!(action_failure_message(selection, selection), selection);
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

/// ZAP-46. "Send next" on a cloud Intern's queued row reached the server
/// with no revision (the app held none for a row queued a moment earlier)
/// and the owner saw "The queue changed. Refresh its current revision"
/// (2026-12-21). A queue verb that acts on the row as it is now reads the
/// row's current revision when it has none, and sends once more at the
/// current revision when the server says its revision is stale.
#[tokio::test]
async fn send_next_uses_the_rows_current_revision_and_never_surfaces_a_stale_one() {
    use axum::{
        Json, Router,
        routing::{get, post},
    };
    use futures::StreamExt;
    async fn send(revision: Option<i64>, listed: bool) -> (Value, Vec<Value>) {
        let posted = Arc::new(std::sync::Mutex::new(Vec::<Value>::new()));
        let capture = posted.clone();
        let rows = if listed {
            json!([{"id":"queued-a","messageId":"m","revision":3,"text":"later","attachments":[]}])
        } else {
            json!([])
        };
        let app = Router::new()
            .route("/v1/cloud/workspaces/workspace-a", get(|| async {
                Json(json!({"workspaceId":"workspace-a","state":"ready","commandDeliveryMode":"server-admitted-v2","commandAdmissionVersion":2}))
            }))
            .route("/v1/cloud/workspaces/workspace-a/task-commands/queue", get(move || {
                let rows = rows.clone();
                async move { Json(json!({"items":rows})) }
            }))
            .route("/v1/cloud/workspaces/workspace-a/task-commands", post(move |Json(body): Json<Value>| {
                let capture = capture.clone();
                async move {
                    capture.lock().unwrap().push(body.clone());
                    if body["action"]["revision"] != 3 {
                        return (axum::http::StatusCode::CONFLICT, Json(json!({"error":"cloud_task_queue_changed"})));
                    }
                    (axum::http::StatusCode::OK, Json(json!({"commandId":body["commandId"],"durablyAdmitted":true})))
                }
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
        let mut params = json!({"cloudCommandId":"action-a","chatId":"session-a","id":"queued-a","explicit":true});
        if let Some(revision) = revision {
            params["revision"] = json!(revision);
        }
        let reply = maybe_forward(
            api,
            auth,
            account,
            None,
            "workspace-a".into(),
            methods::STEER_QUEUED_MESSAGE_NOW,
            params,
            17,
        )
        .await
        .expect("a stale or missing revision is never the user's error")
        .unwrap();
        let zuse_rpc::RpcReply::Stream(mut stream) = reply else {
            panic!("forward reply must preserve RPC envelope")
        };
        let frame = stream.next().await.unwrap();
        server.abort();
        let posted = posted.lock().unwrap().clone();
        (frame["ok"].clone(), posted)
    }

    // No revision held: the current one is read first, one admission.
    let (reply, posted) = send(None, true).await;
    assert_eq!(reply["sent"], true, "{reply}");
    assert_eq!(posted.len(), 1);
    assert_eq!(posted[0]["action"]["revision"], 3);

    // A stale revision: refused once, then sent at the current revision
    // under a derived id (a replay of the same click stays idempotent).
    let (reply, posted) = send(Some(2), true).await;
    assert_eq!(reply["sent"], true, "{reply}");
    assert_eq!(posted.len(), 2);
    assert_eq!(posted[1]["action"]["revision"], 3);
    assert_ne!(posted[1]["commandId"], posted[0]["commandId"]);
    assert_eq!(
        posted[1]["commandId"],
        json!(refreshed_command_id("action-a"))
    );

    // The row already left the queue: "not sent", never an error.
    let (reply, posted) = send(None, false).await;
    assert_eq!(reply["sent"], false, "{reply}");
    assert!(posted.is_empty());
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
