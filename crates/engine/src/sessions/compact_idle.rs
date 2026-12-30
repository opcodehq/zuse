//! Compacts a long chat that sits idle, or offers to, around the time its
//! provider stops keeping it cached. Reading such a chat again afterwards is
//! slow and uses far more of the person's plan than compacting it first.
use std::collections::HashSet;
use std::time::Duration;

use super::*;
use zuse_doc::{SessionCommandPayload, SessionCommandStatus};
use zuse_protocol::compact_idle::{CompactIdleOffer, CompactIdleSettings, CompactIdleWhen};

const COMMAND: &str = "/compact";

/// A shorter chat is quick to read again, and its details are worth more.
const LONG_CHAT_TOKENS: u64 = 100_000;

#[derive(Clone, Copy)]
struct Pace {
    /// Time for the compaction itself to reach the provider.
    lead_ms: i64,
    /// The person may still be reading the answer.
    settle_ms: i64,
    /// Timers stand still while a computer sleeps, so the clock is looked at.
    look_again: Duration,
}

const PACE: Pace = Pace {
    lead_ms: 2 * 60_000,
    settle_ms: 60_000,
    look_again: Duration::from_secs(30),
};

impl Pace {
    /// When a chat that is cached until `cached_until` is compacted, if there
    /// is time left for it.
    fn due(self, turn_ended: i64, cached_until: i64) -> Option<i64> {
        let at = (cached_until - self.lead_ms).max(turn_ended + self.settle_ms);
        (at < cached_until).then_some(at)
    }
}

pub(super) struct CompactIdle {
    /// Messages sent from here, until their turn starts.
    sent: Mutex<HashSet<String>>,
    chosen: watch::Sender<CompactIdleSettings>,
}

impl CompactIdle {
    pub fn new(chosen: CompactIdleSettings) -> Self {
        Self {
            sent: Default::default(),
            chosen: watch::Sender::new(chosen),
        }
    }
}

impl SessionsEngine {
    pub(crate) fn watch_compact_idle(&self) -> watch::Receiver<CompactIdleSettings> {
        self.inner.compact_idle.chosen.subscribe()
    }

    pub(crate) fn set_compact_idle(&self, settings: CompactIdleSettings) {
        self.inner.registry.set_compact_idle(settings);
        self.inner.compact_idle.chosen.send_replace(settings);
    }

    fn compact_idle_when(&self) -> CompactIdleWhen {
        self.inner.compact_idle.chosen.borrow().when
    }

    /// Whether to offer compacting the chat now, and every later change.
    pub(crate) fn watch_compact_idle_offer(
        &self,
        chat_id: String,
    ) -> Result<watch::Receiver<CompactIdleOffer>, EngineError> {
        self.follow_offer(chat_id, PACE)
    }

    fn follow_offer(
        &self,
        chat_id: String,
        pace: Pace,
    ) -> Result<watch::Receiver<CompactIdleOffer>, EngineError> {
        let mut queue = self.doc_handle(&chat_id)?.watch_queue();
        let mut sessions = self.inner.sessions_tx.subscribe();
        let mut chosen = self.watch_compact_idle();
        let (offer, watcher) = watch::channel(self.compact_idle_offer(&chat_id));
        // The task must not keep a retired engine alive.
        let inner = Arc::downgrade(&self.inner);
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = offer.closed() => return,
                    changed = sessions.changed() => if changed.is_err() { return },
                    changed = queue.changed() => if changed.is_err() { return },
                    changed = chosen.changed() => if changed.is_err() { return },
                    _ = tokio::time::sleep(pace.look_again) => {}
                }
                let Some(inner) = inner.upgrade() else { return };
                let now = SessionsEngine { inner }.compact_idle_offer(&chat_id);
                offer.send_if_modified(|before| std::mem::replace(before, now) != now);
            }
        });
        Ok(watcher)
    }

    /// Follow every chat of this engine, and compact those that are about to
    /// leave the cache if the person chose that.
    pub(crate) fn start_compacting_idle_chats(&self) {
        self.follow_idle_chats(PACE);
    }

    fn follow_idle_chats(&self, pace: Pace) {
        let mut sessions = self.inner.sessions_tx.subscribe();
        let inner = Arc::downgrade(&self.inner);
        tokio::spawn(async move {
            // The last completed turn seen, and when its chat is due.
            let mut chats: HashMap<String, (String, Option<i64>)> = HashMap::new();
            loop {
                let waiting = chats.values().any(|(_, due)| due.is_some());
                tokio::select! {
                    changed = sessions.changed() => if changed.is_err() { return },
                    _ = tokio::time::sleep(pace.look_again), if waiting => {}
                }
                let Some(inner) = inner.upgrade() else { return };
                if inner
                    .shutting_down
                    .load(std::sync::atomic::Ordering::Acquire)
                {
                    return;
                }
                let engine = SessionsEngine { inner };
                let rows = sessions.borrow_and_update().clone();
                chats.retain(|chat, _| rows.iter().any(|row| row.chat_id == *chat));
                for row in rows {
                    let Some(turn) = &row.last_completed_turn else {
                        continue;
                    };
                    if chats.get(&row.chat_id).is_none_or(|(seen, _)| seen != turn) {
                        let due = engine.compaction_due(&row, pace);
                        chats.insert(row.chat_id, (turn.clone(), due));
                    }
                }
                let now = now_ms();
                for (chat, (_, due)) in &mut chats {
                    if due.take_if(|at| *at <= now).is_some() {
                        engine.compact_before_expiry(chat, now);
                    }
                }
            }
        });
    }

    /// Whether the message was sent from here, so its turn needs no attention
    /// from the person. Asked once, when the turn starts.
    pub(super) fn sent_to_compact(&self, message_id: &str) -> Option<Arc<str>> {
        lock(&self.inner.compact_idle.sent)
            .take(message_id)
            .map(Arc::from)
    }

    fn compact_idle_offer(&self, chat_id: &str) -> CompactIdleOffer {
        let offered = self.compact_idle_when() != CompactIdleWhen::Never
            && self
                .long_idle_until(chat_id)
                .is_some_and(|cached_until| cached_until <= now_ms());
        CompactIdleOffer { offered }
    }

    /// A turn nobody asked for, such as a compaction, is not followed by one.
    fn compaction_due(&self, row: &Session, pace: Pace) -> Option<i64> {
        if row.last_completed_turn_automatic {
            return None;
        }
        let ended = row.last_completed_turn_at?.timestamp_millis();
        pace.due(ended, self.cached_until(&row.chat_id)?)
    }

    fn compact_before_expiry(&self, chat_id: &str, now: i64) {
        if self.compact_idle_when() != CompactIdleWhen::BeforeExpiry
            || self
                .long_idle_until(chat_id)
                .is_none_or(|cached_until| cached_until <= now)
        {
            return;
        }
        let (Some(host), Some(mut request)) = (self.inner.doc_host(), self.last_request(chat_id))
        else {
            return;
        };
        // Another model has nothing cached.
        let chosen = host
            .workspace()
            .and_then(|workspace| workspace.chat_config(chat_id));
        if chosen.is_some_and(|config| config.model != request.model) {
            return;
        }
        request.prompt = COMMAND.into();
        request.attachments.clear();
        request.resume = None;
        request.worktree = None;
        let message_id = new_id();
        lock(&self.inner.compact_idle.sent).insert(message_id.clone());
        let queued = host.queue_command(
            chat_id,
            SessionCommandPayload::Run {
                request,
                message_id: message_id.clone(),
            },
        );
        match queued {
            Ok(_) => tracing::info!(chat = %chat_id, "compacting before the prompt cache expires"),
            Err(error) => {
                lock(&self.inner.compact_idle.sent).remove(&message_id);
                tracing::warn!(chat = %chat_id, %error, "idle compaction was not sent");
            }
        }
    }

    /// Until when the chat is or was cached, if it is long and nothing goes
    /// on in it or waits for the person.
    fn long_idle_until(&self, chat_id: &str) -> Option<i64> {
        let idle = self.session_status(chat_id).is_none_or(|session| {
            session.status == SessionStatus::Idle && session.running_subagents == 0
        });
        if !idle || self.holds_background_work(chat_id) || self.waits_for_usage_limit(chat_id) {
            return None;
        }
        let chat = self.inner.workspace()?.chat(chat_id).ok()??;
        if chat.archived || chat.device_id != self.inner.device_id {
            return None;
        }
        // The agents that say how long, and take the command.
        let compacts = matches!(
            chat.config?.harness,
            HarnessId::ClaudeCode | HarnessId::ClaudeProxy | HarnessId::Zuse
        );
        let handle = self.doc_handle(chat_id).ok()?;
        let doc = handle.doc();
        let waiting = !doc.read_queue().ok()?.is_empty()
            || doc
                .read_commands()
                .ok()?
                .iter()
                .any(|command| command.status == SessionCommandStatus::Pending);
        let usage = doc.context_usage()?;
        let long = usage.tokens? >= LONG_CHAT_TOKENS;
        // An Intern manages its own context.
        let intern = self
            .inner
            .interns
            .get()
            .is_some_and(|interns| !matches!(interns.coordinator(chat_id), Ok(None)));
        (compacts && long && !waiting && !intern)
            .then_some(usage.cached_until)
            .flatten()
    }

    fn cached_until(&self, chat_id: &str) -> Option<i64> {
        let handle = self.doc_handle(chat_id).ok()?;
        handle.doc().context_usage()?.cached_until
    }
}

#[cfg(test)]
mod tests;
