use super::*;

type Requests = tokio::sync::mpsc::Receiver<String>;
type Replies = tokio::sync::mpsc::Sender<String>;

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

/// A composer bound to cloud chat `session` of computer `task`.
fn cloud_composer(
    cx: &mut gpui::TestAppContext,
    cloud: bool,
) -> (Entity<Composer>, Entity<AppState>, Requests, Replies) {
    cx.update(|cx| cx.set_global(Theme::dark()));
    let (send, receive) = tokio::sync::mpsc::channel(64);
    let (replies_tx, replies) = tokio::sync::mpsc::channel(64);
    let controller =
        crate::state::EngineHandle::from_test_client(zuse_rpc::RpcClient::new(send, replies));
    let state = cx.new(|_| {
        let mut state = crate::state::AppState::new();
        state.apply_cloud_account(json!({"user":{"id":"owner"},"orgId":null}));
        state.selected_chat = Some("session".into());
        state
    });
    let composer = cx.new(|cx| Composer::new(state.clone(), cx));
    composer.update(cx, |c, cx| {
        if cloud {
            let target = crate::state::CloudTarget {
                controller: controller.into(),
                subject: "owner".into(),
                organization: None,
                workspace: "task".into(),
                initial_session: "session".into(),
            };
            c.set_cloud_task(
                target,
                json!({"agent":"codex","model":"gpt-6.1-sol","runtimeMode":"full-access"}),
                cx,
            );
        }
        c.sync_computers(cx);
    });
    (composer, state, receive, replies_tx)
}

fn settle(cx: &mut gpui::TestAppContext, runtime: &tokio::runtime::Runtime) {
    for _ in 0..8 {
        cx.run_until_parked();
        runtime.block_on(async { tokio::task::yield_now().await });
    }
    cx.run_until_parked();
}

fn next(requests: &mut Requests) -> Option<Value> {
    requests
        .try_recv()
        .ok()
        .map(|line| serde_json::from_str(line.trim()).expect("request frame"))
}

/// Answer requests until none are left; returns what was asked.
fn serve(
    cx: &mut gpui::TestAppContext,
    runtime: &tokio::runtime::Runtime,
    requests: &mut Requests,
    replies: &Replies,
    answer: impl Fn(&str, &Value) -> Result<Value, &'static str>,
) -> Vec<Value> {
    let mut seen = Vec::new();
    loop {
        settle(cx, runtime);
        let Some(request) = next(requests) else {
            return seen;
        };
        let method = request["method"].as_str().unwrap_or_default().to_owned();
        let label = if method == "CloudComputerControl" {
            request["params"]["action"]
                .as_str()
                .unwrap_or_default()
                .to_owned()
        } else {
            method.clone()
        };
        let frame = match answer(&label, &request["params"]) {
            Ok(value) => json!({"id":request["id"],"ok":value}),
            Err(error) => json!({"id":request["id"],"err":error}),
        };
        runtime
            .block_on(replies.send(format!("{frame}\n")))
            .unwrap();
        seen.push(request);
    }
}

fn account(label: &str, _: &Value) -> Result<Value, &'static str> {
    Ok(match label {
        "ComputerBridgeStatus" => {
            json!({"state":"online","deviceId":"mac","name":"Alex's Mac","error":null,"running":0})
        }
        "list" => json!([
            {"deviceId":"box","name":"Build box","platform":"linux","connected":false,"alwaysAllowed":false},
            {"deviceId":"mac","name":"Zed's Mac","platform":"macos","connected":true,"alwaysAllowed":false},
            {"deviceId":"other-mac","name":"Alex's Mac","platform":"macos","connected":true,"alwaysAllowed":false}
        ]),
        "primary" => json!({"deviceId":"mac"}),
        "pending" => json!([
            {"id":"r1","deviceId":"mac","computerName":"Zed's Mac","osUser":"alex","shell":"/bin/sh",
             "cwd":"/Users/alex","command":"cargo test","timeoutMs":600000,"createdAt":1},
            {"id":"r2","deviceId":"box","role":"secondary","computerName":"Build box","osUser":"alex","shell":"/bin/sh",
             "cwd":"/Users/alex","command":"ls","timeoutMs":600000,"createdAt":2}
        ]),
        "results" => json!([
            {"id":"run","deviceId":"mac","computer":"Zed's Mac","command":"make","cwd":"/","timeoutMs":600000,
             "createdAt":0,"state":"running","result":{"status":"Running","output":"a\nb"}}
        ]),
        _ => Value::Null,
    })
}

#[gpui::test]
fn approval_choices_send_their_decision_and_show_the_next_request(cx: &mut gpui::TestAppContext) {
    let runtime = runtime();
    let _entered = runtime.enter();
    let (composer, _, mut requests, replies) = cloud_composer(cx, true);
    serve(cx, &runtime, &mut requests, &replies, account);
    composer.update(cx, |c, cx| {
        assert_eq!(
            c.computer_request_waiting().map(|p| p.id.as_str()),
            Some("r1")
        );
        c.decide_computer_request("r1", "session", cx);
        let waiting: Vec<_> = c
            .computers
            .pending
            .iter()
            .filter(|p| !c.computers.decided.contains(&p.id))
            .map(|p| p.id.clone())
            .collect();
        assert_eq!(waiting, vec!["r2".to_owned()], "the next request at once");
    });
    let asked = serve(cx, &runtime, &mut requests, &replies, account);
    let decide = asked
        .iter()
        .find(|r| r["params"]["action"] == "decide")
        .expect("decision sent");
    assert_eq!(decide["params"]["requestId"], "r1");
    assert_eq!(decide["params"]["decision"], "session");
}

#[gpui::test]
fn composer_stop_cancels_running_and_approved_computer_commands_without_a_tray(
    cx: &mut gpui::TestAppContext,
) {
    let runtime = runtime();
    let _entered = runtime.enter();
    let (composer, _, mut requests, replies) = cloud_composer(cx, true);
    serve(cx, &runtime, &mut requests, &replies, |label, params| {
        if label == "pending" {
            Ok(json!([]))
        } else {
            account(label, params)
        }
    });
    composer.update(cx, |c, cx| {
        c.computers.runs.extend([
            Run {
                id: "accepted".into(),
                state: "approved".into(),
                device_id: String::new(),
            },
            Run {
                id: "finished".into(),
                state: "finished".into(),
                device_id: String::new(),
            },
            Run {
                id: "unknown".into(),
                state: "unknown".into(),
                device_id: String::new(),
            },
        ]);
        assert!(!c.run_live(cx), "the commands can outlive the agent");
        assert_eq!(c.button_mode(cx), SendButtonMode::Stop);
        c.input
            .update(cx, |input, cx| input.set_text("Follow-up", cx));
        assert_eq!(
            c.button_mode(cx),
            SendButtonMode::Send,
            "an idle agent still accepts a new prompt"
        );
        c.input.update(cx, |input, cx| input.set_text("", cx));
        c.interrupt_selected(cx);
        c.interrupt_selected(cx);
    });
    let asked = serve(cx, &runtime, &mut requests, &replies, account);
    let cancels: Vec<_> = asked
        .iter()
        .filter(|r| r["params"]["action"] == "cancel")
        .collect();
    assert_eq!(cancels.len(), 2, "each active request is cancelled once");
    for request in cancels {
        assert_eq!(request["params"]["chatId"], "session");
        assert_eq!(request["params"]["workspaceId"], "task");
        assert!(matches!(
            request["params"]["requestId"].as_str(),
            Some("run" | "accepted")
        ));
    }
    composer.update(cx, |c, cx| {
        c.computers.runs.clear();
        assert_eq!(c.button_mode(cx), SendButtonMode::Send);
    });
}

#[gpui::test]
fn replies_for_a_previous_chat_are_ignored(cx: &mut gpui::TestAppContext) {
    let runtime = runtime();
    let _entered = runtime.enter();
    let (composer, state, mut requests, replies) = cloud_composer(cx, true);
    settle(cx, &runtime);
    // The first read is in flight when the owner switches chats.
    let first = next(&mut requests).expect("first read");
    state.update(cx, |s, _| s.selected_chat = Some("elsewhere".into()));
    composer.update(cx, |c, cx| c.sync_computers(cx));
    runtime
        .block_on(replies.send(format!(
            "{}\n",
            json!({"id":first["id"],"ok":account("list",&Value::Null).unwrap()})
        )))
        .unwrap();
    // Answer the old chat's remaining reads too; none may land.
    let asked = serve(cx, &runtime, &mut requests, &replies, |label, params| {
        if params["chatId"] == "session" {
            account(label, params)
        } else {
            Ok(json!([]))
        }
    });
    assert!(asked.iter().any(|r| r["params"]["chatId"] == "elsewhere"));
    composer.read_with(cx, |c, _| {
        assert!(c.computers.computers.is_empty());
        assert!(c.computers.pending.is_empty());
        assert!(c.computers.runs.is_empty());
    });
}

#[gpui::test]
fn an_admitted_send_claims_its_computer_after_and_a_rejected_one_never_does(
    cx: &mut gpui::TestAppContext,
) {
    let runtime = runtime();
    let _entered = runtime.enter();
    let (composer, _, mut requests, replies) = cloud_composer(cx, true);
    serve(cx, &runtime, &mut requests, &replies, account);
    composer.update(cx, |c, cx| {
        assert!(c.send_cloud_task("Fix the build".into(), false, cx));
    });
    let asked = serve(
        cx,
        &runtime,
        &mut requests,
        &replies,
        |label, params| match label {
            "ClaimComputerPrimary" => Err("this computer's connector is off"),
            methods::OUTBOX_SEND => Ok(crate::composer::cloud::test_chat::taken(params)),
            _ => account(label, params),
        },
    );
    let order: Vec<&str> = asked
        .iter()
        .filter_map(|r| r["method"].as_str())
        .filter(|m| matches!(*m, "ClaimComputerPrimary" | methods::OUTBOX_SEND))
        .collect();
    assert_eq!(order, vec![methods::OUTBOX_SEND, "ClaimComputerPrimary"]);
    let command = asked
        .iter()
        .find(|r| r["method"] == methods::OUTBOX_SEND)
        .unwrap();
    let claim = asked
        .iter()
        .find(|r| r["method"] == "ClaimComputerPrimary")
        .unwrap();
    assert_eq!(claim["params"]["workspaceId"], "task");
    assert_eq!(claim["params"]["chatId"], "session");
    assert_eq!(
        claim["params"]["commandId"],
        command["params"]["submit"]["messageId"]
    );
    composer.read_with(cx, |c, _| {
        assert!(
            c.failure.is_none(),
            "the refused claim left the send admitted"
        )
    });

    // A send the server refuses never moves the default computer.
    let (rejected, _, mut requests, replies) = cloud_composer(cx, true);
    serve(cx, &runtime, &mut requests, &replies, account);
    rejected.update(cx, |c, cx| {
        assert!(c.send_cloud_task("Fix the build".into(), false, cx));
    });
    let asked = serve(
        cx,
        &runtime,
        &mut requests,
        &replies,
        |label, params| match label {
            methods::OUTBOX_SEND => Err("cloud_task_rejected"),
            _ => account(label, params),
        },
    );
    assert!(asked.iter().any(|r| r["method"] == methods::OUTBOX_SEND));
    assert!(!asked.iter().any(|r| r["method"] == "ClaimComputerPrimary"));
}

#[test]
fn only_this_accounts_hints_for_this_computer_refetch() {
    let frame = |account: &str, org: Value, data: Value| json!({"accountId":account,"organizationId":org,"data":data});
    let hint = json!({"type":"events","events":[{"kind":"computer-request","workspaceId":"task","resourceId":"chat"}]});
    assert!(requests_changed(
        &frame("owner", Value::Null, hint.clone()),
        "owner",
        None,
        "task"
    ));
    assert!(!requests_changed(
        &frame("owner", Value::Null, hint.clone()),
        "owner",
        None,
        "other"
    ));
    assert!(!requests_changed(
        &frame("someone", Value::Null, hint.clone()),
        "owner",
        None,
        "task"
    ));
    assert!(!requests_changed(
        &frame("owner", json!("org"), hint.clone()),
        "owner",
        None,
        "task"
    ));
    // A workspace chat takes its workspace's feed, and only that one.
    assert!(requests_changed(
        &frame("owner", json!("org"), hint.clone()),
        "owner",
        Some("org"),
        "task"
    ));
    assert!(!requests_changed(
        &frame("owner", Value::Null, hint.clone()),
        "owner",
        Some("org"),
        "task"
    ));
    assert!(!requests_changed(
        &frame("owner", json!("other-org"), hint),
        "owner",
        Some("org"),
        "task"
    ));
    let other = json!({"type":"events","events":[{"kind":"billing","workspaceId":"task"}]});
    assert!(!requests_changed(
        &frame("owner", Value::Null, other),
        "owner",
        None,
        "task"
    ));
    // Hints may have been missed: read again.
    for kind in ["connected", "reset"] {
        assert!(requests_changed(
            &frame("owner", Value::Null, json!({"type":kind})),
            "owner",
            None,
            "task"
        ));
    }
}

/// A cloud chat whose connection dropped shows one row, the conversation's
/// "Can't reach the computer" strip with Reconnect, not also an offline row
/// in its composer tray. Another computer's chat keeps its offline row.
#[gpui::test]
fn a_cloud_chat_leaves_its_dropped_connection_to_the_cloud_strip(cx: &mut gpui::TestAppContext) {
    let runtime = runtime();
    let _entered = runtime.enter();
    for (cloud, offline_row) in [(true, false), (false, true)] {
        let (composer, state, _requests, _replies) = cloud_composer(cx, cloud);
        state.update(cx, |s, _| {
            s.remote_reconnecting = true;
            s.connection = crate::state::ConnectionStatus::Failed("Reconnecting…".into());
        });
        composer.update(cx, |c, cx| {
            assert!(state.read(cx).computer_offline());
            assert_eq!(
                c.connection_row(cx).is_some(),
                offline_row,
                "cloud: {cloud}"
            );
        });
    }
}

/// A cloud Intern's computer still coming up reads like a local Intern
/// starting: no offline row under its composer, and a message sent
/// meanwhile is in the chat and on its way, never "… is
/// offline" with Retry (prod 0.28.2/0.28.3, 2026-12-18). Once it has been
/// up it is no longer starting, and losing it still shows no row (ZAP-27).
/// (ZAP-26)
#[gpui::test]
fn a_starting_cloud_computer_shows_no_offline_row_until_it_was_up(cx: &mut gpui::TestAppContext) {
    let runtime = runtime();
    let _entered = runtime.enter();
    let (composer, state, _requests, _replies) = cloud_composer(cx, false);
    let (send, _receive) = tokio::sync::mpsc::channel(1);
    let (_reply, replies) = tokio::sync::mpsc::channel(1);
    let controller =
        crate::state::EngineHandle::from_test_client(zuse_rpc::RpcClient::new(send, replies));
    state.update(cx, |s, _| {
        s.computer_label = Some("GTM".into());
        s.open_test_cloud_computer(crate::state::CloudTarget {
            controller: controller.into(),
            subject: "owner".into(),
            organization: None,
            workspace: "gtm-computer".into(),
            initial_session: "session".into(),
        });
    });
    // A local Intern starting: connected, nothing under its composer.
    let (local, _, _, _) = cloud_composer(cx, false);
    let local_row = local.read_with(cx, |c, cx| c.connection_row(cx).is_some());
    assert!(!local_row);

    // Its first connection opening, then failing while the computer starts.
    composer.update(cx, |c, cx| {
        assert!(state.read(cx).computer_starting());
        assert_eq!(c.connection_row(cx).is_some(), local_row, "same as local");
    });
    state.update(cx, |s, _| {
        s.test_connection_failed_on_network("Computer identity timed out");
    });
    composer.update(cx, |c, cx| {
        assert!(
            state.read(cx).computer_offline(),
            "nothing live: held, cached"
        );
        assert_eq!(
            c.connection_row(cx).is_some(),
            local_row,
            "never offline while starting"
        );
        // A message sent now is in the chat at once (ZAP-27).
        c.input.update(cx, |input, cx| {
            input.set_text("Find our first ten leads", cx)
        });
        c.submit_for_test(cx);
        assert_eq!(c.visible_failure(), None);
        assert_eq!(state.read(cx).pending_echoes().len(), 1);
        assert_eq!(c.input.read(cx).text(), "", "sent, as a local chat's is");
    });

    // It was up, then lost: no longer "starting", but a cloud computer
    // reconnecting still says nothing about itself (ZAP-27, owner
    // 2026-12-19); the message stays on its way.
    state.update(cx, |s, _| s.test_cloud_computer_was_up());
    composer.update(cx, |c, cx| {
        assert!(!state.read(cx).computer_starting());
        assert!(state.read(cx).cloud_computer_coming_up());
        assert!(c.connection_row(cx).is_none(), "no computer row");
        assert_eq!(state.read(cx).pending_echoes().len(), 1);
    });
}

/// Prod 0.28.5 (2026-12-19): a cloud Intern on a sleeping computer showed
/// "Couldn't connect: Cloud workspace is paused. Connect to resume." with
/// Retry, and a message sent to it was held as a draft ("Sends when this
/// computer is back"). Like a local chat now: no row about the computer
/// (asleep or waking); the message shows in the chat at once with the
/// working line (Sending, the Intern loader), never Queued or Not delivered
/// while the computer comes up, and it goes to the server under the same
/// id at once, which wakes the computer for it. A failed wake is the message's failure (Not delivered).
/// (ZAP-27)
#[gpui::test]
fn a_message_to_a_sleeping_cloud_intern_shows_and_goes_to_the_server_at_once(
    cx: &mut gpui::TestAppContext,
) {
    use crate::turn_activity::{Line, TurnActivity};
    let runtime = runtime();
    let _entered = runtime.enter();
    let (composer, state, _requests, _replies) = cloud_composer(cx, false);
    let (send, _receive) = tokio::sync::mpsc::channel(1);
    let (_reply, replies) = tokio::sync::mpsc::channel(1);
    let controller =
        crate::state::EngineHandle::from_test_client(zuse_rpc::RpcClient::new(send, replies));
    state.update(cx, |s, _| {
        s.computer_label = Some("seo agent".into());
        s.open_test_cloud_computer(crate::state::CloudTarget {
            controller: controller.into(),
            subject: "owner".into(),
            organization: None,
            workspace: "seo-computer".into(),
            initial_session: "session".into(),
        });
        s.test_cloud_computer_was_up();
        s.connection = crate::state::ConnectionStatus::Failed(
            zuse_engine::cloud::environment::PAUSED_MESSAGE.into(),
        );
    });
    composer.update(cx, |c, cx| {
        let s = state.read(cx);
        assert!(s.computer_asleep());
        assert!(s.cloud_computer_coming_up());
        assert!(
            c.connection_row(cx).is_none(),
            "no Couldn't connect, no Sleeping"
        );
    });

    // Starting (as once its wake runs): still no row, and a message sent
    // now is in the chat with the working line.
    let (server_send, mut server_requests) = tokio::sync::mpsc::channel(16);
    let (_server_reply, server_replies) = tokio::sync::mpsc::channel(16);
    state.update(cx, |s, _| {
        s.open_test_cloud_computer(crate::state::CloudTarget {
            controller: crate::state::Controller::from_test_client(zuse_rpc::RpcClient::new(
                server_send,
                server_replies,
            )),
            subject: "owner".into(),
            organization: None,
            workspace: "seo-computer".into(),
            initial_session: "session".into(),
        });
    });
    composer.update(cx, |c, cx| {
        assert_eq!(c.current_key, "session");
        assert!(c.connection_row(cx).is_none());
        c.input.update(cx, |input, cx| input.set_text("yoo", cx));
        c.submit_for_test(cx);
        assert_eq!(c.visible_failure(), None);
        assert!(c.pending_held_send(cx).is_none(), "never held as a draft");
        assert_eq!(c.input.read(cx).text(), "");
    });
    settle(cx, &runtime);
    let sent = submitted(&mut server_requests);
    assert_eq!(sent.len(), 1, "sent without waiting for the computer");
    assert_eq!(sent[0]["submit"]["content"]["text"], "yoo");
    assert_eq!(sent[0]["submit"]["intent"], "run");
    assert_eq!(sent[0]["conversation"]["sessionId"], "session");
    assert_eq!(sent[0]["conversation"]["workspaceId"], "seo-computer");
    let message = sent[0]["submit"]["messageId"].as_str().unwrap().to_owned();
    state.read_with(cx, |s, _| {
        assert!(
            s.pending_echoes().iter().any(|echo| echo.id == message),
            "the message is in the chat"
        );
        // Past the usual grace window, still on its way while the computer
        // comes up: never Queued, never Not delivered.
        let later = chrono::Utc::now() + chrono::Duration::minutes(4);
        let line = TurnActivity::local(s, "session", later).line;
        assert!(matches!(line, Line::Sending { .. }), "{line:?}");
        assert!(!s.send_undelivered("session", later));
        assert!(c_line_is_not_a_computer_row(&line));
        // A wake that hangs is bounded: then Not delivered, with Retry.
        let hung = chrono::Utc::now()
            + chrono::Duration::milliseconds(crate::state::COMING_UP_GRACE_MS + 1_000);
        assert!(s.send_undelivered("session", hung));
        assert!(matches!(
            TurnActivity::local(s, "session", hung).line,
            Line::NotDelivered { reason: Some(_) }
        ));
    });

    // Its wake failed: the message says it was not delivered.
    state.update(cx, |s, _| {
        s.test_cloud_wake_failed(Some("The computer didn't wake."))
    });
    state.read_with(cx, |s, _| {
        assert!(s.send_undelivered("session", chrono::Utc::now()));
        assert!(matches!(
            TurnActivity::local(s, "session", chrono::Utc::now()).line,
            Line::NotDelivered { reason: Some(_) }
        ));
    });
    composer.read_with(cx, |c, cx| {
        assert!(
            c.connection_row(cx).is_none(),
            "the message's failure, not a row"
        );
    });
}

/// Prod 2026-12-21 (Intern "Wiz 2.0"): the computer went to sleep, the
/// owner asked "can you post images to slack?" (the same words as an
/// earlier, answered message), and the message read "Not delivered" after
/// the computer came back about two minutes later; it never ran. The grace
/// clock had started at Send, so the wake used it up, and the waiting
/// message's own working line made the chat read busy, so it went to the
/// queue, held for a turn that never came. Now: time spent coming up never
/// counts, the grace starts again when the computer is back, and the
/// message goes to the server at once, once, under its own id, as a run.
#[gpui::test]
fn a_message_through_a_long_wake_goes_once_and_never_reads_not_delivered(
    cx: &mut gpui::TestAppContext,
) {
    use crate::turn_activity::{Line, TurnActivity};
    let runtime = runtime();
    let _entered = runtime.enter();
    let (composer, state, _requests, _replies) = cloud_composer(cx, false);
    cx.update(|cx| gpui_tokio::init_from_handle(cx, runtime.handle().clone()));
    // The wake asks a controller that never answers: the computer stays
    // asleep, then waking, for as long as the test needs.
    let (wake_send, mut wake_requests) = tokio::sync::mpsc::channel(16);
    let (_wake_reply, wake_replies) = tokio::sync::mpsc::channel(16);
    let controller = crate::state::EngineHandle::from_test_client(zuse_rpc::RpcClient::new(
        wake_send,
        wake_replies,
    ));
    let asked = "can you post images to slack?";
    state.update(cx, |s, _| {
        s.computer_label = Some("Wiz 2.0".into());
        s.local_device_id = Some("wiz".into());
        s.chats = vec![
            serde_json::from_value(json!({
                "id": "session", "title": "Wiz 2.0", "deviceId": "wiz",
                "archived": false, "createdAt": chrono::Utc::now(),
                "config": {"harness": "claude-code", "model": "claude-haiku-4-5",
                    "reasoning": null, "modelOptions": {}, "sandbox": "read-only"}
            }))
            .unwrap(),
        ];
        // Asked and answered earlier, in the same words.
        let earlier = s.user_echo("earlier", "t0".into(), asked.into(), 1);
        s.apply_transcript(vec![earlier]);
        s.open_test_cloud_computer(crate::state::CloudTarget {
            controller: controller.into(),
            subject: "owner".into(),
            organization: None,
            workspace: "wiz".into(),
            initial_session: "session".into(),
        });
        s.test_cloud_computer_was_up();
        s.connection = crate::state::ConnectionStatus::Failed(
            zuse_engine::cloud::environment::PAUSED_MESSAGE.into(),
        );
    });
    composer.update(cx, |c, cx| {
        assert!(state.read(cx).computer_asleep());
        c.input.update(cx, |input, cx| input.set_text(asked, cx));
        c.submit_for_test(cx);
        assert_eq!(c.visible_failure(), None);
    });
    settle(cx, &runtime);
    let sent = submitted(&mut wake_requests);
    assert_eq!(sent.len(), 1, "sent while it sleeps");
    assert_eq!(sent[0]["submit"]["content"]["text"], asked);
    assert_eq!(sent[0]["submit"]["intent"], "run", "never held for a turn");
    assert_eq!(sent[0]["submit"]["settings"]["model"], "claude-haiku-4-5");
    let message = sent[0]["submit"]["messageId"].as_str().unwrap().to_owned();
    assert_ne!(message, "earlier");

    // The wake takes longer than the grace: Send was 200 s ago.
    let sent_at = chrono::Utc::now() - chrono::Duration::seconds(200);
    state.update(cx, |s, _| {
        assert!(s.cloud_computer_coming_up());
        s.begin_pending_send("session", &message, sent_at);
    });
    state.read_with(cx, |s, _| {
        let now = chrono::Utc::now();
        assert!(
            !s.send_undelivered("session", now),
            "a wake is never Not delivered"
        );
        assert!(matches!(
            TurnActivity::local(s, "session", now).line,
            Line::Sending { .. }
        ));
    });

    // It is back. 200 s after Send, the message is on its way, with the full
    // grace from the moment the computer came back.
    let (engine_send, mut engine_requests) = tokio::sync::mpsc::channel(64);
    let (_engine_reply, engine_replies) = tokio::sync::mpsc::channel(64);
    let engine = crate::state::EngineHandle::from_test_client(zuse_rpc::RpcClient::new(
        engine_send,
        engine_replies,
    ));
    state.update(cx, |s, cx| {
        s.set_test_engine(engine);
        s.connection = crate::state::ConnectionStatus::Ready;
        s.reset_configuration_transport();
        cx.notify();
    });
    settle(cx, &runtime);
    let back = chrono::Utc::now();
    state.update(cx, |s, _| {
        assert!(!s.cloud_computer_coming_up(), "it is up");
        assert!(
            !s.send_undelivered("session", back),
            "never Failed on return"
        );
        assert!(s.send_pending("session", back));
        assert!(!matches!(
            TurnActivity::local(s, "session", back).line,
            Line::NotDelivered { .. }
        ));
        s.sync_delivery_clocks(back);
        let within = back + chrono::Duration::milliseconds(crate::state::UNDELIVERED_GRACE_MS);
        assert!(!s.send_undelivered("session", within));
        let past = back + chrono::Duration::milliseconds(crate::state::UNDELIVERED_GRACE_MS + 1);
        assert!(
            s.send_undelivered("session", past),
            "the grace runs while it is up"
        );
    });
    state.read_with(cx, |s, _| {
        assert!(
            s.pending_echoes().iter().any(|echo| echo.id == message),
            "the same words as an earlier message still show"
        );
    });

    // Its configuration is read again, then the link drops and comes back:
    // nothing is sent twice.
    state.update(cx, |s, cx| {
        s.confirm_configuration_for_test();
        s.remote_reconnecting = true;
        cx.notify();
    });
    settle(cx, &runtime);
    state.update(cx, |s, cx| {
        s.remote_reconnecting = false;
        cx.notify();
    });
    settle(cx, &runtime);
    assert!(
        submitted(&mut wake_requests).is_empty(),
        "sent exactly once"
    );
    while let Ok(request) = engine_requests.try_recv() {
        assert!(!request.contains(asked), "{request}");
    }
}

/// A composer on chat `session` of a cloud Intern whose computer sleeps,
/// and what its messages ask of this computer's engine (which never
/// answers here).
fn sleeping_intern(
    cx: &mut gpui::TestAppContext,
    runtime: &tokio::runtime::Runtime,
) -> (Entity<Composer>, Entity<AppState>, Requests, Replies) {
    let (composer, state, _requests, _replies) = cloud_composer(cx, false);
    cx.update(|cx| gpui_tokio::init_from_handle(cx, runtime.handle().clone()));
    let (send, requests) = tokio::sync::mpsc::channel(64);
    let (reply, replies) = tokio::sync::mpsc::channel(64);
    let controller =
        crate::state::EngineHandle::from_test_client(zuse_rpc::RpcClient::new(send, replies));
    state.update(cx, |s, _| {
        s.computer_label = Some("seo agent".into());
        s.open_test_cloud_computer(crate::state::CloudTarget {
            controller: controller.into(),
            subject: "owner".into(),
            organization: None,
            workspace: "seo-computer".into(),
            initial_session: "session".into(),
        });
        s.test_cloud_computer_was_up();
        s.connection = crate::state::ConnectionStatus::Failed(
            zuse_engine::cloud::environment::PAUSED_MESSAGE.into(),
        );
        assert!(s.computer_asleep());
    });
    (composer, state, requests, reply)
}

/// Nothing of the composer's says the message waits for its computer.
fn never_held(c: &Composer, cx: &mut Context<Composer>) {
    assert_eq!(c.visible_failure(), None);
    assert!(c.held_send.is_none(), "never held as a draft");
    assert!(c.pending_held_send(cx).is_none());
    let row = c.held_send_row(&Theme::dark(), cx);
    assert!(row.is_none(), "no \"Sends when this computer is back\" row");
}

/// Press Send on the draft `write` wrote, in a sleeping cloud Intern's chat.
/// It is never held; returns the Intern's computer and what was handed to
/// this computer's engine.
fn sent_asleep(
    cx: &mut gpui::TestAppContext,
    write: impl FnOnce(&mut Composer, &mut Context<Composer>),
) -> (Entity<AppState>, Vec<Value>) {
    let runtime = runtime();
    let _entered = runtime.enter();
    let (composer, state, mut requests, _replies) = sleeping_intern(cx, &runtime);
    composer.update(cx, |c, cx| {
        write(c, cx);
        c.submit_for_test(cx);
        never_held(c, cx);
        assert_eq!(c.input.read(cx).text(), "", "sent");
        assert!(c.staged().is_empty(), "its files went with it");
        assert_eq!(c.staged_note_count(cx), 0, "its notes went with it");
    });
    settle(cx, &runtime);
    let sent = submitted(&mut requests);
    assert_eq!(sent.len(), 1, "one hand-over: {sent:?}");
    assert_eq!(sent[0]["submit"]["intent"], "run");
    assert_eq!(sent[0]["conversation"]["workspaceId"], "seo-computer");
    (state, sent)
}

/// ZUSE-317 (owner, 2026-12-23): in an Intern chat on a sleeping cloud
/// computer, a message with an image attached read "Sends when this computer
/// is back" with Cancel, and nothing woke the computer. It is a message like
/// any other: in the chat at once with its picture, handed to this
/// computer's engine once with its file (the engine uploads it; the server
/// wakes the computer), and never held.
#[gpui::test]
fn an_image_sent_to_a_sleeping_cloud_intern_goes_at_once_with_its_file(
    cx: &mut gpui::TestAppContext,
) {
    let (state, sent) = sent_asleep(cx, |c, cx| {
        let image = StagedAttachment::from_file("shot.png", b"not really a picture".to_vec());
        c.adopt_staged_attachments(c.current_key.clone(), vec![image], cx);
        c.input.update(cx, |input, cx| {
            input.set_text("what is in this picture?", cx)
        });
    });
    assert_eq!(
        sent[0]["submit"]["content"]["text"],
        "what is in this picture?"
    );
    let files = sent[0]["files"].as_array().expect("its files");
    assert_eq!(files.len(), 1, "{files:?}");
    assert_eq!(files[0]["name"], "shot.png");
    assert_eq!(
        std::fs::read(files[0]["path"].as_str().unwrap()).unwrap(),
        b"not really a picture"
    );
    let message = sent[0]["submit"]["messageId"].as_str().unwrap().to_owned();
    state.read_with(cx, |s, _| {
        let echo = s.pending_echoes().iter().find(|echo| echo.id == message);
        let shown = format!("{:?}", echo.expect("the message is in the chat").parts);
        assert!(shown.contains("what is in this picture?"), "{shown}");
        assert!(shown.contains("shot.png"), "with its picture: {shown}");
        let line = crate::turn_activity::TurnActivity::local(s, "session", chrono::Utc::now());
        assert!(line.running(), "the working line shows: {line:?}");
    });
}

/// A picture alone, with nothing written, is a message too.
#[gpui::test]
fn a_picture_alone_goes_to_a_sleeping_cloud_intern(cx: &mut gpui::TestAppContext) {
    let (_state, sent) = sent_asleep(cx, |c, cx| {
        let image = StagedAttachment::from_file("second.png", b"another".to_vec());
        c.adopt_staged_attachments(c.current_key.clone(), vec![image], cx);
    });
    assert_eq!(sent[0]["files"][0]["name"], "second.png");
}

/// A note or a review comment staged on the draft goes with the message to
/// a sleeping cloud Intern, folded into what the Intern reads as any send
/// folds it. It is never held either.
#[gpui::test]
fn notes_and_review_comments_go_with_a_message_to_a_sleeping_cloud_intern(
    cx: &mut gpui::TestAppContext,
) {
    let (_state, sent) = sent_asleep(cx, |c, cx| {
        c.stage_context(
            crate::context_items::chat_annotation("session", "Quoted answer", "is this right?"),
            cx,
        );
        c.state.update(cx, |s, _| {
            s.add_review_comment(
                "session",
                crate::comments::ReviewComment::file("src/main.rs", 7, "rename this"),
            )
        });
        c.input
            .update(cx, |input, cx| input.set_text("look at my notes", cx));
    });
    let text = sent[0]["submit"]["content"]["text"].as_str().unwrap();
    for part in [
        "Quoted answer",
        "is this right?",
        "src/main.rs",
        "rename this",
        "look at my notes",
    ] {
        assert!(text.contains(part), "{part}: {text}");
    }
}

/// A review comment alone, with nothing written, is a message too.
#[gpui::test]
fn a_review_comment_alone_goes_to_a_sleeping_cloud_intern(cx: &mut gpui::TestAppContext) {
    let (_state, sent) = sent_asleep(cx, |c, cx| {
        c.state.update(cx, |s, _| {
            s.add_review_comment(
                "session",
                crate::comments::ReviewComment::file("src/main.rs", 7, "rename this"),
            )
        });
    });
    let text = sent[0]["submit"]["content"]["text"].as_str().unwrap();
    assert!(text.contains("rename this"), "{text}");
}

/// A reply from a form in the chat (an answer to the Intern's question) to
/// a sleeping cloud Intern sends the reply. It used to send whatever was in
/// the editor instead, and empty the editor.
#[gpui::test]
fn a_reply_from_a_form_to_a_sleeping_cloud_intern_sends_the_reply(cx: &mut gpui::TestAppContext) {
    let runtime = runtime();
    let _entered = runtime.enter();
    let (composer, _state, mut requests, _replies) = sleeping_intern(cx, &runtime);
    composer.update(cx, |c, cx| {
        c.input
            .update(cx, |input, cx| input.set_text("half a thought", cx));
        assert!(c.send_reply("Use the staging database".into(), cx));
        never_held(c, cx);
        assert_eq!(
            c.input.read(cx).text(),
            "half a thought",
            "the draft is untouched"
        );
    });
    settle(cx, &runtime);
    let sent = submitted(&mut requests);
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert_eq!(
        sent[0]["submit"]["content"]["text"],
        "Use the staging database"
    );
}

/// The chat of a sleeping Intern reads as working from the first message on.
/// What a person sends next joins that turn, as it does with the computer
/// up; only the queue chord waits behind it.
#[gpui::test]
fn the_next_message_to_a_waking_cloud_intern_joins_the_turn(cx: &mut gpui::TestAppContext) {
    let runtime = runtime();
    let _entered = runtime.enter();
    let (composer, state, mut requests, replies) = sleeping_intern(cx, &runtime);
    state.update(cx, |s, _| {
        s.interns = vec![
            serde_json::from_value(json!({
                "id":"seo","revision":1,"status":"active",
                "config":{"name":"SEO","purpose":"","homeDeviceId":"cloud:seo-computer",
                    "repositories":[],
                    "coordinatorModel":{"harness":"codex","model":"gpt-6.1-sol","modelOptions":{}},
                    "workerDeviceId":"cloud:seo-computer","maxConcurrentWorkers":1,"maxFollowups":1},
                "coordinatorChatId":"session","previousCoordinatorChats":[],"workers":[],
                "decisions":[]
            }))
            .unwrap(),
        ];
        assert!(s.selected_chat_is_intern_coordinator());
    });
    composer.update(cx, |c, cx| {
        c.input
            .update(cx, |input, cx| input.set_text("deploy it", cx));
        c.submit_for_test(cx);
        assert!(c.run_live(cx), "its turn reads as running");
        c.input
            .update(cx, |input, cx| input.set_text("use the staging key", cx));
        c.submit_for_test(cx);
        assert!(c.send_reply("Yes, go on".into(), cx));
        c.input
            .update(cx, |input, cx| input.set_text("afterwards, tidy up", cx));
        c.queue_for_test(cx);
    });
    // Each is handed over once the one before it is saved.
    let sent: Vec<Value> = serve(
        cx,
        &runtime,
        &mut requests,
        &replies,
        |method, _| match method {
            methods::OUTBOX_SEND => Ok(json!({})),
            _ => Err("not in this test"),
        },
    )
    .into_iter()
    .filter(|request| request["method"] == methods::OUTBOX_SEND)
    .map(|request| request["params"].clone())
    .collect();
    let said: Vec<_> = sent
        .iter()
        .map(|sent| {
            let submit = &sent["submit"];
            (
                submit["content"]["text"].as_str(),
                submit["intent"].as_str(),
            )
        })
        .collect();
    assert_eq!(
        said,
        [
            (Some("deploy it"), Some("run")),
            (Some("use the staging key"), Some("join-turn")),
            (Some("Yes, go on"), Some("join-turn")),
            (Some("afterwards, tidy up"), Some("queue")),
        ]
    );
    let queue: Vec<_> = state.read_with(cx, |s, _| {
        s.queue.iter().map(|row| row.text.clone()).collect()
    });
    assert_eq!(
        queue,
        ["afterwards, tidy up"],
        "a steer is never a queue row"
    );
}

/// A screen capture names its picture by the path it has on the computer,
/// inside the text, and a message to a sleeping computer is written before
/// any path exists. So it is refused in words, as in every cloud chat, never
/// held and never sent without its picture.
#[gpui::test]
fn a_capture_for_a_sleeping_cloud_intern_is_refused_and_kept(cx: &mut gpui::TestAppContext) {
    let runtime = runtime();
    let _entered = runtime.enter();
    let (composer, _state, mut requests, _replies) = sleeping_intern(cx, &runtime);
    composer.update(cx, |c, cx| {
        c.stage_appshot(crate::appshots::tests::shot(), cx);
        c.input
            .update(cx, |input, cx| input.set_text("what is wrong here?", cx));
        c.submit_for_test(cx);
        assert!(c.held_send.is_none() && c.pending_held_send(cx).is_none());
        let said = c.visible_failure().expect("Send says why").to_string();
        assert!(said.contains("Attach the capture as a file"), "{said}");
        assert_eq!(c.input.read(cx).text(), "what is wrong here?");
        assert_eq!(c.staged_appshots().len(), 1, "the capture stays staged");
    });
    settle(cx, &runtime);
    assert!(submitted(&mut requests).is_empty());
}

/// A cloud computer that refused this window (deleted, another account)
/// never holds a message, in its composer or in its source: Send says why
/// under the draft, which stays as written.
#[gpui::test]
fn a_cloud_computer_that_refused_the_window_never_holds_a_message(cx: &mut gpui::TestAppContext) {
    let runtime = runtime();
    let _entered = runtime.enter();
    let (composer, state, mut requests, _replies) = sleeping_intern(cx, &runtime);
    let source = cx.new(|cx| {
        crate::computers::RemoteComputerSource::new("seo-computer".into(), state.clone(), cx)
    });
    composer.update(cx, |c, cx| c.hold_sends_in(source.clone(), cx));
    state.update(cx, |s, _| {
        s.connection = crate::state::ConnectionStatus::Failed("This computer was deleted.".into());
        assert_eq!(s.computer_refusal(), Some("This computer was deleted."));
        assert!(!s.cloud_computer_coming_up());
    });
    composer.update(cx, |c, cx| {
        c.input
            .update(cx, |input, cx| input.set_text("are you there?", cx));
        c.submit_for_test(cx);
        assert!(c.held_send.is_none(), "never held");
        assert!(c.pending_held_send(cx).is_none(), "never held");
        assert!(c.held_send_row(&Theme::dark(), cx).is_none());
        assert_eq!(c.input.read(cx).text(), "are you there?", "the draft stays");
        let failure = c.visible_failure().expect("Send says why");
        assert!(failure.contains("This computer was deleted."), "{failure}");
    });
    source.read_with(cx, |source, _| {
        assert!(source.held("session").is_none(), "nor in its source");
    });
    settle(cx, &runtime);
    assert!(submitted(&mut requests).is_empty());
}

/// A wake that failed is never silent: the message's own line says so with
/// the reason's code and the message's reference (its Retry wakes the
/// computer again), and so does one whose computer never came up.
#[gpui::test]
fn a_failed_wake_shows_on_the_message_with_its_code_and_reference(cx: &mut gpui::TestAppContext) {
    use crate::turn_activity::{Line, TurnActivity};
    let runtime = runtime();
    let _entered = runtime.enter();
    let (composer, state, mut requests, _replies) = sleeping_intern(cx, &runtime);
    composer.update(cx, |c, cx| {
        c.input.update(cx, |input, cx| input.set_text("yoo", cx));
        c.submit_for_test(cx);
    });
    settle(cx, &runtime);
    let sent = submitted(&mut requests);
    let message = sent[0]["submit"]["messageId"].as_str().unwrap().to_owned();
    let tail = format!(
        " (computer-needs-attention) Reference: {}",
        zuse_message_trace::ref_of(&message)
    );
    let reason = |s: &AppState, at| match TurnActivity::local(s, "session", at).line {
        Line::NotDelivered { reason } => reason.expect("it says why").to_string(),
        line => panic!("not delivered, with Retry: {line:?}"),
    };
    // Its computer never came up.
    let hung = chrono::Utc::now()
        + chrono::Duration::milliseconds(crate::state::COMING_UP_GRACE_MS + 1_000);
    state.read_with(cx, |s, _| {
        let said = reason(s, hung);
        assert!(said.ends_with(&tail), "{said}");
    });
    // The wake failed, and said why.
    state.update(cx, |s, _| {
        s.test_cloud_wake_failed(Some("The computer didn't wake. Try again."))
    });
    state.read_with(cx, |s, _| {
        let said = reason(s, chrono::Utc::now());
        assert!(
            said.starts_with("The computer didn't wake. Try again."),
            "{said}"
        );
        assert!(said.ends_with(&tail), "{said}");
    });
}

/// The server could not wake the computer for a message (its wakes are
/// used up): the record is held as needing attention, and an Intern's chat
/// shows that under the chat as a cloud chat does, with the code, the
/// message's reference and Retry, which wakes the computer again.
#[gpui::test]
fn a_wake_the_server_gave_up_on_shows_in_an_intern_chat_with_retry(cx: &mut gpui::TestAppContext) {
    use zuse_protocol::messages::held;
    let runtime = runtime();
    let _entered = runtime.enter();
    let (composer, state, _requests, _replies) = sleeping_intern(cx, &runtime);
    composer.update(cx, |c, cx| {
        assert!(c.cloud_held_retry(cx).is_none(), "nothing is held");
        let record = json!({"messageId":"m-1","sessionId":"session","state":"held",
            "heldReason":held::COMPUTER_NEEDS_ATTENTION,"attempt":1,"revision":1,
            "acceptedAt":1,"intent":"run","origin":"app","input":{"text":"yoo"}});
        c.cloud
            .sending
            .set_records(vec![serde_json::from_value(record).unwrap()]);
        let (title, more) = c.cloud_held_notice().expect("a row");
        assert_eq!(title, "The computer needs attention");
        let reference = zuse_message_trace::ref_of("m-1");
        assert!(
            more.ends_with(&format!(
                " (computer-needs-attention) Reference: {reference}"
            )),
            "{more}"
        );
        assert!(!state.read(cx).connecting_now());
        let retry = c.cloud_held_retry(cx).expect("Retry");
        retry(cx);
        assert!(state.read(cx).connecting_now(), "Retry wakes the computer");
    });
}

fn c_line_is_not_a_computer_row(line: &crate::turn_activity::Line) -> bool {
    !matches!(
        line,
        crate::turn_activity::Line::Queued { .. } | crate::turn_activity::Line::NotDelivered { .. }
    )
}

/// The messages handed over to this computer's engine so far.
fn submitted(requests: &mut Requests) -> Vec<Value> {
    std::iter::from_fn(|| next(requests))
        .filter(|request| request["method"] == methods::OUTBOX_SEND)
        .map(|request| request["params"].clone())
        .collect()
}
