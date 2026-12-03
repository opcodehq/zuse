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

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn absent_or_invalid_daytona_configuration_preserves_other_providers() {
        let registry = Registry::configured(|name| match name {
            "BOXD_API_KEY" | "BOAT_API_KEY" | "E2B_API_KEY" | "DAYTONA_API_KEY" => {
                Some("synthetic-private-key".into())
            }
            "DAYTONA_SANDBOX_CLASS" => Some("unapproved-class".into()),
            _ => None,
        });
        for id in [ProviderId::Boxd, ProviderId::Boat, ProviderId::E2b] {
            assert!(registry.get(id).is_some());
        }
        assert!(registry.get(ProviderId::Daytona).is_none());
        assert_eq!(
            registry.configuration_errors().get(&ProviderId::Daytona),
            Some(&"cloud_provider_configuration_invalid")
        );
        assert!(Registry::configured(|_| None).configured_ids().is_empty());
    }
    #[test]
    fn each_provider_key_alone_configures_only_that_provider() {
        let names: std::collections::BTreeSet<_> =
            ProviderId::ALL.iter().map(|id| id.api_key_env()).collect();
        assert_eq!(names.len(), ProviderId::ALL.len());
        assert!(ProviderId::is_api_key_env("PRIZED_API_KEY"));
        for id in ProviderId::ALL {
            let registry = Registry::configured(|name| {
                (name == id.api_key_env()).then(|| "synthetic-private-key".into())
            });
            assert_eq!(registry.configured_ids(), vec![id], "{id:?}");
        }
    }
    #[test]
    fn preflight_requires_the_boxd_cluster_with_a_boxd_key() {
        let env = |pairs: &'static [(&'static str, &'static str)]| {
            move |name: &str| {
                pairs
                    .iter()
                    .find(|(key, _)| *key == name)
                    .map(|(_, value)| value.to_string())
            }
        };
        assert_eq!(
            preflight(env(&[("BOXD_API_KEY", "fixture-key")])),
            vec!["BOXD_BASE_URL is required when BOXD_API_KEY is set"]
        );
        assert_eq!(
            preflight(env(&[
                ("BOXD_API_KEY", "fixture-key"),
                ("BOXD_BASE_URL", " ")
            ]))
            .len(),
            1
        );
        assert!(
            preflight(env(&[
                ("BOXD_API_KEY", "fixture-key"),
                ("BOXD_BASE_URL", "https://nyc.boxd.sh:9443")
            ]))
            .is_empty()
        );
        assert!(preflight(env(&[("BOAT_API_KEY", "fixture-key")])).is_empty());
        assert!(preflight(env(&[])).is_empty());
    }
    #[test]
    fn boxd_sleep_mode_defaults_to_hibernate_and_refuses_unknown_values() {
        assert_eq!(SleepMode::parse(None), Ok(SleepMode::Hibernate));
        assert_eq!(SleepMode::parse(Some(" ")), Ok(SleepMode::Hibernate));
        assert_eq!(
            SleepMode::parse(Some("hibernate")),
            Ok(SleepMode::Hibernate)
        );
        assert_eq!(SleepMode::parse(Some("Standby")), Ok(SleepMode::Standby));
        assert_eq!(
            SleepMode::parse(Some("suspend")),
            Err(ProviderError::Rejected)
        );
        let configured = |mode: Option<&'static str>| {
            Registry::configured(move |name| match name {
                "BOXD_API_KEY" | "BOAT_API_KEY" => Some("fixture-key".into()),
                "BOXD_BASE_URL" => Some("https://nyc.boxd.sh:9443".into()),
                SleepMode::ENV => mode.map(Into::into),
                _ => None,
            })
        };
        for mode in [None, Some("hibernate"), Some("standby")] {
            assert!(configured(mode).get(ProviderId::Boxd).is_some(), "{mode:?}");
        }
        // A typo never silently picks a mode; Boxd reports a configuration
        // error and the other providers keep working.
        let typo = configured(Some("hibernat"));
        assert!(typo.get(ProviderId::Boxd).is_none());
        assert!(typo.get(ProviderId::Boat).is_some());
        assert_eq!(
            typo.configuration_errors().get(&ProviderId::Boxd),
            Some(&"cloud_provider_configuration_invalid")
        );
        let preflight_with = |mode: &'static str| {
            preflight(move |name| match name {
                "BOXD_API_KEY" => Some("fixture-key".into()),
                "BOXD_BASE_URL" => Some("https://nyc.boxd.sh:9443".into()),
                SleepMode::ENV => Some(mode.into()),
                _ => None,
            })
        };
        assert!(preflight_with("standby").is_empty());
        assert_eq!(
            preflight_with("ram"),
            vec!["ZUSE_CLOUD_BOXD_SLEEP_MODE must be hibernate or standby"]
        );
    }
    #[test]
    fn invalid_e2b_timeout_does_not_disable_other_providers() {
        for raw in ["", "unknown", "59", "86401"] {
            let registry = Registry::configured(|name| match name {
                "BOXD_API_KEY" | "BOAT_API_KEY" | "E2B_API_KEY" => Some("fixture-key".into()),
                "E2B_MAX_TIMEOUT_SECONDS" => Some(raw.into()),
                _ => None,
            });
            assert!(registry.get(ProviderId::E2b).is_none());
            assert!(registry.get(ProviderId::Boxd).is_some());
            assert!(registry.get(ProviderId::Boat).is_some());
        }
    }
}
