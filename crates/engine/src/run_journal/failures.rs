//! The runs that failed lately, read from the end of each chat's journal.
use super::{JournalError, JournalLine, RevLines, RunJournal};
use chrono::{DateTime, Utc};
use serde::Deserialize;
use zuse_protocol::{AgentEvent, DoneStatus};

/// The most that is read of one journal. They reach tens of megabytes, and
/// what a chat did in a day usually fits.
const TAIL: usize = 1024 * 1024;

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Failure {
    pub at: DateTime<Utc>,
    pub chat: String,
    pub message: String,
}

#[derive(Deserialize)]
struct Written {
    at: Option<DateTime<Utc>>,
}

impl RunJournal {
    /// Failed runs since `since`, the newest first, `most` at most.
    pub(crate) fn failures(
        &self,
        since: DateTime<Utc>,
        most: usize,
    ) -> Result<Vec<Failure>, JournalError> {
        let mut found = Vec::new();
        for entry in std::fs::read_dir(&self.dir)? {
            let entry = entry?;
            let path = entry.path();
            let written = entry.metadata().and_then(|file| file.modified());
            if path.extension().is_none_or(|kind| kind != "jsonl")
                || written.is_ok_and(|at| DateTime::<Utc>::from(at) < since)
            {
                continue;
            }
            let Some(chat) = path.file_stem().and_then(|stem| stem.to_str()) else {
                continue;
            };
            // A journal that is removed meanwhile, or damaged, hides no other.
            if let Ok(Some(lines)) = RevLines::open(&path) {
                failures_in(lines, chat, since, &mut found);
            }
        }
        found.sort_by_key(|failure| std::cmp::Reverse(failure.at));
        found.truncate(most);
        Ok(found)
    }
}

fn failures_in(mut lines: RevLines, chat: &str, since: DateTime<Utc>, found: &mut Vec<Failure>) {
    let mut read = 0;
    while let Ok(Some(line)) = lines.next_line() {
        read += line.len();
        if read > TAIL {
            return;
        }
        let Ok(Written { at: Some(at) }) = serde_json::from_slice(&line) else {
            continue;
        };
        if at < since {
            return;
        }
        if let Ok(JournalLine {
            event:
                AgentEvent::Done {
                    status: DoneStatus::Errored,
                    error: Some(message),
                    ..
                },
            ..
        }) = serde_json::from_slice(&line)
        {
            found.push(Failure {
                at,
                chat: chat.to_owned(),
                message,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn done(status: DoneStatus, error: Option<&str>) -> AgentEvent {
        AgentEvent::Done {
            status,
            result: None,
            error: error.map(Into::into),
            session_id: None,
        }
    }

    #[test]
    fn failed_runs_are_found_newest_first_and_only_recent_ones() {
        let dir = tempfile::tempdir().unwrap();
        let journal = RunJournal::open(dir.path()).unwrap();
        let old = r#"{"at":"2020-01-01T00:00:00Z","seq":1,"event":{"type":"done","status":"errored","error":"long ago"}}"#;
        std::fs::write(dir.path().join("a.jsonl"), format!("{old}\n")).unwrap();
        journal
            .append("a", &done(DoneStatus::Errored, Some("first")))
            .unwrap();
        journal
            .append("b", &done(DoneStatus::Completed, None))
            .unwrap();
        journal
            .append("b", &done(DoneStatus::Errored, Some("second")))
            .unwrap();
        // A write the power went out in.
        std::fs::write(dir.path().join("c.jsonl"), "{\"at\":\"20").unwrap();

        let since = Utc::now() - chrono::Duration::hours(24);
        let texts = |most| {
            let found = journal.failures(since, most).unwrap();
            found
                .into_iter()
                .map(|failure| (failure.chat, failure.message))
                .collect::<Vec<_>>()
        };
        let second = ("b".to_owned(), "second".to_owned());
        assert_eq!(texts(9), [second.clone(), ("a".into(), "first".into())]);
        assert_eq!(texts(1), [second]);
    }
}
