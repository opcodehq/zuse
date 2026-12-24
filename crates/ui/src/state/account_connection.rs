//! The controller owns account credentials; the remote window owns only its socket.
use super::*;
use tokio_util::{sync::CancellationToken, task::AbortOnDropHandle};
use zuse_protocol::managed_connection::Bootstrap;
#[cfg(test)]
mod tests;
#[cfg(test)]
use super::remote_connection::Status;
#[derive(Clone)]
pub struct AccountTarget {
    pub controller: Controller,
    pub subject: String,
    pub environment: String,
    pub label: String,
}
#[derive(Clone)]
pub enum RemoteTarget {
    Paired(zuse_remote::PairedTarget),
    Cloud(super::CloudTarget),
    Account(AccountTarget),
    /// One computer reached over its ordered routes.
    Routes(ComputerRoutes),
    /// Not another computer: this one, with its engine in WSL.
    WslOnly(Arc<super::WslOnly>),
}

/// What a WSL distribution is called among the computers.
pub(crate) fn wsl_label(distro: &str) -> String {
    format!("WSL ({distro})")
}

/// One way to reach a computer.
#[derive(Clone)]
pub enum RouteTarget {
    /// A paired link: its origin and the other addresses it carries (local
    /// network, tailnet), raced inside the link.
    Paired(zuse_remote::PairedTarget),
    /// The account route: a connection granted through this computer's engine.
    Account(AccountTarget),
    /// The engine in a WSL distribution on this Windows computer, by the
    /// distribution's name.
    Wsl(String),
}

impl RouteTarget {
    /// The key a computer reached only this way is saved under.
    pub fn key(&self) -> String {
        match self {
            Self::Paired(target) => format!(
                "paired:{}:{}",
                target.origin(),
                target.invitation().id.as_str()
            ),
            Self::Account(target) => format!("account:{}:{}", target.subject, target.environment),
            Self::Wsl(distro) => format!("wsl:{distro}"),
        }
    }

    pub fn label(&self) -> String {
        match self {
            Self::Paired(target) => target.origin().to_owned(),
            Self::Account(target) => target.label.clone(),
            Self::Wsl(distro) => wsl_label(distro),
        }
    }

    /// The account route comes last: a direct link is tried first.
    fn rank(&self) -> u8 {
        match self {
            Self::Paired(_) | Self::Wsl(_) => 0,
            Self::Account(_) => 1,
        }
    }

    /// A paired link to another machine never falls back to a loopback
    /// address: drop loopback alternates unless the link itself is loopback.
    fn without_loopback_fallback(self) -> Self {
        use zuse_remote::{RouteKind, routes::classify_origin};
        match self {
            Self::Paired(target)
                if classify_origin(target.origin()) != RouteKind::Loopback
                    && target
                        .alternates()
                        .iter()
                        .any(|origin| classify_origin(origin) == RouteKind::Loopback) =>
            {
                let alternates: Vec<String> = target
                    .alternates()
                    .iter()
                    .filter(|origin| classify_origin(origin) != RouteKind::Loopback)
                    .cloned()
                    .collect();
                match zuse_remote::PairedTarget::for_route(
                    target.origin(),
                    target.invitation().clone(),
                ) {
                    Ok(stripped) => Self::Paired(stripped.with_alternates(alternates)),
                    Err(_) => Self::Paired(target),
                }
            }
            other => other,
        }
    }
}

/// How to reach one computer: its identity, when known, and its routes in
/// the order they are tried.
#[derive(Clone, Default)]
pub struct ComputerRoutes {
    /// The computer's verified device id. Every route must answer as it.
    pub device: Option<String>,
    pub routes: Vec<RouteTarget>,
}

impl ComputerRoutes {
    pub fn single(route: RouteTarget) -> Self {
        Self::default().with(route)
    }

    /// Add a route, keeping paired links first and the account route last.
    /// A route already listed is not added twice.
    pub fn with(mut self, route: RouteTarget) -> Self {
        let route = route.without_loopback_fallback();
        if !self.routes.iter().any(|known| known.key() == route.key()) {
            self.routes.push(route);
            self.routes.sort_by_key(RouteTarget::rank);
        }
        self
    }

    /// The identity every route must answer as: the verified device id, else
    /// the account route's environment (an account computer's environment id
    /// is its device id). `None`: learned from the first answer.
    pub fn expected_device(&self) -> Option<&str> {
        self.device.as_deref().or_else(|| {
            self.routes.iter().find_map(|route| match route {
                RouteTarget::Account(target) => Some(target.environment.as_str()),
                RouteTarget::Paired(_) | RouteTarget::Wsl(_) => None,
            })
        })
    }

    /// Each route's key, in order.
    pub fn keys(&self) -> Vec<String> {
        self.routes.iter().map(RouteTarget::key).collect()
    }

    pub fn paired(&self) -> bool {
        self.routes
            .iter()
            .any(|route| matches!(route, RouteTarget::Paired(_)))
    }

    /// Its account route, if it has one.
    pub fn account(&self) -> Option<&AccountTarget> {
        self.routes.iter().find_map(|route| match route {
            RouteTarget::Account(target) => Some(target),
            RouteTarget::Paired(_) | RouteTarget::Wsl(_) => None,
        })
    }

    /// The WSL distribution this computer is, if it is one.
    pub fn wsl(&self) -> Option<&str> {
        self.routes.iter().find_map(|route| match route {
            RouteTarget::Wsl(distro) => Some(distro.as_str()),
            RouteTarget::Paired(_) | RouteTarget::Account(_) => None,
        })
    }
}

impl RemoteTarget {
    /// The routes of a computer target; `None` for a cloud computer.
    pub fn routes(&self) -> Option<ComputerRoutes> {
        match self {
            Self::Paired(target) => {
                Some(ComputerRoutes::single(RouteTarget::Paired(target.clone())))
            }
            Self::Account(target) => {
                Some(ComputerRoutes::single(RouteTarget::Account(target.clone())))
            }
            Self::Routes(routes) => Some(routes.clone()),
            Self::Cloud(_) | Self::WslOnly(_) => None,
        }
    }
}
impl std::fmt::Debug for RemoteTarget {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Cloud(target) => f
                .debug_struct("Cloud")
                .field("workspace", &target.workspace)
                .finish_non_exhaustive(),
            Self::Paired(_) => f.write_str("Paired"),
            Self::WslOnly(engine) => f.debug_tuple("WslOnly").field(&engine.distro()).finish(),
            Self::Account(target) => f
                .debug_struct("Account")
                .field("environment", &target.environment)
                .finish_non_exhaustive(),
            Self::Routes(routes) => f
                .debug_struct("Routes")
                .field("routes", &routes.routes.len())
                .finish_non_exhaustive(),
        }
    }
}
struct Source {
    target: AccountTarget,
    closed: CancellationToken,
    remembered: std::sync::Mutex<String>,
    _watch: AbortOnDropHandle<()>,
}
impl Source {
    async fn open(target: AccountTarget) -> Result<Arc<Self>, RpcError> {
        // Held by the watch below: who is signed in is the same on every
        // connection, and losing this one would read as an account change.
        let client = target.controller.client();
        let mut account = client
            .subscribe_scoped(methods::CLOUD_ACCOUNT_STATUS, serde_json::json!({}))
            .await?;
        let value = tokio::time::timeout(std::time::Duration::from_secs(10), account.recv())
            .await
            .map_err(|_| RpcError::Transport("Account status timed out".into()))?
            .ok_or(RpcError::Closed)?;
        if value["user"]["id"].as_str() != Some(target.subject.as_str()) {
            return Err(RpcError::Failed(
                "The account changed. Select the computer again.".into(),
            ));
        }
        let closed = CancellationToken::new();
        let retire = closed.clone();
        let subject = target.subject.clone();
        let watch = tokio::spawn(async move {
            let _client = client;
            loop {
                tokio::select! {biased;
                    _=retire.cancelled()=>return,
                    value=account.recv()=>match value {
                        Some(value) if value["user"]["id"].as_str()==Some(subject.as_str())=>{},
                        _=>{retire.cancel();return;},
                    }
                }
            }
        });
        Ok(Arc::new(Self {
            target,
            closed,
            remembered: std::sync::Mutex::new(String::new()),
            _watch: AbortOnDropHandle::new(watch),
        }))
    }
}
#[async_trait]
impl zuse_rpc::managed::GrantSource for Source {
    fn environment(&self) -> &str {
        &self.target.environment
    }
    fn cancellation(&self) -> CancellationToken {
        self.closed.clone()
    }
    async fn grant(&self) -> Result<Bootstrap, RpcError> {
        let value=self.target.controller.client().call_scoped(methods::BOOTSTRAP_ACCOUNT_CONNECTION,serde_json::json!({"environmentId":self.target.environment,"expectedSubject":self.target.subject})).await.map_err(|error| {
            if matches!(&error,RpcError::Failed(message) if message==zuse_protocol::managed_connection::REJECTED) {
                self.closed.cancel();
                RpcError::Failed("The computer connection was rejected. Check its access and app version before selecting it again.".into())
            }else{error}
        })?;
        let grant: Bootstrap = serde_json::from_value(value)
            .map_err(|_| RpcError::Failed("Invalid account connection response".into()))?;
        if grant.environment_id != self.target.environment {
            return Err(RpcError::Failed("The selected computer changed".into()));
        }
        Ok(grant)
    }
}
// Each socket retains its first normalized grant origin. Later auxiliary dials
// and renewals cannot change another channel's verified endpoint receipt.
struct Dial {
    source: Arc<Source>,
    origin: std::sync::OnceLock<String>,
}
#[async_trait]
impl zuse_rpc::managed::GrantSource for Dial {
    fn environment(&self) -> &str {
        &self.source.target.environment
    }
    fn cancellation(&self) -> CancellationToken {
        self.source.closed.clone()
    }
    async fn grant(&self) -> Result<Bootstrap, RpcError> {
        let grant = zuse_rpc::managed::GrantSource::grant(self.source.as_ref()).await?;
        let origin = zuse_remote::normalized_origin(&grant.origin)
            .map_err(|_| RpcError::Failed("Invalid computer endpoint".into()))?;
        self.origin.get_or_init(|| origin);
        Ok(grant)
    }
}
async fn remember(source: &Source, origin: &str) {
    let client = source.target.controller.client();
    let remember=client.call_scoped(methods::REMEMBER_ACCOUNT_ROUTE,serde_json::json!({"expectedSubject":source.target.subject,"environmentId":source.target.environment,"label":source.target.label,"origin":origin}));
    if !matches!(
        tokio::time::timeout(std::time::Duration::from_secs(2), remember).await,
        Ok(Ok(_))
    ) {
        tracing::warn!("The account connection opened but saving its route was not confirmed");
    }
}

#[async_trait]
impl super::remote_connection::Source for Source {
    fn cancellation(&self) -> CancellationToken {
        self.closed.clone()
    }
    fn closed_message(&self) -> &'static str {
        "Account access ended. Check the controller account and select this computer again."
    }
    async fn connect(self: Arc<Self>) -> Result<(zuse_rpc::reconnect::Channel, String), RpcError> {
        let dial = Arc::new(Dial {
            source: self,
            origin: std::sync::OnceLock::new(),
        });
        let channel = zuse_rpc::managed::connect_channel(dial.clone()).await?;
        let origin = dial
            .origin
            .get()
            .cloned()
            .ok_or_else(|| RpcError::Transport("Computer endpoint unavailable".into()))?;
        Ok((channel, origin))
    }
    async fn connected(&self, next: &str) {
        if *self.remembered.lock().unwrap_or_else(|e| e.into_inner()) == next {
            return;
        }
        remember(self, next).await;
        *self.remembered.lock().unwrap_or_else(|e| e.into_inner()) = next.to_owned();
    }
}
/// The account route to a computer: its connection, granted through this
/// computer's engine, as one of that computer's routes.
pub(super) async fn route(
    target: AccountTarget,
) -> Result<Arc<dyn super::remote_connection::Source>, RpcError> {
    Ok(Source::open(target).await?)
}
/// A computer reached over its account route alone.
#[cfg(test)]
pub(super) async fn bootstrap(target: AccountTarget) -> anyhow::Result<EngineHandle> {
    super::remote_connection::routes::connect(
        ComputerRoutes::single(RouteTarget::Account(target)),
        &std::env::temp_dir(),
    )
    .await
}
