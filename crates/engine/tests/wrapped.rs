//! Wrapped through the public RPC path: journals in, a story out.
use serde_json::{Value, json};
use std::sync::Arc;
use zuse_engine::{EngineCore, HarnessRegistry};
use zuse_protocol::{
    HarnessId,
    wrapped::{STORY, Story, YEAR, Year},
};
use zuse_usage::import::{Format, Source};

/// A chat with one ten minute turn on each of `days` days from 2 March.
fn journal(days: u32) -> String {
    let mut lines = Vec::new();
    let mut put = |at: String, event: Value| {
        lines.push(json!({"at": at, "seq": lines.len(), "event": event}).to_string());
    };
    for day in 2..2 + days {
        let at = |minute: u32| format!("2026-03-{day:02}T14:{minute:02}:00Z");
        put(
            at(0),
            json!({"type":"sessionStarted","harness":"mock","model":"test-model-1","cwd":"/tmp"}),
        );
        put(at(4), json!({"type":"textDelta","text":"working"}));
        put(at(10), json!({"type":"done","status":"completed"}));
    }
    lines.join("\n") + "\n"
}

#[tokio::test]
async fn journals_become_a_year_and_a_story() {
    let temp = tempfile::tempdir().unwrap();
    let journals = temp.path().join("journals");
    std::fs::create_dir(&journals).unwrap();
    std::fs::write(journals.join("one.jsonl"), journal(24)).unwrap();
    let core = EngineCore::assemble(
        &temp.path().join("profile"),
        Arc::new(HarnessRegistry::new()),
        HarnessId::Mock,
        None,
    )
    .unwrap();
    let usage = zuse_engine::usage::Usage::persistent(
        vec![Source::new("zuse", "Zuse", Format::Native, vec![journals])],
        temp.path().join("usage.sqlite"),
    );
    let client = zuse_rpc::memory_client(Arc::new(
        core.rpc_service().as_ref().clone().with_usage(usage),
    ));

    let year: Year = client
        .call_as(YEAR, json!({"year": 2026, "timezone": "UTC"}))
        .await
        .unwrap();
    assert_eq!((year.chats, year.days.len(), year.hours[14]), (1, 24, 24));
    let earlier: Year = client
        .call_as(YEAR, json!({"year": 2025, "timezone": "UTC"}))
        .await
        .unwrap();
    assert_eq!((earlier.chats, earlier.days.len()), (0, 0));

    let story: Story = client
        .call_as(STORY, json!({"year": 2026, "years": [year, earlier]}))
        .await
        .unwrap();
    let says = |name: &str, what: &str| {
        let card = story.cards.iter().find(|card| card.name == name).unwrap();
        assert!(card.alt.contains(what), "{}", card.alt);
    };
    says("turns", "24 turns");
    says("turns", "4 hours of agent work");
    says("attendance", "Longest streak: 24 days");
    says("summary", "Hours worked: 4");

    let refused: Result<Year, _> = client
        .call_as(YEAR, json!({"year": 2026, "timezone": "Nowhere"}))
        .await;
    assert!(refused.is_err());
}
