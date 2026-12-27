//! One path for messages that come from outside a chat: Slack replies, pull
//! request activity and Intern turns. A source only says what arrived; this
//! module decides whether it starts a turn, writes it once, keeps context
//! for the next turn and queues the run through the chat's command queue.
//!
//! CI repair, usage-limit resume and automations start turns without it on
//! purpose: CI repair checks that the chat is idle, reserves its attempt
//! and dispatches under the drain locks, so a Stop or a queued message in
//! between can never be overtaken (a queued run would also thaw a paused
//! queue); usage resume re-sends a turn the user already sent; automations
//! bring their own run request and admission.
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use sha2::{Digest, Sha256};
use zuse_doc::{SessionCommandPayload, SessionMessageEntry};
use zuse_model::{MessagePart, MessageRole, MessageStatus};
use zuse_protocol::WorktreeSpec;
use zuse_protocol::slack::MessageSource;

use super::ChatRuntime;
use crate::EngineError;

/// Messages in a row from one source, with nobody writing in the chat,
/// before further ones from it are only kept as context.
const LOOP_LIMIT: usize = 10;
/// Context notes kept per chat; only the latest matter by the next turn.
const NOTES_LIMIT: usize = 20;

/// A message from outside the chat.
#[derive(Clone, Debug, PartialEq)]
pub struct Delivery {
    /// Idempotency key, also the message and command id. Derive it from the
    /// chat and the outside event (see [`key`]): the same id twice is one
    /// message and one run.
    pub id: String,
    pub text: String,
    /// Appended to `text` only when the delivery starts a turn.
    pub instruction: Option<&'static str>,
    /// Who sent it, written on the message before any run so the transcript
    /// attributes it. `None` when the run attributes the turn itself
    /// (Intern turns are tagged at dispatch).
    pub source: Option<MessageSource>,
    pub wake: Wake,
    /// Start the turn in this worktree (an Intern worker's first turn).
    pub worktree: Option<WorktreeSpec>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wake {
    /// Start a turn. An archived chat refuses it with an error, so the
    /// sender keeps the message and retries.
    Always,
    /// Start a turn only while someone follows the chat: it is not
    /// archived, fewer than [`LOOP_LIMIT`] messages from this source came in
    /// a row since a person wrote, and, with `recent`, a person wrote within
    /// that window. Otherwise kept as context, like [`Wake::Never`].
    WhileFollowed { recent: Option<Duration> },
    /// Show it and hand it to the chat's next turn; never starts one.
    Never,
}

/// How a delivery from one of this computer's own sources reaches the chat
/// (see [`ChatRuntime::deliver_from`]).
#[derive(Debug)]
pub enum Admission {
    /// Handled like [`ChatRuntime::deliver`].
    Done(Delivered),
    /// This computer runs only admitted commands: the turn, for
    /// [`DocHost::admit_computer_command`], as an Intern's introduction is.
    ///
    /// [`DocHost::admit_computer_command`]: crate::DocHost::admit_computer_command
    Admit(zuse_doc::SessionCommandEntry),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Delivered {
    /// A run is queued (or already was, for a repeated id).
    Woke,
    /// Written and kept for the next turn; no run was queued.
    Kept,
}

/// A stable key for an outside event: the same parts give the same key.
pub fn key(parts: &[&str]) -> String {
    let mut hash = Sha256::new();
    for part in parts {
        hash.update(part.as_bytes());
        hash.update([0]);
    }
    format!("{:x}", hash.finalize())[..32].to_owned()
}

impl ChatRuntime {
    /// Put an outside message into a local chat. Whether it starts a turn
    /// follows [`Wake`]. A run is a queued command, so a paused queue
    /// thaws when it starts, as a typed message does; a message kept as
    /// context leaves the queue alone.
    pub fn deliver(&self, chat: &str, delivery: Delivery) -> Result<Delivered, EngineError> {
        match self.deliver_as(chat, delivery, None)? {
            Admission::Done(delivered) => Ok(delivered),
            Admission::Admit(_) => unreachable!("only an issuer's delivery is admitted"),
        }
    }

    /// [`Self::deliver`] for a source of this computer's own, `issuer`
    /// (`intern:<id>`). A computer that runs only admitted commands gets the
    /// turn back for [`DocHost::admit_computer_command`] instead of queueing
    /// it locally, which it would refuse.
    ///
    /// [`DocHost::admit_computer_command`]: crate::DocHost::admit_computer_command
    pub fn deliver_from(
        &self,
        chat: &str,
        delivery: Delivery,
        issuer: String,
    ) -> Result<Admission, EngineError> {
        self.deliver_as(chat, delivery, Some(issuer))
    }

    fn deliver_as(
        &self,
        chat: &str,
        delivery: Delivery,
        issuer: Option<String>,
    ) -> Result<Admission, EngineError> {
        let Delivery {
            id,
            text,
            instruction,
            source,
            wake,
            worktree,
        } = delivery;
        let row = self
            .docs
            .workspace()
            .and_then(|w| w.chat(chat).transpose())
            .transpose()?
            .ok_or_else(|| EngineError::Other("chat is gone".into()))?;
        let doc = self.docs.open(chat)?.doc_arc();
        let entries = doc.read_entries()?;
        let woke = match wake {
            Wake::Always => true,
            Wake::Never => false,
            Wake::WhileFollowed { recent } => {
                !row.archived
                    && followed(
                        &entries,
                        source.as_ref(),
                        recent,
                        chrono::Utc::now().timestamp_millis(),
                    )
            }
        };
        // Slack and GitHub speak into the user's own chat, which keeps its
        // access. Intern turns, which name no source, never gain it here.
        let users_chat = source.is_some();
        let prompt = match instruction {
            Some(instruction) if woke => format!("{text}\n\n{instruction}"),
            _ => text,
        };
        let mut written = false;
        if (source.is_some() || !woke) && !entries.iter().any(|e| e.id == id) {
            let mut parts = vec![MessagePart::Text {
                id: "t0".into(),
                text: prompt.clone(),
            }];
            if let Some(source) = source {
                parts.push(MessagePart::MessageSource {
                    id: "source".into(),
                    source,
                });
            }
            // The run reuses this entry by id.
            doc.push_message(&SessionMessageEntry {
                id: id.clone(),
                role: MessageRole::User,
                parts,
                created_at: chrono::Utc::now().timestamp_millis(),
                device_id: self.docs.device_id().to_owned(),
                status: Some(MessageStatus::Complete),
                continuation_of: None,
                duration_ms: None,
            })?;
            written = true;
        }
        if !woke {
            if written {
                self.notes.keep(chat, prompt);
            }
            return Ok(Admission::Done(Delivered::Kept));
        }
        let request = if users_chat {
            self.docs.continuation_request_from_chat_row(chat, &prompt)
        } else {
            self.docs.request_from_chat_row(chat, &prompt)
        };
        let mut request = request
            .ok_or_else(|| EngineError::Other("This chat can't take messages right now.".into()))?;
        // Nobody is there to approve a plan.
        request.plan = false;
        if worktree.is_some() {
            request.worktree = worktree;
        }
        let payload = SessionCommandPayload::Run {
            request,
            message_id: id.clone(),
        };
        if let Some(issuer) = issuer
            && self.docs.canonical_cloud_commands()
        {
            return Ok(Admission::Admit(crate::doc_host::computer_turn(
                id, payload, issuer,
            )));
        }
        self.docs
            .queue_identified_command(chat, payload, vec![], id)?;
        Ok(Admission::Done(Delivered::Woke))
    }
}

/// Whether someone still follows the chat, for a message from `source`.
fn followed(
    entries: &[SessionMessageEntry],
    source: Option<&MessageSource>,
    recent: Option<Duration>,
    now_ms: i64,
) -> bool {
    let kind = source.map(std::mem::discriminant);
    // A person wrote it, rather than the same source sending more.
    let person = |entry: &SessionMessageEntry| {
        entry.role == MessageRole::User
            && !entry.parts.iter().any(|p| {
                matches!(p, MessagePart::MessageSource { source, .. }
                    if Some(std::mem::discriminant(source)) == kind)
            })
    };
    let last_person = entries.iter().rposition(person);
    let streak = entries[last_person.map_or(0, |i| i + 1)..]
        .iter()
        .filter(|e| e.role == MessageRole::User)
        .count();
    if streak >= LOOP_LIMIT {
        return false;
    }
    match recent {
        Some(window) => last_person.is_some_and(|i| {
            now_ms - entries[i].created_at <= i64::try_from(window.as_millis()).unwrap_or(i64::MAX)
        }),
        None => true,
    }
}

/// Outside activity kept for each chat's next turn, taken as it is handed
/// to a run. Persisted, so a restart keeps what the agent has not read.
pub(super) struct Notes {
    path: Option<PathBuf>,
    chats: Mutex<BTreeMap<String, Vec<String>>>,
}

impl Notes {
    pub(super) fn open(store_root: Option<&Path>) -> Self {
        let path = store_root.map(|root| root.join("chat-context.json"));
        let chats = path
            .as_ref()
            .and_then(|path| std::fs::read(path).ok())
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        Self {
            path,
            chats: Mutex::new(chats),
        }
    }

    fn keep(&self, chat: &str, note: String) {
        let mut chats = lock(&self.chats);
        let notes = chats.entry(chat.to_owned()).or_default();
        notes.push(note);
        if notes.len() > NOTES_LIMIT {
            notes.drain(..notes.len() - NOTES_LIMIT);
        }
        self.save(&chats);
    }

    pub(super) fn take(&self, chat: &str) -> Option<String> {
        let mut chats = lock(&self.chats);
        let notes = chats.remove(chat)?;
        self.save(&chats);
        (!notes.is_empty()).then(|| {
            format!(
                "Activity since your last turn (no action was requested):\n\n{}",
                notes.join("\n\n")
            )
        })
    }

    fn save(&self, chats: &BTreeMap<String, Vec<String>>) {
        let Some(path) = &self.path else { return };
        let saved = serde_json::to_vec(chats)
            .map_err(std::io::Error::other)
            .and_then(|bytes| {
                let tmp = path.with_extension("json.tmp");
                std::fs::write(&tmp, bytes)?;
                std::fs::rename(&tmp, path)
            });
        if let Err(error) = saved {
            tracing::warn!(%error, "chat context could not be saved");
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;
    use zuse_protocol::pull_request_links::PullRequestEventKind;

    const DAY_MS: i64 = 24 * 60 * 60 * 1000;

    fn github() -> MessageSource {
        MessageSource::GitHub {
            text: "review".into(),
            repository: "o/r".into(),
            number: 1,
            url: String::new(),
            event: PullRequestEventKind::Review,
            author: None,
        }
    }

    fn entry(id: &str, at: i64, source: Option<MessageSource>) -> SessionMessageEntry {
        let mut parts = vec![MessagePart::Text {
            id: "t0".into(),
            text: id.into(),
        }];
        if let Some(source) = source {
            parts.push(MessagePart::MessageSource {
                id: "source".into(),
                source,
            });
        }
        SessionMessageEntry {
            id: id.into(),
            role: MessageRole::User,
            parts,
            created_at: at,
            device_id: "d".into(),
            status: Some(MessageStatus::Complete),
            continuation_of: None,
            duration_ms: None,
        }
    }

    #[test]
    fn keys_are_stable_and_keep_parts_apart() {
        assert_eq!(key(&["a", "t1"]), key(&["a", "t1"]));
        assert_ne!(key(&["a", "t1"]), key(&["a", "t2"]));
        // Separators keep ("ab","c") and ("a","bc") apart.
        assert_ne!(key(&["ab", "c"]), key(&["a", "bc"]));
        assert_eq!(key(&["a"]).len(), 32);
    }

    /// A source answering its own messages must stop waking the chat until
    /// a person writes again; other sources' messages count as people.
    #[test]
    fn a_long_run_from_one_source_stops_waking_until_a_person_writes() {
        let now = 10 * DAY_MS;
        let mut entries = vec![entry("person", now, None)];
        for i in 0..LOOP_LIMIT {
            entries.push(entry(&format!("g{i}"), now, Some(github())));
        }
        assert!(!followed(&entries, Some(&github()), None, now));
        let slack = MessageSource::Slack {
            text: "hi".into(),
            author: None,
            channel: None,
        };
        entries.push(entry("slack", now, Some(slack)));
        assert!(followed(&entries, Some(&github()), None, now));
    }

    #[test]
    fn a_recency_window_needs_a_person_inside_it() {
        let now = 10 * DAY_MS;
        let recent = Some(Duration::from_secs(3 * 24 * 60 * 60));
        assert!(!followed(&[], Some(&github()), recent, now));
        let stale = [entry("person", now - 4 * DAY_MS, None)];
        assert!(!followed(&stale, Some(&github()), recent, now));
        let fresh = [entry("person", now - DAY_MS, None)];
        assert!(followed(&fresh, Some(&github()), recent, now));
        assert!(followed(&[], Some(&github()), None, now));
    }

    #[test]
    fn notes_are_handed_over_once_and_survive_a_restart() {
        let dir = tempfile::tempdir().unwrap();
        let notes = Notes::open(Some(dir.path()));
        for i in 0..NOTES_LIMIT + 2 {
            notes.keep("c", format!("note {i}"));
        }
        let notes = Notes::open(Some(dir.path()));
        let text = notes.take("c").unwrap();
        assert!(!text.contains("note 1\n"), "oldest notes are dropped");
        assert!(text.ends_with(&format!("note {}", NOTES_LIMIT + 1)));
        assert_eq!(notes.take("c"), None);
        assert_eq!(Notes::open(Some(dir.path())).take("c"), None);
    }
}
