//! Worker-only provider configuration. One missing/restricted provider does not stop the others.
use super::{
    ProviderError,
    boat::Boat,
    boxd::{Boxd, SleepMode},
    contract::Provider,
    daytona::{Daytona, SandboxClass},
    e2b::E2b,
    prized::Prized,
};
use std::{collections::BTreeMap, sync::Arc};
use zuse_protocol::cloud_computers::ProviderId;

#[derive(Default)]
pub struct Registry {
    providers: BTreeMap<ProviderId, Arc<dyn Provider>>,
    errors: BTreeMap<ProviderId, &'static str>,
}
impl Registry {
    pub fn from_environment() -> Self {
        Self::configured(|name| std::env::var(name).ok())
    }
    fn configured(env: impl Fn(&str) -> Option<String>) -> Self {
        let mut registry = Self::default();
        for id in ProviderId::ALL {
            let Some(secret) = env(id.api_key_env()).filter(|s| !s.is_empty()) else {
                continue;
            };
            let provider: Result<Arc<dyn Provider>, ProviderError> = match id {
                ProviderId::Boat => Boat::new(secret).map(|p| Arc::new(p) as Arc<dyn Provider>),
                ProviderId::Boxd => Boxd::new(secret, env("BOXD_ORG"))
                    .and_then(|p| match env("BOXD_BASE_URL") {
                        Some(base) => p.with_base_url(&base),
                        None => Ok(p),
                    })
                    .and_then(|p| {
                        SleepMode::parse(env(SleepMode::ENV).as_deref())
                            .map(|mode| p.with_sleep_mode(mode))
                    })
                    .map(|p| Arc::new(p) as Arc<dyn Provider>),
                ProviderId::E2b => E2b::new(secret)
                    .and_then(|p| match env("E2B_MAX_TIMEOUT_SECONDS") {
                        Some(raw) => raw
                            .parse()
                            .map_err(|_| ProviderError::Rejected)
                            .and_then(|seconds| p.with_max_timeout(seconds)),
                        None => Ok(p),
                    })
                    .map(|p| Arc::new(p) as Arc<dyn Provider>),
                ProviderId::Prized => Prized::new(secret).map(|p| Arc::new(p) as Arc<dyn Provider>),
                ProviderId::Daytona => {
                    let class = match env("DAYTONA_SANDBOX_CLASS")
                        .as_deref()
                        .unwrap_or("container")
                    {
                        "container" => Some(SandboxClass::Container),
                        "linux-vm" => Some(SandboxClass::LinuxVm),
                        _ => None,
                    };
                    match class {
                        Some(class) => Daytona::new(secret, class, env("DAYTONA_TARGET"))
                            .map(|p| Arc::new(p) as Arc<dyn Provider>),
                        None => Err(ProviderError::Rejected),
                    }
                }
            };
            match provider {
                Ok(provider) => {
                    registry.providers.insert(id, provider);
                }
                Err(_) => {
                    registry
                        .errors
                        .insert(id, "cloud_provider_configuration_invalid");
                }
            }
        }
        registry
    }
    pub fn insert(&mut self, provider: Arc<dyn Provider>) -> Result<(), ProviderError> {
        if self.providers.contains_key(&provider.id()) {
            return Err(ProviderError::Conflict);
        }
        self.providers.insert(provider.id(), provider);
        Ok(())
    }
    pub fn get(&self, id: ProviderId) -> Option<Arc<dyn Provider>> {
        self.providers.get(&id).cloned()
    }
    /// Presence indicates configuration, not successful live certification.
    pub fn configured_ids(&self) -> Vec<ProviderId> {
        self.providers.keys().copied().collect()
    }
    pub fn configuration_errors(&self) -> &BTreeMap<ProviderId, &'static str> {
        &self.errors
    }
}

/// Deploy preflight (`worker --check`): configuration that parses but would
/// make every first start fail at the provider.
pub fn preflight_errors() -> Vec<&'static str> {
    preflight(|name| std::env::var(name).ok())
}
fn preflight(env: impl Fn(&str) -> Option<String>) -> Vec<&'static str> {
    let set = |name: &str| env(name).is_some_and(|value| !value.trim().is_empty());
    let mut errors = Vec::new();
    // Managed base snapshots live in one cluster; the default endpoint
    // answers NOT_FOUND for them, so every create would be rejected.
    if set(ProviderId::Boxd.api_key_env()) && !set("BOXD_BASE_URL") {
        errors.push("BOXD_BASE_URL is required when BOXD_API_KEY is set");
    }
    if SleepMode::parse(env(SleepMode::ENV).as_deref()).is_err() {
        errors.push("ZUSE_CLOUD_BOXD_SLEEP_MODE must be hibernate or standby");
    }
    errors
}
