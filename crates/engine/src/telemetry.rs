//! What the engine measures for the user's own collector (`zuse-telemetry`):
//! turns as they run, and their tokens and cost from the usage history.
use crate::{doc_host::DocWriter, now_ms, usage::Usage, workspace_host::WorkspaceHost};
use chrono::{DateTime, Utc};
use std::{
    collections::HashMap,
    path::Path,
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};
use tokio::sync::Notify;
use zuse_protocol::HarnessId;
use zuse_telemetry::{Exporter, Started, Turn};

/// Agents write their usage down a moment after a turn, and a reading of it is
/// reused for five seconds.
const USAGE_SETTLES: Duration = Duration::from_secs(6);
/// How long an agent may add to a usage record.
const USAGE_GROWS: chrono::Duration = chrono::Duration::days(2);
/// How far from the chat's end its newest message can be.
const NEWEST_PARTS: usize = 8;

#[derive(Clone)]
pub struct Telemetry {
    pub exporter: Exporter,
    ended: Arc<Notify>,
    /// When the first turn that was measured started.
    since: Arc<Mutex<Option<DateTime<Utc>>>>,
}

impl Telemetry {
    pub fn open(data_dir: &Path) -> Self {
        Self {
            exporter: Exporter::open(data_dir, zuse_update::current_version()),
            ended: Arc::default(),
            since: Arc::default(),
        }
    }

    /// Starts to watch a turn. `message` is the one that asked for it.
    pub(crate) fn turn(&self, doc: &DocWriter, message: Option<&str>, turn: Started) -> Turn {
        if self.exporter.wants_usage() {
            lock(&self.since).get_or_insert_with(Utc::now);
        }
        self.exporter.turn(Started {
            queued: message
                .filter(|_| self.exporter.is_on())
                .and_then(|message| waited(doc, message)),
            ..turn
        })
    }

    pub(crate) fn turn_ended(&self) {
        self.ended.notify_one();
    }

    /// Sends what each finished turn added to the usage history. The history
    /// is only read while someone wants it.
    pub(crate) fn watch_usage(
        &self,
        usage: Usage,
        workspace: WorkspaceHost,
        device: String,
    ) -> tokio::task::JoinHandle<()> {
        let this = self.clone();
        tokio::spawn(async move {
            loop {
                this.ended.notified().await;
                let Some(since) = *lock(&this.since) else {
                    continue;
                };
                tokio::time::sleep(USAGE_SETTLES).await;
                if this.exporter.wants_usage() {
                    this.send_usage(&usage, &workspace, &device, since).await;
                }
            }
        })
    }

    async fn send_usage(
        &self,
        usage: &Usage,
        workspace: &WorkspaceHost,
        device: &str,
        since: DateTime<Utc>,
    ) {
        let (Ok(records), Ok(chats)) = (
            usage.attributed(workspace, device, false).await,
            workspace.read_chats(),
        ) else {
            tracing::debug!("usage history could not be read for telemetry");
            return;
        };
        let agents: HashMap<_, HarnessId> = chats
            .iter()
            .filter_map(|chat| Some((chat.id.as_str(), chat.config.as_ref()?.harness)))
            .collect();
        let since = since.max(Utc::now() - USAGE_GROWS);
        self.exporter.usage(
            records
                .iter()
                .filter(|record| record.usage.started_at >= since)
                .filter_map(|record| {
                    Some(zuse_telemetry::Usage {
                        id: &record.usage.id,
                        harness: *agents.get(record.chat_id.as_str())?,
                        model: &record.usage.model,
                        tokens: &record.usage.tokens,
                        cost_usd: record.usage.cost_usd,
                    })
                }),
        );
    }
}

/// How long a message waited for its turn: it keeps the time it was sent.
fn waited(doc: &DocWriter, message: &str) -> Option<Duration> {
    let sent = doc
        .read_opening_tail(NEWEST_PARTS)
        .ok()?
        .into_iter()
        .find(|entry| entry.id == message)?
        .created_at;
    u64::try_from(now_ms() - sent)
        .ok()
        .map(Duration::from_millis)
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
