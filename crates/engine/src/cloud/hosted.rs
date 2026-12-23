//! Account-isolated cloud controller. No EngineCore, local filesystem, desktop
//! terminal, local agent, or shared desktop account is exposed by this service.
use crate::{
    account::Account,
    cloud::{self, CloudApi, identity::CloudIdentity},
};
use futures::{StreamExt, stream::BoxStream};
use serde_json::{Value, json};
use std::sync::Arc;
use tokio::sync::{OwnedSemaphorePermit, Semaphore, watch};
use tokio_util::sync::CancellationToken;
use zuse_protocol::methods;
use zuse_rpc::{RpcError, RpcReply, RpcService};

mod plugins;

type Scope = (Option<String>, Option<String>);
/// Whether a call names the account and workspace this session has now. A page
/// left open across a switch names the previous ones.
fn names_scope(params: &Value, scope: &Scope) -> bool {
    params["expectedAccountId"].as_str() == scope.0.as_deref()
        && params["expectedOrganizationId"].as_str() == scope.1.as_deref()
}
pub struct Factory {
    browser_origin: String,
    api_origin: String,
    http: reqwest::Client,
    public_client_id: String,
    slack_origin: Option<url::Origin>,
    login_slots: Arc<Semaphore>,
    shared_requests: Arc<Semaphore>,
    shared_controls: Arc<Semaphore>,
    #[cfg(any(test, feature = "test-support"))]
    identity_override: Option<String>,
}
impl Factory {
    pub fn new(api_origin: &str, public_client_id: &str) -> anyhow::Result<Self> {
        // Both constructors enforce the same credential destination constraints
        // used by the native account and cloud contracts.
        let _ = Account::ephemeral(api_origin, public_client_id)?;
        let _ = CloudApi::hosted(api_origin)?;
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(std::time::Duration::from_secs(20))
            .build()?;
        Ok(Self {
            browser_origin: api_origin.into(),
            api_origin: api_origin.into(),
            http,
            public_client_id: public_client_id.into(),
            slack_origin: None,
            login_slots: Arc::new(Semaphore::new(16)),
            shared_requests: Arc::new(Semaphore::new(512)),
            shared_controls: Arc::new(Semaphore::new(32)),
            #[cfg(any(test, feature = "test-support"))]
            identity_override: None,
        })
    }
    /// Browser entry origin when the web client is served from a separate HTTPS
    /// origin (such as Cloudflare at `https://code.zuse.sh`) while the cloud
    /// API and gateway run at `api_origin` (`API_ISSUER`).
    pub fn with_browser_origin(mut self, browser_origin: &str) -> anyhow::Result<Self> {
        let _ = Account::ephemeral(browser_origin, &self.public_client_id)?;
        self.browser_origin = browser_origin.into();
        Ok(self)
    }
    /// Slack sign-in returns to the one address registered with Slack, which
    /// may not be the browser's. Only that exact deployment-owned origin joins
    /// the API's own as a valid connection link.
    pub fn with_slack_origin(mut self, origin: &str) -> anyhow::Result<Self> {
        let _ = CloudApi::hosted(origin)?;
        self.slack_origin = Some(url::Url::parse(origin)?.origin());
        Ok(self)
    }
    #[cfg(any(test, feature = "test-support"))]
    pub fn fixture(
        api_origin: &str,
        identity_origin: &str,
        public_client_id: &str,
    ) -> anyhow::Result<Self> {
        let _ = Account::ephemeral_fixture(api_origin, identity_origin, public_client_id)?;
        // Only this cfg-gated fixture may use loopback HTTP. The production
        // constructor still requires HTTPS and never accepts an identity override.
        let mut factory = Self::new("https://fixture.invalid", public_client_id)?;
        factory.browser_origin = api_origin.into();
        factory.api_origin = api_origin.into();
        factory.identity_override = Some(identity_origin.into());
        Ok(factory)
    }
}
impl zuse_serve::hosted::Factory for Factory {
    fn create(
        &self,
        public_controller_id: &str,
    ) -> anyhow::Result<zuse_serve::hosted::SessionService> {
        #[cfg(any(test, feature = "test-support"))]
        let account = match &self.identity_override {
            Some(identity) => {
                Account::ephemeral_fixture(&self.browser_origin, identity, &self.public_client_id)?
            }
            None => Account::ephemeral(&self.browser_origin, &self.public_client_id)?,
        };
        #[cfg(not(any(test, feature = "test-support")))]
        let account = Account::ephemeral(&self.browser_origin, &self.public_client_id)?;
        let mut api = CloudApi::hosted_with_client(&self.api_origin, self.http.clone())?;
        api.slack_origin = self.slack_origin.clone();
        let api = Arc::new(api);
        let (scope, receiver) = watch::channel((None, None));
        let auth = CloudIdentity::hosted(account.clone(), receiver);
        let closed = CancellationToken::new();
        let submit = crate::submit::Submit::new(
            Arc::new(crate::submit::relayed::Relayed::new(
                Some(api.clone()),
                auth.clone(),
            )),
            None,
        );
        let service = Arc::new(Controller {
            submit,
            account: account.clone(),
            api,
            auth,
            scope,
            controller_id: public_controller_id.into(),
            requests: Arc::new(Semaphore::new(64)),
            login_slots: self.login_slots.clone(),
            shared_requests: self.shared_requests.clone(),
            shared_controls: self.shared_controls.clone(),
            control_requests: Arc::new(Semaphore::new(8)),
            last_login: std::sync::Mutex::new(None),
            plugins: Default::default(),
            closed: closed.clone(),
        });
        // A terminal account revocation closes this session's subscriptions; it
        // cannot log out or retire a different browser's account.
        let mut status = account.watch();
        let lifetime = closed.clone();
        tokio::spawn(async move {
            let mut had_user = false;
            loop {
                let signed_in = status.borrow_and_update().user.is_some();
                if had_user && !signed_in {
                    lifetime.cancel();
                    return;
                }
                had_user |= signed_in;
                tokio::select! { _ = lifetime.cancelled() => return, changed = status.changed() => if changed.is_err() { return; } }
            }
        });
        let retire = account.clone();
        let authenticated = account;
        Ok(zuse_serve::hosted::SessionService {
            rpc: service,
            retire: Arc::new(move || retire.retire()),
            authenticated: Arc::new(move || authenticated.status().user.is_some()),
            closed,
        })
    }
}
struct Controller {
    /// Messages on their way, for as long as the page is open.
    submit: crate::submit::Submit,
    control_requests: Arc<Semaphore>,
    account: Account,
    api: Arc<CloudApi>,
    auth: CloudIdentity,
    scope: watch::Sender<Scope>,
    controller_id: String,
    requests: Arc<Semaphore>,
    login_slots: Arc<Semaphore>,
    shared_requests: Arc<Semaphore>,
    shared_controls: Arc<Semaphore>,
    last_login: std::sync::Mutex<Option<std::time::Instant>>,
    /// Holds this session's credentials, so it is never shared between sessions.
    plugins: tokio::sync::OnceCell<zuse_plugins::PluginClient>,
    closed: CancellationToken,
}
impl Controller {
    fn current(&self) -> Scope {
        (
            self.auth.user_id(),
            self.auth.state().org_id().map(str::to_owned),
        )
    }
    fn bounded(
        &self,
        reply: RpcReply,
        permit: (OwnedSemaphorePermit, OwnedSemaphorePermit),
        scope: Option<Scope>,
    ) -> RpcReply {
        let until = {
            let closed = self.closed.clone();
            let auth = self.auth.clone();
            async move {
                if let Some(expected) = scope {
                    let mut changed = auth.watch_state();
                    loop {
                        if (auth.user_id(), auth.state().org_id().map(str::to_owned)) != expected {
                            return;
                        }
                        tokio::select! { _ = closed.cancelled() => return, result = changed.changed() => if result.is_err() { return; } }
                    }
                } else {
                    closed.cancelled().await;
                }
            }
        };
        fn guard<T: Send + 'static>(
            stream: BoxStream<'static, T>,
            permit: (OwnedSemaphorePermit, OwnedSemaphorePermit),
            until: impl std::future::Future<Output = ()> + Send + 'static,
        ) -> BoxStream<'static, T> {
            Box::pin(stream.take_until(until).map(move |value| {
                let _ = &permit;
                value
            }))
        }
        match reply {
            RpcReply::Value(value) => RpcReply::Value(value),
            RpcReply::Stream(stream) => RpcReply::Stream(guard(stream, permit, until)),
            RpcReply::TypedStream(stream) => RpcReply::TypedStream(guard(stream, permit, until)),
        }
    }
    async fn select_organization(&self, params: &Value) -> Result<RpcReply, RpcError> {
        let organization = match params.get("organizationId") {
            None | Some(Value::Null) => None,
            Some(Value::String(id)) if id == "personal" => None,
            Some(Value::String(id))
                if !id.is_empty()
                    && id.len() <= 128
                    && id
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-') =>
            {
                Some(id.clone())
            }
            _ => {
                return Err(RpcError::BadParams(
                    "Choose an available organization.".into(),
                ));
            }
        };
        let owner = self
            .auth
            .user_id()
            .ok_or_else(|| RpcError::Failed("Sign in to your Zuse account first.".into()))?;
        let credential = self
            .account
            .credential()
            .await
            .map_err(|e| RpcError::Failed(e.to_string()))?;
        // The API's membership and scope-admission gates remain the authority.
        // An organization must also be in the account's workspace list; both
        // checks run in parallel so selecting one takes a single round-trip.
        let target_path: &[&str] = if organization.is_some() {
            &["v1", "workspace", "team"]
        } else {
            &["v1", "cloud", "context"]
        };
        if let Some(org) = organization.as_deref() {
            let (list, _) = tokio::try_join!(
                self.api.request_scoped(
                    &credential.access_token,
                    &["v1", "workspaces"],
                    None,
                    None,
                    &[],
                ),
                self.api.request_scoped(
                    &credential.access_token,
                    target_path,
                    None,
                    organization.as_deref(),
                    &[],
                ),
            )
            .map_err(cloud::rpc_error)?;
            if !list["workspaces"]
                .as_array()
                .is_some_and(|rows| rows.iter().any(|row| row["id"] == org))
            {
                return Err(RpcError::Capability("workspace_access_denied".into()));
            }
        } else {
            self.api
                .request_scoped(
                    &credential.access_token,
                    target_path,
                    None,
                    organization.as_deref(),
                    &[],
                )
                .await
                .map_err(cloud::rpc_error)?;
        }
        if self.auth.user_id().as_deref() != Some(&owner) {
            return Err(RpcError::Capability("workspace_access_denied".into()));
        }
        self.scope.send_replace((Some(owner), organization));
        RpcReply::value(&self.auth.state())
    }
}
#[async_trait::async_trait]
impl RpcService for Controller {
    async fn handle(&self, method: &str, mut params: Value) -> Result<RpcReply, RpcError> {
        if self.closed.is_cancelled() {
            return Err(RpcError::Closed);
        }
        // Legacy, remove after one release: web clients send renamed Intern
        // methods under their pre-rename names, which controllers from before
        // the rename serve. Answer in the shape those names promise.
        if let Some(current) = methods::current_name(method) {
            use zuse_protocol::interns::legacy;
            return match self
                .handle(current, legacy::from_legacy_params(params))
                .await?
            {
                RpcReply::Value(value) => {
                    Ok(RpcReply::Value(legacy::reply_to_legacy(current, value)))
                }
                reply => Ok(reply),
            };
        }
        // Data streams keep their permits for their full lifetime. A separate
        // small lane keeps Stop/queue and sign-out reachable under that load.
        let control = matches!(
            method,
            methods::AUTH_STATUS
                | methods::CLOUD_ACCOUNT_SIGN_IN
                | methods::CLOUD_ACCOUNT_SIGN_OUT
                | methods::SELECT_ORG
                | methods::CLOUD_TASK_COMMAND
                | methods::SUBMIT_MESSAGE
                | methods::ACT_ON_MESSAGE
                | methods::OUTBOX_SEND
                | methods::OUTBOX_ACT
                | methods::PICK_CONVERSATION_SETTINGS
                | methods::CLOUD_PAUSE
                | methods::CLOUD_DELETE
        );
        let (local, shared) = if control {
            (&self.control_requests, &self.shared_controls)
        } else {
            (&self.requests, &self.shared_requests)
        };
        let permit = local.clone().try_acquire_owned().map_err(|_| {
            RpcError::Failed(
                "Too many active browser requests. Close an unused conversation or retry shortly."
                    .into(),
            )
        })?;
        let global = shared.clone().try_acquire_owned().map_err(|_| {
            RpcError::Failed(
                "The cloud controller is busy. Close an unused conversation or retry shortly."
                    .into(),
            )
        })?;
        let permit = (permit, global);
        let before = self.current();
        let mut scoped = false;
        let reply = match method {
            methods::LOCAL_DEVICE | methods::ENGINE_INFO => RpcReply::value(&json!({"deviceId":self.controller_id,"workspaceScope":"local","capabilities":["cloud-controller-v1"]}))?,
            methods::AUTH_STATUS => RpcReply::value(&self.auth.state())?,
            methods::CLOUD_ACCOUNT_STATUS => {
                let origin = self.api.origin.as_str().to_owned();
                RpcReply::Stream(self.auth.status_stream().map(move |mut value| {
                    value["apiOrigin"] = json!(origin);
                    value
                }).boxed())
            },
            methods::CLOUD_ACCOUNT_SIGN_IN => {
                if before.0.is_some() { return Err(RpcError::BadParams("Sign out before signing in with another account.".into())); }
                if let (Some(code), Some(state)) = (params["code"].as_str(), params["state"].as_str()) {
                    self.account.hosted_callback(code, state).await.map_err(|e| RpcError::Failed(e.to_string()))?;
                    return RpcReply::value(&json!({"ok":true}));
                }
                let _slot = self.login_slots.clone().try_acquire_owned().map_err(|_| RpcError::Failed("Sign-in is busy. Retry shortly.".into()))?;
                {
                    let mut last = self.last_login.lock().map_err(|_| RpcError::Failed("Sign-in is unavailable.".into()))?;
                    if last.is_some_and(|at| at.elapsed() < std::time::Duration::from_secs(15)) { return Err(RpcError::Failed("A sign-in was just started. Use its verification link before starting another.".into())); }
                    *last = Some(std::time::Instant::now());
                }
                RpcReply::value(&self.account.hosted_sign_in().map_err(|e| RpcError::Failed(e.to_string()))?)?
            }
            methods::CLOUD_ACCOUNT_SIGN_OUT => { self.account.sign_out().map_err(|e| RpcError::Failed(e.to_string()))?; self.closed.cancel(); RpcReply::value(&json!({"ok":true}))? }
            methods::SELECT_ORG => return self.select_organization(&params).await,
            // This controller owns no local projects, agents or device registry.
            methods::WATCH_CHATS | methods::WATCH_SESSIONS | methods::WATCH_SPACES | methods::WATCH_DEVICES | methods::LIST_REPOS | methods::LIST_AGENT_ACCOUNTS | methods::LIST_HARNESSES | methods::LIST_MODELS | methods::LIST_PAIRINGS | methods::WATCH_HARNESS_UPDATES => RpcReply::value(&json!([]))?,
            methods::GET_TITLE_SETTINGS | methods::GET_WORKTREE_SETTINGS => RpcReply::value(&json!({"enabled":false}))?,
            methods::BROWSER_ACCESS_STATUS | methods::RELAY_ACCESS_STATUS => RpcReply::value(&json!({"running":false,"available":false}))?,
            methods::PLUGINS | methods::SELECT_PLUGIN_WORKSPACE => {
                scoped = true;
                self.plugins(method, params, &before).await?
            }
            _ if methods::spec(method).hosted => {
                if before.0.is_none() { return Err(RpcError::Failed("Sign in to your Zuse account first.".into())); }
                if !names_scope(&params, &before) { return Err(RpcError::Failed("Your account changed. Reopen this view.".into())); }
                // The API would accept another of the account's workspaces here;
                // a browser session only works in the one it selected.
                if matches!(method, methods::SLACK_CONNECTIONS | methods::SLACK_CONNECT | methods::SLACK_CONFIRM | methods::SLACK_DISCONNECT | methods::SLACK_UPDATE)
                    && params.get("workspaceId").is_some_and(|id| !id.is_null() && id.as_str() != Some(cloud::workspace_header(before.1.as_deref()).as_str()))
                { return Err(RpcError::Failed("Your workspace changed. Refresh Slack settings.".into())); }
                if params.get("targetDeviceId").is_some_and(|v| !v.is_null()) { return Err(RpcError::BadParams("Choose a cloud conversation on this controller.".into())); }
                scoped = true;
                match method {
                    methods::SUBMIT_MESSAGE | methods::ACT_ON_MESSAGE | methods::READ_MESSAGES => cloud::messages::handle(&self.api, &self.auth, method, params).await?,
                    methods::OUTBOX_SEND | methods::OUTBOX_ACT | methods::OUTBOX_WATCH | methods::PICK_CONVERSATION_SETTINGS => self.submit.handle(method, params).await?,
                    methods::CLOUD_EVENTS => cloud::events::handle_with_api(&self.auth, params, self.api.clone()).await?,
                    methods::CLOUD_ENVIRONMENT | methods::CLOUD_ENVIRONMENT_RETRY | methods::CLOUD_RPC => {
                        if method == methods::CLOUD_ENVIRONMENT && params.get("interactiveResume").is_none() { params["interactiveResume"] = json!(false); }
                        cloud::environment::handle_with_api(&self.auth, method, params, self.api.clone()).await?
                    }
                    methods::CLOUD_PAUSE => RpcReply::value(&cloud::environment::pause_with_api(&self.auth, params, self.api.clone()).await.map_err(|error| cloud::failure_log::rpc_failure(method, error))?)?,
                    _ => {
                        if method == methods::CLOUD_CREATE && params["attachmentTransfers"].as_array().is_some_and(|v| !v.is_empty()) { return Err(RpcError::BadParams("Upload attachments directly to the selected cloud computer; local file transfers are unavailable on this controller.".into())); }
                        RpcReply::value(&self.api.handle(&self.auth, method, params).await.map_err(|error| cloud::failure_log::rpc_failure(method, error))?)?
                    }
                }
            }
            _ => return Err(RpcError::BadParams("This controller supports cloud conversations only. Choose a cloud project; local files, terminals and local agent commands are unavailable.".into())),
        };
        if scoped && self.current() != before {
            return Err(RpcError::Capability("workspace_access_denied".into()));
        }
        Ok(self.bounded(reply, permit, scoped.then_some(before)))
    }
}
#[cfg(test)]
#[path = "hosted_tests.rs"]
mod hosted_tests;
