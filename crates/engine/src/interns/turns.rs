//! What the transcript shows for a coordinator turn the engine assembled.
//! The agent still receives the whole prompt (brief, tools, state and the
//! message); the doc entry gets a [`MessageSource::Intern`] part naming the
//! Intern and carrying the user's own words or a one-line update summary.
use super::*;
use zuse_protocol::presentation::intern_message::{self, InternSender};
use zuse_protocol::slack::MessageSource;

/// Summaries kept for event wakes still waiting to dispatch. Older rows only
/// matter for a retried dispatch, which falls back to a generic summary.
const KEPT_SUMMARIES: i64 = 500;
impl Interns {
    /// Remember display text before queueing the durable wake command. Pruning
    /// happens after reconciliation, once pending commands have been collected.
    pub(crate) fn record_turn_summary(&self, message_id: &str, summary: &str) -> Result<()> {
        self.inner
            .db
            .lock()
            .map_err(|_| anyhow::anyhow!("Intern storage unavailable"))?
            .execute(
                "INSERT OR REPLACE INTO intern_turn_summaries(id, summary) VALUES(?1,?2)",
                params![message_id, summary],
            )?;
        Ok(())
    }

    /// Hold provenance through admission, execution, confirmed steers and retry
    /// handoffs. The owning run/steer drops this lease on every exit path.
    pub(crate) fn protect_turn(&self, chat: &str, message_id: &str) -> Option<Arc<str>> {
        let mut leases = self
            .inner
            .turn_leases
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        // Keep registration bounded even if reconciliation is unavailable.
        leases.retain(|weak| weak.strong_count() > 0);
        if !self.engine_queued_turn(chat, message_id) {
            return None;
        }
        let lease: Arc<str> = Arc::from(message_id);
        leases.push(Arc::downgrade(&lease));
        Some(lease)
    }

    /// Keep the recent display cache plus exact pending/admitted wake references.
    /// Pending commands come from their durable docs, including after restart.
    /// Never hold a doc/session lock while acquiring this store's database lock.
    pub(crate) fn prune_turn_summaries(
        &self,
        mut pending: std::collections::HashSet<String>,
    ) -> Result<()> {
        let mut leases = self
            .inner
            .turn_leases
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        leases.retain(|weak| {
            if let Some(lease) = weak.upgrade() {
                pending.insert(lease.to_string());
                true
            } else {
                false
            }
        });
        let mut db = self
            .inner
            .db
            .lock()
            .map_err(|_| anyhow::anyhow!("Intern storage unavailable"))?;
        let tx = db.transaction()?;
        let old = tx
            .prepare("SELECT id FROM intern_turn_summaries ORDER BY rowid DESC LIMIT -1 OFFSET ?1")?
            .query_map([KEPT_SUMMARIES], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for id in old {
            if !pending.contains(&id) {
                tx.execute("DELETE FROM intern_turn_summaries WHERE id=?1", [id])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Trusted provenance: the engine itself queued this coordinator turn
    /// (an activity wake recorded under its message id), as opposed to the
    /// owner typing. Never inferred from prompt wording.
    pub(crate) fn engine_queued_turn(&self, chat: &str, message_id: &str) -> bool {
        self.coordinator(chat).ok().flatten().is_some()
            && self.turn_summary_for(message_id).ok().flatten().is_some()
    }

    /// A check-in's turn, or one about the owner's own chats: its reply is for
    /// the Intern's own conversation, and anything for Slack is posted on
    /// purpose.
    pub(crate) fn check_in_turn(&self, message_id: &str) -> bool {
        let Ok(db) = self.inner.db.lock() else {
            return false;
        };
        db.query_row(
            "SELECT EXISTS(SELECT 1 FROM intern_event_turns WHERE message=?1 AND (substr(event,1,?2)=?3 OR substr(event,1,?4)=?5))",
            params![
                message_id,
                CHECK_IN_EVENT.len(),
                CHECK_IN_EVENT,
                lead::EVENT.len(),
                lead::EVENT
            ],
            |r| r.get(0),
        )
        .unwrap_or_else(|error| {
            tracing::warn!(%error, "Intern turn can't be told from a check-in");
            false
        })
    }

    fn turn_summary_for(&self, message_id: &str) -> Result<Option<String>> {
        Ok(self
            .inner
            .db
            .lock()
            .map_err(|_| anyhow::anyhow!("Intern storage unavailable"))?
            .query_row(
                "SELECT summary FROM intern_turn_summaries WHERE id=?1",
                [message_id],
                |r| r.get(0),
            )
            .optional()?)
    }

    /// The source to attach to a coordinator turn's doc entry, or `None` for
    /// any other chat. `original` is the prompt as sent, before
    /// [`Interns::prepare_request`] wrapped it in the brief.
    pub fn turn_source(
        &self,
        chat: &str,
        original: &str,
        message_id: Option<&str>,
    ) -> Result<Option<MessageSource>> {
        let Some(intern) = self.coordinator(chat)? else {
            return Ok(None);
        };
        // Only an unattributed prompt is the owner's own message; activity
        // wakes and thread reports arrive attributed to their sender.
        let (text, typed) = match intern_message::parse(original) {
            Some((sender, body)) if sender.activity => {
                let text = match message_id.map(|id| self.turn_summary_for(id)).transpose()? {
                    Some(Some(summary)) => summary,
                    _ => activity_fallback(&sender, body),
                };
                (text, false)
            }
            Some((_, body)) => (body.trim().to_owned(), false),
            None => (original.trim().to_owned(), true),
        };
        Ok(Some(MessageSource::Intern {
            text,
            typed,
            sender: InternSender {
                intern_id: intern.id.clone(),
                chat_id: intern.coordinator_chat_id.clone(),
                name: intern.config.name.clone(),
                avatar: intern.config.avatar.clone(),
                activity: false,
                person: None,
            },
        }))
    }
}

/// A summary for an activity wake whose recorded summary is gone.
fn activity_fallback(sender: &InternSender, body: &str) -> String {
    let heading = body.lines().next().unwrap_or_default();
    match heading
        .strip_prefix("Activity update: ")
        .and_then(|rest| rest.split_whitespace().next())
        .and_then(|n| n.parse::<usize>().ok())
    {
        Some(n) => format!("{n} updates"),
        None => format!("Update from {}", sender.name),
    }
}

fn counted(n: usize, one: &str, many: &str) -> Option<String> {
    match n {
        0 => None,
        1 => Some(format!("1 {one}")),
        n => Some(format!("{n} {many}")),
    }
}

/// The issue code an `issueChanged` summary starts with ("ZAP-7: title…").
fn issue_code(summary: &str) -> Option<&str> {
    let (code, _) = summary.lines().next()?.split_once(':')?;
    let code = code.trim();
    (!code.is_empty() && code.len() <= 16 && !code.contains(char::is_whitespace)).then_some(code)
}

/// One line for the updates a wake carries, such as
/// "2 thread reports · ZAP-7 changed".
pub(crate) fn turn_summary(events: &[InternEvent]) -> String {
    if let [event] = events
        && event.kind == "automation"
    {
        let label: String = event
            .summary
            .lines()
            .next()
            .unwrap_or_default()
            .chars()
            .take(100)
            .collect();
        return if event.id.starts_with(CHECK_IN_EVENT) {
            format!("Check-in · {label}")
        } else {
            format!("Automation · {label}")
        };
    }
    if let [event] = events
        && event.kind == lead::KIND
    {
        return event.summary.lines().next().unwrap_or_default().to_owned();
    }
    let count = |kind: &str| events.iter().filter(|e| e.kind == kind).count();
    let mut codes: Vec<&str> = Vec::new();
    let mut unnamed_issues = 0;
    for event in events.iter().filter(|e| e.kind == "issueChanged") {
        match issue_code(&event.summary) {
            Some(code) if !codes.contains(&code) => codes.push(code),
            Some(_) => {}
            None => unnamed_issues += 1,
        }
    }
    let known = [
        "settled",
        "failed",
        "needsInput",
        "interrupted",
        "issueChanged",
        "automation",
        "consultation",
        "consultationReply",
        "memoryReview",
        lead::KIND,
    ];
    let other = events
        .iter()
        .filter(|e| !known.contains(&e.kind.as_str()))
        .count();
    let issues = if codes.len() <= 3 && unnamed_issues == 0 {
        (!codes.is_empty()).then(|| format!("{} changed", codes.join(", ")))
    } else {
        counted(
            codes.len() + unnamed_issues,
            "issue changed",
            "issues changed",
        )
    };
    let parts: Vec<String> = [
        counted(count("memoryReview"), "memory review", "memory reviews"),
        counted(count("consultation"), "peer question", "peer questions"),
        counted(count("consultationReply"), "peer reply", "peer replies"),
        counted(count("automation"), "automation", "automations"),
        counted(count("settled"), "thread report", "thread reports"),
        counted(count("failed"), "thread failed", "threads failed"),
        counted(
            count("needsInput"),
            "thread needs input",
            "threads need input",
        ),
        counted(
            count("interrupted"),
            "thread interrupted",
            "threads interrupted",
        ),
        issues,
        counted(other, "other update", "other updates"),
    ]
    .into_iter()
    .flatten()
    .collect();
    if parts.is_empty() {
        "No updates".into()
    } else {
        parts.join(" · ")
    }
}
