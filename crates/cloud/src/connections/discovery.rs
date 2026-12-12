//! Selected-account discovery through the production harness protocol.
use super::{ConnectionControl, worker::CommandDriver};
use crate::error::ApiError;
use std::{path::Path, sync::Arc};
use zeroize::Zeroizing;
use zuse_protocol::{HarnessId, cloud_catalog::CloudAgentModels};
use zuse_providers::{
    Harness, HarnessError,
    codex::{
        CodexHarness,
        auth::{Credential, CredentialResolver},
    },
    credentials::ChildEnvironment,
};

mod grok;

fn failed() -> ApiError {
    ApiError::unavailable("agent_model_discovery_failed")
}
fn auth_failed() -> HarnessError {
    HarnessError::Protocol("selected-account-discovery-unavailable".into())
}
fn private_home() -> Result<tempfile::TempDir, ApiError> {
    let home = tempfile::Builder::new()
        .prefix("zuse-codex-discovery-")
        .tempdir()
        .map_err(|_| failed())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(home.path(), std::fs::Permissions::from_mode(0o700))
            .map_err(|_| failed())?;
    }
    // Codex rejects a configured CODEX_HOME that does not already exist.
    // Create only empty private profile directories, never import host auth.
    for name in [".codex", ".config"] {
        let mut directory = std::fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            directory.mode(0o700);
        }
        directory
            .create(home.path().join(name))
            .map_err(|_| failed())?;
    }
    Ok(home)
}
struct Selected {
    control: Arc<ConnectionControl>,
    driver: Arc<CommandDriver>,
    owner: String,
    connection: String,
    account: Option<String>,
    home: std::path::PathBuf,
}
#[async_trait::async_trait]
impl CredentialResolver for Selected {
    async fn environment(&self) -> Result<ChildEnvironment, HarnessError> {
        Ok(ChildEnvironment::new(
            "HOME",
            Zeroizing::new(self.home.to_string_lossy().into_owned()),
        )
        .and(
            "CODEX_HOME",
            Zeroizing::new(self.home.join(".codex").to_string_lossy().into_owned()),
        )
        .and(
            "XDG_CONFIG_HOME",
            Zeroizing::new(self.home.join(".config").to_string_lossy().into_owned()),
        )
        .and("ZUSE_CLOUD_DATABASE_URL", Zeroizing::new(String::new()))
        .and(
            "ZUSE_CLOUD_RELEASE_DATABASE_URL",
            Zeroizing::new(String::new()),
        )
        .and("DATABASE_URL", Zeroizing::new(String::new())))
    }
    async fn resolve(
        &self,
        unauthorized: bool,
        previous: Option<&str>,
    ) -> Result<Credential, HarnessError> {
        let value = self
            .control
            .credential(
                &self.owner,
                &self.connection,
                "codex",
                unauthorized,
                self.driver.as_ref(),
            )
            .await
            .map_err(|_| auth_failed())?;
        if value.account_id != self.account
            || previous.is_some_and(|p| Some(p) != self.account.as_deref())
        {
            return Err(auth_failed());
        }
        if value.method == "api-key" {
            return Ok(Credential::ApiKey(value.secret));
        }
        Ok(Credential::ChatGpt {
            access_token: value.secret,
            account_id: value.account_id.ok_or_else(auth_failed)?,
            plan_type: None,
        })
    }
}
impl ConnectionControl {
    pub async fn discover_codex_catalog(
        self: &Arc<Self>,
        owner: &str,
        connection: &str,
        binary: &Path,
        driver: Arc<CommandDriver>,
    ) -> Result<CloudAgentModels, ApiError> {
        self.allowed(owner)?;
        if !binary.is_absolute() || !binary.is_file() {
            return Err(failed());
        }
        let credential = self
            .credential(owner, connection, "codex", false, driver.as_ref())
            .await?;
        let epoch = credential.authority_epoch;
        let home = private_home()?;
        let selected = Selected {
            control: self.clone(),
            driver,
            owner: owner.into(),
            connection: connection.into(),
            account: credential.account_id.clone(),
            home: home.path().into(),
        };
        drop(credential);
        let harness = CodexHarness::new()
            .with_executable(binary)
            .with_credentials(Arc::new(selected));
        // model_catalog never uses models()'s static fallback.
        let catalog = tokio::time::timeout(
            std::time::Duration::from_secs(45),
            harness.model_catalog(true),
        )
        .await
        .map_err(|_| failed())?
        .map_err(|_| failed())?;
        if self.delivery_binding(owner, connection, "codex").await?.1 != epoch {
            return Err(failed());
        }
        let default_model = catalog.models.first().ok_or_else(failed)?.id.clone();
        Ok(CloudAgentModels {
            id: HarnessId::Codex,
            name: "Codex".into(),
            default_model,
            models: catalog.models,
        })
    }
}

struct SelectedClaude {
    control: Arc<ConnectionControl>,
    driver: Arc<CommandDriver>,
    owner: String,
    connection: String,
    epoch: i64,
    home: std::path::PathBuf,
}
#[async_trait::async_trait]
impl zuse_providers::credentials::CredentialResolver for SelectedClaude {
    async fn environment(&self) -> Result<ChildEnvironment, HarnessError> {
        let credential = self
            .control
            .credential(
                &self.owner,
                &self.connection,
                "claude",
                false,
                self.driver.as_ref(),
            )
            .await
            .map_err(|_| auth_failed())?;
        if credential.authority_epoch != self.epoch {
            return Err(auth_failed());
        }
        Ok(ChildEnvironment::new(
            "HOME",
            Zeroizing::new(self.home.to_string_lossy().into_owned()),
        )
        .and(
            "CLAUDE_CONFIG_DIR",
            Zeroizing::new(self.home.join(".claude").to_string_lossy().into_owned()),
        )
        .and("DATABASE_URL", Zeroizing::new(String::new()))
        .and("ZUSE_CLOUD_DATABASE_URL", Zeroizing::new(String::new()))
        .and(
            "ZUSE_CLOUD_RELEASE_DATABASE_URL",
            Zeroizing::new(String::new()),
        )
        .and(
            if credential.method == "api-key" {
                "ANTHROPIC_API_KEY"
            } else {
                "CLAUDE_CODE_OAUTH_TOKEN"
            },
            credential.secret,
        ))
    }
}

// A slow CLI probe survives the HTTP request's short deadline, with at most
// one probe per selected credential. No credential material enters this set.
static INFLIGHT: std::sync::OnceLock<std::sync::Mutex<std::collections::BTreeSet<CacheKey>>> =
    std::sync::OnceLock::new();
struct Probe(CacheKey);
impl Drop for Probe {
    fn drop(&mut self) {
        INFLIGHT
            .get_or_init(Default::default)
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&self.0);
    }
}
type CacheKey = (String, String, String, i64);
type Cache = std::collections::BTreeMap<CacheKey, (std::time::Instant, Vec<zuse_protocol::Model>)>;
static LIVE: std::sync::OnceLock<tokio::sync::Mutex<Cache>> = std::sync::OnceLock::new();
impl ConnectionControl {
    pub(crate) async fn live_native_models(
        self: &Arc<Self>,
        owner: &str,
        connection: &str,
        agent: &str,
    ) -> Result<Vec<zuse_protocol::Model>, ApiError> {
        let epoch = self.delivery_binding(owner, connection, agent).await?.1;
        let key = (
            owner.into(),
            connection.into(),
            format!("native:{agent}"),
            epoch,
        );
        if let Some((_, models)) = LIVE
            .get_or_init(Default::default)
            .lock()
            .await
            .get(&key)
            .filter(|(until, _)| *until > std::time::Instant::now())
        {
            return Ok(models.clone());
        }
        if !INFLIGHT
            .get_or_init(Default::default)
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(key.clone())
        {
            return Err(failed());
        }
        let _probe = Probe(key.clone());
        let script = std::env::var_os("ZUSE_CLOUD_AUTH_DRIVER")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| "/usr/local/lib/zuse/auth-driver.py".into());
        let driver = CommandDriver::new(&script).map_err(|_| failed())?;
        let access = self
            .credential(owner, connection, agent, false, &driver)
            .await?;
        let credential = zuse_cloud_runtime::grants::Credential {
            method: access.method,
            kind: access.kind,
            secret: access.secret,
            expires_at: access.expires_at.unwrap_or(0),
            account_id: access.account_id,
            plan_type: None,
            proxy_base_url: None,
        };
        let mut models = zuse_cloud_runtime::native_models::discover(
            agent,
            &credential,
            &std::env::var("ZUSE_CODEX_CATALOG_VERSION")
                .unwrap_or_else(|_| zuse_protocol::cloud_catalog::CODEX_CATALOG_VERSION.into()),
        )
        .await
        .map_err(|_| failed())?;
        if self.delivery_binding(owner, connection, agent).await?.1 != epoch {
            return Err(failed());
        }
        let prefix = format!("cloud/{agent}/");
        for model in &mut models {
            model.id = model.id.strip_prefix(&prefix).ok_or_else(failed)?.into();
        }
        let mut cache = LIVE.get_or_init(Default::default).lock().await;
        cache.retain(|_, (until, _)| *until > std::time::Instant::now());
        if cache.len() >= 512 {
            cache.clear();
        }
        cache.insert(
            key,
            (
                std::time::Instant::now() + std::time::Duration::from_secs(60),
                models.clone(),
            ),
        );
        Ok(models)
    }
    /// Caller supplies only connections already scoped to the requesting member.
    /// Successes are short lived and partitioned by credential authority epoch.
    pub(crate) async fn live_models(
        self: &Arc<Self>,
        owner: &str,
        connection: &str,
        agent: &str,
    ) -> Result<Vec<zuse_protocol::Model>, ApiError> {
        let epoch = self.delivery_binding(owner, connection, agent).await?.1;
        let key = (owner.into(), connection.into(), agent.into(), epoch);
        if let Some((_, models)) = LIVE
            .get_or_init(Default::default)
            .lock()
            .await
            .get(&key)
            .filter(|(until, _)| *until > std::time::Instant::now())
        {
            return Ok(models.clone());
        }
        if !INFLIGHT
            .get_or_init(Default::default)
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(key.clone())
        {
            return Err(failed());
        }
        let _probe = Probe(key.clone());
        let binary = std::env::var_os(format!("ZUSE_AUTH_{}_BINARY", agent.to_ascii_uppercase()))
            .map(std::path::PathBuf::from)
            .ok_or_else(failed)?;
        if !binary.is_absolute() || !binary.is_file() {
            return Err(failed());
        }
        let script = std::env::var_os("ZUSE_CLOUD_AUTH_DRIVER")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| "/usr/local/lib/zuse/auth-driver.py".into());
        let driver = Arc::new(CommandDriver::new(&script).map_err(|_| failed())?);
        let models = match agent {
            "codex" => {
                self.discover_codex_catalog(owner, connection, &binary, driver)
                    .await?
                    .models
            }
            "claude" => {
                let home = private_home()?;
                let harness = zuse_providers::claude::ClaudeHarness::new()
                    .with_executable(binary)
                    .with_credentials(Arc::new(SelectedClaude {
                        control: self.clone(),
                        driver,
                        owner: owner.into(),
                        connection: connection.into(),
                        epoch,
                        home: home.path().into(),
                    }));
                harness
                    .model_catalog(true)
                    .await
                    .map_err(|_| failed())?
                    .models
            }
            _ => return Err(failed()),
        };
        if self.delivery_binding(owner, connection, agent).await?.1 != epoch {
            return Err(failed());
        }
        let mut cache = LIVE.get_or_init(Default::default).lock().await;
        cache.retain(|_, (until, _)| *until > std::time::Instant::now());
        if cache.len() >= 512 {
            cache.clear();
        }
        cache.insert(
            key,
            (
                std::time::Instant::now() + std::time::Duration::from_secs(60),
                models.clone(),
            ),
        );
        Ok(models)
    }
}
