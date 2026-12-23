//! Evidence over a stored transcript: real runner output, one turn per case.

use std::collections::HashMap;

use super::*;

#[derive(serde::Deserialize)]
struct Fixture {
    entries: Vec<SessionMessageEntry>,
    blobs: HashMap<String, String>,
    subagents: HashMap<String, Vec<SessionMessageEntry>>,
}

impl Sources for Fixture {
    fn output(&self, reference: &str) -> Option<String> {
        self.blobs.get(reference).cloned()
    }
    fn subagent(&self, id: &str) -> Option<Vec<SessionMessageEntry>> {
        self.subagents.get(id).cloned()
    }
    fn image_written(&self, _: &str, _: i64, _: i64) -> Option<EvidenceImage> {
        None
    }
}

fn evidence(id: &str) -> Option<TurnEvidence> {
    evidence_while(id, false)
}

fn evidence_while(id: &str, in_flight: bool) -> Option<TurnEvidence> {
    let fixture: Fixture = serde_json::from_str(include_str!("fixtures/transcript.json")).unwrap();
    derive(&turn_ending_at(&fixture.entries, id, in_flight)?, &fixture)
}

fn counts(passed: u32, failed: u32, skipped: u32) -> Option<TestCounts> {
    Some(TestCounts {
        passed,
        failed,
        skipped,
    })
}

#[test]
fn a_fixed_turn_reports_its_latest_test_run_and_what_failed_beside_it() {
    let found = evidence("fixed").unwrap();
    assert_eq!(found.outcome, EvidenceOutcome::TestsPassed);
    assert_eq!(found.tests, counts(2, 0, 1));
    assert_eq!((found.lookups, found.changed_files), (1, 1));
    assert!(!found.edited_after_tests);

    let [tests, build] = found.runs.as_slice() else {
        panic!("{:?}", found.runs);
    };
    // The failing first run is superseded by the wider one after the fix.
    assert_eq!((tests.id.as_str(), tests.attempts), ("a4", 2));
    assert_eq!(tests.output_ref.as_deref(), Some("chat/a4"));
    assert_eq!(build.status, EvidenceStatus::Failed);
    assert_eq!(build.exit_code, Some(2));

    assert_eq!(found.images.len(), 1);
    assert!(found.images[0].capture);
}

#[test]
fn a_piped_run_without_a_summary_is_not_a_pass() {
    let found = evidence("uncompiled").unwrap();
    assert_eq!(found.outcome, EvidenceOutcome::TestsUnknown);
    assert_eq!(found.runs[0].kind, EvidenceKind::Tests);
    assert_eq!(found.runs[0].status, EvidenceStatus::Unknown);
    assert_eq!(found.tests, None);
}

#[test]
fn a_narrower_rerun_leaves_the_wider_failure_standing() {
    let found = evidence("narrowed").unwrap();
    assert_eq!(found.outcome, EvidenceOutcome::TestsFailed);
    let statuses: Vec<_> = found.runs.iter().map(|run| run.status).collect();
    assert_eq!(statuses, [EvidenceStatus::Failed, EvidenceStatus::Passed]);
    assert!(found.runs.iter().all(|run| run.attempts == 1));
}

#[test]
fn a_test_command_that_found_no_tests_is_not_a_pass() {
    let found = evidence("mistyped").unwrap();
    assert_eq!(found.outcome, EvidenceOutcome::NoTests);
    assert_eq!(found.runs[0].tests, counts(0, 0, 0));
    assert_eq!(found.tests, None);
}

#[test]
fn a_reply_waiting_for_its_second_half_has_no_evidence_yet() {
    // The message arrived and the agent hasn't written anything after it.
    assert_eq!(evidence_while("steering", true), None);
    // Stopped there, the first half is the whole turn.
    let stopped = evidence_while("steering", false).unwrap();
    assert_eq!(stopped.outcome, EvidenceOutcome::NothingRan);
    // An earlier turn is settled whatever the agent does now.
    assert!(evidence_while("fixed", true).is_some());
}

#[test]
fn a_failure_hidden_by_a_pipe_still_counts_as_one() {
    let found = evidence("piped").unwrap();
    assert_eq!(found.outcome, EvidenceOutcome::TestsFailed);
    assert_eq!(found.tests, counts(1, 1, 1));
    assert_eq!(found.runs[0].status, EvidenceStatus::Failed);
    assert!(found.edited_after_tests);
}

#[test]
fn a_reply_claiming_tests_passed_is_not_evidence() {
    let found = evidence("nothing").unwrap();
    assert_eq!(found.outcome, EvidenceOutcome::NothingRan);
    assert!(found.runs.is_empty() && found.tests.is_none());
}

#[test]
fn a_message_sent_mid_turn_leaves_one_turn() {
    assert_eq!(evidence("half"), None);
    let found = evidence("steered").unwrap();
    assert_eq!(found.changed_files, 1);
    assert_eq!(found.outcome, EvidenceOutcome::TestsPassed);
}

#[test]
fn a_turn_that_only_answered_or_still_runs_has_none() {
    assert_eq!(evidence("answer"), None);
    assert_eq!(evidence("live"), None);
    assert_eq!(evidence("u1"), None);
    assert_eq!(evidence("missing"), None);
}

#[test]
fn a_subagents_tests_count_and_an_unreadable_one_claims_nothing() {
    let found = evidence("delegated").unwrap();
    assert_eq!(found.outcome, EvidenceOutcome::TestsPassed);
    assert_eq!(found.tests, counts(41, 0, 2));
    assert_eq!(evidence("unread"), None);
}

#[test]
fn exit_codes_come_from_the_cli_and_not_the_programs_output() {
    assert_eq!(exit_code("Exit code 101\nerror: test failed"), Some(101));
    assert_eq!(exit_code("built\nProcess exited with code 0"), Some(0));
    assert_eq!(exit_code("one\nexit code 3 seen\nthree"), None);
    let native = Outcome::read(
        r#"{"process":{"status":"exited","exitCode":1},"text":"test result: FAILED. 4 passed; 1 failed; 0 ignored"}"#,
    );
    assert_eq!(native.exit_code, Some(1));
    assert_eq!(native.tests.map(|tests| tests.failed), Some(1));
}
