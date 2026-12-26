//! Native root ownership and durable storage composition.
//!
//! Take the OS lease before reading a root journal and keep it until the host
//! has stopped its processes. A PID stamp is diagnostic, never lock authority.
use crate::{journal::JournalStore, *};
use sha2::{Digest, Sha256};
use std::{
    fs::{File, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    sync::Mutex,
};

/// Bound transient artifact/snapshot buffers across roots, not just per root.
fn storage_admission() -> Arc<tokio::sync::Semaphore> {
    static ADMISSION: std::sync::OnceLock<Arc<tokio::sync::Semaphore>> = std::sync::OnceLock::new();
    ADMISSION
        .get_or_init(|| Arc::new(tokio::sync::Semaphore::new(4)))
        .clone()
}

pub struct RootStore {
    directory: PathBuf,
    root_id: String,
    store: JournalStore,
    gate: Arc<tokio::sync::Mutex<()>>,
    owner: File,
}
impl RootStore {
    pub fn acquire(profile: &Path, root_id: &str) -> Result<Self, Error> {
        let digest = format!("{:x}", Sha256::digest(root_id.as_bytes()));
        let directory = profile.join("harness").join(digest);
        std::fs::create_dir_all(&directory).map_err(|_| Error::Storage)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o700))
                .map_err(|_| Error::Storage)?;
        }
        let mut options = OpenOptions::new();
        options.read(true).write(true).create(true).truncate(false);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut owner = options
            .open(directory.join("owner.lock"))
            .map_err(|_| Error::Storage)?;
        owner.try_lock().map_err(|error|match error {
            std::fs::TryLockError::WouldBlock=>Error::paused("Another runtime owns this Zuse conversation. Close it before recovering this journal."),
            std::fs::TryLockError::Error(_)=>Error::Storage,
        })?;
        let _ = owner.set_len(0);
        let _ = write!(owner, "{}", std::process::id());
        let _ = owner.flush();
        Ok(Self {
            root_id: root_id.into(),
            store: JournalStore::new(&directory).for_root(root_id),
            gate: Arc::new(tokio::sync::Mutex::new(())),
            directory,
            owner,
        })
    }
    pub fn directory(&self) -> &Path {
        &self.directory
    }
    pub fn load(&self) -> Result<Option<Checkpoint>, Error> {
        let state = self.store.load()?;
        if state
            .as_ref()
            .is_some_and(|state| state.root_id != self.root_id)
        {
            return Err(Error::InvalidCheckpoint);
        }
        Ok(state)
    }
    pub fn save(&self, state: &Checkpoint) -> Result<(), Error> {
        if state.root_id != self.root_id {
            return Err(Error::InvalidCheckpoint);
        }
        self.store.save(state)
    }
}
impl Drop for RootStore {
    fn drop(&mut self) {
        // Explicit unlock also handles forked children that have not exec'd yet.
        let _ = self.owner.unlock();
    }
}
struct NativeHost {
    inner: Arc<dyn Host>,
    store: Mutex<Option<Arc<RootStore>>>,
}
impl Drop for NativeHost {
    fn drop(&mut self) {
        // Large roots can leave free pages in glibc's worker arenas after their
        // histories are dropped. Reclaim only at final host destruction, never
        // per request or checkpoint. Other allocators/platforms retain their
        // normal policy. This changes neither allocator configuration nor data.
        #[cfg(all(target_os = "linux", target_env = "gnu"))]
        // SAFETY: malloc_trim has no pointer arguments and is thread-safe. It
        // releases only free pages; concurrent live allocations remain valid.
        unsafe {
            libc::malloc_trim(0);
        }
    }
}

impl NativeHost {
    fn storage(&self) -> std::sync::MutexGuard<'_, Option<Arc<RootStore>>> {
        self.store.lock().unwrap_or_else(|error| error.into_inner())
    }
}
#[async_trait]
impl Host for NativeHost {
    fn tools(&self) -> Tools {
        self.inner.tools()
    }
    fn replay_safe(&self, name: &str) -> bool {
        self.inner.replay_safe(name)
    }
    fn parallel_read(&self, name: &str) -> bool {
        self.inner.parallel_read(name)
    }
    fn notifications(&self, agent: &str) -> Vec<Mail> {
        self.inner.notifications(agent)
    }
    fn acknowledge_notifications(&self, agent: &str, ids: &[String]) {
        self.inner.acknowledge_notifications(agent, ids);
    }
    fn awaits_answer(&self, message: &str) -> bool {
        self.inner.awaits_answer(message)
    }
    async fn load(&self) -> Result<Option<Checkpoint>, Error> {
        let root = self.storage().as_ref().ok_or(Error::Storage)?.clone();
        let guard = root.gate.clone().lock_owned().await;
        let permit = storage_admission()
            .acquire_owned()
            .await
            .map_err(|_| Error::Interrupted)?;
        tokio::task::spawn_blocking(move || {
            let _guard = guard;
            let _permit = permit;
            root.load()
        })
        .await
        .map_err(|_| Error::Storage)?
    }
    async fn save(&self, state: &Checkpoint) -> Result<(), Error> {
        let root = self.storage().as_ref().ok_or(Error::Storage)?.clone();
        let guard = root.gate.clone().lock_owned().await;
        let permit = storage_admission()
            .acquire_owned()
            .await
            .map_err(|_| Error::Interrupted)?;
        if state.root_id != root.root_id {
            return Err(Error::InvalidCheckpoint);
        }
        let Some(prepared) = root.store.prepare(state)? else {
            return Ok(());
        };
        // The worker owns both lease and admission guard if its caller drops.
        tokio::task::spawn_blocking(move || {
            let _guard = guard;
            let _permit = permit;
            root.store.commit(prepared)
        })
        .await
        .map_err(|_| Error::Storage)?
    }
    fn coordinator(&self) -> bool {
        self.inner.coordinator()
    }
    async fn instructions(&self) -> Result<String, Error> {
        self.inner.instructions().await
    }
    async fn model(&self, input: ModelInput) -> Result<ModelOutput, Error> {
        self.inner.model(input).await
    }
    async fn execute(
        &self,
        name: &str,
        input: serde_json::Value,
        context: ToolContext,
    ) -> Result<ToolOutput, Error> {
        self.inner.execute(name, input, context).await
    }
    fn notify(&self, event: Event) {
        self.inner.notify(event);
    }
    async fn interrupt_agents(&self, ids: &[String]) -> Result<(), Error> {
        self.inner.interrupt_agents(ids).await
    }
    async fn close(&self) -> Result<(), Error> {
        let result = self.inner.close().await;
        // If close is cancelled, retain ownership until the host is dropped.
        // A second runtime must not recover processes still being cleaned up.
        if result.is_ok() {
            let root = self.storage().as_ref().cloned();
            if let Some(root) = root {
                let _drained = root.gate.lock().await;
                self.storage().take();
            }
        }
        result
    }
}
impl Engine {
    /// Native application entry point. The host supplies tools, model transport,
    /// instructions and events; this composition owns its journal and root lease.
    pub async fn open_native(
        profile: &Path,
        root_id: impl Into<String>,
        options: Options,
        host: Arc<dyn Host>,
    ) -> Result<Self, Error> {
        let root_id = root_id.into();
        let store = RootStore::acquire(profile, &root_id)?;
        Self::open_with_store(root_id, options, host, store).await
    }
    /// Construct native tools only after ownership is held. The factory receives
    /// the private root directory for artifacts; it must not start model work.
    pub async fn open_native_with<F, Fut>(
        profile: &Path,
        root_id: impl Into<String>,
        options: Options,
        create: F,
    ) -> Result<Self, Error>
    where
        F: FnOnce(PathBuf) -> Fut,
        Fut: std::future::Future<Output = Result<Arc<dyn Host>, Error>>,
    {
        let root_id = root_id.into();
        let store = RootStore::acquire(profile, &root_id)?;
        Self::open_native_owned(store, options, create).await
    }
    /// Continue from a journal inspected under its OS ownership lease. Ownership
    /// stays held through tool construction and runtime cleanup.
    pub async fn open_native_owned<F, Fut>(
        store: RootStore,
        options: Options,
        create: F,
    ) -> Result<Self, Error>
    where
        F: FnOnce(PathBuf) -> Fut,
        Fut: std::future::Future<Output = Result<Arc<dyn Host>, Error>>,
    {
        let root_id = store.root_id.clone();
        let host = create(store.directory().to_path_buf()).await?;
        Self::open_with_store(root_id, options, host, store).await
    }
    async fn open_with_store(
        root_id: String,
        options: Options,
        host: Arc<dyn Host>,
        store: RootStore,
    ) -> Result<Self, Error> {
        let host = Arc::new(NativeHost {
            inner: host,
            store: Mutex::new(Some(Arc::new(store))),
        });
        match Self::open(root_id, options, host.clone()).await {
            Ok(engine) => Ok(engine),
            Err(error) => {
                let _ = host.close().await;
                Err(error)
            }
        }
    }
}
