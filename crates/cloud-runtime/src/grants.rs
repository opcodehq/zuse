//! Open original authority envelopes only in the enrolled guest; never persist plaintext credentials.
use crate::{Authority, Identity, now_ms};
use aes_gcm::{
    Aes256Gcm, KeyInit, Nonce,
    aead::{Aead, Payload},
};
use anyhow::{Result, ensure};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use rsa::{Oaep, RsaPrivateKey};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};
use tokio::sync::{Mutex, watch};
use zeroize::Zeroizing;
use zuse_protocol::{
    cloud::CloudRuntimeBootstrap,
    cloud_auth::{CloudAuthProvider, GrantReason, ProviderGrantRequest, SealedProviderGrant},
};
#[cfg(feature = "engine")]
mod brokers;
mod local_proxy;
#[cfg(feature = "engine")]
pub use brokers::ProviderBrokers;

pub struct GrantRecipient {
    key: RsaPrivateKey,
    public_jwk: String,
    thumb: String,
    account: String,
    workspace: String,
    generation: i64,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Plaintext {
    zuse_account_id: String,
    workspace_id: String,
    runtime_generation: i64,
    key_thumbprint: String,
    authority_incarnation_id: String,
    authority_epoch: i64,
    provider_id: Option<CloudAuthProvider>,
    provider_account_id: Option<String>,
    chatgpt_account_id: Option<String>,
    chatgpt_plan_type: Option<String>,
    access_token: Option<Secret>,
    method: Option<String>,
    credential_kind: Option<String>,
    proxy_base_url: Option<String>,
    secret: Option<Secret>,
    issued_at: i64,
    expires_at: i64,
}
struct Secret(Zeroizing<String>);
impl<'de> Deserialize<'de> for Secret {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        Ok(Self(Zeroizing::new(String::deserialize(d)?)))
    }
}
pub struct Credential {
    pub method: String,
    pub kind: String,
    pub secret: Zeroizing<String>,
    pub expires_at: i64,
    pub account_id: Option<String>,
    pub plan_type: Option<String>,
    pub proxy_base_url: Option<String>,
}
impl Credential {
    fn copy(&self) -> Self {
        Self {
            method: self.method.clone(),
            kind: self.kind.clone(),
            secret: Zeroizing::new(self.secret.to_string()),
            expires_at: self.expires_at,
            account_id: self.account_id.clone(),
            plan_type: self.plan_type.clone(),
            proxy_base_url: self.proxy_base_url.clone(),
        }
    }
}
impl GrantRecipient {
    pub(crate) fn new(
        identity: &Identity,
        bootstrap: &CloudRuntimeBootstrap,
        key: RsaPrivateKey,
        public_jwk: String,
    ) -> Result<Self> {
        ensure!(
            identity
                .bootstrap()
                .is_some_and(|known| known.workspace_id == bootstrap.workspace_id
                    && known.zuse_account_id == bootstrap.zuse_account_id
                    && known.runtime_generation == bootstrap.runtime_generation),
            "runtime_grant_identity_mismatch"
        );
        let jwk: serde_json::Value = serde_json::from_str(&public_jwk)?;
        let thumb = B64.encode(Sha256::digest(serde_json::to_vec(
            &serde_json::json!({"e":jwk["e"],"kty":"RSA","n":jwk["n"]}),
        )?));
        Ok(Self {
            key,
            public_jwk,
            thumb,
            account: bootstrap.zuse_account_id.clone(),
            workspace: bootstrap.workspace_id.clone(),
            generation: bootstrap.runtime_generation,
        })
    }
    pub fn open(
        &self,
        provider: CloudAuthProvider,
        request: &str,
        sealed: &SealedProviderGrant,
        now: i64,
    ) -> Result<Credential> {
        ensure!(
            sealed.protocol_version == 1
                && (sealed.provider_id == Some(provider)
                    || (provider == CloudAuthProvider::Codex && sealed.provider_id.is_none()))
                && sealed.request_id == request
                && sealed.key_thumbprint == self.thumb
                && sealed.authority_epoch > 0
                && !sealed.authority_incarnation_id.is_empty()
                && sealed.ciphertext.len() <= 32768,
            "provider_grant_binding_invalid"
        );
        let wrapped = B64.decode(&sealed.wrapped_key)?;
        let key = Zeroizing::new(
            self.key
                .decrypt(Oaep::new::<Sha256>(), &wrapped)
                .map_err(|_| anyhow::anyhow!("provider_grant_decryption_failed"))?,
        );
        let iv = B64.decode(&sealed.iv)?;
        let tag = B64.decode(&sealed.tag)?;
        ensure!(
            key.len() == 32 && iv.len() == 12 && tag.len() == 16,
            "provider_grant_decryption_failed"
        );
        let mut ciphertext = B64.decode(&sealed.ciphertext)?;
        ciphertext.extend_from_slice(&tag);
        let cipher = Aes256Gcm::new_from_slice(&key)
            .map_err(|_| anyhow::anyhow!("provider_grant_decryption_failed"))?;
        let bytes = Zeroizing::new(
            cipher
                .decrypt(
                    Nonce::from_slice(&iv),
                    Payload {
                        msg: &ciphertext,
                        aad: &sealed.additional_data(),
                    },
                )
                .map_err(|_| anyhow::anyhow!("provider_grant_decryption_failed"))?,
        );
        let value: Plaintext = serde_json::from_slice(&bytes)
            .map_err(|_| anyhow::anyhow!("provider_grant_payload_invalid"))?;
        ensure!(
            value.zuse_account_id == self.account
                && value.workspace_id == self.workspace
                && value.runtime_generation == self.generation
                && (value.provider_id == Some(provider)
                    || (provider == CloudAuthProvider::Codex && value.provider_id.is_none()))
                && (sealed.provider_id.is_some()
                    || value.provider_id.is_none()
                    || value.provider_id == Some(CloudAuthProvider::Codex))
                && value.key_thumbprint == sealed.key_thumbprint
                && value.authority_incarnation_id == sealed.authority_incarnation_id
                && value.authority_epoch == sealed.authority_epoch
                && value.issued_at <= now + 60_000
                && value.expires_at > now + 60_000,
            "provider_grant_payload_binding_invalid"
        );
        // The original device-auth Codex authority uses an access-token-only envelope.
        // Its discriminator is absent in both authenticated metadata and payload.
        let legacy_codex = provider == CloudAuthProvider::Codex && sealed.provider_id.is_none();
        let (method, kind, secret) = if legacy_codex {
            ensure!(
                value
                    .chatgpt_account_id
                    .as_ref()
                    .is_some_and(|id| !id.is_empty() && id.len() <= 256),
                "provider_grant_account_missing"
            );
            (
                "subscription".to_owned(),
                "oauth-token".to_owned(),
                value.access_token,
            )
        } else {
            let method = value
                .method
                .filter(|m| matches!(m.as_str(), "subscription" | "api-key" | "custom" | "proxy"))
                .ok_or_else(|| anyhow::anyhow!("provider_grant_method_unsupported"))?;
            // Antigravity alone receives agy's whole token file; no other
            // provider may be handed a file to write.
            let kind = value
                .credential_kind
                .filter(|k| {
                    matches!(k.as_str(), "api-key" | "oauth-token")
                        || (provider == CloudAuthProvider::Antigravity
                            && k == zuse_protocol::cloud_auth::antigravity::CREDENTIAL_KIND
                            && method == "subscription")
                })
                .ok_or_else(|| anyhow::anyhow!("provider_grant_kind_unsupported"))?;
            (method, kind, value.secret)
        };
        let secret = secret
            .ok_or_else(|| anyhow::anyhow!("provider_grant_secret_missing"))?
            .0;
        ensure!(!secret.is_empty(), "provider_grant_secret_missing");
        Ok(Credential {
            method,
            kind,
            secret,
            expires_at: value.expires_at,
            account_id: value.provider_account_id.or(value.chatgpt_account_id),
            plan_type: value.chatgpt_plan_type,
            proxy_base_url: value.proxy_base_url,
        })
    }
}
/// The tokens inside an Antigravity token-file grant, so transcripts and tool
/// output hide them even if the agent prints agy's file.
fn token_file_secrets(credential: &Credential) -> Vec<Zeroizing<String>> {
    use zuse_protocol::cloud_auth::antigravity;
    if credential.kind != antigravity::CREDENTIAL_KIND {
        return Vec::new();
    }
    let Ok(file) = serde_json::from_str::<antigravity::TokenFile>(&credential.secret) else {
        return Vec::new();
    };
    let contents = Zeroizing::new(file.contents);
    let Ok(value) = serde_json::from_str::<serde_json::Value>(&contents) else {
        return Vec::new();
    };
    let token = value.get("token").unwrap_or(&value);
    [
        "access_token",
        "refresh_token",
        "id_token",
        "accessToken",
        "refreshToken",
    ]
    .iter()
    .filter_map(|key| token[*key].as_str())
    .filter(|s| s.len() >= 8)
    .map(|s| Zeroizing::new(s.to_owned()))
    .collect()
}
/// Pause before the single grant retry: long enough for a refresh another
/// request holds to finish its first step, short enough to stay inside a turn.
const GRANT_RETRY_DELAY: std::time::Duration = std::time::Duration::from_secs(1);
/// A short, loggable code for a grant failure. Grant errors are fixed codes;
/// anything else is logged generically so no payload text can reach a log.
fn failure_code(error: &anyhow::Error) -> String {
    if let Some(failure) = error.downcast_ref::<crate::authority::Failure>() {
        return failure.code.to_owned();
    }
    let text = error.to_string();
    if !text.is_empty()
        && text.len() <= 64
        && text
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
    {
        text
    } else {
        "provider_grant_failed".into()
    }
}
/// Record why a grant failed, then hand back the provider's generic
/// "reconnecting" error the harness shows. Code only, never the payload.
#[cfg(feature = "engine")]
pub(crate) fn reconnecting(
    provider: CloudAuthProvider,
    step: &'static str,
) -> impl FnOnce(anyhow::Error) -> zuse_providers::HarnessError {
    move |error| {
        tracing::warn!(
            provider = provider.id(),
            step,
            code = failure_code(&error),
            "Provider credential unavailable"
        );
        zuse_providers::HarnessError::Protocol(provider.reconnecting().into())
    }
}
struct State {
    cached: Option<Credential>,
    connection: Option<(String, i64)>,
    rejected: bool,
    request: Option<(String, bool, Option<String>)>,
}
pub struct ProviderBroker {
    #[cfg(feature = "engine")]
    native_memory_sessions: Arc<zuse_providers::codex::memory::ManagedMemorySessions>,
    #[cfg(feature = "engine")]
    secret_filter: std::sync::OnceLock<Arc<zuse_providers::credentials::redaction::Secrets>>,
    recipient: GrantRecipient,
    provider: CloudAuthProvider,
    authority: Authority,
    bootstrap: watch::Receiver<CloudRuntimeBootstrap>,
    state: Mutex<State>,
    revision: AtomicU64,
    weak: std::sync::Weak<Self>,
    local_proxy: Mutex<Option<local_proxy::Endpoint>>,
}
impl ProviderBroker {
    pub fn new(
        recipient: GrantRecipient,
        provider: CloudAuthProvider,
        authority: Authority,
        bootstrap: watch::Receiver<CloudRuntimeBootstrap>,
    ) -> Arc<Self> {
        Arc::new_cyclic(|weak| Self {
            weak: weak.clone(),
            local_proxy: Mutex::new(None),
            #[cfg(feature = "engine")]
            native_memory_sessions: zuse_providers::codex::memory::ManagedMemorySessions::new(),
            #[cfg(feature = "engine")]
            secret_filter: std::sync::OnceLock::new(),
            revision: AtomicU64::new(0),
            recipient,
            provider,
            authority,
            bootstrap,
            state: Mutex::new(State {
                cached: None,
                connection: None,
                rejected: false,
                request: None,
            }),
        })
    }
    #[cfg(feature = "engine")]
    pub fn native_memory_sessions(
        &self,
    ) -> Arc<zuse_providers::codex::memory::ManagedMemorySessions> {
        self.native_memory_sessions.clone()
    }
    #[cfg(feature = "engine")]
    pub fn set_secret_filter(
        &self,
        filter: Arc<zuse_providers::credentials::redaction::Secrets>,
    ) -> Result<()> {
        if let Ok(state) = self.state.try_lock() {
            if let Some(credential) = &state.cached {
                filter.record(&credential.secret)?;
            }
        }
        self.secret_filter
            .set(filter)
            .map_err(|_| anyhow::anyhow!("runtime_secret_filter_already_configured"))
    }
    pub(crate) async fn child_credential(
        &self,
        unauthorized: bool,
        previous: Option<&str>,
    ) -> Result<Credential> {
        let mut credential = self.resolve_credential(unauthorized, previous).await?;
        if credential.method == "proxy" {
            let mut proxy = self.local_proxy.lock().await;
            if proxy.is_none() {
                *proxy = Some(local_proxy::Endpoint::start(self.weak.clone()).await?);
            }
            let endpoint = proxy.as_ref().unwrap();
            credential.secret = Zeroizing::new(endpoint.secret.to_string());
            credential.proxy_base_url = Some(endpoint.url.clone());
            #[cfg(feature = "engine")]
            if let Some(filter) = self.secret_filter.get() {
                filter.record(&credential.secret)?;
            }
        }
        Ok(credential)
    }
    pub async fn credential(&self) -> Result<Credential> {
        self.resolve_credential(false, None).await
    }
    /// One grant, retried once after a transient failure (the API was
    /// unreachable, answered 5xx or 429). A refresh the server could not start
    /// answers "reconnecting" and succeeds a moment later; without the retry
    /// the whole turn failed. A server that answered has finished that request
    /// (its receipt is closed), so the retry uses a new request id; after an
    /// unreachable API it keeps the id, which the server dedupes.
    pub(crate) async fn resolve_credential(
        &self,
        unauthorized: bool,
        previous: Option<&str>,
    ) -> Result<Credential> {
        let error = match self.resolve_once(unauthorized, previous).await {
            Ok(credential) => return Ok(credential),
            Err(error) => error,
        };
        let failure = error.downcast_ref::<crate::authority::Failure>();
        if !failure.is_some_and(|f| f.retryable) {
            return Err(error);
        }
        tracing::warn!(
            provider = self.provider.id(),
            code = failure_code(&error),
            "Provider grant failed; retrying once"
        );
        if failure.is_some_and(|f| f.code != "runtime_authority_unreachable") {
            self.state.lock().await.request = None;
        }
        tokio::time::sleep(GRANT_RETRY_DELAY).await;
        self.resolve_once(unauthorized, previous).await
    }
    async fn resolve_once(&self, unauthorized: bool, previous: Option<&str>) -> Result<Credential> {
        let observed = self.revision.load(Ordering::Acquire);
        let mut state = self.state.lock().await;
        let boot = self.bootstrap.borrow().clone();
        ensure!(
            boot.runtime_generation == self.recipient.generation
                && boot.workspace_id == self.recipient.workspace
                && boot.zuse_account_id == self.recipient.account,
            "runtime_grant_identity_mismatch"
        );
        if let Some(previous) = previous {
            ensure!(
                state
                    .cached
                    .as_ref()
                    .is_none_or(|c| c.account_id.as_deref() == Some(previous)),
                "provider_grant_account_changed"
            );
        }
        if let Some(cached) = &state.cached
            && ((!unauthorized && !state.rejected && cached.expires_at > now_ms() + 300_000)
                || (self.revision.load(Ordering::Acquire) != observed
                    && cached.expires_at > now_ms() + 60_000))
        {
            return Ok(cached.copy());
        }
        let unauthorized = unauthorized || state.rejected;
        if unauthorized {
            state.rejected = true;
        }
        let previous = previous
            .map(str::to_owned)
            .or_else(|| state.cached.as_ref().and_then(|c| c.account_id.clone()));
        if state
            .request
            .as_ref()
            .is_none_or(|(_, force, account)| *force != unauthorized || account != &previous)
        {
            state.request = Some((
                uuid::Uuid::new_v4().to_string(),
                unauthorized,
                previous.clone(),
            ));
        }
        let id = state
            .request
            .as_ref()
            .expect("grant request initialized")
            .0
            .clone();
        let request = ProviderGrantRequest {
            request_id: id.clone(),
            protocol_version: 1,
            runtime_generation: boot.runtime_generation,
            credential_public_jwk: self.recipient.public_jwk.clone(),
            reason: if unauthorized {
                GrantReason::Unauthorized
            } else if state.cached.is_some() {
                GrantReason::Proactive
            } else {
                GrantReason::Initial
            },
            previous_provider_account_id: (self.provider != CloudAuthProvider::Codex)
                .then(|| previous.clone())
                .flatten(),
            previous_chatgpt_account_id: (self.provider == CloudAuthProvider::Codex)
                .then(|| previous.clone())
                .flatten(),
        };
        let response = self
            .authority
            .post(
                &boot.workspace_id,
                &["runtime", "providers", self.provider.id(), "grant"],
                &boot.runtime_credential,
                &serde_json::to_value(request)?,
            )
            .await?;
        let sealed: SealedProviderGrant = serde_json::from_value(response)
            .map_err(|_| anyhow::anyhow!("provider_grant_response_invalid"))?;
        let value = self.recipient.open(self.provider, &id, &sealed, now_ms())?;
        if value.method == "proxy" {
            self.authority.model_proxy_url(
                self.provider,
                value
                    .proxy_base_url
                    .as_deref()
                    .ok_or_else(|| anyhow::anyhow!("provider_proxy_url_missing"))?,
            )?;
            ensure!(value.kind == "api-key", "provider_proxy_kind_invalid");
        } else {
            ensure!(
                value.proxy_base_url.is_none(),
                "provider_proxy_url_unexpected"
            );
        }
        let latest = self.bootstrap.borrow();
        ensure!(
            latest.runtime_generation == self.recipient.generation
                && latest.workspace_id == self.recipient.workspace
                && latest.zuse_account_id == self.recipient.account,
            "runtime_grant_identity_mismatch"
        );
        ensure!(
            previous
                .as_ref()
                .is_none_or(|previous| value.account_id.as_ref() == Some(previous)),
            "provider_grant_account_changed"
        );
        #[cfg(feature = "engine")]
        if let Some(filter) = self.secret_filter.get() {
            filter.record(&value.secret)?;
            for token in token_file_secrets(&value) {
                filter.record(&token)?;
            }
        }
        let copy = value.copy();
        state.rejected = false;
        state.cached = Some(value);
        state.connection = Some((sealed.authority_incarnation_id, sealed.authority_epoch));
        state.request = None;
        self.revision.fetch_add(1, Ordering::Release);
        Ok(copy)
    }
}
#[cfg(feature = "engine")]
#[async_trait::async_trait]
impl zuse_providers::credentials::CredentialResolver for ProviderBroker {
    async fn before_turn(
        &self,
    ) -> std::result::Result<
        zuse_providers::credentials::ChildEnvironment,
        zuse_providers::HarnessError,
    > {
        self.resume_credential()
            .await
            .map_err(reconnecting(self.provider, "before_turn"))?;
        zuse_providers::credentials::CredentialResolver::environment(self).await
    }
    async fn environment(
        &self,
    ) -> std::result::Result<
        zuse_providers::credentials::ChildEnvironment,
        zuse_providers::HarnessError,
    > {
        let credential = self
            .child_credential(false, None)
            .await
            .map_err(reconnecting(self.provider, "environment"))?;
        if self.provider != CloudAuthProvider::Claude || credential.method == "custom" {
            return Err(zuse_providers::HarnessError::Protocol(
                "provider_grant_adapter_required".into(),
            ));
        }
        let key = if credential.kind == "oauth-token" {
            "CLAUDE_CODE_OAUTH_TOKEN"
        } else {
            "ANTHROPIC_API_KEY"
        };
        let mut environment =
            zuse_providers::credentials::ChildEnvironment::new(key, credential.secret);
        if let Some(base) = credential.proxy_base_url {
            environment = environment.and(
                "ANTHROPIC_BASE_URL",
                Zeroizing::new(base.trim_end_matches("/v1").to_owned()),
            );
        }
        Ok(environment)
    }
}

#[cfg(feature = "engine")]
#[async_trait::async_trait]
impl zuse_providers::codex::auth::CredentialResolver for ProviderBroker {
    async fn environment(
        &self,
    ) -> std::result::Result<
        zuse_providers::credentials::ChildEnvironment,
        zuse_providers::HarnessError,
    > {
        let credential = self
            .child_credential(false, None)
            .await
            .map_err(reconnecting(CloudAuthProvider::Codex, "environment"))?;
        Ok(match credential.proxy_base_url {
            Some(base) => zuse_providers::credentials::ChildEnvironment::empty()
                .and("OPENAI_BASE_URL", Zeroizing::new(base)),
            None => zuse_providers::credentials::ChildEnvironment::empty(),
        })
    }
    async fn before_turn(
        &self,
    ) -> std::result::Result<zuse_providers::codex::auth::Credential, zuse_providers::HarnessError>
    {
        self.resume_credential()
            .await
            .map_err(reconnecting(CloudAuthProvider::Codex, "before_turn"))?;
        zuse_providers::codex::auth::CredentialResolver::resolve(self, false, None).await
    }
    async fn resolve(
        &self,
        unauthorized: bool,
        previous_account: Option<&str>,
    ) -> std::result::Result<zuse_providers::codex::auth::Credential, zuse_providers::HarnessError>
    {
        use zuse_providers::codex::auth::Credential as Codex;
        let error = || zuse_providers::HarnessError::Protocol("codex-auth-reconnecting".into());
        if self.provider != CloudAuthProvider::Codex {
            return Err(error());
        }
        let credential = self
            .child_credential(unauthorized, previous_account)
            .await
            .map_err(reconnecting(CloudAuthProvider::Codex, "resolve"))?;
        match (credential.method.as_str(), credential.kind.as_str()) {
            ("api-key" | "proxy", "api-key") => Ok(Codex::ApiKey(credential.secret)),
            ("subscription", "oauth-token") => Ok(Codex::ChatGpt {
                access_token: credential.secret,
                account_id: credential
                    .account_id
                    .filter(|s| !s.is_empty())
                    .ok_or_else(error)?,
                plan_type: credential.plan_type,
            }),
            _ => Err(error()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rsa::pkcs8::DecodePrivateKey;
    fn recipient() -> GrantRecipient {
        let keys: serde_json::Value =
            serde_json::from_str(include_str!("../../cloud/tests/fixtures/cloud-crypto.json"))
                .unwrap();
        GrantRecipient {
            key: RsaPrivateKey::from_pkcs8_der(
                &B64.decode(keys["runtimePrivatePkcs8"].as_str().unwrap())
                    .unwrap(),
            )
            .unwrap(),
            public_jwk: keys["runtimePublicJwk"].to_string(),
            thumb: keys["runtimeThumbprint"].as_str().unwrap().into(),
            account: "user-original".into(),
            workspace: "workspace-original".into(),
            generation: 2,
        }
    }
    fn seal(
        recipient: &GrantRecipient,
        request: &str,
        now: i64,
        account: &str,
    ) -> SealedProviderGrant {
        let key = [7u8; 32];
        let iv = [9u8; 12]; // Synthetic fixtures only, never used outside these tests.
        let mut sealed = SealedProviderGrant {
            protocol_version: 1,
            provider_id: None,
            request_id: request.into(),
            key_thumbprint: recipient.thumb.clone(),
            authority_incarnation_id: "authority-test".into(),
            authority_epoch: 1,
            wrapped_key: B64.encode(
                rsa::RsaPublicKey::from(&recipient.key)
                    .encrypt(&mut rand::thread_rng(), Oaep::new::<Sha256>(), &key)
                    .unwrap(),
            ),
            iv: B64.encode(iv),
            ciphertext: String::new(),
            tag: String::new(),
        };
        let plaintext = serde_json::json!({"zuseAccountId":"user-original","workspaceId":"workspace-original",
            "runtimeGeneration":2,"keyThumbprint":recipient.thumb,"authorityIncarnationId":"authority-test","authorityEpoch":1,
            "providerId":"codex","issuedAt":now,"expiresAt":now+3_600_000,"accessToken":"synthetic-codex-access",
            "chatgptAccountId":account,"chatgptPlanType":"test-plan"});
        let encrypted = Aes256Gcm::new_from_slice(&key)
            .unwrap()
            .encrypt(
                Nonce::from_slice(&iv),
                Payload {
                    msg: &serde_json::to_vec(&plaintext).unwrap(),
                    aad: &sealed.additional_data(),
                },
            )
            .unwrap();
        sealed.ciphertext = B64.encode(&encrypted[..encrypted.len() - 16]);
        sealed.tag = B64.encode(&encrypted[encrypted.len() - 16..]);
        sealed
    }
    #[test]
    fn device_auth_codex_grant_has_no_refresh_token_and_rejects_cross_provider_delivery() {
        let recipient = recipient();
        let sealed = seal(&recipient, "request", 1000, "account-a");
        let credential = recipient
            .open(CloudAuthProvider::Codex, "request", &sealed, 1000)
            .unwrap();
        assert_eq!(credential.secret.as_str(), "synthetic-codex-access");
        assert_eq!(credential.account_id.as_deref(), Some("account-a"));
        assert!(
            recipient
                .open(CloudAuthProvider::Claude, "request", &sealed, 1000)
                .is_err()
        );
        assert!(
            recipient
                .open(CloudAuthProvider::Codex, "other-request", &sealed, 1000)
                .is_err()
        );
        assert!(
            recipient
                .open(CloudAuthProvider::Codex, "request", &sealed, 3_550_000)
                .is_err()
        );
    }

    /// A run on another account must not start on the login this computer
    /// still holds; one on the same account keeps it.
    #[tokio::test]
    async fn a_run_on_another_account_lets_go_of_the_old_login() {
        use serde_json::json;
        let boot: CloudRuntimeBootstrap = serde_json::from_value(json!({"workspaceId":"workspace","zuseAccountId":"user","chatId":"chat","initialSessionId":"session","runtimeCredential":"synthetic-runtime","runtimeGeneration":2,"gatewayEpoch":1,"runtimeCredentialExpiresAt":9999999999999i64,"gatewayUrl":"wss://test.invalid","gatewayProtocol":"test","sealedTranscriptKey":"synthetic"})).unwrap();
        let (_updates, receiver) = watch::channel(boot);
        let broker = ProviderBroker::new(
            recipient(),
            CloudAuthProvider::Claude,
            Authority::new("https://test.invalid").unwrap(),
            receiver,
        );
        {
            let mut state = broker.state.lock().await;
            state.connection = Some(("connection_a".into(), 1));
            state.cached = Some(Credential {
                method: "setup-token".into(),
                kind: "oauth".into(),
                secret: Zeroizing::new("first".into()),
                expires_at: now_ms() + 3_600_000,
                account_id: None,
                plan_type: None,
                proxy_base_url: None,
            });
        }
        let brokers = ProviderBrokers::new(vec![broker.clone()]);
        let run = |harness: &str, options: serde_json::Value| -> zuse_protocol::RunRequest {
            serde_json::from_value(json!({"prompt":"Go on","harness":harness,"model":"opus",
                "reasoning":null,"modelOptions":options,"cwd":".","sandbox":"workspace-write",
                "autoApprove":false,"resume":null,"worktree":null,"mcp":null,"attachments":[]}))
            .unwrap()
        };
        let named = |account: &str| json!({"zuseAgentAccount":account});
        for keeps in [
            run("claude-code", json!({})),
            run("claude-code", named("connection_a")),
            run("codex", named("connection_b")),
        ] {
            brokers.use_account(&keeps).await;
            assert!(broker.state.lock().await.cached.is_some());
        }
        brokers
            .use_account(&run("claude-code", named("connection_b")))
            .await;
        let state = broker.state.lock().await;
        assert!(state.cached.is_none() && state.connection.is_none());
    }

    /// A grant that fails once with a 503 (the server could not start the
    /// refresh) is retried once with a new request id; the turn starts.
    #[tokio::test]
    async fn a_transient_grant_failure_is_retried_once_before_the_turn_fails() {
        use axum::{Json, Router, http::StatusCode, response::IntoResponse, routing::post};
        use serde_json::json;
        let requests = Arc::new(Mutex::new(Vec::<String>::new()));
        let seen = requests.clone();
        let app = Router::new().route(
            "/v1/cloud/workspaces/workspace-original/runtime/providers/codex/grant",
            post(move |Json(body): Json<serde_json::Value>| {
                let seen = seen.clone();
                async move {
                    let id = body["requestId"].as_str().unwrap().to_owned();
                    let mut seen = seen.lock().await;
                    seen.push(id.clone());
                    if seen.len() == 1 {
                        return (
                            StatusCode::SERVICE_UNAVAILABLE,
                            Json(json!({"error":"codex-auth-reconnecting"})),
                        )
                            .into_response();
                    }
                    let sealed = seal(&recipient(), &id, now_ms(), "account-a");
                    Json(serde_json::to_value(sealed).unwrap()).into_response()
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        let boot: CloudRuntimeBootstrap = serde_json::from_value(json!({"workspaceId":"workspace-original","zuseAccountId":"user-original","chatId":"chat","initialSessionId":"session","runtimeCredential":"synthetic-runtime","runtimeGeneration":2,"gatewayEpoch":1,"runtimeCredentialExpiresAt":9999999999999i64,"gatewayUrl":"wss://test.invalid","gatewayProtocol":"test","sealedTranscriptKey":"synthetic"})).unwrap();
        let (_updates, receiver) = watch::channel(boot);
        let broker = ProviderBroker::new(
            recipient(),
            CloudAuthProvider::Codex,
            Authority::new(&origin).unwrap(),
            receiver,
        );
        #[cfg(feature = "engine")]
        {
            let credential =
                zuse_providers::codex::auth::CredentialResolver::before_turn(broker.as_ref())
                    .await
                    .unwrap();
            assert!(matches!(
                credential,
                zuse_providers::codex::auth::Credential::ChatGpt { .. }
            ));
        }
        #[cfg(not(feature = "engine"))]
        {
            broker.resume_credential().await.unwrap();
            broker.credential().await.unwrap();
        }
        let requests = requests.lock().await;
        assert_eq!(requests.len(), 2, "one failure, one retry, then the cache");
        assert_ne!(
            requests[0], requests[1],
            "the server answered, so the retry is a new request"
        );
        server.abort();
    }
    #[tokio::test]
    async fn stable_guest_proxy_rotates_upstream_credentials_and_fences_revocation() {
        use axum::{Json, Router, routing::post};
        use serde_json::json;
        let observed = Arc::new(Mutex::new(Vec::new()));
        let captured = observed.clone();
        let app = Router::new().route(
            "/v1/runtime/models/codex/responses",
            post(
                move |headers: axum::http::HeaderMap, Json(body): Json<serde_json::Value>| {
                    let captured = captured.clone();
                    async move {
                        captured.lock().await.push((headers, body));
                        Json(json!({"id":"synthetic-response"}))
                    }
                },
            ),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        let boot: CloudRuntimeBootstrap = serde_json::from_value(json!({"workspaceId":"workspace-original","zuseAccountId":"user-original","chatId":"chat","initialSessionId":"session","runtimeCredential":"synthetic-runtime","runtimeGeneration":2,"gatewayEpoch":1,"runtimeCredentialExpiresAt":9999999999999i64,"gatewayUrl":"wss://test.invalid","gatewayProtocol":"test","sealedTranscriptKey":"synthetic"})).unwrap();
        let (updates, receiver) = watch::channel(boot.clone());
        let broker = ProviderBroker::new(
            recipient(),
            CloudAuthProvider::Codex,
            Authority::new(&origin).unwrap(),
            receiver,
        );
        let credential = |token: &str| Credential {
            method: "proxy".into(),
            kind: "api-key".into(),
            secret: Zeroizing::new(token.into()),
            expires_at: now_ms() + 3_600_000,
            account_id: None,
            plan_type: None,
            proxy_base_url: Some(format!("{origin}/v1/runtime/models/codex")),
        };
        broker.state.lock().await.cached = Some(credential("ticket-first"));
        let local = broker.child_credential(false, None).await.unwrap();
        assert_ne!(local.secret.as_str(), "ticket-first");
        let url = format!("{}/responses", local.proxy_base_url.as_deref().unwrap());
        let client = reqwest::Client::new();
        assert_eq!(
            client
                .post(&url)
                .json(&json!({}))
                .send()
                .await
                .unwrap()
                .status(),
            401
        );
        for ticket in ["ticket-first", "ticket-second"] {
            broker.state.lock().await.cached = Some(credential(ticket));
            let next = broker.child_credential(false, None).await.unwrap();
            assert_eq!(next.secret.as_str(), local.secret.as_str());
            assert_eq!(next.proxy_base_url, local.proxy_base_url);
            let response = client
                .post(&url)
                .bearer_auth(local.secret.as_str())
                .header("cookie", "must-not-forward")
                .header("x-zuse-workspace", "organization:other")
                .header("openai-beta", "responses=v1")
                .json(&json!({"model":"test-model"}))
                .send()
                .await
                .unwrap();
            assert_eq!(response.status(), 200);
            let seen = observed.lock().await;
            let (headers, body) = seen.last().unwrap();
            assert_eq!(headers["authorization"], format!("Bearer {ticket}"));
            assert!(!headers.contains_key("cookie"));
            assert!(!headers.contains_key("x-zuse-workspace"));
            assert_eq!(headers["openai-beta"], "responses=v1");
            assert_eq!(body["model"], "test-model");
        }
        assert_eq!(
            client
                .post(format!(
                    "{}/unknown",
                    local.proxy_base_url.as_deref().unwrap()
                ))
                .bearer_auth(local.secret.as_str())
                .send()
                .await
                .unwrap()
                .status(),
            404
        );
        // An upstream origin cannot be substituted even in an otherwise valid cached grant.
        broker
            .state
            .lock()
            .await
            .cached
            .as_mut()
            .unwrap()
            .proxy_base_url = Some("https://other.invalid/v1/runtime/models/codex".into());
        assert_eq!(
            client
                .post(&url)
                .bearer_auth(local.secret.as_str())
                .json(&json!({}))
                .send()
                .await
                .unwrap()
                .status(),
            401
        );
        broker.state.lock().await.cached = Some(credential("ticket-second"));
        let mut changed = boot;
        changed.runtime_generation += 1;
        updates.send(changed).unwrap();
        assert_eq!(
            client
                .post(&url)
                .bearer_auth(local.secret.as_str())
                .json(&json!({}))
                .send()
                .await
                .unwrap()
                .status(),
            401
        );
        assert_eq!(observed.lock().await.len(), 2);
        drop(broker);
        assert!(
            client
                .post(&url)
                .bearer_auth(local.secret.as_str())
                .json(&json!({}))
                .send()
                .await
                .is_err()
        );
        server.abort();
    }
    #[test]
    fn original_node_grants_decrypt_and_reject_changed_scope_expiry_and_authenticated_metadata() {
        let keys: serde_json::Value =
            serde_json::from_str(include_str!("../../cloud/tests/fixtures/cloud-crypto.json"))
                .unwrap();
        let fixture: serde_json::Value =
            serde_json::from_str(include_str!("../tests/fixtures/provider-grant.json")).unwrap();
        let recipient = GrantRecipient {
            key: RsaPrivateKey::from_pkcs8_der(
                &B64.decode(keys["runtimePrivatePkcs8"].as_str().unwrap())
                    .unwrap(),
            )
            .unwrap(),
            public_jwk: keys["runtimePublicJwk"].to_string(),
            thumb: keys["runtimeThumbprint"].as_str().unwrap().into(),
            account: "user-original".into(),
            workspace: "workspace-original".into(),
            generation: 2,
        };
        let request = fixture["requestId"].as_str().unwrap();
        let now = fixture["now"].as_i64().unwrap();
        let good: SealedProviderGrant = serde_json::from_value(fixture["good"].clone()).unwrap();
        let credential = recipient
            .open(CloudAuthProvider::Claude, request, &good, now)
            .unwrap();
        assert_eq!(credential.secret.as_str(), "synthetic-key-fixture");
        for name in ["wrongAccount", "wrongGeneration", "shortLived"] {
            let sealed = serde_json::from_value(fixture[name].clone()).unwrap();
            assert!(
                recipient
                    .open(CloudAuthProvider::Claude, request, &sealed, now)
                    .is_err()
            );
        }
        let mut changed = good.clone();
        changed.authority_epoch += 1;
        assert!(
            recipient
                .open(CloudAuthProvider::Claude, request, &changed, now)
                .is_err()
        );
        let mut changed = good.clone();
        changed.provider_id = Some(CloudAuthProvider::Cursor);
        assert!(
            recipient
                .open(CloudAuthProvider::Claude, request, &changed, now)
                .is_err()
        );
        let mut changed = good;
        let mut ciphertext = B64.decode(&changed.ciphertext).unwrap();
        ciphertext[0] ^= 1;
        changed.ciphertext = B64.encode(ciphertext);
        assert!(
            recipient
                .open(CloudAuthProvider::Claude, request, &changed, now)
                .is_err()
        );
    }
}

impl ProviderBroker {
    /// The next run uses `connection`. When this computer last used another
    /// one, its login and the account it belonged to are let go of, so the
    /// agent's next start asks the server for the new one.
    pub async fn use_account(&self, connection: &str) {
        let mut state = self.state.lock().await;
        if state
            .connection
            .as_ref()
            .is_none_or(|(current, _)| current == connection)
        {
            return;
        }
        state.cached = None;
        state.connection = None;
        state.request = None;
        state.rejected = false;
    }
    /// A resume checks the selected authority connection even when a cached grant
    /// has time remaining. It does not mark a valid provider token unauthorized.
    pub async fn resume_credential(&self) -> Result<()> {
        let previous = {
            let mut state = self.state.lock().await;
            let previous = state.cached.as_ref().and_then(|c| c.account_id.clone());
            state.cached = None;
            state.request = None;
            // This is an explicit new-turn authority check, not a new vendor401.
            // Reuse a successfully rotated authority credential after an uncertain
            // previous delivery without forcing another OAuth rotation.
            state.rejected = false;
            previous
        };
        self.resolve_credential(false, previous.as_deref())
            .await
            .map(drop)
    }
}
