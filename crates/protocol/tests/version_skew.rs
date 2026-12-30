//! Version skew: messages from a newer build must decode with today's types.
//!
//! The desktop app, the cloud server and each computer's runtime update on
//! their own schedules (`internal-docs/version-skew.md`). Each case here is a
//! message as a newer peer writes it (new fields, new enum values, items this
//! build can't read) decoded with the types this build ships. A failure means
//! a type that crosses a process boundary turned strict again: fix the type
//! (drop `deny_unknown_fields`, add a fallback, read the list with
//! `zuse_protocol::skew::known_items`), don't loosen the case.
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use zuse_protocol::{
    ReasoningLevel, ToolCall,
    cloud::CloudRuntimeMode,
    cloud_auth::SealedProviderGrant,
    cloud_billing::{BillingSummary, MemberLimit, plans::PlanCatalog},
    cloud_catalog::CloudAgentCatalog,
    cloud_commands::{AcknowledgmentState, CloudSessionCommand, RuntimeAcknowledgment},
    cloud_computers::{ComputerSize, MachineFile, MachineSkill},
    cloud_harness_updates::HarnessOutcome,
    cloud_previews::AccessScope,
    cloud_runtime_updates::{ComputerUpdates, Urgency},
    cloud_task_commands::{BackgroundWork, Progress},
    intern_relay::{Call, Page, Reply},
    workspace_agreement::WorkspaceAgreement,
};

fn fixture(name: &str) -> Value {
    let path = format!("{}/fixtures/skew/{name}", env!("CARGO_MANIFEST_DIR"));
    serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap()
}

fn decode<T: DeserializeOwned>(value: Value) -> T {
    match serde_json::from_value(value) {
        Ok(decoded) => decoded,
        Err(error) => panic!(
            "{} no longer reads a newer peer's message: {error}",
            std::any::type_name::<T>()
        ),
    }
}

/// Server one release ahead, runtime behind: the command still runs, the
/// level and agent the runtime can't read are left out of its catalog.
#[test]
fn a_runtime_reads_a_newer_servers_run_command() {
    let command: CloudSessionCommand = decode(fixture("session-command.json"));
    assert_eq!(command.command_id, "command-1");
    let binding = command.runtime_binding.unwrap();
    assert_eq!(binding.session.unwrap().thread_id, "thread-1");
    let catalog = binding.model_catalog.unwrap();
    assert_eq!(
        catalog.catalogs.keys().collect::<Vec<_>>(),
        ["codex"],
        "an agent this build can't read is left out, the rest kept"
    );
    let models = &catalog.catalogs["codex"].models;
    assert_eq!(models.len(), 1, "an unreadable model is left out");
    assert_eq!(
        models[0].reasoning_levels,
        [
            ReasoningLevel::Low,
            ReasoningLevel::Medium,
            ReasoningLevel::High,
            ReasoningLevel::Persistent
        ]
    );
}

/// An old runtime must always read the update that makes it current, even
/// when the harness half of the answer or the urgency is newer than it.
#[test]
fn a_runtime_reads_a_newer_servers_update_offer() {
    let updates: ComputerUpdates = decode(fixture("computer-updates.json"));
    let directive = updates.runtime.directive.unwrap();
    assert_eq!(directive.update_id, "update-1");
    assert_eq!(directive.urgency, Urgency::Background);
    assert!(updates.harness.directives.is_empty());
    let without_harness: ComputerUpdates = decode(json!({"runtime":{"directive":null}}));
    assert!(without_harness.harness.directives.is_empty());
}

/// Desktop behind the server: billing still shows when the account is on a
/// plan this app has never heard of.
#[test]
fn an_app_reads_a_newer_servers_billing() {
    let summary: BillingSummary = decode(fixture("billing-summary.json"));
    assert!(summary.plan.is_none(), "an unknown plan reads as absent");
    let mut held = fixture("billing-summary.json");
    held["plan"]["planId"] = json!("cloud");
    held["plan"]["holdReason"] = json!("solar-flare");
    let held: BillingSummary = decode(held);
    let plan = held.plan.unwrap();
    assert!(plan.hold_reason.is_none());
    let catalog: PlanCatalog = decode(fixture("plan-catalog.json"));
    assert_eq!(
        catalog.plans.len(),
        1,
        "a plan this app can't sell is left out"
    );
    assert_eq!(catalog.plans[0].offer_id, "cloud-starter-v1");
    assert!(
        catalog.unlimited.is_none(),
        "a server without the add-on sends none"
    );
    let mut addon = fixture("plan-catalog.json");
    addon["unlimited"] = json!({"offerId": "boundless-max-v1", "priceMicros": 209000000, "available": true, "futureAddonField": 1,
        "subscription": {"status": "active", "until": 1, "futureField": true}});
    let read: PlanCatalog = decode(addon.clone());
    assert_eq!(read.unlimited.unwrap().subscription.unwrap().until, 1);
    addon["unlimited"]["subscription"]["status"] = json!("paused-for-lunch");
    let read: PlanCatalog = decode(addon);
    assert_eq!(
        read.plans.len(),
        1,
        "an unknown add-on state hides only the add-on"
    );
    assert!(read.unlimited.is_none());
}

/// The picker's catalog: an agent or level a newer server added is left out.
#[test]
fn an_app_reads_a_newer_servers_agent_catalog() {
    let catalog: CloudAgentCatalog = decode(json!({"providers":[
        {"id":"codex","name":"Codex","defaultModel":"m","models":[{"id":"m","label":"M","reasoningLevels":["high","beyond"]}]},
        {"id":"tomorrows-agent","name":"Tomorrow","defaultModel":"t","models":[]}
    ],"futureField":1}));
    assert_eq!(catalog.providers.len(), 1);
    assert_eq!(
        catalog.providers[0].models[0].reasoning_levels,
        [ReasoningLevel::High]
    );
}

/// Every record a newer peer writes with a field this build doesn't know.
/// Each entry: today's message plus `futureField`.
#[test]
fn records_from_a_newer_peer_read_with_new_fields() {
    fn with_new_field<T: DeserializeOwned>(mut value: Value) {
        value["futureField"] = json!({"added": "later"});
        let _: T = decode(value);
    }
    // Server -> runtime.
    with_new_field::<Call>(
        json!({"commandId":"c","sessionId":"s","method":"InternFiles","params":{}}),
    );
    with_new_field::<SealedProviderGrant>(
        json!({"protocolVersion":1,"requestId":"r","keyThumbprint":"k","authorityIncarnationId":"i","authorityEpoch":1,"wrappedKey":"w","iv":"v","ciphertext":"c","tag":"t"}),
    );
    with_new_field::<AccessScope>(json!({"subjects":["a"],"audience":"aud","issuer":"iss"}));
    with_new_field::<MachineSkill>(json!({"name":"skill","content":"body"}));
    with_new_field::<MachineFile>(json!({"path":"a.txt","content":"body"}));
    // Runtime -> server (a runtime rolled out ahead of a server rollback).
    with_new_field::<Progress>(
        json!({"commandId":"c","fingerprint":"f","storageIncarnationId":"s","revision":1,"state":"running"}),
    );
    with_new_field::<BackgroundWork>(json!({"storageIncarnationId":"s","tasks":1,"quietMs":0}));
    with_new_field::<Reply>(json!({"commandId":"c","result":{}}));
    with_new_field::<Page>(json!({"offset":0,"total":1,"data":"e30"}));
    with_new_field::<RuntimeAcknowledgment>(
        json!({"commandId":"c","leaseToken":"l","fingerprint":"f","state":"applied"}),
    );
    // Server -> app.
    with_new_field::<ComputerSize>(
        json!({"id":"large","label":"Large","vcpus":8,"memoryMib":32768,"diskGib":100}),
    );
    with_new_field::<MemberLimit>(json!({"membershipId":"m","machineMinutes":null}));
    with_new_field::<WorkspaceAgreement>(
        json!({"planId":"partner-v1","name":"Partner","priceMicros":1,"interval":"month","includedMachineMinutes":1,"capabilities":{"ownMachines":true,"byok":true,"hostedCompute":true,"hostedModels":true,"futureCapability":true}}),
    );
}

/// The other direction: a computer asleep for weeks wakes on an old runtime
/// and reports to today's server before it can update. Each case is the
/// exact JSON runtime 0.27.8 (`32bfcb0652bd`, still listed in
/// `infra/cloud/runtime-compat.json`) writes: `null` for absent options and
/// none of the fields added since. A field made required on one of these
/// types fails here; on a live fleet it means old runtimes can't report an
/// update result (the server never records the swap and offers it again
/// forever), can't ask for CLI updates, or can't report a turn. Make the new
/// field optional instead (`version-skew.md` rule 1).
#[test]
fn messages_an_older_runtime_writes_still_read() {
    use zuse_protocol::{
        cloud_harness_updates::{HarnessAttestation, HarnessPoll},
        cloud_runtime_updates::{Outcome, RuntimeAttestation},
        cloud_task_commands::ExecutionState,
    };
    let sha = "a".repeat(64);
    let attestation: RuntimeAttestation = decode(json!({
        "updateId": "update-1",
        "outcome": "rolled-back",
        "sha256": sha,
        "version": "0.27.8+g32bfcb0652bd",
        "capabilities": ["rust-rpc-v1", "rust-runtime-update-v1"],
        "previousSha256": null,
        "errorCode": "runtime_update_rolled_back"
    }));
    assert_eq!(attestation.outcome, Outcome::RolledBack);
    assert_eq!(attestation.capabilities.len(), 2);

    let poll: HarnessPoll = decode(json!({
        "architecture": "x86_64",
        "agents": [
            {"agent": "codex", "adapters": ["codex-app-server-v1"], "current": null},
            {"agent": "claude", "adapters": ["claude-stream-json-v1"],
             "current": {"sha256": null, "version": "2.0.1", "stateFormat": "claude-v1"}}
        ]
    }));
    assert_eq!(
        poll.agents.len(),
        2,
        "every agent an old runtime reports is read"
    );
    assert!(poll.agents[0].current.is_none());
    assert_eq!(poll.agents[1].current.as_ref().unwrap().version, "2.0.1");

    let adopted: HarnessAttestation = decode(json!({
        "updateId": "harness-1",
        "outcome": "adopted",
        "agent": "codex",
        "sha256": sha,
        "version": "0.177.3",
        "previousSha256": null,
        "errorCode": null
    }));
    assert_eq!(adopted.outcome, HarnessOutcome::Adopted);

    let ack: RuntimeAcknowledgment = decode(json!({
        "commandId": "c", "leaseToken": "l", "fingerprint": "f", "state": "applied"
    }));
    assert_eq!(ack.state, AcknowledgmentState::Applied);

    let progress: Progress = decode(json!({
        "commandId": "c",
        "fingerprint": "f",
        "storageIncarnationId": "s",
        "revision": 3,
        "state": "waiting-input",
        "turnId": null,
        "errorCode": null
    }));
    assert!(matches!(progress.state, ExecutionState::WaitingInput));
    assert_eq!(progress.revision, 3);
}

/// Every enum value that crosses a process boundary and has a fallback: a
/// value a newer peer added reads as that fallback instead of failing.
#[test]
fn a_dictation_choice_this_build_cant_read_leaves_the_others() {
    use zuse_protocol::dictation::{DictationOptions, DictationSource};
    let options: DictationOptions = decode(json!({
        "options": [
            {"source": "local", "readiness": {"state": "warming"}},
            {"source": "codex", "readiness": {"state": "ready"}},
        ],
        "words": [{"write": ["Tokio"]}, {"write": "Serde"}],
    }));
    assert_eq!(options.options.len(), 1);
    assert_eq!(options.options[0].source, DictationSource::Codex);
    assert_eq!(options.words.unwrap()[0].write, "Serde");
    // An engine that can't keep words lists none.
    let older: DictationOptions = decode(json!({"options": []}));
    assert_eq!(older.words, None);
}

#[test]
fn enum_values_from_a_newer_peer_read_as_their_fallback() {
    assert_eq!(decode::<Urgency>(json!("someday")), Urgency::Background);
    assert!(matches!(
        decode::<CloudRuntimeMode>(json!("ask-the-moon")),
        CloudRuntimeMode::ApprovalRequired
    ));
    assert!(matches!(
        decode::<CloudRuntimeMode>(json!("full-access")),
        CloudRuntimeMode::FullAccess
    ));
    assert_eq!(decode::<Urgency>(json!("now")), Urgency::Now);
    assert_eq!(
        decode::<AcknowledgmentState>(json!("deferred")),
        AcknowledgmentState::OutcomeUnknown
    );
    assert_eq!(
        decode::<HarnessOutcome>(json!("staged")),
        HarnessOutcome::Failed
    );
    assert_eq!(
        decode::<HarnessOutcome>(json!("adopted")),
        HarnessOutcome::Adopted
    );
    let call: ToolCall = decode(json!({"kind":"teleport","destination":"mars"}));
    assert_eq!(
        call,
        ToolCall::Unknown {
            name: "teleport".into(),
            input: Some(json!({"kind":"teleport","destination":"mars"}))
        }
    );
    // Known kinds still read as themselves and write the same JSON.
    let exec: ToolCall = decode(json!({"kind":"exec","command":"ls"}));
    assert_eq!(
        serde_json::to_value(&exec).unwrap(),
        json!({"kind":"exec","command":"ls"})
    );
}
