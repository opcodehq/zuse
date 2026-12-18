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
                controller,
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

/// A cloud Zapper's computer still coming up reads like a local Zapper
/// starting: no offline row under its composer, and a message sent
/// meanwhile waits for it ("Sends once … has started"), never "… is
/// offline" with Retry (prod 0.28.2/0.28.3, 2026-12-18). Once it has been
/// up, losing it shows its row again, with Retry. (ZAP-26)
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
            controller,
            subject: "owner".into(),
            organization: None,
            workspace: "gtm-computer".into(),
            initial_session: "session".into(),
        });
    });
    // A local Zapper starting: connected, nothing under its composer.
    let (local, _, _, _) = cloud_composer(cx, false);
    let local_row = local.read_with(cx, |c, cx| c.connection_row(cx).is_some());
    assert!(!local_row);

    // Its first connection opening, then failing while the computer starts.
    composer.update(cx, |c, cx| {
        assert!(state.read(cx).computer_starting());
        assert_eq!(c.connection_row(cx).is_some(), local_row, "same as local");
    });
    state.update(cx, |s, _| {
        s.connection = crate::state::ConnectionStatus::Failed("Computer identity timed out".into());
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
        // A message sent now waits for it.
        c.input.update(cx, |input, cx| {
            input.set_text("Find our first ten leads", cx)
        });
        c.refuse(crate::composer::send_plan::Refusal::EngineOffline, cx);
        assert_eq!(c.visible_failure(), None);
        assert!(c.pending_held_send(cx).is_some());
    });
    assert_eq!(
        crate::composer::tray::held_until_started_note("GTM"),
        "Sends once GTM has started"
    );

    // It was up, then lost: its row (with Retry) is back.
    state.update(cx, |s, _| s.test_cloud_computer_was_up());
    composer.update(cx, |c, cx| {
        assert!(!state.read(cx).computer_starting());
        assert!(c.connection_row(cx).is_some(), "offline once it was up");
    });
}
