//! Zuse Relay on this computer: on or off, through whom, and kept that way.
mod account;

use serde::{Deserialize, Serialize};
use std::{
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::{sync::Mutex, task::JoinHandle};
use tokio_util::sync::CancellationToken;
use zuse_protocol::phone_relay::Problem;
use zuse_serve::{
    BrowserServer,
    relay::{HostStatus, HostToken, Login, Operator, Report},
};

/// How long to wait for the relay before showing how it stands.
const FIRST_LOGIN: Duration = Duration::from_secs(10);
/// Whether the service offers the relay is asked again after this.
const OFFER: Duration = Duration::from_secs(10 * 60);

/// Without a relay of their own, people use Zuse's with their account.
#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Start {
    #[serde(default)]
    pub origin: Option<String>,
    #[serde(default)]
    pub host_token_file: Option<PathBuf>,
}
#[derive(Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    pub running: bool,
    pub configured: bool,
    pub auto_start: bool,
    pub origin: Option<String>,
    pub sockets: usize,
    pub sessions: usize,
    pub error: Option<String>,
    /// Zuse's relay with the account signed in here, not one people run.
    pub account: bool,
    /// The relay can tell this computer about devices that want it.
    pub connected: bool,
    /// On, with no paired device to connect for yet.
    pub idle: bool,
    /// Other apps may ask for this computer. `apps` is where, once known.
    pub apps_on: bool,
    pub apps: Option<String>,
    /// Why not. While the relay is off: why it can't be turned on.
    pub problem: Option<Problem>,
    /// Set while the account's traffic for the day is used up.
    pub paused_until: Option<i64>,
}
/// Version 1 is always someone's own relay; version 2 is Zuse's.
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Saved {
    version: u32,
    device_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    origin: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    host_token_file: Option<PathBuf>,
    auto_start: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    apps: Option<Apps>,
}
/// Turned off, the seed stays: apps that were connected find the computer at
/// the same address when it is on again.
#[derive(Clone, Serialize, Deserialize)]
struct Apps {
    seed: String,
    on: bool,
}
impl Saved {
    fn seed(&self) -> Option<String> {
        let apps = self.apps.as_ref().filter(|apps| apps.on)?;
        Some(apps.seed.clone())
    }
    /// The relay someone runs themselves, with its credential.
    fn own(&self) -> Option<(&str, &Path)> {
        Some((self.origin.as_deref()?, self.host_token_file.as_deref()?))
    }
}
fn read_saved(profile: &Path, device: &str) -> anyhow::Result<Option<Saved>> {
    let file = match std::fs::File::open(profile.join("relay-access.json")) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let mut bytes = Vec::new();
    file.take(16_385).read_to_end(&mut bytes)?;
    anyhow::ensure!(
        bytes.len() <= 16_384,
        "Relay settings exceed their size limit"
    );
    let saved: Saved = serde_json::from_slice(&bytes)?;
    anyhow::ensure!(
        saved.version == if saved.own().is_some() { 1 } else { 2 } && saved.device_id == device,
        "Relay settings belong to another profile"
    );
    if let Some((origin, token)) = saved.own() {
        anyhow::ensure!(
            token.is_absolute(),
            "Relay credential path must be absolute"
        );
        zuse_serve::relay::validate_origin(origin)?;
    }
    Ok(Some(saved))
}
fn write_saved(profile: &Path, saved: &Saved) -> anyhow::Result<()> {
    std::fs::create_dir_all(profile)?;
    let bytes = serde_json::to_vec_pretty(saved)?;
    anyhow::ensure!(
        bytes.len() < 16_384,
        "Relay settings exceed their size limit"
    );
    let mut file = tempfile::NamedTempFile::new_in(profile)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.as_file()
            .set_permissions(std::fs::Permissions::from_mode(0o600))?;
    }
    file.write_all(&bytes)?;
    file.write_all(b"\n")?;
    file.as_file().sync_all()?;
    file.persist(profile.join("relay-access.json"))?;
    #[cfg(unix)]
    std::fs::File::open(profile)?.sync_all()?;
    Ok(())
}
struct Running {
    stop: CancellationToken,
    task: JoinHandle<anyhow::Result<()>>,
}
#[derive(Default)]
struct State {
    running: Option<Running>,
    saved: Option<Saved>,
    error: Option<String>,
    /// What the service last said about offering the relay, when, and to whom.
    offer: Option<(Instant, String, Option<Problem>)>,
}
impl State {
    fn own(&self) -> bool {
        self.saved
            .as_ref()
            .is_some_and(|saved| saved.own().is_some())
    }
    fn status(&self, report: Report) -> Status {
        let running = self.running.is_some();
        let own_origin = || self.saved.as_ref()?.origin.clone();
        Status {
            running,
            configured: self.saved.is_some(),
            auto_start: self.saved.as_ref().is_some_and(|saved| saved.auto_start),
            origin: report.origin.or_else(own_origin),
            sockets: usize::from(report.connected) + report.sessions,
            sessions: report.sessions,
            error: self.error.clone(),
            account: !self.own(),
            connected: report.connected,
            idle: report.idle,
            apps_on: running
                && self
                    .saved
                    .as_ref()
                    .is_some_and(|saved| saved.seed().is_some()),
            apps: report.apps,
            problem: report.problem,
            paused_until: report.paused_until,
        }
    }
}
struct Shared {
    services:
        std::sync::RwLock<Option<(Arc<dyn zuse_rpc::RpcService>, Arc<dyn zuse_rpc::RpcService>)>>,
    profile: PathBuf,
    device: String,
    pairings: zuse_remote::authority::Authority,
    slots: Arc<tokio::sync::Semaphore>,
    sessions: Arc<zuse_serve::PairedSessions>,
    advertised: tokio::sync::watch::Sender<Vec<zuse_remote::Route>>,
    closed: CancellationToken,
    account: std::sync::RwLock<Option<Arc<account::Account>>>,
    host: HostStatus,
    apps: tokio::sync::watch::Sender<Option<String>>,
    state: Mutex<State>,
}
#[derive(Clone)]
pub struct RelayAccess(Arc<Shared>);
pub struct Owner(RelayAccess);
impl Drop for Owner {
    fn drop(&mut self) {
        self.begin_close();
    }
}
impl Owner {
    pub fn new(
        profile: PathBuf,
        device: String,
        pairings: zuse_remote::authority::Authority,
        slots: Arc<tokio::sync::Semaphore>,
    ) -> Self {
        let state = match read_saved(&profile, &device) {
            Ok(saved) => State { saved, ..Default::default() },
            Err(_) => State { error: Some("Saved relay settings could not be loaded. Enter the relay configuration again.".into()), ..Default::default() },
        };
        Self(RelayAccess(Arc::new(Shared {
            services: std::sync::RwLock::new(None),
            profile,
            device,
            pairings,
            slots,
            sessions: Arc::default(),
            advertised: tokio::sync::watch::Sender::new(vec![]),
            closed: CancellationToken::new(),
            account: Default::default(),
            host: HostStatus::default(),
            apps: tokio::sync::watch::Sender::new(None),
            state: Mutex::new(state),
        })))
    }
    /// Share one session table and route list with the other listeners.
    pub fn with_paired_state(
        mut self,
        sessions: Arc<zuse_serve::PairedSessions>,
        advertised: tokio::sync::watch::Sender<Vec<zuse_remote::Route>>,
    ) -> Self {
        let shared = Arc::get_mut(&mut self.0.0).expect("configure before sharing relay access");
        shared.sessions = sessions;
        shared.advertised = advertised;
        self
    }
    pub fn control(&self) -> RelayAccess {
        self.0.clone()
    }
    pub fn begin_close(&self) {
        self.0.0.closed.cancel();
    }
    pub async fn close(&self) {
        self.begin_close();
        self.0.halt().await;
    }
}
impl RelayAccess {
    pub(crate) fn set_services(
        &self,
        public: Arc<dyn zuse_rpc::RpcService>,
        gateway: Arc<dyn zuse_rpc::RpcService>,
    ) {
        *self
            .0
            .services
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some((public, gateway));
    }

    /// Whose account Zuse's relay is used with.
    pub(crate) fn attach(&self, identity: crate::cloud::identity::CloudIdentity) {
        *self
            .0
            .account
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) =
            Some(Arc::new(account::Account::new(identity)));
    }
    fn account(&self) -> Option<Arc<account::Account>> {
        self.0
            .account
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }
    /// The relay's address for paired devices, while it is on.
    pub(crate) fn watch(&self) -> tokio::sync::watch::Receiver<Report> {
        self.0.host.watch()
    }
    /// Why Zuse's relay couldn't be turned on right now, if so.
    async fn offered(&self, state: &mut State) -> Option<Problem> {
        let Some((login, account)) = self
            .account()
            .and_then(|login| Some((login.clone(), login.signed_in()?)))
        else {
            return Some(Problem::SignedOut);
        };
        if let Some((asked, by, answer)) = &state.offer
            && *by == account
            && asked.elapsed() < OFFER
        {
            return *answer;
        }
        let asked = tokio::time::timeout(Duration::from_secs(3), login.login()).await;
        let answer = asked.unwrap_or(Err(Problem::Unreachable)).err();
        if answer != Some(Problem::Unreachable) {
            state.offer = Some((Instant::now(), account, answer));
        }
        answer
    }

    pub async fn status(&self) -> Status {
        if self.0.closed.is_cancelled() {
            return Status::default();
        }
        let mut state = self.0.state.lock().await;
        if state.running.as_ref().is_some_and(|r| r.task.is_finished()) {
            let running = state.running.take().unwrap();
            let _ = running.task.await;
            state.error =
                Some("Relay access stopped. Check its configuration and start it again.".into());
        }
        let mut status = state.status(self.0.host.report());
        if !status.running && status.account {
            status.problem = self.offered(&mut state).await;
        }
        status
    }
    // All starts, saved restoration and preference writes share one admission
    // lock. Shutdown owns a separate cancellation token and always wins admission.
    fn activate(
        &self,
        state: &mut State,
        saved: Saved,
        persist: bool,
        service: Arc<dyn zuse_rpc::RpcService>,
    ) -> anyhow::Result<Status> {
        anyhow::ensure!(!self.0.closed.is_cancelled(), "The engine is shutting down");
        if state.running.as_ref().is_some_and(|r| r.task.is_finished()) {
            state.running.take();
        }
        anyhow::ensure!(
            state.running.is_none(),
            "Stop relay access before changing its configuration"
        );
        let login: Arc<dyn Login> = match saved.own() {
            Some((origin, token)) => Arc::new(Operator {
                origin: origin.to_owned(),
                token: HostToken::read_file(token)?,
            }),
            None => self
                .account()
                .ok_or_else(|| anyhow::anyhow!("Sign in to Zuse first"))?,
        };
        let stop = self.0.closed.child_token();
        let (service, gateway) = self
            .0
            .services
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
            .unwrap_or_else(|| (service.clone(), service));
        let browser = BrowserServer::new(
            service,
            BrowserServer::load_or_create_token(&self.0.profile)?,
            None,
        )?
        .with_gateway_service(gateway)
        .with_pairings(self.0.pairings.clone(), self.0.device.clone())
        .with_pairing_slots(self.0.slots.clone())
        .with_paired_sessions(self.0.sessions.clone())
        .with_advertised_routes(self.0.advertised.subscribe())
        .with_shutdown_token(stop.clone());
        if persist {
            write_saved(&self.0.profile, &saved)?;
        }
        let host = self.0.host.clone();
        host.forget();
        self.0.apps.send_replace(saved.seed());
        let apps = self.0.apps.subscribe();
        let task = tokio::spawn(zuse_serve::relay::serve_host(browser, login, apps, host));
        state.running = Some(Running { stop, task });
        state.saved = Some(saved);
        state.error = None;
        Ok(state.status(self.0.host.report()))
    }
    /// How the relay stands once the first login has been answered.
    async fn settled(&self) -> anyhow::Result<Status> {
        let mut host = self.0.host.watch();
        let known = host.wait_for(|report| report.origin.is_some() || report.problem.is_some());
        let _ = tokio::time::timeout(FIRST_LOGIN, known).await;
        Ok(self.status().await)
    }
    pub async fn start(
        &self,
        options: Start,
        service: Arc<dyn zuse_rpc::RpcService>,
    ) -> anyhow::Result<Status> {
        let own = match (options.origin, options.host_token_file) {
            (Some(origin), Some(token)) => Some((
                zuse_serve::relay::validate_origin(&origin)?,
                std::fs::canonicalize(token)?,
            )),
            (None, None) => None,
            _ => anyhow::bail!("A relay of your own needs its address and its credential file"),
        };
        let mut state = self.0.state.lock().await;
        let apps = state.saved.as_ref().and_then(|saved| saved.apps.clone());
        let saved = match own {
            Some((origin, token)) => Saved {
                version: 1,
                device_id: self.0.device.clone(),
                origin: Some(origin),
                host_token_file: Some(token),
                auto_start: state.own() && state.saved.as_ref().is_some_and(|s| s.auto_start),
                apps,
            },
            // Zuse's relay is a switch: on also means on after a restart.
            None => Saved {
                version: 2,
                device_id: self.0.device.clone(),
                origin: None,
                host_token_file: None,
                auto_start: true,
                apps,
            },
        };
        let already = saved.own().is_none() && !state.own() && state.running.is_some();
        if !already {
            self.activate(&mut state, saved, true, service)?;
        }
        drop(state);
        self.settled().await
    }
    pub async fn resume(&self, service: Arc<dyn zuse_rpc::RpcService>) -> anyhow::Result<Status> {
        let mut state = self.0.state.lock().await;
        let saved = state
            .saved
            .clone()
            .ok_or_else(|| anyhow::anyhow!("Configure relay access first"))?;
        self.activate(&mut state, saved, false, service)?;
        drop(state);
        self.settled().await
    }
    /// Whether other apps may ask for this computer. Needs the relay, so on
    /// turns that on too.
    pub async fn set_apps(
        &self,
        on: bool,
        service: Arc<dyn zuse_rpc::RpcService>,
    ) -> anyhow::Result<Status> {
        let (running, own) = {
            let state = self.0.state.lock().await;
            (state.running.is_some(), state.own())
        };
        if on && !running {
            if own {
                self.resume(service).await?;
            } else {
                self.start(Start::default(), service).await?;
            }
        }
        let mut state = self.0.state.lock().await;
        anyhow::ensure!(!self.0.closed.is_cancelled(), "The engine is shutting down");
        if let Some(mut saved) = state.saved.clone() {
            let seed = match saved.apps.take() {
                Some(apps) => apps.seed,
                None => uuid::Uuid::new_v4().simple().to_string(),
            };
            saved.apps = Some(Apps { seed, on });
            write_saved(&self.0.profile, &saved)?;
            self.0.apps.send_replace(saved.seed());
            state.saved = Some(saved);
        }
        drop(state);
        let mut host = self.0.host.watch();
        let known = host.wait_for(|report| report.apps.is_some() == on || report.problem.is_some());
        let _ = tokio::time::timeout(FIRST_LOGIN, known).await;
        Ok(self.status().await)
    }
    pub async fn set_auto_start(&self, enabled: bool) -> anyhow::Result<Status> {
        let mut state = self.0.state.lock().await;
        anyhow::ensure!(!self.0.closed.is_cancelled(), "The engine is shutting down");
        let mut saved = state
            .saved
            .clone()
            .ok_or_else(|| anyhow::anyhow!("Configure relay access first"))?;
        if let Some((_, token)) = saved.own().filter(|_| enabled) {
            HostToken::read_file(token)?;
        }
        saved.auto_start = enabled;
        write_saved(&self.0.profile, &saved)?;
        state.saved = Some(saved);
        Ok(state.status(self.0.host.report()))
    }
    /// Called once by runtime assembly, after the complete RPC service exists.
    /// A bad/missing credential disables this boot's connector, not the engine.
    pub async fn restore_on_startup(&self, service: Arc<dyn zuse_rpc::RpcService>) {
        let mut state = self.0.state.lock().await;
        let Some(saved) = state.saved.clone().filter(|s| s.auto_start) else {
            return;
        };
        if state.running.is_some() || self.0.closed.is_cancelled() {
            return;
        }
        if self.activate(&mut state, saved, false, service).is_err() {
            state.error = Some("Automatic relay startup failed. Check the saved relay URL and private credential file, then start again.".into());
        }
    }
    /// Turned off by a person. Zuse's relay then also stays off.
    pub async fn stop(&self) -> anyhow::Result<Status> {
        self.halt().await;
        let mut state = self.0.state.lock().await;
        if let Some(saved) = state.saved.clone().filter(|saved| saved.own().is_none()) {
            let saved = Saved {
                auto_start: false,
                ..saved
            };
            write_saved(&self.0.profile, &saved)?;
            state.saved = Some(saved);
        }
        drop(state);
        Ok(self.status().await)
    }
    async fn halt(&self) {
        let mut state = self.0.state.lock().await;
        if let Some(running) = state.running.take() {
            running.stop.cancel();
            let mut task = running.task;
            if tokio::time::timeout(Duration::from_secs(5), &mut task)
                .await
                .is_err()
            {
                task.abort();
                let _ = task.await;
            }
        }
        state.error = None;
        self.0.host.forget();
    }
}
