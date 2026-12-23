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
            methods::CLOUD_TASK_COMMAND => Ok(json!({"accountId":"owner","organizationId":null,
                "data":{"commandId":params["request"]["commandId"],"durablyAdmitted":true}})),
            _ => account(label, params),
        },
    );
    let order: Vec<&str> = asked
        .iter()
        .filter_map(|r| r["method"].as_str())
        .filter(|m| matches!(*m, "ClaimComputerPrimary" | methods::CLOUD_TASK_COMMAND))
        .collect();
    assert_eq!(
        order,
        vec![methods::CLOUD_TASK_COMMAND, "ClaimComputerPrimary"]
    );
    let command = asked
        .iter()
        .find(|r| r["method"] == methods::CLOUD_TASK_COMMAND)
        .unwrap();
    let claim = asked
        .iter()
        .find(|r| r["method"] == "ClaimComputerPrimary")
        .unwrap();
    assert_eq!(claim["params"]["workspaceId"], "task");
    assert_eq!(claim["params"]["chatId"], "session");
    assert_eq!(
        claim["params"]["commandId"],
        command["params"]["request"]["commandId"]
    );
    composer.read_with(cx, |c, _| {
        assert!(
            !c.cloud_send_unconfirmed(),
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
            methods::CLOUD_TASK_COMMAND => Err("cloud_task_rejected"),
            _ => account(label, params),
        },
    );
    assert!(
        asked
            .iter()
            .any(|r| r["method"] == methods::CLOUD_TASK_COMMAND)
    );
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
/// meanwhile is in the chat and waits for it, never "… is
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
        // A message sent now is in the chat at once and waits for it
        // (ZAP-27).
        c.input.update(cx, |input, cx| {
            input.set_text("Find our first ten leads", cx)
        });
        c.refuse(crate::composer::send_plan::Refusal::EngineOffline, cx);
        assert_eq!(c.visible_failure(), None);
        assert_eq!(c.waiting_sends.len(), 1);
        assert_eq!(c.input.read(cx).text(), "", "sent, as a local chat's is");
    });

    // It was up, then lost: no longer "starting", but a cloud computer
    // reconnecting still says nothing about itself (ZAP-27, owner
    // 2026-12-19); the waiting message stays on its way.
    state.update(cx, |s, _| s.test_cloud_computer_was_up());
    composer.update(cx, |c, cx| {
        assert!(!state.read(cx).computer_starting());
        assert!(state.read(cx).cloud_computer_coming_up());
        assert!(c.connection_row(cx).is_none(), "no computer row");
        assert_eq!(c.waiting_sends.len(), 1);
    });
}

/// Prod 0.28.5 (2026-12-19): a cloud Intern on a sleeping computer showed
/// "Couldn't connect: Cloud workspace is paused. Connect to resume." with
/// Retry, and a message sent to it was held as a draft ("Sends when this
/// computer is back"). Like a local chat now: no row about the computer
/// (asleep or waking); the message shows in the chat at once with the
/// working line (Sending, the Intern loader), never Queued or Not delivered
/// while the computer comes up, and it goes under the same id once the
/// computer is up. A failed wake is the message's failure (Not delivered).
/// (ZAP-27)
#[gpui::test]
fn a_message_to_a_sleeping_cloud_intern_shows_at_once_and_goes_when_it_is_up(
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
    state.update(cx, |s, _| {
        s.open_test_cloud_computer(crate::state::CloudTarget {
            controller: crate::state::Controller::from_test_client(zuse_rpc::RpcClient::new(
                tokio::sync::mpsc::channel(1).0,
                tokio::sync::mpsc::channel(1).1,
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
        c.refuse(crate::composer::send_plan::Refusal::EngineOffline, cx);
        assert_eq!(c.visible_failure(), None);
        assert!(c.pending_held_send(cx).is_none(), "never held as a draft");
        assert_eq!(c.input.read(cx).text(), "");
        assert_eq!(c.waiting_sends.len(), 1);
    });
    let message = composer.read_with(cx, |c, _| c.waiting_sends[0].message_id.clone());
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
        assert_eq!(
            TurnActivity::local(s, "session", hung).line,
            Line::NotDelivered { reason: None }
        );
    });

    // Its wake failed: the message says it was not delivered.
    state.update(cx, |s, _| {
        s.test_cloud_wake_failed(Some("The computer didn't wake."))
    });
    state.read_with(cx, |s, _| {
        assert!(s.send_undelivered("session", chrono::Utc::now()));
        assert_eq!(
            TurnActivity::local(s, "session", chrono::Utc::now()).line,
            Line::NotDelivered { reason: None }
        );
    });
    composer.read_with(cx, |c, cx| {
        assert!(
            c.connection_row(cx).is_none(),
            "the message's failure, not a row"
        );
    });

    // Retry woke it and it is up: the message is still in the chat and on
    // its way. It goes, under the id its shown copy has, once the chat's
    // configuration is read again (`send_block`), as a held message does.
    let (engine_send, _engine_requests) = tokio::sync::mpsc::channel(16);
    let (_engine_reply, engine_replies) = tokio::sync::mpsc::channel(16);
    let engine = crate::state::EngineHandle::from_test_client(zuse_rpc::RpcClient::new(
        engine_send,
        engine_replies,
    ));
    state.update(cx, |s, cx| {
        s.test_cloud_wake_failed(None);
        s.set_test_engine(engine);
        s.connection = crate::state::ConnectionStatus::Ready;
        cx.notify();
    });
    settle(cx, &runtime);
    state.read_with(cx, |s, _| {
        assert!(!s.cloud_computer_coming_up(), "it is up");
        assert!(s.pending_echoes().iter().any(|echo| echo.id == message));
        assert!(!s.send_undelivered("session", chrono::Utc::now()));
    });
    composer.read_with(cx, |c, cx| {
        assert_eq!(c.waiting_sends.len(), 1, "waits for its configuration");
        assert_eq!(c.waiting_sends[0].message_id, message);
        assert!(c.connection_row(cx).is_none());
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
/// message goes once, under its own id, as a run.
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
    let (wake_send, _wake_requests) = tokio::sync::mpsc::channel(16);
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
        c.refuse(crate::composer::send_plan::Refusal::EngineOffline, cx);
        assert_eq!(c.visible_failure(), None);
        assert_eq!(c.waiting_sends.len(), 1);
    });
    settle(cx, &runtime);
    let message = composer.read_with(cx, |c, _| c.waiting_sends[0].message_id.clone());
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

    // It is back; the chat's configuration is not read again yet, so the
    // message still waits. 200 s after Send, it is on its way, with the
    // full grace from the moment the computer came back.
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
    composer.read_with(cx, |c, _| assert_eq!(c.waiting_sends.len(), 1));
    let to_engine = |requests: &mut tokio::sync::mpsc::Receiver<String>| {
        std::iter::from_fn(|| requests.try_recv().ok())
            .filter(|request| request.contains(asked))
            .collect::<Vec<_>>()
    };
    assert!(to_engine(&mut engine_requests).is_empty(), "not sent yet");

    // Read again: it goes, once, under its own id, as a run (never a
    // queued message held for a turn).
    state.update(cx, |s, cx| {
        s.confirm_configuration_for_test();
        cx.notify();
    });
    settle(cx, &runtime);
    let sent = to_engine(&mut engine_requests);
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert!(
        sent[0].contains(&message),
        "under its shown id: {}",
        sent[0]
    );
    assert!(
        sent[0].contains(methods::QUEUE_COMMAND),
        "a run: {}",
        sent[0]
    );
    assert!(
        !sent[0].contains("holdForTurnEnd"),
        "not queued: {}",
        sent[0]
    );
    composer.read_with(cx, |c, _| assert!(c.waiting_sends.is_empty()));
    state.read_with(cx, |s, _| {
        assert!(
            s.pending_echoes().iter().any(|echo| echo.id == message),
            "the same words as an earlier message still show"
        );
        let now = chrono::Utc::now();
        assert!(
            s.send_pending("session", now),
            "its clock starts at the send"
        );
        assert!(!s.send_undelivered("session", now + chrono::Duration::seconds(60)));
    });

    // The link drops and comes back again: nothing is sent twice.
    state.update(cx, |s, cx| {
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
        to_engine(&mut engine_requests).is_empty(),
        "sent exactly once"
    );
}

fn c_line_is_not_a_computer_row(line: &crate::turn_activity::Line) -> bool {
    !matches!(
        line,
        crate::turn_activity::Line::Queued { .. } | crate::turn_activity::Line::NotDelivered { .. }
    )
}
