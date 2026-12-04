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
fn event() -> AutomationDispatch {
    AutomationDispatch {
        automation_id: "a".into(),
        event_id: "event-1".into(),
        source: "slack".into(),
        prompt: "ERROR in checkout".into(),
        context: [
            ("event".into(), "message".into()),
            ("channelId".into(), "C123".into()),
        ]
        .into(),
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
fn slack_filters_require_each_configured_dimension() {
    let trigger = slack();
    let mut e = event();
    assert!(matches_triggers(&[trigger.clone()], &e));
    e.context.insert("channelId".into(), "C456".into());
    assert!(!matches_triggers(&[trigger.clone()], &e));
    e.context.insert("channelId".into(), "C123".into());
    e.context.insert("botId".into(), "B123".into());
    assert!(!matches_triggers(&[trigger.clone()], &e));
    let mut bot = trigger;
    if let AutomationTrigger::Slack {
        include_bot_messages,
        bot_ids,
        ..
    } = &mut bot
    {
        *include_bot_messages = true;
        *bot_ids = vec!["B123".into()];
    }
    assert!(matches_triggers(&[bot.clone()], &e));
    e.context.insert("botId".into(), "B456".into());
    assert!(!matches_triggers(&[bot], &e));
}
#[test]
fn alerts_only_excludes_resolution_and_status_notifications() {
    for text in [
        "🚨 *Spike detected in error: CheckoutFailed*",
        "Error detected in production\nstack trace",
    ] {
        assert!(actionable_alert(text), "{text}");
    }
    for text in [
        "Deployment completed",
        "Resolved: checkout error",
        "🚨 Spike detected in error\n✅ Incident resolved",
        "Spike detected in error\nRecovered",
        "We noticed spike detected in error in the logs",
    ] {
        assert!(!actionable_alert(text), "{text}");
    }
    assert!(!actionable_alert("Error detected in productionsomething"));
}
#[test]
fn alert_triage_requires_explicit_channel_bot_and_opt_in() {
    let mut trigger = slack();
    if let AutomationTrigger::Slack { alerts_only, .. } = &mut trigger {
        *alerts_only = true;
    }
    assert!(validate_triggers(&[trigger.clone()]).is_err());
    if let AutomationTrigger::Slack {
        include_bot_messages,
        bot_ids,
        ..
    } = &mut trigger
    {
        *include_bot_messages = true;
        *bot_ids = vec!["B123".into()];
    }
    assert!(validate_triggers(&[trigger.clone()]).is_ok());
    let mut e = event();
    e.prompt = "🚨 Error detected in production".into();
    e.context.insert("botId".into(), "B123".into());
    assert!(matches_triggers(&[trigger.clone()], &e));
    e.prompt.push_str("\nResolved: no longer firing");
    assert!(!matches_triggers(&[trigger], &e));
}
#[test]
fn github_repository_matching_is_case_insensitive_but_actions_are_exact() {
    let trigger = AutomationTrigger::Github {
        events: vec!["issues".into()],
        repositories: vec!["Owner/Repository".into()],
        actions: vec!["opened".into()],
    };
    let mut e = event();
    e.source = "github".into();
    e.context = [
        ("event".into(), "issues".into()),
        ("repository".into(), "owner/repository".into()),
        ("action".into(), "opened".into()),
    ]
    .into();
    assert!(matches_triggers(&[trigger.clone()], &e));
    e.context.insert("action".into(), "edited".into());
    assert!(!matches_triggers(&[trigger], &e));
}
#[test]
fn slack_text_extracts_block_kit_without_private_urls_or_token_metadata() {
    let value = json!({"text":"Error", "blocks":[{"type":"section","text":{"type":"mrkdwn","text":"Error"},"fields":[{"text":"stack trace"}],"url":"MUST_NOT_IMPORT"}],"attachments":[{"title":"Details","fallback":"details body","url_private":"SECRET_URL","token":"SECRET_TOKEN"}]});
    assert_eq!(
        slack_text(&value),
        "Error\nstack trace\nDetails\ndetails body"
    );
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
fn bounded_text_never_splits_utf8_and_respects_exact_byte_limits() {
    assert_eq!(bounded_text("a😀b", 5), "a😀");
    assert_eq!(bounded_text("a😀b", 4), "a");
    assert_eq!(bounded_text("é", 1), "");
    assert_eq!(bounded_text("é", 2), "é");
    assert_eq!(bounded_text("abc", 0), "");
}
#[test]
fn registration_and_host_use_the_same_trigger_validation() {
    for trigger in [
        AutomationTrigger::Github {
            events: vec!["invalid".into()],
            repositories: vec![],
            actions: vec![],
        },
        AutomationTrigger::Github {
            events: vec!["issues".into()],
            repositories: vec!["../../other".into()],
            actions: vec![],
        },
        AutomationTrigger::Schedule {
            cron: "* * *".into(),
            timezone: "UTC".into(),
            once_at: None,
        },
    ] {
        assert!(validate_triggers(&[trigger.clone()]).is_err());
        assert!(validate_config(&config(trigger)).is_err());
    }
    let mut t = slack();
    if let AutomationTrigger::Slack { channel_ids, .. } = &mut t {
        *channel_ids = vec!["not-a-channel".into()]
    };
    assert!(validate_triggers(&[t]).is_err());
    assert!(validate_triggers(&[]).is_err());
    assert!(validate_triggers(&vec![AutomationTrigger::Manual {}; 21]).is_err());
}
#[test]
fn notifications_are_explicit_bounded_destinations() {
    for destination in ["C123", "G123", "T123/C123"] {
        assert!(
            validate_notification(&AutomationNotification {
                channel: NotificationChannel::Slack,
                destination: destination.into()
            })
            .is_ok()
        );
    }
    for destination in [
        "D123",
        "#general",
        "T123/C123/extra",
        "https://evil.test",
        "C123\nAuthorization: token",
    ] {
        assert!(
            validate_notification(&AutomationNotification {
                channel: NotificationChannel::Slack,
                destination: destination.into()
            })
            .is_err()
        );
    }
    for destination in ["owner@example.com", "owner+zuse@example.co.uk"] {
        assert!(
            validate_notification(&AutomationNotification {
                channel: NotificationChannel::Email,
                destination: destination.into()
            })
            .is_ok()
        );
    }
    for destination in [
        "bad",
        "<owner@example.com>",
        "owner@example..com",
        "owner@.com",
        "a\nb@example.com",
    ] {
        assert!(
            validate_notification(&AutomationNotification {
                channel: NotificationChannel::Email,
                destination: destination.into()
            })
            .is_err()
        );
    }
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
fn all_legacy_templates_are_present_and_better_stack_requires_setup() {
    let values = templates();
    let array = values.as_array().unwrap();
    assert!(array.len() >= 17);
    for id in [
        "slack-bug-triage",
        "slack-support",
        "pylon-bugs",
        "support-escalation",
        "slack-alerts",
        "sentry-daily",
        "daily-errors",
        "capacity-planning",
        "ci-failures",
        "github-issue-fix",
        "dependency-update",
        "weekly-changelog",
        "security-scan",
        "weekly-code-scan",
        "snapshot-health",
        "project-summary",
    ] {
        assert!(array.iter().any(|t| t["id"] == id), "{id}");
    }
    for template in array {
        let trigger: AutomationTrigger =
            serde_json::from_value(template["trigger"].clone()).unwrap();
        let mut c = config(trigger);
        c.action = serde_json::from_value(template["action"].clone()).unwrap();
        c.prompt = template["prompt"].as_str().unwrap().into();
        if template["id"] == "better-stack-triage" {
            assert!(validate_config(&c).is_err());
        } else {
            validate_config(&c).unwrap();
        }
    }
}
#[test]
fn triage_and_event_bounds_do_not_silently_broaden_policy() {
    let mut c = config(AutomationTrigger::Webhook {});
    c.action = AutomationAction::AutoTriage;
    assert!(validate_config(&c).is_err());
    c.triggers = vec![slack()];
    assert!(validate_config(&c).is_ok());
    let mut e = event();
    e.source = "arbitrary".into();
    assert!(validate_event(&e).is_err());
    e.source = "slack".into();
    e.context.insert("".into(), "bad".into());
    assert!(validate_event(&e).is_err());
    e.context.remove("");
    e.prompt = "x".repeat(60_001);
    assert!(validate_event(&e).is_err());
    e.prompt = "x".repeat(60_000);
    assert!(validate_event(&e).is_ok());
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
fn unsupported_agent_policies_are_rejected_not_dropped() {
    let mut value = serde_json::to_value(config(AutomationTrigger::Manual {})).unwrap();
    value["agent"]["networkAccess"] = json!(false);
    let error = serde_json::from_value::<AutomationConfig>(value).unwrap_err();
    assert!(error.to_string().contains("networkAccess"), "{error}");
}
