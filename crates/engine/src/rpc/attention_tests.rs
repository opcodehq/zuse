//! Attention through the engine's public surface: conditional mutations,
//! target validation, accepted-human reopen versus automatic traffic, captain
//! stability and cleanup.
use super::*;
use crate::{EngineCore, EngineProfile};
use serde_json::json;
use zuse_protocol::{AttentionPolicy, AttentionTarget};

async fn call(
    service: &EngineRpc,
    method: &str,
    params: serde_json::Value,
) -> Result<serde_json::Value, RpcError> {
    match service.handle(method, params).await? {
        RpcReply::Value(v) => Ok(v),
        _ => panic!("expected a unary reply"),
    }
}

fn change(
    target: serde_json::Value,
    policy: serde_json::Value,
    expected: Option<&str>,
) -> serde_json::Value {
    json!({"op":"changeAttention","change":{"target":target,"policy":policy,"expectedChangeId":expected}})
}

fn policy(core: &EngineCore, target: &AttentionTarget) -> Option<AttentionPolicy> {
    zuse_protocol::attention::policy_for(
        &core.workspace.sidebar_preferences_snapshot().attention,
        target,
    )
    .cloned()
}

fn assemble(dir: &std::path::Path) -> EngineCore {
    let core = EngineCore::assemble_with_profile(
        EngineProfile::local(dir).unwrap(),
        std::sync::Arc::new(HarnessRegistry::new()),
        HarnessId::Mock,
        None,
    )
    .unwrap();
    core.workspace
        .create_space("repo", &core.device_id, dir.to_str().unwrap(), None, false)
        .unwrap();
    core
}

#[tokio::test]
async fn thread_changes_are_conditional_and_only_human_sends_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let core = assemble(dir.path());
    let service = core.rpc_service();
    call(
        &service,
        "Mutate",
        json!({"op":"createChat","chatId":"root","deviceId":core.device_id,"spaceId":"repo"}),
    )
    .await
    .unwrap();
    let source = core.workspace.chat("root").unwrap().unwrap();
    core.workspace
        .create_thread_session(&source, "tab")
        .unwrap();
    let thread = json!({"kind":"thread","threadId":"root"});
    let target = AttentionTarget::thread("root");

    let reply = call(
        &service,
        "Mutate",
        change(
            thread.clone(),
            json!({"mode":"settled","changeId":"s1"}),
            None,
        ),
    )
    .await
    .unwrap();
    // The acknowledgement carries the same watch state clients render.
    assert_eq!(
        reply["sidebarPreferences"]["attention"][0]["policy"]["mode"],
        "settled"
    );
    // The retired worker sidebar mode is not part of the state.
    assert!(
        reply["sidebarPreferences"]
            .get("workerSidebarMode")
            .is_none()
    );
    // Retried with an unknown outcome: accepted as already applied.
    call(
        &service,
        "Mutate",
        change(
            thread.clone(),
            json!({"mode":"settled","changeId":"s1"}),
            None,
        ),
    )
    .await
    .unwrap();
    // A choice made without seeing s1 is rejected with a stable code.
    let stale = call(
        &service,
        "Mutate",
        change(
            thread.clone(),
            json!({"mode":"active","changeId":"a1"}),
            None,
        ),
    )
    .await
    .unwrap_err();
    assert!(stale.to_string().contains(ATTENTION_CONFLICT), "{stale}");
    // Tabs share the root target; they are not targets themselves.
    assert!(
        call(
            &service,
            "Mutate",
            change(
                json!({"kind":"thread","threadId":"tab"}),
                json!({"mode":"settled","changeId":"t"}),
                None
            )
        )
        .await
        .is_err()
    );
    assert!(
        call(
            &service,
            "Mutate",
            change(
                json!({"kind":"thread","threadId":"missing"}),
                json!({"mode":"settled","changeId":"m"}),
                None
            )
        )
        .await
        .is_err()
    );
    // Deadlines must be in the future; unknown fields are refused.
    assert!(
        call(
            &service,
            "Mutate",
            change(
                thread.clone(),
                json!({"mode":"snoozed","changeId":"p","until":"2001-01-01T00:00:00Z"}),
                Some("s1")
            )
        )
        .await
        .is_err()
    );
    assert!(
        call(
            &service,
            "Mutate",
            change(
                thread.clone(),
                json!({"mode":"settled","changeId":"x","until":"2999-01-01T00:00:00Z"}),
                Some("s1")
            )
        )
        .await
        .is_err()
    );
    assert_eq!(
        policy(&core, &target),
        Some(AttentionPolicy::Settled {
            change_id: "s1".into()
        })
    );

    // Agent tooling's messages never reopen, even to another tab.
    call(
        &service,
        "QueueMessage",
        json!({"chatId":"tab","text":"from an agent","automated":true}),
    )
    .await
    .unwrap();
    assert!(policy(&core, &target).unwrap().quiet(chrono::Utc::now()));
    // A person's accepted message to any tab reopens the whole thread.
    call(
        &service,
        "QueueMessage",
        json!({"chatId":"tab","text":"I'm back","holdForTurnEnd":true}),
    )
    .await
    .unwrap();
    assert!(!policy(&core, &target).unwrap().quiet(chrono::Utc::now()));
    // A refused send never reaches the reopen; neither does a message to
    // some other conversation.
    let current = policy(&core, &target).unwrap().change_id().to_owned();
    call(
        &service,
        "Mutate",
        change(
            thread.clone(),
            json!({"mode":"settled","changeId":"s2"}),
            Some(&current),
        ),
    )
    .await
    .unwrap();
    let refused = json!({"chatId":"tab","command":{"kind":"respondInput","requestId":"r","answers":[{"questionId":"private-secret:k","labels":["x"]}]}});
    assert!(call(&service, "QueueCommand", refused).await.is_err());
    let _ = call(
        &service,
        "QueueMessage",
        json!({"chatId":"unrelated","text":"x"}),
    )
    .await;
    assert!(policy(&core, &target).unwrap().quiet(chrono::Utc::now()));

    // The retired worker sidebar mode mutation no longer exists.
    assert!(
        call(
            &service,
            "Mutate",
            json!({"op":"setWorkerSidebarMode","mode":"expanded"})
        )
        .await
        .is_err()
    );

    call(
        &service,
        "Mutate",
        json!({"op":"deleteChat","chatId":"root"}),
    )
    .await
    .unwrap();
    assert_eq!(policy(&core, &target), None);
    core.shutdown().await;
}

#[tokio::test]
async fn captain_target_survives_fresh_conversations_and_is_removed_with_the_zapper() {
    let dir = tempfile::tempdir().unwrap();
    let core = assemble(dir.path());
    let service = core.rpc_service();
    let create = json!({"commandId":"create","zapperId":"release","expectedRevision":null,"action":{"type":"create","config":{"name":"Release","purpose":"Coordinate","homeDeviceId":core.device_id,"repositories":[],"coordinatorModel":{"harness":"mock","model":null},"workerDeviceId":core.device_id,"maxConcurrentWorkers":1,"maxFollowups":3}}});
    call(&service, "ZapperCommand", create).await.unwrap();
    let first = core.zappers.get("release").unwrap().coordinator_chat_id;
    let captain = AttentionTarget::Zapper {
        home_device_id: core.device_id.clone(),
        zapper_id: "release".into(),
    };
    let captain_wire = serde_json::to_value(&captain).unwrap();

    // The coordinator conversation is not a target of its own.
    assert!(
        call(
            &service,
            "Mutate",
            change(
                json!({"kind":"thread","threadId":first}),
                json!({"mode":"settled","changeId":"c"}),
                None
            )
        )
        .await
        .is_err()
    );
    // Unknown captains hosted here are refused; another device's are its own.
    assert!(
        call(
            &service,
            "Mutate",
            change(
                json!({"kind":"zapper","homeDeviceId":core.device_id,"zapperId":"nope"}),
                json!({"mode":"settled","changeId":"n"}),
                None
            )
        )
        .await
        .is_err()
    );
    call(
        &service,
        "Mutate",
        change(
            json!({"kind":"zapper","homeDeviceId":"elsewhere","zapperId":"z"}),
            json!({"mode":"settled","changeId":"e"}),
            None,
        ),
    )
    .await
    .unwrap();

    call(
        &service,
        "Mutate",
        change(
            captain_wire.clone(),
            json!({"mode":"settled","changeId":"c1"}),
            None,
        ),
    )
    .await
    .unwrap();
    let fresh = json!({"commandId":"fresh","zapperId":"release","expectedRevision":null,"action":{"type":"freshConversation"}});
    call(&service, "ZapperCommand", fresh).await.unwrap();
    let second = core.zappers.get("release").unwrap().coordinator_chat_id;
    assert_ne!(first, second);
    assert_eq!(
        policy(&core, &captain),
        Some(AttentionPolicy::Settled {
            change_id: "c1".into()
        })
    );
    // Automatic traffic to the fresh conversation stays quiet; the owner's
    // accepted message reopens the captain, not a per-conversation target.
    call(
        &service,
        "QueueMessage",
        json!({"chatId":second,"text":"wake","automated":true}),
    )
    .await
    .unwrap();
    assert!(policy(&core, &captain).unwrap().quiet(chrono::Utc::now()));
    call(
        &service,
        "QueueMessage",
        json!({"chatId":second,"text":"status?","holdForTurnEnd":true}),
    )
    .await
    .unwrap();
    assert!(!policy(&core, &captain).unwrap().quiet(chrono::Utc::now()));
    assert_eq!(
        policy(&core, &AttentionTarget::thread(second.as_str())),
        None
    );

    let delete = json!({"commandId":"delete","zapperId":"release","expectedRevision":null,"action":{"type":"delete"}});
    // The owner's message may have started a mock turn; wait for it to end.
    for _ in 0..200 {
        if call(&service, "ZapperCommand", delete.clone())
            .await
            .is_ok()
        {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    assert_eq!(policy(&core, &captain), None);
    core.shutdown().await;
}

#[tokio::test]
async fn agent_session_credentials_cannot_change_attention() {
    let dir = tempfile::tempdir().unwrap();
    let profile = EngineProfile::local(dir.path()).unwrap();
    let store_root = profile.store_root().to_path_buf();
    let core = EngineCore::assemble_with_profile(
        profile,
        std::sync::Arc::new(HarnessRegistry::new()),
        HarnessId::Mock,
        None,
    )
    .unwrap();
    core.workspace
        .create_space(
            "repo",
            &core.device_id,
            dir.path().to_str().unwrap(),
            None,
            false,
        )
        .unwrap();
    let service = core.rpc_service();
    call(
        &service,
        "Mutate",
        json!({"op":"createChat","chatId":"root","deviceId":core.device_id,"spaceId":"repo"}),
    )
    .await
    .unwrap();
    let mutation = change(
        json!({"kind":"thread","threadId":"root"}),
        json!({"mode":"settled","changeId":"g"}),
        None,
    );
    for op in [mutation.clone()] {
        let grant = core.zappers.grant("root");
        let denied = call(
            &service,
            zuse_protocol::control::CALL,
            json!({"token":grant,"method":"Mutate","params":op}),
        )
        .await;
        assert!(denied.is_err());
    }
    assert!(
        core.workspace
            .sidebar_preferences_snapshot()
            .attention
            .is_empty()
    );
    // The user's own control credential may.
    let token = std::fs::read_to_string(store_root.join("zappers/control-token")).unwrap();
    call(
        &service,
        zuse_protocol::control::CALL,
        json!({"token":token,"method":"Mutate","params":mutation}),
    )
    .await
    .unwrap();
    assert_eq!(
        core.workspace
            .sidebar_preferences_snapshot()
            .attention
            .len(),
        1
    );
    let info = call(
        &service,
        zuse_protocol::control::CALL,
        json!({"token":token,"method":"ControlInfo"}),
    )
    .await
    .unwrap();
    assert!(
        info["capabilities"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c == zuse_protocol::attention::CAPABILITY)
    );
    assert!(info["schemas"]["AttentionChange"].is_object());
    assert!(
        info["methods"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m == methods::WATCH_SIDEBAR_PREFERENCES)
    );
    core.shutdown().await;
}

fn settle(target: &AttentionTarget, id: &str) -> serde_json::Value {
    change(
        serde_json::to_value(target).unwrap(),
        json!({"mode":"settled","changeId":id}),
        None,
    )
}

/// Explicit unarchive returns the restored conversation's STABLE target to
/// Active — the captain for a coordinator conversation — while a no-op or a
/// failed restore leaves every choice alone.
#[tokio::test]
async fn unarchive_reopens_the_stable_target_and_noop_or_failed_restores_do_not() {
    let dir = tempfile::tempdir().unwrap();
    let core = assemble(dir.path());
    let service = core.rpc_service();
    let create = json!({"commandId":"create","zapperId":"release","expectedRevision":null,"action":{"type":"create","config":{"name":"Release","purpose":"Coordinate","homeDeviceId":core.device_id,"repositories":[],"coordinatorModel":{"harness":"mock","model":null},"workerDeviceId":core.device_id,"maxConcurrentWorkers":1,"maxFollowups":3}}});
    call(&service, "ZapperCommand", create).await.unwrap();
    let coordinator = core.zappers.get("release").unwrap().coordinator_chat_id;
    let captain = AttentionTarget::Zapper {
        home_device_id: core.device_id.clone(),
        zapper_id: "release".into(),
    };
    call(&service, "Mutate", settle(&captain, "c1"))
        .await
        .unwrap();
    call(
        &service,
        "Mutate",
        json!({"op":"createChat","chatId":"plain","deviceId":core.device_id,"spaceId":"repo"}),
    )
    .await
    .unwrap();
    let plain = AttentionTarget::thread("plain");
    call(&service, "Mutate", settle(&plain, "p1"))
        .await
        .unwrap();
    let quiet = |target: &AttentionTarget| {
        policy(&core, target).is_some_and(|p| p.quiet(chrono::Utc::now()))
    };

    // A no-op restore (never archived) and a failed one (missing chat) change nothing.
    assert!(core.workspace.set_chat_archived("plain", false).unwrap());
    assert!(!core.workspace.set_chat_archived("missing", false).unwrap());
    assert!(quiet(&plain));
    // A restore whose ownership check fails changes nothing either.
    let mut moved = core.workspace.chat("plain").unwrap().unwrap();
    core.workspace.set_chat_archived("plain", true).unwrap();
    moved.cwd = Some("/elsewhere".into());
    assert!(
        !core
            .workspace
            .transition_archive(&moved, false, None, None)
            .unwrap()
    );
    assert!(quiet(&plain));
    // Archiving never touches attention; the real restore reopens the thread.
    let expected = core.workspace.chat("plain").unwrap().unwrap();
    assert!(
        core.workspace
            .transition_archive(&expected, false, None, None)
            .unwrap()
    );
    assert!(!quiet(&plain));

    // The coordinator conversation restores its captain, not a thread target.
    core.workspace
        .set_chat_archived(&coordinator, true)
        .unwrap();
    assert!(quiet(&captain));
    core.workspace
        .set_chat_archived(&coordinator, false)
        .unwrap();
    assert!(!quiet(&captain));
    assert_eq!(
        policy(&core, &AttentionTarget::thread(coordinator.as_str())),
        None
    );
    core.shutdown().await;
}

/// A captain hosted on another (offline) device: its coordinator
/// conversation resolves to the stored captain policy, is never accepted as a
/// thread target, and an accepted owner message reopens the captain.
#[tokio::test]
async fn remote_captain_conversations_resolve_to_the_stored_captain() {
    let dir = tempfile::tempdir().unwrap();
    let core = assemble(dir.path());
    let service = core.rpc_service();
    call(
        &service,
        "Mutate",
        json!({"op":"createChat","chatId":"seed","deviceId":core.device_id,"spaceId":"repo"}),
    )
    .await
    .unwrap();
    let mut remote = core.workspace.chat("seed").unwrap().unwrap();
    remote.id = "zapper-z-7-2".into();
    remote.device_id = "home-elsewhere".into();
    core.workspace.import_chat_row(&remote).unwrap();
    let captain = AttentionTarget::Zapper {
        home_device_id: "home-elsewhere".into(),
        zapper_id: "z-7".into(),
    };
    // Unknown captain, no binding, no stored policy: never a thread target.
    assert!(
        call(
            &service,
            "Mutate",
            settle(&AttentionTarget::thread("zapper-z-7-2"), "t")
        )
        .await
        .is_err()
    );
    call(&service, "Mutate", settle(&captain, "c1"))
        .await
        .unwrap();
    // Automated traffic stays quiet; the owner's accepted message reopens.
    call(
        &service,
        "QueueMessage",
        json!({"chatId":"zapper-z-7-2","text":"wake","automated":true,"holdForTurnEnd":true}),
    )
    .await
    .unwrap();
    assert!(policy(&core, &captain).unwrap().quiet(chrono::Utc::now()));
    call(
        &service,
        "QueueMessage",
        json!({"chatId":"zapper-z-7-2","text":"status?","holdForTurnEnd":true}),
    )
    .await
    .unwrap();
    assert!(!policy(&core, &captain).unwrap().quiet(chrono::Utc::now()));
    assert_eq!(
        policy(&core, &AttentionTarget::thread("zapper-z-7-2")),
        None
    );
    core.shutdown().await;
}

/// Bindings come only from trusted engine records and only for existing
/// conversations; deleting the conversation or the captain drops them.
#[tokio::test]
async fn zapper_bindings_are_projected_for_existing_conversations_and_cleaned_up() {
    let dir = tempfile::tempdir().unwrap();
    let core = assemble(dir.path());
    let service = core.rpc_service();
    let create = json!({"commandId":"create","zapperId":"release","expectedRevision":null,"action":{"type":"create","config":{"name":"Release","purpose":"Coordinate","homeDeviceId":core.device_id,"repositories":[],"coordinatorModel":{"harness":"mock","model":null},"workerDeviceId":core.device_id,"maxConcurrentWorkers":1,"maxFollowups":3}}});
    call(&service, "ZapperCommand", create).await.unwrap();
    let coordinator = core.zappers.get("release").unwrap().coordinator_chat_id;
    let links = core.zappers.attention_bindings().unwrap();
    assert!(links.iter().any(|b| b.chat_id == coordinator
        && b.role == zuse_protocol::ZapperRole::Captain
        && b.zapper_id == "release"));
    let ghost = zuse_protocol::ZapperBinding {
        chat_id: "not-a-chat".into(),
        home_device_id: core.device_id.clone(),
        zapper_id: "release".into(),
        role: zuse_protocol::ZapperRole::Worker,
    };
    let mut all = links.clone();
    all.push(ghost);
    core.workspace.sync_zapper_bindings(&all);
    let state = core.workspace.sidebar_preferences_snapshot();
    assert!(
        state
            .zapper_bindings
            .iter()
            .any(|b| b.chat_id == coordinator)
    );
    assert!(
        !state
            .zapper_bindings
            .iter()
            .any(|b| b.chat_id == "not-a-chat")
    );
    // A steady catalog writes nothing more.
    let revision = state.revision;
    core.workspace.sync_zapper_bindings(&all);
    assert_eq!(
        core.workspace.sidebar_preferences_snapshot().revision,
        revision
    );

    let delete = json!({"commandId":"delete","zapperId":"release","expectedRevision":null,"action":{"type":"delete"}});
    call(&service, "ZapperCommand", delete).await.unwrap();
    assert!(
        core.workspace
            .sidebar_preferences_snapshot()
            .zapper_bindings
            .is_empty()
    );
    core.shutdown().await;
}

/// Cloud attention targets need scoped catalog evidence. A local profile has
/// no cloud identity, so nothing is written.
#[tokio::test]
async fn cloud_targets_without_account_evidence_are_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let core = assemble(dir.path());
    let service = core.rpc_service();
    let target = AttentionTarget::CloudWorkspace {
        workspace_id: "ws-unknown".into(),
    };
    assert!(
        call(&service, "Mutate", settle(&target, "w1"))
            .await
            .is_err()
    );
    assert_eq!(policy(&core, &target), None);
    core.shutdown().await;
}

#[tokio::test]
async fn cloud_catalog_evidence_is_scoped_and_unavailable_is_actionable() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let listed = |account: &str, org: Option<&str>, ids: &[&str]| {
        json!({"accountId":account,"organizationId":org,
            "workspaces": ids.iter().map(|id| json!({"workspaceId":id})).collect::<Vec<_>>()})
    };
    let fresh_reads = AtomicUsize::new(0);
    // Saved provisional membership suffices; no fresh read is needed.
    let saved = listed("acct", Some("org"), &["w"]);
    let mut saved_provisional = saved.clone();
    saved_provisional["provisional"] = json!(true);
    confirm_cloud_catalog("w", Some("acct"), Some("org"), |cache| {
        let value = saved_provisional.clone();
        if !cache {
            fresh_reads.fetch_add(1, Ordering::SeqCst);
        }
        async move { Ok(value) }
    })
    .await
    .unwrap();
    assert_eq!(fresh_reads.load(Ordering::SeqCst), 0);

    // A miss is inconclusive: the fresh catalog decides.
    let miss = json!({"accountId":"acct","organizationId":"org","cacheMiss":true});
    let fresh = listed("acct", Some("org"), &["w"]);
    confirm_cloud_catalog("w", Some("acct"), Some("org"), |cache| {
        let value = if cache { miss.clone() } else { fresh.clone() };
        async move { Ok(value) }
    })
    .await
    .unwrap();

    // Another scope's catalog is no evidence, and an unlisted id is refused.
    let other_scope = listed("acct", None, &["w"]);
    let refused = confirm_cloud_catalog("w", Some("acct"), Some("org"), |_| {
        let value = other_scope.clone();
        async move { Ok(value) }
    })
    .await
    .unwrap_err();
    assert!(matches!(refused, RpcError::BadParams(_)), "{refused:?}");

    // Offline with no saved evidence: an actionable unavailable error.
    let unavailable = confirm_cloud_catalog("w", Some("acct"), Some("org"), |cache| {
        let value = miss.clone();
        async move {
            if cache {
                Ok(value)
            } else {
                Err(RpcError::Failed("offline".into()))
            }
        }
    })
    .await
    .unwrap_err();
    assert!(
        matches!(&unavailable, RpcError::Failed(m) if m.contains("try again")),
        "{unavailable:?}"
    );
    // Signed out: nothing to check against.
    assert!(
        confirm_cloud_catalog("w", None, None, |_| async { Ok(json!({})) })
            .await
            .is_err()
    );
}

/// A snooze with the chooser's observed urgent markers (the browser's wire
/// shape) is stored exactly as submitted, without any acceptance-time stamp;
/// the identical resend after a lost reply is acknowledged as a no-op, and
/// the same id with different markers conflicts.
#[tokio::test]
async fn observed_urgency_markers_pass_through_unchanged_and_identify_retries() {
    let dir = tempfile::tempdir().unwrap();
    let core = assemble(dir.path());
    let service = core.rpc_service();
    call(
        &service,
        "Mutate",
        json!({"op":"createChat","chatId":"root","deviceId":core.device_id,"spaceId":"repo"}),
    )
    .await
    .unwrap();
    let thread = json!({"kind":"thread","threadId":"root"});
    let target = AttentionTarget::thread("root");
    let until = "2999-01-01T00:00:00Z";
    let snooze = |seen: serde_json::Value| json!({"mode":"snoozed","changeId":"n1","until":until,"seenUrgent":seen});
    let seen = json!({"host-a":"2026-12-01T00:01:40.000Z","host-b":null});
    let request = change(thread.clone(), snooze(seen.clone()), None);
    call(&service, "Mutate", request.clone()).await.unwrap();
    let stored = policy(&core, &target).unwrap();
    assert_eq!(
        serde_json::to_value(&stored).unwrap()["seenUrgent"],
        json!({"host-a":"2026-12-01T00:01:40Z","host-b":null})
    );
    assert!(matches!(
        stored,
        AttentionPolicy::Snoozed { since: None, .. }
    ));
    // The reply was lost; the request is resent unchanged (after-expiry
    // retries are covered with an injected clock in the registry tests).
    call(&service, "Mutate", request).await.unwrap();
    assert_eq!(policy(&core, &target), Some(stored));
    let reused = change(
        thread,
        snooze(json!({"host-a":"2026-12-01T00:02:00.000Z"})),
        Some("n1"),
    );
    let error = call(&service, "Mutate", reused).await.unwrap_err();
    assert!(
        matches!(&error, RpcError::Capability(code) if code == ATTENTION_CONFLICT),
        "{error:?}"
    );
}
