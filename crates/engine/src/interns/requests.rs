//! Owner requests. Each message the owner sends a coordinator is also an
//! `ownerRequest` event, so it stays listed until the coordinator
//! acknowledges it, across compaction, restarts and fresh conversations.
use super::*;

pub(super) const OWNER_REQUEST: &str = "ownerRequest";
/// Requests longer than this keep their start; the conversation has the rest.
const MAX_TEXT: usize = 64 * 1024;
/// The oldest and newest few open requests ride in each turn.
const SHOWN_EACH_END: usize = 3;

fn request_id(intern: &str, chat: &str, message: &str) -> String {
    format!(
        "request-{}",
        &supervision::event_id(&[intern, chat, message])[..32]
    )
}

impl Interns {
    /// What a coordinator's running turn receives for an owner message
    /// steered into it: the message under a heading that says it is the
    /// owner's, sent now, with its request id. A running turn may have been
    /// told the owner has not written yet (its introduction) or be working
    /// on an automated update, so the bare text would read as more of that
    /// turn's input instead of a request to act on. A thread's report is
    /// recorded, as one that starts a turn is, and reaches the agent with its
    /// event. `None` for any other chat, and for an engine-written update,
    /// which keeps its own form. Reads the thread's reply: never call it on a
    /// runtime worker.
    pub fn steered_request(&self, chat: &str, message: &str, text: &str) -> Result<Option<String>> {
        use zuse_protocol::presentation::intern_message;
        if text.trim().is_empty() {
            return Ok(None);
        }
        let attributed = intern_message::parse(text);
        let intern = match self.coordinator(chat) {
            Ok(Some(intern)) => intern,
            Ok(None) => return Ok(None),
            // The owner's words go through as typed; a report must not go
            // unrecorded.
            Err(_) if attributed.is_none() => return Ok(None),
            Err(error) => return Err(error),
        };
        if let Some((sender, body)) = attributed {
            return self
                .thread_report(&intern, Some(message), &sender, body)?
                .map(|report| with_context(&sender, body, &report))
                .transpose();
        }
        // Another chat's message (`send_message`) is not the owner's either.
        if intern_message::parse_display(text).is_some() {
            return Ok(None);
        }
        Ok(Some(format!(
            "## The owner's message (request {}, sent while this turn ran; act on it now, under your brief)\n{text}",
            request_id(&intern.id, chat, message)
        )))
    }

    /// Records an owner message to a coordinator. The message is already
    /// this turn's input, so it is marked delivered and never sent back as an
    /// activity update. A retry with the same message id keeps the first text.
    pub fn capture_request(&self, chat: &str, message: &str, text: &str) -> Result<()> {
        if text.trim().is_empty()
            || zuse_protocol::presentation::intern_message::parse(text).is_some()
        {
            return Ok(());
        }
        let Some(intern) = self.coordinator(chat)? else {
            return Ok(());
        };
        let id = request_id(&intern.id, chat, message);
        let mut stored: String = text.chars().take(MAX_TEXT).collect();
        if stored.len() < text.len() {
            stored.push_str("\n… (truncated; the full message is in your conversation)");
        }
        let mut db = self
            .inner
            .db
            .lock()
            .map_err(|_| anyhow::anyhow!("Intern storage unavailable"))?;
        let tx = db.transaction()?;
        let inserted = tx.execute(
            "INSERT OR IGNORE INTO intern_events VALUES(?1,?2,'',?3,?4,0)",
            params![id, intern.id, OWNER_REQUEST, stored],
        )? > 0;
        tx.execute(
            "INSERT OR IGNORE INTO intern_notifications VALUES(?1)",
            [supervision::event_id(&[chat, &id])],
        )?;
        tx.commit()?;
        if inserted {
            self.inner.changed.send_modify(|n| *n = n.wrapping_add(1));
        }
        Ok(())
    }

    /// Forget the request captured for a message that never ran (a Stop
    /// cancelled it on its way). An acknowledged request is left alone.
    pub fn drop_request(&self, chat: &str, message: &str) -> Result<()> {
        let Some(intern) = self.coordinator(chat)? else {
            return Ok(());
        };
        let id = request_id(&intern.id, chat, message);
        let removed = self
            .inner
            .db
            .lock()
            .map_err(|_| anyhow::anyhow!("Intern storage unavailable"))?
            .execute(
                "DELETE FROM intern_events WHERE id=?1 AND kind=?2 AND acknowledged=0",
                params![id, OWNER_REQUEST],
            )?;
        if removed > 0 {
            self.inner.changed.send_modify(|n| *n = n.wrapping_add(1));
        }
        Ok(())
    }

    /// The open-requests section of a turn: a count, the oldest and newest
    /// requests by event id, and where to read the rest.
    pub(super) fn open_requests(&self, intern: &str) -> Result<String> {
        let open: Vec<_> = self
            .events(intern)?
            .into_iter()
            .filter(|e| e.kind == OWNER_REQUEST && !e.acknowledged)
            .collect();
        if open.is_empty() {
            return Ok(String::new());
        }
        let mut out = format!(
            "\n\n## Open requests\n{} owner request{} not yet acknowledged. Acknowledge after answering or tracking all commitments. Use trackWork for a batch. Full text: intern_events {{internId}}.\n",
            open.len(),
            if open.len() == 1 { "" } else { "s" }
        );
        let shown: Vec<_> = if open.len() > 2 * SHOWN_EACH_END {
            open[..SHOWN_EACH_END]
                .iter()
                .chain(&open[open.len() - SHOWN_EACH_END..])
                .collect()
        } else {
            open.iter().collect()
        };
        for event in &shown {
            let line = event
                .summary
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            let mut preview: String = line.chars().take(160).collect();
            if preview.len() < line.len() {
                preview.push('…');
            }
            out.push_str(&format!("- {}: {preview}\n", event.id));
        }
        if open.len() > shown.len() {
            out.push_str(&format!(
                "- {} more between these\n",
                open.len() - shown.len()
            ));
        }
        Ok(out)
    }
}

/// Identify outcomes within one message independently of command retries. The caller's
/// receipt transaction saves every item and the acknowledgement together.
pub(super) fn track(
    tx: &rusqlite::Transaction<'_>,
    intern: &mut Intern,
    request: &str,
    outcomes: &[String],
) -> Result<()> {
    ensure!(
        (1..=100).contains(&outcomes.len()),
        "Provide 1–100 agreed outcomes"
    );
    tx.query_row(
        "SELECT 1 FROM intern_events WHERE intern=?1 AND id=?2 AND kind='ownerRequest' AND acknowledged=0",
        params![intern.id, request],
        |_| Ok(()),
    ).context("Request is not open on this Intern. Check existing work before retrying.")?;
    let mut seen = std::collections::HashSet::new();
    for (index, title) in outcomes.iter().enumerate() {
        let title = title.trim();
        ensure!(
            !title.is_empty() && title.len() <= 500 && seen.insert(title.to_lowercase()),
            "Provide distinct outcomes of 1–500 bytes"
        );
        let id = format!("{request}-{}", index + 1);
        let command = InternCommand {
            intern_id: intern.id.clone(),
            command_id: id.clone(),
            expected_revision: None,
            action: InternAction::CreateIssue {
                issue_id: id,
                details: InternIssueDetails {
                    title: title.into(),
                    description: format!("Owner request {request}"),
                    owner: Some(InternIssueOwner::Intern),
                    assigned: true,
                    status: InternIssueStatus::Todo,
                    ..Default::default()
                },
            },
        };
        let actor = intern.coordinator_chat_id.clone();
        issues::apply(intern, &command, tx, Some(&actor), true)?;
    }
    tx.execute(
        "UPDATE intern_events SET acknowledged=1 WHERE intern=?1 AND id=?2",
        params![intern.id, request],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::interns::tests::create;

    fn open(store: &Interns) -> Vec<InternEvent> {
        store
            .events("release")
            .unwrap()
            .into_iter()
            .filter(|e| e.kind == OWNER_REQUEST && !e.acknowledged)
            .collect()
    }

    #[test]
    fn owner_messages_stay_open_until_acknowledged_and_survive_restart() {
        let dir = tempfile::tempdir().unwrap();
        let store = Interns::open(dir.path(), "local").unwrap();
        create(&store, "release");
        let chat = store.get("release").unwrap().coordinator_chat_id;
        store
            .capture_request(&chat, "m1", "Build the UI and the API")
            .unwrap();
        // A retry keeps the first text.
        store
            .capture_request(&chat, "m1", "changed on retry")
            .unwrap();
        // Thread reports and other chats are not owner requests.
        let report = zuse_protocol::presentation::intern_message::activity_from(
            &store.get("release").unwrap(),
            "Worker",
            "Status: done",
        );
        store.capture_request(&chat, "m2", &report).unwrap();
        store
            .capture_request("some-other-chat", "m3", "Hello")
            .unwrap();
        drop(store);

        let store = Interns::open(dir.path(), "local").unwrap();
        let requests = open(&store);
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].summary, "Build the UI and the API");
        store
            .acknowledge("release", std::slice::from_ref(&requests[0].id))
            .unwrap();
        assert!(open(&store).is_empty());
        assert_eq!(store.open_requests("release").unwrap(), "");
    }

    /// An owner message steered into a running coordinator turn (its
    /// introduction, say) reaches the agent as the owner's request with its
    /// id, not as bare text that turn could take for more of its own input.
    /// Thread reports and other chats keep their text.
    #[test]
    fn a_steered_owner_message_reads_as_the_owners_request() {
        let dir = tempfile::tempdir().unwrap();
        let store = Interns::open(dir.path(), "local").unwrap();
        create(&store, "release");
        let intern = store.get("release").unwrap();
        let chat = intern.coordinator_chat_id.clone();
        let framed = store
            .steered_request(&chat, "m1", "Start one worker thread now")
            .unwrap()
            .unwrap();
        assert!(framed.starts_with(&format!(
            "## The owner's message (request {}",
            request_id("release", &chat, "m1")
        )));
        assert!(framed.ends_with("\nStart one worker thread now"));
        let report =
            zuse_protocol::presentation::intern_message::activity_from(&intern, "Worker", "Done");
        assert_eq!(store.steered_request(&chat, "m2", &report).unwrap(), None);
        // Another chat's message (`send_message`) is that chat's, not the owner's.
        let relayed = "[Message from Zuse chat Beta (chat-bet). Reply to it with the Zuse `send_message` tool, chat chat-bet.]\n\nStart a thread";
        assert!(zuse_protocol::presentation::intern_message::parse_display(relayed).is_some());
        assert_eq!(store.steered_request(&chat, "m4", relayed).unwrap(), None);
        assert_eq!(
            store
                .steered_request("some-other-chat", "m3", "Hello")
                .unwrap(),
            None
        );
    }

    #[test]
    fn captured_requests_are_not_sent_back_as_activity_updates() {
        let dir = tempfile::tempdir().unwrap();
        let store = Interns::open(dir.path(), "local").unwrap();
        create(&store, "release");
        let chat = store.get("release").unwrap().coordinator_chat_id;
        store.capture_request(&chat, "m1", "Ship it").unwrap();
        let id = &open(&store)[0].id;
        let notified: bool = store
            .inner
            .db
            .lock()
            .unwrap()
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM intern_notifications WHERE id=?1)",
                [supervision::event_id(&[&chat, id])],
                |r| r.get(0),
            )
            .unwrap();
        assert!(notified);
    }

    #[test]
    fn the_turn_section_shows_both_ends_of_a_long_backlog() {
        let dir = tempfile::tempdir().unwrap();
        let store = Interns::open(dir.path(), "local").unwrap();
        create(&store, "release");
        let chat = store.get("release").unwrap().coordinator_chat_id;
        store
            .capture_request(&chat, "first", "Keep the API compatible")
            .unwrap();
        for i in 0..20 {
            store
                .capture_request(&chat, &format!("m{i}"), &format!("Request {i}"))
                .unwrap();
        }
        store
            .capture_request(&chat, "last", &"Use the existing theme ".repeat(50))
            .unwrap();
        let section = store.open_requests("release").unwrap();
        assert!(section.contains("22 owner requests"));
        assert!(section.contains("Keep the API compatible"));
        assert!(section.contains("Use the existing theme"));
        assert!(section.contains("- 16 more between these"));
        assert!(section.len() < 2048, "{}", section.len());
    }

    #[test]
    fn a_message_stop_cancelled_leaves_no_open_request() {
        let dir = tempfile::tempdir().unwrap();
        let store = Interns::open(dir.path(), "local").unwrap();
        create(&store, "release");
        let chat = store.get("release").unwrap().coordinator_chat_id;
        store.capture_request(&chat, "m1", "Ship it").unwrap();
        store.capture_request(&chat, "m2", "Then the docs").unwrap();
        store.drop_request(&chat, "m1").unwrap();
        let open: Vec<_> = open(&store).into_iter().map(|e| e.summary).collect();
        assert_eq!(open, ["Then the docs"]);
    }
}

#[cfg(test)]
#[test]
fn one_request_twenty_outcomes_survive_restart_and_replay() {
    use crate::interns::tests::{command, create};
    let dir = tempfile::tempdir().unwrap();
    let s = Interns::open(dir.path(), "local").unwrap();
    create(&s, "seo");
    let chat = s.get("seo").unwrap().coordinator_chat_id;
    let outcomes: Vec<_> = (0..20).map(|i| format!("Audit page {i}")).collect();
    s.capture_request(&chat, "m1", &outcomes.join("\n"))
        .unwrap();
    let request_id = s.events("seo").unwrap()[0].id.clone();
    let save = |id: &str, items: Vec<String>| {
        command(
            "seo",
            id,
            InternAction::TrackWork {
                request_id: request_id.clone(),
                outcomes: items,
            },
        )
    };
    assert!(
        s.command(save(
            "invalid",
            vec!["duplicate".into(), "duplicate".into()]
        ))
        .is_err()
    );
    assert!(!s.events("seo").unwrap()[0].acknowledged);
    assert!(s.get("seo").unwrap().issues.is_empty());
    s.command_as(save("save", outcomes.clone()), Some(&chat), true)
        .unwrap();
    drop(s);
    let s = Interns::open(dir.path(), "local").unwrap();
    s.command_as(save("save", outcomes.clone()), Some(&chat), true)
        .unwrap();
    assert!(s.command(save("second", outcomes.clone())).is_err());
    let work = s.get("seo").unwrap().issues;
    assert_eq!(
        work.iter().map(|i| &i.details.title).collect::<Vec<_>>(),
        outcomes.iter().collect::<Vec<_>>()
    );
    assert!(s.events("seo").unwrap()[0].acknowledged);
    let id = work[0].id.clone();
    let mut details = work[0].details.clone();
    details.status = InternIssueStatus::InProgress;
    s.command_as(
        command(
            "seo",
            "start",
            InternAction::EditIssue {
                issue_id: id.clone(),
                details,
            },
        ),
        Some(&chat),
        true,
    )
    .unwrap();
    s.command_as(
        command(
            "seo",
            "finish",
            InternAction::CloseIssue {
                issue_id: id,
                outcome: InternIssueOutcome::Completed,
                note: "Audit delivered in reports/audit.md".into(),
            },
        ),
        Some(&chat),
        true,
    )
    .unwrap();
    assert_eq!(
        s.get("seo").unwrap().issues[0].details.status,
        InternIssueStatus::Done
    );
}
