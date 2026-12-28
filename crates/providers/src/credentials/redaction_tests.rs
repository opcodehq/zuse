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
        takes_files: false,
    }];
    assert!(secrets.questions(&mut questions));
    assert_eq!(questions[0].options[0], "answer");
    questions[0].options.push("old-token".into());
    assert!(!secrets.questions(&mut questions));
    assert_eq!(questions[0].options[1], "old-token");
}

/// A cloud computer stays up for days and gets a fresh GitHub token about
/// once a minute while a pull request is open. Each expires on its own, so the
/// filter must never fill up and refuse the next one (which broke `git push`
/// and `gh` on a long-lived computer until its runtime restarted).
#[test]
fn expiring_secrets_make_room_and_never_fill_a_long_lived_filter() {
    let secrets = Secrets::default();
    secrets.record_for_test("agent-key-value", None, 0).unwrap();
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
    assert!(secrets.mask("key agent-key-value").contains("[redacted]"));
    assert!(!secrets.mask("ghu_token002999").contains("ghu_token"));

    // Values without a deadline still fill it, and it says so.
    let lifetime = Secrets::default();
    for index in 0..MAX_SECRETS {
        lifetime
            .record_for_test(&format!("forever-{index}"), None, 0)
            .unwrap();
    }
    assert!(lifetime.record_for_test("one-more-value", None, 0).is_err());
    // Recording a value already held never needs room.
    lifetime.record_for_test("forever-7", Some(1), 0).unwrap();
    assert!(
        lifetime
            .record_for_test("one-more-value", None, 10)
            .is_err()
    );

    // An expiring value seen again stays hidden for the longer deadline, and
    // one recorded for good is never dropped.
    let renewed = Secrets::default();
    renewed.record_for_test("same-value", Some(100), 0).unwrap();
    renewed.record_for_test("same-value", Some(500), 0).unwrap();
    renewed.record_for_test("other-value", None, 200).unwrap();
    assert_eq!(renewed.len(), 2);
    renewed.record_for_test("kept-value", Some(100), 0).unwrap();
    renewed.record_for_test("same-value", None, 0).unwrap();
    renewed
        .record_for_test("later-value", None, 10_000)
        .unwrap();
    assert_eq!(renewed.len(), 3);
}

/// Tiny values are configuration, not secrets: hiding them would rewrite
/// ordinary replies (an environment value `e` turned `e2e-ok` into
/// `e2[redacted]-ok`). Values at the minimum are still hidden.
#[test]
fn trivially_short_values_are_never_hidden() {
    let secrets = Arc::new(Secrets::default());
    for tiny in ["e", "x", "true", "8080", "prod", "1234567", "  short  "] {
        secrets.record(tiny).unwrap();
    }
    assert_eq!(secrets.len(), 0);
    let reply = "e2e-ok: true on prod:8080 with 1234567 and short";
    assert_eq!(secrets.mask(reply), reply);
    secrets.record("12345678").unwrap();
    assert_eq!(secrets.mask("pin 12345678 here"), "pin [redacted] here");
    // Characters, not bytes: eight multi-byte characters are long enough.
    secrets.record("éééééééé").unwrap();
    assert_eq!(secrets.mask("éééééééé"), "[redacted]");
    assert_eq!(MIN_SECRET_CHARS, 8);
}

/// The filter holds back text that could start a secret until it knows. When
/// the text ends there (a whole string, or a reply cut by another event), a
/// held tail too short to reveal a secret is ordinary text and stays. With a
/// token starting `e`, a reply cut after `e2e` used to read `e2[redacted]-ok`.
#[test]
fn a_short_held_tail_is_text_not_a_secret() {
    let secrets = Arc::new(Secrets::default());
    secrets.record("eyJhbGciOiJ-session-token").unwrap();
    assert_eq!(secrets.mask("update the file"), "update the file");
    let mut events = Events::new(secrets.clone());
    let mut out = events.push(AgentEvent::TextDelta { text: "e2e".into() });
    out.extend(events.push(AgentEvent::RequestUsage {
        details: serde_json::json!({}),
    }));
    out.extend(events.push(AgentEvent::TextDelta { text: "-ok".into() }));
    out.extend(events.finish());
    let text = out
        .iter()
        .filter_map(|event| match event {
            AgentEvent::TextDelta { text } => Some(text.as_str()),
            _ => None,
        })
        .collect::<String>();
    assert_eq!(text, "e2e-ok");
    // A tail long enough to reveal part of a secret is still hidden.
    assert_eq!(secrets.mask("cut eyJhbGciOi"), "cut [redacted]");
    assert_eq!(
        secrets.mask("whole eyJhbGciOiJ-session-token"),
        "whole [redacted]"
    );
}

struct CopiesSessions;

#[async_trait::async_trait]
impl Harness for CopiesSessions {
    fn id(&self) -> HarnessId {
        HarnessId::Mock
    }
    fn display_name(&self) -> &str {
        "Copies sessions"
    }
    fn supports_steering(&self) -> bool {
        false
    }
    fn steering_mode(&self) -> SteeringMode {
        SteeringMode::TurnBoundary
    }
    fn reasoning_levels(&self) -> &[ReasoningLevel] {
        &[]
    }
    async fn models(&self) -> Result<Vec<Model>, HarnessError> {
        Ok(vec![])
    }
    async fn fork_session_before(&self, cut: &SessionCut) -> Result<Option<String>, HarnessError> {
        if cut.session_id == "broken" {
            return Err(HarnessError::Protocol("private-credential".into()));
        }
        Ok(Some(format!("copy of {}", cut.session_id)))
    }
    async fn run(
        &self,
        _: RunRequest,
        _: RunControls,
    ) -> Result<futures::stream::BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError>
    {
        unreachable!("only copies sessions")
    }
}

#[tokio::test]
async fn a_filtered_agent_still_copies_its_session() {
    let secrets = Arc::new(Secrets::default());
    secrets.record("private-credential").unwrap();
    let agent = Filtered::wrap(Arc::new(CopiesSessions), secrets);
    let copy = async |session: &str| {
        let cut = SessionCut {
            session_id: session.into(),
            cwd: "/work".into(),
            prompt: "hello".into(),
            alike: 1,
            alike_after: 0,
        };
        agent.fork_session_before(&cut).await
    };
    assert_eq!(copy("s1").await.unwrap().as_deref(), Some("copy of s1"));
    let error = copy("broken").await.unwrap_err().to_string();
    assert!(!error.contains("private-credential"), "{error}");
}
