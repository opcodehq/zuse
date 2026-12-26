//! One computer, several ways to reach it.
//!
//! A computer has one identity, its verified device id. Its routes (a paired
//! link with its own addresses, then the account route) are tried in order,
//! and the first that answers as that computer carries the session. A route
//! that answers as another computer is refused before any request is sent on
//! it. While a lower route carries the session, the higher ones are probed
//! (periodically and whenever the network changes) and the session moves back
//! to the first that answers again. Health stays the computer's: the
//! connection is up while any route is.
use super::*;
use futures::future::BoxFuture;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

/// Opens a route's connection source.
type Open = Box<dyn Fn() -> BoxFuture<'static, Result<Arc<dyn Source>, RpcError>> + Send + Sync>;

/// One route, its connection source opened on first use.
pub(in crate::state) struct Route {
    /// For logs only: a kind, never an address or a secret.
    kind: &'static str,
    open: Open,
    source: tokio::sync::Mutex<Option<Arc<dyn Source>>>,
    link: Option<LinkWatch>,
    /// Ended for good (access revoked, account changed); never tried again.
    ended: AtomicBool,
    /// Its source's end is watched.
    watched: AtomicBool,
}

impl Route {
    pub(in crate::state) fn ready(kind: &'static str, source: Arc<dyn Source>) -> Self {
        let link = source.link_status();
        Self {
            kind,
            open: Box::new(|| Box::pin(async { Err(RpcError::Closed) })),
            source: tokio::sync::Mutex::new(Some(source)),
            link,
            ended: AtomicBool::new(false),
            watched: AtomicBool::new(false),
        }
    }

    pub(in crate::state) fn lazy(
        kind: &'static str,
        open: impl Fn() -> BoxFuture<'static, Result<Arc<dyn Source>, RpcError>> + Send + Sync + 'static,
    ) -> Self {
        Self {
            kind,
            open: Box::new(open),
            source: tokio::sync::Mutex::new(None),
            link: None,
            ended: AtomicBool::new(false),
            watched: AtomicBool::new(false),
        }
    }
}

/// How long one route may take to answer before the next is tried, unless it
/// says otherwise ([`Source::connect_limit`]).
const ROUTE_LIMIT: std::time::Duration = std::time::Duration::from_secs(30);
/// How often a higher route is tried again while a lower one is in use.
const PROBE_INTERVAL: std::time::Duration = std::time::Duration::from_secs(60);
const NONE: usize = usize::MAX;

/// The single connection source of a computer with ordered routes.
pub(in crate::state) struct Routes {
    routes: Vec<Route>,
    /// The computer's device id. Learned from the first route that answers
    /// when not known yet; every later answer must match it.
    expected: Mutex<Option<String>>,
    /// The route carrying the session, `NONE` while none does.
    in_use: AtomicUsize,
    closed: CancellationToken,
    closed_message: Mutex<&'static str>,
    /// A verified channel on a higher route, waiting to take the session over.
    standby: Mutex<Option<(zuse_rpc::reconnect::Channel, String, usize)>>,
    /// Closes the channel in use, so the reconnect loop picks up `standby`.
    current: Mutex<Option<CancellationToken>>,
    probe_now: Arc<tokio::sync::Notify>,
    probe: Mutex<Option<AbortOnDropHandle<()>>>,
    watches: Mutex<Vec<AbortOnDropHandle<()>>>,
}

impl Routes {
    pub(in crate::state) fn new(routes: Vec<Route>, expected: Option<String>) -> Arc<Self> {
        let closed = CancellationToken::new();
        if routes.is_empty() {
            closed.cancel();
        }
        Arc::new(Self {
            routes,
            expected: Mutex::new(expected),
            in_use: AtomicUsize::new(NONE),
            closed,
            closed_message: Mutex::new("This computer has no way to reach it left. Add it again."),
            standby: Mutex::new(None),
            current: Mutex::new(None),
            probe_now: Arc::new(tokio::sync::Notify::new()),
            probe: Mutex::new(None),
            watches: Mutex::new(Vec::new()),
        })
    }

    /// The route carrying the session, if any.
    pub(in crate::state) fn in_use(&self) -> Option<usize> {
        Some(self.in_use.load(Ordering::Acquire)).filter(|index| *index != NONE)
    }

    #[cfg(test)]
    pub(in crate::state) fn probe_now(&self) {
        self.probe_now.notify_one();
    }

    fn end_route(&self, index: usize, message: &'static str) {
        if self.routes[index].ended.swap(true, Ordering::AcqRel) {
            return;
        }
        tracing::info!(route = self.routes[index].kind, "computer route ended");
        *self
            .closed_message
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = message;
        if self
            .routes
            .iter()
            .all(|route| route.ended.load(Ordering::Acquire))
        {
            self.closed.cancel();
        }
    }

    async fn source(self: &Arc<Self>, index: usize) -> Result<Arc<dyn Source>, RpcError> {
        let route = &self.routes[index];
        let source = {
            let mut slot = route.source.lock().await;
            match slot.as_ref() {
                Some(source) => source.clone(),
                None => {
                    let source = (route.open)().await?;
                    *slot = Some(source.clone());
                    source
                }
            }
        };
        if !route.watched.swap(true, Ordering::AcqRel) {
            // A route whose access ends stops being tried; the others carry on.
            let token = source.cancellation();
            let message = source.closed_message();
            let this = Arc::downgrade(self);
            let closed = self.closed.clone();
            let watch = tokio::spawn(async move {
                tokio::select! {
                    _ = token.cancelled() => {
                        if let Some(this) = this.upgrade() {
                            this.end_route(index, message);
                        }
                    }
                    // Closing the computer closes every route's sockets too.
                    _ = closed.cancelled() => token.cancel(),
                }
            });
            self.watches
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(AbortOnDropHandle::new(watch));
        }
        Ok(source)
    }

    /// Reach the computer over route `index` and check who answered. `Ok(None)`:
    /// it answered as another computer and was refused.
    async fn try_route(
        self: &Arc<Self>,
        index: usize,
    ) -> Result<Option<(zuse_rpc::reconnect::Channel, String)>, RpcError> {
        let route = &self.routes[index];
        if route.ended.load(Ordering::Acquire) {
            return Err(RpcError::Closed);
        }
        let limit = {
            let source = route.source.try_lock().ok();
            source
                .as_ref()
                .and_then(|source| source.as_ref()?.connect_limit())
                .unwrap_or(ROUTE_LIMIT)
        };
        let attempt = async {
            let source = match self.source(index).await {
                Ok(source) => source,
                Err(error) => {
                    if matches!(error, RpcError::Failed(_)) {
                        self.end_route(index, "Account access ended for this computer.");
                    }
                    return Err(error);
                }
            };
            if source.cancellation().is_cancelled() {
                self.end_route(index, source.closed_message());
                return Err(RpcError::Closed);
            }
            match verify_identity(source.clone()).await {
                Ok(answer) => Ok(answer),
                Err(error) => {
                    if source.blocked_error(&error) {
                        source.cancellation().cancel();
                        self.end_route(index, source.closed_message());
                    }
                    Err(error)
                }
            }
        };
        let (mut channel, info, origin) = tokio::time::timeout(limit, attempt)
            .await
            .map_err(|_| RpcError::Transport("The computer did not answer".into()))??;
        {
            let mut expected = self.expected.lock().unwrap_or_else(|e| e.into_inner());
            match expected.as_deref() {
                Some(device) if device != info.device_id => {
                    tracing::warn!(
                        route = route.kind,
                        "a route answered as a different computer; refused"
                    );
                    return Ok(None);
                }
                Some(_) => {}
                None => *expected = Some(info.device_id.clone()),
            }
        }
        // The identity is already checked: hand it on so it is not asked twice.
        channel.engine_info = serde_json::to_value(&info).ok();
        Ok(Some((channel, origin)))
    }

    /// Wrap a verified channel so this source can close it to move the session.
    fn carry(
        &self,
        index: usize,
        channel: zuse_rpc::reconnect::Channel,
    ) -> zuse_rpc::reconnect::Channel {
        let closed = CancellationToken::new();
        let inner = channel.closed.clone();
        let outer = closed.clone();
        tokio::spawn(async move {
            tokio::select! {_=inner.cancelled()=>outer.cancel(),_=outer.cancelled()=>{}}
        });
        *self.current.lock().unwrap_or_else(|e| e.into_inner()) = Some(closed.clone());
        self.in_use.store(index, Ordering::Release);
        zuse_rpc::reconnect::Channel {
            outgoing: channel.outgoing,
            incoming: channel.incoming,
            closed,
            engine_info: channel.engine_info,
        }
    }

    /// While a lower route carries the session, keep trying the higher ones.
    fn watch_higher_routes(self: &Arc<Self>) {
        let mut probe = self.probe.lock().unwrap_or_else(|e| e.into_inner());
        if probe.is_some() || self.routes.len() < 2 {
            return;
        }
        let this = Arc::downgrade(self);
        let now = self.probe_now.clone();
        let closed = self.closed.clone();
        *probe = Some(AbortOnDropHandle::new(tokio::spawn(async move {
            let mut kicks = Kicks::subscribe();
            loop {
                kicks.drain();
                tokio::select! {biased;
                    _=closed.cancelled()=>return,
                    _=now.notified()=>{},
                    _=kicks.recv()=>{},
                    _=tokio::time::sleep(PROBE_INTERVAL)=>{},
                }
                let Some(this) = this.upgrade() else { return };
                this.try_higher_route().await;
            }
        })));
    }

    async fn try_higher_route(self: &Arc<Self>) {
        let Some(in_use) = self.in_use() else { return };
        if self
            .standby
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_some()
        {
            return;
        }
        for index in 0..in_use {
            if let Ok(Some((channel, origin))) = self.try_route(index).await {
                tracing::info!(
                    route = self.routes[index].kind,
                    "moving back to a higher route"
                );
                *self.standby.lock().unwrap_or_else(|e| e.into_inner()) =
                    Some((channel, origin, index));
                if let Some(current) = self
                    .current
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .take()
                {
                    current.cancel();
                }
                return;
            }
        }
    }
}

#[async_trait]
impl Source for Routes {
    fn cancellation(&self) -> CancellationToken {
        self.closed.clone()
    }
    fn closed_message(&self) -> &'static str {
        *self
            .closed_message
            .lock()
            .unwrap_or_else(|e| e.into_inner())
    }
    fn blocked_error(&self, _: &RpcError) -> bool {
        self.closed.is_cancelled()
    }
    fn retry(&self, failed: bool) {
        if let Some(index) = self.in_use()
            && let Ok(guard) = self.routes[index].source.try_lock()
            && let Some(source) = guard.as_ref()
        {
            source.retry(failed);
        }
    }
    async fn connect(self: Arc<Self>) -> Result<(zuse_rpc::reconnect::Channel, String), RpcError> {
        self.in_use.store(NONE, Ordering::Release);
        let standby = self
            .standby
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        if let Some((channel, origin, index)) = standby
            && !channel.closed.is_cancelled()
        {
            return Ok((self.carry(index, channel), origin));
        }
        let mut refused = false;
        let mut last = None;
        for index in 0..self.routes.len() {
            match self.try_route(index).await {
                Ok(Some((channel, origin))) => {
                    if index > 0 {
                        self.watch_higher_routes();
                    }
                    return Ok((self.carry(index, channel), origin));
                }
                Ok(None) => refused = true,
                Err(error) => last = Some(error),
            }
        }
        if self.closed.is_cancelled() {
            return Err(RpcError::Failed(self.closed_message().into()));
        }
        Err(if refused {
            RpcError::Transport("The computer answered as a different computer".into())
        } else {
            last.unwrap_or_else(|| RpcError::Transport("No way to reach the computer".into()))
        })
    }
    async fn connected(&self, origin: &str) {
        let Some(index) = self.in_use() else { return };
        let source = self.routes[index].source.lock().await.clone();
        if let Some(source) = source {
            source.connected(origin).await;
        }
    }
    fn connect_limit(&self) -> Option<std::time::Duration> {
        self.routes
            .iter()
            .filter_map(|route| route.source.try_lock().ok()?.as_ref()?.connect_limit())
            .max()
    }
    fn link_status(&self) -> Option<LinkWatch> {
        self.routes.iter().find_map(|route| route.link.clone())
    }
}

/// Connect a computer over its routes, in order.
pub(in crate::state) async fn connect(
    routes: crate::state::ComputerRoutes,
    data_dir: &std::path::Path,
) -> anyhow::Result<EngineHandle> {
    let expected = routes.expected_device().map(str::to_owned);
    let routes = routes
        .routes
        .into_iter()
        .map(|route| match route {
            crate::state::RouteTarget::Paired(target) => {
                // Learned addresses persist so the next launch can start on
                // the fastest one. They contain no pairing secret.
                let host = zuse_rpc::paired_link::PairedHost::new(
                    &target,
                    Some(&data_dir.join("paired-routes")),
                );
                Route::ready(
                    "paired",
                    Arc::new(Pairing {
                        target,
                        host,
                        closed: CancellationToken::new(),
                    }),
                )
            }
            crate::state::RouteTarget::Wsl(distro) => {
                Route::ready("wsl", crate::state::wsl_connection::route(distro))
            }
            crate::state::RouteTarget::Account(target) => Route::lazy("account", move || {
                let target = target.clone();
                Box::pin(super::super::account_connection::route(target))
            }),
        })
        .collect();
    bootstrap(Routes::new(routes, expected), None).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    /// A route that answers as `device` while it is up.
    struct Fake {
        device: Mutex<String>,
        origin: String,
        up: AtomicBool,
        dials: AtomicUsize,
        closed: CancellationToken,
        /// The far ends of open channels: requests sent on each, and its close.
        ends: Mutex<Vec<(tokio::sync::mpsc::Receiver<String>, CancellationToken)>>,
        /// Kept so open channels stay open.
        replies: Mutex<Vec<tokio::sync::mpsc::Sender<String>>>,
    }

    impl Fake {
        fn new(origin: &str, device: &str, up: bool) -> Arc<Self> {
            Arc::new(Self {
                device: Mutex::new(device.into()),
                origin: origin.into(),
                up: AtomicBool::new(up),
                dials: AtomicUsize::new(0),
                closed: CancellationToken::new(),
                ends: Mutex::new(Vec::new()),
                replies: Mutex::new(Vec::new()),
            })
        }
        fn set_up(&self, up: bool) {
            self.up.store(up, Ordering::SeqCst);
            if !up {
                for (_, closed) in self.ends.lock().unwrap().iter() {
                    closed.cancel();
                }
            }
        }
        /// Every request any channel of this route carried.
        fn requests(&self) -> Vec<String> {
            let mut seen = Vec::new();
            for (requests, _) in self.ends.lock().unwrap().iter_mut() {
                while let Ok(request) = requests.try_recv() {
                    seen.push(request);
                }
            }
            seen
        }
    }

    #[async_trait]
    impl Source for Fake {
        fn cancellation(&self) -> CancellationToken {
            self.closed.clone()
        }
        fn closed_message(&self) -> &'static str {
            "ended"
        }
        async fn connect(
            self: Arc<Self>,
        ) -> Result<(zuse_rpc::reconnect::Channel, String), RpcError> {
            self.dials.fetch_add(1, Ordering::SeqCst);
            if !self.up.load(Ordering::SeqCst) {
                return Err(RpcError::Transport("down".into()));
            }
            let (outgoing, requests) = tokio::sync::mpsc::channel(16);
            let (reply, incoming) = tokio::sync::mpsc::channel(16);
            let closed = CancellationToken::new();
            self.ends.lock().unwrap().push((requests, closed.clone()));
            self.replies.lock().unwrap().push(reply);
            let info = EngineInfo {
                device_id: self.device.lock().unwrap().clone(),
                device_name: None,
                workspace_scope: WorkspaceScope::Local,
                cursor_sdk_version: None,
                capabilities: vec![],
                profile_id: None,
            };
            Ok((
                zuse_rpc::reconnect::Channel {
                    outgoing,
                    incoming,
                    closed,
                    engine_info: Some(serde_json::to_value(info).unwrap()),
                },
                self.origin.clone(),
            ))
        }
    }

    fn routes(fakes: &[&Arc<Fake>], expected: Option<&str>) -> Arc<Routes> {
        Routes::new(
            fakes
                .iter()
                .map(|fake| Route::ready("test", (*fake).clone()))
                .collect(),
            expected.map(str::to_owned),
        )
    }

    fn url(engine: &EngineHandle) -> String {
        match engine.inner.mode() {
            EngineMode::Remote { url } => url,
            _ => unreachable!(),
        }
    }

    async fn eventually(mut done: impl FnMut() -> bool) {
        tokio::time::timeout(Duration::from_secs(10), async {
            while !done() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("condition never held");
    }

    #[tokio::test]
    async fn routes_are_tried_in_order_and_the_first_that_answers_is_used() {
        let direct = Fake::new("http://10.0.0.2:7000", "desk", true);
        let account = Fake::new("https://relay.example", "desk", true);
        let engine = bootstrap(routes(&[&direct, &account], Some("desk")), None)
            .await
            .unwrap();
        assert_eq!(url(&engine), "http://10.0.0.2:7000");
        assert_eq!(account.dials.load(Ordering::SeqCst), 0, "never needed");

        // The first is down: the next carries the session.
        let direct = Fake::new("http://10.0.0.2:7000", "desk", false);
        let account = Fake::new("https://relay.example", "desk", true);
        let engine = bootstrap(routes(&[&direct, &account], Some("desk")), None)
            .await
            .unwrap();
        assert_eq!(url(&engine), "https://relay.example");
        assert_eq!(direct.dials.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn a_route_that_answers_as_another_computer_is_refused() {
        let stranger = Fake::new("http://10.0.0.9:7000", "someone-else", true);
        let account = Fake::new("https://relay.example", "desk", true);
        let source = routes(&[&stranger, &account], Some("desk"));
        let engine = bootstrap(source.clone(), None).await.unwrap();
        assert_eq!(url(&engine), "https://relay.example");
        assert_eq!(engine.engine_info.device_id, "desk");
        assert_eq!(source.in_use(), Some(1));
        // The fake never replies; only where the request went matters.
        let _ = tokio::time::timeout(
            Duration::from_millis(200),
            engine.client().call("Write", serde_json::json!({})),
        )
        .await;
        assert!(
            stranger.requests().is_empty(),
            "nothing is ever sent to the wrong computer"
        );
        assert!(!account.requests().is_empty());

        // With only the wrong computer answering there is no connection.
        let stranger = Fake::new("http://10.0.0.9:7000", "someone-else", true);
        let error = bootstrap(routes(&[&stranger], Some("desk")), None)
            .await
            .err()
            .unwrap();
        assert!(error.to_string().contains("different computer"), "{error}");
        assert!(stranger.requests().is_empty());
    }

    #[tokio::test]
    async fn an_unknown_computer_is_learned_from_the_first_answer_and_then_held() {
        let first = Fake::new("http://10.0.0.2:7000", "desk", true);
        let second = Fake::new("https://relay.example", "desk", true);
        let source = routes(&[&first, &second], None);
        let engine = bootstrap(source.clone(), None).await.unwrap();
        assert_eq!(engine.engine_info.device_id, "desk");
        // The first route now leads to another machine: it is refused and the
        // session moves to the second, which is still the same computer.
        *first.device.lock().unwrap() = "imposter".into();
        first.set_up(false);
        first.set_up(true);
        eventually(|| source.in_use() == Some(1)).await;
        assert_eq!(url(&engine), "https://relay.example");
    }

    #[tokio::test]
    async fn the_session_moves_back_to_a_higher_route_when_it_answers_again() {
        let direct = Fake::new("http://10.0.0.2:7000", "desk", false);
        let account = Fake::new("https://relay.example", "desk", true);
        let source = routes(&[&direct, &account], Some("desk"));
        let engine = bootstrap(source.clone(), None).await.unwrap();
        assert_eq!(source.in_use(), Some(1));

        direct.set_up(true);
        source.probe_now();
        eventually(|| source.in_use() == Some(0) && url(&engine) == "http://10.0.0.2:7000").await;

        // It falls back again when the direct route goes away.
        direct.set_up(false);
        eventually(|| source.in_use() == Some(1)).await;
        assert_eq!(url(&engine), "https://relay.example");
    }

    #[tokio::test]
    async fn a_route_whose_access_ended_is_skipped_and_the_computer_ends_with_the_last() {
        let direct = Fake::new("http://10.0.0.2:7000", "desk", true);
        let account = Fake::new("https://relay.example", "desk", true);
        let source = routes(&[&direct, &account], Some("desk"));
        let engine = bootstrap(source.clone(), None).await.unwrap();
        direct.closed.cancel();
        direct.set_up(false);
        eventually(|| source.in_use() == Some(1)).await;
        assert!(!engine.connection_stopped());
        let dials = direct.dials.load(Ordering::SeqCst);
        account.closed.cancel();
        account.set_up(false);
        eventually(|| engine.connection_stopped()).await;
        assert_eq!(
            direct.dials.load(Ordering::SeqCst),
            dials,
            "an ended route is not retried"
        );
    }
}
