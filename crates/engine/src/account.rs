//! Zuse cloud identity for hosted plugins and provider connections.
//!
//! Sign-in is browser-only: AuthKit redirects back to a loopback callback on
//! the engine's machine and the engine redeems the code with PKCE. There is no
//! device-code fallback, so a misconfigured redirect fails loudly instead of
//! silently switching flows. Credentials stay in the engine; views receive only
//! profile and sign-in progress metadata.
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use futures::StreamExt;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::sync::{Mutex as AsyncMutex, watch};
use tokio_util::sync::CancellationToken;
use zuse_browser_page::Outcome;
use zuse_protocol::UserProfile;
use zuse_protocol::workspace_account::WorkspaceId;

pub const API_URL: &str = crate::api_origins::DEFAULT_API_URL;
pub const PUBLIC_CLIENT_ID: &str = "client_01KWGQ818571ARFATQ3G9AR2Y2";
/// Staging's identity client. Staging only accepts tokens issued to it, and it
/// is the client that allows the http://127.0.0.1 sign-in callback there.
pub const STAGING_CLIENT_ID: &str = "client_01KW6ZEZKVMZ0G429A89XZD83Q";

/// The identity client that belongs to `api_url`'s deployment, so pointing the
/// app at staging signs in with staging's client without extra configuration.
fn default_client_id(api_url: &str) -> &'static str {
    let host = reqwest::Url::parse(api_url)
        .ok()
        .and_then(|url| url.host_str().map(str::to_owned))
        .unwrap_or_default();
    let staging = host.ends_with(".zuse.sh")
        && host
            .trim_end_matches(".zuse.sh")
            .split(['.', '-'])
            .any(|part| part == "stag" || part == "staging");
    if staging {
        STAGING_CLIENT_ID
    } else {
        PUBLIC_CLIENT_ID
    }
}
const IDENTITY_URL: &str = "https://api.workos.com";
const MAX_RESPONSE: usize = 256 * 1024;
/// How long a browser sign-in waits for AuthKit to redirect back.
const BROWSER_SIGN_IN_SECS: i64 = 10 * 60;

#[derive(Debug, thiserror::Error)]
pub enum AccountError {
    #[error("Sign in to your Zuse account first.")]
    SignedOut,
    #[error("Your account changed while the request was running. Retry from the current account.")]
    Changed,
    #[error("Account service is unavailable. Check your connection and retry.")]
    Unavailable,
    #[error("The account service returned an invalid response.")]
    InvalidResponse,
    #[error("Sign-in was cancelled.")]
    Cancelled,
    #[error("Sign-in expired. Start again.")]
    Expired,
    #[error("Sign-in was denied.")]
    Denied,
    #[error("The saved account could not be updated. Check the profile folder permissions.")]
    Storage,
    #[error(
        "Account service URLs must be HTTPS origins (local HTTP requires ZUSE_ALLOW_LOOPBACK_ACCOUNT_HTTP=1)."
    )]
    InvalidEndpoint,
    #[error(
        "Zuse couldn't open its local sign-in callback. Check that 127.0.0.1 is reachable, then retry."
    )]
    CallbackUnavailable,
    #[error(
        "Sign-in is misconfigured: the identity provider rejected Zuse's http://127.0.0.1 callback. Allow it as a redirect URI for this client."
    )]
    RedirectRejected,
    #[error("Sign in from Zuse on the computer that runs this engine.")]
    BrowserRequired,
}

/// Deliberately has no Debug implementation.
pub struct Credential {
    pub subject: String,
    pub access_token: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LoginProgress {
    pub url: String,
    pub expires_at: i64,
}
/// A code another device approves to sign in this one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignInCode {
    pub user_code: String,
    pub verification_uri: String,
    pub expires_at: i64,
}
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountStatus {
    pub user: Option<UserProfile>,
    pub login: Option<LoginProgress>,
    pub error: Option<String>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SavedSession {
    refresh_token: String,
    user: UserProfile,
}
struct Access {
    token: String,
    expires_at: i64,
}
struct State {
    retired: bool,
    generation: u64,
    saved: Option<SavedSession>,
    access: Option<Access>,
    login: Option<LoginProgress>,
    error: Option<String>,
    login_cancel: CancellationToken,
    preflight: Option<u64>,
    session_cancel: CancellationToken,
    website_cancel: CancellationToken,
    receipt_cancel: CancellationToken,
    retry_after: i64,
}
/// How long a verified content membership is reused. Every open private
/// subscription looks every five seconds, so this is how often the server is
/// asked and how long a removed member's own app keeps its local view open.
/// The server refuses that member's requests at once.
const MEMBERSHIP_CHECK_TTL: std::time::Duration = std::time::Duration::from_secs(60);
struct Inner {
    http: reqwest::Client,
    client_id: String,
    identity_url: String,
    api_url: String,
    store: Option<PathBuf>,
    workspaces: Mutex<std::collections::BTreeMap<String, String>>,
    host_owned: std::sync::atomic::AtomicBool,
    memberships:
        Mutex<std::collections::BTreeMap<String, std::collections::BTreeMap<String, String>>>,
    /// Recent content-membership answers keyed by (user, organization), so each
    /// private RPC doesn't call the API. Bounded by `MEMBERSHIP_CHECK_TTL`.
    /// `None` is a check that got no answer.
    membership_checks:
        Mutex<std::collections::BTreeMap<(String, String), (Option<String>, std::time::Instant)>>,
    /// Held while the server is asked, so callers at the same moment share it.
    membership_check: AsyncMutex<()>,
    state: Mutex<State>,
    refresh: AsyncMutex<()>,
    hosted_login: Mutex<Option<(String, String, u64, i64)>>,
    status: watch::Sender<AccountStatus>,
}
#[derive(Clone)]
pub struct Account(Arc<Inner>, Option<(String, String, String)>);

enum Session {
    Fresh(Credential),
    Expired {
        generation: u64,
        saved: SavedSession,
        cancel: CancellationToken,
    },
}

struct LoginPreflight<'a> {
    account: &'a Account,
    generation: u64,
    cancel: CancellationToken,
}

impl Drop for LoginPreflight<'_> {
    fn drop(&mut self) {
        let mut state = lock(&self.account.0.state);
        if state.preflight == Some(self.generation) {
            state.preflight = None;
            self.account.publish(&mut state);
        }
    }
}

#[derive(Deserialize)]
struct TokenResponse {
    access_token: String,
    refresh_token: String,
    user: IdentityUser,
}
#[derive(Deserialize)]
struct IdentityUser {
    id: String,
    email: String,
    first_name: Option<String>,
    last_name: Option<String>,
}

fn lock<T>(value: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    value.lock().unwrap_or_else(|e| e.into_inner())
}
fn now() -> i64 {
    chrono::Utc::now().timestamp()
}
fn profile(user: IdentityUser) -> UserProfile {
    let name = [user.first_name, user.last_name]
        .into_iter()
        .flatten()
        .filter(|v| !v.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    UserProfile {
        id: user.id,
        email: user.email,
        name: (!name.is_empty()).then_some(name),
    }
}
fn claims(token: &str) -> Result<Value, AccountError> {
    let payload = token
        .split('.')
        .nth(1)
        .ok_or(AccountError::InvalidResponse)?;
    let data = URL_SAFE_NO_PAD
        .decode(payload)
        .map_err(|_| AccountError::InvalidResponse)?;
    serde_json::from_slice(&data).map_err(|_| AccountError::InvalidResponse)
}
fn endpoint(value: &str, allow_loopback_http: bool) -> Result<String, AccountError> {
    let url = reqwest::Url::parse(value).map_err(|_| AccountError::InvalidEndpoint)?;
    let local_http = allow_loopback_http
        && url.scheme() == "http"
        && url.host_str().is_some_and(|host| {
            host.trim_start_matches('[')
                .trim_end_matches(']')
                .parse::<std::net::IpAddr>()
                .is_ok_and(|address| address.is_loopback())
        });
    if !(url.scheme() == "https" || local_http)
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || url.path() != "/"
    {
        return Err(AccountError::InvalidEndpoint);
    }
    Ok(value.trim_end_matches('/').into())
}

impl Account {
    /// One actor authority per native device host; profile views share login
    /// revocation while keeping their execution scope immutable.
    pub(crate) fn shared(root: &Path) -> Result<Self, AccountError> {
        static ACCOUNTS: std::sync::OnceLock<
            std::sync::Mutex<std::collections::BTreeMap<PathBuf, std::sync::Weak<Inner>>>,
        > = std::sync::OnceLock::new();
        let mut accounts = ACCOUNTS
            .get_or_init(Default::default)
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(inner) = accounts.get(root).and_then(std::sync::Weak::upgrade) {
            if !lock(&inner.state).retired {
                return Ok(Self(inner, None));
            }
        }
        let account = Self::open(root)?;
        accounts.insert(root.to_path_buf(), Arc::downgrade(&account.0));
        Ok(account)
    }
    #[cfg(test)]
    pub(crate) fn for_workspace(&self, organization: String, membership: String) -> Self {
        let user = self.status().user.map(|user| user.id).unwrap_or_default();
        self.for_workspace_user(organization, membership, user)
    }
    pub(crate) fn for_workspace_user(
        &self,
        organization: String,
        membership: String,
        user: String,
    ) -> Self {
        Self(self.0.clone(), Some((organization, membership, user)))
    }
    pub(crate) fn actor_binding_current(&self) -> bool {
        self.1.as_ref().is_none_or(|(_, _, user)| {
            self.0
                .status
                .borrow()
                .user
                .as_ref()
                .map(|active| active.id.as_str())
                == Some(user.as_str())
        })
    }
    /// The workspace this handle is pinned to, for a profile opened for one
    /// team workspace. `None` follows whatever workspace is selected.
    pub(crate) fn pinned_workspace(&self) -> Option<&str> {
        self.1
            .as_ref()
            .map(|(organization, _, _)| organization.as_str())
    }
    pub(crate) fn unbound(&self) -> Self {
        Self(self.0.clone(), None)
    }
    pub fn open(root: &Path) -> Result<Self, AccountError> {
        let api_url = crate::api_origins::from_env().general;
        let client_id = std::env::var("ZUSE_WORKOS_CLIENT_ID")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| default_client_id(&api_url).into());
        let allow_local_http =
            std::env::var("ZUSE_ALLOW_LOOPBACK_ACCOUNT_HTTP").is_ok_and(|value| value == "1");
        let identity_url = IDENTITY_URL.to_owned();
        #[cfg(feature = "local-acceptance")]
        let identity_url = match std::env::var("ZUSE_LOCAL_DIRECTORY_ORIGIN") {
            Ok(origin) if allow_local_http => {
                for raw in [&origin, &api_url, &crate::api_origins::from_env().cloud] {
                    let url =
                        reqwest::Url::parse(raw).map_err(|_| AccountError::InvalidEndpoint)?;
                    if url.scheme() != "http" || url.host_str() != Some("127.0.0.1") {
                        return Err(AccountError::InvalidEndpoint);
                    }
                }
                endpoint(&origin, true)?
            }
            Ok(_) => return Err(AccountError::InvalidEndpoint),
            Err(_) => identity_url,
        };
        Self::configured(
            root,
            endpoint(&api_url, allow_local_http)?,
            client_id,
            identity_url,
        )
    }

    /// [`Self::open`] with explicit service endpoints (deployments and tests).
    pub fn configured(
        root: &Path,
        api_url: String,
        client_id: String,
        identity_url: String,
    ) -> Result<Self, AccountError> {
        Self::with_storage(
            Some(root.join("account").join("session.json")),
            api_url,
            client_id,
            identity_url,
        )
    }

    /// An isolated hosted-browser account. Refresh credentials remain in server
    /// memory; this never loads a desktop session or writes a profile/cache.
    pub fn ephemeral(api_url: &str, client_id: &str) -> Result<Self, AccountError> {
        if client_id.trim().is_empty() {
            return Err(AccountError::InvalidEndpoint);
        }
        Self::with_storage(
            None,
            endpoint(api_url, false)?,
            client_id.into(),
            IDENTITY_URL.into(),
        )
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn ephemeral_fixture(
        api_url: &str,
        identity_url: &str,
        client_id: &str,
    ) -> Result<Self, AccountError> {
        fn fixture_endpoint(value: &str) -> Result<String, AccountError> {
            let url = reqwest::Url::parse(value).map_err(|_| AccountError::InvalidEndpoint)?;
            if url.scheme() == "http"
                && url.host_str().is_some_and(|host| {
                    host.parse::<std::net::IpAddr>()
                        .is_ok_and(|ip| ip.is_loopback())
                })
                && url.username().is_empty()
                && url.password().is_none()
                && url.path() == "/"
                && url.query().is_none()
                && url.fragment().is_none()
            {
                Ok(value.trim_end_matches('/').into())
            } else {
                endpoint(value, false)
            }
        }
        if client_id.trim().is_empty() {
            return Err(AccountError::InvalidEndpoint);
        }
        Self::with_storage(
            None,
            fixture_endpoint(api_url)?,
            client_id.into(),
            fixture_endpoint(identity_url)?,
        )
    }

    fn with_storage(
        store: Option<PathBuf>,
        api_url: String,
        client_id: String,
        identity_url: String,
    ) -> Result<Self, AccountError> {
        // A damaged cloud session must not prevent local agent work.
        let loaded = store.as_ref().map(std::fs::read).transpose();
        let (saved, storage_error) = match loaded {
            Ok(None) => (None, None),
            Ok(Some(bytes)) => match serde_json::from_slice::<Option<SavedSession>>(&bytes) {
                Ok(saved) => (saved, None),
                Err(_) => (None, Some(AccountError::Storage.to_string())),
            },
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => (None, None),
            Err(_) => (None, Some(AccountError::Storage.to_string())),
        };
        let initial = AccountStatus {
            user: saved.as_ref().map(|s| s.user.clone()),
            error: storage_error.clone(),
            ..Default::default()
        };
        let (status, _) = watch::channel(initial);
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(20))
            .build()
            .map_err(|_| AccountError::Unavailable)?;
        let workspaces = store
            .as_ref()
            .and_then(|path| path.parent())
            .and_then(|dir| std::fs::read(dir.join("workspaces.json")).ok())
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        let memberships = store
            .as_ref()
            .and_then(|path| path.parent())
            .and_then(|dir| std::fs::read(dir.join("workspace-memberships.json")).ok())
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        Ok(Self(
            Arc::new(Inner {
                host_owned: std::sync::atomic::AtomicBool::new(false),
                memberships: Mutex::new(memberships),
                membership_checks: Mutex::default(),
                membership_check: AsyncMutex::new(()),
                http,
                client_id,
                identity_url,
                api_url,
                store,
                workspaces: Mutex::new(workspaces),
                state: Mutex::new(State {
                    retired: false,
                    generation: 0,
                    saved,
                    access: None,
                    login: None,
                    error: storage_error,
                    login_cancel: CancellationToken::new(),
                    preflight: None,
                    session_cancel: CancellationToken::new(),
                    website_cancel: CancellationToken::new(),
                    receipt_cancel: CancellationToken::new(),
                    retry_after: 0,
                }),
                refresh: AsyncMutex::new(()),
                hosted_login: Mutex::new(None),
                status,
            }),
            None,
        ))
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn fixture_signed_in(root: &Path, api_url: String, subject: &str) -> Self {
        let account = Self::configured(
            root,
            api_url,
            "fixture-client".into(),
            "http://127.0.0.1:1".into(),
        )
        .unwrap();
        account.fixture_install(subject);
        account
    }
    /// The saved access token ran out (a machine that slept past it): the
    /// next credential has to refresh.
    #[cfg(test)]
    pub(crate) fn fixture_expire_access(&self) {
        if let Some(access) = &mut lock(&self.0.state).access {
            access.expires_at = now();
        }
    }
    #[cfg(any(test, feature = "test-support"))]
    pub fn fixture_install(&self, subject: &str) {
        let payload = URL_SAFE_NO_PAD
            .encode(serde_json::to_vec(&json!({"sub":subject,"exp":now()+3600})).unwrap());
        let generation = lock(&self.0.state).generation;
        self.install(
            TokenResponse {
                access_token: format!("fixture.{payload}.signature"),
                refresh_token: format!("refresh-{subject}"),
                user: IdentityUser {
                    id: subject.into(),
                    email: format!("{subject}@example.test"),
                    first_name: None,
                    last_name: None,
                },
            },
            generation,
            None,
        )
        .unwrap();
    }

    /// The desktop release gate signs the account the embedded engine shares
    /// at `root` in with an access token minted outside this process: the
    /// staging owner's session stays on the staging host and never reaches
    /// CI. The gate installs a fresh token again before this one runs out;
    /// nothing here can refresh it.
    #[cfg(feature = "test-support")]
    pub fn release_gate_sign_in(root: &Path, access_token: String) -> Result<Self, AccountError> {
        let account = Self::shared(root)?;
        account.release_gate_install(access_token)?;
        Ok(account)
    }

    /// Replace the release gate's access token, keeping the same subject.
    #[cfg(feature = "test-support")]
    pub fn release_gate_install(&self, access_token: String) -> Result<(), AccountError> {
        let subject = claims(&access_token)?["sub"]
            .as_str()
            .ok_or(AccountError::InvalidResponse)?
            .to_owned();
        let (generation, signed_in) = {
            let state = lock(&self.0.state);
            let signed_in = state.saved.as_ref().map(|saved| saved.user.id.clone());
            (state.generation, signed_in)
        };
        self.install(
            TokenResponse {
                access_token,
                refresh_token: "release-gate".into(),
                user: IdentityUser {
                    id: subject,
                    email: String::new(),
                    first_name: Some("Release".into()),
                    last_name: Some("gate".into()),
                },
            },
            generation,
            signed_in.as_deref(),
        )
    }

    /// The workspace the signed-in account works in. Never empty while signed
    /// in: with nothing saved it is the account's legacy personal workspace
    /// (docs/adr/0001). `None` only when signed out.
    pub fn selected_workspace_id(&self) -> Option<WorkspaceId> {
        if let Some((organization, _, _)) = &self.1 {
            return Some(WorkspaceId::Organization(organization.clone()));
        }
        let user = self.status().user?;
        Some(
            lock(&self.0.workspaces)
                .get(&user.id)
                .and_then(|saved| WorkspaceId::parse(saved))
                .unwrap_or(WorkspaceId::LegacyPersonal),
        )
    }
    /// The selected organization; `None` in the legacy personal workspace,
    /// which cloud requests address as `personal`, and when signed out.
    pub fn selected_workspace(&self) -> Option<String> {
        self.selected_workspace_id()?
            .organization_id()
            .map(str::to_owned)
    }
    pub fn selected_membership(&self) -> Option<String> {
        if let Some((_, membership, _)) = &self.1 {
            return Some(membership.clone());
        }
        let user = self.status().user?;
        let org = self.selected_workspace()?;
        lock(&self.0.memberships).get(&user.id)?.get(&org).cloned()
    }
    pub async fn current_workspace_membership(
        &self,
        organization: &str,
    ) -> Result<String, AccountError> {
        let credential = self.credential().await?;
        let key = (credential.subject.clone(), organization.to_owned());
        self.shared_membership_check(
            key,
            self.workspace_membership(&credential, organization, true),
        )
        .await
    }
    /// The last answer while it is fresh, or else `ask`. Of callers waiting
    /// together one asks, and the others take what it got.
    async fn shared_membership_check(
        &self,
        key: (String, String),
        ask: impl Future<Output = Result<String, AccountError>>,
    ) -> Result<String, AccountError> {
        let known = |since: std::time::Instant| {
            let checks = lock(&self.0.membership_checks);
            let (answer, checked) = checks.get(&key)?;
            match answer {
                Some(membership) if checked.elapsed() < MEMBERSHIP_CHECK_TTL => {
                    Some(Ok(membership.clone()))
                }
                None if *checked >= since => Some(Err(AccountError::Unavailable)),
                _ => None,
            }
        };
        let since = std::time::Instant::now();
        if let Some(known) = known(since) {
            return known;
        }
        let _asking = self.0.membership_check.lock().await;
        if let Some(known) = known(since) {
            return known;
        }
        let answer = ask.await;
        let mut checks = lock(&self.0.membership_checks);
        match &answer {
            Ok(membership) => {
                checks.insert(key, (Some(membership.clone()), std::time::Instant::now()));
            }
            Err(AccountError::Unavailable | AccountError::InvalidResponse) => {
                checks.insert(key, (None, std::time::Instant::now()));
            }
            Err(_) => {
                checks.remove(&key);
            }
        }
        answer
    }
    async fn workspace_membership(
        &self,
        credential: &Credential,
        organization: &str,
        require_content: bool,
    ) -> Result<String, AccountError> {
        let origin = endpoint(&crate::api_origins::from_env().cloud, true)?;
        let response = self
            .0
            .http
            .get(format!("{}/v1/workspaces", origin.trim_end_matches('/')))
            .bearer_auth(&credential.access_token)
            .send()
            .await
            .map_err(|_| AccountError::Unavailable)?;
        membership_http_status(response.status())?;
        let value: serde_json::Value = response
            .json()
            .await
            .map_err(|_| AccountError::InvalidResponse)?;
        if self.status().user.as_ref().map(|u| u.id.as_str()) != Some(&credential.subject) {
            return Err(AccountError::Changed);
        }
        content_membership_from_response(&value, organization, require_content)
    }
    /// The signed-in account and its membership in `workspace`. An
    /// organization's membership is checked with the server; the legacy
    /// personal workspace is the account's own and needs no network.
    pub(crate) async fn prepare_workspace_selection(
        &self,
        workspace: &WorkspaceId,
    ) -> Result<(String, Option<String>), AccountError> {
        match workspace {
            WorkspaceId::LegacyPersonal => {
                let user = self.status().user.ok_or(AccountError::Changed)?;
                Ok((user.id, None))
            }
            WorkspaceId::Organization(organization) => {
                // Someone who joined again has another membership: the views
                // opened now ask, whatever the last answer was.
                lock(&self.0.membership_checks).retain(|(_, checked), _| checked != organization);
                // A workspace this account has opened before switches from its
                // saved membership receipt, as startup does. The server check
                // runs in the background; the profile's content-access watch
                // revokes the view within seconds when the membership changed.
                if let Some((user, membership)) = self.cached_membership(organization) {
                    tracing::info!(
                        organization,
                        "workspace switch: using saved membership, revalidating in background"
                    );
                    self.revalidate_membership_in_background(
                        user.clone(),
                        organization,
                        &membership,
                    );
                    return Ok((user, Some(membership)));
                }
                let started = std::time::Instant::now();
                let credential = self.credential().await?;
                let membership = self
                    .workspace_membership(&credential, organization, false)
                    .await?;
                tracing::info!(
                    organization,
                    ms = started.elapsed().as_millis() as u64,
                    "workspace switch: membership verified with the server"
                );
                Ok((credential.subject, Some(membership)))
            }
        }
    }
    /// The signed-in user and the membership receipt saved for `organization`.
    fn cached_membership(&self, organization: &str) -> Option<(String, String)> {
        let user = self.status().user?.id;
        let membership = lock(&self.0.memberships)
            .get(&user)?
            .get(organization)?
            .clone();
        Some((user, membership))
    }
    /// Check a saved membership with the server without holding up the
    /// switch. A changed membership replaces the saved receipt; a denied one
    /// is forgotten, so the next selection verifies with the server first.
    fn revalidate_membership_in_background(&self, user: String, organization: &str, saved: &str) {
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let account = self.clone();
        let organization = organization.to_owned();
        let saved = saved.to_owned();
        runtime.spawn(async move {
            let started = std::time::Instant::now();
            let current = match account.credential().await {
                Ok(credential) if credential.subject == user => {
                    account
                        .workspace_membership(&credential, &organization, false)
                        .await
                }
                Ok(_) => return,
                Err(error) => Err(error),
            };
            let replacement = match current {
                Ok(current) if current == saved => None,
                Ok(current) => Some(Some(current)),
                Err(AccountError::Denied) => Some(None),
                // Offline or a server error: keep the receipt.
                Err(_) => None,
            };
            tracing::info!(
                organization,
                ms = started.elapsed().as_millis() as u64,
                changed = replacement.is_some(),
                "workspace switch: background membership check finished"
            );
            if let Some(replacement) = replacement {
                account.replace_saved_membership(&user, &organization, replacement);
            }
        });
    }
    fn replace_saved_membership(&self, user: &str, organization: &str, membership: Option<String>) {
        let mut memberships = lock(&self.0.memberships);
        let mut next = memberships.clone();
        let entry = next.entry(user.to_owned()).or_default();
        match membership {
            Some(membership) => entry.insert(organization.to_owned(), membership),
            None => entry.remove(organization),
        };
        if let Some(path) = self.0.store.as_ref().and_then(|path| path.parent())
            && let Err(error) = persist(&path.join("workspace-memberships.json"), &next)
        {
            tracing::warn!(?error, "could not save the checked workspace membership");
            return;
        }
        *memberships = next;
    }
    /// Validate fresh membership before publishing or persisting native
    /// selection. `workspace` is `personal` or an organization id.
    pub async fn select_workspace(&self, workspace: &str) -> Result<(), AccountError> {
        let workspace = WorkspaceId::parse(workspace).ok_or(AccountError::Unavailable)?;
        let (subject, membership) = self.prepare_workspace_selection(&workspace).await?;
        self.publish_workspace_selection(&subject, &workspace, membership.as_deref())
    }
    #[cfg(test)]
    fn publish_workspace(&self, subject: &str, organization: &str) -> Result<(), AccountError> {
        self.publish_workspace_membership(subject, organization, "test-membership")
    }
    #[cfg(test)]
    pub(crate) fn publish_workspace_membership(
        &self,
        subject: &str,
        organization: &str,
        membership: &str,
    ) -> Result<(), AccountError> {
        self.publish_workspace_selection(
            subject,
            &WorkspaceId::Organization(organization.to_owned()),
            Some(membership),
        )
    }
    /// Save `subject`'s selected workspace, with its membership when it is
    /// an organization.
    pub(crate) fn publish_workspace_selection(
        &self,
        subject: &str,
        workspace: &WorkspaceId,
        membership: Option<&str>,
    ) -> Result<(), AccountError> {
        let state = lock(&self.0.state);
        if state.saved.as_ref().map(|saved| saved.user.id.as_str()) != Some(subject) {
            return Err(AccountError::Changed);
        }
        if let (Some(organization), Some(membership)) = (workspace.organization_id(), membership) {
            let mut memberships = lock(&self.0.memberships);
            let mut next_memberships = memberships.clone();
            next_memberships
                .entry(subject.to_owned())
                .or_default()
                .insert(organization.to_owned(), membership.to_owned());
            if let Some(path) = self.0.store.as_ref().and_then(|path| path.parent()) {
                persist(&path.join("workspace-memberships.json"), &next_memberships)?;
            }
            *memberships = next_memberships;
        }
        let mut selections = lock(&self.0.workspaces);
        let mut next = selections.clone();
        // Saved as older builds read it: an organization by bare id, and the
        // legacy personal workspace as no entry, which is also the default.
        match workspace.organization_id() {
            Some(organization) => next.insert(subject.to_owned(), organization.to_owned()),
            None => next.remove(subject),
        };
        if let Some(path) = self.0.store.as_ref().and_then(|path| path.parent()) {
            persist(&path.join("workspaces.json"), &next)?;
        }
        *selections = next;
        // Selection changes foreground UI ownership, not actor identity.
        // Retained execution keeps its captured profile and actor lifetime.
        drop(selections);
        drop(state);
        self.0.status.send_modify(|_| {});
        Ok(())
    }
    pub fn api_url(&self) -> &str {
        &self.0.api_url
    }
    pub fn watch(&self) -> watch::Receiver<AccountStatus> {
        self.0.status.subscribe()
    }
    pub(crate) fn website_session(
        &self,
    ) -> Option<(Option<String>, CancellationToken, CancellationToken)> {
        let state = lock(&self.0.state);
        if state.retired
            || state.preflight.is_some()
            || state.login.is_some()
            || !self.actor_binding_current()
        {
            return None;
        }
        Some((
            state.saved.as_ref().map(|s| s.user.id.clone()),
            state.website_cancel.clone(),
            state.receipt_cancel.clone(),
        ))
    }
    pub fn status(&self) -> AccountStatus {
        self.0.status.borrow().clone()
    }
    pub fn session_cancellation(&self) -> CancellationToken {
        lock(&self.0.state).session_cancel.clone()
    }

    fn publish(&self, state: &mut State) {
        if state.preflight != Some(state.generation) {
            state.preflight = None;
        }
        let changed = self.0.status.borrow().user.as_ref().map(|u| &u.id)
            != state.saved.as_ref().map(|s| &s.user.id);
        if state.retired || changed {
            std::mem::take(&mut state.receipt_cancel).cancel();
        }
        if state.retired || state.preflight.is_some() || state.login.is_some() || changed {
            std::mem::take(&mut state.website_cancel).cancel();
        }
        self.0.status.send_replace(AccountStatus {
            user: state.saved.as_ref().map(|s| s.user.clone()),
            login: state.login.clone(),
            error: state.error.clone(),
        });
    }

    /// Retire any sign-in in flight and open a new attempt.
    fn begin_login(&self) -> Result<LoginPreflight<'_>, AccountError> {
        let mut state = lock(&self.0.state);
        if state.retired {
            return Err(AccountError::Changed);
        }
        state.generation = state.generation.wrapping_add(1);
        state.login_cancel.cancel();
        state.login_cancel = CancellationToken::new();
        state.login = None;
        state.preflight = Some(state.generation);
        state.error = None;
        self.publish(&mut state);
        Ok(LoginPreflight {
            account: self,
            generation: state.generation,
            cancel: state.login_cancel.clone(),
        })
    }

    /// Publish an attempt's progress unless a newer attempt replaced it.
    fn show_login(&self, generation: u64, progress: &LoginProgress) -> Result<(), AccountError> {
        let mut state = lock(&self.0.state);
        if state.retired || state.generation != generation {
            return Err(AccountError::Cancelled);
        }
        state.preflight = None;
        state.login = Some(progress.clone());
        self.publish(&mut state);
        Ok(())
    }

    /// Finish an attempt in the background; failures surface on the status.
    fn complete_login(
        &self,
        generation: u64,
        completion: impl std::future::Future<Output = Result<(), AccountError>> + Send + 'static,
    ) {
        let account = self.clone();
        tokio::spawn(async move {
            if let Err(error) = completion.await {
                let mut state = lock(&account.0.state);
                if state.generation == generation {
                    state.login = None;
                    if !matches!(error, AccountError::Cancelled) {
                        state.error = Some(error.to_string());
                    }
                    account.publish(&mut state);
                }
            }
        });
    }

    /// Start an isolated hosted login. The redirect is fixed to the configured
    /// API origin; the PKCE verifier never leaves this account's server memory.
    pub fn hosted_sign_in(&self) -> Result<LoginProgress, AccountError> {
        if self.0.store.is_some() {
            return Err(AccountError::InvalidEndpoint);
        }
        let attempt = self.begin_login()?;
        let generation = attempt.generation;
        let expected_state = uuid::Uuid::new_v4().simple().to_string();
        let verifier = {
            use rand_core::RngCore;
            let mut bytes = [0u8; 32];
            rand_core::OsRng.fill_bytes(&mut bytes);
            URL_SAFE_NO_PAD.encode(bytes)
        };
        let challenge = {
            use sha2::Digest;
            URL_SAFE_NO_PAD.encode(sha2::Sha256::digest(verifier.as_bytes()))
        };
        let redirect_uri = format!("{}/app/", self.0.api_url);
        let url = reqwest::Url::parse_with_params(
            &format!("{}/user_management/authorize", self.0.identity_url),
            [
                ("response_type", "code"),
                ("client_id", self.0.client_id.as_str()),
                ("redirect_uri", redirect_uri.as_str()),
                ("provider", "authkit"),
                ("state", expected_state.as_str()),
                ("code_challenge", challenge.as_str()),
                ("code_challenge_method", "S256"),
            ],
        )
        .map_err(|_| AccountError::InvalidEndpoint)?;
        let progress = LoginProgress {
            url: url.into(),
            expires_at: now() + BROWSER_SIGN_IN_SECS,
        };
        *lock(&self.0.hosted_login) =
            Some((expected_state, verifier, generation, progress.expires_at));
        self.show_login(generation, &progress)?;
        Ok(progress)
    }

    /// Complete only this browser session's pending login, once. A mismatched
    /// state cannot consume another browser's attempt or redeem its code.
    pub async fn hosted_callback(
        &self,
        code: &str,
        received_state: &str,
    ) -> Result<(), AccountError> {
        if code.is_empty() || code.len() > 8192 || received_state.len() > 128 {
            return Err(AccountError::InvalidResponse);
        }
        let (_, verifier, generation, _) = {
            let mut pending = lock(&self.0.hosted_login);
            let Some((expected, _, _, expires)) = pending.as_ref() else {
                return Err(AccountError::Cancelled);
            };
            if expected != received_state || *expires <= now() {
                return Err(AccountError::Cancelled);
            }
            pending.take().ok_or(AccountError::Cancelled)?
        };
        let result = self.redeem(code, &verifier, generation).await;
        if let Err(error) = &result {
            let mut state = lock(&self.0.state);
            if state.generation == generation {
                state.login = None;
                state.error = Some(error.to_string());
                self.publish(&mut state);
            }
        }
        result
    }

    /// Sign in through this machine's browser: AuthKit redirects to a loopback
    /// callback and the code is redeemed with PKCE, so there is no code to
    /// confirm. Only for clients on the engine's own machine.
    pub async fn sign_in_in_browser(&self) -> Result<LoginProgress, AccountError> {
        let attempt = self.begin_login()?;
        let generation = attempt.generation;
        let cancel = attempt.cancel.clone();
        let listener = match tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).await
        {
            Ok(listener) => listener,
            Err(error) => {
                tracing::warn!(%error, "account: loopback sign-in callback unavailable");
                return Err(AccountError::CallbackUnavailable);
            }
        };
        let port = listener
            .local_addr()
            .map_err(|_| AccountError::Unavailable)?
            .port();
        let redirect_uri = format!("http://127.0.0.1:{port}/callback");
        let expected_state = uuid::Uuid::new_v4().simple().to_string();
        let verifier = {
            use rand_core::RngCore;
            let mut bytes = [0u8; 32];
            rand_core::OsRng.fill_bytes(&mut bytes);
            URL_SAFE_NO_PAD.encode(bytes)
        };
        let challenge = {
            use sha2::Digest;
            URL_SAFE_NO_PAD.encode(sha2::Sha256::digest(verifier.as_bytes()))
        };
        let url = reqwest::Url::parse_with_params(
            &format!("{}/user_management/authorize", self.0.identity_url),
            [
                ("response_type", "code"),
                ("client_id", self.0.client_id.as_str()),
                ("redirect_uri", redirect_uri.as_str()),
                ("provider", "authkit"),
                ("state", expected_state.as_str()),
                ("code_challenge", challenge.as_str()),
                ("code_challenge_method", "S256"),
            ],
        )
        .map_err(|_| AccountError::InvalidEndpoint)?;
        let rejected = tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err(AccountError::Cancelled),
            rejected = crate::auth::loopback_redirect_rejected(url.as_str()) => rejected,
        };
        if rejected {
            tracing::warn!("account: identity provider rejected the loopback redirect");
            // Surface it on the account status too, so the app shows the cause.
            self.complete_login(generation, async { Err(AccountError::RedirectRejected) });
            return Err(AccountError::RedirectRejected);
        }
        let progress = LoginProgress {
            url: url.into(),
            expires_at: now() + BROWSER_SIGN_IN_SECS,
        };
        self.show_login(generation, &progress)?;
        let callback = BrowserCallback {
            port,
            state: expected_state,
            verifier,
        };
        let account = self.clone();
        self.complete_login(generation, async move {
            account
                .await_callback(listener, callback, generation, cancel)
                .await
        });
        Ok(progress)
    }

    /// Sign in a computer without a browser: another device opens the
    /// returned address and approves the code. The future completes the
    /// sign-in (OAuth device authorization) and saves the session.
    pub async fn sign_in_with_code(
        &self,
    ) -> Result<
        (
            SignInCode,
            impl std::future::Future<Output = Result<(), AccountError>> + Send + 'static,
        ),
        AccountError,
    > {
        if self.0.store.is_none() {
            return Err(AccountError::BrowserRequired);
        }
        let attempt = self.begin_login()?;
        let generation = attempt.generation;
        let cancel = attempt.cancel.clone();
        let response = self
            .0
            .http
            .post(format!(
                "{}/user_management/authorize/device",
                self.0.identity_url
            ))
            .form(&[("client_id", self.0.client_id.as_str())])
            .send()
            .await
            .map_err(|_| AccountError::Unavailable)?;
        let success = response.status().is_success();
        let body = read_json(response).await?;
        if !success {
            return Err(AccountError::Unavailable);
        }
        #[derive(Deserialize)]
        struct Grant {
            device_code: String,
            user_code: String,
            verification_uri: Option<String>,
            verification_uri_complete: Option<String>,
            expires_in: i64,
            interval: Option<u64>,
        }
        let grant: Grant =
            serde_json::from_value(body).map_err(|_| AccountError::InvalidResponse)?;
        let address = grant
            .verification_uri_complete
            .or(grant.verification_uri)
            .filter(|uri| {
                uri.len() <= 4096
                    && reqwest::Url::parse(uri).is_ok_and(|url| {
                        url.scheme() == "https"
                            && url.host_str().is_some()
                            && url.username().is_empty()
                            && url.password().is_none()
                    })
            })
            .ok_or(AccountError::InvalidResponse)?;
        if grant.device_code.is_empty()
            || grant.user_code.is_empty()
            || grant.user_code.len() > 64
            || !(1..=3600).contains(&grant.expires_in)
        {
            return Err(AccountError::InvalidResponse);
        }
        let code = SignInCode {
            user_code: grant.user_code,
            verification_uri: address.clone(),
            expires_at: now() + grant.expires_in,
        };
        self.show_login(
            generation,
            &LoginProgress {
                url: address,
                expires_at: code.expires_at,
            },
        )?;
        let account = self.clone();
        let interval = Duration::from_secs(grant.interval.unwrap_or(5).clamp(1, 60));
        let deadline = tokio::time::Instant::now() + Duration::from_secs(grant.expires_in as u64);
        let device_code = grant.device_code;
        let completion = async move {
            let result = account
                .poll_device_code(&device_code, interval, deadline, generation, cancel)
                .await;
            if let Err(error) = &result {
                let mut state = lock(&account.0.state);
                if state.generation == generation {
                    state.login = None;
                    if !matches!(error, AccountError::Cancelled) {
                        state.error = Some(error.to_string());
                    }
                    account.publish(&mut state);
                }
            }
            result
        };
        Ok((code, completion))
    }

    async fn poll_device_code(
        &self,
        device_code: &str,
        mut interval: Duration,
        deadline: tokio::time::Instant,
        generation: u64,
        cancel: CancellationToken,
    ) -> Result<(), AccountError> {
        loop {
            tokio::select! {
                _ = cancel.cancelled() => return Err(AccountError::Cancelled),
                _ = tokio::time::sleep(interval) => {}
            }
            if tokio::time::Instant::now() >= deadline {
                return Err(AccountError::Expired);
            }
            let response = self
                .0
                .http
                .post(format!(
                    "{}/user_management/authenticate",
                    self.0.identity_url
                ))
                .form(&[
                    ("client_id", self.0.client_id.as_str()),
                    ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
                    ("device_code", device_code),
                ])
                .send()
                .await;
            // A dropped poll is retried at the next interval.
            let Ok(response) = response else { continue };
            let success = response.status().is_success();
            let Ok(body) = read_json(response).await else {
                continue;
            };
            if success {
                let tokens: TokenResponse =
                    serde_json::from_value(body).map_err(|_| AccountError::InvalidResponse)?;
                return self.install(tokens, generation, None);
            }
            match body["error"].as_str() {
                Some("authorization_pending") => {}
                Some("slow_down") => {
                    interval = (interval + Duration::from_secs(5)).min(Duration::from_secs(60))
                }
                Some("access_denied") => return Err(AccountError::Denied),
                Some("expired_token") => return Err(AccountError::Expired),
                _ => return Err(AccountError::Unavailable),
            }
        }
    }

    async fn await_callback(
        &self,
        listener: tokio::net::TcpListener,
        callback: BrowserCallback,
        generation: u64,
        cancel: CancellationToken,
    ) -> Result<(), AccountError> {
        let deadline =
            tokio::time::Instant::now() + Duration::from_secs(BROWSER_SIGN_IN_SECS as u64);
        loop {
            let mut stream = tokio::select! {
                _ = cancel.cancelled() => return Err(AccountError::Cancelled),
                _ = tokio::time::sleep_until(deadline) => return Err(AccountError::Expired),
                accepted = listener.accept() => match accepted {
                    Ok((stream, _)) => stream,
                    Err(_) => continue,
                },
            };
            let Some(request) = read_request_head(&mut stream).await else {
                continue;
            };
            let outcome = match callback.parse(&request) {
                CallbackRequest::Ignored(status, message) => {
                    let html = if status.starts_with("404") {
                        zuse_browser_page::message("Nothing here", message)
                    } else {
                        zuse_browser_page::sign_in(Outcome::Failure, Some(message))
                    };
                    respond(&mut stream, status, &html).await;
                    continue;
                }
                CallbackRequest::Denied => Err(AccountError::Denied),
                CallbackRequest::Code(code) => tokio::select! {
                    _ = cancel.cancelled() => Err(AccountError::Cancelled),
                    result = self.redeem(&code, &callback.verifier, generation) => result,
                },
            };
            let (status, html) = match &outcome {
                Ok(()) => ("200 OK", zuse_browser_page::sign_in(Outcome::Success, None)),
                Err(AccountError::Denied) => (
                    "200 OK",
                    zuse_browser_page::sign_in(
                        Outcome::Failure,
                        Some("Sign-in was denied. Return to Zuse to try again."),
                    ),
                ),
                Err(_) => (
                    "502 Bad Gateway",
                    zuse_browser_page::sign_in(
                        Outcome::Failure,
                        Some("Sign-in could not be completed. Return to Zuse and retry."),
                    ),
                ),
            };
            respond(&mut stream, status, &html).await;
            return outcome;
        }
    }

    /// Redeem an authorization code from the browser redirect.
    async fn redeem(
        &self,
        code: &str,
        verifier: &str,
        generation: u64,
    ) -> Result<(), AccountError> {
        let response = self
            .0
            .http
            .post(format!(
                "{}/user_management/authenticate",
                self.0.identity_url
            ))
            .json(&json!({
                "client_id": self.0.client_id,
                "grant_type": "authorization_code",
                "code": code,
                "code_verifier": verifier,
            }))
            .send()
            .await
            .map_err(|_| AccountError::Unavailable)?;
        let success = response.status().is_success();
        let body = read_json(response).await?;
        if !success {
            return Err(AccountError::Unavailable);
        }
        let tokens: TokenResponse =
            serde_json::from_value(body).map_err(|_| AccountError::InvalidResponse)?;
        self.install(tokens, generation, None)
    }

    fn install(
        &self,
        tokens: TokenResponse,
        generation: u64,
        expected_subject: Option<&str>,
    ) -> Result<(), AccountError> {
        let user = profile(tokens.user);
        let payload = claims(&tokens.access_token)?;
        let expires_at = payload["exp"]
            .as_i64()
            .filter(|at| *at > now())
            .ok_or(AccountError::InvalidResponse)?;
        if user.id.is_empty()
            || tokens.refresh_token.is_empty()
            || payload["sub"].as_str() != Some(user.id.as_str())
        {
            return Err(AccountError::InvalidResponse);
        }
        if expected_subject.is_some_and(|subject| subject != user.id) {
            return Err(AccountError::Changed);
        }
        let mut state = lock(&self.0.state);
        if state.retired || state.generation != generation {
            return Err(AccountError::Changed);
        }
        let saved = SavedSession {
            user,
            refresh_token: tokens.refresh_token,
        };
        self.persist(&saved)?;
        if state.saved.as_ref().map(|session| session.user.id.as_str())
            != Some(saved.user.id.as_str())
        {
            state.session_cancel.cancel();
            state.session_cancel = CancellationToken::new();
        }
        state.saved = Some(saved);
        state.access = Some(Access {
            token: tokens.access_token,
            expires_at,
        });
        if expected_subject.is_none() {
            // Retire refreshes that began while interactive sign-in was pending.
            state.generation = state.generation.wrapping_add(1);
            state.login_cancel.cancel();
            state.login = None;
        }
        state.error = None;
        state.retry_after = 0;
        self.publish(&mut state);
        Ok(())
    }

    pub async fn credential(&self) -> Result<Credential, AccountError> {
        if let Session::Fresh(credential) = self.session()? {
            return Ok(credential);
        }
        // A caller may go away (a Stop, a time limit) after the service has
        // rotated the refresh token. The renewal finishes and saves it anyway.
        let account = self.clone();
        tokio::spawn(async move { account.renew().await })
            .await
            .map_err(|_| AccountError::Unavailable)?
    }

    /// The signed-in session, if it may be used or renewed now.
    fn session(&self) -> Result<Session, AccountError> {
        if !self.actor_binding_current() {
            return Err(AccountError::Changed);
        }
        let state = lock(&self.0.state);
        if state.retired {
            return Err(AccountError::Changed);
        }
        let saved = state.saved.clone().ok_or(AccountError::SignedOut)?;
        if self
            .1
            .as_ref()
            .is_some_and(|(_, _, user)| user != &saved.user.id)
        {
            return Err(AccountError::Changed);
        }
        if let Some(access) = &state.access {
            if access.expires_at > now() + 30 {
                return Ok(Session::Fresh(Credential {
                    subject: saved.user.id,
                    access_token: access.token.clone(),
                }));
            }
        }
        if state.retry_after > now() {
            return Err(AccountError::Unavailable);
        }
        Ok(Session::Expired {
            generation: state.generation,
            saved,
            cancel: state.session_cancel.clone(),
        })
    }

    async fn renew(&self) -> Result<Credential, AccountError> {
        let _gate = self.0.refresh.lock().await;
        let (generation, saved, cancel) = match self.session()? {
            Session::Fresh(credential) => return Ok(credential),
            Session::Expired {
                generation,
                saved,
                cancel,
            } => (generation, saved, cancel),
        };
        let response = tokio::select! {
            _=cancel.cancelled()=>return Err(AccountError::Changed),
            response=self.0.http.post(format!("{}/user_management/authenticate",self.0.identity_url))
                .json(&json!({"client_id":self.0.client_id,"grant_type":"refresh_token","refresh_token":saved.refresh_token})).send()=>response,
        };
        let response = match response {
            Ok(response) => response,
            Err(_) => {
                self.cooldown(generation);
                return Err(AccountError::Unavailable);
            }
        };
        let status = response.status();
        let body = match read_json(response).await {
            Ok(body) => body,
            Err(error) => {
                self.cooldown(generation);
                return Err(error);
            }
        };
        if !status.is_success() {
            if matches!(
                body["error"].as_str().or_else(|| body["code"].as_str()),
                Some("invalid_grant")
            ) {
                let mut state = lock(&self.0.state);
                if state.generation == generation {
                    state.generation = state.generation.wrapping_add(1);
                    state.session_cancel.cancel();
                    state.login_cancel.cancel();
                    state.login = None;
                    state.saved = None;
                    state.access = None;
                    state.error = Some("Your Zuse sign-in expired. Sign in again.".into());
                    if self.persist(&Value::Null).is_err() {
                        state.error = Some(AccountError::Storage.to_string());
                    }
                    self.publish(&mut state);
                }
                return Err(AccountError::SignedOut);
            }
            self.cooldown(generation);
            return Err(AccountError::Unavailable);
        }
        let tokens: TokenResponse = serde_json::from_value(body).map_err(|_| {
            self.cooldown(generation);
            AccountError::InvalidResponse
        })?;
        self.install(tokens, generation, Some(&saved.user.id))
            .inspect_err(|_| self.cooldown(generation))?;
        let state = lock(&self.0.state);
        if state.retired || state.generation != generation {
            return Err(AccountError::Changed);
        }
        let saved = state.saved.as_ref().ok_or(AccountError::SignedOut)?;
        let access = state.access.as_ref().ok_or(AccountError::SignedOut)?;
        Ok(Credential {
            subject: saved.user.id.clone(),
            access_token: access.token.clone(),
        })
    }

    fn cooldown(&self, generation: u64) {
        let mut state = lock(&self.0.state);
        if state.generation == generation {
            state.retry_after = now() + 5;
            state.error = Some(AccountError::Unavailable.to_string());
            self.publish(&mut state);
        }
    }

    /// Revoke a retired runtime without deleting the account saved for next boot.
    pub(crate) fn join_runtime_host(&self) {
        self.0
            .host_owned
            .store(true, std::sync::atomic::Ordering::Release);
    }
    pub fn retire(&self) {
        if self.0.host_owned.load(std::sync::atomic::Ordering::Acquire) {
            return;
        }
        self.retire_actor();
    }
    pub(crate) fn retire_actor(&self) {
        *lock(&self.0.hosted_login) = None;
        let mut state = lock(&self.0.state);
        state.retired = true;
        state.generation = state.generation.wrapping_add(1);
        state.login_cancel.cancel();
        state.session_cancel.cancel();
        state.login = None;
        state.access = None;
        state.saved = None;
        self.publish(&mut state);
    }

    fn persist(&self, value: &impl Serialize) -> Result<(), AccountError> {
        match &self.0.store {
            Some(path) => persist(path, value),
            None => Ok(()),
        }
    }
    pub fn sign_out(&self) -> Result<(), AccountError> {
        *lock(&self.0.hosted_login) = None;
        let mut state = lock(&self.0.state);
        if self.1.as_ref().is_some_and(|(_, _, user)| {
            state.saved.as_ref().map(|saved| saved.user.id.as_str()) != Some(user.as_str())
        }) {
            return Err(AccountError::Changed);
        }
        state.generation = state.generation.wrapping_add(1);
        state.login_cancel.cancel();
        state.session_cancel.cancel();
        std::mem::take(&mut state.receipt_cancel).cancel();
        state.saved = None;
        state.access = None;
        state.login = None;
        state.error = None;
        state.retry_after = 0;
        self.publish(&mut state);
        // Persist a signed-out tombstone atomically, including directory fsync.
        let result = self.persist(&Value::Null);
        #[cfg(not(target_arch = "wasm32"))]
        if self.0.store.is_some() && crate::cloud::clear_native_history_cache().is_err() {
            state.error = Some("Signed out. Local history cache cleanup could not finish.".into());
            self.publish(&mut state);
        }
        if result.is_err() {
            state.error = Some(AccountError::Storage.to_string());
            self.publish(&mut state);
        }
        result
    }
}

/// The browser sign-in's loopback redirect target and PKCE secret.
struct BrowserCallback {
    port: u16,
    state: String,
    verifier: String,
}

enum CallbackRequest {
    /// Not this sign-in's redirect; answer and keep waiting.
    Ignored(&'static str, &'static str),
    Denied,
    Code(String),
}

impl BrowserCallback {
    /// Classify a request head received on the loopback listener.
    fn parse(&self, head: &str) -> CallbackRequest {
        let invalid = CallbackRequest::Ignored(
            "400 Bad Request",
            "Invalid or expired sign-in link. Start again from Zuse.",
        );
        let host = format!("127.0.0.1:{}", self.port);
        let host_matches = head.lines().skip(1).any(|line| {
            line.split_once(':').is_some_and(|(name, value)| {
                name.trim().eq_ignore_ascii_case("host") && value.trim() == host
            })
        });
        let mut request_line = head.lines().next().unwrap_or_default().split_whitespace();
        let (Some("GET"), Some(target)) = (request_line.next(), request_line.next()) else {
            return invalid;
        };
        let Ok(url) = reqwest::Url::parse(&format!("http://{host}{target}")) else {
            return invalid;
        };
        if url.path() != "/callback" {
            return CallbackRequest::Ignored("404 Not Found", "Not found.");
        }
        if !host_matches {
            return invalid;
        }
        let param = |name: &str| {
            url.query_pairs()
                .find(|(key, _)| key == name)
                .map(|(_, value)| value.into_owned())
        };
        if param("state").as_deref() != Some(self.state.as_str()) {
            return invalid;
        }
        if param("error").is_some() {
            return CallbackRequest::Denied;
        }
        match param("code").filter(|code| !code.is_empty() && code.len() <= 1024) {
            Some(code) => CallbackRequest::Code(code),
            None => invalid,
        }
    }
}

/// Read an HTTP request head (bounded); `None` when the client goes away.
async fn read_request_head(stream: &mut tokio::net::TcpStream) -> Option<String> {
    use tokio::io::AsyncReadExt;
    let mut head = Vec::with_capacity(1024);
    let mut chunk = [0u8; 1024];
    while !head.windows(4).any(|w| w == b"\r\n\r\n") {
        if head.len() > 16 * 1024 {
            return None;
        }
        let read = tokio::time::timeout(Duration::from_secs(10), stream.read(&mut chunk));
        match read.await {
            Ok(Ok(n)) if n > 0 => head.extend_from_slice(&chunk[..n]),
            _ => return None,
        }
    }
    Some(String::from_utf8_lossy(&head).into_owned())
}

async fn respond(stream: &mut tokio::net::TcpStream, status: &str, html: &str) {
    use tokio::io::AsyncWriteExt;
    let response = zuse_browser_page::http_response(status, html);
    let _ = stream.write_all(response.as_bytes()).await;
    let _ = stream.shutdown().await;
}

async fn read_json(response: reqwest::Response) -> Result<Value, AccountError> {
    if response
        .content_length()
        .is_some_and(|length| length > MAX_RESPONSE as u64)
    {
        return Err(AccountError::InvalidResponse);
    }
    let mut bytes = Vec::new();
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|_| AccountError::Unavailable)?;
        if bytes.len() + chunk.len() > MAX_RESPONSE {
            return Err(AccountError::InvalidResponse);
        }
        bytes.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&bytes).map_err(|_| AccountError::InvalidResponse)
}

fn persist(path: &Path, session: &impl Serialize) -> Result<(), AccountError> {
    let dir = path.parent().ok_or(AccountError::Storage)?;
    std::fs::create_dir_all(dir).map_err(|_| AccountError::Storage)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
            .map_err(|_| AccountError::Storage)?;
    }
    let temporary = dir.join(format!(".session-{}.tmp", uuid::Uuid::new_v4()));
    let write = (|| -> Result<(), AccountError> {
        use std::io::Write;
        let mut options = std::fs::OpenOptions::new();
        options.create_new(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options
            .open(&temporary)
            .map_err(|_| AccountError::Storage)?;
        let bytes = serde_json::to_vec(session).map_err(|_| AccountError::Storage)?;
        file.write_all(&bytes)
            .and_then(|_| file.sync_all())
            .map_err(|_| AccountError::Storage)?;
        std::fs::rename(&temporary, path).map_err(|_| AccountError::Storage)?;
        #[cfg(unix)]
        {
            std::fs::File::open(dir)
                .and_then(|d| d.sync_all())
                .map_err(|_| AccountError::Storage)?;
        }
        Ok(())
    })();
    if write.is_err() {
        let _ = std::fs::remove_file(temporary);
    }
    write
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn open_views_share_one_membership_check() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let account = Account::ephemeral("https://code.zuse.sh", "public-client").unwrap();
        let asked = AtomicUsize::new(0);
        let check = |organization: &str, answer: Result<String, AccountError>| {
            account.shared_membership_check(("alice".into(), organization.into()), async {
                asked.fetch_add(1, Ordering::SeqCst);
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                answer
            })
        };
        for _ in 0..3 {
            let answers =
                futures::future::join_all((0..8).map(|_| check("org-a", Ok("member-a".into()))))
                    .await;
            assert!(
                answers
                    .iter()
                    .all(|a| a.as_deref().ok() == Some("member-a"))
            );
        }
        assert_eq!(
            asked.load(Ordering::SeqCst),
            1,
            "open views and later looks"
        );
        assert_eq!(
            check("org-b", Ok("member-b".into())).await.unwrap(),
            "member-b",
            "another team has its own answer"
        );
        assert_eq!(asked.swap(0, Ordering::SeqCst), 2);

        let answers = futures::future::join_all(
            (0..8).map(|_| check("org-c", Err(AccountError::Unavailable))),
        )
        .await;
        assert!(
            answers
                .iter()
                .all(|a| matches!(a, Err(AccountError::Unavailable)))
        );
        assert_eq!(asked.load(Ordering::SeqCst), 1, "waiters share a failure");
        assert!(check("org-c", Ok("member-c".into())).await.is_ok());
        assert_eq!(asked.swap(0, Ordering::SeqCst), 2, "a failure is not kept");

        assert!(check("org-d", Err(AccountError::Denied)).await.is_err());
        assert!(check("org-d", Err(AccountError::Denied)).await.is_err());
        assert_eq!(asked.load(Ordering::SeqCst), 2, "a refusal is not kept");
        account.retire();
    }

    #[tokio::test]
    async fn hosted_login_is_bound_to_session_state_pkce_and_expiry() {
        let first = Account::ephemeral("https://code.zuse.sh", "public-client").unwrap();
        let second = Account::ephemeral("https://code.zuse.sh", "public-client").unwrap();
        let progress = first.hosted_sign_in().unwrap();
        let url = reqwest::Url::parse(&progress.url).unwrap();
        let query: std::collections::HashMap<_, _> = url.query_pairs().into_owned().collect();
        assert_eq!(query["redirect_uri"], "https://code.zuse.sh/app/");
        assert_eq!(query["code_challenge_method"], "S256");
        let (state, verifier, _, _) = lock(&first.0.hosted_login).clone().unwrap();
        use sha2::Digest;
        assert_eq!(
            query["code_challenge"],
            URL_SAFE_NO_PAD.encode(sha2::Sha256::digest(verifier.as_bytes()))
        );
        assert_eq!(query["state"], state);
        assert!(!progress.url.contains(&verifier));
        assert!(second.hosted_callback("code", &state).await.is_err());
        assert!(first.hosted_callback("code", "wrong-state").await.is_err());
        assert!(lock(&first.0.hosted_login).is_some());
        lock(&first.0.hosted_login).as_mut().unwrap().3 = now() - 1;
        assert!(first.hosted_callback("code", &state).await.is_err());
        first.retire();
    }

    #[test]
    fn local_http_requires_opt_in_and_a_literal_loopback_origin() {
        assert!(endpoint("https://api.zuse.sh", false).is_ok());
        assert!(endpoint("http://127.0.0.1:28700", false).is_err());
        assert!(endpoint("http://127.0.0.1:28700", true).is_ok());
        assert!(endpoint("http://[::1]:28700", true).is_ok());
        for invalid in [
            "http://api.example.test",
            "http://localhost:28700",
            "http://192.168.1.2:28700",
            "http://0.0.0.0:28700",
            "http://user:secret@127.0.0.1:28700",
            "http://127.0.0.1:28700/path",
            "http://127.0.0.1:28700?query=1",
            "http://127.0.0.1:28700#fragment",
        ] {
            assert!(endpoint(invalid, true).is_err(), "Accepted {invalid}");
        }
    }
    fn token(subject: &str, expires: i64) -> TokenResponse {
        let payload = URL_SAFE_NO_PAD
            .encode(serde_json::to_vec(&json!({"sub":subject,"exp":expires})).unwrap());
        TokenResponse {
            access_token: format!("header.{payload}.signature"),
            refresh_token: format!("refresh-{subject}"),
            user: IdentityUser {
                id: subject.into(),
                email: format!("{subject}@example.test"),
                first_name: None,
                last_name: None,
            },
        }
    }
    #[test]
    fn sign_out_fences_late_authorization_and_revokes_existing_requests() {
        let dir = tempfile::tempdir().unwrap();
        let account = Account::open(dir.path()).unwrap();
        account.install(token("a", now() + 3600), 0, None).unwrap();
        let active = account.session_cancellation();
        account.sign_out().unwrap();
        assert!(active.is_cancelled());
        assert!(matches!(
            account.install(token("a", now() + 3600), 0, None),
            Err(AccountError::Changed)
        ));
        assert!(account.status().user.is_none());
        assert_eq!(
            std::fs::read_to_string(account.0.store.as_ref().unwrap()).unwrap(),
            "null"
        );
        assert!(Account::open(dir.path()).unwrap().status().user.is_none());
    }
    #[test]
    fn account_switch_rejects_old_refresh_and_never_saves_access_tokens() {
        let dir = tempfile::tempdir().unwrap();
        let account = Account::open(dir.path()).unwrap();
        account.install(token("a", now() + 3600), 0, None).unwrap();
        let active = account.session_cancellation();
        account.install(token("b", now() + 3600), 1, None).unwrap();
        assert!(active.is_cancelled());
        assert!(matches!(
            account.install(token("a", now() + 3600), 1, Some("a")),
            Err(AccountError::Changed)
        ));
        let bytes = std::fs::read_to_string(account.0.store.as_ref().unwrap()).unwrap();
        assert!(!bytes.contains("access_token"));
        assert!(!bytes.contains("signature"));
        let reopened = Account::open(dir.path()).unwrap();
        assert_eq!(reopened.status().user.unwrap().id, "b");
        assert!(lock(&reopened.0.state).access.is_none());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(account.0.store.as_ref().unwrap())
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o600
            );
        }
    }

    #[test]
    fn workspace_selection_is_per_account_persisted_and_preserves_actor_lifetime() {
        let root = tempfile::tempdir().unwrap();
        let account = Account::fixture_signed_in(root.path(), "http://127.0.0.1:1".into(), "alice");
        let lifetime = account.session_cancellation();
        account.publish_workspace("alice", "org-alice").unwrap();
        assert!(
            !lifetime.is_cancelled(),
            "workspace selection preserves actor execution lifetime"
        );
        assert_eq!(account.selected_workspace().as_deref(), Some("org-alice"));
        account.fixture_install("bob");
        assert_eq!(account.selected_workspace(), None);
        assert!(account.publish_workspace("alice", "org-other").is_err());
        account.publish_workspace("bob", "org-bob").unwrap();
        account.fixture_install("alice");
        assert_eq!(account.selected_workspace().as_deref(), Some("org-alice"));
        let reopened = Account::open(root.path()).unwrap();
        assert_eq!(reopened.selected_workspace().as_deref(), Some("org-alice"));
    }

    #[tokio::test]
    async fn selection_is_never_empty_and_personal_is_just_a_workspace() {
        let root = tempfile::tempdir().unwrap();
        let account = Account::configured(
            root.path(),
            "http://127.0.0.1:1".into(),
            "fixture-client".into(),
            "http://127.0.0.1:1".into(),
        )
        .unwrap();
        assert_eq!(account.selected_workspace_id(), None, "signed out");
        account.fixture_install("alice");
        assert_eq!(
            account.selected_workspace_id(),
            Some(WorkspaceId::LegacyPersonal),
            "a signed-in account with nothing saved works in its legacy personal workspace"
        );
        assert_eq!(account.selected_workspace(), None);
        account
            .publish_workspace_membership("alice", "org_01M9", "member-1")
            .unwrap();
        assert_eq!(
            account.selected_workspace_id(),
            Some(WorkspaceId::Organization("org_01M9".into()))
        );
        assert_eq!(account.selected_membership().as_deref(), Some("member-1"));
        // Selecting personal needs no network and is saved as older builds read it.
        account.select_workspace("personal").await.unwrap();
        assert_eq!(
            account.selected_workspace_id(),
            Some(WorkspaceId::LegacyPersonal)
        );
        assert_eq!(
            std::fs::read_to_string(root.path().join("account/workspaces.json"))
                .map(|text| text.contains("alice"))
                .unwrap_or(false),
            false
        );
        // An older build's `{}` and a saved organization both load.
        let reopened = Account::open(root.path()).unwrap();
        assert_eq!(
            reopened.selected_workspace_id(),
            Some(WorkspaceId::LegacyPersonal)
        );
        assert!(account.select_workspace("not a workspace").await.is_err());
    }

    /// Switching back to a workspace opened before must not wait on the
    /// network: a server that never answers cannot hold up the switch.
    #[tokio::test]
    async fn known_workspace_switch_does_not_await_the_network() {
        // Accepts connections and never answers: a fake slow cloud.
        let silent = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", silent.local_addr().unwrap());
        let _held = tokio::spawn(async move {
            let mut open = Vec::new();
            while let Ok((socket, _)) = silent.accept().await {
                open.push(socket);
            }
        });
        let root = tempfile::tempdir().unwrap();
        let account =
            Account::configured(root.path(), origin.clone(), "fixture-client".into(), origin)
                .unwrap();
        account.fixture_install("alice");
        account
            .publish_workspace_membership("alice", "org-legion", "member-legion")
            .unwrap();
        account.select_workspace("personal").await.unwrap();

        let started = std::time::Instant::now();
        let (user, membership) = tokio::time::timeout(
            std::time::Duration::from_millis(500),
            account.prepare_workspace_selection(&WorkspaceId::Organization("org-legion".into())),
        )
        .await
        .expect("a known workspace switches without waiting on the server")
        .unwrap();
        let ms = started.elapsed().as_millis();
        assert_eq!(user, "alice");
        assert_eq!(membership.as_deref(), Some("member-legion"));
        assert!(ms < 500, "switch took {ms} ms");
        tokio::time::timeout(
            std::time::Duration::from_millis(500),
            account.select_workspace("org-legion"),
        )
        .await
        .expect("selection is published without the network")
        .unwrap();
        assert_eq!(account.selected_workspace().as_deref(), Some("org-legion"));
        assert_eq!(
            account.selected_membership().as_deref(),
            Some("member-legion")
        );
    }

    #[test]
    fn retained_workspace_views_keep_scope_and_share_only_actor_revocation() {
        let root = tempfile::tempdir().unwrap();
        let account = Account::fixture_signed_in(root.path(), "http://127.0.0.1:1".into(), "alice");
        account
            .publish_workspace_membership("alice", "org-a", "member-a")
            .unwrap();
        let a = account.for_workspace("org-a".into(), "member-a".into());
        let lifetime_a = a.session_cancellation();
        account
            .publish_workspace_membership("alice", "org-b", "member-b")
            .unwrap();
        let b = account.for_workspace("org-b".into(), "member-b".into());
        let lifetime_b = b.session_cancellation();
        assert_eq!(account.selected_workspace().as_deref(), Some("org-b"));
        assert_eq!(a.selected_workspace().as_deref(), Some("org-a"));
        assert_eq!(a.selected_membership().as_deref(), Some("member-a"));
        assert_eq!(b.selected_workspace().as_deref(), Some("org-b"));
        assert!(!lifetime_a.is_cancelled());
        account.fixture_install("alice");
        assert!(
            !lifetime_a.is_cancelled(),
            "reauthentication of the same actor preserves retained runs"
        );
        account.fixture_install("bob");
        assert!(lifetime_a.is_cancelled());
        assert!(lifetime_b.is_cancelled());
    }

    /// The identity service takes each refresh token once. A Stop drops the
    /// caller after the service has rotated it and before the reply is saved.
    #[tokio::test]
    async fn abandoning_a_renewal_cannot_discard_a_rotated_refresh_token() {
        use axum::{Json, Router, http::StatusCode, routing::post};
        use std::sync::atomic::{AtomicBool, Ordering};
        let rotated = Arc::new(tokio::sync::Notify::new());
        let reply = Arc::new(tokio::sync::Notify::new());
        let used = Arc::new(AtomicBool::new(false));
        let (entered, answer) = (rotated.clone(), reply.clone());
        let service = Router::new().route(
            "/user_management/authenticate",
            post(move || async move {
                if used.swap(true, Ordering::SeqCst) {
                    let refused = json!({"error": "invalid_grant"});
                    return (StatusCode::BAD_REQUEST, Json(refused));
                }
                entered.notify_one();
                answer.notified().await;
                let fresh = token("a", now() + 3600);
                let reply = json!({"access_token": fresh.access_token,
                    "refresh_token": "rotated-refresh",
                    "user": {"id": "a", "email": "a@example.test"}});
                (StatusCode::OK, Json(reply))
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, service).await.unwrap() });
        let dir = tempfile::tempdir().unwrap();
        let open = || {
            Account::configured(
                dir.path(),
                API_URL.into(),
                "test-client".into(),
                origin.clone(),
            )
            .unwrap()
        };
        let account = open();
        account.install(token("a", now() + 10), 0, None).unwrap();
        let caller = tokio::spawn({
            let account = account.clone();
            async move { account.credential().await }
        });
        rotated.notified().await;
        caller.abort();
        assert!(caller.await.is_err_and(|error| error.is_cancelled()));
        reply.notify_one();
        assert_eq!(account.credential().await.unwrap().subject, "a");
        drop(account);
        let reopened = open();
        assert_eq!(
            lock(&reopened.0.state)
                .saved
                .as_ref()
                .unwrap()
                .refresh_token,
            "rotated-refresh"
        );
        server.abort();
    }

    #[tokio::test]
    async fn concurrent_agents_share_one_refresh_and_rotation() {
        use tokio::{
            io::{AsyncReadExt, AsyncWriteExt},
            net::TcpListener,
        };
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut bytes = Vec::new();
            loop {
                let mut buf = [0u8; 1024];
                let n = socket.read(&mut buf).await.unwrap();
                assert!(n > 0);
                bytes.extend_from_slice(&buf[..n]);
                if let Some(end) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
                    let headers = String::from_utf8_lossy(&bytes[..end]);
                    let size = headers
                        .lines()
                        .find_map(|line| {
                            line.to_ascii_lowercase()
                                .strip_prefix("content-length:")
                                .and_then(|v| v.trim().parse::<usize>().ok())
                        })
                        .unwrap();
                    if bytes.len() >= end + 4 + size {
                        let body: Value =
                            serde_json::from_slice(&bytes[end + 4..end + 4 + size]).unwrap();
                        assert_eq!(body["grant_type"], "refresh_token");
                        break;
                    }
                }
            }
            let fresh = token("a", now() + 3600);
            let body=json!({"access_token":fresh.access_token,"refresh_token":"rotated-refresh","user":{"id":"a","email":"a@example.test"}}).to_string();
            socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",body.len(),body).as_bytes()).await.unwrap();
        });
        let dir = tempfile::tempdir().unwrap();
        let account = Account::configured(
            dir.path(),
            API_URL.into(),
            "test-client".into(),
            format!("http://{address}"),
        )
        .unwrap();
        account.install(token("a", now() + 10), 0, None).unwrap();
        let results = futures::future::join_all((0..16).map(|_| account.credential())).await;
        for result in results {
            assert_eq!(result.unwrap().subject, "a");
        }
        server.await.unwrap();
        assert_eq!(
            lock(&account.0.state).saved.as_ref().unwrap().refresh_token,
            "rotated-refresh"
        );
    }
}

fn membership_http_status(status: reqwest::StatusCode) -> Result<(), AccountError> {
    if status.is_success() {
        Ok(())
    } else if matches!(status.as_u16(), 401 | 403) {
        Err(AccountError::Denied)
    } else {
        Err(AccountError::Unavailable)
    }
}
fn content_membership_from_response(
    value: &serde_json::Value,
    organization: &str,
    require_content: bool,
) -> Result<String, AccountError> {
    let rows = value["workspaces"]
        .as_array()
        .ok_or(AccountError::InvalidResponse)?;
    let row = rows
        .iter()
        .find(|row| row["id"] == organization)
        .ok_or(AccountError::Denied)?;
    let id = row["membershipId"]
        .as_str()
        .filter(|id| !id.is_empty() && id.len() <= 256)
        .ok_or(AccountError::InvalidResponse)?;
    if require_content
        && !row["role"]
            .as_str()
            .and_then(zuse_protocol::workspace_account::WorkspaceRole::parse)
            .is_some_and(|role| role.can_run())
    {
        return Err(AccountError::Denied);
    }
    Ok(id.into())
}
#[cfg(test)]
mod content_authority_tests {
    use super::*;
    #[test]
    fn billing_demotion_is_confirmed_but_service_outages_are_not() {
        let value = serde_json::json!({"workspaces":[{"id":"org","membershipId":"same-membership","role":"billing"}]});
        assert!(matches!(
            content_membership_from_response(&value, "org", true),
            Err(AccountError::Denied)
        ));
        assert_eq!(
            content_membership_from_response(&value, "org", false).unwrap(),
            "same-membership"
        );
        assert!(matches!(
            membership_http_status(reqwest::StatusCode::FORBIDDEN),
            Err(AccountError::Denied)
        ));
        assert!(matches!(
            membership_http_status(reqwest::StatusCode::SERVICE_UNAVAILABLE),
            Err(AccountError::Unavailable)
        ));
        assert!(matches!(
            content_membership_from_response(&serde_json::json!({}), "org", true),
            Err(AccountError::InvalidResponse)
        ));
    }
}
