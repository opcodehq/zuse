//! Provider connections: an account's own provider account, used instead of
//! our managed connection. The API seals the config and never opens it; the
//! worker verifies it with one cheap read and resolves it into an adapter for
//! a workspace that names it. Off unless [`FLAG`] is set.
//!
//! Each config is sealed under `provider-connection:{account}:{id}:{epoch}`,
//! so a ciphertext copied to another account, connection or epoch does not
//! open. Clients see non-secret values and which secret fields are set.
use crate::{
    crypto::MasterKey,
    error::ApiError,
    providers::{
        ProviderError,
        contract::Provider,
        manifest::{self, ProviderManifest},
        plugin::{ConfigError, PLUGINS, ProviderConfig, ProviderPlugin},
    },
};
use axum::http::StatusCode;
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::PgPool;
use std::{collections::BTreeMap, sync::Arc, time::Duration};
use zuse_protocol::cloud_computers::ProviderId;
#[cfg(test)]
pub(crate) mod tests;

/// `1` or `true` turns provider connections on: the API routes, the
/// verification worker and connection resolution for workspaces.
pub const FLAG: &str = "ZUSE_CLOUD_PROVIDER_CONNECTIONS";
pub fn enabled_from_env() -> bool {
    matches!(std::env::var(FLAG).as_deref(), Ok("1" | "true"))
}

/// Connections an account may hold at once (revoked ones excluded).
const MAX_CONNECTIONS: i64 = 20;
const MAX_LABEL_CHARS: usize = 80;
const MAX_FIELDS: usize = 16;
const MAX_VALUE_BYTES: usize = 4096;
/// A connection is changed at most this often, so rotations cannot keep the
/// worker calling a provider.
const CHANGE_INTERVAL_MS: i64 = 5_000;
const LEASE_MS: i64 = 60_000;
const VERIFY_TIMEOUT: Duration = Duration::from_secs(30);
/// Verification tries before a provider that keeps failing transiently is
/// marked failed.
const MAX_ATTEMPTS: i32 = 5;
/// How often the worker looks for connections to verify when idle.
pub const POLL_INTERVAL: Duration = Duration::from_secs(5);

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CreateConnection {
    pub provider: String,
    pub label: String,
    pub fields: BTreeMap<String, String>,
}

/// Replaces every field (secrets included); the client resends non-secret
/// values it wants to keep.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RotateConnection {
    pub fields: BTreeMap<String, String>,
    #[serde(default)]
    pub label: Option<String>,
}

type Cache = std::sync::Mutex<BTreeMap<(String, i64), Arc<dyn Provider>>>;

pub struct ProviderConnections {
    pool: PgPool,
    master: MasterKey,
    plugins: &'static [&'static dyn ProviderPlugin],
    /// Live adapters by (connection, epoch), in this process only.
    cache: Cache,
}

fn context(account: &str, id: &str, epoch: i64) -> String {
    format!("provider-connection:{account}:{id}:{epoch}")
}

fn invalid() -> ApiError {
    ApiError::bad_request("invalid_provider_connection")
}
fn not_found() -> ApiError {
    ApiError::not_found("provider_connection_not_found")
}
fn sealing_unavailable() -> ApiError {
    ApiError::unavailable("provider_connection_unavailable")
}

fn label(raw: &str) -> Result<String, ApiError> {
    let label = raw.trim();
    if label.is_empty()
        || label.chars().count() > MAX_LABEL_CHARS
        || label.chars().any(char::is_control)
    {
        return Err(ApiError::bad_request("invalid_provider_connection_label"));
    }
    Ok(label.to_owned())
}

/// A value naming an endpoint must be public HTTPS by host name: the worker
/// sends the connection's credentials there.
fn endpoint_allowed(value: &str) -> bool {
    if !value.contains("://") {
        return true;
    }
    let Ok(url) = reqwest::Url::parse(value) else {
        return false;
    };
    let Some(url::Host::Domain(host)) = url.host() else {
        return false;
    };
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    url.scheme() == "https"
        && url.username().is_empty()
        && url.password().is_none()
        && url.port().is_none_or(|port| port == 443)
        && host.contains('.')
        && ![
            "localhost",
            ".local",
            ".internal",
            ".localdomain",
            ".home.arpa",
        ]
        .iter()
        .any(|suffix| host == suffix.trim_start_matches('.') || host.ends_with(suffix))
}

/// Client input checked against the provider's manifest.
fn client_config(
    manifest: &'static ProviderManifest,
    fields: &BTreeMap<String, String>,
) -> Result<ProviderConfig, ApiError> {
    if fields.len() > MAX_FIELDS
        || fields
            .iter()
            .any(|(name, value)| name.len() > 64 || value.len() > MAX_VALUE_BYTES)
        || fields
            .values()
            .any(|value| value.chars().any(char::is_control))
    {
        return Err(invalid());
    }
    let config = ProviderConfig::from_fields(manifest, fields).map_err(|error| match error {
        ConfigError::Missing(_) => ApiError::bad_request("provider_connection_field_missing"),
        ConfigError::Empty(_) => ApiError::bad_request("provider_connection_field_empty"),
        ConfigError::Unknown => ApiError::bad_request("provider_connection_field_unknown"),
    })?;
    if config
        .plain_values()
        .any(|(_, value)| !endpoint_allowed(value))
    {
        return Err(ApiError::bad_request(
            "provider_connection_endpoint_refused",
        ));
    }
    Ok(config)
}

fn public(row: &Value) -> Value {
    json!({
        "connectionId": row["connection_id"],
        "provider": row["provider"],
        "label": row["label"],
        "status": row["status"],
        "failureCode": row["failure_code"],
        "verifiedAt": row["verified_at"],
        "createdAt": row["created_at"],
        "updatedAt": row["updated_at"],
        "fields": row["public_config"]["values"],
        "secretsSet": row["public_config"]["secretsSet"],
    })
}

/// The columns [`public`] reads; never the sealed config.
const PUBLIC_COLUMNS: &str = "jsonb_build_object('connection_id',connection_id,'provider',provider,'label',label,'status',status,'failure_code',failure_code,'verified_at',verified_at,'created_at',created_at,'updated_at',updated_at,'public_config',public_config)";

/// How one verification ended.
#[derive(Debug, PartialEq, Eq)]
enum Verdict {
    Ready,
    Failed(&'static str),
    /// The provider could not answer; try again later.
    Retry(&'static str),
}
fn verdict(error: ProviderError) -> Verdict {
    match error {
        ProviderError::Rejected => Verdict::Failed("provider_credentials_rejected"),
        ProviderError::InvalidResponse | ProviderError::Conflict | ProviderError::NotFound => {
            Verdict::Failed("provider_invalid_response")
        }
        ProviderError::RateLimited => Verdict::Retry("provider_rate_limited"),
        ProviderError::Unavailable | ProviderError::OutcomeUnknown => {
            Verdict::Retry("provider_unavailable")
        }
    }
}

/// One cheap read that needs valid credentials: a listing when the adapter
/// has one, otherwise an inspect of a machine that cannot exist.
async fn check(provider: &dyn Provider) -> Result<(), ProviderError> {
    if provider.list_machines().await?.is_some() {
        return Ok(());
    }
    let probe = format!("zuse{}", uuid::Uuid::new_v4().simple());
    match provider.inspect(&probe).await {
        Ok(None) | Err(ProviderError::NotFound) => Ok(()),
        Ok(Some(_)) => Err(ProviderError::InvalidResponse),
        Err(error) => Err(error),
    }
}

impl ProviderConnections {
    pub fn new(pool: PgPool, master: MasterKey) -> Self {
        Self::with_plugins(pool, master, PLUGINS)
    }
    pub(crate) fn with_plugins(
        pool: PgPool,
        master: MasterKey,
        plugins: &'static [&'static dyn ProviderPlugin],
    ) -> Self {
        Self {
            pool,
            master,
            plugins,
            cache: Default::default(),
        }
    }
    /// Read from the environment; `None` unless [`FLAG`] is on.
    pub fn from_env(pool: PgPool) -> anyhow::Result<Option<Self>> {
        if !enabled_from_env() {
            return Ok(None);
        }
        let key = std::env::var("CLOUD_DATA_ENCRYPTION_KEY").map_err(|_| {
            anyhow::anyhow!("Provider connections require CLOUD_DATA_ENCRYPTION_KEY")
        })?;
        let master = MasterKey::parse(&key)
            .map_err(|_| anyhow::anyhow!("Invalid cloud data encryption key"))?;
        Ok(Some(Self::new(pool, master)))
    }
    pub async fn ready(&self) -> Result<(), ApiError> {
        let present: bool =
            sqlx::query_scalar("SELECT to_regclass('zuse_rust_provider_connections') IS NOT NULL")
                .fetch_one(&self.pool)
                .await?;
        if !present {
            return Err(ApiError::unavailable(
                "provider_connection_schema_not_ready",
            ));
        }
        Ok(())
    }
    fn plugin(&self, id: ProviderId) -> Option<&'static dyn ProviderPlugin> {
        self.plugins
            .iter()
            .copied()
            .find(|plugin| plugin.manifest().id == id)
    }
    fn manifest(&self, slug: &str) -> Option<&'static ProviderManifest> {
        manifest::by_name(slug).filter(|m| self.plugin(m.id).is_some())
    }
    fn seal(
        &self,
        account: &str,
        id: &str,
        epoch: i64,
        config: &ProviderConfig,
    ) -> Result<String, ApiError> {
        self.master
            .seal_api(&context(account, id, epoch), &config.sealed_fields())
            .map_err(|_| sealing_unavailable())
    }
    /// Worker only. Errors are codes; nothing in them comes from the config.
    fn open(
        &self,
        account: &str,
        id: &str,
        epoch: i64,
        provider: &str,
        sealed: &str,
    ) -> Result<ProviderConfig, &'static str> {
        let manifest = self
            .manifest(provider)
            .ok_or("provider_connection_provider_unknown")?;
        let plaintext = self
            .master
            .open_api(&context(account, id, epoch), sealed)
            .map_err(|_| "provider_connection_unreadable")?;
        let mut fields: BTreeMap<String, String> =
            serde_json::from_slice(&plaintext).map_err(|_| "provider_connection_unreadable")?;
        let config = ProviderConfig::from_fields(manifest, &fields)
            .map_err(|_| "provider_connection_config_invalid");
        fields.values_mut().for_each(zeroize::Zeroize::zeroize);
        config
    }

    pub async fn list(&self, account: &str) -> Result<Vec<Value>, ApiError> {
        let rows: Vec<Value> = sqlx::query_scalar(&format!("SELECT {PUBLIC_COLUMNS} FROM zuse_rust_provider_connections WHERE account_id=$1 AND status<>'revoked' ORDER BY created_at,connection_id"))
            .bind(account)
            .fetch_all(&self.pool)
            .await?;
        Ok(rows.iter().map(public).collect())
    }

    /// Public descriptor of every provider plugin an account can connect.
    pub fn catalog(&self) -> Vec<Value> {
        self.plugins
            .iter()
            .map(|plugin| {
                let manifest = plugin.manifest();
                let fields: Vec<Value> = manifest
                    .config
                    .iter()
                    .map(|field| {
                        json!({
                            "name": field.name,
                            "label": field.label,
                            "secret": field.secret,
                            "required": field.required,
                        })
                    })
                    .collect();
                json!({
                    "id": manifest.id.as_str(),
                    "label": manifest.label,
                    "keysUrl": manifest.keys_url,
                    "fields": fields,
                })
            })
            .collect()
    }

    /// API-side check that `id` belongs to `account`, is ready, and matches
    /// `provider`, without opening its sealed credentials.
    ///
    /// Runs on the caller's transaction, so launching never waits for a second
    /// pool connection while holding one.
    pub async fn verify_usable(
        &self,
        tx: &mut sqlx::PgConnection,
        account: &str,
        id: &str,
        provider: ProviderId,
    ) -> Result<(), ApiError> {
        let row: Option<(String, String, String)> = sqlx::query_as(
            "SELECT account_id,provider,status FROM zuse_rust_provider_connections WHERE connection_id=$1",
        )
        .bind(id)
        .fetch_optional(tx)
        .await?;
        let Some((_, slug, status)) = row.filter(|row| row.0 == account) else {
            return Err(ApiError::conflict("cloud_provider_connection_not_found"));
        };
        if status != "ready" {
            return Err(ApiError::conflict("cloud_provider_connection_not_ready"));
        }
        if slug != provider.as_str() {
            return Err(ApiError::conflict("cloud_provider_connection_mismatch"));
        }
        Ok(())
    }

    pub async fn create(
        &self,
        account: &str,
        request: CreateConnection,
        now: i64,
    ) -> Result<Value, ApiError> {
        let manifest = self
            .manifest(&request.provider)
            .ok_or_else(|| ApiError::bad_request("provider_connection_provider_unknown"))?;
        let label = label(&request.label)?;
        let config = client_config(manifest, &request.fields)?;
        let id = format!("pconn_{}", uuid::Uuid::new_v4().simple());
        let sealed = self.seal(account, &id, 1, &config)?;
        let mut tx = self.pool.begin().await?;
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,0))")
            .bind(format!("provider-connections:{account}"))
            .execute(&mut *tx)
            .await?;
        let held: i64 = sqlx::query_scalar("SELECT count(*) FROM zuse_rust_provider_connections WHERE account_id=$1 AND status<>'revoked'")
            .bind(account)
            .fetch_one(&mut *tx)
            .await?;
        if held >= MAX_CONNECTIONS {
            return Err(ApiError::conflict("provider_connection_limit"));
        }
        let row: Value = sqlx::query_scalar(&format!("INSERT INTO zuse_rust_provider_connections(connection_id,account_id,provider,label,sealed_config,public_config,epoch,status,due_at,created_at,updated_at) VALUES($1,$2,$3,$4,$5,$6,1,'verifying',$7,$7,$7) RETURNING {PUBLIC_COLUMNS}"))
            .bind(&id)
            .bind(account)
            .bind(manifest.id.as_str())
            .bind(label)
            .bind(sealed)
            .bind(config.public_fields())
            .bind(now)
            .fetch_one(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(public(&row))
    }

    /// New fields under a new epoch; the connection is verified again before
    /// anything resolves it.
    pub async fn rotate(
        &self,
        account: &str,
        id: &str,
        request: RotateConnection,
        now: i64,
    ) -> Result<Value, ApiError> {
        let label = request.label.as_deref().map(label).transpose()?;
        let mut tx = self.pool.begin().await?;
        let row: Option<(String, i64, i64)> = sqlx::query_as("SELECT provider,epoch,updated_at FROM zuse_rust_provider_connections WHERE connection_id=$1 AND account_id=$2 AND status<>'revoked' FOR UPDATE")
            .bind(id)
            .bind(account)
            .fetch_optional(&mut *tx)
            .await?;
        let (provider, epoch, updated) = row.ok_or_else(not_found)?;
        if now.saturating_sub(updated) < CHANGE_INTERVAL_MS {
            return Err(ApiError::new(
                StatusCode::TOO_MANY_REQUESTS,
                "provider_connection_rate_limited",
            ));
        }
        let manifest = self
            .manifest(&provider)
            .ok_or_else(|| ApiError::conflict("provider_connection_provider_unknown"))?;
        let config = client_config(manifest, &request.fields)?;
        let epoch = epoch + 1;
        let sealed = self.seal(account, id, epoch, &config)?;
        let row: Value = sqlx::query_scalar(&format!("UPDATE zuse_rust_provider_connections SET sealed_config=$3,public_config=$4,epoch=$5,label=COALESCE($6,label),status='verifying',failure_code=NULL,verified_at=NULL,due_at=$7,attempts=0,lease_id=NULL,lease_expires_at=NULL,updated_at=$7 WHERE connection_id=$1 AND account_id=$2 RETURNING {PUBLIC_COLUMNS}"))
            .bind(id)
            .bind(account)
            .bind(sealed)
            .bind(config.public_fields())
            .bind(epoch)
            .bind(label)
            .bind(now)
            .fetch_one(&mut *tx)
            .await?;
        tx.commit().await?;
        self.forget(id);
        Ok(public(&row))
    }

    /// Refused while a computer still uses the connection.
    pub async fn remove(&self, account: &str, id: &str, now: i64) -> Result<(), ApiError> {
        let mut tx = self.pool.begin().await?;
        let found: Option<i64> = sqlx::query_scalar("SELECT epoch FROM zuse_rust_provider_connections WHERE connection_id=$1 AND account_id=$2 AND status<>'revoked' FOR UPDATE")
            .bind(id)
            .bind(account)
            .fetch_optional(&mut *tx)
            .await?;
        found.ok_or_else(not_found)?;
        let used: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM api_cloud_workspaces WHERE account_id=$1 AND request_config->>'providerConnectionId'=$2 AND state<>'deleted')")
            .bind(account)
            .bind(id)
            .fetch_one(&mut *tx)
            .await?;
        if used {
            return Err(ApiError::conflict("provider_connection_in_use"));
        }
        sqlx::query("UPDATE zuse_rust_provider_connections SET status='revoked',sealed_config=NULL,epoch=epoch+1,failure_code=NULL,lease_id=NULL,lease_expires_at=NULL,updated_at=$3 WHERE connection_id=$1 AND account_id=$2")
            .bind(id)
            .bind(account)
            .bind(now)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        self.forget(id);
        Ok(())
    }

    fn forget(&self, id: &str) {
        self.cache
            .lock()
            .expect("provider connection cache")
            .retain(|(cached, _), _| cached != id);
    }

    /// Verifies one due connection. `Ok(false)`: nothing was due.
    pub async fn verify_once(&self, now: i64) -> Result<bool, ApiError> {
        let lease = uuid::Uuid::new_v4().to_string();
        let claimed: Option<(String, String, String, i64, String, i32)> = sqlx::query_as("UPDATE zuse_rust_provider_connections c SET lease_id=$2,lease_expires_at=$3,attempts=attempts+1 WHERE connection_id=(SELECT connection_id FROM zuse_rust_provider_connections WHERE status='verifying' AND due_at<=$1 AND (lease_expires_at IS NULL OR lease_expires_at<=$1) ORDER BY due_at,connection_id FOR UPDATE SKIP LOCKED LIMIT 1) RETURNING connection_id,account_id,provider,epoch,sealed_config,attempts")
            .bind(now)
            .bind(&lease)
            .bind(now.saturating_add(LEASE_MS))
            .fetch_optional(&self.pool)
            .await?;
        let Some((id, account, provider, epoch, sealed, attempts)) = claimed else {
            return Ok(false);
        };
        let verdict = match self.open(&account, &id, epoch, &provider, &sealed) {
            Err(code) => Verdict::Failed(code),
            Ok(config) => match self
                .plugin(config.provider())
                .map(|plugin| plugin.connect(&config))
            {
                None => Verdict::Failed("provider_connection_provider_unknown"),
                Some(Err(_)) => Verdict::Failed("provider_configuration_invalid"),
                Some(Ok(adapter)) => {
                    match tokio::time::timeout(VERIFY_TIMEOUT, check(adapter.as_ref())).await {
                        Err(_) => Verdict::Retry("provider_timeout"),
                        Ok(Ok(())) => Verdict::Ready,
                        Ok(Err(error)) => verdict(error),
                    }
                }
            },
        };
        let finished = chrono::Utc::now().timestamp_millis().max(now);
        // A rotation or removal meanwhile changed the epoch or status: this
        // result is about a config that no longer exists.
        let fence = "WHERE connection_id=$1 AND epoch=$2 AND lease_id=$3 AND status='verifying'";
        let (sql, code, backoff) = match verdict {
            Verdict::Ready => ("status='ready',failure_code=NULL,verified_at=$4", None, 0),
            Verdict::Retry(code) if attempts < MAX_ATTEMPTS => (
                "failure_code=$5,due_at=$4+$6",
                Some(code),
                (5_000_i64 << attempts.clamp(0, 6)).min(300_000),
            ),
            Verdict::Retry(code) | Verdict::Failed(code) => {
                ("status='failed',failure_code=$5", Some(code), 0)
            }
        };
        let statement = format!(
            "UPDATE zuse_rust_provider_connections SET {sql},lease_id=NULL,lease_expires_at=NULL,updated_at=$4 {fence}"
        );
        let mut query = sqlx::query(&statement)
            .bind(&id)
            .bind(epoch)
            .bind(&lease)
            .bind(finished);
        if let Some(code) = code {
            query = query.bind(code);
            if backoff > 0 {
                query = query.bind(backoff);
            }
        }
        query.execute(&self.pool).await?;
        Ok(true)
    }

    /// The adapter for a workspace on `id`: the account's own connection,
    /// ready and of the workspace's provider. Cached by (id, epoch). The
    /// connection half of [`crate::runtime::resolver::Resolver::for_workspace`],
    /// which callers use instead.
    pub(crate) async fn resolve(
        &self,
        account: &str,
        id: &str,
        provider: ProviderId,
    ) -> Result<Arc<dyn Provider>, ApiError> {
        let row: Option<(String, String, i64, String, Option<String>)> = sqlx::query_as("SELECT account_id,provider,epoch,status,sealed_config FROM zuse_rust_provider_connections WHERE connection_id=$1")
            .bind(id)
            .fetch_optional(&self.pool)
            .await?;
        let Some((owner, slug, epoch, status, sealed)) = row.filter(|row| row.0 == account) else {
            return Err(ApiError::conflict("cloud_provider_connection_not_found"));
        };
        let (true, Some(sealed)) = (status == "ready", sealed) else {
            return Err(ApiError::conflict("cloud_provider_connection_not_ready"));
        };
        if slug != provider.as_str() {
            return Err(ApiError::conflict("cloud_provider_connection_mismatch"));
        }
        let key = (id.to_owned(), epoch);
        if let Some(cached) = self
            .cache
            .lock()
            .expect("provider connection cache")
            .get(&key)
        {
            return Ok(cached.clone());
        }
        let unavailable = || ApiError::unavailable("cloud_provider_connection_unavailable");
        let config = self
            .open(&owner, id, epoch, &slug, &sealed)
            .map_err(|_| unavailable())?;
        let adapter = self
            .plugin(provider)
            .ok_or_else(unavailable)?
            .connect(&config)
            .map_err(|_| unavailable())?;
        let mut cache = self.cache.lock().expect("provider connection cache");
        cache.retain(|(cached, _), _| cached != id);
        cache.insert(key, adapter.clone());
        Ok(adapter)
    }
}
