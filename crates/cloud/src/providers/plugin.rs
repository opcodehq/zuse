//! One constructor per adapter. A plugin turns a validated [`ProviderConfig`]
//! into a live adapter, and into the worker modules built on it (the
//! provider's user image builder and project preparation, where it has them);
//! the worker environment is one source of config (the managed connection,
//! i.e. our own provider accounts).
use super::{
    ProviderError,
    contract::Provider,
    manifest::{API_KEY, ProviderManifest},
};
use crate::project_caches::{
    user_images::UserImageBackend,
    worker::{PreparationBackend, PreparationContext},
};
use std::{collections::BTreeMap, sync::Arc};
use zuse_protocol::cloud_computers::ProviderId;

pub trait ProviderPlugin: Sync {
    fn manifest(&self) -> &'static ProviderManifest;
    fn connect(&self, config: &ProviderConfig) -> Result<Arc<dyn Provider>, ProviderError>;
    /// The provider's own user image builder on this connection. `Some`
    /// exactly when the manifest's `images` is not `ImageStrategy::None`; how
    /// an image is made (snapshot, paused fork) stays inside the builder.
    fn user_images(
        &self,
        _config: &ProviderConfig,
    ) -> Result<Option<Arc<dyn UserImageBackend>>, ProviderError> {
        Ok(None)
    }
    /// The provider's project cache preparation on this connection. `Some`
    /// exactly when the manifest's `project_preparation` is set.
    fn project_preparation(
        &self,
        _config: &ProviderConfig,
        _context: &PreparationContext,
    ) -> Result<Option<Arc<dyn PreparationBackend>>, ProviderError> {
        Ok(None)
    }
}

/// Every plugin, in [`super::manifest::ALL`] order.
pub static PLUGINS: &[&dyn ProviderPlugin] = &[
    &super::boxd::PLUGIN,
    &super::boat::PLUGIN,
    &super::e2b::PLUGIN,
    &super::daytona::PLUGIN,
    &super::prized::PLUGIN,
];

pub fn plugin(id: ProviderId) -> &'static dyn ProviderPlugin {
    *PLUGINS
        .iter()
        .find(|plugin| plugin.manifest().id == id)
        .expect("every provider has a plugin")
}

/// Why a connection's config is incomplete. Carries the field's environment
/// variable name, never its value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConfigError {
    /// A required field is not set: the provider is not configured.
    Missing(&'static str),
    /// A required field is set but empty.
    Empty(&'static str),
    /// A field the manifest does not declare (only from client input).
    Unknown,
}

/// A provider's config, holding only fields its manifest declares, with every
/// required field present and non-empty. Optional fields keep the value they
/// were given, empty included, so adapters see what the environment said.
/// Deliberately not Serialize; Debug lists field names only.
pub struct ProviderConfig {
    manifest: &'static ProviderManifest,
    values: BTreeMap<&'static str, String>,
}
impl std::fmt::Debug for ProviderConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProviderConfig")
            .field("provider", &self.manifest.id)
            .field("fields", &self.values.keys().collect::<Vec<_>>())
            .finish()
    }
}
impl ProviderConfig {
    /// Reads each manifest field from `env` (by its environment variable).
    pub fn from_env(
        manifest: &'static ProviderManifest,
        env: impl Fn(&str) -> Option<String>,
    ) -> Result<Self, ConfigError> {
        let mut values = BTreeMap::new();
        for field in manifest.config {
            match env(field.env) {
                Some(value) if field.required && value.is_empty() => {
                    return Err(ConfigError::Empty(field.env));
                }
                Some(value) => {
                    values.insert(field.name, value);
                }
                None if field.required => return Err(ConfigError::Missing(field.env)),
                None => {}
            }
        }
        Ok(Self { manifest, values })
    }
    /// Fields given by name, as a client or a sealed connection states them.
    /// Every name must be declared by the manifest; required fields follow the
    /// same rules as [`Self::from_env`].
    pub fn from_fields(
        manifest: &'static ProviderManifest,
        fields: &BTreeMap<String, String>,
    ) -> Result<Self, ConfigError> {
        if fields.keys().any(|name| manifest.field(name).is_none()) {
            return Err(ConfigError::Unknown);
        }
        let by_env = |env: &str| {
            let field = manifest.config.iter().find(|field| field.env == env)?;
            fields.get(field.name).cloned()
        };
        Self::from_env(manifest, by_env)
    }
    /// Every field by name, secrets included, for sealing. Never log or
    /// return the result.
    pub(crate) fn sealed_fields(&self) -> zeroize::Zeroizing<String> {
        zeroize::Zeroizing::new(
            serde_json::to_string(&self.values).expect("string map always serializes"),
        )
    }
    /// What a client may see: non-secret values, and which secret fields are
    /// set (never their values).
    pub fn public_fields(&self) -> serde_json::Value {
        let mut values = serde_json::Map::new();
        let mut secrets = Vec::new();
        for field in self.manifest.config {
            match self.values.get(field.name) {
                Some(_) if field.secret => secrets.push(field.name),
                Some(value) => {
                    values.insert(field.name.into(), value.clone().into());
                }
                None => {}
            }
        }
        serde_json::json!({"values": values, "secretsSet": secrets})
    }
    /// Non-secret field values, for client-input checks.
    pub(crate) fn plain_values(&self) -> impl Iterator<Item = (&'static str, &str)> {
        self.manifest
            .config
            .iter()
            .filter(|field| !field.secret)
            .filter_map(|field| Some((field.name, self.get(field.name)?)))
    }
    /// The managed connection: config from this process's environment.
    pub fn managed(manifest: &'static ProviderManifest) -> Result<Self, ConfigError> {
        Self::from_env(manifest, |name| std::env::var(name).ok())
    }
    pub fn provider(&self) -> ProviderId {
        self.manifest.id
    }
    pub fn get(&self, name: &str) -> Option<&str> {
        self.values.get(name).map(String::as_str)
    }
    /// The API key, for an adapter of `id`. Refuses another provider's config.
    pub fn api_key_for(&self, id: ProviderId) -> Result<String, ProviderError> {
        if self.manifest.id != id {
            return Err(ProviderError::Rejected);
        }
        self.get(API_KEY)
            .map(str::to_owned)
            .ok_or(ProviderError::Rejected)
    }
}

/// Deploy preflight for the managed connection: fields that parse but would
/// make every first start fail at the provider.
pub(crate) fn managed_preflight(env: impl Fn(&str) -> Option<String>) -> Vec<&'static str> {
    let set = |name: &str| env(name).is_some_and(|value| !value.trim().is_empty());
    let mut errors = Vec::new();
    for plugin in PLUGINS {
        let config = plugin.manifest().config;
        if !config.iter().filter(|f| f.required).all(|f| set(f.env)) {
            continue;
        }
        for field in config {
            if let Some(error) = field.managed_preflight.filter(|_| !set(field.env)) {
                errors.push(error);
            }
        }
    }
    errors
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::providers::manifest::{self, ALL};

    #[test]
    fn plugins_follow_manifests() {
        assert_eq!(PLUGINS.len(), ALL.len());
        for (each, manifest) in PLUGINS.iter().zip(ALL) {
            assert_eq!(each.manifest(), manifest);
            assert_eq!(plugin(manifest.id).manifest().id, manifest.id);
        }
    }

    /// Each plugin hands back a user image builder exactly where its manifest
    /// names an image strategy, and a preparation backend exactly where its
    /// manifest prepares projects. Building either makes no provider call.
    #[tokio::test]
    async fn plugins_build_what_their_manifests_state() {
        struct NoBundles;
        #[async_trait::async_trait]
        impl crate::project_caches::source::Bundles for NoBundles {
            async fn resolve(
                &self,
                _: &crate::project_caches::worker::Request,
            ) -> Result<crate::project_caches::source::Bundle, crate::error::ApiError> {
                unreachable!()
            }
            async fn load(
                &self,
                _: &str,
                _: &str,
                _: &str,
            ) -> Result<Vec<u8>, crate::error::ApiError> {
                unreachable!()
            }
        }
        let context = PreparationContext {
            pool: sqlx::PgPool::connect_lazy("postgres://unused@127.0.0.1:1/unused").unwrap(),
            bundles: Arc::new(NoBundles),
        };
        for each in PLUGINS {
            let m = each.manifest();
            let config = ProviderConfig::from_env(m, |env| {
                (m.field(API_KEY).unwrap().env == env).then(|| "plugin-test-key".to_owned())
            })
            .unwrap();
            let images = each.user_images(&config).unwrap();
            assert_eq!(
                images.is_some(),
                m.images != manifest::ImageStrategy::None,
                "{:?}",
                m.id
            );
            let prepares = each.project_preparation(&config, &context).unwrap();
            assert_eq!(
                prepares.is_some(),
                m.project_preparation.is_some(),
                "{:?}",
                m.id
            );
            // Another provider's config never builds them.
            let other = PLUGINS.iter().find(|o| o.manifest().id != m.id).unwrap();
            let theirs = ProviderConfig::from_env(other.manifest(), |env| {
                (other.manifest().field(API_KEY).unwrap().env == env)
                    .then(|| "plugin-test-key".to_owned())
            })
            .unwrap();
            assert!(images.is_none() || each.user_images(&theirs).is_err());
            assert!(prepares.is_none() || each.project_preparation(&theirs, &context).is_err());
        }
    }

    /// `ProviderId::api_key_env` guards workload secrets; it must name each
    /// manifest's API key, and every secret field must be guarded.
    #[test]
    fn api_key_env_matches_manifest_config() {
        for id in ProviderId::ALL {
            let m = manifest::manifest(id);
            let key = m.field(API_KEY).expect("every provider takes an API key");
            assert_eq!(key.env, id.api_key_env(), "{id:?}");
            assert!(key.secret && key.required, "{id:?}");
            for field in m.config {
                assert_eq!(
                    field.secret,
                    ProviderId::is_api_key_env(field.env),
                    "{id:?} {}",
                    field.name
                );
            }
            let mut names: Vec<_> = m.config.iter().map(|f| f.name).collect();
            names.sort();
            names.dedup();
            assert_eq!(names.len(), m.config.len(), "{id:?} repeats a field");
        }
    }

    #[test]
    fn env_vars_are_unchanged() {
        let envs = |id| {
            manifest::manifest(id)
                .config
                .iter()
                .map(|f| f.env)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            envs(ProviderId::Boxd),
            [
                "BOXD_API_KEY",
                "BOXD_ORG",
                "BOXD_BASE_URL",
                "ZUSE_CLOUD_BOXD_SLEEP_MODE"
            ]
        );
        assert_eq!(envs(ProviderId::Boat), ["BOAT_API_KEY"]);
        assert_eq!(
            envs(ProviderId::E2b),
            ["E2B_API_KEY", "E2B_MAX_TIMEOUT_SECONDS"]
        );
        assert_eq!(
            envs(ProviderId::Daytona),
            ["DAYTONA_API_KEY", "DAYTONA_SANDBOX_CLASS", "DAYTONA_TARGET"]
        );
        assert_eq!(envs(ProviderId::Prized), ["PRIZED_API_KEY"]);
    }

    #[test]
    fn config_from_env() {
        let boxd = &crate::providers::boxd::MANIFEST;
        let env = |pairs: &'static [(&'static str, &'static str)]| {
            move |name: &str| {
                pairs
                    .iter()
                    .find(|(k, _)| *k == name)
                    .map(|(_, v)| (*v).to_owned())
            }
        };
        assert_eq!(
            ProviderConfig::from_env(boxd, env(&[])).unwrap_err(),
            ConfigError::Missing("BOXD_API_KEY")
        );
        assert_eq!(
            ProviderConfig::from_env(boxd, env(&[("BOXD_API_KEY", "")])).unwrap_err(),
            ConfigError::Empty("BOXD_API_KEY")
        );
        let config = ProviderConfig::from_env(
            boxd,
            env(&[
                ("BOXD_API_KEY", "k"),
                ("BOXD_BASE_URL", ""),
                ("E2B_API_KEY", "other"),
            ]),
        )
        .unwrap();
        assert_eq!(config.provider(), ProviderId::Boxd);
        assert_eq!(config.get(API_KEY), Some("k"));
        // Optional fields keep an empty value; undeclared variables are ignored.
        assert_eq!(config.get("base_url"), Some(""));
        assert_eq!(config.get("organization"), None);
        assert_eq!(config.values.len(), 2);
        assert_eq!(config.api_key_for(ProviderId::Boxd).unwrap(), "k");
        assert_eq!(
            config.api_key_for(ProviderId::Boat).unwrap_err(),
            ProviderError::Rejected
        );
        // Debug never shows values.
        assert!(!format!("{config:?}").contains("\"k\""));
        // Another provider's config never builds this adapter.
        let boat = ProviderConfig::from_env(
            &crate::providers::boat::MANIFEST,
            env(&[("BOAT_API_KEY", "k")]),
        )
        .unwrap();
        assert!(crate::providers::boxd::Boxd::from_config(&boat).is_err());
        assert!(super::super::boxd::PLUGIN.connect(&boat).is_err());
    }

    #[test]
    fn config_from_fields() {
        let boxd = &crate::providers::boxd::MANIFEST;
        let fields = |pairs: &[(&str, &str)]| {
            pairs
                .iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                .collect::<BTreeMap<_, _>>()
        };
        assert_eq!(
            ProviderConfig::from_fields(boxd, &fields(&[])).unwrap_err(),
            ConfigError::Missing("BOXD_API_KEY")
        );
        assert_eq!(
            ProviderConfig::from_fields(boxd, &fields(&[(API_KEY, "")])).unwrap_err(),
            ConfigError::Empty("BOXD_API_KEY")
        );
        // Names, not environment variables; nothing undeclared.
        assert_eq!(
            ProviderConfig::from_fields(boxd, &fields(&[("BOXD_API_KEY", "k")])).unwrap_err(),
            ConfigError::Unknown
        );
        assert_eq!(
            ProviderConfig::from_fields(boxd, &fields(&[(API_KEY, "k"), ("region", "eu")]))
                .unwrap_err(),
            ConfigError::Unknown
        );
        let config = ProviderConfig::from_fields(
            boxd,
            &fields(&[(API_KEY, "secret-value"), ("organization", "acme")]),
        )
        .unwrap();
        assert_eq!(config.provider(), ProviderId::Boxd);
        assert_eq!(config.get("organization"), Some("acme"));
        assert_eq!(config.get("base_url"), None);
        let public = config.public_fields();
        assert_eq!(
            public,
            serde_json::json!({"values":{"organization":"acme"},"secretsSet":["api_key"]})
        );
        assert!(!public.to_string().contains("secret-value"));
        assert_eq!(
            config.plain_values().collect::<Vec<_>>(),
            [("organization", "acme")]
        );
        // The sealed form reads back to the same config.
        let sealed: BTreeMap<String, String> =
            serde_json::from_str(&config.sealed_fields()).unwrap();
        let reopened = ProviderConfig::from_fields(boxd, &sealed).unwrap();
        assert_eq!(reopened.values, config.values);
    }

    /// Every migration in `names` order, into a fresh schema; returns the
    /// CHECK constraints that still name a provider.
    async fn provider_checks_after(names: Vec<String>) -> Vec<String> {
        let url =
            std::env::var("ZUSE_CLOUD_TEST_DATABASE_URL").expect("isolated PostgreSQL required");
        assert!(matches!(
            reqwest::Url::parse(&url).unwrap().host_str(),
            Some("localhost" | "127.0.0.1" | "::1")
        ));
        let admin = sqlx::PgPool::connect(&url).await.unwrap();
        let schema = format!("slugs_{}", uuid::Uuid::new_v4().simple());
        sqlx::query(&format!("CREATE SCHEMA {schema}"))
            .execute(&admin)
            .await
            .unwrap();
        let scope = schema.clone();
        let pool = sqlx::postgres::PgPoolOptions::new()
            .max_connections(1)
            .after_connect(move |connection, _| {
                let scope = scope.clone();
                Box::pin(async move {
                    sqlx::query(&format!("SET search_path={scope}"))
                        .execute(connection)
                        .await?;
                    Ok(())
                })
            })
            .connect(&url)
            .await
            .unwrap();
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("migrations");
        for name in names {
            let sql = std::fs::read_to_string(root.join(&name)).unwrap();
            sqlx::raw_sql(&sql)
                .execute(&pool)
                .await
                .unwrap_or_else(|e| panic!("{name}: {e}"));
        }
        let names = ProviderId::ALL.map(|id| id.as_str()).join("|");
        // The definition is read only for this schema's constraints. Left
        // to choose, the planner reads it before it compares the schema, for
        // every schema, and one that another test is dropping has constraints
        // whose table is already gone.
        let checks: Vec<String> = sqlx::query_scalar(
            "WITH own AS MATERIALIZED (SELECT oid,conrelid,conname FROM pg_constraint \
             WHERE connamespace=$1::regnamespace AND contype='c') \
             SELECT conrelid::regclass::text||'.'||conname FROM own \
             WHERE pg_get_constraintdef(oid) ~ $2 ORDER BY 1",
        )
        .bind(&schema)
        .bind(format!("'({names})'"))
        .fetch_all(&pool)
        .await
        .unwrap();
        pool.close().await;
        sqlx::query(&format!("DROP SCHEMA {schema} CASCADE"))
            .execute(&admin)
            .await
            .unwrap();
        checks
    }

    #[tokio::test]
    #[ignore = "requires explicit isolated localhost PostgreSQL"]
    async fn migrations_leave_no_provider_name_checks() {
        // The release manifest (`infra/cloud/database.py`), in order.
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let manifest = std::fs::read_to_string(root.join("../../infra/cloud/database.py")).unwrap();
        let start = manifest.find("FILES = (").unwrap();
        let end = start + manifest[start..].find(')').unwrap();
        let release: Vec<String> = manifest[start..end]
            .split('"')
            .filter(|item| item.ends_with(".sql"))
            .map(str::to_owned)
            .collect();
        assert!(release.iter().any(|name| name == "0066_provider_slugs.sql"));
        assert_eq!(provider_checks_after(release).await, Vec::<String>::new());
        // Every migration, optional project cache tables included.
        let mut all: Vec<String> = std::fs::read_dir(root.join("migrations"))
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .filter(|name| name.ends_with(".sql") && name != "0022_computer_recreations.sql")
            .collect();
        all.sort();
        let before: Vec<String> = all
            .iter()
            .filter(|name| name.as_str() < "0066")
            .cloned()
            .collect();
        assert_eq!(provider_checks_after(before).await.len(), 7);
        assert_eq!(provider_checks_after(all).await, Vec::<String>::new());
    }
}
