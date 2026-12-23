//! Steering a queued message into a chat's launch turn, through the real
//! creation preparation with the curated Claude catalog and the create body
//! the desktop sends.
use super::*;
use zuse_protocol::cloud_task_commands as w;

pub(super) async fn exercise(
    control: &std::sync::Arc<RuntimeControl>,
    pool: &PgPool,
    access: &crate::access::Access,
    master: &crate::crypto::MasterKey,
    mut actual: Value,
    now: i64,
) {
    let id = "launch-steer";
    let sid = "session:launch-steer";
    let (_, wrapped) = master.create_transcript_key(&access.owner_id, id).unwrap();
    actual["wrappedTranscriptKey"] = json!(wrapped);
    let config = &mut actual["requestConfig"];
    config["runtimeRpcProtocol"] = json!(zuse_protocol::cloud_gateway::RUST_RPC);
    config["rustCommandMailboxEnabled"] = json!(true);
    // The desktop's create body names the agent by its harness id.
    config["agent"] = json!("claude-code");
    config["agentConnectionId"] = json!("connection");
    config["agentConnectionOwnerId"] = json!(access.owner_id);
    config["rustActorId"] = json!(access.actor.account_id);
    let row = json!({"workspace_id":id,"account_id":access.owner_id,"chat_id":"chat:launch-steer","initial_session_id":sid,"wrapped_transcript_key":wrapped,"state":"provisioning","desired_state":"ready","request_config":config});
    let release = json!({"manifest":{"commandAdmission":{"managedAgentVersion":1}},"harnesses":[{"agent":"claude","catalog":crate::model_catalog::claude_code()}]});
    // The create body as the desktop sends it for Opus 5.6 with omitted effort and no
    // option changed: creation keeps only what was sent (no modelOptions).
    let intent = json!({"commandId":format!("launch:{id}"),"turnId":format!("turn:{id}"),"runtimeMode":"approval-required","model":"claude-opus-5-6","reasoning":null,"firstMessage":"Build the feature","title":"Launch steer fixture","attachments":[]});
    actual["commandId"] = json!(format!("launch:{id}"));
    actual["turnId"] = json!(format!("turn:{id}"));
    actual["initialTaskCommand"] = serde_json::to_value(
        control
            .prepare_initial_task_command(&row, access, &intent, &release)
            .unwrap(),
    )
    .unwrap();
    new_computer(control, pool, access, actual, &intent).await;
    // The launch turn is running on the computer.
    sqlx::query("UPDATE zuse_rust_task_command_execution SET state='running',turn_id='launch-turn' WHERE workspace_id=$1 AND command_id=$2").bind(id).bind(format!("launch:{id}")).execute(pool).await.unwrap();
    sqlx::query("UPDATE zuse_rust_mailbox_commands SET state='applied',ever_leased=true WHERE workspace_id=$1").bind(id).execute(pool).await.unwrap();

    let launch = control
        .active_task_run_selection_for_test(id, access, sid)
        .await
        .unwrap()
        .expect("the launch turn's selection");
    // The desktop's queued selection for the same, unchanged choice: the
    // catalog-resolved model, the picker's reasoning and option defaults, and
    // the access mode now shown in the composer.
    let unchanged = |edit: &dyn Fn(&mut w::RunSelection)| {
        let mut selection = w::RunSelection {
            harness: zuse_protocol::HarnessId::ClaudeCode,
            model: "claude-opus-5-6".into(),
            reasoning: Some(zuse_protocol::ReasoningLevel::High),
            model_options: Default::default(),
            sandbox: zuse_protocol::SandboxLevel::WorkspaceWrite,
            payer: None,
            plan: None,
        };
        edit(&mut selection);
        selection
    };
    assert_eq!(launch.reasoning, None, "launch omitted reasoning");
    assert_eq!(launch.model, "claude-opus-5-6");
    // While set: the policy a message is queued under, and the one its steer
    // then meets.
    let drift = std::cell::RefCell::new(None::<(String, String)>);
    let seal = async |cipher: &str| {
        sqlx::query(
            "UPDATE zuse_rust_task_command_policies SET ciphertext=$2 WHERE workspace_id=$1",
        )
        .bind(id)
        .bind(cipher)
        .execute(pool)
        .await
        .unwrap();
    };
    let mut index = 0;
    let mut steer = |explicit: bool, selection: Option<w::RunSelection>| {
        index += 1;
        let q = format!("launch-steer-{index}");
        let req = |cid: String, action: w::Action| w::Request {
            command_id: cid,
            session_id: sid.into(),
            action,
            wake: w::WakePolicy::PreserveSleep,
        };
        let queue = req(
            format!("queue-{q}"),
            w::Action::Queue {
                queue_id: q.clone(),
                message_id: format!("mid-{q}"),
                input: w::Input {
                    text: "keep going".into(),
                    run_selection: selection,
                    attachments: vec![],
                    computer_files: vec![],
                    file_refs: vec![],
                    skill_refs: vec![],
                    annotations: vec![],
                    as_goal: false,
                    source: None,
                },
                hold_for_turn_end: true,
                join_turn: false,
            },
        );
        let send = req(
            format!("steer-{q}"),
            w::Action::SteerNow {
                explicit,
                queue_id: q.clone(),
                revision: 1,
                based_on: None,
            },
        );
        let at = now + index as i64 * 10;
        let drifted = drift.borrow().clone();
        let seal = &seal;
        async move {
            if let Some((before, _)) = &drifted {
                seal(before).await;
            }
            if let Err(refused) = control.task_command_submit(id, access, queue, at).await {
                return Err(refused.code);
            }
            if let Some((_, after)) = &drifted {
                seal(after).await;
            }
            let result = control
                .task_command_submit(id, access, send, at + 1)
                .await
                .map(|_| ())
                .map_err(|e| e.code);
            if result.is_err() {
                control
                    .task_command_submit(
                        id,
                        access,
                        req(
                            format!("delete-{q}"),
                            w::Action::Delete {
                                queue_id: q,
                                revision: 1,
                                lease_id: None,
                            },
                        ),
                        at + 2,
                    )
                    .await
                    .unwrap();
            }
            result
        }
    };
    use zuse_protocol::{ReasoningLevel, SandboxLevel};
    // Every spelling of the same choice steers into the running turn.
    for (case, selection) in [
        ("identical", unchanged(&|_| {})),
        ("alias", unchanged(&|s| s.model = "opus".into())),
        (
            "explicit defaults",
            unchanged(&|s| {
                s.model_options
                    .insert("contextWindow".into(), json!("400k"));
                s.model_options.insert("fastMode".into(), json!("off"));
            }),
        ),
        (
            "access mode for the next run",
            unchanged(&|s| s.sandbox = SandboxLevel::DangerFullAccess),
        ),
    ] {
        assert_eq!(
            steer(false, Some(selection)).await,
            Ok(()),
            "{case} must steer"
        );
    }
    // A different model, reasoning or option this computer offers joins it
    // too: the turn keeps what it runs with. An agent it does not have is
    // refused when the message is queued, as for any other message.
    const NOT_HERE: &str = "workspace_agent_switch_update_required";
    for (case, selection, joins) in [
        (
            "model",
            unchanged(&|s| s.model = "claude-sonnet-5".into()),
            Ok(()),
        ),
        (
            "reasoning",
            unchanged(&|s| s.reasoning = Some(ReasoningLevel::Low)),
            Ok(()),
        ),
        (
            "option",
            unchanged(&|s| {
                s.model_options.insert("contextWindow".into(), json!("1m"));
            }),
            Ok(()),
        ),
        (
            "agent",
            unchanged(&|s| {
                s.harness = zuse_protocol::HarnessId::Codex;
                s.model = "gpt-6.1-sol".into();
            }),
            Err(NOT_HERE),
        ),
    ] {
        assert_eq!(steer(false, Some(selection)).await, joins, "{case} change");
        assert_eq!(
            control
                .active_task_run_selection_for_test(id, access, sid)
                .await
                .unwrap(),
            Some(launch.clone()),
            "{case}"
        );
    }
    // Row Steer is the same.
    for selection in [
        unchanged(&|s| s.model = "claude-sonnet-5".into()),
        unchanged(&|s| s.reasoning = Some(ReasoningLevel::Low)),
        unchanged(&|s| {
            s.model_options.insert("contextWindow".into(), json!("1m"));
        }),
    ] {
        assert_eq!(steer(true, Some(selection)).await, Ok(()));
        assert_eq!(
            control
                .active_task_run_selection_for_test(id, access, sid)
                .await
                .unwrap(),
            Some(launch.clone())
        );
    }
    assert_eq!(
        steer(
            true,
            Some(unchanged(&|s| {
                s.harness = zuse_protocol::HarnessId::Codex;
                s.model = "gpt-6.1-sol".into();
            }))
        )
        .await,
        Err(NOT_HERE)
    );
    // Simulate catalog drift after admission. The launch's own sealed
    // catalog must still resolve aliases and omitted High/option defaults.
    let cipher: String = sqlx::query_scalar(
        "SELECT ciphertext FROM zuse_rust_task_command_policies WHERE workspace_id=$1",
    )
    .bind(id)
    .fetch_one(pool)
    .await
    .unwrap();
    let original_policy = cipher.clone();
    let context = format!("task-command-v2:{}:{id}::policy:1", access.owner_id);
    let mut policy: Value =
        serde_json::from_slice(&master.open_api(&context, &cipher).unwrap()).unwrap();
    policy["catalog"]["models"] = json!([]);
    let cipher = master.seal_api(&context, &policy.to_string()).unwrap();
    // A message is asked for its model when it is queued: the catalog drifts
    // while it waits.
    drift.replace(Some((original_policy.clone(), cipher)));
    assert_eq!(
        steer(false, Some(unchanged(&|s| s.model = "opus".into()))).await,
        Ok(())
    );

    // A message-bearing steer may become the next live execution. Legacy
    // presentation metadata may be unreadable; a steer needs none of it.
    sqlx::query(
        "UPDATE zuse_rust_task_command_execution SET state='completed' WHERE workspace_id=$1",
    )
    .bind(id)
    .execute(pool)
    .await
    .unwrap();
    let legacy_context = format!(
        "task-command-v2:{}:{id}:{sid}:presentation:steer-launch-steer-1",
        access.owner_id
    );
    let legacy = master.seal_api(&legacy_context, "{}").unwrap();
    sqlx::query("UPDATE zuse_rust_task_command_execution SET state='running',turn_id='steer-turn',presentation_ciphertext=$2 WHERE workspace_id=$1 AND command_id='steer-launch-steer-1'")
        .bind(id).bind(legacy).execute(pool).await.unwrap();
    assert_eq!(
        control
            .active_task_run_selection_for_test(id, access, sid)
            .await
            .unwrap(),
        None
    );
    assert_eq!(steer(false, Some(unchanged(&|_| {}))).await, Ok(()));
    assert_eq!(
        steer(false, None).await,
        Ok(()),
        "legacy steer without saved selection accepts plain text"
    );
    sqlx::query("UPDATE zuse_rust_task_command_execution SET state='running',turn_id='steer-turn',presentation_ciphertext='unreadable legacy presentation' WHERE workspace_id=$1 AND command_id='steer-launch-steer-1'")
        .bind(id).execute(pool).await.unwrap();
    assert_eq!(steer(false, Some(unchanged(&|_| {}))).await, Ok(()));
    assert_eq!(
        steer(false, None).await,
        Ok(()),
        "plain followup needs no selection evidence"
    );
    // An unknown outcome is terminal, not proof a turn is still running.
    sqlx::query("UPDATE zuse_rust_task_command_execution SET state='outcome-unknown' WHERE workspace_id=$1 AND state='running'")
        .bind(id).execute(pool).await.unwrap();
    assert_eq!(
        control
            .active_task_run_selection_for_test(id, access, sid)
            .await
            .unwrap(),
        None
    );
    drift.replace(None);
    sqlx::query("UPDATE zuse_rust_task_command_policies SET ciphertext=$2 WHERE workspace_id=$1")
        .bind(id)
        .bind(original_policy)
        .execute(pool)
        .await
        .unwrap();
    // Starting has no turn id yet. A refused attempt keeps its row unclaimed;
    // after completion a fresh Steer delivers a normal next run immediately.
    sqlx::query(
        "UPDATE zuse_rust_task_command_execution SET state='completed' WHERE workspace_id=$1",
    )
    .bind(id)
    .execute(pool)
    .await
    .unwrap();
    sqlx::query("UPDATE zuse_rust_task_command_execution SET state='starting',turn_id=NULL WHERE workspace_id=$1 AND command_id=$2").bind(id).bind(format!("launch:{id}")).execute(pool).await.unwrap();
    assert_eq!(
        steer(true, None).await,
        Err("cloud_task_steer_turn_required")
    );
    sqlx::query(
        "UPDATE zuse_rust_task_command_execution SET state='completed' WHERE workspace_id=$1",
    )
    .bind(id)
    .execute(pool)
    .await
    .unwrap();
    assert_eq!(steer(true, None).await, Ok(()));
    let kind: String = sqlx::query_scalar("SELECT envelope->>'kind' FROM zuse_rust_mailbox_commands WHERE workspace_id=$1 ORDER BY workspace_sequence DESC LIMIT 1").bind(id).fetch_one(pool).await.unwrap();
    assert_eq!(kind, "zuse.session.run");
}
