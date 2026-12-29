//! The turns agents took in Zuse chats, read from the run journals.
use chrono::{DateTime, TimeDelta, Utc};
use serde_json::Value;
use std::collections::BTreeSet;
use zuse_protocol::pull_request_links::parse_url;

/// Longer silence inside a turn is not counted as work: the computer may have
/// been asleep, or the app closed until the turn was cleaned up.
const LONGEST_SILENCE: TimeDelta = TimeDelta::hours(1);

/// One turn, from its start until the agent was done.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Turn {
    pub chat_id: String,
    /// The agent's id, such as `claude-code`.
    pub harness: String,
    pub model: String,
    pub started_at: DateTime<Utc>,
    /// Without waiting for the user and without long silence.
    pub worked: TimeDelta,
}

/// A pull request an agent opened with `gh pr create`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenedPullRequest {
    pub chat_id: String,
    pub repository: String,
    pub number: u64,
    pub opened_at: DateTime<Utc>,
}

/// Reads one chat's journal, line by line.
pub(crate) struct TurnReader {
    chat_id: String,
    open: Option<OpenTurn>,
    pub turns: Vec<Turn>,
    pub pull_requests: Vec<OpenedPullRequest>,
}

struct OpenTurn {
    turn: Turn,
    last: DateTime<Utc>,
    /// Nothing happened yet: a turn that ends like this never ran.
    idle: bool,
    questions: BTreeSet<String>,
    /// Tool calls that are creating a pull request.
    creating: BTreeSet<String>,
}

impl TurnReader {
    pub fn new(chat_id: String) -> Self {
        Self {
            chat_id,
            open: None,
            turns: Vec::new(),
            pull_requests: Vec::new(),
        }
    }

    /// `at` is when `event` was written. Old journals lack it, and a turn
    /// without a date belongs to no year.
    pub fn read(&mut self, at: DateTime<Utc>, event: &Value) {
        let kind = event["type"].as_str().unwrap_or_default();
        let Some(open) = &mut self.open else {
            if kind == "sessionStarted" {
                self.open = Some(OpenTurn {
                    turn: Turn {
                        chat_id: self.chat_id.clone(),
                        harness: event["harness"].as_str().unwrap_or_default().into(),
                        model: event["model"].as_str().unwrap_or_default().into(),
                        started_at: at,
                        worked: TimeDelta::zero(),
                    },
                    last: at,
                    idle: true,
                    questions: BTreeSet::new(),
                    creating: BTreeSet::new(),
                });
            }
            return;
        };
        let silence = at - open.last;
        if open.questions.is_empty() && (TimeDelta::zero()..=LONGEST_SILENCE).contains(&silence) {
            open.turn.worked += silence;
        }
        open.last = at;
        let id = |key: &str| event[key].as_str().unwrap_or_default().to_owned();
        match kind {
            "done" => {
                self.finish();
                return;
            }
            "inputRequested" => {
                open.questions.insert(id("requestId"));
            }
            "inputResolved" => {
                open.questions.remove(&id("requestId"));
            }
            "toolCall" if creates_pull_request(&event["call"]) => {
                open.creating.insert(id("id"));
            }
            "toolResult" if open.creating.remove(&id("id")) && event["isError"] != true => {
                if let Some((repository, number)) =
                    event["output"].as_str().and_then(pull_request_in)
                    && !self.pull_requests.iter().any(|known| {
                        known.number == number && known.repository.eq_ignore_ascii_case(&repository)
                    })
                {
                    self.pull_requests.push(OpenedPullRequest {
                        chat_id: self.chat_id.clone(),
                        repository,
                        number,
                        opened_at: at,
                    });
                }
            }
            _ => {}
        }
        open.idle = false;
    }

    /// Ends the open turn, also one that is still running.
    pub fn finish(&mut self) {
        if let Some(open) = self.open.take()
            && !open.idle
        {
            self.turns.push(open.turn);
        }
    }
}

fn creates_pull_request(call: &Value) -> bool {
    call["kind"] == "exec"
        && call["command"].as_str().is_some_and(|command| {
            command
                .split(['&', ';', '|', '\n'])
                .any(|part| part.trim_start().starts_with("gh pr create"))
        })
}

fn pull_request_in(output: &str) -> Option<(String, u64)> {
    output.split_whitespace().find_map(parse_url)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn read(events: &[(i64, Value)]) -> TurnReader {
        let mut reader = TurnReader::new("chat".into());
        for (minute, event) in events {
            let at = DateTime::from_timestamp(1_790_000_000 + minute * 60, 0).unwrap();
            reader.read(at, event);
        }
        reader.finish();
        reader
    }
    fn started() -> Value {
        json!({"type":"sessionStarted","harness":"codex","model":"gpt-6.3"})
    }
    fn text() -> Value {
        json!({"type":"textDelta","text":"…"})
    }
    fn done() -> Value {
        json!({"type":"done","status":"completed"})
    }
    fn worked(reader: &TurnReader) -> Vec<i64> {
        reader
            .turns
            .iter()
            .map(|t| t.worked.num_minutes())
            .collect()
    }

    #[test]
    fn waiting_and_long_silence_are_not_work() {
        let reader = read(&[
            (0, started()),
            (10, json!({"type":"inputRequested","requestId":"q"})),
            (50, json!({"type":"inputResolved","requestId":"q"})),
            (55, text()),
            // The computer slept, and the turn was closed at the next start.
            (600, done()),
            (700, text()),
            (800, started()),
            // The agent reports its session again within the same turn.
            (801, started()),
            (830, text()),
        ]);
        assert_eq!(worked(&reader), [15, 30]);
        assert_eq!(reader.turns[0].harness, "codex");
        assert_eq!(reader.turns[0].model, "gpt-6.3");
    }

    #[test]
    fn a_turn_that_never_ran_is_not_a_turn() {
        assert!(read(&[(0, started()), (1, done())]).turns.is_empty());
        assert!(read(&[(0, text()), (1, done())]).turns.is_empty());
    }

    #[test]
    fn opened_pull_requests_come_from_the_command_that_made_them() {
        let call = |id: &str, command: &str| json!({"type":"toolCall","id":id,"call":{"kind":"exec","command":command}});
        let result = |id: &str, error: bool, output: &str| json!({"type":"toolResult","id":id,"isError":error,"output":output});
        let reader = read(&[
            (0, started()),
            (1, call("a", "git push && gh pr create --fill")),
            (
                2,
                result(
                    "a",
                    false,
                    "Creating\nhttps://github.com/acme/shop/pull/7\n",
                ),
            ),
            (3, call("b", "gh pr create")),
            (4, result("b", false, "https://github.com/Acme/shop/pull/7")),
            (5, call("c", "gh pr create")),
            (6, result("c", true, "https://github.com/acme/shop/pull/8")),
            (7, call("d", "gh pr view")),
            (8, result("d", false, "https://github.com/acme/shop/pull/9")),
            (9, done()),
        ]);
        let opened: Vec<_> = reader
            .pull_requests
            .iter()
            .map(|pr| (pr.repository.as_str(), pr.number))
            .collect();
        assert_eq!(opened, [("acme/shop", 7)]);
    }
}
