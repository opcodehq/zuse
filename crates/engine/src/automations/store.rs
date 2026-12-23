use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::Mutex,
};
use zuse_doc::SessionCommandEntry;
use zuse_protocol::automation::*;

pub const MAX_RECORDS: usize = 2000;
pub const RETENTION_MS: i64 = 7 * 24 * 60 * 60 * 1000;
const MAX_BYTES: usize = 8 * 1024 * 1024;
#[derive(Clone, Default, Serialize, Deserialize)]
pub struct State {
    pub definitions: BTreeMap<String, Automation>,
    pub cursors: BTreeMap<String, Vec<Option<i64>>>,
    pub runs: Vec<StoredRun>,
    #[serde(default)]
    pub cloud_receipts: BTreeMap<String, CloudReceipt>,
    /// The chat each `reuse_session` automation continues, by automation ID.
    #[serde(default)]
    pub reused_sessions: BTreeMap<String, String>,
    /// When each check-in last looked for anything new, by automation ID.
    #[serde(default)]
    pub checked: BTreeMap<String, i64>,
}
impl State {
    pub fn run(&mut self, id: &str) -> Result<&mut StoredRun, String> {
        self.runs
            .iter_mut()
            .find(|r| r.view.id == id)
            .ok_or_else(|| "Run not found".into())
    }
    /// Forget an automation; its unfinished runs are cancelled.
    pub fn remove(&mut self, id: &str) {
        self.definitions.remove(id);
        self.cursors.remove(id);
        self.reused_sessions.remove(id);
        self.checked.remove(id);
        for run in &mut self.runs {
            if run.view.automation_id == id && !run.view.status.terminal() {
                super::finish(run, AutomationRunStatus::Cancelled, None);
            }
        }
    }
}
#[derive(Clone, Serialize, Deserialize)]
pub struct StoredRun {
    pub view: AutomationRun,
    pub config: AutomationConfig,
    pub event: AutomationDispatch,
    pub command: Option<SessionCommandEntry>,
    pub journal_seq: u64,
    #[serde(default)]
    pub cloud_launch_pending: bool,
    #[serde(default)]
    pub cloud_owner: Option<String>,
    #[serde(default)]
    pub cloud_attempts: u32,
    #[serde(default)]
    pub cloud_retry_at: i64,
    /// Why Zuse, not the user, is stopping this run.
    #[serde(default)]
    pub stop_reason: Option<String>,
    /// The run ended, and threads an Intern handed work to in it still spend.
    #[serde(default)]
    pub threads_open: bool,
    #[serde(default)]
    pub notification_sent: bool,
    #[serde(default)]
    pub notification_delivered: Vec<String>,
    #[serde(default)]
    pub notification_attempts: u32,
    #[serde(default)]
    pub notification_retry_at: i64,
}
impl StoredRun {
    /// Whether this run keeps later ones of its automation waiting. Once a
    /// Intern has it, the Intern's own queue takes over: later events are
    /// handed over too and can share its next turn. Only an Intern's own
    /// schedule waits, so a slow run isn't piled up behind itself.
    pub fn holds_slot(&self) -> bool {
        let handed_over = self.config.action == AutomationAction::Intern
            && self.view.status == AutomationRunStatus::Running;
        !self.view.status.terminal()
            && (!handed_over
                || (!self.config.queue.enabled && scoped_intern(&self.config.project_id).is_some()))
    }
}
#[derive(Clone, Serialize, Deserialize)]
pub struct CloudReceipt {
    pub run_id: String,
    pub result_sent: bool,
    #[serde(default)]
    pub acknowledged: bool,
}
pub struct Store {
    path: PathBuf,
    state: Mutex<State>,
    changes: tokio::sync::watch::Sender<u64>,
}
impl Store {
    pub fn open(root: &Path) -> Result<Self, String> {
        std::fs::create_dir_all(root).map_err(|e| e.to_string())?;
        let path = root.join("automations-v1.json");
        let state = match std::fs::File::open(&path) {
            Ok(file) => {
                let mut bytes = Vec::new();
                file.take(MAX_BYTES as u64 + 1)
                    .read_to_end(&mut bytes)
                    .map_err(|e| e.to_string())?;
                if bytes.len() > MAX_BYTES {
                    return Err("Automation store exceeds capacity".into());
                }
                serde_json::from_slice(&bytes)
                    .map_err(|e| format!("Cannot read automation store: {e}"))?
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => State::default(),
            Err(e) => return Err(e.to_string()),
        };
        Ok(Self {
            path,
            state: Mutex::new(state),
            changes: tokio::sync::watch::channel(0).0,
        })
    }
    pub fn watch(&self) -> tokio::sync::watch::Receiver<u64> {
        self.changes.subscribe()
    }
    pub fn read(&self) -> State {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }
    pub fn update<T>(&self, f: impl FnOnce(&mut State) -> Result<T, String>) -> Result<T, String> {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut next = state.clone();
        next.runs.retain(|r| {
            !r.view.status.terminal()
                || r.view
                    .finished_at
                    .is_none_or(|at| at >= crate::now_ms() - RETENTION_MS)
        });
        let retained: std::collections::HashSet<_> =
            next.runs.iter().map(|r| r.view.id.clone()).collect();
        next.cloud_receipts
            .retain(|_, r| retained.contains(&r.run_id));
        let value = f(&mut next)?;
        if next.definitions.len() > 100 || next.runs.len() > MAX_RECORDS {
            return Err("Automation capacity reached; retry after retained receipts expire".into());
        }
        let bytes = serde_json::to_vec(&next).map_err(|e| e.to_string())?;
        if bytes.len() > MAX_BYTES {
            return Err("Automation store exceeds capacity".into());
        }
        let parent = self.path.parent().unwrap();
        let mut tmp = tempfile::NamedTempFile::new_in(parent).map_err(|e| e.to_string())?;
        tmp.write_all(&bytes)
            .and_then(|_| tmp.as_file().sync_all())
            .map_err(|e| e.to_string())?;
        tmp.persist(&self.path).map_err(|e| e.to_string())?;
        // Rename has already changed the visible file. Keep memory aligned
        // even if syncing the directory reports an uncertain durable commit.
        *state = next;
        #[cfg(unix)]
        std::fs::File::open(parent)
            .and_then(|f| f.sync_all())
            .map_err(|e| e.to_string())?;
        self.changes.send_modify(|n| *n = n.wrapping_add(1));
        Ok(value)
    }
}
