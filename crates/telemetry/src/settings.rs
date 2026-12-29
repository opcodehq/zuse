//! The export settings and the export they start.
use crate::{
    export::{self, Export},
    plan::{Plan, Saved},
    turn::{Started, Turn},
    usage::{Sent, Usage},
};
use std::{
    io::Write,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};
use tokio::runtime::Handle;
use zuse_protocol::telemetry::{Change, Problem, Sending, Telemetry};

const FILE: &str = "telemetry.json";

/// The computer's export, on or off. Clones share it.
#[derive(Clone)]
pub struct Exporter(Arc<Inner>);

struct Inner {
    path: PathBuf,
    version: String,
    /// Missing in tests that open an engine without one. Nothing is sent then.
    runtime: Option<Handle>,
    variable: Box<dyn Fn(&str) -> Option<String> + Send + Sync>,
    state: Mutex<State>,
    sent: Mutex<Sent>,
}

struct State {
    saved: Saved,
    environment: Option<String>,
    problem: Option<Problem>,
    export: Option<Arc<Export>>,
}

impl Exporter {
    /// Reads the settings in `data_dir` and starts sending when they or the
    /// environment say so. Call it on the engine's runtime.
    pub fn open(data_dir: &Path, version: &str) -> Self {
        Self::with_variables(data_dir, version, |name| std::env::var(name).ok())
    }

    pub(crate) fn with_variables(
        data_dir: &Path,
        version: &str,
        variable: impl Fn(&str) -> Option<String> + Send + Sync + 'static,
    ) -> Self {
        let path = data_dir.join(FILE);
        let saved = std::fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        let this = Self(Arc::new(Inner {
            path,
            version: version.to_owned(),
            runtime: Handle::try_current().ok(),
            variable: Box::new(variable),
            state: Mutex::new(State {
                saved,
                environment: None,
                problem: None,
                export: None,
            }),
            sent: Mutex::default(),
        }));
        this.restart(&mut this.state());
        this
    }

    pub fn settings(&self) -> Telemetry {
        let state = self.state();
        Telemetry {
            enabled: state.saved.enabled,
            endpoint: state.saved.endpoint.clone(),
            has_headers: !state.saved.headers.is_empty(),
            environment: state.environment.clone(),
            sending: match (state.problem, &state.export) {
                (Some(problem), _) => Sending::Failing { problem },
                (None, Some(export)) => export.health.sending(),
                (None, None) => Sending::Off,
            },
        }
    }

    /// Saves new settings and uses them from here on. Turns that are running
    /// are not sent.
    pub fn change(&self, change: Change) -> std::io::Result<Telemetry> {
        {
            let mut state = self.state();
            let saved = changed(&state.saved, change);
            if saved != state.saved {
                write(&self.0.path, &saved)?;
                state.saved = saved;
                self.restart(&mut state);
            }
        }
        Ok(self.settings())
    }

    /// Tries settings without saving them.
    pub async fn test(&self, change: Change) -> Result<(), Problem> {
        let saved = Saved {
            enabled: true,
            ..changed(&self.state().saved, change)
        };
        let plan = Plan::new(&saved, &self.0.variable);
        if let Some(problem) = plan.problem {
            return Err(problem);
        }
        for target in plan.targets() {
            export::test(target).await?;
        }
        Ok(())
    }

    pub fn turn(&self, turn: Started) -> Turn {
        Turn::start(self.export(), turn)
    }

    pub fn is_on(&self) -> bool {
        self.state().export.is_some()
    }

    /// Whether tokens and cost have somewhere to go.
    pub fn wants_usage(&self) -> bool {
        self.export()
            .is_some_and(|export| export.instruments.is_some())
    }

    /// Sends what these records gained since the last call. They are all the
    /// ones to know about: one that is left out is forgotten.
    pub fn usage<'a>(&self, records: impl Iterator<Item = Usage<'a>>) {
        if let Some(export) = self.export() {
            lock(&self.0.sent).send(&export, records);
        }
    }

    /// Sends what is left, for at most `patience`.
    pub async fn close(&self, patience: Duration) {
        let Some(export) = self.state().export.take() else {
            return;
        };
        let _ = tokio::time::timeout(patience, stop(export)).await;
    }

    fn restart(&self, state: &mut State) {
        if let Some(before) = state.export.take() {
            drop(stop(before));
        }
        let plan = Plan::new(&state.saved, &self.0.variable);
        state.problem = plan.problem;
        if let Some(runtime) = &self.0.runtime
            && plan.targets().next().is_some()
        {
            match Export::start(&plan, &self.0.version, runtime) {
                Ok(export) => state.export = Some(Arc::new(export)),
                Err(problem) => state.problem = Some(problem),
            }
        }
        state.environment = plan.environment;
    }

    pub(crate) fn export(&self) -> Option<Arc<Export>> {
        self.state().export.clone()
    }

    fn state(&self) -> MutexGuard<'_, State> {
        lock(&self.0.state)
    }
}

/// Stops an export on a thread of its own, since a slow collector holds it up.
/// Not one of the runtime's: quitting would wait for those.
fn stop(export: Arc<Export>) -> tokio::sync::oneshot::Receiver<()> {
    let (done, stopped) = tokio::sync::oneshot::channel();
    std::thread::spawn(move || {
        export.stop();
        let _ = done.send(());
    });
    stopped
}

fn changed(saved: &Saved, change: Change) -> Saved {
    let endpoint = change.endpoint.trim().to_owned();
    Saved {
        enabled: change.enabled,
        headers: match change.headers {
            Some(headers) => headers.trim().to_owned(),
            // A key stays with the address it was saved for.
            None if endpoint == saved.endpoint => saved.headers.clone(),
            None => String::new(),
        },
        endpoint,
    }
}

fn write(path: &Path, saved: &Saved) -> std::io::Result<()> {
    let folder = path.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(folder)?;
    // A temporary file is its owner's to read, and stays so when it moves.
    let mut file = tempfile::NamedTempFile::new_in(folder)?;
    file.write_all(&serde_json::to_vec_pretty(saved)?)?;
    file.persist(path)?;
    Ok(())
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
