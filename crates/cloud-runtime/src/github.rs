//! Task-local GitHub credential broker. Only short-lived repository-scoped tokens
//! leave the authority. Tokens live in memory, never Git URLs/config/argv or disks.
mod cli;
mod fork;
pub use cli::{managed_cli_receipt, managed_cli_version, run_cli, run_profile};

use crate::{Authority, now_ms};
use anyhow::{Result, ensure};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use rsa::{Oaep, RsaPrivateKey};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    os::unix::fs::{DirBuilderExt, PermissionsExt},
    path::{Path, PathBuf},
    sync::Arc,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{UnixListener, UnixStream},
    sync::{Mutex, watch},
};
use zeroize::Zeroizing;
use zuse_protocol::cloud::CloudRuntimeBootstrap;

pub struct GitRecipient {
    key: RsaPrivateKey,
    public_jwk: String,
    thumb: String,
    workspace: String,
    owner: String,
    actor: String,
    generation: i64,
}
impl GitRecipient {
    pub(crate) fn new(
        bootstrap: &CloudRuntimeBootstrap,
        key: RsaPrivateKey,
        public_jwk: String,
    ) -> Result<Self> {
        let jwk: Value = serde_json::from_str(&public_jwk)?;
        let thumb = B64.encode(Sha256::digest(serde_json::to_vec(
            &json!({"e":jwk["e"],"kty":"RSA","n":jwk["n"]}),
        )?));
        let actor = bootstrap
            .extra
            .get("actorId")
            .and_then(Value::as_str)
            .or_else(|| {
                (!bootstrap.zuse_account_id.starts_with("organization:"))
                    .then_some(bootstrap.zuse_account_id.as_str())
            })
            .ok_or_else(|| anyhow::anyhow!("github_task_actor_missing"))?;
        Ok(Self {
            key,
            public_jwk,
            thumb,
            workspace: bootstrap.workspace_id.clone(),
            owner: bootstrap.zuse_account_id.clone(),
            actor: actor.to_owned(),
            generation: bootstrap.runtime_generation,
        })
    }
    /// `fork` is the contributor's fork a fork grant was asked for; the base
    /// grant names none.
    fn open(
        &self,
        response: &Value,
        request: &str,
        repository: &str,
        fork: Option<&str>,
    ) -> Result<Credential> {
        ensure!(
            response["protocolVersion"] == 1
                && response["requestId"] == request
                && response["runtimeGeneration"] == self.generation,
            "github_grant_binding_invalid"
        );
        let sealed = response["sealedGrant"]
            .as_str()
            .ok_or_else(|| anyhow::anyhow!("github_grant_invalid"))?;
        let raw = open_secret(&self.key, sealed)?;
        let mut value: Value =
            serde_json::from_slice(&raw).map_err(|_| anyhow::anyhow!("github_grant_invalid"))?;
        let token = match value.get_mut("token").map(Value::take) {
            Some(Value::String(token)) if !token.is_empty() && token.len() <= 32768 => {
                Zeroizing::new(token)
            }
            _ => return Err(anyhow::anyhow!("github_grant_invalid")),
        };
        ensure!(
            value["protocolVersion"] == 1
                && value["requestId"] == request
                && value["workspaceId"] == self.workspace
                && value["ownerId"] == self.owner
                && value["actorId"] == self.actor
                && value["runtimeGeneration"] == self.generation
                && value["credentialKeyThumbprint"] == self.thumb
                && value["repository"] == repository
                && value.get("forkRepository").and_then(Value::as_str) == fork,
            "github_grant_binding_invalid"
        );
        let expiry = value["expiresAtMs"]
            .as_i64()
            .filter(|e| *e > now_ms() + 5000 && *e <= now_ms() + 3_600_000)
            .ok_or_else(|| anyhow::anyhow!("github_grant_expired"))?;
        ensure!(
            response["expiresAtMs"] == expiry,
            "github_grant_binding_invalid"
        );
        // GitHub keeps honouring the token until the provider's own expiry,
        // which can be hours after this computer stops using it. The secret
        // filter hides it until then and no longer. A server that does not
        // say keeps it hidden for the runtime's lifetime.
        let hide_until = value["providerExpiresAtMs"]
            .as_i64()
            .filter(|provider| *provider >= expiry);
        let login = value["login"]
            .as_str()
            .filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'))
            .ok_or_else(|| anyhow::anyhow!("github_grant_invalid"))?
            .to_owned();
        let email = value["email"]
            .as_str()
            .filter(|s| {
                s.len() <= 256
                    && s.ends_with("@users.noreply.github.com")
                    && !s.chars().any(char::is_control)
            })
            .ok_or_else(|| anyhow::anyhow!("github_grant_invalid"))?
            .to_owned();
        Ok(Credential {
            token,
            expiry,
            hide_until,
            admitted_at: now_ms(),
            login,
            email,
        })
    }
}
pub(crate) fn open_secret(key: &RsaPrivateKey, sealed: &str) -> Result<Zeroizing<Vec<u8>>> {
    use aes_gcm::{
        Aes256Gcm, KeyInit, Nonce,
        aead::{Aead, Payload},
    };
    ensure!(sealed.len() <= 65536, "runtime_sealed_secret_invalid");
    let parts: Vec<_> = sealed.split('.').collect();
    ensure!(parts.len() == 5, "runtime_sealed_secret_invalid");
    let decode = |part: &str| {
        B64.decode(part)
            .map_err(|_| anyhow::anyhow!("runtime_sealed_secret_invalid"))
    };
    let header: Value = serde_json::from_slice(&decode(parts[0])?)
        .map_err(|_| anyhow::anyhow!("runtime_sealed_secret_invalid"))?;
    ensure!(
        header["alg"] == "RSA-OAEP-256"
            && header["enc"] == "A256GCM"
            && header.get("crit").is_none()
            && header.get("zip").is_none(),
        "runtime_sealed_secret_invalid"
    );
    let cek = Zeroizing::new(
        key.decrypt(Oaep::new::<Sha256>(), &decode(parts[1])?)
            .map_err(|_| anyhow::anyhow!("runtime_sealed_secret_invalid"))?,
    );
    let iv = decode(parts[2])?;
    let tag = decode(parts[4])?;
    ensure!(
        cek.len() == 32 && iv.len() == 12 && tag.len() == 16,
        "runtime_sealed_secret_invalid"
    );
    let mut ciphertext = decode(parts[3])?;
    ciphertext.extend_from_slice(&tag);
    Ok(Zeroizing::new(
        Aes256Gcm::new_from_slice(&cek)
            .map_err(|_| anyhow::anyhow!("runtime_sealed_secret_invalid"))?
            .decrypt(
                Nonce::from_slice(&iv),
                Payload {
                    msg: &ciphertext,
                    aad: parts[0].as_bytes(),
                },
            )
            .map_err(|_| anyhow::anyhow!("runtime_sealed_secret_invalid"))?,
    ))
}
struct Credential {
    token: Zeroizing<String>,
    expiry: i64,
    /// When GitHub stops accepting the token; `None` when the server didn't say.
    #[cfg_attr(not(feature = "engine"), allow(dead_code))]
    hide_until: Option<i64>,
    admitted_at: i64,
    login: String,
    email: String,
}
struct Broker {
    recipient: GitRecipient,
    authority: Authority,
    bootstrap: watch::Receiver<CloudRuntimeBootstrap>,
    repository: String,
    cached: Mutex<Option<Arc<Credential>>>,
    /// The user's token for each fork the server last allowed, by fork.
    forks: Mutex<HashMap<String, Arc<Credential>>>,
    #[cfg(feature = "engine")]
    secret_filter: std::sync::OnceLock<Arc<zuse_providers::credentials::redaction::Secrets>>,
}
/// A cached grant is reused only briefly, so the server rechecks access (and,
/// for a fork, its pull request) on the next push.
fn fresh(credential: &Credential) -> bool {
    credential.expiry > now_ms() + 60_000 && credential.admitted_at > now_ms() - 10_000
}
#[cfg(feature = "engine")]
fn hide(
    filter: &zuse_providers::credentials::redaction::Secrets,
    credential: &Credential,
) -> Result<()> {
    match credential.hide_until {
        Some(until) => filter.record_until(&credential.token, until)?,
        None => filter.record(&credential.token)?,
    }
    Ok(())
}
/// A stable code for why a grant failed, for the log and the message. Only
/// fixed strings: never an error's text, which could carry a URL or a body.
fn grant_failure_code(error: &anyhow::Error) -> &'static str {
    if let Some(failure) = error.downcast_ref::<crate::authority::Failure>() {
        return failure.code;
    }
    let text = format!("{error:#}");
    [
        "secret-filter-capacity-requires-runtime-restart",
        "github_runtime_fenced",
        "github_grant_expired",
        "github_grant_binding_invalid",
        "github_grant_invalid",
        "runtime_sealed_secret_invalid",
        "runtime_authority_response_invalid",
    ]
    .into_iter()
    .find(|code| text.contains(code))
    .unwrap_or("github_grant_failed")
}
/// What git (and the managed gh) gets when the task's repository has no token:
/// `quit=1` stops git, and the message says what happened and what to do. It
/// names this computer's Git sign-in so the agent doesn't reach for the GitHub
/// plugin, which is a separate connection.
fn grant_refusal(repository: &str, code: &str) -> Zeroizing<Vec<u8>> {
    let why = match code {
        "github_reconnect_required" | "github_account_changed" | "github_refresh_uncertain" => {
            "the user's GitHub connection needs to be renewed. Ask the user to reconnect GitHub in Zuse settings, then try again".to_owned()
        }
        "github_repository_access_denied"
        | "github_installation_changed"
        | "github_scoped_token_failed"
        | "github_native_disabled" => format!(
            "GitHub doesn't let this user's Zuse GitHub App sign-in reach {repository}. Ask the user to check the Zuse GitHub App's repository access in GitHub, then try again"
        ),
        "secret-filter-capacity-requires-runtime-restart" => {
            "this computer has handed out too many GitHub tokens since it started. Ask the user to restart the computer, then try again".to_owned()
        }
        "workspace_runtime_fenced" | "runtime_authority_fenced" | "github_runtime_fenced" => {
            "this computer's session with Zuse was just renewed or replaced. Try again in a moment".to_owned()
        }
        _ => format!(
            "the request failed ({code}). Try again in a minute; if it keeps failing, tell the user"
        ),
    };
    Zeroizing::new(
        format!(
            "quit=1\n{}Zuse couldn't sign this computer's git and gh in to GitHub for {repository}: {why}. (This is the computer's own Git sign-in, not the GitHub plugin.)\n\n",
            fork::MESSAGE_KEY
        )
        .into_bytes(),
    )
}
impl Broker {
    async fn credential(&self) -> Result<Arc<Credential>> {
        let mut cache = self.cached.lock().await;
        if let Some(known) = cache.as_ref().filter(|c| fresh(c)) {
            return Ok(known.clone());
        }
        let credential = self.grant(None).await?;
        *cache = Some(credential.clone());
        Ok(credential)
    }
    /// The server hands out a token for a fork only while an open pull request
    /// on the task's repository comes from it and allows maintainer edits.
    /// The cache is not held during the grant, so a slow grant for one fork
    /// never delays another past the helper's deadline.
    async fn fork_credential(&self, fork: &str) -> Result<Arc<Credential>> {
        let key = fork.to_ascii_lowercase();
        {
            let mut forks = self.forks.lock().await;
            forks.retain(|_, credential| fresh(credential));
            if let Some(known) = forks.get(&key) {
                return Ok(known.clone());
            }
        }
        let credential = self.grant(Some(fork)).await?;
        self.forks.lock().await.insert(key, credential.clone());
        Ok(credential)
    }
    async fn grant(&self, fork: Option<&str>) -> Result<Arc<Credential>> {
        let bootstrap = self.bootstrap.borrow().clone();
        ensure!(
            bootstrap.workspace_id == self.recipient.workspace
                && bootstrap.zuse_account_id == self.recipient.owner
                && bootstrap.runtime_generation == self.recipient.generation
                && bootstrap
                    .extra
                    .get("actorId")
                    .and_then(Value::as_str)
                    .unwrap_or(&bootstrap.zuse_account_id)
                    == self.recipient.actor,
            "github_runtime_fenced"
        );
        let request = uuid::Uuid::new_v4().to_string();
        let mut body = json!({"protocolVersion":1,"requestId":request,"runtimeGeneration":self.recipient.generation,"credentialPublicJwk":self.recipient.public_jwk});
        if let Some(fork) = fork {
            body["forkRepository"] = json!(fork);
        }
        let response = self
            .authority
            .post(
                &bootstrap.workspace_id,
                &["runtime", "github", "grant"],
                &bootstrap.runtime_credential,
                &body,
            )
            .await?;
        let credential =
            Arc::new(
                self.recipient
                    .open(&response, &request, &self.repository, fork)?,
            );
        #[cfg(feature = "engine")]
        if let Some(filter) = self.secret_filter.get() {
            hide(filter, &credential)?;
        }
        Ok(credential)
    }
    async fn respond(&self, input: &[u8], operation: &str) -> Result<Zeroizing<Vec<u8>>> {
        let fields = parse_input(input)?;
        let path = fields
            .get("path")
            .map(|path| path.strip_suffix(".git").unwrap_or(path));
        ensure!(
            fields.get("protocol").map(String::as_str) == Some("https")
                && fields.get("host").map(String::as_str) == Some("github.com")
                && path.is_some_and(valid_repository),
            "github_credential_scope_mismatch"
        );
        // Anything but the pinned repository can only be the fork behind one of
        // its pull requests; see `fork`.
        let fork = path.filter(|path| !path.eq_ignore_ascii_case(&self.repository));
        match operation {
            "get" => {
                let credential = match fork {
                    // Never just drop the connection: git would only print
                    // "github_credential_unavailable" and the agent would guess
                    // (it once offered to connect the GitHub plugin instead).
                    None => match self.credential().await {
                        Ok(credential) => credential,
                        Err(error) => {
                            let code = grant_failure_code(&error);
                            tracing::warn!(
                                repository = %self.repository,
                                code,
                                "GitHub credential refused; git and gh get no token"
                            );
                            return Ok(grant_refusal(&self.repository, code));
                        }
                    },
                    Some(fork) => match self.fork_credential(fork).await {
                        Ok(credential) => credential,
                        Err(error) => {
                            tracing::warn!(
                                repository = %self.repository,
                                code = grant_failure_code(&error),
                                "GitHub fork credential refused"
                            );
                            return Ok(fork::refusal(
                                &self.repository,
                                fork,
                                fork::Refusal::from_error(&error),
                            ));
                        }
                    },
                };
                ensure!(
                    fields
                        .get("username")
                        .is_none_or(|username| username == &credential.login),
                    "github_credential_scope_mismatch"
                );
                Ok(Zeroizing::new(
                    format!(
                        "username={}\npassword={}\n\n",
                        credential.login,
                        credential.token.as_str()
                    )
                    .into_bytes(),
                ))
            }
            "erase" => {
                *self.cached.lock().await = None;
                self.forks.lock().await.clear();
                Ok(Zeroizing::new(vec![]))
            }
            "store" => Ok(Zeroizing::new(vec![])),
            _ => Err(anyhow::anyhow!("github_credential_operation_invalid")),
        }
    }
}
pub struct GithubAuth {
    broker: Arc<Broker>,
    socket: PathBuf,
    directory: PathBuf,
    helper: String,
    task: tokio::task::JoinHandle<()>,
}
impl Drop for GithubAuth {
    fn drop(&mut self) {
        self.task.abort();
        cli::clear_profile(&self.directory);
        let _ = std::fs::remove_file(&self.socket);
        // Directory is generated privately by this owner; includes only helper
        // scripts and an isolated gh config, never reusable task artifacts.
        let _ = std::fs::remove_dir_all(&self.directory);
    }
}
impl GithubAuth {
    #[cfg(feature = "engine")]
    pub fn set_secret_filter(
        &self,
        filter: Arc<zuse_providers::credentials::redaction::Secrets>,
    ) -> Result<()> {
        if let Ok(cache) = self.broker.cached.try_lock() {
            if let Some(credential) = cache.as_ref() {
                hide(&filter, credential)?;
            }
        }
        if let Ok(forks) = self.broker.forks.try_lock() {
            for credential in forks.values() {
                hide(&filter, credential)?;
            }
        }
        let _ = self.broker.secret_filter.set(filter);
        Ok(())
    }
    pub fn start(
        recipient: GitRecipient,
        authority: Authority,
        bootstrap: watch::Receiver<CloudRuntimeBootstrap>,
        repository: &str,
        executable: &Path,
    ) -> Result<Self> {
        ensure!(
            executable.is_absolute() && executable.is_file(),
            "github_credential_helper_missing"
        );
        ensure!(valid_repository(repository), "github_repository_invalid");
        let directory = std::env::temp_dir().join(format!("zuse-git-{}", uuid::Uuid::new_v4()));
        std::fs::DirBuilder::new().mode(0o700).create(&directory)?;
        let socket = directory.join("git.sock");
        let listener = UnixListener::bind(&socket)?;
        std::fs::set_permissions(&socket, std::fs::Permissions::from_mode(0o600))?;
        let broker = Arc::new(Broker {
            recipient,
            authority,
            bootstrap,
            repository: repository.into(),
            cached: Mutex::new(None),
            forks: Mutex::new(HashMap::new()),
            #[cfg(feature = "engine")]
            secret_filter: std::sync::OnceLock::new(),
        });
        let source = broker.clone();
        let task = tokio::spawn(async move {
            let slots = Arc::new(tokio::sync::Semaphore::new(4));
            let mut requests = tokio::task::JoinSet::new();
            loop {
                let Ok(permit) = slots.clone().acquire_owned().await else {
                    break;
                };
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let source = source.clone();
                requests.spawn(async move {
                    let _permit = permit;
                    let _ = tokio::time::timeout(std::time::Duration::from_secs(30), async {
                        let length = stream.read_u32().await? as usize;
                        ensure!(length <= 8192, "github_credential_request_too_large");
                        let mut bytes = Zeroizing::new(vec![0; length]);
                        stream.read_exact(&mut bytes).await?;
                        let value: Value = serde_json::from_slice(&bytes)?;
                        let input = value["input"]
                            .as_str()
                            .ok_or_else(|| anyhow::anyhow!("github_credential_request_invalid"))?;
                        let operation = value["operation"].as_str().unwrap_or("");
                        let response = source.respond(input.as_bytes(), operation).await?;
                        stream.write_u32(response.len() as u32).await?;
                        stream.write_all(&response).await?;
                        stream.shutdown().await?;
                        Ok::<(), anyhow::Error>(())
                    })
                    .await;
                });
                while requests.try_join_next().is_some() {}
            }
        });
        let helper = format!(
            "!{} github-credential --socket {}",
            shell_quote(executable),
            shell_quote(&socket)
        );
        Ok(Self {
            broker,
            socket,
            directory,
            helper,
            task,
        })
    }
    pub fn helper_command(&self) -> &str {
        &self.helper
    }
    pub async fn verify(&self) -> Result<()> {
        self.broker.credential().await.map(|_| ())
    }
    pub async fn configure_checkout(&self, checkout: &Path) -> Result<()> {
        let credential = self.broker.credential().await?;
        for args in [
            vec![
                "config",
                "--local",
                "--replace-all",
                "credential.helper",
                "",
            ],
            vec![
                "config",
                "--local",
                "--add",
                "credential.helper",
                self.helper.as_str(),
            ],
            vec!["config", "--local", "credential.useHttpPath", "true"],
            vec!["config", "--local", "user.name", credential.login.as_str()],
            vec!["config", "--local", "user.email", credential.email.as_str()],
        ] {
            let status = std::process::Command::new("git")
                .arg("-C")
                .arg(checkout)
                .args(args)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()?;
            ensure!(status.success(), "github_credential_configuration_failed");
        }
        Ok(())
    }
}
fn shell_quote(path: &Path) -> String {
    format!("'{}'", path.to_string_lossy().replace('\'', "'\\''"))
}
fn valid_repository(repository: &str) -> bool {
    let parts: Vec<_> = repository.split('/').collect();
    parts.len() == 2
        && parts.iter().all(|s| {
            !s.is_empty()
                && *s != "."
                && *s != ".."
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        })
}
fn parse_input(input: &[u8]) -> Result<std::collections::BTreeMap<String, String>> {
    ensure!(input.len() <= 8192, "github_credential_request_too_large");
    let text = std::str::from_utf8(input)?;
    let mut fields = std::collections::BTreeMap::new();
    for line in text.lines() {
        if line.is_empty() {
            break;
        }
        let (key, value) = line
            .split_once('=')
            .ok_or_else(|| anyhow::anyhow!("github_credential_request_invalid"))?;
        ensure!(
            !value.contains(['\0', '\r']),
            "github_credential_request_invalid"
        );
        if matches!(key, "protocol" | "host" | "path" | "username") {
            ensure!(
                !fields.contains_key(key),
                "github_credential_request_invalid"
            );
            fields.insert(key.to_owned(), value.to_owned());
        }
    }
    Ok(fields)
}
pub fn repository_from_url(value: &str) -> Result<String> {
    let url = reqwest::Url::parse(value)?;
    ensure!(
        url.scheme() == "https"
            && url.host_str() == Some("github.com")
            && url.username().is_empty()
            && url.password().is_none()
            && url.port().is_none()
            && url.query().is_none()
            && url.fragment().is_none(),
        "github_repository_invalid"
    );
    let path = url.path().trim_start_matches('/');
    let repository = path.strip_suffix(".git").unwrap_or(path);
    ensure!(valid_repository(repository), "github_repository_invalid");
    Ok(repository.to_owned())
}
pub fn run_helper_cli(socket: &Path, operation: &str) -> Result<()> {
    use std::io::{Read, Write};
    let mut input = Zeroizing::new(Vec::new());
    std::io::stdin().take(8193).read_to_end(&mut input)?;
    let result = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(helper(socket, operation, &input))
        .map_err(|_| anyhow::anyhow!("github_credential_unavailable"))?;
    let (result, message) = fork::split_message(&result);
    if let Some(message) = message {
        eprintln!("{message}");
    }
    std::io::stdout().lock().write_all(&result)?;
    Ok(())
}
pub async fn helper(socket: &Path, operation: &str, input: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
    ensure!(
        matches!(operation, "get" | "store" | "erase"),
        "github_credential_operation_invalid"
    );
    parse_input(input)?;
    tokio::time::timeout(std::time::Duration::from_secs(35), async {
        let request = Zeroizing::new(serde_json::to_vec(
            &json!({"operation":operation,"input":std::str::from_utf8(input)?}),
        )?);
        ensure!(request.len() <= 8192, "github_credential_request_too_large");
        let mut stream = UnixStream::connect(socket).await?;
        stream.write_u32(request.len() as u32).await?;
        stream.write_all(&request).await?;
        stream.shutdown().await?;
        let length = stream.read_u32().await? as usize;
        ensure!(length <= 65536, "github_credential_response_invalid");
        let mut response = Zeroizing::new(vec![0; length]);
        stream.read_exact(&mut response).await?;
        Ok(response)
    })
    .await
    .map_err(|_| anyhow::anyhow!("github_credential_timeout"))?
}

#[cfg(test)]
mod tests {
    use super::*;
    use rsa::{RsaPublicKey, traits::PublicKeyParts};
    fn seal(key: &RsaPrivateKey, value: &Value) -> String {
        use aes_gcm::{
            Aes256Gcm, KeyInit, Nonce,
            aead::{Aead, Payload},
        };
        let header =
            B64.encode(serde_json::to_vec(&json!({"alg":"RSA-OAEP-256","enc":"A256GCM"})).unwrap());
        let cek = [52u8; 32];
        let nonce = [53u8; 12];
        let wrapped = RsaPublicKey::from(key)
            .encrypt(&mut rand::thread_rng(), Oaep::new::<Sha256>(), &cek)
            .unwrap();
        let sealed = Aes256Gcm::new_from_slice(&cek)
            .unwrap()
            .encrypt(
                Nonce::from_slice(&nonce),
                Payload {
                    msg: &serde_json::to_vec(value).unwrap(),
                    aad: header.as_bytes(),
                },
            )
            .unwrap();
        format!(
            "{}.{}.{}.{}.{}",
            header,
            B64.encode(wrapped),
            B64.encode(nonce),
            B64.encode(&sealed[..sealed.len() - 16]),
            B64.encode(&sealed[sealed.len() - 16..])
        )
    }
    fn bootstrap() -> CloudRuntimeBootstrap {
        serde_json::from_value(json!({"workspaceId":"task","zuseAccountId":"organization:team","actorId":"actor","chatId":"chat","initialSessionId":"session","runtimeCredential":"runtime-secret","runtimeGeneration":4,"gatewayEpoch":4,"runtimeCredentialExpiresAt":now_ms()+3600000,"gatewayUrl":"wss://api.example.test/v1/cloud/workspaces/task/gateway","gatewayProtocol":"zuse-cloud-gateway-v3","sealedTranscriptKey":"unused"})).unwrap()
    }
    fn recipient() -> GitRecipient {
        let key = RsaPrivateKey::new(&mut rand::thread_rng(), 2048).unwrap();
        let public = json!({"kty":"RSA","n":B64.encode(key.n().to_bytes_be()),"e":B64.encode(key.e().to_bytes_be())});
        GitRecipient::new(&bootstrap(), key, public.to_string()).unwrap()
    }
    fn payload(recipient: &GitRecipient) -> Value {
        json!({"protocolVersion":1,"requestId":"request","workspaceId":"task","ownerId":"organization:team","actorId":"actor","repository":"team/project","runtimeGeneration":4,"credentialKeyThumbprint":recipient.thumb,"expiresAtMs":now_ms()+600000,"token":"scoped-token","login":"actor","email":"42+actor@users.noreply.github.com"})
    }
    #[test]
    fn git_grants_bind_recipient_actor_generation_repository_and_expiry() {
        let recipient = recipient();
        let valid = payload(&recipient);
        let response = |value: &Value| json!({"protocolVersion":1,"requestId":"request","runtimeGeneration":4,"expiresAtMs":value["expiresAtMs"],"sealedGrant":seal(&recipient.key,value)});
        let credential = recipient
            .open(&response(&valid), "request", "team/project", None)
            .unwrap();
        assert_eq!(credential.token.as_str(), "scoped-token");
        for (field, value) in [
            ("actorId", json!("installing-admin")),
            ("ownerId", json!("foreign-account")),
            ("repository", json!("team/other")),
            ("runtimeGeneration", json!(3)),
            ("credentialKeyThumbprint", json!("foreign-key")),
            ("expiresAtMs", json!(now_ms() - 1)),
        ] {
            let mut altered = valid.clone();
            altered[field] = value;
            assert!(
                recipient
                    .open(&response(&altered), "request", "team/project", None)
                    .is_err()
            );
        }
        let mut tampered = response(&valid);
        let mut encoded = tampered["sealedGrant"].as_str().unwrap().to_owned();
        encoded.push('a');
        tampered["sealedGrant"] = json!(encoded);
        assert!(
            recipient
                .open(&tampered, "request", "team/project", None)
                .is_err()
        );
        // A fork grant is bound to the fork it was asked for, and a task grant
        // never carries a fork.
        let mut fork = valid.clone();
        fork["forkRepository"] = json!("contributor/project");
        let opened =
            |fork_name| recipient.open(&response(&fork), "request", "team/project", fork_name);
        assert!(opened(Some("contributor/project")).is_ok());
        assert!(opened(Some("other/project")).is_err());
        assert!(opened(None).is_err());
        assert!(
            recipient
                .open(
                    &response(&valid),
                    "request",
                    "team/project",
                    Some("contributor/project")
                )
                .is_err()
        );
    }
    #[test]
    fn git_helper_rejects_ambiguous_scope_and_never_retains_incoming_password() {
        let fields=parse_input(b"protocol=https\nhost=github.com\npath=team/project.git\npassword=NEVER-PERSIST\nwwwauth[]=first\nwwwauth[]=second\n\n").unwrap();
        assert_eq!(fields.len(), 3);
        assert!(!fields.contains_key("password"));
        assert!(parse_input(b"protocol=https\nhost=github.com\nhost=evil.example\n\n").is_err());
        assert!(parse_input(&vec![b'a'; 8193]).is_err());
        for repository in [
            "../project",
            "team/../project",
            "team/",
            "/project",
            "team/project?token=bad",
        ] {
            assert!(!valid_repository(repository));
        }
        assert!(valid_repository("team/project"));
    }
    #[tokio::test]
    async fn credential_helper_socket_only_delivers_the_pinned_repository_and_does_not_store() {
        let recipient_key = recipient();
        // Stamped as it is cached: a cached grant only counts as fresh for ten
        // seconds, and generating the RSA keys below can take that long on a
        // busy CI runner, which would send the broker to the network.
        let credential = || {
            Arc::new(Credential {
                token: Zeroizing::new("scoped-token".into()),
                expiry: now_ms() + 600000,
                hide_until: None,
                admitted_at: now_ms(),
                login: "actor".into(),
                email: "42+actor@users.noreply.github.com".into(),
            })
        };
        let (_, updates) = watch::channel(bootstrap());
        let auth = GithubAuth::start(
            recipient(),
            Authority::new("https://api.example.test/").unwrap(),
            updates.clone(),
            "team/project",
            &std::env::current_exe().unwrap(),
        )
        .unwrap();
        *auth.broker.cached.lock().await = Some(credential());
        let input = b"protocol=https\nhost=github.com\npath=team/project.git\n\n";
        let over_socket = helper(&auth.socket, "get", input).await.unwrap();
        assert_eq!(
            over_socket.as_slice(),
            b"username=actor\npassword=scoped-token\n\n"
        );
        let checkout = tempfile::tempdir().unwrap();
        assert!(
            std::process::Command::new("git")
                .arg("init")
                .arg(checkout.path())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
                .unwrap()
                .success()
        );
        auth.configure_checkout(checkout.path()).await.unwrap();
        let config = std::fs::read_to_string(checkout.path().join(".git/config")).unwrap();
        assert!(!config.contains("scoped-token"));
        assert!(config.contains("github-credential"));
        let broker = Broker {
            recipient: recipient_key,
            // Nothing listens here: a fork grant fails closed, fast.
            authority: Authority::new("http://127.0.0.1:9/").unwrap(),
            bootstrap: updates,
            repository: "team/project".into(),
            cached: Mutex::new(Some(credential())),
            forks: Mutex::new(HashMap::new()),
            #[cfg(feature = "engine")]
            secret_filter: std::sync::OnceLock::new(),
        };
        let response = broker
            .respond(
                b"protocol=https\nhost=github.com\npath=team/project.git\n\n",
                "get",
            )
            .await
            .unwrap();
        assert_eq!(
            response.as_slice(),
            b"username=actor\npassword=scoped-token\n\n"
        );
        for input in [
            b"protocol=https\nhost=evil.example\npath=team/project.git\n\n".as_slice(),
            b"protocol=http\nhost=github.com\npath=team/project.git\n\n",
            b"protocol=https\nhost=github.com\npath=team/../project.git\n\n",
            b"protocol=https\nhost=github.com\n\n",
        ] {
            assert!(broker.respond(input, "get").await.is_err());
        }
        // Another repository is treated as a possible fork; one the server
        // cannot be asked about gets a refusal that stops git, never a token.
        let refused = broker
            .respond(
                b"protocol=https\nhost=github.com\npath=team/other.git\n\n",
                "get",
            )
            .await
            .unwrap();
        let text = std::str::from_utf8(&refused).unwrap();
        assert!(text.starts_with("quit=1\n"));
        assert!(!text.contains("scoped-token"));
        broker.respond(b"protocol=https\nhost=github.com\npath=team/project.git\npassword=DO-NOT-STORE\n\n","store").await.unwrap();
        broker
            .respond(
                b"protocol=https\nhost=github.com\npath=team/project.git\n\n",
                "erase",
            )
            .await
            .unwrap();
        assert!(broker.cached.lock().await.is_none());
    }

    /// A server that answers the task's own grants with `answer`: "grant"
    /// seals a token valid at GitHub for eight hours, anything else is the
    /// error code the real server would send.
    async fn task_authority(
        key: RsaPrivateKey,
        thumb: String,
        answer: Arc<std::sync::Mutex<&'static str>>,
    ) -> Authority {
        use axum::{Json, Router, http::StatusCode, routing::post};
        let app = Router::new().route(
            "/v1/cloud/workspaces/task/runtime/github/grant",
            post(move |Json(body): Json<Value>| {
                let key = key.clone();
                let thumb = thumb.clone();
                let answer = *answer.lock().unwrap();
                async move {
                    let status = match answer {
                        "grant" => StatusCode::OK,
                        "github_repository_access_denied" => StatusCode::FORBIDDEN,
                        "cloud_github_unavailable" => StatusCode::SERVICE_UNAVAILABLE,
                        _ => StatusCode::CONFLICT,
                    };
                    if status != StatusCode::OK {
                        return (status, Json(json!({ "error": answer })));
                    }
                    let expiry = now_ms() + 600_000;
                    let provider = now_ms() + 8 * 3_600_000;
                    let token = format!("ghu_{}", uuid::Uuid::new_v4().simple());
                    let grant = json!({"protocolVersion":1,"requestId":body["requestId"],"workspaceId":"task","ownerId":"organization:team","actorId":"actor","repository":"team/project","runtimeGeneration":4,"credentialKeyThumbprint":thumb,"expiresAtMs":expiry,"authorityExpiresAtMs":expiry,"providerExpiresAtMs":provider,"token":token,"login":"actor","email":"42+actor@users.noreply.github.com"});
                    (StatusCode::OK, Json(json!({"protocolVersion":1,"requestId":body["requestId"],"runtimeGeneration":4,"expiresAtMs":expiry,"authorityExpiresAtMs":expiry,"providerExpiresAtMs":provider,"sealedGrant":seal(&key, &grant)})))
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        Authority::new(&format!("http://{address}/")).unwrap()
    }

    /// A long-lived computer once stopped pushing: every grant succeeded at
    /// the server, then the broker discarded it and dropped the helper's
    /// connection, so git and gh said only "github_credential_unavailable".
    /// Each refusal now stops git with the reason and what to do, and a
    /// granted token is hidden only until GitHub stops accepting it.
    #[tokio::test]
    async fn a_refused_task_grant_tells_git_why_instead_of_dropping_the_helper() {
        let key = RsaPrivateKey::new(&mut rand::thread_rng(), 2048).unwrap();
        let public = json!({"kty":"RSA","n":B64.encode(key.n().to_bytes_be()),"e":B64.encode(key.e().to_bytes_be())});
        let recipient = GitRecipient::new(&bootstrap(), key.clone(), public.to_string()).unwrap();
        let answer = Arc::new(std::sync::Mutex::new("grant"));
        let authority = task_authority(key, recipient.thumb.clone(), answer.clone()).await;
        let (_, updates) = watch::channel(bootstrap());
        let broker = Broker {
            recipient,
            authority,
            bootstrap: updates,
            repository: "team/project".into(),
            cached: Mutex::new(None),
            forks: Mutex::new(HashMap::new()),
            #[cfg(feature = "engine")]
            secret_filter: std::sync::OnceLock::new(),
        };
        let ask = b"protocol=https\nhost=github.com\npath=team/project.git\n\n";
        for (code, says) in [
            (
                "github_reconnect_required",
                "reconnect GitHub in Zuse settings",
            ),
            (
                "github_account_changed",
                "reconnect GitHub in Zuse settings",
            ),
            ("github_repository_access_denied", "repository access"),
            ("workspace_runtime_fenced", "Try again in a moment"),
            ("cloud_github_unavailable", "(cloud_github_unavailable)"),
        ] {
            *answer.lock().unwrap() = code;
            let refused = broker.respond(ask, "get").await.unwrap();
            let (git, message) = fork::split_message(&refused);
            assert_eq!(git.as_slice(), b"quit=1\n\n", "{code}");
            let message = message.unwrap();
            assert!(message.contains(says), "{code}: {message}");
            assert!(message.contains("not the GitHub plugin"), "{code}");
            assert!(!message.contains("ghu_"));
        }
        assert!(broker.cached.lock().await.is_none());

        *answer.lock().unwrap() = "grant";
        let credential = broker.grant(None).await.unwrap();
        // Hidden until GitHub's own expiry, not the shorter local lease.
        let hide_until = credential.hide_until.unwrap();
        assert!(hide_until > credential.expiry + 3_600_000);
        #[cfg(feature = "engine")]
        {
            use zuse_providers::credentials::redaction::{MAX_SECRETS, Secrets};
            let filter = Arc::new(Secrets::default());
            let _ = broker.secret_filter.set(filter.clone());
            let granted = broker.grant(None).await.unwrap();
            assert!(!filter.mask(&granted.token).contains("ghu_"));
            // A filter with no room left (values kept for the runtime's
            // lifetime) refuses the token; git is told to restart, not left
            // guessing.
            for index in 0..MAX_SECRETS {
                let _ = filter.record(&format!("lifetime-secret-{index}"));
            }
            *broker.cached.lock().await = None;
            let refused = broker.respond(ask, "get").await.unwrap();
            let (git, message) = fork::split_message(&refused);
            assert_eq!(git.as_slice(), b"quit=1\n\n");
            assert!(message.unwrap().contains("restart the computer"));
        }
    }

    /// A server that answers fork grants the way the real one does.
    async fn fork_authority(
        key: RsaPrivateKey,
        thumb: String,
    ) -> (Authority, Arc<std::sync::atomic::AtomicUsize>) {
        use axum::{Json, Router, http::StatusCode, routing::post};
        let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counted = calls.clone();
        let app = Router::new().route(
            "/v1/cloud/workspaces/task/runtime/github/grant",
            post(move |Json(body): Json<Value>| {
                let key = key.clone();
                let thumb = thumb.clone();
                let calls = counted.clone();
                async move {
                    calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    let fork = body["forkRepository"].as_str().unwrap_or("").to_owned();
                    let refuse = |code: &str| {
                        (StatusCode::CONFLICT, Json(json!({"error": code})))
                    };
                    let named = match fork.as_str() {
                        "contributor/project" => fork.clone(),
                        // A server that answers for a different fork.
                        "liar/project" => "contributor/project".to_owned(),
                        "locked/project" => return refuse("github_fork_edits_not_allowed"),
                        "stranger/project" => return refuse("github_fork_pull_request_missing"),
                        "revoked/project" => return refuse("github_fork_reconnect_required"),
                        _ => return refuse("workspace_runtime_fenced"),
                    };
                    let expiry = now_ms() + 600000;
                    let grant = json!({"protocolVersion":1,"requestId":body["requestId"],"workspaceId":"task","ownerId":"organization:team","actorId":"actor","repository":"team/project","forkRepository":named,"runtimeGeneration":4,"credentialKeyThumbprint":thumb,"expiresAtMs":expiry,"token":"user-token","login":"actor","email":"42+actor@users.noreply.github.com"});
                    (StatusCode::OK, Json(json!({"protocolVersion":1,"requestId":body["requestId"],"runtimeGeneration":4,"expiresAtMs":expiry,"sealedGrant":seal(&key, &grant)})))
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        (
            Authority::new(&format!("http://{address}/")).unwrap(),
            calls,
        )
    }

    #[tokio::test]
    async fn a_fork_push_gets_the_user_token_only_when_the_server_allows_that_fork() {
        let key = RsaPrivateKey::new(&mut rand::thread_rng(), 2048).unwrap();
        let public = json!({"kty":"RSA","n":B64.encode(key.n().to_bytes_be()),"e":B64.encode(key.e().to_bytes_be())});
        let recipient = GitRecipient::new(&bootstrap(), key.clone(), public.to_string()).unwrap();
        let (authority, calls) = fork_authority(key, recipient.thumb.clone()).await;
        let (_, updates) = watch::channel(bootstrap());
        let broker = Broker {
            recipient,
            authority,
            bootstrap: updates,
            repository: "team/project".into(),
            cached: Mutex::new(Some(Arc::new(Credential {
                token: Zeroizing::new("scoped-token".into()),
                expiry: now_ms() + 600000,
                hide_until: None,
                admitted_at: now_ms(),
                login: "actor".into(),
                email: "42+actor@users.noreply.github.com".into(),
            }))),
            forks: Mutex::new(HashMap::new()),
            #[cfg(feature = "engine")]
            secret_filter: std::sync::OnceLock::new(),
        };
        let ask = |fork: &str| {
            format!("protocol=https\nhost=github.com\npath={fork}.git\n\n").into_bytes()
        };
        // The fork gets the user's token, never the token narrowed to the
        // task's repository, which GitHub refuses for a fork.
        assert_eq!(
            broker
                .respond(&ask("contributor/project"), "get")
                .await
                .unwrap()
                .as_slice(),
            b"username=actor\npassword=user-token\n\n"
        );
        // One push makes several helper calls; a fresh grant is reused, and
        // GitHub names are not case-sensitive.
        let before = calls.load(std::sync::atomic::Ordering::SeqCst);
        assert_eq!(
            broker
                .respond(&ask("Contributor/Project"), "get")
                .await
                .unwrap()
                .as_slice(),
            b"username=actor\npassword=user-token\n\n"
        );
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), before);
        // The task's repository still gets the narrowed token.
        assert_eq!(
            broker
                .respond(&ask("team/project"), "get")
                .await
                .unwrap()
                .as_slice(),
            b"username=actor\npassword=scoped-token\n\n"
        );
        for (fork, says) in [
            ("locked/project", "hasn't allowed edits by maintainers"),
            (
                "stranger/project",
                "no open pull request on team/project comes from stranger/project",
            ),
            ("revoked/project", "reconnect GitHub"),
            ("liar/project", "could not check the open pull requests"),
        ] {
            let refused = broker.respond(&ask(fork), "get").await.unwrap();
            let (git, message) = fork::split_message(&refused);
            assert_eq!(git.as_slice(), b"quit=1\n\n", "{fork}");
            let message = message.unwrap();
            assert!(message.contains(says), "{fork}: {message}");
            assert!(!message.contains("token"));
        }
        broker.respond(&ask("team/project"), "erase").await.unwrap();
        assert!(broker.forks.lock().await.is_empty());
    }
}
