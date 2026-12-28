//! Keeps this computer from sleeping while agents work on it, as the person
//! chose, and says for which chats. The system calls are `zuse_keep_awake`'s.
use std::collections::{BTreeSet, HashMap};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, PoisonError, Weak};
use std::time::Duration;

use tokio::sync::{Notify, watch};
use tokio_util::sync::CancellationToken;
use zuse_keep_awake::Refused;
use zuse_protocol::keep_awake::{
    KeepAwakeStatus, KeepAwakeUnavailable, KeepAwakeWhen, SetKeepAwakeRequest,
};

use crate::EngineError;

/// How often the charger is looked at while agents work.
const RECHECK: Duration = Duration::from_secs(30);

/// The system this computer runs.
trait Power: Send + Sync + 'static {
    /// Blocks for a moment.
    fn hold(&self) -> Result<Box<dyn Held>, Refused>;
    fn on_battery(&self) -> bool;
}

/// Keeps the computer awake until dropped.
trait Held: Send {
    fn active(&mut self) -> bool;
}

struct System;

impl Power for System {
    fn hold(&self) -> Result<Box<dyn Held>, Refused> {
        zuse_keep_awake::hold().map(|hold| Box::new(hold) as Box<dyn Held>)
    }
    fn on_battery(&self) -> bool {
        zuse_keep_awake::on_battery()
    }
}

impl Held for zuse_keep_awake::Hold {
    fn active(&mut self) -> bool {
        zuse_keep_awake::Hold::active(self)
    }
}

/// What the workspaces open in this process share: the person's choice, and
/// which of them hold the computer awake.
struct Computer {
    file: PathBuf,
    when: watch::Sender<KeepAwakeWhen>,
    holding: watch::Sender<BTreeSet<String>>,
}

impl Computer {
    fn shared(data_dir: &Path) -> Arc<Self> {
        static OPEN: LazyLock<Mutex<HashMap<PathBuf, Weak<Computer>>>> =
            LazyLock::new(Default::default);
        let file = data_dir.join("keep-awake.json");
        let mut open = OPEN.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(computer) = open.get(&file).and_then(Weak::upgrade) {
            return computer;
        }
        open.retain(|_, computer| computer.strong_count() > 0);
        let when = std::fs::read(&file)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<SetKeepAwakeRequest>(&bytes).ok())
            .map(|saved| saved.when)
            .unwrap_or_default();
        let computer = Arc::new(Self {
            file: file.clone(),
            when: watch::Sender::new(when),
            holding: watch::Sender::default(),
        });
        open.insert(file, Arc::downgrade(&computer));
        computer
    }

    fn choose(&self, when: KeepAwakeWhen) -> Result<(), EngineError> {
        let folder = self.file.parent().expect("the file is in the data folder");
        let mut file = tempfile::NamedTempFile::new_in(folder)?;
        serde_json::to_writer(&mut file, &SetKeepAwakeRequest { when })
            .map_err(|error| EngineError::Other(error.to_string()))?;
        file.flush()?;
        file.persist(&self.file)
            .map_err(|error| EngineError::Io(error.error))?;
        self.when.send_replace(when);
        Ok(())
    }
}

/// One workspace's part in it.
#[derive(Clone)]
pub(crate) struct KeepAwake {
    computer: Arc<Computer>,
    status: watch::Receiver<KeepAwakeStatus>,
    asked: Arc<Notify>,
    stop: CancellationToken,
}

impl KeepAwake {
    /// Follow `at_work`, the chats with work to protect, until
    /// [`Self::stop`].
    pub fn start(data_dir: &Path, at_work: watch::Receiver<Vec<String>>) -> Self {
        Self::with_power(data_dir, at_work, Arc::new(System))
    }

    fn with_power(
        data_dir: &Path,
        at_work: watch::Receiver<Vec<String>>,
        power: Arc<dyn Power>,
    ) -> Self {
        let computer = Computer::shared(data_dir);
        let (status, watcher) = watch::channel(KeepAwakeStatus {
            when: *computer.when.borrow(),
            ..Default::default()
        });
        let this = Self {
            computer,
            status: watcher,
            asked: Arc::new(Notify::new()),
            stop: CancellationToken::new(),
        };
        let keeper = Keeper {
            id: crate::new_id(),
            computer: this.computer.clone(),
            power,
            status,
            hold: None,
            refused: None,
            tried: false,
        };
        tokio::spawn(keeper.run(at_work, this.asked.clone(), this.stop.clone()));
        this
    }

    /// The status now and every later change. The first to ask makes sure it
    /// says whether this computer can be kept awake at all.
    pub fn watch(&self) -> watch::Receiver<KeepAwakeStatus> {
        self.asked.notify_one();
        self.status.clone()
    }

    pub fn choose(&self, when: KeepAwakeWhen) -> Result<KeepAwakeStatus, EngineError> {
        self.computer.choose(when)?;
        Ok(KeepAwakeStatus {
            when,
            ..self.status.borrow().clone()
        })
    }

    /// Let the computer sleep and do nothing more.
    pub fn stop(&self) {
        self.stop.cancel();
    }
}

struct Keeper {
    /// This workspace among those of the computer.
    id: String,
    computer: Arc<Computer>,
    power: Arc<dyn Power>,
    status: watch::Sender<KeepAwakeStatus>,
    hold: Option<Box<dyn Held>>,
    /// The system said no. It is asked again for the next work.
    refused: Option<KeepAwakeUnavailable>,
    /// The system answered at least once.
    tried: bool,
}

impl Drop for Keeper {
    fn drop(&mut self) {
        self.tell_others(false);
    }
}

impl Keeper {
    async fn run(
        mut self,
        mut at_work: watch::Receiver<Vec<String>>,
        asked: Arc<Notify>,
        stop: CancellationToken,
    ) {
        let mut when = self.computer.when.subscribe();
        let mut others = self.computer.holding.subscribe();
        loop {
            let chats = at_work.borrow_and_update().clone();
            let chosen = *when.borrow_and_update();
            tokio::select! {
                _ = stop.cancelled() => return,
                _ = self.follow(chosen, chats.clone()) => {}
            }
            tokio::select! {
                _ = stop.cancelled() => return,
                changed = at_work.changed() => {
                    if changed.is_err() {
                        return;
                    }
                    if chats.is_empty() {
                        self.refused = None;
                    }
                }
                _ = when.changed() => self.refused = None,
                _ = others.changed() => {}
                _ = asked.notified(), if !self.tried => {
                    self.ask().await;
                }
                _ = tokio::time::sleep(RECHECK), if !chats.is_empty() => {}
            }
        }
    }

    /// Hold the computer awake or let it go, and say so.
    async fn follow(&mut self, when: KeepAwakeWhen, chats: Vec<String>) {
        let on_battery =
            !chats.is_empty() && when == KeepAwakeWhen::PluggedIn && self.power.on_battery();
        let wanted = !chats.is_empty() && when != KeepAwakeWhen::Never && !on_battery;
        if !wanted {
            self.let_go().await;
        } else if !self.hold.as_mut().is_some_and(|hold| hold.active()) && self.refused.is_none() {
            self.hold = self.ask().await;
            tracing::info!(held = self.hold.is_some(), ?chats, "keep awake");
        }
        self.tell_others(self.hold.is_some());
        let next = KeepAwakeStatus {
            when,
            unavailable: self.refused,
            chats: if self.hold.is_some() {
                chats
            } else {
                Vec::new()
            },
            elsewhere: self
                .computer
                .holding
                .borrow()
                .iter()
                .any(|id| *id != self.id),
            on_battery,
        };
        self.status.send_if_modified(|status| {
            let changed = *status != next;
            *status = next;
            changed
        });
    }

    /// Ask the system for a hold, and remember whether it gives any.
    async fn ask(&mut self) -> Option<Box<dyn Held>> {
        let power = self.power.clone();
        let answer = tokio::task::spawn_blocking(move || power.hold())
            .await
            .unwrap_or_else(|error| Err(Refused::Unavailable(error.to_string())));
        self.tried = true;
        self.refused = answer.as_ref().err().map(|refused| {
            tracing::info!(?refused, "this computer cannot be kept awake");
            match refused {
                Refused::NotAllowed => KeepAwakeUnavailable::NoLoginSession,
                Refused::Unavailable(_) => KeepAwakeUnavailable::Unsupported,
            }
        });
        answer.ok()
    }

    async fn let_go(&mut self) {
        if let Some(hold) = self.hold.take() {
            // Ending a helper program takes a moment.
            let _ = tokio::task::spawn_blocking(move || drop(hold)).await;
            tracing::info!("the computer may sleep again");
        }
    }

    fn tell_others(&self, holds: bool) {
        self.computer.holding.send_if_modified(|holding| {
            if holds {
                holding.insert(self.id.clone())
            } else {
                holding.remove(&self.id)
            }
        });
    }
}

#[cfg(test)]
mod tests;
