//! A new computer's first message is accepted like any other: one record,
//! written by `accept_tx`, whoever started the computer.
use super::*;
use crate::runtime::messages::Origin;
use zuse_protocol::{
    cloud_runtime_updates as updates, cloud_task_commands as w, slack::MessageSource,
};

const TEXT: &str = "Build the feature";

/// What the server holds of one computer's messages.
async fn counts(pool: &PgPool, id: &str) -> Value {
    sqlx::query_scalar("SELECT jsonb_build_object('messages',(SELECT count(*) FROM zuse_rust_task_command_queue WHERE workspace_id=$1),'attempts',(SELECT count(*) FROM zuse_rust_task_command_execution WHERE workspace_id=$1),'commands',(SELECT count(*) FROM zuse_rust_mailbox_commands WHERE workspace_id=$1),'actions',(SELECT count(*) FROM zuse_rust_task_command_actions WHERE workspace_id=$1))")
        .bind(id).fetch_one(pool).await.unwrap()
}
async fn message(pool: &PgPool, id: &str) -> Value {
    sqlx::query_scalar("SELECT to_jsonb(q) FROM zuse_rust_task_command_queue q WHERE workspace_id=$1 AND message_id=$2")
        .bind(id).bind(format!("turn:{id}")).fetch_one(pool).await.unwrap()
}
async fn envelope(pool: &PgPool, id: &str, command: &str) -> Value {
    sqlx::query_scalar(
        "SELECT envelope FROM zuse_rust_mailbox_commands WHERE workspace_id=$1 AND command_id=$2",
    )
    .bind(id)
    .bind(command)
    .fetch_one(pool)
    .await
    .unwrap()
}

/// A computer and its first message, as creation writes them. `config` is
/// added to the computer's settings; returns its row, the launch intent and
/// the key its commands are sealed with.
#[allow(clippy::too_many_arguments)]
async fn launched(
    control: &RuntimeControl,
    pool: &PgPool,
    access: &crate::access::Access,
    master: &crate::crypto::MasterKey,
    mut plan: Value,
    config: Value,
    origin: Origin,
    source: Option<&MessageSource>,
) -> (Value, Value, String) {
    let id = plan["workspaceId"].as_str().unwrap().to_owned();
    let now = plan["now"].as_i64().unwrap();
    let (raw, wrapped) = master.create_transcript_key(&access.owner_id, &id).unwrap();
    plan["wrappedTranscriptKey"] = json!(wrapped);
    let settings = &mut plan["requestConfig"];
    settings["runtimeRpcProtocol"] = json!(zuse_protocol::cloud_gateway::RUST_RPC);
    settings["rustCommandMailboxEnabled"] = json!(true);
    settings["agent"] = json!("codex");
    settings["agentConnectionId"] = json!("connection");
    settings["agentConnectionOwnerId"] = json!(access.owner_id);
    settings["rustActorId"] = json!(access.actor.account_id);
    for (key, value) in config.as_object().unwrap() {
        settings[key] = value.clone();
    }
    let preview = json!({"workspace_id":id,"account_id":access.owner_id,"chat_id":format!("chat:{id}"),"initial_session_id":format!("session:{id}"),"wrapped_transcript_key":wrapped,"state":"provisioning","desired_state":"ready","request_config":settings});
    let release = json!({"manifest":{"commandAdmission":{"managedAgentVersion":1}},"harnesses":[{"agent":"codex","catalog":{"id":"codex","name":"Fixture","defaultModel":"fixture","models":[{"id":"fixture","label":"Fixture"}]}}]});
    let intent = json!({"runtimeMode":"approval-required","model":"fixture","reasoning":null,"modelOptions":{},"firstMessage":TEXT,"commandId":format!("launch:{id}"),"turnId":format!("turn:{id}"),"title":"Launch fixture","attachments":[]});
    plan["admissionCiphertext"] = json!(
        master
            .seal_api(
                &format!("task-admission:{}:{id}", access.owner_id),
                &intent.to_string()
            )
            .unwrap()
    );
    plan["initialTaskCommand"] = serde_json::to_value(
        control
            .prepare_initial_task_command(&preview, access, &intent, &release)
            .unwrap(),
    )
    .unwrap();
    let mut tx = pool.begin().await.unwrap();
    let row: Value = sqlx::query_scalar(WRITE_V2.as_str())
        .bind(plan)
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    control
        .accept_launch_tx(&mut tx, &row, access, &intent, origin, source, now)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    (row, intent, raw.to_string())
}

fn opened(raw: &str, envelope: Value) -> zuse_protocol::cloud_commands::CloudSessionCommand {
    let envelope: zuse_protocol::cloud_commands::CommandEnvelope =
        serde_json::from_value(envelope).unwrap();
    let key = zuse_cloud_runtime::mailbox::CommandKey::parse(raw).unwrap();
    serde_json::from_slice(&key.decrypt(&envelope).unwrap()).unwrap()
}

pub(super) async fn exercise(
    control: &std::sync::Arc<RuntimeControl>,
    pool: &PgPool,
    access: &crate::access::Access,
    master: &crate::crypto::MasterKey,
    plan: impl Fn(&str) -> Value,
    now: i64,
) {
    one_record_however_often_it_is_asked(control, pool, access, master, plan("launch-once"), now)
        .await;
    a_computer_that_cannot_take_it_keeps_it_waiting(
        control,
        pool,
        access,
        master,
        plan("launch-held"),
        now,
    )
    .await;
    a_chat_apps_request_keeps_its_label(control, pool, access, master, &plan).await;
    an_automations_computer_names_it_on_the_first_message_only(
        control,
        pool,
        access,
        master,
        plan("launch-automation"),
        now,
    )
    .await;
}

/// The first message has one record with origin `launch`, sealed under the
/// launch's own command. The launch asked again, or its message sent again
/// by an app, is the same message.
async fn one_record_however_often_it_is_asked(
    control: &RuntimeControl,
    pool: &PgPool,
    access: &crate::access::Access,
    master: &crate::crypto::MasterKey,
    plan: Value,
    now: i64,
) {
    let id = "launch-once";
    let (row, intent, raw) = launched(
        control,
        pool,
        access,
        master,
        plan,
        json!({}),
        Origin::Launch,
        None,
    )
    .await;
    let once = json!({"messages":1,"attempts":1,"commands":1,"actions":1});
    assert_eq!(counts(pool, id).await, once);
    let stored = message(pool, id).await;
    assert_eq!(stored["origin"], "launch");
    assert_eq!(stored["state"], "claimed");
    assert_eq!(stored["claimed_command_id"], format!("launch:{id}"));
    assert_eq!(stored["attempt"], 1);
    let sealed = envelope(pool, id, &format!("launch:{id}")).await;
    assert!(sealed["author"].is_null());
    let command = opened(&raw, sealed);
    assert_eq!(command.command_id, format!("launch:{id}"));
    assert!(command.source.is_none());
    let state: String = sqlx::query_scalar(
        "SELECT state FROM zuse_rust_mailbox_commands WHERE workspace_id=$1 AND command_id=$2",
    )
    .bind(id)
    .bind(format!("launch:{id}"))
    .fetch_one(pool)
    .await
    .unwrap();
    assert_eq!(state, "waiting-for-runtime", "its computer has not started");

    // The launch asked again.
    let mut tx = pool.begin().await.unwrap();
    control
        .accept_launch_tx(
            &mut tx,
            &row,
            access,
            &intent,
            Origin::Launch,
            None,
            now + 1,
        )
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(counts(pool, id).await, once);

    // The same message from an app, under a command of its own.
    let payload: zuse_protocol::session_commands::SessionCommandPayload = serde_json::from_value(json!({"kind":"run","messageId":format!("turn:{id}"),"request":{"prompt":TEXT,"harness":"codex","model":"fixture","reasoning":null,"modelOptions":{},"cwd":".","sandbox":"workspace-write","autoApprove":false,"resume":null,"worktree":null,"mcp":null,"attachments":[]}})).unwrap();
    let again = w::Request {
        command_id: "launch-once-again".into(),
        session_id: format!("session:{id}"),
        action: w::Action::Submit {
            message_id: format!("turn:{id}"),
            payload,
            attachments: vec![],
            based_on: None,
        },
        wake: w::WakePolicy::PreserveSleep,
    };
    let answer = control
        .task_command_submit(id, access, again, now + 2)
        .await
        .unwrap();
    assert_eq!(answer["executionCommandId"], format!("launch:{id}"));
    let after = counts(pool, id).await;
    assert_eq!(
        (&after["messages"], &after["attempts"], &after["commands"]),
        (&json!(1), &json!(1), &json!(1))
    );
}

/// A computer that can't take a message when it is created keeps its first
/// one waiting with the reason, and the drain sends it once that is over, as
/// it does for every waiting message.
async fn a_computer_that_cannot_take_it_keeps_it_waiting(
    control: &RuntimeControl,
    pool: &PgPool,
    access: &crate::access::Access,
    master: &crate::crypto::MasterKey,
    plan: Value,
    now: i64,
) {
    let id = "launch-held";
    launched(
        control,
        pool,
        access,
        master,
        plan,
        json!({"rustRuntimeRepair":{"phase":"restarting"}}),
        Origin::Launch,
        None,
    )
    .await;
    assert_eq!(
        counts(pool, id).await,
        json!({"messages":1,"attempts":0,"commands":0,"actions":1})
    );
    let stored = message(pool, id).await;
    assert_eq!(stored["origin"], "launch");
    assert_eq!(stored["state"], "queued");
    assert_eq!(stored["held_reason"], updates::RESTARTING);
    let history = control
        .task_history(access, id, &format!("session:{id}"), None)
        .await
        .unwrap();
    let records: Vec<w::MessageRecord> =
        serde_json::from_value(history["messages"].clone()).unwrap();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].state, w::MessageState::Held);
    assert_eq!(
        records[0].held_reason.as_deref(),
        Some(zuse_protocol::messages::held::COMPUTER_RESTARTING)
    );

    // The restart is over.
    sqlx::query("UPDATE api_cloud_workspaces SET request_config=request_config-'rustRuntimeRepair' WHERE workspace_id=$1")
        .bind(id).execute(pool).await.unwrap();
    assert!(control.work_task_drain_for(id, now + 1).await.unwrap());
    let stored = message(pool, id).await;
    assert_eq!(stored["state"], "claimed");
    assert_eq!(stored["claimed_command_id"], format!("turn:{id}:1"));
    assert!(stored["held_reason"].is_null());
    assert_eq!(
        counts(pool, id).await,
        json!({"messages":1,"attempts":1,"commands":1,"actions":1})
    );
}

/// A Slack request that starts a computer is a chat app's message. A
/// computer whose runtime reads Slack labels gets the request as Slack sent
/// it; an older one gets the member, and the record says `chat` either way.
async fn a_chat_apps_request_keeps_its_label(
    control: &RuntimeControl,
    pool: &PgPool,
    access: &crate::access::Access,
    master: &crate::crypto::MasterKey,
    plan: &impl Fn(&str) -> Value,
) {
    let request = MessageSource::Slack {
        text: "build the feature".into(),
        author: Some("Ada".into()),
        channel: Some("#eng".into()),
    };
    let reads = json!({"runtimeBootstrapReceipt":{"generation":1,"gatewayEpoch":1,"capabilities":["rust-session-commands-v1",w::CAPABILITY,w::SLACK_SESSION_SOURCE_CAPABILITY]}});
    for (id, config, labelled) in [
        ("launch-slack", reads, true),
        ("launch-slack-older", json!({}), false),
    ] {
        let (.., raw) = launched(
            control,
            pool,
            access,
            master,
            plan(id),
            config,
            Origin::Chat,
            Some(&request),
        )
        .await;
        assert_eq!(message(pool, id).await["origin"], "chat", "{id}");
        let sealed = envelope(pool, id, &format!("launch:{id}")).await;
        assert_eq!(sealed["actor"]["kind"] == "slack", labelled, "{id}");
        let command = opened(&raw, sealed);
        assert_eq!(command.source.as_ref() == Some(&request), labelled, "{id}");
    }
    // Only a chat app's message carries a label.
    let id = "launch-labelled-by-an-app";
    let now = plan(id)["now"].as_i64().unwrap();
    let (row, mut intent, _) = launched(
        control,
        pool,
        access,
        master,
        plan(id),
        json!({}),
        Origin::Launch,
        None,
    )
    .await;
    intent["commandId"] = json!("launch-labelled-again");
    intent["turnId"] = json!("turn-labelled-again");
    let mut tx = pool.begin().await.unwrap();
    let refused = control
        .accept_launch_tx(
            &mut tx,
            &row,
            access,
            &intent,
            Origin::Launch,
            Some(&request),
            now,
        )
        .await
        .unwrap_err();
    assert_eq!(refused.code, "cloud_task_message_source_not_allowed");
}

/// A computer an automation started names the automation on its first
/// message, and on no later one.
async fn an_automations_computer_names_it_on_the_first_message_only(
    control: &RuntimeControl,
    pool: &PgPool,
    access: &crate::access::Access,
    master: &crate::crypto::MasterKey,
    plan: Value,
    now: i64,
) {
    let id = "launch-automation";
    launched(
        control,
        pool,
        access,
        master,
        plan,
        json!({"automationAuthor":"Nightly (automation)"}),
        Origin::Automation,
        None,
    )
    .await;
    assert_eq!(message(pool, id).await["origin"], "automation");
    assert_eq!(
        envelope(pool, id, &format!("launch:{id}")).await["author"],
        json!({"name":"Nightly (automation)"})
    );
    // The first turn ended; the next message is sealed for the same computer.
    sqlx::query(
        "UPDATE zuse_rust_task_command_execution SET state='completed' WHERE workspace_id=$1",
    )
    .bind(id)
    .execute(pool)
    .await
    .unwrap();
    sqlx::query("UPDATE zuse_rust_mailbox_commands SET state='applied',ever_leased=true WHERE workspace_id=$1")
        .bind(id).execute(pool).await.unwrap();
    let next = super::runtime_outdated::run(id, "launch-automation-next", &[], false);
    control
        .task_command_submit(id, access, next, now + 1)
        .await
        .unwrap();
    let later: Vec<Value> = sqlx::query_scalar(
        "SELECT COALESCE(envelope->'author','null'::jsonb) FROM zuse_rust_mailbox_commands WHERE workspace_id=$1 AND command_id<>$2",
    )
    .bind(id)
    .bind(format!("launch:{id}"))
    .fetch_all(pool)
    .await
    .unwrap();
    assert_eq!(later, [Value::Null]);
}
