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
    current: RwLock<Arc<Registry>>,
}
impl LiveRegistry {
    pub fn load(profile: &Path) -> Result<Arc<Self>, Error> {
        Ok(Arc::new(Self {
            setup_admission: tokio::sync::Mutex::new(()),
            profile: profile.into(),
            current: RwLock::new(Registry::load(profile)?),
        }))
    }
    pub fn current(&self) -> Arc<Registry> {
        self.current
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
    pub fn profile(&self) -> &Path {
        &self.profile
    }
    pub fn reload(&self) -> Result<(), Error> {
        let mut current = self.current.write().unwrap_or_else(|e| e.into_inner());
        current.revoke_desktop();
        // A malformed replacement must fail closed for old desktop scopes too.
        *current = Registry::load(&self.profile)?;
        Ok(())
    }
}
