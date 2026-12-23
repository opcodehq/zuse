use super::*;
use serde_json::json;
use zuse_protocol::{ChatConfig, HarnessId, SandboxLevel};
fn slack() -> AutomationTrigger {
    AutomationTrigger::Slack {
        events: vec!["message".into()],
        channel_ids: vec!["C123".into()],
        keywords: vec!["error".into()],
        include_bot_messages: false,
        bot_ids: vec![],
        alerts_only: false,
    }
}
fn config(trigger: AutomationTrigger) -> AutomationConfig {
    AutomationConfig {
        project_id: "project".into(),
        name: "Review".into(),
        description: String::new(),
        enabled: true,
        triggers: vec![trigger],
        action: AutomationAction::NewSession,
        session_id: None,
        intern_id: None,
        worktree: false,
        reuse_session: false,
        prompt: "Review this project".into(),
        agent: ChatConfig {
            plan: false,
            harness: HarnessId::Mock,
            model: None,
            reasoning: None,
            model_options: Default::default(),
            sandbox: SandboxLevel::WorkspaceWrite,
        },
        queue: Default::default(),
        rate_limit: Default::default(),
        notifications: vec![],
        cloud_machine: None,
        only_when_new: false,
        spend_limit: None,
    }
}
#[test]
fn provider_signatures_match_independent_python_utf8_fixtures() {
    let fixture: serde_json::Value =
        serde_json::from_str(include_str!("signature-fixture.json")).unwrap();
    let secret = fixture["secret"].as_str().unwrap();
    let stamp = fixture["timestamp"].as_str().unwrap();
    let body = fixture["body"].as_str().unwrap().as_bytes();
    let now = stamp.parse::<i64>().unwrap() * 1000;
    assert!(signatures::slack(
        secret,
        stamp,
        fixture["slack_signature"].as_str().unwrap(),
        body,
        now
    ));
    assert!(signatures::github(
        secret,
        fixture["github_signature"].as_str().unwrap(),
        body
    ));
    assert!(!signatures::slack(
        secret,
        stamp,
        fixture["slack_signature"].as_str().unwrap(),
        b"changed",
        now
    ));
    assert!(!signatures::github(
        "other-secret",
        fixture["github_signature"].as_str().unwrap(),
        body
    ));
    assert!(!signatures::slack(
        secret,
        stamp,
        fixture["slack_signature"].as_str().unwrap(),
        body,
        now + 300_001
    ));
    assert!(!signatures::slack(
        secret,
        stamp,
        fixture["slack_signature"].as_str().unwrap(),
        body,
        now - 300_001
    ));
}
#[test]
fn signatures_reject_malformed_unicode_and_overflow_without_panicking() {
    for tail in [
        "é".repeat(32),
        "💥".repeat(16),
        "g".repeat(64),
        String::new(),
        "f".repeat(63),
        "f".repeat(65),
    ] {
        assert!(!signatures::github(
            "secret",
            &format!("sha256={tail}"),
            b"body"
        ));
        assert!(!signatures::slack(
            "secret",
            "1800000000",
            &format!("v0={tail}"),
            b"body",
            1_800_000_000_000
        ));
    }
    for stamp in ["-1", "9223372036854775807", "18446744073709551615", "a", ""] {
        assert!(!signatures::slack("secret", stamp, "v0=", b"body", 0));
    }
    assert!(!signatures::github(
        "",
        "sha256=0000000000000000000000000000000000000000000000000000000000000000",
        b"body"
    ));
}
#[test]
fn github_verification_matches_rfc4231_sha256_vector() {
    assert!(signatures::github(
        &"\u{b}".repeat(20),
        "sha256=b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7",
        b"Hi There"
    ));
}
#[test]
fn slack_extraction_bounds_utf8_bytes_depth_and_fanout() {
    let text = slack_text(&json!({"text":"😀".repeat(40_000),"blocks":[{"text":"more"}]}));
    assert!(text.len() <= 60_000);
    assert!(text.ends_with('😀'));
    let mut nested = json!({"text":"too deep"});
    for _ in 0..10 {
        nested = json!({"elements":[nested]});
    }
    assert_eq!(slack_text(&json!({"blocks":[nested]})), "");
    let text = slack_text(
        &json!({"blocks":(0..120).map(|i|json!({"text":format!("row-{i}")})).collect::<Vec<_>>()}),
    );
    assert!(text.contains("row-99"));
    assert!(!text.contains("row-100"));
}
#[test]
fn old_saved_definitions_receive_additive_defaults_and_unknown_policies_are_rejected() {
    let mut value = serde_json::to_value(config(slack())).unwrap();
    let map = value.as_object_mut().unwrap();
    map.remove("cloudMachine");
    map.remove("notifications");
    let t = value["triggers"][0].as_object_mut().unwrap();
    t.remove("botIds");
    t.remove("alertsOnly");
    let restored: AutomationConfig = serde_json::from_value(value.clone()).unwrap();
    assert!(restored.notifications.is_empty());
    assert!(restored.cloud_machine.is_none());
    assert!(validate_config(&restored).is_ok());
    value["spendLimitUsd"] = json!(1);
    assert!(serde_json::from_value::<AutomationConfig>(value).is_err());
}
#[test]
fn legacy_read_only_automation_keeps_plan_mode_on_upgrade() {
    let mut value = serde_json::to_value(config(AutomationTrigger::Manual {})).unwrap();
    value["agent"]["sandbox"] = json!("read-only");
    value["agent"].as_object_mut().unwrap().remove("plan");
    let restored: AutomationConfig = serde_json::from_value(value).unwrap();
    assert!(restored.agent.plan);
    assert_eq!(restored.agent.sandbox, SandboxLevel::WorkspaceWrite);
}

#[test]
fn a_spend_limit_is_an_amount_for_runs_on_this_computer() {
    let limit = |per_run_micros, per_day_micros| {
        Some(AutomationSpendLimit {
            per_run_micros,
            per_day_micros,
        })
    };
    let mut c = config(AutomationTrigger::Manual {});
    assert!(
        serde_json::to_value(&c)
            .unwrap()
            .get("spendLimit")
            .is_none()
    );
    c.spend_limit = limit(Some(2_000_000), None);
    validate_config(&c).unwrap();
    for wrong in [limit(Some(0), None), limit(None, Some(-1))] {
        c.spend_limit = wrong;
        assert!(validate_config(&c).is_err());
    }
    c.spend_limit = limit(None, Some(6_000_000));
    validate_config(&c).unwrap();
    c.cloud_machine = Some(AutomationCloudMachine {
        project_id: "project".into(),
        provider_id: "boxd".into(),
        base_ref: "main".into(),
    });
    assert!(
        validate_config(&c)
            .unwrap_err()
            .contains("workspace's budgets")
    );
}

#[test]
fn intern_action_requires_a_single_stable_destination() {
    let mut c = config(AutomationTrigger::Manual {});
    assert!(serde_json::to_value(&c).unwrap().get("zapperId").is_none());
    c.action = AutomationAction::Intern;
    assert!(validate_config(&c).is_err());
    c.intern_id = Some("release".into());
    validate_config(&c).unwrap();
    let value = serde_json::to_value(&c).unwrap();
    // Saved and sent under the pre-rename names older engines read.
    assert_eq!(value["action"], "zapper");
    assert_eq!(value["zapperId"], "release");
    c.session_id = Some("old".into());
    assert!(validate_config(&c).is_err());
    c.session_id = None;
    c.worktree = true;
    assert!(validate_config(&c).is_err());
    c.worktree = false;
    c.action = AutomationAction::NewSession;
    assert!(validate_config(&c).is_err());
}
