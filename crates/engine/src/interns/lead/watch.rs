//! Finding the owner's stopped chats, telling the lead, and handing its
//! answers over. All of it runs in the supervision pass.
use super::*;
use crate::{ChatRuntime, DocHost, WorkspaceHost};
use chrono::{DateTime, Utc};
use zuse_protocol::Session;
use zuse_protocol::lead::chat_stop;
use zuse_protocol::presentation::intern_message;

/// The event that lists stopped chats.
pub(crate) const KIND: &str = "chatsStopped";
/// Its id prefix.
pub(crate) const EVENT: &str = "lead-";
const MINUTE: i64 = 60_000;
/// How long a chat is left to the owner first.
const LEFT_ALONE: i64 = 3 * MINUTE;
/// Others that stopped this long ago join the same list.
const JOINS: i64 = MINUTE;
/// The least time between two lists.
const BETWEEN: i64 = 3 * MINUTE;
/// Chats that stopped before this are history, not waiting.
const RECENT: i64 = 24 * 60 * MINUTE;
const CHATS_PER_WAKE: usize = 10;
const EXCERPT_CHARS: usize = 1500;

/// A chat waiting for the owner, as its lead reads it.
struct Stopped {
    case: String,
    chat: String,
    stop: String,
    at: DateTime<Utc>,
    title: String,
    project: String,
    branch: Option<String>,
    failed: bool,
    in_row: u32,
    asked: String,
    said: String,
    pictures: Vec<LeadImage>,
}

pub(super) fn case_id(chat: &str, stop: &str) -> String {
    supervision::event_id(&[chat, stop])[..16].to_owned()
}

/// The lead's messages in a chat since a person last wrote there, and what
/// that person wrote.
fn since_a_person(entries: &[zuse_model::SessionMessageEntry]) -> (u32, String) {
    let mut in_row = 0;
    for entry in entries.iter().rev() {
        if entry.role != zuse_model::MessageRole::User {
            continue;
        }
        let Some(text) = person::typed(&entry.parts) else {
            continue;
        };
        if intern_message::parse(&text).is_some_and(|(sender, _)| sender.intern_id == INTERN_ID) {
            in_row += 1;
        } else if intern_message::written_by_person(&entry.id, &text) {
            return (in_row, text);
        }
    }
    (in_row, String::new())
}

fn event_text(
    chats: &[Stopped],
    notes: &[String],
    unanswered: &[(String, String)],
    limit: Option<u32>,
    now: DateTime<Utc>,
) -> String {
    let mut out = match chats.len() {
        1 => "1 chat stopped".to_owned(),
        n => format!("{n} chats stopped"),
    };
    if !notes.is_empty() {
        out.push_str("\n\nSince your last list:");
        for note in notes {
            out.push_str(&format!("\n- {note}"));
        }
    }
    if !unanswered.is_empty() {
        out.push_str("\n\nListed before and still without your answer:");
        for (case, title) in unanswered {
            out.push_str(&format!("\n- caseId {case}: {}", quoted(title)));
        }
    }
    for chat in chats {
        let minutes = (now - chat.at).num_minutes().max(0);
        out.push_str(&format!(
            "\n\n### {}\ncaseId: {}\nchatId: {}\nproject: {}",
            quoted(&chat.title),
            chat.case,
            chat.chat,
            quoted(&chat.project),
        ));
        if let Some(branch) = &chat.branch {
            out.push_str(&format!("\nbranch: {}", quoted(branch)));
        }
        let state = if chat.failed { "Failed" } else { "Stopped" };
        out.push_str(&format!("\n{state} {minutes} minutes ago."));
        if limit.is_some_and(|limit| chat.in_row >= limit) {
            out.push_str(" You answered it as often in a row as you may: this one becomes a card.");
        }
        if !chat.asked.is_empty() {
            out.push_str(&format!("\nThe owner last wrote: {}", quoted(&chat.asked)));
        }
        out.push_str(&format!("\nThe agent's last words: {}", quoted(&chat.said)));
        if !chat.pictures.is_empty() {
            out.push_str("\nPictures it made or looked at since, oldest first:");
            for picture in &chat.pictures {
                out.push_str(&format!("\n- {} ({})", picture.path, quoted(&picture.name)));
            }
        }
    }
    out
}

impl Interns {
    /// Close what was listed for chats that have moved on since. A chat whose
    /// state isn't known yet, right after a start, keeps its case.
    pub(crate) fn settle_lead_cases(&self, sessions: &[Session]) -> Result<()> {
        let db = self
            .inner
            .db
            .lock()
            .map_err(|_| anyhow::anyhow!("Intern storage unavailable"))?;
        let open: Vec<(String, String, String, bool)> = db
            .prepare_cached(
                "SELECT id,chat,stop,state='waiting' FROM intern_lead_cases WHERE state<>'closed'",
            )?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
            .collect::<rusqlite::Result<_>>()?;
        let mut shown = false;
        for (case, chat, stop, waiting) in open {
            let Some(session) = sessions
                .iter()
                .find(|s| s.chat_id == chat && s.device_id == self.inner.device)
            else {
                continue;
            };
            if chat_stop(session).is_some_and(|(now, _)| now == stop) {
                continue;
            }
            close(&db, &case)?;
            shown |= waiting;
        }
        drop(db);
        if shown {
            self.inner.changed.send_modify(|n| *n = n.wrapping_add(1));
        }
        Ok(())
    }

    /// Tell the lead about the chats that stopped since it was last told.
    /// Returns how many.
    pub(crate) fn list_stopped_chats(
        &self,
        intern: &Intern,
        sessions: &[Session],
        workspace: &WorkspaceHost,
        docs: &DocHost,
        now: DateTime<Utc>,
    ) -> Result<usize> {
        let Some(mode) = leading(intern).filter(|mode| *mode != LeadMode::Off) else {
            return Ok(0);
        };
        let now_ms = now.timestamp_millis();
        let known: std::collections::HashSet<String> = {
            let db = self
                .inner
                .db
                .lock()
                .map_err(|_| anyhow::anyhow!("Intern storage unavailable"))?;
            let woken: i64 =
                db.query_row("SELECT woken FROM intern_lead_state", [], |r| r.get(0))?;
            // A list still on its way is about chats the lead hasn't read.
            let on_its_way: bool = db.query_row(
                "SELECT EXISTS(SELECT 1 FROM intern_events WHERE intern=?1 AND kind=?2 AND acknowledged=0 AND id NOT IN (SELECT event FROM intern_event_turns))",
                params![intern.id, KIND],
                |r| r.get(0),
            )?;
            if on_its_way || (0..BETWEEN).contains(&(now_ms - woken)) {
                return Ok(0);
            }
            db.prepare("SELECT id FROM intern_lead_cases")?
                .query_map([], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?
        };
        let waited = |at: &DateTime<Utc>| now_ms - at.timestamp_millis();
        let mut waiting: Vec<(&Session, String, DateTime<Utc>)> = sessions
            .iter()
            .filter(|s| s.device_id == self.inner.device && s.running_subagents == 0)
            .filter_map(|s| chat_stop(s).map(|(stop, at)| (s, stop, at)))
            .filter(|(s, stop, at)| {
                (JOINS..RECENT).contains(&waited(at)) && !known.contains(&case_id(&s.chat_id, stop))
            })
            .collect();
        if !waiting.iter().any(|(_, _, at)| waited(at) >= LEFT_ALONE) {
            return Ok(0);
        }
        // The newest first: it is what the owner is most likely back for.
        waiting.sort_by_key(|(_, _, at)| std::cmp::Reverse(*at));
        let owned: std::collections::HashSet<String> = self
            .attention_bindings()?
            .into_iter()
            .map(|b| b.chat_id)
            .collect();
        let mut found: Vec<Stopped> = vec![];
        let mut moved_on = vec![];
        for (session, stop, at) in waiting {
            if found.len() == CHATS_PER_WAKE {
                break;
            }
            let Some(chat) = workspace.chat(&session.chat_id)? else {
                continue;
            };
            let project = chat.space_id.as_deref().unwrap_or_default();
            let watched = intern.config.repositories.is_empty()
                || intern.hosts_project(&self.inner.device, project);
            // An answer runs outside plan mode, so a chat kept in it is the
            // owner's to answer.
            let planning = chat.config.as_ref().is_some_and(|config| config.plan);
            if planning
                || chat.archived
                || !chat.is_top_level()
                || owned.contains(&chat.id)
                || !watched
                || workspace.chat_is_quiet(&chat.id, sessions, now)
            {
                continue;
            }
            let Ok(doc) = docs.open(&chat.id) else {
                continue;
            };
            let doc = doc.doc_arc();
            let case = case_id(&chat.id, &stop);
            // Anything the owner did after the stop (a Stop of theirs keeps
            // the earlier finished turn) means they dealt with it.
            if doc
                .read_commands()?
                .iter()
                .any(|c| c.issued_at > at.timestamp_millis())
            {
                moved_on.push((case, chat.id, stop, at));
                continue;
            }
            let failed = session.status == zuse_protocol::SessionStatus::Errored;
            let turn = session.last_completed_turn.as_deref().filter(|_| !failed);
            let entries = doc.read_entries()?;
            let said = supervision::turn_text(&entries, turn).unwrap_or_default();
            let skipped = said.chars().count().saturating_sub(EXCERPT_CHARS);
            // Agents end with what they need, so the end is what is kept.
            let mut excerpt: String = said.chars().skip(skipped).collect();
            if skipped > 0 {
                excerpt.insert(0, '…');
            }
            let (in_row, asked) = since_a_person(&entries);
            let pictures = docs
                .uploads()
                .map(|uploads| {
                    pictures::keep(&entries, chat.cwd.as_deref().map(Path::new), uploads, &case)
                })
                .unwrap_or_default();
            found.push(Stopped {
                title: one_line(chat.title.as_deref().unwrap_or("Untitled"), 100),
                project: workspace
                    .space(project)?
                    .map(|space| {
                        let folder = Path::new(&space.path).file_name().unwrap_or_default();
                        one_line(
                            space.name.as_deref().unwrap_or(&folder.to_string_lossy()),
                            80,
                        )
                    })
                    .unwrap_or_default(),
                case,
                chat: chat.id,
                stop,
                at,
                branch: chat.branch.map(|branch| one_line(&branch, 200)),
                failed,
                in_row,
                asked: one_line(&asked, 300),
                said: excerpt,
                pictures,
            });
        }
        let mut db = self
            .inner
            .db
            .lock()
            .map_err(|_| anyhow::anyhow!("Intern storage unavailable"))?;
        let tx = db.transaction()?;
        for (case, chat, stop, at) in &moved_on {
            tx.execute(
                "INSERT OR IGNORE INTO intern_lead_cases(id,chat,stop,title,stopped_at,in_row,pictures,state,at) VALUES(?1,?2,?3,'',?4,0,'[]','closed',?5)",
                params![case, chat, stop, at.timestamp_millis(), now_ms],
            )?;
        }
        if !found.is_empty() {
            let unanswered: Vec<(String, String)> = tx
                .prepare("SELECT id,title FROM intern_lead_cases WHERE state='listed' ORDER BY stopped_at DESC LIMIT ?1")?
                .query_map([CHATS_PER_WAKE as i64], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<_>>()?;
            for chat in &found {
                tx.execute(
                    "INSERT OR IGNORE INTO intern_lead_cases(id,chat,stop,title,stopped_at,in_row,pictures,state,at) VALUES(?1,?2,?3,?4,?5,?6,?7,'listed',?8)",
                    params![
                        chat.case,
                        chat.chat,
                        chat.stop,
                        chat.title,
                        chat.at.timestamp_millis(),
                        chat.in_row,
                        serde_json::to_string(&chat.pictures)?,
                        now_ms
                    ],
                )?;
            }
            let told = notes(&tx)?;
            tx.execute("UPDATE intern_lead_state SET woken=?1,notes='[]'", [now_ms])?;
            // The lead has read the lists before this one.
            tx.execute(
                "UPDATE intern_events SET acknowledged=1 WHERE intern=?1 AND kind=?2",
                params![intern.id, KIND],
            )?;
            // A stop is listed once, so its case is only kept while a chat
            // that old could still be listed.
            tx.execute(
                "DELETE FROM intern_lead_cases WHERE state='closed' AND at<?1",
                [now_ms - 2 * RECENT],
            )?;
            let limit = (mode == LeadMode::Auto).then_some(intern.config.max_followups);
            let parts: Vec<&str> = found.iter().map(|chat| chat.case.as_str()).collect();
            Self::insert_event(
                &tx,
                &InternEvent {
                    id: format!("{EVENT}{}", supervision::event_id(&parts)),
                    intern_id: intern.id.clone(),
                    worker_chat_id: String::new(),
                    kind: KIND.into(),
                    summary: event_text(&found, &told, &unanswered, limit, now),
                    acknowledged: false,
                },
            )?;
        }
        tx.commit()?;
        if let Some(uploads) = docs.uploads().filter(|_| !found.is_empty()) {
            let kept = db
                .prepare("SELECT id FROM intern_lead_cases")?
                .query_map([], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            pictures::sweep(uploads, &kept);
        }
        Ok(found.len())
    }

    /// Hand a queued answer to its chat, unless the chat moved on meanwhile.
    pub(crate) fn deliver_lead_reply(
        &self,
        intern: &Intern,
        id: &str,
        case: &str,
        text: &str,
        sessions: &[Session],
        docs: &DocHost,
        chats: &ChatRuntime,
    ) -> Result<()> {
        let row: Option<(String, String, String)> = self
            .inner
            .db
            .lock()
            .map_err(|_| anyhow::anyhow!("Intern storage unavailable"))?
            .query_row(
                "SELECT chat,stop,title FROM intern_lead_cases WHERE id=?1",
                [case],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        let Some((chat, stop, title)) = row else {
            return self.outbox_phase(id, "cancelled", Some("the chat is no longer listed"));
        };
        let session = sessions
            .iter()
            .find(|s| s.chat_id == chat && s.device_id == self.inner.device);
        // Unreadable now isn't unanswered: the next pass looks again.
        let commands = docs.open(&chat)?.doc_arc().read_commands()?;
        // Queued by a pass that ended before it could say so.
        if commands.iter().any(|c| c.id == id) {
            return self.outbox_phase(id, "settled", None);
        }
        let moved_on = session.is_some_and(|session| {
            chat_stop(session)
                .filter(|(now, _)| *now == stop)
                .is_none_or(|(_, at)| commands.iter().any(|c| c.issued_at > at.timestamp_millis()))
        });
        let refused = if moved_on {
            "the chat had moved on".to_owned()
        } else if session.is_none() {
            "its chat can't be reached".to_owned()
        } else {
            let text = intern_message::envelope(intern, text);
            match chats.deliver(&chat, supervision::delivery(id.into(), text, None)) {
                Ok(_) => return self.outbox_phase(id, "settled", None),
                Err(error) => error.to_string(),
            }
        };
        self.outbox_phase(id, "cancelled", Some(&refused))?;
        let db = self
            .inner
            .db
            .lock()
            .map_err(|_| anyhow::anyhow!("Intern storage unavailable"))?;
        if !moved_on {
            // The chat still waits: the owner gets the card back with what
            // was to be sent. Without a card the lead is asked again.
            db.execute(
                "UPDATE intern_lead_cases SET state=CASE ask WHEN '' THEN 'listed' ELSE 'waiting' END,reply=?2 WHERE id=?1",
                [case, text],
            )?;
            self.inner.changed.send_modify(|n| *n = n.wrapping_add(1));
        }
        note(
            &db,
            format!("Your answer in {} wasn't sent: {refused}.", quoted(&title)),
        )
    }
}
