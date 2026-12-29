//! Durable usage-limit continuations, on unless turned off. Only
//! provider-supplied reset times are scheduled; an unknown reset always
//! requires a manual resume.
use super::*;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Wait past the reset, so a clock running slightly fast does not retry into
/// the same limit.
const RESET_BUFFER_MS: i64 = 2_000;

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Pending {
    harness: HarnessId,
    request: RunRequest,
    message_id: Option<String>,
    resets_at: Option<i64>,
    #[serde(default)]
    connection: Option<(String, i64)>,
    enabled: bool,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Saved {
    /// Replaces `enabled`, whose saved `false` was only the old default.
    #[serde(default)]
    opted_out: bool,
    pending: HashMap<String, Pending>,
}

impl Pending {
    fn same_turn(&self, other: &Self) -> bool {
        self.harness == other.harness
            && self.message_id == other.message_id
            && self.connection == other.connection
            && self.resets_at == other.resets_at
    }

    fn is_due(&self, now: i64) -> bool {
        self.enabled
            && self
                .resets_at
                .is_some_and(|at| at.saturating_add(RESET_BUFFER_MS) <= now)
    }
}

pub(super) struct Store {
    path: PathBuf,
    saved: Saved,
    // Message identities are turn generations, including warm-runtime follow-ups.
    current_turns: HashMap<String, String>,
    pub(super) stopped_runs: std::collections::HashSet<String>,
}
impl Store {
    pub(super) fn open(path: PathBuf) -> Self {
        let saved = match std::fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|error| {
                tracing::warn!(%error, "invalid usage resume store; starting empty");
                Saved::default()
            }),
            Err(_) => Saved::default(),
        };
        Self {
            path,
            saved,
            stopped_runs: Default::default(),
            current_turns: Default::default(),
        }
    }
    fn clear_pending(&mut self, chat: &str) -> Result<(), EngineError> {
        if self.saved.pending.contains_key(chat) {
            self.update(|saved| {
                saved.pending.remove(chat);
            })?;
        }
        Ok(())
    }

    fn begin_turn(&mut self, chat: &str, message_id: &str) -> Result<(), EngineError> {
        self.clear_pending(chat)?;
        self.current_turns
            .insert(chat.to_owned(), message_id.to_owned());
        Ok(())
    }

    fn cancel(&mut self, chat: &str, run_id: Option<&str>) -> Result<(), EngineError> {
        if let Some(run_id) = run_id {
            self.stopped_runs.insert(run_id.to_owned());
        }
        self.clear_pending(chat)
    }

    fn record(&mut self, chat: &str, run_id: &str, pending: Pending) -> Result<(), EngineError> {
        if self.stopped_runs.contains(run_id)
            || self
                .current_turns
                .get(chat)
                .is_some_and(|current| pending.message_id.as_ref() != Some(current))
        {
            return Ok(());
        }
        self.update(|saved| {
            saved.pending.insert(chat.to_owned(), pending);
        })
    }

    fn update(&mut self, change: impl FnOnce(&mut Saved)) -> Result<(), EngineError> {
        let mut next = self.saved.clone();
        change(&mut next);
        let temporary = self.path.with_extension("tmp");
        let bytes = serde_json::to_vec(&next).map_err(|e| EngineError::Other(e.to_string()))?;
        use std::io::Write;
        let mut file = std::fs::File::create(&temporary)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        std::fs::rename(temporary, &self.path)?;
        self.saved = next;
        Ok(())
    }
}

pub(super) fn is_usage_limit(message: &str) -> bool {
    let text = message.to_lowercase();
    [
        "usage limit",
        "rate limit",
        "rate_limit",
        "ratelimit",
        "quota exceeded",
        "limit reached",
        "hit your limit",
        "too many requests",
    ]
    .iter()
    .any(|s| text.contains(s))
}

impl SessionsEngine {
    pub fn set_usage_resume_connection(&self, connection: UsageResumeConnection) {
        let _ = self.inner.usage_resume_connection.set(connection);
    }
    pub fn set_usage_limit_observer(&self, observer: UsageLimitObserver) {
        let _ = self.inner.usage_limit_observer.set(observer);
    }
    pub fn usage_resume_status(&self, chat: Option<&str>) -> serde_json::Value {
        let store = lock(&self.inner.usage_resume);
        let pending = chat.and_then(|id| store.saved.pending.get(id));
        serde_json::json!({
            "enabled": !store.saved.opted_out,
            "pending": pending.map(|p| serde_json::json!({
                "resetsAt": p.resets_at, "enabled": p.enabled,
            })),
        })
    }

    pub(super) fn waits_for_usage_limit(&self, chat: &str) -> bool {
        lock(&self.inner.usage_resume)
            .saved
            .pending
            .contains_key(chat)
    }

    pub fn set_usage_resume(&self, chat: Option<&str>, enabled: bool) -> Result<(), EngineError> {
        lock(&self.inner.usage_resume).update(|saved| {
            if let Some(chat) = chat {
                if let Some(pending) = saved.pending.get_mut(chat) {
                    pending.enabled = enabled;
                }
            } else {
                saved.opted_out = !enabled;
                // Turning the preference off also cancels existing schedules.
                for pending in saved.pending.values_mut() {
                    pending.enabled = enabled;
                }
            }
        })?;
        self.start_usage_scheduler();
        Ok(())
    }

    pub(super) fn begin_usage_turn(&self, chat: &str, message_id: &str) -> Result<(), EngineError> {
        lock(&self.inner.usage_resume).begin_turn(chat, message_id)
    }

    pub(super) fn chat_scratch_root(&self) -> PathBuf {
        self.inner
            .scratch_root
            .get()
            .cloned()
            .unwrap_or_else(|| crate::repos::home_dir().join(".zuse").join("scratch"))
    }

    pub(super) fn cancel_usage_resume(&self, chat: &str) -> Result<(), EngineError> {
        // Lock order is runs → usage_resume, also used by remove_run. Holding
        // both prevents a late recording from recreating a stopped schedule.
        let runs = lock(&self.inner.runs);
        let mut store = lock(&self.inner.usage_resume);
        store.cancel(chat, runs.get(chat).map(|run| run.run_id.as_str()))
    }

    pub(super) fn record_usage_limit(
        &self,
        chat: &str,
        run_id: &str,
        harness: HarnessId,
        request: RunRequest,
        message_id: Option<String>,
        resets_at: Option<i64>,
        connection: Option<(String, i64)>,
    ) -> Result<(), EngineError> {
        let mut store = lock(&self.inner.usage_resume);
        let enabled = !store.saved.opted_out
            && (self.inner.usage_resume_connection.get().is_none() || connection.is_some());
        store.record(
            chat,
            run_id,
            Pending {
                harness,
                request,
                message_id,
                // A stale timestamp must not cause an immediate retry loop.
                resets_at: resets_at.filter(|time| *time > now_ms()),
                connection,
                enabled,
            },
        )?;
        drop(store);
        self.start_usage_scheduler();
        Ok(())
    }

    pub async fn resume_usage_limit(&self, chat: &str) -> Result<(), EngineError> {
        self.resume_usage_limit_inner(chat, false).await
    }

    async fn resume_usage_limit_inner(
        &self,
        chat: &str,
        scheduled: bool,
    ) -> Result<(), EngineError> {
        self.require_unarchived(chat)?;
        if self.has_run(chat) {
            return Err(EngineError::Other("This chat is already running.".into()));
        }
        let host = self
            .inner
            .doc_host()
            .ok_or_else(|| EngineError::Other("Chat host unavailable.".into()))?;
        let cwd = if let Some(workspace) = host.workspace() {
            let row = workspace
                .chat(chat)?
                .ok_or_else(|| EngineError::Other("Thread no longer exists.".into()))?;
            if row.device_id != self.inner.device_id {
                return Err(EngineError::Other(
                    "Thread moved to another computer.".into(),
                ));
            }
            row.cwd
                .as_deref()
                .map(|cwd| {
                    crate::repos::map_chat_cwd(cwd, &self.chat_scratch_root())
                        .map_err(EngineError::Other)
                })
                .transpose()?
        } else {
            None
        };
        let candidate = {
            let store = lock(&self.inner.usage_resume);
            if scheduled
                && !store
                    .saved
                    .pending
                    .get(chat)
                    .is_some_and(|p| p.is_due(now_ms()))
            {
                return Ok(());
            }
            store.saved.pending.get(chat).cloned().ok_or_else(|| {
                EngineError::Other("There is no usage-limit continuation to resume.".into())
            })?
        };
        let authorization = async {
            if let Some(resolve) = self.inner.usage_resume_connection.get() {
                let message = candidate.message_id.clone().ok_or_else(|| {
                    EngineError::Other("Send a new message to continue this chat.".into())
                })?;
                let connection = resolve(candidate.harness, Some((chat.to_owned(), message))).await?;
                if candidate.connection.is_none() || candidate.connection != connection {
                    return Err(EngineError::Other(
                        "The connection used for this turn changed. Send a new message to continue.".into(),
                    ));
                }
            }
            Ok::<_, EngineError>(())
        }.await;
        let pending = {
            let mut store = lock(&self.inner.usage_resume);
            let Some(pending) = store
                .saved
                .pending
                .get(chat)
                .filter(|pending| pending.same_turn(&candidate) && (!scheduled || pending.enabled))
                .cloned()
            else {
                // Stop or a new turn won while checking the provider.
                return Ok(());
            };
            authorization?;
            if cwd.as_deref().is_some_and(|cwd| cwd != pending.request.cwd) {
                return Err(EngineError::Other(
                    "The chat's working directory changed. Send a new message to continue there."
                        .into(),
                ));
            }
            // Persist the claim before dispatch. Reconnects and multiple clients
            // cannot dispatch the same schedule twice.
            store.update(|saved| {
                saved.pending.remove(chat);
            })?;
            pending
        };
        let mut request = pending.request.clone();
        request.resume = None; // Resolve the provider session using normal dispatch.
        lock(&self.inner.continuing_turns).insert(chat.to_owned());
        let started = host
            .dispatch_with_source_context(
                self,
                chat,
                pending.harness,
                request,
                pending.message_id.clone(),
            )
            .await;
        match started {
            Ok(run) => {
                if let Some(message) = &pending.message_id {
                    self.report_if_stopped(chat, message, &run);
                }
                Ok(())
            }
            Err(error) => {
                lock(&self.inner.continuing_turns).remove(chat);
                let mut pending = pending;
                pending.enabled = false; // A failed admission requires user action.
                lock(&self.inner.usage_resume).update(|saved| {
                    saved.pending.entry(chat.to_owned()).or_insert(pending);
                })?;
                Err(error)
            }
        }
    }

    pub(super) fn start_usage_scheduler(&self) {
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        if self
            .inner
            .usage_scheduler_started
            .swap(true, std::sync::atomic::Ordering::AcqRel)
        {
            return;
        }
        let weak = Arc::downgrade(&self.inner);
        runtime.spawn(async move {
            loop {
                tokio::time::sleep(std::time::Duration::from_secs(1)).await;
                let Some(inner) = weak.upgrade() else {
                    break;
                };
                if inner
                    .shutting_down
                    .load(std::sync::atomic::Ordering::Acquire)
                {
                    break;
                }
                let engine = SessionsEngine { inner };
                if !engine.agent_preparation_ready() || engine.inner.doc_host().is_none() {
                    continue;
                }
                let now = now_ms();
                let due: Vec<String> = lock(&engine.inner.usage_resume)
                    .saved
                    .pending
                    .iter()
                    .filter(|(_, p)| p.is_due(now))
                    .map(|(id, _)| id.clone())
                    .collect();
                for chat in due {
                    if engine.has_run(&chat) {
                        continue;
                    }
                    if let Err(error) = engine.resume_usage_limit_inner(&chat, true).await {
                        tracing::warn!(%chat, %error, "usage-limit auto-resume failed");
                        let _ = engine.set_usage_resume(Some(&chat), false);
                    }
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stop_wins_over_recording_in_either_order() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(dir.path().join("resume.json"));
        let pending = || Pending {
            harness: HarnessId::Mock,
            request: serde_json::from_value(
                serde_json::json!({"prompt":"finish","cwd":"/tmp","sandbox":"workspace-write"}),
            )
            .unwrap(),
            message_id: Some("message".into()),
            resets_at: Some(now_ms() + 60_000),
            connection: None,
            enabled: true,
        };
        // Stop can arrive before the errored turn persists its continuation.
        store.cancel("chat", Some("stopped-run")).unwrap();
        store.record("chat", "stopped-run", pending()).unwrap();
        assert!(!store.saved.pending.contains_key("chat"));
        // A different chat and a later run in the stopped chat still work.
        store.record("other", "other-run", pending()).unwrap();
        store.record("chat", "new-run", pending()).unwrap();
        assert!(store.saved.pending.contains_key("other"));
        assert!(store.saved.pending.contains_key("chat"));
        // Recording before Stop must also leave no scheduled continuation.
        store.cancel("chat", Some("new-run")).unwrap();
        assert!(!store.saved.pending.contains_key("chat"));
        assert!(
            Store::open(store.path.clone())
                .saved
                .pending
                .contains_key("other")
        );
        assert!(
            !Store::open(store.path.clone())
                .saved
                .pending
                .contains_key("chat")
        );
    }

    #[test]
    fn new_message_rejects_late_recording_but_keeps_warm_followups() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(dir.path().join("resume.json"));
        let pending = |message: &str| Pending {
            harness: HarnessId::Mock,
            request: serde_json::from_value(serde_json::json!({
                "prompt": "finish", "cwd": "/tmp", "sandbox": "workspace-write"
            }))
            .unwrap(),
            message_id: Some(message.into()),
            resets_at: Some(now_ms() + 60_000),
            connection: None,
            enabled: true,
        };
        store.begin_turn("chat", "first").unwrap();
        store.record("chat", "warm-run", pending("first")).unwrap();
        // New admission clears a saved continuation before the old run exits.
        store.begin_turn("chat", "followup").unwrap();
        store.record("chat", "warm-run", pending("first")).unwrap();
        assert!(!store.saved.pending.contains_key("chat"));
        assert!(
            !Store::open(store.path.clone())
                .saved
                .pending
                .contains_key("chat")
        );
        // A consumed follow-up may still pause in that same warm runtime.
        store
            .record("chat", "warm-run", pending("followup"))
            .unwrap();
        assert_eq!(
            store.saved.pending["chat"].message_id.as_deref(),
            Some("followup")
        );
        // An incompatible new dispatch also invalidates the dying runtime.
        store.begin_turn("chat", "replacement").unwrap();
        store
            .record("chat", "warm-run", pending("followup"))
            .unwrap();
        assert!(!store.saved.pending.contains_key("chat"));
        store
            .record("chat", "replacement-run", pending("replacement"))
            .unwrap();
        assert!(store.saved.pending.contains_key("chat"));
    }

    #[test]
    fn auto_resume_is_on_until_turned_off() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("resume.json");
        // Saved when auto-resume was off by default.
        std::fs::write(&path, r#"{"enabled":false,"pending":{}}"#).unwrap();
        let mut store = Store::open(path.clone());
        assert!(!store.saved.opted_out);
        store.update(|saved| saved.opted_out = true).unwrap();
        assert!(Store::open(path).saved.opted_out);
    }
}
