//! An Intern's computer is created like any other: the purpose marks it, and
//! sizes follow the same plan rules.
use super::*;

fn body(purpose: Option<&str>, size: Option<&str>) -> CreateWorkspace {
    serde_json::from_value(json!({
        "projectId": "project",
        "providerId": "boxd",
        "baseRef": "main",
        "agent": "claude",
        "model": "fixture",
        "idempotencyKey": "key",
        "purpose": purpose,
        "sizeId": size,
    }))
    .unwrap()
}

#[test]
fn intern_is_a_known_purpose_with_no_size_of_its_own() {
    assert!(validate(&body(Some("zapper"), None)).is_ok());
    assert!(validate(&body(Some("zapper"), Some("default"))).is_ok());
    assert_eq!(
        validate(&body(Some("helper"), None)).unwrap_err().code,
        "invalid_cloud_workspace_purpose"
    );
}

/// A create command as the server seals it (its canonical wire form).
fn intern_command(action: zuse_protocol::interns::InternAction) -> Value {
    let command = json!({"commandId": "create-1", "zapperId": "captain", "action": action});
    serde_json::to_value(zuse_protocol::interns::parse_command(command).unwrap()).unwrap()
}

fn create_action(harness: &str, model: &str) -> zuse_protocol::interns::InternAction {
    let config: zuse_protocol::interns::InternConfig = serde_json::from_value(json!({
        "name": "Captain",
        "purpose": "Ship it",
        "homeDeviceId": "",
        "workerDeviceId": "",
        "repositories": [],
        "coordinatorModel": {"harness": harness, "model": model},
        "maxConcurrentWorkers": 4,
        "maxFollowups": 3,
    }))
    .unwrap();
    zuse_protocol::interns::InternAction::Create { config }
}

fn launch(purpose: Option<&str>, agent: &str, model: &str, command: Value) -> CreateWorkspace {
    serde_json::from_value(json!({
        "projectId": "project",
        "providerId": "boxd",
        "baseRef": "main",
        "agent": agent,
        "model": model,
        "idempotencyKey": "zapper:captain",
        "purpose": purpose,
        "zapper": command,
    }))
    .unwrap()
}

#[test]
fn a_intern_computer_seals_its_own_intern() {
    let command = intern_command(create_action("claude-code", "claude-opus-5-5"));
    let cli = launch(
        Some("zapper"),
        "claude-code",
        "claude-opus-5-5",
        command.clone(),
    );
    let sealed = intern_launch(&cli, true).unwrap().unwrap();
    // Sealed with the field names older runtimes parse.
    assert_eq!(sealed["zapperId"], "captain");
    assert!(sealed.get("internId").is_none());
    assert_eq!(
        sealed,
        zuse_protocol::interns::legacy::to_legacy_params(command)
    );
    // Native subscription models run on Zuse's own harness, paid by Codex.
    let native = intern_command(create_action("zuse", "chatgpt/gpt-6.1-sol"));
    let gpt = launch(
        Some("zapper"),
        "codex",
        "chatgpt/gpt-6.1-sol",
        native.clone(),
    );
    assert_eq!(
        intern_launch(&gpt, true).unwrap(),
        Some(zuse_protocol::interns::legacy::to_legacy_params(native))
    );
    // No Intern, nothing sealed.
    assert_eq!(
        intern_launch(&body(Some("zapper"), None), true).unwrap(),
        None
    );
}

#[test]
fn only_a_new_intern_on_its_own_computer_and_model_is_sealed() {
    let refused =
        |body: CreateWorkspace, intern: bool| intern_launch(&body, intern).unwrap_err().code;
    let command = intern_command(create_action("claude-code", "claude-opus-5-5"));
    assert_eq!(
        refused(
            launch(None, "claude-code", "claude-opus-5-5", command.clone()),
            false
        ),
        "zapper_launch_requires_zapper_computer"
    );
    assert_eq!(
        refused(
            launch(
                Some("zapper"),
                "claude-code",
                "claude-opus-5-5",
                intern_command(zuse_protocol::interns::InternAction::Delete),
            ),
            true
        ),
        "intern_launch_requires_create"
    );
    assert_eq!(
        refused(
            launch(Some("zapper"), "codex", "gpt-6.1-sol", command.clone()),
            true
        ),
        "intern_launch_model_mismatch"
    );
    let mut nameless = command;
    // Whichever name the command was written with, an empty id is refused.
    let object = nameless.as_object_mut().unwrap();
    object.remove("internId");
    object.insert("zapperId".into(), json!(""));
    assert_eq!(
        refused(
            launch(Some("zapper"), "claude-code", "claude-opus-5-5", nameless),
            true
        ),
        "intern_launch_ids_required"
    );
}

/// Every entry point reaches the same admission; only whether the server
/// brokers the agent's access decides how it starts, so a credit model is
/// never on a slower path.
#[test]
fn every_brokered_managed_start_runs_alongside_checkout() {
    assert!(starts_alongside_checkout(true, true, true));
    assert!(!starts_alongside_checkout(false, true, true));
    assert!(!starts_alongside_checkout(true, false, true));
    assert!(!starts_alongside_checkout(true, true, false));
}

/// A thread an Intern delegates is named for its task: the header that tells
/// its agent where the task came from never becomes its title.
#[test]
fn a_delegated_thread_is_named_for_its_task() {
    let prompt = zuse_protocol::presentation::intern_threads::delegated_prompt(
        "w1",
        "s1",
        "Audit the sitemap\nmore",
    );
    assert_eq!(
        launch_title(Some(&prompt), "zuse/branch"),
        "Audit the sitemap"
    );
    assert_eq!(launch_title(Some("Fix login"), "zuse/branch"), "Fix login");
}
