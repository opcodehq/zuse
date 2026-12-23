//! The relayed route against a server that speaks HTTP.
use super::*;
use axum::{
    Json, Router,
    http::StatusCode,
    routing::{get, post},
};
use std::sync::Mutex;
use zuse_protocol::{HarnessId, SandboxLevel, submit::Conversation};

type Posts = Arc<Mutex<Vec<Value>>>;
/// A server with one computer. `version` is its message record version, and
/// `answer` what it says to the nth command.
async fn server(
    version: Option<u32>,
    answer: impl Fn(usize, &Value) -> (StatusCode, Value) + Clone + Send + Sync + 'static,
) -> (Relayed, Conversation, Posts, tempfile::TempDir) {
    let lost = json!({"commandAdmissions":[
        {"commandId":"lost","messageId":"old","text":"earlier","executionState":"outcome-unknown",
         "runSelection":{"harness":"codex","model":"m","reasoning":null,"modelOptions":{},"sandbox":"workspace-write"}}]});
    server_with(version, move |_| lost.clone(), answer).await
}
/// `history` is what the conversation's history says after that many commands.
async fn server_with(
    version: Option<u32>,
    history: impl Fn(usize) -> Value + Clone + Send + Sync + 'static,
    answer: impl Fn(usize, &Value) -> (StatusCode, Value) + Clone + Send + Sync + 'static,
) -> (Relayed, Conversation, Posts, tempfile::TempDir) {
    let posts = Posts::default();
    let seen = posts.clone();
    let mut metadata =
        json!({"commandDeliveryMode":"server-admitted-v2","commandAdmissionVersion":2});
    if let Some(version) = version {
        metadata["messageRecordVersion"] = json!(version);
    }
    let app = Router::new()
        .route(
            "/v1/cloud/workspaces/w",
            get(move || async move { Json(metadata) }),
        )
        .route(
            "/v1/cloud/workspaces/w/sessions/c1/task-history",
            get({
                let posts = posts.clone();
                move || async move {
                    let commands = posts.lock().unwrap().len();
                    Json(history(commands))
                }
            }),
        )
        .route(
            "/v1/cloud/workspaces/w/task-commands",
            post(move |Json(body): Json<Value>| {
                let (seen, answer) = (seen.clone(), answer.clone());
                async move {
                    let n = {
                        let mut seen = seen.lock().unwrap();
                        seen.push(body.clone());
                        seen.len() - 1
                    };
                    let (status, mut reply) = answer(n, &body);
                    if status.is_success() {
                        reply["durablyAdmitted"] = json!(true);
                        reply["commandId"] = body["commandId"].clone();
                    }
                    (status, Json(reply))
                }
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let root = tempfile::tempdir().unwrap();
    let mut config = crate::auth::AuthConfig::new(&origin, root.path());
    config.workos_client_id = None;
    let auth = CloudIdentity::workspace(crate::auth::Auth::new(config));
    let conversation = Conversation {
        chat_id: "c1".into(),
        cloud: Some(CloudPlace {
            account_id: auth.user_id().unwrap(),
            organization_id: auth.state().org_id().map(str::to_owned),
            workspace_id: "w".into(),
        }),
    };
    let route = Relayed::new(Some(Arc::new(CloudApi::new(&origin).unwrap())), auth);
    (route, conversation, posts, root)
}
fn message(conversation: Conversation, intent: Intent) -> Submission {
    Submission {
        id: "m1".into(),
        conversation,
        text: "hi".into(),
        files: vec![],
        settings: Some(Settings {
            harness: Some(HarnessId::Codex),
            model: Some("m".into()),
            reasoning: None,
            model_options: Default::default(),
            sandbox: SandboxLevel::WorkspaceWrite,
            plan: false,
            payer: None,
        }),
        intent,
        place: Default::default(),
    }
}
fn ok(_: usize, _: &Value) -> (StatusCode, Value) {
    (StatusCode::OK, json!({}))
}

#[tokio::test]
async fn a_server_with_records_gets_one_shape_and_an_older_one_its_own() {
    for (version, kind) in [(Some(1), "queue"), (None, "submit")] {
        let (route, conversation, posts, _root) = server(version, ok).await;
        route
            .submit(&message(conversation, Intent::Run))
            .await
            .unwrap();
        let posts = posts.lock().unwrap();
        assert_eq!(posts.len(), 1);
        assert_eq!(posts[0]["action"]["type"], kind);
        assert_eq!(posts[0]["commandId"], "m1");
        assert_eq!(posts[0]["wake"], "explicit-resume");
    }
}

#[tokio::test]
async fn a_queued_message_wakes_the_computer_on_both() {
    for version in [Some(1), None] {
        let (route, conversation, posts, _root) = server(version, ok).await;
        let state = route
            .submit(&message(conversation, Intent::Queue))
            .await
            .unwrap();
        assert!(matches!(state, OutgoingState::Accepted { queue_id: Some(id), .. } if id == "m1"));
        let posts = posts.lock().unwrap();
        assert_eq!(posts[0]["wake"], "explicit-resume");
        assert_eq!(posts[0]["action"]["holdForTurnEnd"], true);
        assert_eq!(posts[0]["action"]["input"]["runSelection"]["model"], "m");
    }
}

#[tokio::test]
async fn an_older_servers_review_gate_never_reaches_anyone() {
    let (route, conversation, posts, _root) = server(None, |n, body| {
        if n < 2 && body["action"]["type"] == "submit" {
            let code = "cloud_task_unknown_outcome_review_required";
            (StatusCode::CONFLICT, json!({"error":code}))
        } else {
            (StatusCode::OK, json!({"reviewed":true}))
        }
    })
    .await;
    route
        .submit(&message(conversation, Intent::Run))
        .await
        .unwrap();
    let posts = posts.lock().unwrap();
    let last = posts.last().unwrap();
    assert_eq!(last["commandId"], "m1");
    assert!(posts.iter().any(|post| {
        post["action"]["type"] == "review-unknown"
            && post["action"]["interruptedCommandId"] == "lost"
    }));
}

#[tokio::test]
async fn a_steer_an_older_server_refuses_waits_for_the_turn() {
    let (route, conversation, posts, _root) = server(None, |_, body| {
        if body["action"]["type"] == "submit" {
            let code = "cloud_task_steer_turn_required";
            (StatusCode::CONFLICT, json!({"error":code}))
        } else {
            (StatusCode::OK, json!({}))
        }
    })
    .await;
    let state = route
        .submit(&message(conversation, Intent::JoinTurn))
        .await
        .unwrap();
    assert!(matches!(state, OutgoingState::Accepted { queue_id: Some(id), .. } if id == "m1"));
    let posts = posts.lock().unwrap();
    assert_eq!(posts[0]["wake"], "preserve-sleep");
    assert_eq!(posts.last().unwrap()["action"]["messageId"], "m1");
}

#[tokio::test]
async fn only_an_answer_about_the_message_is_a_refusal() {
    for (status, code, refused) in [
        (StatusCode::SERVICE_UNAVAILABLE, "", false),
        (StatusCode::TOO_MANY_REQUESTS, "", false),
        (
            StatusCode::CONFLICT,
            "cloud_task_session_not_registered",
            false,
        ),
        (StatusCode::BAD_REQUEST, "cloud_task_message_invalid", true),
        (
            StatusCode::PAYMENT_REQUIRED,
            "workspace_plan_required",
            true,
        ),
    ] {
        let (route, conversation, _, _root) =
            server(Some(1), move |_, _| (status, json!({"error":code}))).await;
        let error = route
            .submit(&message(conversation, Intent::Run))
            .await
            .unwrap_err();
        assert_eq!(
            matches!(error, RouteError::Refused(_)),
            refused,
            "{code} {error:?}"
        );
    }
}

#[tokio::test]
async fn a_message_waits_while_another_account_is_open() {
    let (route, mut conversation, posts, _root) = server(Some(1), ok).await;
    conversation.cloud.as_mut().unwrap().account_id = "someone else".into();
    let error = route
        .submit(&message(conversation, Intent::Run))
        .await
        .unwrap_err();
    assert!(matches!(error, RouteError::NotYet(_)));
    assert!(posts.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_lost_message_is_sent_again_with_its_own_settings() {
    let (route, conversation, _, _root) = server(None, ok).await;
    let again = route
        .again(&Act {
            conversation,
            message_id: "old".into(),
            verb: Verb::Retry,
        })
        .await
        .unwrap();
    let Again::New(again) = again else {
        panic!("this server can't retry a message itself")
    };
    assert_ne!(again.id, "old");
    assert_eq!(again.text, "earlier");
    assert_eq!(again.settings.unwrap().model.as_deref(), Some("m"));
}

#[tokio::test]
async fn an_answer_wakes_the_computer_and_goes_again_under_its_id_until_taken() {
    let (route, conversation, posts, _root) = server(Some(1), |n, _| {
        if n < 2 {
            let code = "cloud_task_session_not_registered";
            (StatusCode::CONFLICT, json!({"error":code}))
        } else {
            (StatusCode::OK, json!({}))
        }
    })
    .await;
    let answer = |command| Act {
        conversation: conversation.clone(),
        message_id: "answer".into(),
        verb: Verb::Control { command },
    };
    let command = SessionCommandPayload::RespondInput {
        request_id: "q".into(),
        answers: vec![],
    };
    route.act(&answer(command)).await.unwrap();
    route
        .act(&answer(SessionCommandPayload::Interrupt {}))
        .await
        .unwrap();
    let posts = posts.lock().unwrap();
    assert!(posts.iter().all(|post| post["commandId"] == "answer"));
    assert_eq!(posts[0]["wake"], "explicit-resume");
    assert_eq!(posts[0]["action"]["payload"]["requestId"], "q");
    assert_eq!(posts.last().unwrap()["wake"], "preserve-sleep");
}

fn records(state: &str, can_retry: bool, attempt: u32) -> Value {
    json!({"messageRecordVersion":1,"messages":[{"messageId":"old","sessionId":"c1",
        "state":state,"attempt":attempt,"revision":attempt,"acceptedAt":1,
        "canRetry":can_retry,"input":{"text":"earlier"}}],
        "commandAdmissions":[{"commandId":"old","messageId":"old","text":"earlier"}]})
}
fn retry(conversation: &Conversation) -> Act {
    Act {
        conversation: conversation.clone(),
        message_id: "old".into(),
        verb: Verb::Retry,
    }
}

/// Someone else retried it, or this Retry landed and its reply was lost: it
/// already runs again. A copy would run it twice.
#[tokio::test]
async fn retry_never_makes_a_second_message() {
    let (route, conversation, posts, _root) =
        server_with(Some(1), |_| records("started", false, 2), ok).await;
    let again = route.again(&retry(&conversation)).await.unwrap();
    assert!(matches!(again, Again::Same), "{again:?}");
    assert!(posts.lock().unwrap().is_empty());

    // Retried by someone between the read and this request.
    let (route, conversation, _, _root) = server_with(
        Some(1),
        |commands| records(["failed", "started"][commands.min(1)], commands == 0, 1),
        |_, _| {
            let code = "cloud_task_message_not_retryable";
            (StatusCode::CONFLICT, json!({ "error": code }))
        },
    )
    .await;
    let again = route.again(&retry(&conversation)).await.unwrap();
    assert!(matches!(again, Again::Same), "{again:?}");

    // One the server won't run again says so.
    let (route, conversation, _, _root) =
        server_with(Some(1), |_| records("failed", false, 1), ok).await;
    let refused = route.again(&retry(&conversation)).await;
    assert!(
        matches!(refused, Err(RouteError::Refused(_))),
        "{refused:?}"
    );
}

/// A server without records can't retry a message itself. Every window that
/// asks for the copy gets the same one, so the server takes it once.
#[tokio::test]
async fn an_older_server_gets_one_copy_however_often_it_is_retried() {
    let mut ids = Vec::new();
    for _ in 0..2 {
        let (route, conversation, _, _root) = server(None, ok).await;
        let Again::New(copy) = route.again(&retry(&conversation)).await.unwrap() else {
            panic!("this server can't retry a message itself")
        };
        ids.push(copy.id);
    }
    assert_eq!(ids[0], ids[1]);
}

/// The server was replaced by one that takes the message in another shape
/// between two attempts. The id is this message's alone, so a conflict on it
/// means the first attempt landed.
#[tokio::test]
async fn an_id_the_server_already_has_is_a_message_it_took() {
    for code in [
        "cloud_task_command_idempotency_conflict",
        "cloud_task_queue_identity_conflict",
    ] {
        for version in [Some(1), None] {
            let (route, conversation, _, _root) = server(version, move |_, _| {
                (StatusCode::CONFLICT, json!({ "error": code }))
            })
            .await;
            let taken = route.submit(&message(conversation, Intent::Queue)).await;
            assert!(
                matches!(&taken, Ok(OutgoingState::Accepted { queue_id: Some(id), .. }) if id == "m1"),
                "{code} {version:?} {taken:?}"
            );
        }
    }
}

/// Waiting for a conversation to be registered uses up the message's time:
/// without an end it would hold up everything sent after it.
#[tokio::test]
async fn an_unregistered_conversation_does_not_wait_forever() {
    let (route, conversation, _, _root) = server(Some(1), |_, _| {
        let code = "cloud_task_session_not_registered";
        (StatusCode::CONFLICT, json!({ "error": code }))
    })
    .await;
    let answer = route.submit(&message(conversation, Intent::Run)).await;
    assert!(matches!(answer, Err(RouteError::NoAnswer(_))), "{answer:?}");
}
