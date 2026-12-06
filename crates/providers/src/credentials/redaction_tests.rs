use super::redaction::*;
use crate::*;
use std::sync::Arc;
#[test]
fn secrets_filter_split_rotated_escaped_and_operational_input_boundaries() {
    let secrets = Arc::new(Secrets::default());
    secrets.record("old-token").unwrap();
    secrets.record("new\n\"token").unwrap();
    secrets.record("x").unwrap();
    let mut text = Text::new(secrets.clone());
    let mut bytes = text.push(b"before old-");
    bytes.extend(text.push(b"token after"));
    bytes.extend(text.finish());
    assert_eq!(String::from_utf8(bytes).unwrap(), "before [redacted] after");
    assert!(!secrets.mask("new\\n\\\"token").contains("token"));
    let mut events = Events::new(secrets.clone());
    let mut out = events.push(AgentEvent::TextDelta {
        text: "old-".into(),
    });
    out.extend(events.push(AgentEvent::TextDelta {
        text: "token".into(),
    }));
    out.extend(events.finish());
    let rendered = serde_json::to_string(&out).unwrap();
    assert!(!rendered.contains("old-token"));
    assert!(rendered.contains("[redacted]"));
    let mut questions = vec![UserInputQuestion {
        id: "question".into(),
        multi_select: false,
        multiline: false,
        header: "old-token".into(),
        question: "safe".into(),
        options: vec!["answer".into()],
        prefill: None,
        approval_prompt: None,
        approval: None,
    }];
    assert!(secrets.questions(&mut questions));
    assert_eq!(questions[0].options[0], "answer");
    questions[0].options.push("old-token".into());
    assert!(!secrets.questions(&mut questions));
    assert_eq!(questions[0].options[1], "old-token");
}

#[test]
fn secret_filter_preserves_retry_and_catalog_error_classification() {
    let secrets = Arc::new(Secrets::default());
    secrets.record("credential").unwrap();
    let error = secrets.error(HarnessError::Io(std::io::Error::new(
        std::io::ErrorKind::TimedOut,
        "credential",
    )));
    assert!(matches!(&error,HarnessError::Io(error) if error.kind()==std::io::ErrorKind::TimedOut));
    assert!(!error.to_string().contains("credential"));
    let error = secrets.error(HarnessError::Discovery(crate::CatalogFailure {
        code: crate::CatalogFailureCode::AuthRequired,
        message: "credential".into(),
    }));
    assert_eq!(
        crate::CatalogFailure::classify(&error),
        crate::CatalogFailureCode::AuthRequired
    );
    assert!(!error.to_string().contains("credential"));
}

/// A cloud computer stays up for days and gets a fresh GitHub token about
/// once a minute while a pull request is open. Each expires on its own, so the
/// filter must never fill up and refuse the next one (which broke `git push`
/// and `gh` on a long-lived computer until its runtime restarted).
#[test]
fn expiring_secrets_make_room_and_never_fill_a_long_lived_filter() {
    let secrets = Secrets::default();
    secrets.record_for_test("agent-key", None, 0).unwrap();
    let hour = 3_600_000;
    for minute in 0..3_000i64 {
        let now = minute * 60_000;
        secrets
            .record_for_test(&format!("ghu_token{minute:06}"), Some(now + 8 * hour), now)
            .unwrap_or_else(|error| panic!("minute {minute}: {error}"));
    }
    // Only the last eight hours of tokens, plus the lifetime value, remain.
    assert_eq!(secrets.len(), 8 * 60 + 1);
    let secrets = Arc::new(secrets);
    assert!(secrets.mask("key agent-key").contains("[redacted]"));
    assert!(!secrets.mask("ghu_token002999").contains("ghu_token"));

    // Values without a deadline still fill it, and it says so.
    let lifetime = Secrets::default();
    for index in 0..MAX_SECRETS {
        lifetime
            .record_for_test(&format!("forever-{index}"), None, 0)
            .unwrap();
    }
    assert!(lifetime.record_for_test("one-more", None, 0).is_err());
    // Recording a value already held never needs room.
    lifetime.record_for_test("forever-7", Some(1), 0).unwrap();
    assert!(lifetime.record_for_test("one-more", None, 10).is_err());

    // An expiring value seen again stays hidden for the longer deadline, and
    // one recorded for good is never dropped.
    let renewed = Secrets::default();
    renewed.record_for_test("same", Some(100), 0).unwrap();
    renewed.record_for_test("same", Some(500), 0).unwrap();
    renewed.record_for_test("other", None, 200).unwrap();
    assert_eq!(renewed.len(), 2);
    renewed.record_for_test("kept", Some(100), 0).unwrap();
    renewed.record_for_test("same", None, 0).unwrap();
    renewed.record_for_test("later", None, 10_000).unwrap();
    assert_eq!(renewed.len(), 3);
}
