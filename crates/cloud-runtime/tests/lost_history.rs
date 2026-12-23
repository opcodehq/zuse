#![cfg(feature = "engine")]
//! INVARIANT KILL-13: a computer whose chat never reached its disk starts
//! again, and the chat says what happened.

use serde_json::json;
use std::{path::Path, sync::Arc};
use zuse_cloud_runtime::lifecycle;
use zuse_engine::{EngineCore, EngineProfile, HarnessRegistry};
use zuse_protocol::{HarnessId, cloud::CloudRuntimeBootstrap};

fn core(root: &Path) -> EngineCore {
    EngineCore::assemble_with_profile(
        EngineProfile::legacy_personal(root, "owner")
            .with_durable_command_commits()
            .with_managed_recovery(),
        Arc::new(HarnessRegistry::new()),
        HarnessId::Mock,
        None,
    )
    .unwrap()
}

fn boot(session: &str) -> CloudRuntimeBootstrap {
    serde_json::from_value(json!({
        "workspaceId":"task","zuseAccountId":"owner","chatId":"chat","initialSessionId":session,
        "runtimeCredential":"synthetic","runtimeGeneration":1,"gatewayEpoch":1,
        "runtimeCredentialExpiresAt":9007199254740000i64,"gatewayUrl":"wss://fixture.invalid",
        "gatewayProtocol":"fixture","sealedTranscriptKey":"synthetic"
    }))
    .unwrap()
}

fn note(core: &EngineCore, session: &str) -> String {
    let handle = core.chat_runtime.reopen(session).unwrap();
    let entries = handle.doc().read_entries().unwrap();
    entries
        .iter()
        .flat_map(|entry| &entry.parts)
        .find_map(|part| match part {
            zuse_doc::MessagePart::Error { message, .. } => Some(message.clone()),
            _ => None,
        })
        .unwrap()
}

fn notes(core: &EngineCore, session: &str) -> usize {
    let handle = core.chat_runtime.reopen(session).unwrap();
    handle
        .doc()
        .read_entries()
        .unwrap()
        .iter()
        .flat_map(|entry| &entry.parts)
        .filter(|part| matches!(part, zuse_doc::MessagePart::Error { .. }))
        .count()
}

#[tokio::test]
async fn a_chat_missing_from_the_disk_is_restored_and_says_so() {
    for session in ["chat", "conversation"] {
        let dir = tempfile::tempdir().unwrap();
        let boot = boot(session);
        let config = json!({"harness":"mock","model":"fixture","sandbox":"workspace-write"});
        {
            let core = core(dir.path());
            assert!(lifecycle::history_missing(&core, &boot).unwrap());
            assert!(lifecycle::reopen_conversations(&core, &boot).is_err());
            lifecycle::restore_lost_history(&core, &boot, dir.path(), config.clone())
                .await
                .unwrap();
            assert!(!lifecycle::history_missing(&core, &boot).unwrap());
            assert!(
                lifecycle::reopen_conversations(&core, &boot)
                    .unwrap()
                    .contains(&session.to_owned())
            );
            assert_eq!(notes(&core, session), 1);
            // Nothing here knows whether the first message ran or still waits
            // on the server, so the note claims neither.
            let note = note(&core, session);
            assert!(note.contains("still on its way"), "{note}");
            assert!(!note.contains("messages from before then are missing"));
            // Killed again at once: no shutdown, no debounced save.
        }
        let core = core(dir.path());
        assert!(!lifecycle::history_missing(&core, &boot).unwrap());
        assert_eq!(notes(&core, session), 1, "said once");
        core.shutdown().await;
    }
}
