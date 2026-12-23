//! Direct GitHub HTTP transport with header-driven per-resource quota tracking,
//! 10% interactive reserve, conditional ETag (`304 Not Modified`) caching,
//! concurrency limiting, and GitHub App Device Flow auth with automatic `gh` fallback.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use reqwest::header::{ACCEPT, AUTHORIZATION, ETAG, HeaderMap, IF_NONE_MATCH, LINK, RETRY_AFTER};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::sync::{Mutex, Semaphore};
use zeroize::Zeroizing;

use crate::source_control::ChangeRequestError;

const GITHUB_API_BASE: &str = "https://api.github.com";
const GITHUB_GRAPHQL_URL: &str = "https://api.github.com/graphql";
const GITHUB_API_VERSION: &str = "2022-11-28";
const USER_AGENT: &str = "zuse";
const REQUEST_TIMEOUT: Duration = Duration::from_secs(25);
/// Cap concurrent GitHub requests to avoid tripping secondary rate limits.
const MAX_CONCURRENCY: usize = 8;
/// Pause background polling once remaining drops below 10% of the bucket limit,
/// keeping the reserve available for interactive user requests.
const RESERVE_RATIO: f64 = 0.10;
const CREDENTIAL_TTL: Duration = Duration::from_secs(5 * 60);
const MISSING_CREDENTIAL_TTL: Duration = Duration::from_secs(10);
const ETAG_CACHE_CAPACITY: usize = 512;
const APP_REFRESH_MARGIN_MS: i64 = 5 * 60 * 1000;

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn fingerprint_token(host: &str, token: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(host.trim().to_ascii_lowercase().as_bytes());
    hasher.update([0]);
    hasher.update(token.as_bytes());
    crate::repos::hex(&hasher.finalize())
}

// ---------------------------------------------------------------------------
// Per-resource, header-driven quota tracker (with 10% interactive reserve)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy)]
struct QuotaWindow {
    remaining: u64,
    reset_at_ms: i64,
}

#[derive(Debug, Default)]
struct QuotaState {
    /// Keyed by `(host, resource, credential_fingerprint)`.
    low_windows: HashMap<(String, String, String), Vec<QuotaWindow>>,
    /// Secondary rate limit pause per `(host, credential_fingerprint)`.
    secondary_until_ms: HashMap<(String, String), i64>,
}

#[derive(Debug, Clone, Copy)]
pub struct RateLimitSnapshot {
    pub limit: u64,
    pub remaining: u64,
    pub reset_at_ms: i64,
}

#[derive(Debug, Clone, Default)]
pub struct GitHubQuota {
    state: Arc<Mutex<QuotaState>>,
}

impl GitHubQuota {
    pub fn new() -> Self {
        Self::default()
    }

    /// Check whether a request for `(host, resource, fingerprint)` may proceed.
    /// When `interactive` is true, the 10% reserve may be spent down to 0.
    pub async fn admit(
        &self,
        host: &str,
        resource: &str,
        fingerprint: &str,
        interactive: bool,
    ) -> Result<(), i64> {
        let now = now_ms();
        let host = host.trim().to_ascii_lowercase();
        let state = self.state.lock().await;
        if let Some(&until) = state
            .secondary_until_ms
            .get(&(host.clone(), fingerprint.to_owned()))
            && until > now
        {
            return Err(until);
        }
        let key = (host, resource.to_owned(), fingerprint.to_owned());
        if let Some(windows) = state.low_windows.get(&key) {
            let mut retry_at = now;
            for window in windows {
                if window.reset_at_ms <= now {
                    continue;
                }
                if interactive && window.remaining > 0 {
                    continue;
                }
                retry_at = retry_at.max(window.reset_at_ms);
            }
            if retry_at > now {
                return Err(retry_at);
            }
        }
        Ok(())
    }

    /// Record GitHub `x-ratelimit-*` and `retry-after` headers from any response.
    /// Returns the exhausted resource name if `remaining == 0`.
    pub async fn observe(
        &self,
        host: &str,
        fingerprint: &str,
        headers: &HeaderMap,
    ) -> Option<String> {
        let now = now_ms();
        let host_norm = host.trim().to_ascii_lowercase();
        let mut state = self.state.lock().await;

        if let Some(retry_at) = parse_retry_after_ms(headers, now) {
            let key = (host_norm.clone(), fingerprint.to_owned());
            let entry = state.secondary_until_ms.entry(key).or_insert(0);
            *entry = (*entry).max(retry_at);
        }

        let (resource, snapshot) = parse_quota_headers(headers)?;
        if snapshot.reset_at_ms <= now {
            return None;
        }
        let key = (host_norm, resource.clone(), fingerprint.to_owned());
        let threshold = ((snapshot.limit as f64) * RESERVE_RATIO).ceil() as u64;
        let low = snapshot.remaining < threshold;

        if !low && !state.low_windows.contains_key(&key) {
            return None;
        }
        let windows = state.low_windows.entry(key.clone()).or_default();
        // A delayed response with a higher remaining count must not lift a pause
        // for the same reset window; only window expiry lifts it.
        if let Some(existing) = windows
            .iter()
            .find(|w| w.reset_at_ms == snapshot.reset_at_ms)
            && (!low || existing.remaining == 0)
        {
            return (snapshot.remaining == 0).then_some(resource);
        }
        windows.retain(|w| w.reset_at_ms > now && w.reset_at_ms != snapshot.reset_at_ms);
        if low {
            windows.push(QuotaWindow {
                remaining: snapshot.remaining,
                reset_at_ms: snapshot.reset_at_ms,
            });
        }
        if windows.is_empty() {
            state.low_windows.remove(&key);
        }
        (snapshot.remaining == 0).then_some(resource)
    }

    /// Record a secondary rate limit when GitHub omits `Retry-After`.
    pub async fn record_secondary_backoff(&self, host: &str, fingerprint: &str, seconds: u64) {
        let retry_at = now_ms() + (seconds as i64) * 1000;
        let mut state = self.state.lock().await;
        let key = (host.trim().to_ascii_lowercase(), fingerprint.to_owned());
        let entry = state.secondary_until_ms.entry(key).or_insert(0);
        *entry = (*entry).max(retry_at);
    }
}

fn header_str<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers.get(name)?.to_str().ok().map(str::trim)
}

fn parse_quota_headers(headers: &HeaderMap) -> Option<(String, RateLimitSnapshot)> {
    let resource = header_str(headers, "x-ratelimit-resource")
        .filter(|s| !s.is_empty())?
        .to_owned();
    let limit = header_str(headers, "x-ratelimit-limit")?
        .parse::<u64>()
        .ok()
        .filter(|&l| l > 0)?;
    let remaining = header_str(headers, "x-ratelimit-remaining")?
        .parse::<u64>()
        .ok()?;
    let reset_secs = header_str(headers, "x-ratelimit-reset")?
        .parse::<i64>()
        .ok()?;
    Some((
        resource,
        RateLimitSnapshot {
            limit,
            remaining,
            reset_at_ms: reset_secs * 1000,
        },
    ))
}

fn parse_retry_after_ms(headers: &HeaderMap, now: i64) -> Option<i64> {
    let raw = headers.get(RETRY_AFTER)?.to_str().ok()?.trim();
    if let Ok(seconds) = raw.parse::<i64>()
        && seconds > 0
    {
        return Some(now + seconds * 1000);
    }
    if let Ok(dt) = chrono::DateTime::parse_from_rfc2822(raw) {
        let ms = dt.timestamp_millis();
        if ms > now {
            return Some(ms);
        }
    }
    None
}

// ---------------------------------------------------------------------------
// GitHub App Device Flow session (local desktop `ghu_` user-to-server token)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitHubAppSession {
    pub access_token: String,
    pub access_token_expires_at_ms: Option<i64>,
    pub refresh_token: Option<String>,
    pub refresh_token_expires_at_ms: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceFlowPrompt {
    pub device_code: String,
    pub user_code: String,
    pub verification_uri: String,
    pub expires_in: u64,
    pub interval: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingDevicePrompt {
    pub user_code: String,
    pub verification_uri: String,
    pub expires_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitHubAppStatus {
    pub enabled: bool,
    pub signed_in: bool,
    pub pending: Option<PendingDevicePrompt>,
    pub error: Option<String>,
}

#[derive(Debug, Deserialize)]
struct GitHubDeviceCodeResponse {
    device_code: Option<String>,
    user_code: Option<String>,
    verification_uri: Option<String>,
    expires_in: Option<u64>,
    interval: Option<u64>,
    error: Option<String>,
    error_description: Option<String>,
}

#[derive(Debug, Deserialize)]
struct GitHubTokenResponse {
    access_token: Option<String>,
    expires_in: Option<i64>,
    refresh_token: Option<String>,
    refresh_token_expires_in: Option<i64>,
    interval: Option<u64>,
    error: Option<String>,
    error_description: Option<String>,
}

#[derive(Default)]
struct DeviceFlowState {
    pending: Option<PendingDevicePrompt>,
    error: Option<String>,
    task: Option<tokio::task::JoinHandle<()>>,
}

#[derive(Clone)]
pub struct GitHubAppSignIn {
    client_id: Option<String>,
    session_path: Option<PathBuf>,
    http: reqwest::Client,
    refresh_lock: Arc<Semaphore>,
    flow: Arc<Mutex<DeviceFlowState>>,
}

impl GitHubAppSignIn {
    pub fn new(http: reqwest::Client, data_dir: Option<&Path>) -> Self {
        let client_id = std::env::var("ZUSE_GITHUB_APP_CLIENT_ID")
            .ok()
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty());
        let session_path = data_dir.map(|dir| dir.join("github-app-session.json"));
        Self {
            client_id,
            session_path,
            http,
            refresh_lock: Arc::new(Semaphore::new(1)),
            flow: Arc::new(Mutex::new(DeviceFlowState::default())),
        }
    }

    pub fn enabled(&self) -> bool {
        self.client_id.is_some()
    }

    pub fn has_session_path(&self) -> bool {
        self.session_path.is_some()
    }

    pub async fn status(&self) -> GitHubAppStatus {
        let signed_in = self
            .session_path
            .as_deref()
            .and_then(read_session_file)
            .is_some();
        let mut flow = self.flow.lock().await;
        if let Some(pending) = &flow.pending
            && pending.expires_at_ms <= now_ms()
        {
            flow.pending = None;
        }
        GitHubAppStatus {
            enabled: self.enabled(),
            signed_in,
            pending: flow.pending.clone(),
            error: flow.error.clone(),
        }
    }

    /// Start GitHub App OAuth Device Flow and spawn the background token poller.
    pub async fn start_sign_in(&self) -> Result<PendingDevicePrompt, String> {
        let client_id = self
            .client_id
            .clone()
            .ok_or_else(|| "ZUSE_GITHUB_APP_CLIENT_ID is not configured.".to_owned())?;
        let session_path = self
            .session_path
            .clone()
            .ok_or_else(|| "Local session storage is unavailable.".to_owned())?;

        let resp = self
            .http
            .post("https://github.com/login/device/code")
            .header(ACCEPT, "application/json")
            .form(&[("client_id", client_id.as_str())])
            .send()
            .await
            .map_err(|_| "Could not reach GitHub to start sign-in.".to_owned())?;
        let body = resp
            .json::<GitHubDeviceCodeResponse>()
            .await
            .map_err(|_| "GitHub returned an unreadable device-code response.".to_owned())?;
        if let Some(err) = body.error {
            return Err(body
                .error_description
                .unwrap_or_else(|| format!("GitHub refused device sign-in ({err}).")));
        }
        let device_code = body
            .device_code
            .ok_or_else(|| "GitHub did not return a device code.".to_owned())?;
        let user_code = body
            .user_code
            .ok_or_else(|| "GitHub did not return a user code.".to_owned())?;
        let verification_uri = body
            .verification_uri
            .unwrap_or_else(|| "https://github.com/login/device".to_owned());
        let expires_in = body.expires_in.unwrap_or(900);
        let initial_interval = body.interval.unwrap_or(5).max(5);
        let expires_at_ms = now_ms() + (expires_in as i64) * 1000;

        let prompt = PendingDevicePrompt {
            user_code,
            verification_uri,
            expires_at_ms,
        };

        let mut flow = self.flow.lock().await;
        if let Some(old) = flow.task.take() {
            old.abort();
        }
        flow.pending = Some(prompt.clone());
        flow.error = None;

        let http = self.http.clone();
        let flow_ref = self.flow.clone();
        let refresh_lock = self.refresh_lock.clone();
        let handle = tokio::spawn(async move {
            let mut interval = initial_interval;
            loop {
                tokio::time::sleep(Duration::from_secs(interval)).await;
                if now_ms() >= expires_at_ms {
                    let mut state = flow_ref.lock().await;
                    state.pending = None;
                    state.error = Some("The sign-in code expired. Start again.".into());
                    state.task = None;
                    return;
                }
                let Ok(resp) = http
                    .post("https://github.com/login/oauth/access_token")
                    .header(ACCEPT, "application/json")
                    .form(&[
                        ("client_id", client_id.as_str()),
                        ("device_code", device_code.as_str()),
                        ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
                    ])
                    .send()
                    .await
                else {
                    continue;
                };
                let Ok(token_resp) = resp.json::<GitHubTokenResponse>().await else {
                    continue;
                };
                if let Some(access_token) = token_resp.access_token {
                    let now = now_ms();
                    let session = GitHubAppSession {
                        access_token,
                        access_token_expires_at_ms: token_resp.expires_in.map(|s| now + s * 1000),
                        refresh_token: token_resp.refresh_token,
                        refresh_token_expires_at_ms: token_resp
                            .refresh_token_expires_in
                            .map(|s| now + s * 1000),
                    };
                    let _permit = refresh_lock.acquire().await;
                    let saved = write_session_file(&session_path, &session);
                    let mut state = flow_ref.lock().await;
                    state.pending = None;
                    state.task = None;
                    state.error = saved
                        .err()
                        .map(|_| "Could not save the GitHub App sign-in.".into());
                    return;
                }
                match token_resp.error.as_deref() {
                    Some("authorization_pending") => continue,
                    Some("slow_down") => {
                        interval = token_resp.interval.unwrap_or(interval + 5).max(5);
                        continue;
                    }
                    Some("expired_token") => {
                        let mut state = flow_ref.lock().await;
                        state.pending = None;
                        state.error = Some("The sign-in code expired. Start again.".into());
                        state.task = None;
                        return;
                    }
                    Some("access_denied") => {
                        let mut state = flow_ref.lock().await;
                        state.pending = None;
                        state.error = Some("Sign-in was cancelled on GitHub.".into());
                        state.task = None;
                        return;
                    }
                    other => {
                        let mut state = flow_ref.lock().await;
                        state.pending = None;
                        state.error = Some(token_resp.error_description.unwrap_or_else(|| {
                            format!(
                                "GitHub refused the sign-in ({}).",
                                other.unwrap_or("unknown")
                            )
                        }));
                        state.task = None;
                        return;
                    }
                }
            }
        });
        flow.task = Some(handle);
        Ok(prompt)
    }

    pub async fn cancel_sign_in(&self) {
        let mut flow = self.flow.lock().await;
        if let Some(task) = flow.task.take() {
            task.abort();
        }
        flow.pending = None;
        flow.error = None;
    }

    pub async fn sign_out(&self) -> Result<(), String> {
        self.cancel_sign_in().await;
        if let Some(path) = self.session_path.as_deref() {
            let _permit = self.refresh_lock.acquire().await;
            if let Err(err) = std::fs::remove_file(path)
                && err.kind() != std::io::ErrorKind::NotFound
            {
                return Err(format!("Could not remove saved GitHub App session: {err}"));
            }
        }
        Ok(())
    }

    /// Read the active GitHub App `ghu_` token, refreshing ahead of expiry if needed.
    pub async fn token(&self) -> Option<Zeroizing<String>> {
        let client_id = self.client_id.as_deref()?;
        let path = self.session_path.as_deref()?;
        let session = read_session_file(path)?;
        let now = now_ms();
        let fresh = session
            .access_token_expires_at_ms
            .is_none_or(|exp| now < exp - APP_REFRESH_MARGIN_MS);
        if fresh {
            return Some(Zeroizing::new(session.access_token));
        }
        let _permit = self.refresh_lock.acquire().await.ok()?;
        // Re-read after acquiring lock in case another task already refreshed.
        let latest = read_session_file(path)?;
        let now = now_ms();
        if latest
            .access_token_expires_at_ms
            .is_none_or(|exp| now < exp - APP_REFRESH_MARGIN_MS)
        {
            return Some(Zeroizing::new(latest.access_token));
        }
        let refresh_token = latest.refresh_token.as_deref()?;
        if latest
            .refresh_token_expires_at_ms
            .is_some_and(|exp| exp <= now)
        {
            let _ = std::fs::remove_file(path);
            return None;
        }
        let resp = self
            .http
            .post("https://github.com/login/oauth/access_token")
            .header(ACCEPT, "application/json")
            .form(&[
                ("client_id", client_id),
                ("grant_type", "refresh_token"),
                ("refresh_token", refresh_token),
            ])
            .send()
            .await
            .ok()?;
        let body = resp.json::<GitHubTokenResponse>().await.ok()?;
        if matches!(
            body.error.as_deref(),
            Some("bad_refresh_token" | "incorrect_client_credentials")
        ) {
            let _ = std::fs::remove_file(path);
            return None;
        }
        let access_token = body.access_token?;
        let now = now_ms();
        let updated = GitHubAppSession {
            access_token: access_token.clone(),
            access_token_expires_at_ms: body.expires_in.map(|s| now + s * 1000),
            refresh_token: body.refresh_token.or(latest.refresh_token),
            refresh_token_expires_at_ms: body
                .refresh_token_expires_in
                .map(|s| now + s * 1000)
                .or(latest.refresh_token_expires_at_ms),
        };
        let _ = write_session_file(path, &updated);
        Some(Zeroizing::new(access_token))
    }

    /// Force-expire the stored access token if GitHub rejected it with 401.
    pub async fn invalidate(&self, rejected: &str) {
        let Some(path) = self.session_path.as_deref() else {
            return;
        };
        let Ok(_permit) = self.refresh_lock.acquire().await else {
            return;
        };
        if let Some(mut session) = read_session_file(path)
            && session.access_token == rejected
        {
            session.access_token_expires_at_ms = Some(0);
            let _ = write_session_file(path, &session);
        }
    }
}

fn read_session_file(path: &Path) -> Option<GitHubAppSession> {
    let raw = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&raw).ok()
}

fn write_session_file(path: &Path, session: &GitHubAppSession) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let bytes = serde_json::to_vec(session)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let tmp = path.with_extension("json.tmp");
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&tmp)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        std::fs::rename(tmp, path)?;
    }
    #[cfg(not(unix))]
    {
        std::fs::write(path, bytes)?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Cached credential resolution (env -> GitHub App -> `gh auth token`)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CredentialSource {
    Env,
    App,
    GhCli,
}

#[derive(Clone)]
pub struct HeldCredential {
    pub token: Zeroizing<String>,
    pub source: CredentialSource,
    pub fingerprint: String,
}

#[derive(Default)]
struct CachedGhToken {
    scope: Option<String>,
    fetched_at: Option<Instant>,
    token: Option<Zeroizing<String>>,
}

#[derive(Clone)]
pub struct GitHubCredentials {
    app: GitHubAppSignIn,
    gh_cache: Arc<Mutex<CachedGhToken>>,
    gh_fetch_lock: Arc<Semaphore>,
    #[cfg(test)]
    test_token: Option<Zeroizing<String>>,
}

impl GitHubCredentials {
    pub fn new(app: GitHubAppSignIn) -> Self {
        Self {
            app,
            gh_cache: Arc::new(Mutex::new(CachedGhToken::default())),
            gh_fetch_lock: Arc::new(Semaphore::new(1)),
            #[cfg(test)]
            test_token: None,
        }
    }

    pub fn app_sign_in(&self) -> &GitHubAppSignIn {
        &self.app
    }

    /// Choose the best credential for `github.com`.
    /// Order: explicit env token -> Zuse GitHub App (`ghu_`) -> cached `gh auth token`.
    pub async fn get(&self, prefer_personal: bool) -> Result<HeldCredential, ChangeRequestError> {
        #[cfg(test)]
        if let Some(token) = &self.test_token {
            let fingerprint = fingerprint_token("github.com", token);
            return Ok(HeldCredential {
                token: token.clone(),
                source: CredentialSource::GhCli,
                fingerprint,
            });
        }
        if let Some(token) = env_github_token() {
            let fingerprint = fingerprint_token("github.com", &token);
            return Ok(HeldCredential {
                token,
                source: CredentialSource::Env,
                fingerprint,
            });
        }
        if !prefer_personal && let Some(token) = self.app.token().await {
            let fingerprint = fingerprint_token("github.com", &token);
            return Ok(HeldCredential {
                token,
                source: CredentialSource::App,
                fingerprint,
            });
        }
        let token = self.gh_cli_token().await?;
        let fingerprint = fingerprint_token("github.com", &token);
        Ok(HeldCredential {
            token,
            source: CredentialSource::GhCli,
            fingerprint,
        })
    }

    async fn gh_cli_token(&self) -> Result<Zeroizing<String>, ChangeRequestError> {
        let scope = gh_config_scope().await;
        {
            let cache = self.gh_cache.lock().await;
            if cache.scope.as_deref() == Some(scope.as_str())
                && let Some(at) = cache.fetched_at
            {
                let ttl = if cache.token.is_some() {
                    CREDENTIAL_TTL
                } else {
                    MISSING_CREDENTIAL_TTL
                };
                if at.elapsed() < ttl {
                    return cache
                        .token
                        .clone()
                        .ok_or(ChangeRequestError::Authentication);
                }
            }
        }
        let _permit = self
            .gh_fetch_lock
            .acquire()
            .await
            .map_err(|_| ChangeRequestError::CommandFailed)?;
        // Double-check after acquiring lock so bursts only spawn one `gh auth token`.
        {
            let cache = self.gh_cache.lock().await;
            if cache.scope.as_deref() == Some(scope.as_str())
                && let Some(at) = cache.fetched_at
            {
                let ttl = if cache.token.is_some() {
                    CREDENTIAL_TTL
                } else {
                    MISSING_CREDENTIAL_TTL
                };
                if at.elapsed() < ttl {
                    return cache
                        .token
                        .clone()
                        .ok_or(ChangeRequestError::Authentication);
                }
            }
        }
        let mut cmd = tokio::process::Command::new("gh");
        zuse_providers::compose_login_shell_path(&mut cmd);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.as_std_mut().creation_flags(0x08000000);
        }
        let result = tokio::time::timeout(
            Duration::from_secs(5),
            cmd.args(["auth", "token", "--hostname", "github.com"])
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .output(),
        )
        .await;
        let fetched = match result {
            Ok(Ok(output)) if output.status.success() => {
                let token = String::from_utf8_lossy(&output.stdout).trim().to_owned();
                if token.is_empty() {
                    None
                } else {
                    Some(Zeroizing::new(token))
                }
            }
            Ok(Err(e)) if e.kind() == std::io::ErrorKind::NotFound => {
                return Err(ChangeRequestError::CliUnavailable);
            }
            _ => None,
        };
        let mut cache = self.gh_cache.lock().await;
        cache.scope = Some(scope);
        cache.fetched_at = Some(Instant::now());
        cache.token = fetched.clone();
        fetched.ok_or(ChangeRequestError::Authentication)
    }

    pub async fn invalidate(&self, rejected: &HeldCredential) {
        match rejected.source {
            CredentialSource::App => self.app.invalidate(&rejected.token).await,
            CredentialSource::GhCli => {
                let mut cache = self.gh_cache.lock().await;
                cache.scope = None;
                cache.fetched_at = None;
                cache.token = None;
            }
            CredentialSource::Env => {}
        }
    }
}

async fn gh_config_scope() -> String {
    use tokio::io::AsyncReadExt;
    let mut hasher = Sha256::new();
    for name in ["GH_HOST", "GH_CONFIG_DIR", "XDG_CONFIG_HOME"] {
        hasher.update(name.as_bytes());
        hasher.update([0]);
        if let Some(val) = std::env::var_os(name) {
            hasher.update(val.to_string_lossy().as_bytes());
        }
        hasher.update([0]);
    }
    let config = std::env::var_os("GH_CONFIG_DIR")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("XDG_CONFIG_HOME")
                .map(PathBuf::from)
                .map(|p| p.join("gh"))
        })
        .or_else(|| {
            std::env::var_os("APPDATA")
                .filter(|_| cfg!(windows))
                .map(|p| PathBuf::from(p).join("GitHub CLI"))
        })
        .or_else(|| Some(crate::repos::home_dir().join(".config/gh")));
    if let Some(dir) = config
        && let Ok(file) = tokio::fs::File::open(dir.join("hosts.yml")).await
    {
        let mut bytes = Vec::new();
        let _ = file.take(1024 * 1024).read_to_end(&mut bytes).await;
        hasher.update(bytes);
    }
    crate::repos::hex(&hasher.finalize())
}

fn env_github_token() -> Option<Zeroizing<String>> {
    for name in ["GH_TOKEN", "GITHUB_TOKEN"] {
        if let Ok(val) = std::env::var(name) {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                return Some(Zeroizing::new(trimmed.to_owned()));
            }
        }
    }
    None
}

// ---------------------------------------------------------------------------
// Conditional ETag cache (`If-None-Match` -> `304 Not Modified` = 0 quota)
// ---------------------------------------------------------------------------

#[derive(Clone)]
struct EtagEntry {
    etag: String,
    body: String,
    has_next: bool,
}

#[derive(Default)]
struct EtagCache {
    entries: HashMap<String, EtagEntry>,
    order: VecDeque<String>,
}

impl EtagCache {
    fn get(&self, key: &str) -> Option<&EtagEntry> {
        self.entries.get(key)
    }

    fn insert(&mut self, key: String, entry: EtagEntry) {
        if !self.entries.contains_key(&key) {
            self.order.push_back(key.clone());
            while self.order.len() > ETAG_CACHE_CAPACITY {
                if let Some(evict) = self.order.pop_front() {
                    self.entries.remove(&evict);
                }
            }
        }
        self.entries.insert(key, entry);
    }

    fn clear_prefix(&mut self, prefix: &str) {
        self.entries.retain(|k, _| !k.contains(prefix));
        self.order.retain(|k| self.entries.contains_key(k));
    }
}

#[derive(Debug, Clone)]
pub struct RestResponse {
    pub status: u16,
    pub body: String,
    pub not_modified: bool,
    pub has_next: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChecksRevalidation {
    /// All conditional REST endpoints returned `304 Not Modified` (0 quota spent).
    Unchanged { head_sha: String },
    /// At least one endpoint changed (or was uncached); caller should re-fetch detail.
    Changed { head_sha: String },
}

// ---------------------------------------------------------------------------
// Main direct GitHub HTTP client
// ---------------------------------------------------------------------------

#[derive(Clone)]
pub struct GitHubHttpClient {
    http: reqwest::Client,
    api_base: String,
    graphql_url: String,
    credentials: GitHubCredentials,
    quota: GitHubQuota,
    slots: Arc<Semaphore>,
    etags: Arc<Mutex<EtagCache>>,
}

/// GitHub's REST base and GraphQL URL. Acceptance builds may point both at a
/// fixture on this computer; shipped builds have no such setting.
fn endpoints() -> (String, String) {
    #[cfg(feature = "local-acceptance")]
    if let Some(origin) = std::env::var("ZUSE_LOCAL_GITHUB_ORIGIN")
        .ok()
        .filter(|origin| origin.starts_with("http://127.0.0.1:"))
    {
        let base = origin.trim_end_matches('/');
        return (base.to_owned(), format!("{base}/graphql"));
    }
    (GITHUB_API_BASE.to_owned(), GITHUB_GRAPHQL_URL.to_owned())
}

impl GitHubHttpClient {
    pub fn new(data_dir: Option<&Path>) -> Self {
        let http = reqwest::Client::builder()
            .user_agent(USER_AGENT)
            .timeout(REQUEST_TIMEOUT)
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        let app = GitHubAppSignIn::new(http.clone(), data_dir);
        let credentials = GitHubCredentials::new(app);
        let (api_base, graphql_url) = endpoints();
        Self {
            http,
            api_base,
            graphql_url,
            credentials,
            quota: GitHubQuota::new(),
            slots: Arc::new(Semaphore::new(MAX_CONCURRENCY)),
            etags: Arc::new(Mutex::new(EtagCache::default())),
        }
    }

    #[cfg(test)]
    pub(crate) fn with_test_server(base_url: &str, token: &str) -> Self {
        let http = reqwest::Client::builder()
            .user_agent(USER_AGENT)
            .timeout(REQUEST_TIMEOUT)
            .build()
            .unwrap();
        let app = GitHubAppSignIn::new(http.clone(), None);
        let mut credentials = GitHubCredentials::new(app);
        credentials.test_token = Some(Zeroizing::new(token.to_owned()));
        let base = base_url.trim_end_matches('/');
        Self {
            http,
            api_base: base.to_owned(),
            graphql_url: format!("{base}/graphql"),
            credentials,
            quota: GitHubQuota::new(),
            slots: Arc::new(Semaphore::new(MAX_CONCURRENCY)),
            etags: Arc::new(Mutex::new(EtagCache::default())),
        }
    }

    pub fn quota(&self) -> &GitHubQuota {
        &self.quota
    }

    pub fn credentials(&self) -> &GitHubCredentials {
        &self.credentials
    }

    /// Execute a GraphQL query or mutation with automatic `rateLimit { cost }`
    /// injection (for queries), header-based quota admission, concurrency cap,
    /// and automatic GitHub App -> personal `gh` fallback on repo refusal.
    pub async fn graphql(
        &self,
        query: &str,
        variables: Value,
        interactive: bool,
    ) -> Result<Value, ChangeRequestError> {
        let query_with_cost = inject_rate_limit_cost(query);
        let payload = json!({
            "query": query_with_cost,
            "variables": variables,
        });
        let graphql_url = self.graphql_url.clone();
        self.execute_with_fallback("graphql", interactive, |cred| {
            let http = self.http.clone();
            let graphql_url = graphql_url.clone();
            let payload = payload.clone();
            let token = cred.token.clone();
            async move {
                let resp = http
                    .post(&graphql_url)
                    .header(AUTHORIZATION, format!("Bearer {}", token.as_str()))
                    .header(ACCEPT, "application/vnd.github+json")
                    .header("x-github-api-version", GITHUB_API_VERSION)
                    .json(&payload)
                    .send()
                    .await
                    .map_err(|e| {
                        if e.is_timeout() {
                            ChangeRequestError::Timeout
                        } else {
                            ChangeRequestError::CommandFailed
                        }
                    })?;
                let status = resp.status().as_u16();
                let headers = resp.headers().clone();
                let body = resp.text().await.map_err(|_| ChangeRequestError::Decode)?;
                Ok((status, headers, body))
            }
        })
        .await
        .and_then(|(_, body)| {
            let value: Value =
                serde_json::from_str(&body).map_err(|_| ChangeRequestError::Decode)?;
            if let Some(cost) = value["data"]["rateLimit"]["cost"].as_u64() {
                tracing::debug!(
                    graphql_cost = cost,
                    remaining = value["data"]["rateLimit"]["remaining"]
                        .as_u64()
                        .unwrap_or(0),
                    "GitHub GraphQL response"
                );
            }
            if let Some(errors) = value["errors"].as_array().filter(|e| !e.is_empty()) {
                if is_graphql_rate_limited(errors) {
                    return Err(ChangeRequestError::RateLimited);
                }
                if errors
                    .iter()
                    .all(|e| matches!(e["type"].as_str(), Some("NOT_FOUND" | "FORBIDDEN")))
                {
                    return Err(ChangeRequestError::RepositoryUnavailable);
                }
            }
            Ok(value)
        })
    }

    /// Perform a REST GET request with conditional `If-None-Match` ETag caching.
    /// `304 Not Modified` responses spend 0 GitHub rate-limit quota.
    pub async fn rest_get_conditional(
        &self,
        path: &str,
        accept: &str,
        interactive: bool,
    ) -> Result<RestResponse, ChangeRequestError> {
        let url = format!("{}/{}", self.api_base, path.trim_start_matches('/'));
        let accept_owned = accept.to_owned();
        let etags = self.etags.clone();
        let path_owned = path.to_owned();

        let (status, body, not_modified, has_next) = self
            .execute_rest_with_fallback("core", interactive, move |cred| {
                let http = self.http.clone();
                let url = url.clone();
                let accept = accept_owned.clone();
                let etags = etags.clone();
                let cache_key = format!("{}:{path_owned}:{accept}", cred.fingerprint);
                let token = cred.token.clone();
                async move {
                    let previous = etags.lock().await.get(&cache_key).cloned();
                    let mut req = http
                        .get(&url)
                        .header(AUTHORIZATION, format!("Bearer {}", token.as_str()))
                        .header(ACCEPT, &accept)
                        .header("x-github-api-version", GITHUB_API_VERSION);
                    if let Some(prev) = &previous {
                        req = req.header(IF_NONE_MATCH, &prev.etag);
                    }
                    let resp = req.send().await.map_err(|e| {
                        if e.is_timeout() {
                            ChangeRequestError::Timeout
                        } else {
                            ChangeRequestError::CommandFailed
                        }
                    })?;
                    let status = resp.status().as_u16();
                    let headers = resp.headers().clone();
                    if status == 304
                        && let Some(prev) = previous
                    {
                        return Ok((status, headers, prev.body, true, prev.has_next));
                    }
                    let has_next = headers
                        .get(LINK)
                        .and_then(|v| v.to_str().ok())
                        .is_some_and(|l| l.contains("rel=\"next\""));
                    let etag = headers
                        .get(ETAG)
                        .and_then(|v| v.to_str().ok())
                        .map(|s| s.trim().to_owned());
                    let body = resp.text().await.map_err(|_| ChangeRequestError::Decode)?;
                    if status == 200
                        && let Some(etag) = etag
                    {
                        etags.lock().await.insert(
                            cache_key,
                            EtagEntry {
                                etag,
                                body: body.clone(),
                                has_next,
                            },
                        );
                    }
                    Ok((status, headers, body, false, has_next))
                }
            })
            .await?;

        Ok(RestResponse {
            status,
            body,
            not_modified,
            has_next,
        })
    }

    /// Perform a REST write (`POST`, `PATCH`, `PUT`) with quota & App->`gh` fallback.
    pub async fn rest_write_json(
        &self,
        method: reqwest::Method,
        path: &str,
        payload: &Value,
        interactive: bool,
    ) -> Result<RestResponse, ChangeRequestError> {
        let url = format!("{}/{}", self.api_base, path.trim_start_matches('/'));
        let payload = payload.clone();
        let (status, body, _, has_next) = self
            .execute_rest_with_fallback("core", interactive, move |cred| {
                let http = self.http.clone();
                let url = url.clone();
                let method = method.clone();
                let payload = payload.clone();
                let token = cred.token.clone();
                async move {
                    let resp = http
                        .request(method, &url)
                        .header(AUTHORIZATION, format!("Bearer {}", token.as_str()))
                        .header(ACCEPT, "application/vnd.github+json")
                        .header("x-github-api-version", GITHUB_API_VERSION)
                        .json(&payload)
                        .send()
                        .await
                        .map_err(|e| {
                            if e.is_timeout() {
                                ChangeRequestError::Timeout
                            } else {
                                ChangeRequestError::CommandFailed
                            }
                        })?;
                    let status = resp.status().as_u16();
                    let headers = resp.headers().clone();
                    let body = resp.text().await.map_err(|_| ChangeRequestError::Decode)?;
                    Ok((status, headers, body, false, false))
                }
            })
            .await?;
        Ok(RestResponse {
            status,
            body,
            not_modified: false,
            has_next,
        })
    }

    /// Zero-cost CI/PR revalidation using HTTP ETags (`If-None-Match` -> `304`).
    /// Checks `/pulls/{number}`, `/commits/{sha}/check-runs`, and `/commits/{sha}/status`.
    /// When all three return `304 Not Modified`, zero GitHub rate-limit quota was spent.
    pub async fn revalidate_pr_checks(
        &self,
        repository: &str,
        number: u64,
        interactive: bool,
    ) -> Result<ChecksRevalidation, ChangeRequestError> {
        let pr_resp = self
            .rest_get_conditional(
                &format!("repos/{repository}/pulls/{number}"),
                "application/vnd.github+json",
                interactive,
            )
            .await?;
        let pr_json: Value =
            serde_json::from_str(&pr_resp.body).map_err(|_| ChangeRequestError::Decode)?;
        let head_sha = pr_json["head"]["sha"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or(ChangeRequestError::Decode)?
            .to_owned();

        let check_runs_path =
            format!("repos/{repository}/commits/{head_sha}/check-runs?filter=all&per_page=100");
        let status_path = format!("repos/{repository}/commits/{head_sha}/status?per_page=100");
        let (check_runs, commit_status) = tokio::join!(
            self.rest_get_conditional(
                &check_runs_path,
                "application/vnd.github+json",
                interactive,
            ),
            self.rest_get_conditional(
                &status_path,
                "application/vnd.github+json",
                interactive,
            ),
        );
        let check_runs = check_runs?;
        let commit_status = commit_status?;

        if pr_resp.not_modified && check_runs.not_modified && commit_status.not_modified {
            Ok(ChecksRevalidation::Unchanged { head_sha })
        } else {
            Ok(ChecksRevalidation::Changed { head_sha })
        }
    }

    pub async fn invalidate_etags(&self, prefix: &str) {
        self.etags.lock().await.clear_prefix(prefix);
    }

    async fn execute_with_fallback<F, Fut>(
        &self,
        resource: &str,
        interactive: bool,
        send: F,
    ) -> Result<(u16, String), ChangeRequestError>
    where
        F: Fn(HeldCredential) -> Fut,
        Fut: std::future::Future<Output = Result<(u16, HeaderMap, String), ChangeRequestError>>,
    {
        let mut cred = self.credentials.get(false).await?;
        loop {
            let _slot = self
                .slots
                .acquire()
                .await
                .map_err(|_| ChangeRequestError::CommandFailed)?;
            if self
                .quota
                .admit("github.com", resource, &cred.fingerprint, interactive)
                .await
                .is_err()
            {
                return Err(ChangeRequestError::RateLimited);
            }
            let (status, headers, body) = send(cred.clone()).await?;
            let exhausted = self
                .quota
                .observe("github.com", &cred.fingerprint, &headers)
                .await;

            // Check if GitHub App token was refused because the App isn't installed on this repo.
            if cred.source == CredentialSource::App && is_app_refusal(status, &body) {
                if let Ok(personal) = self.credentials.get(true).await {
                    cred = personal;
                    continue;
                }
            }
            if status == 401 {
                self.credentials.invalidate(&cred).await;
                return Err(ChangeRequestError::Authentication);
            }
            if is_http_rate_limited(status, &headers, &body) {
                if exhausted.is_none() && parse_retry_after_ms(&headers, now_ms()).is_none() {
                    self.quota
                        .record_secondary_backoff("github.com", &cred.fingerprint, 60)
                        .await;
                }
                return Err(ChangeRequestError::RateLimited);
            }
            if status == 404 {
                return Err(ChangeRequestError::RepositoryUnavailable);
            }
            if !(200..300).contains(&status) {
                return Err(ChangeRequestError::CommandFailed);
            }
            return Ok((status, body));
        }
    }

    async fn execute_rest_with_fallback<F, Fut>(
        &self,
        resource: &str,
        interactive: bool,
        send: F,
    ) -> Result<(u16, String, bool, bool), ChangeRequestError>
    where
        F: Fn(HeldCredential) -> Fut,
        Fut: std::future::Future<
                Output = Result<(u16, HeaderMap, String, bool, bool), ChangeRequestError>,
            >,
    {
        let mut cred = self.credentials.get(false).await?;
        loop {
            let _slot = self
                .slots
                .acquire()
                .await
                .map_err(|_| ChangeRequestError::CommandFailed)?;
            if self
                .quota
                .admit("github.com", resource, &cred.fingerprint, interactive)
                .await
                .is_err()
            {
                return Err(ChangeRequestError::RateLimited);
            }
            let (status, headers, body, not_modified, has_next) = send(cred.clone()).await?;
            let exhausted = self
                .quota
                .observe("github.com", &cred.fingerprint, &headers)
                .await;

            if cred.source == CredentialSource::App && is_app_refusal(status, &body) {
                if let Ok(personal) = self.credentials.get(true).await {
                    cred = personal;
                    continue;
                }
            }
            if status == 401 {
                self.credentials.invalidate(&cred).await;
                return Err(ChangeRequestError::Authentication);
            }
            if is_http_rate_limited(status, &headers, &body) {
                if exhausted.is_none() && parse_retry_after_ms(&headers, now_ms()).is_none() {
                    self.quota
                        .record_secondary_backoff("github.com", &cred.fingerprint, 60)
                        .await;
                }
                return Err(ChangeRequestError::RateLimited);
            }
            if status == 404 {
                return Err(ChangeRequestError::RepositoryUnavailable);
            }
            if status != 304 && !(200..300).contains(&status) {
                return Err(ChangeRequestError::CommandFailed);
            }
            return Ok((status, body, not_modified, has_next));
        }
    }
}

fn inject_rate_limit_cost(query: &str) -> String {
    let trimmed = query.trim_start();
    if !trimmed.starts_with("query") || trimmed.contains("rateLimit") {
        return query.to_owned();
    }
    if let Some(brace) = query.find('{') {
        let mut out = String::with_capacity(query.len() + 36);
        out.push_str(&query[..=brace]);
        out.push_str(" rateLimit { cost remaining resetAt } ");
        out.push_str(&query[brace + 1..]);
        out
    } else {
        query.to_owned()
    }
}

fn is_graphql_rate_limited(errors: &[Value]) -> bool {
    errors.iter().any(|e| {
        e["type"].as_str() == Some("RATE_LIMITED")
            || e["message"]
                .as_str()
                .is_some_and(|m| m.to_ascii_lowercase().contains("rate limit"))
    })
}

fn is_http_rate_limited(status: u16, headers: &HeaderMap, body: &str) -> bool {
    if status == 429 {
        return true;
    }
    if status == 403 {
        if header_str(headers, "x-ratelimit-remaining") == Some("0") {
            return true;
        }
        let lower = body.to_ascii_lowercase();
        return lower.contains("rate limit") || lower.contains("abuse detection");
    }
    false
}

fn is_app_refusal(status: u16, body: &str) -> bool {
    if status == 404 || status == 403 {
        let lower = body.to_ascii_lowercase();
        if lower.contains("rate limit") || lower.contains("abuse detection") {
            return false;
        }
        return true;
    }
    if status == 200
        && let Ok(val) = serde_json::from_str::<Value>(body)
        && let Some(errors) = val["errors"].as_array()
    {
        return !errors.is_empty()
            && errors
                .iter()
                .all(|e| matches!(e["type"].as_str(), Some("NOT_FOUND" | "FORBIDDEN")));
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn quota_pauses_background_at_ten_percent_reserve_but_allows_interactive() {
        let quota = GitHubQuota::new();
        let reset = (now_ms() / 1000) + 120;
        let mut headers = HeaderMap::new();
        headers.insert("x-ratelimit-resource", "graphql".parse().unwrap());
        headers.insert("x-ratelimit-limit", "5000".parse().unwrap());
        headers.insert("x-ratelimit-remaining", "400".parse().unwrap());
        headers.insert("x-ratelimit-reset", reset.to_string().parse().unwrap());

        assert_eq!(quota.observe("github.com", "fp1", &headers).await, None);
        // Background polling (< 10% = 500) is paused until reset.
        assert!(
            quota
                .admit("github.com", "graphql", "fp1", false)
                .await
                .is_err()
        );
        // Interactive user requests can still spend the 10% reserve.
        assert!(
            quota
                .admit("github.com", "graphql", "fp1", true)
                .await
                .is_ok()
        );
        // Other resources (e.g. core) are unaffected.
        assert!(
            quota
                .admit("github.com", "core", "fp1", false)
                .await
                .is_ok()
        );
        // Other credentials are unaffected.
        assert!(
            quota
                .admit("github.com", "graphql", "fp2", false)
                .await
                .is_ok()
        );
    }

    #[tokio::test]
    async fn quota_blocks_interactive_when_remaining_is_zero() {
        let quota = GitHubQuota::new();
        let reset = (now_ms() / 1000) + 120;
        let mut headers = HeaderMap::new();
        headers.insert("x-ratelimit-resource", "core".parse().unwrap());
        headers.insert("x-ratelimit-limit", "5000".parse().unwrap());
        headers.insert("x-ratelimit-remaining", "0".parse().unwrap());
        headers.insert("x-ratelimit-reset", reset.to_string().parse().unwrap());

        assert_eq!(
            quota
                .observe("github.com", "fp1", &headers)
                .await
                .as_deref(),
            Some("core")
        );
        assert!(
            quota
                .admit("github.com", "core", "fp1", true)
                .await
                .is_err()
        );
        assert!(
            quota
                .admit("github.com", "core", "fp1", false)
                .await
                .is_err()
        );
    }

    #[test]
    fn injects_rate_limit_cost_into_queries_only() {
        let q = "query($owner: String!) { repository(owner: $owner) { id } }";
        let injected = inject_rate_limit_cost(q);
        assert!(injected.contains("rateLimit { cost remaining resetAt }"));

        let m = "mutation($id: ID!) { mergePullRequest(input: { pullRequestId: $id }) { clientMutationId } }";
        assert_eq!(inject_rate_limit_cost(m), m);
    }

    #[tokio::test]
    async fn etag_304_revalidation_spends_zero_quota_on_unchanged_pr() {
        use axum::{Router, http::StatusCode, routing::get};
        use std::sync::atomic::{AtomicUsize, Ordering};

        let non_304_hits = Arc::new(AtomicUsize::new(0));
        let hits = non_304_hits.clone();
        let app = Router::new()
            .route(
                "/repos/opcodehq/zuse/pulls/42",
                get({
                    let hits = hits.clone();
                    move |headers: axum::http::HeaderMap| {
                        let hits = hits.clone();
                        async move {
                            if headers.get(IF_NONE_MATCH).and_then(|v| v.to_str().ok())
                                == Some("\"pr-etag-1\"")
                            {
                                return (StatusCode::NOT_MODIFIED, HeaderMap::new(), String::new());
                            }
                            hits.fetch_add(1, Ordering::SeqCst);
                            let mut h = HeaderMap::new();
                            h.insert(ETAG, "\"pr-etag-1\"".parse().unwrap());
                            (
                                StatusCode::OK,
                                h,
                                json!({"head": {"sha": "abc1234567890"}}).to_string(),
                            )
                        }
                    }
                }),
            )
            .route(
                "/repos/opcodehq/zuse/commits/abc1234567890/check-runs",
                get({
                    let hits = hits.clone();
                    move |headers: axum::http::HeaderMap| {
                        let hits = hits.clone();
                        async move {
                            if headers.get(IF_NONE_MATCH).and_then(|v| v.to_str().ok())
                                == Some("\"runs-etag-1\"")
                            {
                                return (StatusCode::NOT_MODIFIED, HeaderMap::new(), String::new());
                            }
                            hits.fetch_add(1, Ordering::SeqCst);
                            let mut h = HeaderMap::new();
                            h.insert(ETAG, "\"runs-etag-1\"".parse().unwrap());
                            (StatusCode::OK, h, json!({"check_runs": []}).to_string())
                        }
                    }
                }),
            )
            .route(
                "/repos/opcodehq/zuse/commits/abc1234567890/status",
                get({
                    let hits = hits.clone();
                    move |headers: axum::http::HeaderMap| {
                        let hits = hits.clone();
                        async move {
                            if headers.get(IF_NONE_MATCH).and_then(|v| v.to_str().ok())
                                == Some("\"status-etag-1\"")
                            {
                                return (StatusCode::NOT_MODIFIED, HeaderMap::new(), String::new());
                            }
                            hits.fetch_add(1, Ordering::SeqCst);
                            let mut h = HeaderMap::new();
                            h.insert(ETAG, "\"status-etag-1\"".parse().unwrap());
                            (StatusCode::OK, h, json!({"statuses": []}).to_string())
                        }
                    }
                }),
            );

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });

        let client = GitHubHttpClient::with_test_server(&format!("http://{addr}"), "test-token");
        // First call populates ETags (3 billed 200s).
        let first = client
            .revalidate_pr_checks("opcodehq/zuse", 42, false)
            .await
            .unwrap();
        assert_eq!(
            first,
            ChecksRevalidation::Changed {
                head_sha: "abc1234567890".into()
            }
        );
        assert_eq!(non_304_hits.load(Ordering::SeqCst), 3);

        // Second call sends If-None-Match on all 3 -> all 304 Not Modified -> 0 billed hits!
        let second = client
            .revalidate_pr_checks("opcodehq/zuse", 42, false)
            .await
            .unwrap();
        assert_eq!(
            second,
            ChecksRevalidation::Unchanged {
                head_sha: "abc1234567890".into()
            }
        );
        assert_eq!(non_304_hits.load(Ordering::SeqCst), 3);
        server.abort();
    }

    #[tokio::test]
    async fn batched_graphql_and_quota_reserve_work_end_to_end() {
        use axum::{Json, Router, http::StatusCode, routing::post};
        use std::sync::atomic::{AtomicUsize, Ordering};

        let http_calls = Arc::new(AtomicUsize::new(0));
        let calls = http_calls.clone();
        let reset = (now_ms() / 1000) + 300;
        let app = Router::new().route(
            "/graphql",
            post(move |Json(body): Json<Value>| {
                let calls = calls.clone();
                async move {
                    calls.fetch_add(1, Ordering::SeqCst);
                    let q = body["query"].as_str().unwrap_or("");
                    assert!(q.contains("rateLimit { cost remaining resetAt }"));
                    assert!(q.contains("pr_0:") && q.contains("pr_1:"));
                    let mut h = HeaderMap::new();
                    h.insert("x-ratelimit-resource", "graphql".parse().unwrap());
                    h.insert("x-ratelimit-limit", "5000".parse().unwrap());
                    // Below 10% (500) -> background should pause, interactive still allowed.
                    h.insert("x-ratelimit-remaining", "250".parse().unwrap());
                    h.insert("x-ratelimit-reset", reset.to_string().parse().unwrap());
                    (
                        StatusCode::OK,
                        h,
                        Json(json!({
                            "data": {
                                "rateLimit": { "cost": 1, "remaining": 250, "resetAt": "2099-01-01T00:00:00Z" },
                                "pr_0": { "pullRequest": {
                                    "state": "OPEN", "mergeable": "MERGEABLE", "headRefOid": "aaa",
                                    "comments": { "totalCount": 1, "nodes": [] },
                                    "reviews": { "totalCount": 0, "nodes": [] },
                                    "reviewThreads": { "totalCount": 0 },
                                    "statusCheckRollup": { "state": "SUCCESS", "contexts": {} }
                                }},
                                "pr_1": { "pullRequest": {
                                    "state": "OPEN", "mergeable": "CONFLICTING", "headRefOid": "bbb",
                                    "comments": { "totalCount": 2, "nodes": [] },
                                    "reviews": { "totalCount": 1, "nodes": [] },
                                    "reviewThreads": { "totalCount": 1 },
                                    "statusCheckRollup": { "state": "PENDING", "contexts": {} }
                                }}
                            }
                        })),
                    )
                }
            }),
        );

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });

        let client = GitHubHttpClient::with_test_server(&format!("http://{addr}"), "test-token");
        let targets = vec![
            crate::github_graphql::PrWatchTarget {
                owner: "opcodehq".into(),
                repo: "zuse".into(),
                number: 10,
            },
            crate::github_graphql::PrWatchTarget {
                owner: "opcodehq".into(),
                repo: "zuse".into(),
                number: 20,
            },
        ];

        // 2 PRs fetched in 1 single HTTP request.
        let fps = crate::github_graphql::batch_watch_fingerprints(&client, &targets, false)
            .await
            .unwrap();
        assert_eq!(http_calls.load(Ordering::SeqCst), 1);
        assert_eq!(fps.len(), 2);
        assert_eq!(
            fps[&("opcodehq".into(), "zuse".into(), 10)].head_ref_oid,
            "aaa"
        );
        assert_eq!(
            fps[&("opcodehq".into(), "zuse".into(), 20)].rollup_state,
            "PENDING"
        );

        // Now remaining=250 (<10% of 5000): background call is rejected locally (0 HTTP calls).
        let bg = crate::github_graphql::batch_watch_fingerprints(&client, &targets, false).await;
        assert!(matches!(bg, Err(ChangeRequestError::RateLimited)));
        assert_eq!(http_calls.load(Ordering::SeqCst), 1);

        // Interactive user call is still allowed to spend the 10% reserve!
        let fg = crate::github_graphql::batch_watch_fingerprints(&client, &targets, true)
            .await
            .unwrap();
        assert_eq!(fg.len(), 2);
        assert_eq!(http_calls.load(Ordering::SeqCst), 2);
        server.abort();
    }

    #[tokio::test]
    #[ignore = "hits real api.github.com (run manually with --ignored --nocapture)"]
    async fn live_real_github_smoke_test() {
        let cli = crate::source_control::GitHubCli::new();
        let client = cli
            .direct_http()
            .expect("local direct_http should be active");

        // 1. Real full PR detail (PR_DETAIL_QUERY + 5-min cached repo metadata + review threads).
        let t0 = Instant::now();
        let detail = cli
            .detail("https://github.com/opcodehq/zuse/pull/1152", true)
            .await
            .expect("real detail failed");
        assert_eq!(detail.number, 1152);
        assert!(!detail.title.is_empty());
        assert!(!detail.head_ref_oid.is_empty());
        assert!(!detail.base_ref_oid.is_empty());
        assert!(!detail.author.login.is_empty());
        assert!(!detail.files.is_empty());
        println!(
            "[1] detail #{} ({}ms): title={:?}, author={} (avatar={}), viewer={:?}, state={}, mergeable={}, ci={:?}, checks={}, files={}, commits={}, comments={}, reviews={}, threads={}, mentionable={}, stack={}",
            detail.number,
            t0.elapsed().as_millis(),
            detail.title,
            detail.author.login,
            detail.author.avatar_url.is_some(),
            detail.viewer_login,
            detail.state,
            detail.mergeable,
            detail.ci.state,
            detail.status_check_rollup.len(),
            detail.files.len(),
            detail.commits.as_ref().map_or(0, Vec::len),
            detail.comments.len(),
            detail.reviews.len(),
            detail.review_threads.as_ref().map_or(0, Vec::len),
            detail.mentionable.len(),
            detail.stack.len(),
        );

        // 1b. Real PR unified diff (via conditional ETag REST).
        let td = Instant::now();
        let diff = cli
            .diff("https://github.com/opcodehq/zuse/pull/1152", true)
            .await
            .expect("real diff failed");
        assert!(diff.contains("diff --git "));
        println!(
            "[1b] diff #1152 ({}ms): {} bytes",
            td.elapsed().as_millis(),
            diff.len()
        );

        // 2. Real GraphQL PR list page.
        let t1 = Instant::now();
        let page = cli
            .list_page(
                "opcodehq/zuse",
                zuse_protocol::ChangeRequestFilter::All,
                None,
                true,
                false,
            )
            .await
            .expect("real list_page failed");
        assert!(!page.items.is_empty());
        println!(
            "[2] list_page ({}ms): {} open PRs returned (total={:?})",
            t1.elapsed().as_millis(),
            page.items.len(),
            page.total_count,
        );

        // 3. Real ETag 304 conditional revalidation (2nd call must be Unchanged = 0 quota!).
        let t2 = Instant::now();
        let r1 = client
            .revalidate_pr_checks("opcodehq/zuse", 1152, false)
            .await
            .expect("real revalidate_pr_checks #1 failed");
        let t2_ms = t2.elapsed().as_millis();
        let t3 = Instant::now();
        let r2 = client
            .revalidate_pr_checks("opcodehq/zuse", 1152, false)
            .await
            .expect("real revalidate_pr_checks #2 failed");
        let t3_ms = t3.elapsed().as_millis();
        println!("[3] revalidate_pr_checks: first={r1:?} ({t2_ms}ms), second={r2:?} ({t3_ms}ms)");
        assert!(matches!(r1, ChecksRevalidation::Changed { .. }));
        assert!(matches!(r2, ChecksRevalidation::Unchanged { .. }));

        // 4. Real aliased GraphQL batch fingerprint for 2 PRs in 1 HTTP call.
        let t4 = Instant::now();
        let targets = vec![
            crate::github_graphql::PrWatchTarget {
                owner: "opcodehq".into(),
                repo: "zuse".into(),
                number: 1152,
            },
            crate::github_graphql::PrWatchTarget {
                owner: "opcodehq".into(),
                repo: "zuse".into(),
                number: 1078,
            },
        ];
        let fps = crate::github_graphql::batch_watch_fingerprints(client, &targets, false)
            .await
            .expect("real batch_watch_fingerprints failed");
        assert_eq!(fps.len(), 2);
        println!(
            "[4] batch_watch_fingerprints ({}ms): 2 PRs in 1 HTTP call -> #1152={} ({}), #1078={} ({})",
            t4.elapsed().as_millis(),
            fps[&("opcodehq".into(), "zuse".into(), 1152)].state,
            fps[&("opcodehq".into(), "zuse".into(), 1152)].rollup_state,
            fps[&("opcodehq".into(), "zuse".into(), 1078)].state,
            fps[&("opcodehq".into(), "zuse".into(), 1078)].rollup_state,
        );
    }
}
