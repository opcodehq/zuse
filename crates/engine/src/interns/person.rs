//! A person's Stop on a thread holds until a person writes again, to that
//! thread or to its Intern. Both are read from what is stored: the Stops and
//! messages in the conversations, and the commands a person sent this
//! computer. Nothing an agent says about itself counts.
use super::*;
use crate::{DocHost, WorkspaceHost};
use zuse_protocol::presentation::intern_message;

/// What the Intern reads when it messages a thread a person stopped.
pub(super) const STOPPED: &str = "a person stopped this thread, so it stays stopped until they write to you or to the thread. Don't retry, and don't start another thread for the same work. Wait, or ask them whether to continue it (askUser on its issue, or in your reply)";

/// What a thread's conversation says a person did, whichever computer it
/// runs on.
#[derive(Debug, Default)]
struct Record {
    /// Every Stop, by command id, and when it was sent.
    stops: Vec<(String, i64)>,
    /// When a person last wrote to it.
    wrote: i64,
}

/// One row per conversation, a thread's or a coordinator's, in epoch
/// milliseconds: when a person last stopped it and last wrote to it, when its
/// follow-up count last started over, and that count while no Intern has it.
/// It outlives a release, so adopting the thread again changes nothing.
pub(super) fn create_tables(db: &Connection) -> Result<()> {
    let known: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='intern_person')",
        [],
        |r| r.get(0),
    )?;
    if known {
        return Ok(());
    }
    db.execute_batch("CREATE TABLE intern_person(chat TEXT PRIMARY KEY, stopped INTEGER NOT NULL DEFAULT 0, wrote INTEGER NOT NULL DEFAULT 0, reset INTEGER NOT NULL DEFAULT 0, followups INTEGER NOT NULL DEFAULT 0);")?;
    // Threads a person had already stopped stay stopped.
    let holds: Vec<(String, String)> = db
        .prepare("SELECT chat,reason FROM intern_worker_holds")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    for (chat, reason) in holds {
        if HoldSource::of(&reason) == HoldSource::User {
            raise(db, &chat, "stopped", crate::now_ms())?;
        }
    }
    Ok(())
}

fn raise(db: &Connection, chat: &str, column: &str, at: i64) -> Result<()> {
    db.execute(
        &format!("INSERT INTO intern_person(chat,{column}) VALUES(?1,?2) ON CONFLICT(chat) DO UPDATE SET {column}=max({column},excluded.{column})"),
        params![chat, at],
    )?;
    Ok(())
}
fn read(db: &Connection, chat: &str, column: &str) -> Result<i64> {
    Ok(db
        .query_row(
            &format!("SELECT {column} FROM intern_person WHERE chat=?1"),
            [chat],
            |r| r.get(0),
        )
        .optional()?
        .unwrap_or(0))
}
/// Now, and always after everything recorded so far: two commands in one
/// millisecond keep their order.
fn next(db: &Connection) -> Result<i64> {
    let last: i64 = db.query_row(
        "SELECT COALESCE(max(max(stopped,wrote,reset)),0) FROM intern_person",
        [],
        |r| r.get(0),
    )?;
    Ok(crate::now_ms().max(last + 1))
}

/// A person stopped `chat` from its Intern.
pub(super) fn stopped_now(db: &Connection, chat: &str) -> Result<()> {
    raise(db, chat, "stopped", next(db)?)
}
/// A person wrote to `chat` from its Intern, or to the Intern itself.
pub(super) fn wrote_now(db: &Connection, chat: &str) -> Result<()> {
    raise(db, chat, "wrote", next(db)?)
}
/// `chat`'s follow-up count starts over now.
pub(super) fn reset_now(db: &Connection, chat: &str) -> Result<()> {
    raise(db, chat, "reset", next(db)?)
}

/// When a person last wrote to the Intern, in any of its conversations.
pub(super) fn wrote_to_intern(db: &Connection, intern: &Intern) -> Result<i64> {
    let mut last = read(db, &intern.coordinator_chat_id, "wrote")?;
    for chat in &intern.previous_coordinator_chats {
        last = last.max(read(db, chat, "wrote")?);
    }
    Ok(last)
}
/// Whether a person stopped `chat` and no person has written since.
pub(super) fn stopped(db: &Connection, intern: &Intern, chat: &str) -> Result<bool> {
    let stopped = read(db, chat, "stopped")?;
    Ok(stopped > read(db, chat, "wrote")?.max(wrote_to_intern(db, intern)?))
}
/// Whether a person wrote to the Intern since `chat`'s count started over.
pub(super) fn wrote_since_reset(db: &Connection, intern: &Intern, chat: &str) -> Result<bool> {
    Ok(wrote_to_intern(db, intern)? > read(db, chat, "reset")?)
}

/// The Intern gave `worker` up; its count waits here.
pub(super) fn released(db: &Connection, worker: &InternWorker) -> Result<()> {
    raise(db, &worker.chat_id, "followups", 0)?;
    db.execute(
        "UPDATE intern_person SET followups=?2 WHERE chat=?1",
        params![worker.chat_id, worker.followups],
    )?;
    Ok(())
}
/// The follow-ups `worker` starts with when its Intern takes it on. Giving a
/// thread up and taking it back is not a new request.
pub(super) fn taken_on(db: &Connection, intern: &Intern, worker: &InternWorker) -> Result<u32> {
    let chat = &worker.chat_id;
    if read(db, chat, "reset")? == 0 {
        reset_now(db, chat)?;
    } else if !wrote_since_reset(db, intern, chat)? {
        let kept = u32::try_from(read(db, chat, "followups")?).unwrap_or(u32::MAX);
        return Ok(worker.followups.max(kept));
    }
    Ok(worker.followups)
}

/// A stored message as it was sent, or `None` when it is marked as an update
/// nobody typed. A coordinator's message can be stored with its brief in
/// front; its source keeps the words.
pub(super) fn typed(parts: &[zuse_model::MessagePart]) -> Option<String> {
    use zuse_model::MessagePart;
    use zuse_protocol::slack::MessageSource;
    let source = parts.iter().find_map(|part| match part {
        MessagePart::MessageSource { source, .. } => Some(source),
        _ => None,
    });
    match source {
        Some(MessageSource::Intern { typed: false, .. }) => None,
        Some(MessageSource::Intern { text, .. }) => Some(text.clone()),
        _ => parts.iter().find_map(|part| match part {
            MessagePart::Text { text, .. } => Some(text.clone()),
            _ => None,
        }),
    }
}

impl Record {
    fn of_messages<'a>(messages: impl Iterator<Item = (&'a str, &'a str, i64)>) -> i64 {
        messages
            .filter(|(id, text, _)| intern_message::written_by_person(id, text))
            .map(|(_, _, at)| at)
            .max()
            .unwrap_or(0)
    }
    fn of_chat(docs: &DocHost, chat: &str) -> Result<Self> {
        let handle = docs.open(chat)?;
        let doc = handle.doc_arc();
        let stops = doc
            .read_commands()?
            .into_iter()
            .filter(|c| matches!(c.payload, zuse_doc::SessionCommandPayload::Interrupt {}))
            .map(|c| (c.id, c.issued_at.min(crate::now_ms())))
            .collect();
        let entries = doc.read_entries()?;
        let messages: Vec<(&str, String, i64)> = entries
            .iter()
            .filter(|e| e.role == zuse_model::MessageRole::User)
            .filter_map(|e| Some((e.id.as_str(), typed(&e.parts)?, e.created_at)))
            .collect();
        Ok(Self {
            stops,
            wrote: Self::of_messages(messages.iter().map(|(id, text, at)| (*id, &**text, *at))),
        })
    }
    fn of_transcript(transcript: &remote_threads::ThreadTranscript) -> Self {
        Self {
            stops: transcript
                .stops
                .iter()
                .map(|stop| (stop.id.clone(), stop.at))
                .collect(),
            wrote: Self::of_messages(
                transcript
                    .messages
                    .iter()
                    .filter(|m| m.role == "user")
                    .map(|m| (&*m.id, &*m.text, m.created_at.unwrap_or(0))),
            ),
        }
    }
}

impl Interns {
    /// Reads from the conversations what a person last did to `chat` and
    /// wrote to its Intern. A thread on its own computer is asked for over
    /// the network: never call it on a runtime worker, or with a lock held.
    pub(crate) fn read_person(
        &self,
        docs: &DocHost,
        workspace: &WorkspaceHost,
        intern: &Intern,
        chat: &str,
    ) -> Result<()> {
        let thread = match (self.remote_threads(), self.cloud_thread(chat)?) {
            (Some(remote), Some(thread)) => Record::of_transcript(&remote.transcript(&thread)?),
            _ if workspace.chat(chat)?.is_some() => Record::of_chat(docs, chat)?,
            _ => Record::default(),
        };
        let mut wrote = vec![(chat, thread.wrote)];
        let previous = intern.previous_coordinator_chats.last();
        for coordinator in std::iter::once(&intern.coordinator_chat_id).chain(previous) {
            if workspace.chat(coordinator)?.is_some() {
                wrote.push((coordinator, Record::of_chat(docs, coordinator)?.wrote));
            }
        }
        let mut db = self
            .inner
            .db
            .lock()
            .map_err(|_| anyhow::anyhow!("Intern storage unavailable"))?;
        let tx = db.transaction()?;
        for (id, at) in thread.stops {
            // Interns' own Stops carry their outbox id. A person's Stop from
            // the Intern does too, and was recorded when it was sent.
            let own: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM intern_outbox WHERE id=?1)",
                [&id],
                |r| r.get(0),
            )?;
            if !own {
                raise(&tx, chat, "stopped", at)?;
            }
        }
        for (chat, at) in wrote.into_iter().filter(|(_, at)| *at > 0) {
            raise(&tx, chat, "wrote", at)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// The last look before a message leaves for a thread: a Stop pressed
    /// while it waited here holds it back too.
    pub(super) fn check_person_stop(
        &self,
        docs: &DocHost,
        workspace: &WorkspaceHost,
        intern: &Intern,
        chat: &str,
    ) -> Result<()> {
        self.read_person(docs, workspace, intern, chat)?;
        let db = self
            .inner
            .db
            .lock()
            .map_err(|_| anyhow::anyhow!("Intern storage unavailable"))?;
        if stopped(&db, intern, chat)? {
            return Err(remote_threads::ThreadRefused::new(STOPPED).into());
        }
        Ok(())
    }
}
