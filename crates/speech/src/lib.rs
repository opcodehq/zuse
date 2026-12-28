//! Speech to text on this computer.
//!
//! [`Speech`] owns the choices, their downloads and the recognizer process.
//! Audio stays in memory between the caller and that process: it is never
//! written to disk, logged or sent anywhere.
mod apple;
mod catalog;
mod download;
mod host;
#[cfg(test)]
mod tests;
mod vocabulary;
mod worker;

pub use host::{requested, run_blocking};

use catalog::Model;
use download::Progress;
use host::Recognizer;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;
use worker::Worker;
use zuse_protocol::dictation::{
    DictationOption, DictationReadiness as Readiness, DictationSource as Source, DownloadProblem,
};

/// A model that hears nothing for this long leaves memory. Loading it again
/// takes about as long as opening the microphone.
const IDLE: Duration = Duration::from_secs(60);
/// No phrase takes this long, even on a slow computer: the recognizer hangs.
const STUCK: Duration = Duration::from_secs(300);
const PROGRESS_EVERY: Duration = Duration::from_millis(200);

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum SpeechError {
    #[error("This computer can't dictate that way. Choose another in Settings → Voice.")]
    Unavailable,
    #[error("Download the speech model in Settings → Voice first.")]
    NotDownloaded,
    #[error("Speech recognition stopped unexpectedly. Your draft is safe; try again.")]
    Stopped,
    #[error("Speech recognition didn't work. Your draft is safe; try again.")]
    Failed,
}

#[derive(Clone)]
pub struct Speech(Arc<Inner>);

struct Inner {
    /// This program, started again as the recognizer.
    program: PathBuf,
    folder: PathBuf,
    models: Vec<Model>,
    idle: Duration,
    /// The language the system's recognizer listens for, when it has one.
    system: OnceLock<String>,
    options: watch::Sender<Vec<DictationOption>>,
    downloads: Mutex<HashMap<Source, CancellationToken>>,
    /// Phrases queue here: one model, one at a time.
    worker: tokio::sync::Mutex<Option<Worker>>,
    /// Counts uses, so an idle check knows whether anything came after it.
    uses: AtomicU64,
}

impl Speech {
    /// `folder` holds the downloaded models.
    pub fn new(folder: PathBuf) -> std::io::Result<Self> {
        let models = if host::supported_processor() {
            catalog::models()
        } else {
            Vec::new()
        };
        let speech = Self::with(std::env::current_exe()?, folder, models, IDLE);
        // Asking the system can take a moment, which starting Zuse shouldn't.
        let inner = Arc::downgrade(&speech.0);
        std::thread::Builder::new()
            .name("speech-system".into())
            .spawn(move || {
                if let Some(system) = apple::preferred()
                    && let Some(inner) = inner.upgrade()
                {
                    Self(inner).offer(system);
                }
            })?;
        Ok(speech)
    }

    /// Lists the system's recognizer first.
    fn offer(&self, system: apple::Preferred) {
        let _ = self.0.system.set(system.locale);
        self.0.options.send_modify(|options| {
            options.insert(
                0,
                DictationOption {
                    source: Source::System,
                    readiness: at_rest(system.installed),
                    size: None,
                },
            );
        });
    }

    fn with(program: PathBuf, folder: PathBuf, models: Vec<Model>, idle: Duration) -> Self {
        let on_disk = |model: &Model| {
            std::fs::metadata(folder.join(&model.file)).is_ok_and(|file| file.len() == model.size)
        };
        let options = models
            .iter()
            .map(|model| DictationOption {
                source: model.source,
                readiness: at_rest(on_disk(model)),
                size: Some(model.size),
            })
            .collect();
        Self(Arc::new(Inner {
            program,
            folder,
            models,
            idle,
            system: OnceLock::new(),
            options: watch::Sender::new(options),
            downloads: Mutex::default(),
            worker: tokio::sync::Mutex::default(),
            uses: AtomicU64::new(0),
        }))
    }

    /// What this computer can listen with, best first.
    pub fn watch(&self) -> watch::Receiver<Vec<DictationOption>> {
        self.0.options.subscribe()
    }

    /// Starts a download, or does nothing when one runs or none is needed.
    /// Progress and the outcome arrive through [`Self::watch`].
    pub fn download(&self, source: Source) -> Result<(), SpeechError> {
        let mut downloads = self.downloads();
        match self.readiness(source)? {
            Readiness::NeedsDownload | Readiness::Failed { .. } => {}
            _ => return Ok(()),
        }
        let cancel = CancellationToken::new();
        downloads.insert(source, cancel.clone());
        let model = self.0.models.iter().find(|model| model.source == source);
        self.set(
            source,
            Readiness::Downloading {
                received: model.map(|_| 0),
            },
        );
        let speech = self.clone();
        let model = model.cloned();
        tokio::spawn(async move {
            let work = async {
                match &model {
                    Some(model) => speech.fetch(model).await,
                    // The system fetches its own model when it first listens.
                    None => speech
                        .warm_now(source)
                        .await
                        .map_err(|_| DownloadProblem::Other),
                }
            };
            let outcome = tokio::select! {
                biased;
                () = cancel.cancelled() => None,
                outcome = work => Some(outcome),
            };
            if outcome.is_none()
                && let Some(model) = &model
            {
                let part = download::partial(&speech.0.folder.join(&model.file));
                let _ = tokio::fs::remove_file(part).await;
            }
            let mut downloads = speech.downloads();
            downloads.remove(&source);
            speech.set(
                source,
                match outcome {
                    None => Readiness::NeedsDownload,
                    Some(Ok(())) => Readiness::Ready,
                    Some(Err(problem)) => Readiness::Failed { problem },
                },
            );
        });
        Ok(())
    }

    async fn fetch(&self, model: &Model) -> Result<(), DownloadProblem> {
        let shown = Mutex::new(Instant::now());
        download::fetch(model, &self.0.folder.join(&model.file), |progress| {
            let readiness = match progress {
                Progress::Checking => Readiness::Checking,
                Progress::Received(received) => {
                    let mut shown = shown.lock().unwrap_or_else(PoisonError::into_inner);
                    if received > 0 && shown.elapsed() < PROGRESS_EVERY {
                        return;
                    }
                    *shown = Instant::now();
                    Readiness::Downloading {
                        received: Some(received),
                    }
                }
            };
            self.set(model.source, readiness);
        })
        .await
    }

    /// Stops a download and deletes what it fetched.
    pub fn cancel(&self, source: Source) {
        if let Some(cancel) = self.downloads().get(&source) {
            cancel.cancel();
        }
    }

    /// Deletes a downloaded model. The system keeps its own.
    pub async fn remove(&self, source: Source) -> Result<(), SpeechError> {
        let model = self
            .0
            .models
            .iter()
            .find(|model| model.source == source)
            .ok_or(SpeechError::Unavailable)?;
        if self.readiness(source)? != Readiness::Ready {
            return Ok(());
        }
        let mut worker = self.0.worker.lock().await;
        if let Some(worker) = worker.take() {
            // Windows can't delete a file a process still reads.
            worker.stop().await;
        }
        match tokio::fs::remove_file(self.0.folder.join(&model.file)).await {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                return Err(SpeechError::Failed);
            }
            _ => self.set(source, Readiness::NeedsDownload),
        }
        Ok(())
    }

    /// Loads the model ahead of the first phrase.
    pub async fn warm(&self, source: Source) -> Result<(), SpeechError> {
        if self.readiness(source)? != Readiness::Ready {
            return Err(SpeechError::NotDownloaded);
        }
        self.warm_now(source).await
    }

    async fn warm_now(&self, source: Source) -> Result<(), SpeechError> {
        let mut slot = self.0.worker.lock().await;
        *slot = Some(self.worker(slot.take(), source).await?);
        self.used();
        Ok(())
    }

    /// The words in a phrase of 16 kHz mono PCM16. Dropping the future stops
    /// the work.
    pub async fn transcribe(&self, source: Source, pcm: &[u8]) -> Result<String, SpeechError> {
        if self.readiness(source)? != Readiness::Ready {
            return Err(SpeechError::NotDownloaded);
        }
        let mut slot = self.0.worker.lock().await;
        // Out of the slot while it works: abandoned or failed, it ends here.
        let mut worker = self.worker(slot.take(), source).await?;
        let text = tokio::time::timeout(STUCK, worker.transcribe(pcm))
            .await
            .map_err(|_| SpeechError::Stopped)??;
        *slot = Some(worker);
        self.used();
        Ok(vocabulary::spell(text.trim()))
    }

    /// The running recognizer when it is the right one, or a new one.
    async fn worker(&self, running: Option<Worker>, source: Source) -> Result<Worker, SpeechError> {
        let recognizer = self.recognizer(source)?;
        match running {
            Some(worker) if worker.runs(&recognizer) => Ok(worker),
            // One model in memory at a time.
            _ => Worker::start(&self.0.program, recognizer).await,
        }
    }

    fn recognizer(&self, source: Source) -> Result<Recognizer, SpeechError> {
        if source == Source::System {
            let locale = self
                .0
                .system
                .get()
                .cloned()
                .ok_or(SpeechError::Unavailable)?;
            return Ok(Recognizer::System { locale });
        }
        self.0
            .models
            .iter()
            .find(|model| model.source == source)
            .map(|model| Recognizer::Model {
                file: self.0.folder.join(&model.file),
                threads: threads(),
            })
            .ok_or(SpeechError::Unavailable)
    }

    /// Ends the recognizer unless it is used again within the idle time.
    fn used(&self) {
        let use_ = self.0.uses.fetch_add(1, Ordering::Relaxed) + 1;
        let speech = Arc::downgrade(&self.0);
        let idle = self.0.idle;
        tokio::spawn(async move {
            tokio::time::sleep(idle).await;
            let Some(speech) = speech.upgrade() else {
                return;
            };
            let mut slot = speech.worker.lock().await;
            if speech.uses.load(Ordering::Relaxed) == use_ {
                slot.take();
            }
        });
    }

    fn readiness(&self, source: Source) -> Result<Readiness, SpeechError> {
        self.0
            .options
            .borrow()
            .iter()
            .find(|option| option.source == source)
            .map(|option| option.readiness)
            .ok_or(SpeechError::Unavailable)
    }

    fn set(&self, source: Source, readiness: Readiness) {
        self.0.options.send_modify(|options| {
            for option in options {
                if option.source == source {
                    option.readiness = readiness;
                }
            }
        });
    }

    fn downloads(&self) -> MutexGuard<'_, HashMap<Source, CancellationToken>> {
        self.0
            .downloads
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
}

fn at_rest(downloaded: bool) -> Readiness {
    if downloaded {
        Readiness::Ready
    } else {
        Readiness::NeedsDownload
    }
}

/// Half the processor, so the app and the agents keep the rest.
fn threads() -> usize {
    std::thread::available_parallelism()
        .map_or(2, |cores| cores.get() / 2)
        .clamp(1, 8)
}
