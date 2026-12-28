//! Task-local GitHub credential broker. Only short-lived repository-scoped tokens
//! leave the authority. Tokens live in memory, never Git URLs/config/argv or disks.
mod cli;
mod fork;
mod open_pull_request;
#[cfg(feature = "local-acceptance")]
pub use cli::validate_runtime_api;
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
        let commit_author_mode = value
            .get("commitAuthorMode")
            .and_then(|v| serde_json::from_value(v.clone()).ok())
            .unwrap_or(zuse_protocol::pull_request_settings::CommitAuthorMode::You);
        let user_login = value
            .get("userLogin")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty() && !s.chars().any(char::is_control))
            .map(str::to_owned)
            .unwrap_or_else(|| login.clone());
        let user_email = value
            .get("userEmail")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty() && s.len() <= 256 && !s.chars().any(char::is_control))
            .map(str::to_owned)
            .unwrap_or_else(|| email.clone());
        let bot_name = value
            .get("botName")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty() && s.len() <= 100 && !s.chars().any(char::is_control))
            .map(str::to_owned)
            .unwrap_or_else(|| "Zuse".into());
        let bot_email = value
            .get("botEmail")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty() && s.len() <= 256 && !s.chars().any(char::is_control))
            .map(str::to_owned);
        Ok(Credential {
            token,
            expiry,
            hide_until,
            admitted_at: now_ms(),
            login,
            email,
            commit_author_mode,
            user_login,
            user_email,
            bot_name,
            bot_email,
            git_defaults: zuse_protocol::pull_request_settings::GitDefaults {
                branch_prefix: value["branchPrefix"]
                    .as_str()
                    .unwrap_or(zuse_protocol::pull_request_settings::DEFAULT_BRANCH_PREFIX)
                    .to_owned(),
                open_as: serde_json::from_value(value["openAs"].clone()).unwrap_or_default(),
                ..Default::default()
            },
            open_in_zuse: value["openInZuseButton"] == true,
            settings_known: value["openAs"].is_string(),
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
    commit_author_mode: zuse_protocol::pull_request_settings::CommitAuthorMode,
    user_login: String,
    user_email: String,
    bot_name: String,
    bot_email: Option<String>,
    git_defaults: zuse_protocol::pull_request_settings::GitDefaults,
    /// Pull requests opened here link back to the chat.
    open_in_zuse: bool,
    /// The grant carried the settings; without them the fields are defaults.
    settings_known: bool,
}
struct Broker {
    recipient: GitRecipient,
    authority: Authority,
    bootstrap: watch::Receiver<CloudRuntimeBootstrap>,
    repository: String,
    cached: Mutex<Option<Arc<Credential>>>,
    /// Repository-scoped GitHub App installation token for Zuse-authored
    /// operations (comments, PR edits, and App-authored commits/PRs).
    cached_app: Mutex<Option<Arc<Credential>>>,
    /// The user's token for each fork the server last allowed, by fork.
    forks: Mutex<HashMap<String, Arc<Credential>>>,
    #[cfg(feature = "engine")]
    secret_filter: std::sync::OnceLock<Arc<zuse_providers::credentials::redaction::Secrets>>,
}
/// A token is never handed out within this long of its expiry.
const EXPIRY_MARGIN_MS: i64 = 60_000;
/// How long the task repository's grant is reused. GitHub keeps honoring a
/// handed-out token until it expires (about an hour) whatever the server
/// decides later, so reusing it for a few minutes revokes nothing sooner;
/// it only stops a reconnecting desktop's git traffic from asking the
/// server for a new grant every ~15 s (2026-12-10).
const REPOSITORY_REUSE_MS: i64 = 5 * 60_000;
/// A fork's grant is reused only briefly, so the server rechecks its pull
/// request (still open, still allowing maintainer edits) on the next push.
const FORK_REUSE_MS: i64 = 10_000;
fn fresh(credential: &Credential, reuse_ms: i64, now: i64) -> bool {
    credential.expiry > now + EXPIRY_MARGIN_MS && credential.admitted_at > now - reuse_ms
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
        if let Some(known) = cache
            .as_ref()
            .filter(|c| fresh(c, REPOSITORY_REUSE_MS, now_ms()))
        {
            return Ok(known.clone());
        }
        let credential = self.grant(None, false).await?;
        *cache = Some(credential.clone());
        Ok(credential)
    }
    /// A new grant, for the user's settings as they are now. Git and `gh` wait
    /// for it instead of running on the old ones.
    async fn refreshed(&self) -> Result<Arc<Credential>> {
        let mut cache = self.cached.lock().await;
        let credential = self.grant(None, false).await?;
        *cache = Some(credential.clone());
        Ok(credential)
    }
    async fn app_credential(&self) -> Result<Arc<Credential>> {
        let mut cache = self.cached_app.lock().await;
        if let Some(known) = cache
            .as_ref()
            .filter(|c| fresh(c, REPOSITORY_REUSE_MS, now_ms()))
        {
            return Ok(known.clone());
        }
        let credential = self.grant(None, true).await?;
        *cache = Some(credential.clone());
        Ok(credential)
    }
    /// The server hands out a token for a fork only while an open pull request
    /// on the task's repository comes from it and allows maintainer edits.
    /// The cache is not held during the grant, so a slow grant for one fork
    /// never delays another past the helper's deadline.
    async fn fork_credential(&self, fork: &str) -> Result<Arc<Credential>> {
        let key = fork.to_ascii_lowercase();
        if self.recipient.owner.starts_with("organization:") {
            return self.grant(Some(&key), false).await;
        }
        {
            let mut forks = self.forks.lock().await;
            let now = now_ms();
            forks.retain(|_, credential| fresh(credential, FORK_REUSE_MS, now));
            if let Some(known) = forks.get(&key) {
                return Ok(known.clone());
            }
        }
        let credential = self.grant(Some(fork), false).await?;
        self.forks.lock().await.insert(key, credential.clone());
        Ok(credential)
    }
    async fn grant(&self, fork: Option<&str>, app_identity: bool) -> Result<Arc<Credential>> {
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
        } else if app_identity {
            body["identity"] = json!("app");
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
    /// How `gh pr create` opens a pull request, for the launcher.
    fn pull_request_fields(&self, credential: &Credential, app_refusal: Option<&str>) -> String {
        let mut out = String::new();
        // Without the setting the launcher keeps the agent's own choice.
        if credential.settings_known {
            use zuse_protocol::pull_request_settings::PullRequestOpenAs;
            out.push_str(open_pull_request::OPEN_AS_KEY);
            out.push_str(match credential.git_defaults.open_as {
                PullRequestOpenAs::Draft => open_pull_request::DRAFT,
                PullRequestOpenAs::Ready => open_pull_request::READY,
            });
            out.push('\n');
        }
        if let Some(url) = self.chat_url(credential) {
            out.push_str(open_pull_request::CHAT_URL_KEY);
            out.push_str(&url);
            out.push('\n');
        }
        if let Some(code) = app_refusal {
            out.push_str(open_pull_request::APP_REFUSAL_KEY);
            out.push_str(code);
            out.push('\n');
        }
        out
    }
    fn chat_url(&self, credential: &Credential) -> Option<String> {
        credential
            .open_in_zuse
            .then(|| {
                zuse_protocol::pull_request_settings::open_in_zuse_url(&self.recipient.workspace)
            })
            .flatten()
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
        let requested_identity = fields
            .get("zuse_identity")
            .map(String::as_str)
            .unwrap_or("commit");
        match operation {
            "get" => {
                let mut app_refusal = None;
                // The user's grant is renewed as each turn starts; the App's
                // may carry older settings.
                let mut settings = None;
                let credential = match fork {
                    // Never just drop the connection: git would only print
                    // "github_credential_unavailable" and the agent would guess
                    // (it once offered to connect the GitHub plugin instead).
                    None => {
                        let user = self.credential().await;
                        settings = user.as_ref().ok().cloned();
                        let wants_app = match (requested_identity, &user) {
                            ("app", _) => true,
                            ("user", _) | (_, Err(_)) => false,
                            (_, Ok(user)) => user.commit_author_mode.authors_as_app(),
                        };
                        let resolved = if wants_app {
                            match self.app_credential().await {
                                Ok(app) => Ok(app),
                                Err(error) => {
                                    // The work still goes through, as the user;
                                    // never silently, or it looks like the
                                    // Commit author setting does nothing.
                                    let code = grant_failure_code(&error);
                                    tracing::warn!(
                                        repository = %self.repository,
                                        code,
                                        "Zuse's GitHub App has no token here; using the user's"
                                    );
                                    app_refusal = Some(code);
                                    user
                                }
                            }
                        } else {
                            user
                        };
                        match resolved {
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
                        }
                    }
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
                // Only the managed gh asks for an identity; git gets its own
                // two fields and nothing else.
                let extra = if fields.contains_key("zuse_identity") {
                    self.pull_request_fields(settings.as_ref().unwrap_or(&credential), app_refusal)
                } else {
                    String::new()
                };
                Ok(Zeroizing::new(
                    format!(
                        "username={}\npassword={}\n{extra}\n",
                        credential.login,
                        credential.token.as_str()
                    )
                    .into_bytes(),
                ))
            }
            "erase" => {
                *self.cached.lock().await = None;
                *self.cached_app.lock().await = None;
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
        if let Ok(cache) = self.broker.cached_app.try_lock() {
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
            cached_app: Mutex::new(None),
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
    /// The checkout's identity and Git settings, to apply now and again as the
    /// user changes them.
    pub fn checkout_settings(&self, checkout: &Path) -> CheckoutSettings {
        CheckoutSettings {
            broker: self.broker.clone(),
            helper: self.helper.clone(),
            checkout: checkout.to_owned(),
            applied: Arc::default(),
        }
    }
}
/// See [`GithubAuth::checkout_settings`]. Clones share what was applied.
#[derive(Clone)]
pub struct CheckoutSettings {
    broker: Arc<Broker>,
    helper: String,
    checkout: PathBuf,
    applied: Arc<Mutex<Option<CommitIdentity>>>,
}
/// Whose name the checkout's commits carry.
#[derive(Clone, PartialEq, Eq)]
struct CommitIdentity {
    name: String,
    email: String,
    trailer: Option<String>,
}
/// What the engine follows besides the checkout's own git config.
pub struct EngineSettings {
    pub git_defaults: zuse_protocol::pull_request_settings::GitDefaults,
    pub chat_url: Option<String>,
}
impl CheckoutSettings {
    /// Read the user's settings and apply them.
    pub async fn apply(&self) -> Result<EngineSettings> {
        let credential = self.broker.refreshed().await?;
        let identity = commit_identity(&credential);
        let mut applied = self.applied.lock().await;
        // The grant came without them: the last ones stay.
        ensure!(
            credential.settings_known || applied.is_none(),
            "git_settings_unavailable"
        );
        if applied.as_ref() != Some(&identity) {
            let (helper, checkout, next) =
                (self.helper.clone(), self.checkout.clone(), identity.clone());
            tokio::task::spawn_blocking(move || configure_identity(&checkout, &helper, &next))
                .await??;
            *applied = Some(identity);
        }
        Ok(EngineSettings {
            git_defaults: credential.git_defaults.clone(),
            chat_url: self.broker.chat_url(&credential),
        })
    }
}
/// Apply the settings again as each turn starts, so a computer that has been up
/// for days follows a change without a restart.
#[cfg(feature = "engine")]
pub async fn follow_settings(
    settings: CheckoutSettings,
    repos: zuse_engine::Repos,
    mut sessions: watch::Receiver<Vec<zuse_protocol::Session>>,
    cancel: tokio_util::sync::CancellationToken,
) {
    let mut working = std::collections::HashSet::new();
    loop {
        let now: std::collections::HashSet<String> = sessions
            .borrow_and_update()
            .iter()
            .filter(|s| s.status == zuse_protocol::SessionStatus::Working)
            .map(|s| s.chat_id.clone())
            .collect();
        let started = now.iter().any(|chat| !working.contains(chat));
        working = now;
        if started {
            // Only a fixed code: grant errors may carry URLs or bodies.
            match settings.apply().await {
                Ok(engine) => engine.set(&repos),
                Err(error) => tracing::warn!(
                    code = grant_failure_code(&error),
                    "Git settings could not be read; keeping the last ones"
                ),
            }
        }
        tokio::select! {
            _ = cancel.cancelled() => return,
            changed = sessions.changed() => if changed.is_err() { return },
        }
    }
}
#[cfg(feature = "engine")]
impl EngineSettings {
    pub fn set(self, repos: &zuse_engine::Repos) {
        repos.set_chat_url(self.chat_url);
        if let Err(error) = repos.set_git_defaults(self.git_defaults) {
            tracing::warn!(%error, "Git defaults could not be saved");
        }
    }
}
fn commit_identity(credential: &Credential) -> CommitIdentity {
    let mode = credential.commit_author_mode;
    let (author_name, author_email) = if mode.authors_as_app()
        && let Some(bot_email) = credential.bot_email.as_deref()
    {
        (credential.bot_name.as_str(), bot_email)
    } else {
        (
            credential.user_login.as_str(),
            credential.user_email.as_str(),
        )
    };
    let coauthor = if mode.includes_zuse_coauthor() {
        credential.bot_email.as_deref().map(|email| {
            zuse_protocol::pull_request_settings::format_coauthor_trailer(
                &credential.bot_name,
                email,
            )
        })
    } else if mode.includes_user_coauthor() {
        Some(
            zuse_protocol::pull_request_settings::format_coauthor_trailer(
                &credential.user_login,
                &credential.user_email,
            ),
        )
    } else {
        None
    };
    CommitIdentity {
        name: author_name.to_owned(),
        email: author_email.to_owned(),
        trailer: coauthor,
    }
}
fn configure_identity(checkout: &Path, helper: &str, identity: &CommitIdentity) -> Result<()> {
    for args in [
        vec![
            "config",
            "--local",
            "--replace-all",
            "credential.helper",
            "",
        ],
        vec!["config", "--local", "--add", "credential.helper", helper],
        vec!["config", "--local", "credential.useHttpPath", "true"],
        vec!["config", "--local", "user.name", identity.name.as_str()],
        vec!["config", "--local", "user.email", identity.email.as_str()],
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
    if let Err(error) = configure_coauthor_hook(checkout, identity.trailer.as_deref()) {
        tracing::warn!(%error, "commit co-author could not be set");
    }
    Ok(())
}

const COAUTHOR_HOOK_MARKER: &str = "# zuse-managed-coauthor-hook";

/// Install or remove a local `prepare-commit-msg` hook that appends the
/// configured `Co-authored-by:` trailer. Never overwrites a user-owned hook.
fn configure_coauthor_hook(checkout: &Path, trailer: Option<&str>) -> Result<()> {
    let output = std::process::Command::new("git")
        .arg("-C")
        .arg(checkout)
        .args(["rev-parse", "--git-path", "hooks/prepare-commit-msg"])
        .stdin(std::process::Stdio::null())
        .output()?;
    if !output.status.success() {
        return Ok(());
    }
    let rel = std::str::from_utf8(&output.stdout)?.trim();
    if rel.is_empty() {
        return Ok(());
    }
    let hook_path = if Path::new(rel).is_absolute() {
        PathBuf::from(rel)
    } else {
        checkout.join(rel)
    };
    if let Ok(existing) = std::fs::read_to_string(&hook_path)
        && !existing.contains(COAUTHOR_HOOK_MARKER)
    {
        // Respect any repository/user-managed hook.
        return Ok(());
    }
    let Some(trailer) = trailer else {
        let _ = std::fs::remove_file(&hook_path);
        return Ok(());
    };
    if let Some(parent) = hook_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let escaped = trailer.replace('\'', "'\\''");
    let script = format!(
        "#!/bin/sh\n{COAUTHOR_HOOK_MARKER}\nMSG_FILE=\"$1\"\nTRAILER='{escaped}'\nif ! grep -Fqx \"$TRAILER\" \"$MSG_FILE\" 2>/dev/null; then\n  printf '\\n%s\\n' \"$TRAILER\" >> \"$MSG_FILE\"\nfi\n"
    );
    crate::identity::atomic_write(&hook_path, script.as_bytes())?;
    std::fs::set_permissions(&hook_path, std::fs::Permissions::from_mode(0o755))?;
    Ok(())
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
        if matches!(
            key,
            "protocol" | "host" | "path" | "username" | "zuse_identity"
        ) {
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
    fn git(checkout: &Path, args: &[&str]) -> String {
        let output = std::process::Command::new("git")
            .arg("-C")
            .arg(checkout)
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{args:?}");
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    }
    #[test]
    fn a_grants_settings_decide_who_commits_and_a_later_grant_changes_it() {
        let recipient = recipient();
        let open = |mode: &str, prefix: &str, open_as: &str| {
            let mut value = payload(&recipient);
            for (key, field) in [
                ("commitAuthorMode", json!(mode)),
                ("userLogin", json!("actor")),
                ("userEmail", json!("actor@example.com")),
                ("botName", json!("Zuse Triager")),
                ("botEmail", json!("7+zuse[bot]@users.noreply.github.com")),
                ("branchPrefix", json!(prefix)),
                ("openAs", json!(open_as)),
                ("openInZuseButton", json!(true)),
            ] {
                value[key] = field;
            }
            let response = json!({"protocolVersion":1,"requestId":"request","runtimeGeneration":4,"expiresAtMs":value["expiresAtMs"],"sealedGrant":seal(&recipient.key,&value)});
            recipient
                .open(&response, "request", "team/project", None)
                .unwrap()
        };
        let checkout = tempfile::tempdir().unwrap();
        let path = checkout.path();
        git(path, &["init", "-q"]);
        let commit = |credential: &Credential| {
            configure_identity(path, "!helper", &commit_identity(credential)).unwrap();
            git(path, &["commit", "-q", "--allow-empty", "-m", "Work"]);
            git(path, &["log", "-1", "--format=%an <%ae>%n%b"])
        };
        let zuse = open("zuse-with-you-co-author", "ada", "draft");
        assert_eq!(
            commit(&zuse),
            "Zuse Triager <7+zuse[bot]@users.noreply.github.com>\nCo-authored-by: actor <actor@example.com>"
        );
        assert_eq!(zuse.git_defaults.branch("fix"), "ada/fix");
        assert_eq!(
            zuse.git_defaults.open_as,
            zuse_protocol::pull_request_settings::PullRequestOpenAs::Draft
        );
        assert!(zuse.open_in_zuse);
        assert_eq!(
            commit(&open("you", "zuse", "ready")),
            "actor <actor@example.com>"
        );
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
                commit_author_mode: zuse_protocol::pull_request_settings::CommitAuthorMode::You,
                user_login: "actor".into(),
                user_email: "42+actor@users.noreply.github.com".into(),
                bot_name: "Zuse".into(),
                bot_email: None,
                git_defaults: Default::default(),
                open_in_zuse: false,
                settings_known: false,
            }))),
            cached_app: Mutex::new(None),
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
        // Workspace fork requests reverify the current sender, including
        // repeated helper calls that spell the fork differently.
        let before = calls.load(std::sync::atomic::Ordering::SeqCst);
        assert_eq!(
            broker
                .respond(&ask("Contributor/Project"), "get")
                .await
                .unwrap()
                .as_slice(),
            b"username=actor\npassword=user-token\n\n"
        );
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), before + 1);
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
        // `gh pr create` as Zuse, where the server has no App token: it goes
        // through as the user, and the answer says so.
        let mut zuse = credential(now_ms() + 600_000, now_ms());
        zuse.commit_author_mode = zuse_protocol::pull_request_settings::CommitAuthorMode::Zuse;
        zuse.git_defaults.open_as = zuse_protocol::pull_request_settings::PullRequestOpenAs::Draft;
        zuse.settings_known = true;
        zuse.open_in_zuse = true;
        *broker.cached.lock().await = Some(Arc::new(zuse));
        let answer = broker
            .respond(
                b"protocol=https\nhost=github.com\npath=team/project.git\nzuse_identity=commit\n\n",
                "get",
            )
            .await
            .unwrap();
        assert_eq!(
            std::str::from_utf8(&answer).unwrap(),
            "username=actor\npassword=token\nzuse_open_as=draft\nzuse_chat_url=https://code.zuse.sh/app/?cloud-chat=task\nzuse_app_refusal=workspace_runtime_fenced\n\n"
        );
        // git itself is told nothing extra.
        assert_eq!(
            broker
                .respond(&ask("team/project"), "get")
                .await
                .unwrap()
                .as_slice(),
            b"username=actor\npassword=token\n\n"
        );
        broker.respond(&ask("team/project"), "erase").await.unwrap();
        assert!(broker.forks.lock().await.is_empty());
    }

    fn credential(expiry: i64, admitted_at: i64) -> Credential {
        Credential {
            token: Zeroizing::new("token".into()),
            expiry,
            hide_until: None,
            admitted_at,
            login: "actor".into(),
            email: "42+actor@users.noreply.github.com".into(),
            commit_author_mode: zuse_protocol::pull_request_settings::CommitAuthorMode::You,
            user_login: "actor".into(),
            user_email: "42+actor@users.noreply.github.com".into(),
            bot_name: "Zuse".into(),
            bot_email: None,
            git_defaults: Default::default(),
            open_in_zuse: false,
            settings_known: false,
        }
    }

    /// REGRESSION GUARD (2026-12-10): a 10 s reuse made the runtime ask the
    /// server for a new grant about every 15 s while a desktop reconnected.
    #[test]
    fn the_repository_grant_is_reused_for_minutes_but_never_near_expiry() {
        let now = 1_000_000_000;
        let hour = now + 3_600_000;
        assert!(fresh(
            &credential(hour, now - 60_000),
            REPOSITORY_REUSE_MS,
            now
        ));
        assert!(fresh(
            &credential(hour, now - 4 * 60_000),
            REPOSITORY_REUSE_MS,
            now
        ));
        assert!(!fresh(
            &credential(hour, now - 5 * 60_000),
            REPOSITORY_REUSE_MS,
            now
        ));
        // The 60 s expiry margin still wins over the reuse window.
        assert!(!fresh(
            &credential(now + 60_000, now),
            REPOSITORY_REUSE_MS,
            now
        ));
        assert!(fresh(
            &credential(now + 61_000, now),
            REPOSITORY_REUSE_MS,
            now
        ));
    }

    #[test]
    fn a_fork_grant_is_still_rechecked_within_seconds() {
        let now = 1_000_000_000;
        let hour = now + 3_600_000;
        assert!(fresh(&credential(hour, now - 5_000), FORK_REUSE_MS, now));
        assert!(!fresh(&credential(hour, now - 10_000), FORK_REUSE_MS, now));
    }
}
