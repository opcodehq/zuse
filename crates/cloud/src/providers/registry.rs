//! Worker-only provider configuration. One missing/restricted provider does not stop the others.
use super::{
    ProviderError,
    boxd::SleepMode,
    contract::Provider,
    plugin::{PLUGINS, ProviderConfig},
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
    /// The managed connection of every plugin whose required config is set.
    fn configured(env: impl Fn(&str) -> Option<String>) -> Self {
        let mut registry = Self::default();
        for plugin in PLUGINS {
            let id = plugin.manifest().id;
            let Ok(config) = ProviderConfig::from_env(plugin.manifest(), &env) else {
                continue;
            };
            match plugin.connect(&config) {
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
    let mut errors = super::plugin::managed_preflight(&env);
    if SleepMode::parse(env(SleepMode::ENV).as_deref()).is_err() {
        errors.push("ZUSE_CLOUD_BOXD_SLEEP_MODE must be hibernate or standby");
    }
    errors
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::providers::{
        boat::Boat,
        boxd::Boxd,
        daytona::{Daytona, SandboxClass},
        e2b::E2b,
        prized::Prized,
    };

    /// The per-provider construction `configured` replaced, kept verbatim so
    /// the plugin loop is checked against it.
    fn previous(env: impl Fn(&str) -> Option<String>) -> Registry {
        let mut registry = Registry::default();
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
                // Added since: they never had another construction.
                _ => continue,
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

    fn env<'a>(pairs: &'a [(&'static str, &'static str)]) -> impl Fn(&str) -> Option<String> + 'a {
        move |name| {
            pairs
                .iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| (*value).to_owned())
        }
    }

    const KEYS: [&str; 5] = [
        "BOXD_API_KEY",
        "BOAT_API_KEY",
        "E2B_API_KEY",
        "DAYTONA_API_KEY",
        "PRIZED_API_KEY",
    ];

    #[test]
    fn plugin_loop_matches_previous_registry() {
        let mut cases: Vec<Vec<(&'static str, &'static str)>> = vec![
            vec![],
            KEYS.iter().map(|k| (*k, "")).collect(),
            KEYS.iter().map(|k| (*k, "test-key")).collect(),
            KEYS.iter().map(|k| (*k, "bad\nkey")).collect(),
        ];
        for key in KEYS {
            cases.push(vec![(key, "test-key")]);
        }
        let extras: &[&[(&str, &str)]] = &[
            &[("BOXD_ORG", "")],
            &[("BOXD_ORG", "acme")],
            &[("BOXD_BASE_URL", "")],
            &[("BOXD_BASE_URL", "https://eu.boxd.example")],
            &[("BOXD_BASE_URL", "http://eu.boxd.example")],
            &[("ZUSE_CLOUD_BOXD_SLEEP_MODE", "standby")],
            &[("ZUSE_CLOUD_BOXD_SLEEP_MODE", " Hibernate ")],
            &[("ZUSE_CLOUD_BOXD_SLEEP_MODE", "")],
            &[("ZUSE_CLOUD_BOXD_SLEEP_MODE", "nap")],
            &[("E2B_MAX_TIMEOUT_SECONDS", "7200")],
            &[("E2B_MAX_TIMEOUT_SECONDS", "1")],
            &[("E2B_MAX_TIMEOUT_SECONDS", "")],
            &[("E2B_MAX_TIMEOUT_SECONDS", "soon")],
            &[("DAYTONA_SANDBOX_CLASS", "linux-vm")],
            &[("DAYTONA_SANDBOX_CLASS", "container")],
            &[("DAYTONA_SANDBOX_CLASS", "")],
            &[("DAYTONA_SANDBOX_CLASS", "vm")],
            &[("DAYTONA_TARGET", "us")],
            &[("DAYTONA_TARGET", "")],
            &[("DAYTONA_TARGET", "u s")],
        ];
        for extra in extras {
            let mut keyed: Vec<_> = KEYS.iter().map(|k| (*k, "test-key")).collect();
            keyed.extend_from_slice(extra);
            cases.push(keyed);
            // Settings without their provider's key configure nothing.
            cases.push(extra.to_vec());
        }
        for case in &cases {
            let now = Registry::configured(env(case));
            let before = previous(env(case));
            assert_eq!(now.configured_ids(), before.configured_ids(), "{case:?}");
            assert_eq!(
                now.configuration_errors(),
                before.configuration_errors(),
                "{case:?}"
            );
        }
        let all = Registry::configured(env(&cases[2]));
        assert_eq!(all.configured_ids().len(), KEYS.len());
        // Every plugin connects once its required fields are set.
        let every = Registry::configured(|name| {
            PLUGINS
                .iter()
                .flat_map(|plugin| plugin.manifest().config)
                .any(|field| field.required && field.env == name)
                .then(|| "test-key".to_owned())
        });
        assert_eq!(every.configured_ids(), ProviderId::ALL);
        assert!(every.configuration_errors().is_empty());
    }

    #[test]
    fn preflight_requires_boxd_base_url_with_key() {
        let base = "BOXD_BASE_URL is required when BOXD_API_KEY is set";
        let sleep = "ZUSE_CLOUD_BOXD_SLEEP_MODE must be hibernate or standby";
        assert!(preflight(env(&[])).is_empty());
        assert!(preflight(env(&[("BOXD_API_KEY", " ")])).is_empty());
        assert_eq!(preflight(env(&[("BOXD_API_KEY", "k")])), [base]);
        assert_eq!(
            preflight(env(&[("BOXD_API_KEY", "k"), ("BOXD_BASE_URL", " ")])),
            [base]
        );
        assert!(
            preflight(env(&[
                ("BOXD_API_KEY", "k"),
                ("BOXD_BASE_URL", "https://eu.boxd.example")
            ]))
            .is_empty()
        );
        assert!(preflight(env(&[("BOAT_API_KEY", "k"), ("E2B_API_KEY", "k")])).is_empty());
        assert_eq!(
            preflight(env(&[("ZUSE_CLOUD_BOXD_SLEEP_MODE", "nap")])),
            [sleep]
        );
        assert_eq!(
            preflight(env(&[
                ("BOXD_API_KEY", "k"),
                ("ZUSE_CLOUD_BOXD_SLEEP_MODE", "nap")
            ])),
            [base, sleep]
        );
    }
}
