//! A settings change replaces the registry for future turns, retiring desktop
//! authority on existing scopes without disturbing unrelated MCP servers.
use crate::Registry;
use std::{
    path::{Path, PathBuf},
    sync::{Arc, RwLock},
};
use zuse_harness::Error;

pub struct LiveRegistry {
    pub setup_admission: tokio::sync::Mutex<()>,
    profile: PathBuf,
    /// The registry and how many settings changes preceded it.
    current: RwLock<(u64, Arc<Registry>)>,
}
impl LiveRegistry {
    pub fn load(profile: &Path) -> Result<Arc<Self>, Error> {
        Ok(Arc::new(Self {
            setup_admission: tokio::sync::Mutex::new(()),
            profile: profile.into(),
            current: RwLock::new((0, Registry::load(profile)?)),
        }))
    }
    pub fn current(&self) -> Arc<Registry> {
        self.current
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .1
            .clone()
    }
    /// The settings generation granting computer use, `None` while it is off.
    /// Runtimes that loaded their tools under another answer are out of date.
    pub fn computer_use(&self) -> Option<u64> {
        let current = self.current.read().unwrap_or_else(|e| e.into_inner());
        current.1.computer_use().then_some(current.0)
    }
    pub fn profile(&self) -> &Path {
        &self.profile
    }
    pub fn reload(&self) -> Result<(), Error> {
        let mut current = self.current.write().unwrap_or_else(|e| e.into_inner());
        current.0 += 1;
        current.1.revoke_desktop();
        // A malformed replacement must fail closed for old desktop scopes too.
        current.1 = Registry::load(&self.profile)?;
        Ok(())
    }
}
