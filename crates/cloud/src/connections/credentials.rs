//! One refresh writer per connection; grants never contain renewable credentials.
use super::worker::{AuthDriver, AuthJob};
use super::*;
use tokio::sync::mpsc;

pub struct ExecutionCredential {
    pub secret: Zeroizing<String>,
    pub method: String,
    pub kind: String,
    pub account_id: Option<String>,
    pub expires_at: Option<i64>,
    pub authority_epoch: i64,
}
struct Record {
    method: String,
    ciphertext: String,
    version: i64,
    epoch: i64,
    expires_at: Option<i64>,
}
fn reconnect() -> ApiError {
    ApiError::unavailable("agent_connection_reconnect_required")
}
/// An Antigravity sign-in travels as agy's own token file, sealed to the
/// enrolled machine. The server stores and forwards it; it never reads the
/// token inside, calls a model with it or refreshes it (agy does that itself
/// on the machine).
fn antigravity_credential(value: &Value, record: &Record) -> Result<ExecutionCredential, ApiError> {
    use zuse_protocol::cloud_auth::antigravity;
    let file = &value["tokenFile"];
    let path = file["tokenPath"].as_str().ok_or_else(reconnect)?;
    let contents = file["contents"].as_str().ok_or_else(reconnect)?;
    if !antigravity::valid_token_path(path)
        || contents.is_empty()
        || contents.len() > antigravity::TOKEN_FILE_LIMIT
    {
        return Err(reconnect());
    }
    let secret = serde_json::to_string(&antigravity::TokenFile {
        token_path: path.to_owned(),
        contents: contents.to_owned(),
    })
    .map_err(|_| reconnect())?;
    Ok(ExecutionCredential {
        secret: Zeroizing::new(secret),
        method: "subscription".into(),
        kind: antigravity::CREDENTIAL_KIND.into(),
        account_id: value["providerAccountId"].as_str().map(str::to_owned),
        expires_at: record.expires_at,
        authority_epoch: record.epoch,
    })
}
impl ConnectionControl {
    async fn credential_record(
        &self,
        owner: &str,
        id: &str,
        agent: &str,
    ) -> Result<Record, ApiError> {
        self.allowed(owner)?;
        let row:Option<(String,String,i64,i64,Option<i64>)>=sqlx::query_as("SELECT method,credential_ciphertext,version,authority_epoch,expires_at FROM cloud_agent_connections WHERE owner_id=$1 AND connection_id=$2 AND agent=$3 AND state='connected' AND credential_ciphertext IS NOT NULL").bind(owner).bind(id).bind(agent).fetch_optional(&self.pool).await?;
        let (method, ciphertext, version, epoch, expires_at) = row.ok_or_else(reconnect)?;
        Ok(Record {
            method,
            ciphertext,
            version,
            epoch,
            expires_at,
        })
    }
    pub async fn delivery_binding(
        &self,
        owner: &str,
        id: &str,
        agent: &str,
    ) -> Result<(String, i64), ApiError> {
        let record = self.credential_record(owner, id, agent).await?;
        Ok((id.to_owned(), record.epoch))
    }
    fn execution_credential(
        &self,
        owner: &str,
        id: &str,
        agent: &str,
        record: Record,
    ) -> Result<ExecutionCredential, ApiError> {
        let bytes = self
            .master
            .open_api(
                &format!("agent-connection:{owner}:{id}"),
                &record.ciphertext,
            )
            .map_err(|_| reconnect())?;
        let value: Value = serde_json::from_slice(&bytes).map_err(|_| reconnect())?;
        if value["formatVersion"] != 1
            || value["agent"] != agent
            || value["method"] != record.method
        {
            return Err(reconnect());
        }
        if record.method == "google-sign-in" {
            return antigravity_credential(&value, &record);
        }
        let token = if record.method == "device-code" {
            value["accessToken"].as_str()
        } else {
            value["secret"].as_str()
        }
        .filter(|s| !s.is_empty() && s.len() <= 32768)
        .ok_or_else(reconnect)?;
        Ok(ExecutionCredential {
            secret: Zeroizing::new(token.into()),
            method: if record.method == "api-key" {
                "api-key"
            } else {
                "subscription"
            }
            .into(),
            kind: if record.method == "api-key" {
                "api-key"
            } else {
                "oauth-token"
            }
            .into(),
            account_id: value["providerAccountId"].as_str().map(str::to_owned),
            expires_at: record.expires_at,
            authority_epoch: record.epoch,
        })
    }
    /// The access credential for one connection, refreshed first when it is
    /// about to expire (or `force`d after the provider answered Unauthorized).
    ///
    /// A refresh hands the refresh token to the provider, which may rotate it.
    /// Once that has started, its outcome must be recorded whatever happens to
    /// the caller: a runtime that stops waiting, a closed HTTP request or a
    /// discovery timeout must not leave the rotation half done, because an
    /// unrecorded rotation is fenced as uncertain and the user has to sign in
    /// again. So the refresh runs in its own task, which finishes and records
    /// the result even if this future is dropped; later callers wait on the
    /// same per-connection gate and receive the rotated credential.
    pub async fn credential(
        &self,
        owner: &str,
        id: &str,
        agent: &str,
        force: bool,
        driver: Arc<dyn AuthDriver>,
    ) -> Result<ExecutionCredential, ApiError> {
        // Only forced Unauthorized refreshes need the pre-gate version to
        // coalesce another writer's completed rotation. Normal delivery still
        // reads the current connected credential after acquiring the same gate.
        let before_version = if force {
            Some(self.credential_record(owner, id, agent).await?.version)
        } else {
            None
        };
        let gate = {
            let mut gates = self.refresh_gates.lock().await;
            gates.retain(|_, value| value.strong_count() > 0);
            let key = format!("{owner}:{id}");
            if let Some(gate) = gates.get(&key).and_then(std::sync::Weak::upgrade) {
                gate
            } else {
                let gate = Arc::new(tokio::sync::Mutex::new(()));
                gates.insert(key, Arc::downgrade(&gate));
                gate
            }
        };
        let guard = gate.lock_owned().await;
        let mut record = self.credential_record(owner, id, agent).await?;
        let now = chrono::Utc::now().timestamp_millis();
        if record.method == "device-code"
            && self
                .recover_rotation(owner, id, record.version, record.epoch, now)
                .await?
        {
            record = self.credential_record(owner, id, agent).await?;
        }
        let force = force && before_version == Some(record.version);
        if !force
            && record
                .expires_at
                .is_none_or(|expiry| expiry > now + 120_000)
        {
            return self.execution_credential(owner, id, agent, record);
        }
        if record.method != "device-code" {
            sqlx::query("UPDATE cloud_agent_connections SET state='reconnect-required',authority_epoch=authority_epoch+1,version=version+1,last_error_code='authentication_required',updated_at=$3 WHERE owner_id=$1 AND connection_id=$2 AND version=$4 AND state='connected'").bind(owner).bind(id).bind(now).bind(record.version).execute(&self.pool).await?;
            return Err(reconnect());
        }
        let rotation = self
            .start_rotation(owner, id, agent, record.version, record.epoch, now)
            .await?;
        let Some(rotation) = rotation else {
            for _ in 0..12 {
                tokio::time::sleep(std::time::Duration::from_millis(250)).await;
                let refreshed = self.credential_record(owner, id, agent).await?;
                if refreshed.version != record.version
                    && refreshed.expires_at.is_some_and(|expiry| {
                        expiry > chrono::Utc::now().timestamp_millis() + 60_000
                    })
                {
                    return self.execution_credential(owner, id, agent, refreshed);
                }
            }
            return Err(ApiError::unavailable("agent_connection_refresh_pending"));
        };
        // From here the refresh token may reach the provider. The task owns
        // the gate, so a caller arriving while it runs waits for its result.
        let writer = self.refresh_writer();
        let (owner, id, agent) = (owner.to_owned(), id.to_owned(), agent.to_owned());
        let refresh = tokio::spawn(async move {
            let _gate = guard;
            writer
                .dispatch_rotation(rotation, record, &owner, &id, &agent, driver.as_ref())
                .await
        });
        refresh
            .await
            .unwrap_or_else(|_| Err(ApiError::unavailable("agent_connection_refresh_uncertain")))
    }
    /// A handle on the same database and key for a detached refresh. It has
    /// its own (unused) gate map: the refresh already holds its gate.
    fn refresh_writer(&self) -> ConnectionControl {
        ConnectionControl {
            pool: self.pool.clone(),
            master: self.master.clone(),
            accounts: self.accounts.clone(),
            refresh_gates: Default::default(),
        }
    }
    /// Run one started rotation to a recorded outcome: applied, abandoned
    /// (the driver never started) or uncertain. Never call this from a future
    /// that can be dropped mid-way; see [`Self::credential`].
    async fn dispatch_rotation(
        &self,
        rotation: super::refresh_journal::Rotation,
        record: Record,
        owner: &str,
        id: &str,
        agent: &str,
        driver: &dyn AuthDriver,
    ) -> Result<ExecutionCredential, ApiError> {
        let bytes = match self.master.open_api(
            &format!("agent-connection:{owner}:{id}"),
            &record.ciphertext,
        ) {
            Ok(bytes) => bytes,
            Err(_) => {
                // Nothing was sent: release the rotation instead of fencing it.
                self.abandon_rotation(&rotation).await?;
                return Err(reconnect());
            }
        };
        let Ok(canonical) = String::from_utf8(bytes.to_vec()).map(Zeroizing::new) else {
            self.abandon_rotation(&rotation).await?;
            return Err(reconnect());
        };
        let (send, _receive) = mpsc::channel(1);
        let result = driver
            .execute(
                AuthJob {
                    agent: agent.into(),
                    method: record.method.clone(),
                    secret: canonical,
                    timeout_seconds: zuse_protocol::cloud_auth::refresh_timing::DRIVER_SECONDS,
                    refresh: true,
                    codes: None,
                },
                send,
            )
            .await;
        let now = chrono::Utc::now().timestamp_millis();
        match result {
            Ok(verified) => {
                self.checkpoint_rotation(&rotation, &verified, now).await?;
                self.apply_rotation(&rotation, now).await?;
                let record = self.credential_record(owner, id, agent).await?;
                self.execution_credential(owner, id, agent, record)
            }
            // The driver never started, so the refresh token never left this
            // process: release the rotation and let a later delivery retry.
            Err(code)
                if code == super::worker::AUTH_DRIVER_NOT_STARTED
                    && self.abandon_rotation(&rotation).await? =>
            {
                tracing::warn!(
                    agent,
                    connection = id,
                    code,
                    "Agent credential refresh did not start; will retry"
                );
                Err(ApiError::unavailable(
                    "agent_connection_refresh_unavailable",
                ))
            }
            // Anything else may have reached the provider with the refresh
            // token, so it is never replayed: the user signs in again.
            Err(code) => {
                tracing::warn!(
                    agent,
                    connection = id,
                    code,
                    "Agent credential refresh failed; reconnect required"
                );
                self.uncertain_rotation(&rotation, now).await?;
                Err(reconnect())
            }
        }
    }
}

impl ConnectionControl {
    /// Native inference never obtains subscription/setup-token grants or refresh material.
    pub(crate) async fn native_api_key(
        &self,
        owner: &str,
        id: &str,
        agent: &str,
    ) -> Result<ExecutionCredential, ApiError> {
        let record = self.credential_record(owner, id, agent).await?;
        if record.method != "api-key"
            || record
                .expires_at
                .is_some_and(|end| end <= chrono::Utc::now().timestamp_millis())
        {
            return Err(reconnect());
        }
        self.execution_credential(owner, id, agent, record)
    }
}
