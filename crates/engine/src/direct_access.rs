//! Direct paired access over the local network and Tailscale, and the list of
//! routes this host offers its paired devices.
//!
//! The main listener serves only encrypted paired RPC: no application files,
//! no cookie sessions and nothing readable without the pairing secret. That is
//! why plain HTTP is acceptable on it, and it still refuses peers outside
//! private address space.
//!
//! Browsers need more. The app uses shared memory and WebGPU, which only exist
//! in a secure context, so a second listener serves it over HTTPS with a
//! certificate generated for this computer. Browsers warn about that
//! certificate once. Tailscale HTTPS reaches the app through a loopback
//! listener instead, with a certificate browsers already trust.
use serde::{Deserialize, Serialize};
use std::{
    net::{IpAddr, SocketAddr},
    path::{Path, PathBuf},
    process::Stdio,
    sync::Arc,
    time::Duration,
};
use tokio::{
    net::TcpListener,
    sync::{Mutex, Notify, watch},
    task::JoinHandle,
};
use tokio_util::sync::CancellationToken;
use zuse_remote::{
    Route, RouteKind,
    routes::{is_private_host, is_tailnet_host},
};
use zuse_serve::{BrowserServer, PairedSessions, TlsConfig};
mod requests;
pub use requests::Waiting;

pub const DEFAULT_PORT: u16 = 27657;
/// Tailscale HTTPS uses the standard port when nothing else on this machine
/// claimed it, so the address is just `https://name.tailnet.ts.net`.
const SERVE_STANDARD_PORT: u16 = 443;
const SERVE_HTTPS_PORT: u16 = 27658;
const LAN_HTTPS_PORT: u16 = 27659;
const FILE: &str = "direct-access.json";
const LAN_CERTIFICATE: &str = "lan-https.json";
const MAX_CERTIFICATE_BYTES: u64 = 64 * 1024;
const MAX_CERTIFICATE_ADDRESSES: usize = 32;
const REFRESH: Duration = Duration::from_secs(15);
const TAILSCALE_TIMEOUT: Duration = Duration::from_secs(3);
const CLOUD_METADATA: &str = "169.254.169.254:80";
const CLOUD_METADATA_TIMEOUT: Duration = Duration::from_millis(300);

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Start {
    #[serde(default)]
    pub port: Option<u16>,
    /// Publish over Tailscale HTTPS. Absent follows the tailnet choice.
    #[serde(default)]
    pub tailscale_serve: Option<bool>,
    /// Offer the local network. Absent keeps the saved choice (on by default).
    #[serde(default)]
    pub lan: Option<bool>,
    /// Offer the tailnet (Tailscale or Headscale). Absent keeps the saved choice.
    #[serde(default)]
    pub tailnet: Option<bool>,
}
#[derive(Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    pub running: bool,
    pub enabled: bool,
    pub port: Option<u16>,
    pub tailscale_available: bool,
    /// Where Tailscale stands on this computer, so settings can say what to do next.
    pub tailscale_state: TailscaleState,
    /// The sign-in page Tailscale is waiting on, when it has one.
    pub tailscale_login_url: Option<String>,
    /// This computer's MagicDNS name on the tailnet.
    pub tailscale_name: Option<String>,
    /// The operating system of this host, for setup steps that differ by platform.
    pub host_os: &'static str,
    pub tailscale_serve: bool,
    /// Why Tailscale HTTPS is not available, when it was asked for.
    pub tailscale_serve_problem: Option<String>,
    /// Which networks are offered when running.
    pub lan: bool,
    pub tailnet: bool,
    pub routes: Vec<Route>,
    pub browser_origin: Option<String>,
    pub browser_self_signed: bool,
    pub error: Option<String>,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Saved {
    version: u32,
    device_id: String,
    port: u16,
    tailscale_serve: bool,
    enabled: bool,
    #[serde(default = "offered")]
    lan: bool,
    #[serde(default = "offered")]
    tailnet: bool,
    /// The Tailscale HTTPS port Zuse claimed, so it can reclaim and release it.
    #[serde(default)]
    serve_port: Option<u16>,
}
/// Settings saved before networks could be chosen offered both.
fn offered() -> bool {
    true
}
impl Saved {
    /// Whether a peer at `ip` reaches this host over a network the user offers.
    fn admits(&self, ip: IpAddr) -> bool {
        if ip.is_loopback() {
            return true;
        }
        if is_tailnet_host(&ip.to_string()) {
            self.tailnet
        } else {
            self.lan
        }
    }
    fn offers(&self, kind: RouteKind) -> bool {
        match kind {
            RouteKind::Lan => self.lan,
            RouteKind::Tailnet => self.tailnet,
            _ => true,
        }
    }
}
fn read_saved(profile: &Path, device: &str) -> anyhow::Result<Option<Saved>> {
    let bytes = match std::fs::read(profile.join(FILE)) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    anyhow::ensure!(
        bytes.len() <= 16_384,
        "Direct access settings are too large"
    );
    let saved: Saved = serde_json::from_slice(&bytes)?;
    anyhow::ensure!(
        saved.version == 1 && saved.device_id == device,
        "Direct access settings belong to another profile"
    );
    Ok(Some(saved))
}
fn write_private(profile: &Path, name: &str, bytes: &[u8]) -> anyhow::Result<()> {
    use std::io::Write;
    std::fs::create_dir_all(profile)?;
    let mut file = tempfile::NamedTempFile::new_in(profile)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.as_file()
            .set_permissions(std::fs::Permissions::from_mode(0o600))?;
    }
    file.write_all(bytes)?;
    file.as_file().sync_all()?;
    file.persist(profile.join(name))?;
    Ok(())
}
fn write_saved(profile: &Path, saved: &Saved) -> anyhow::Result<()> {
    write_private(profile, FILE, &serde_json::to_vec_pretty(saved)?)
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct LanCertificate {
    addresses: Vec<IpAddr>,
    certificate: String,
    key: String,
}
fn read_lan_certificate(profile: &Path) -> Option<LanCertificate> {
    let path = profile.join(LAN_CERTIFICATE);
    if std::fs::metadata(&path).ok()?.len() > MAX_CERTIFICATE_BYTES {
        return None;
    }
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}
/// This computer's stable browser certificate. Earlier addresses stay on it,
/// so returning to a known network does not bring the browser warning back.
fn lan_certificate(profile: &Path, current: &[IpAddr]) -> anyhow::Result<TlsConfig> {
    let saved = read_lan_certificate(profile);
    if let Some(saved) = &saved
        && current.iter().all(|ip| saved.addresses.contains(ip))
        && let Ok(config) = TlsConfig::from_pem(saved.certificate.as_bytes(), saved.key.as_bytes())
    {
        return Ok(config);
    }
    let mut addresses = current.to_vec();
    for ip in saved.into_iter().flat_map(|saved| saved.addresses) {
        if !addresses.contains(&ip) {
            addresses.push(ip);
        }
    }
    addresses.truncate(MAX_CERTIFICATE_ADDRESSES);
    let names = addresses
        .iter()
        .map(IpAddr::to_string)
        .chain(["localhost".to_owned()])
        .collect::<Vec<_>>();
    let rcgen::CertifiedKey { cert, signing_key } = rcgen::generate_simple_self_signed(names)?;
    let generated = LanCertificate {
        addresses,
        certificate: cert.pem(),
        key: signing_key.serialize_pem(),
    };
    write_private(
        profile,
        LAN_CERTIFICATE,
        &serde_json::to_vec_pretty(&generated)?,
    )?;
    TlsConfig::from_pem(generated.certificate.as_bytes(), generated.key.as_bytes())
}
fn certificate_addresses(interfaces: &[(String, IpAddr)]) -> Vec<IpAddr> {
    let mut addresses: Vec<IpAddr> = interfaces
        .iter()
        .filter(|(name, ip)| {
            let text = ip.to_string();
            ip.is_ipv4()
                && !ip.is_loopback()
                && !is_virtual_interface(name)
                && (is_private_host(&text) || is_tailnet_host(&text))
        })
        .map(|(_, ip)| *ip)
        .collect();
    addresses.sort();
    addresses.dedup();
    addresses
}

/// Interface names of container and VM bridges, whose addresses no other
/// device can reach.
fn is_virtual_interface(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    [
        "docker", "br-", "veth", "virbr", "vmnet", "vboxnet", "podman", "cni", "flannel", "kube",
        "zt", "wg",
    ]
    .iter()
    .any(|prefix| name.starts_with(prefix))
}
fn origin_for(ip: IpAddr, port: u16) -> String {
    format!("http://{}", SocketAddr::new(ip, port))
}

/// Routes for the listener's port. Advertised addresses are only hints: every
/// client still proves a route by completing Noise through it.
fn interface_routes(
    interfaces: &[(String, IpAddr)],
    tailnet_addresses: &[IpAddr],
    port: u16,
    on_cloud_vm: bool,
) -> Vec<Route> {
    let tailscale_interfaces: Vec<&str> = interfaces
        .iter()
        .filter(|(name, ip)| {
            name.to_ascii_lowercase().starts_with("tailscale")
                || (ip.is_ipv6() && is_tailnet_host(&ip.to_string()))
        })
        .map(|(name, _)| name.as_str())
        .collect();
    let mut routes: Vec<Route> = interfaces
        .iter()
        .filter_map(|(name, ip)| {
            let IpAddr::V4(v4) = ip else { return None };
            if v4.is_loopback() || v4.is_link_local() {
                return None;
            }
            let text = v4.to_string();
            // The tailnet's range is shared with other carrier-grade NAT users.
            if is_tailnet_host(&text) {
                let confirmed =
                    tailscale_interfaces.contains(&name.as_str()) || tailnet_addresses.contains(ip);
                return confirmed.then(|| Route {
                    kind: RouteKind::Tailnet,
                    origin: origin_for(*ip, port),
                });
            }
            // A cloud VM's private network belongs to its provider.
            (!on_cloud_vm && is_private_host(&text) && !is_virtual_interface(name)).then(|| Route {
                kind: RouteKind::Lan,
                origin: origin_for(*ip, port),
            })
        })
        .collect();
    routes.sort_by(|a, b| (a.kind, &a.origin).cmp(&(b.kind, &b.origin)));
    routes.dedup();
    routes
}

fn local_interfaces() -> Vec<(String, IpAddr)> {
    if_addrs::get_if_addrs()
        .unwrap_or_default()
        .into_iter()
        .map(|interface| {
            let ip = interface.ip();
            (interface.name, ip)
        })
        .collect()
}

/// The Tailscale command line, wherever its installer put it. Apps started
/// from a desktop launcher often get a short PATH, so the usual install
/// locations are checked too.
fn tailscale_binary() -> Option<PathBuf> {
    let name = if cfg!(windows) {
        "tailscale.exe"
    } else {
        "tailscale"
    };
    let bundled = cfg!(target_os = "macos")
        .then(|| PathBuf::from("/Applications/Tailscale.app/Contents/MacOS/Tailscale"));
    let on_path = std::env::var_os("PATH")
        .map(|path| {
            std::env::split_paths(&path)
                .map(|dir| dir.join(name))
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let usual: &[&str] = if cfg!(windows) {
        &[r"C:\Program Files\Tailscale\tailscale.exe"]
    } else {
        &[
            "/usr/local/bin/tailscale",
            "/opt/homebrew/bin/tailscale",
            "/usr/bin/tailscale",
            "/usr/sbin/tailscale",
            "/snap/bin/tailscale",
        ]
    };
    bundled
        .into_iter()
        .chain(on_path)
        .chain(usual.iter().map(PathBuf::from))
        .find(|path| path.is_file())
}
enum Ran {
    /// No Tailscale command on this computer.
    Missing,
    /// The command exists but did not answer: usually its service is not running.
    Failed,
    Output(Vec<u8>),
}
fn tailscale_command(binary: &Path, arguments: &[&str]) -> tokio::process::Command {
    let mut command = tokio::process::Command::new(binary);
    // The macOS app executable otherwise launches its GUI without a terminal environment.
    command
        .env("TAILSCALE_BE_CLI", "1")
        .args(arguments)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    command
}
async fn run_tailscale(arguments: &[&str]) -> Ran {
    let Some(binary) = tailscale_binary() else {
        return Ran::Missing;
    };
    let run = tailscale_command(&binary, arguments).output();
    match tokio::time::timeout(TAILSCALE_TIMEOUT, run).await {
        Ok(Ok(output)) if output.status.success() || !output.stdout.is_empty() => {
            Ran::Output(output.stdout)
        }
        _ => Ran::Failed,
    }
}
async fn tailscale(arguments: &[&str]) -> Option<Vec<u8>> {
    match run_tailscale(arguments).await {
        Ran::Output(stdout) => Some(stdout),
        _ => None,
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum TailscaleState {
    /// Not installed, as far as this computer can tell.
    #[default]
    Missing,
    /// Installed, but its service is not running or the user turned it off.
    Stopped,
    /// Running, but nobody is signed in.
    SignedOut,
    /// Signed in, waiting for an admin to approve this computer.
    NeedsApproval,
    Running,
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct TailscaleSelf {
    dns_name: Option<String>,
    addresses: Vec<IpAddr>,
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Tailscale {
    state: TailscaleState,
    login_url: Option<String>,
    me: Option<TailscaleSelf>,
}
impl Tailscale {
    fn running(&self) -> Option<&TailscaleSelf> {
        self.me.as_ref()
    }
}
fn parse_tailscale_status(json: &[u8]) -> Option<TailscaleSelf> {
    let status: serde_json::Value = serde_json::from_slice(json).ok()?;
    if status["BackendState"] != "Running" {
        return None;
    }
    let me = &status["Self"];
    Some(TailscaleSelf {
        dns_name: me["DNSName"]
            .as_str()
            .map(|name| name.trim_end_matches('.').to_owned())
            .filter(|name| !name.is_empty()),
        addresses: me["TailscaleIPs"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|ip| ip.as_str()?.parse().ok())
            .collect(),
    })
}
fn read_tailscale_state(json: &[u8]) -> Tailscale {
    let Ok(status) = serde_json::from_slice::<serde_json::Value>(json) else {
        return Tailscale {
            state: TailscaleState::Stopped,
            ..Default::default()
        };
    };
    if let Some(me) = parse_tailscale_status(json) {
        return Tailscale {
            state: TailscaleState::Running,
            login_url: None,
            me: Some(me),
        };
    }
    let login_url = status["AuthURL"]
        .as_str()
        .filter(|url| url.starts_with("https://"))
        .map(str::to_owned);
    let state = match status["BackendState"].as_str() {
        Some("NeedsLogin") => TailscaleState::SignedOut,
        Some("NeedsMachineAuth") => TailscaleState::NeedsApproval,
        _ => TailscaleState::Stopped,
    };
    Tailscale {
        state,
        login_url,
        me: None,
    }
}
async fn read_tailscale() -> Tailscale {
    match run_tailscale(&["status", "--json"]).await {
        Ran::Missing => Tailscale::default(),
        Ran::Failed => Tailscale {
            state: TailscaleState::Stopped,
            ..Default::default()
        },
        Ran::Output(stdout) => read_tailscale_state(&stdout),
    }
}
/// The standard HTTPS port unless another service already uses it there.
/// A mapping Zuse made earlier is Zuse's to replace.
async fn choose_serve_port(previous: Option<u16>) -> u16 {
    let status = tailscale(&["serve", "status", "--json"])
        .await
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
        .unwrap_or_default();
    let taken = status["TCP"].get(SERVE_STANDARD_PORT.to_string()).is_some();
    if !taken || previous == Some(SERVE_STANDARD_PORT) {
        SERVE_STANDARD_PORT
    } else {
        SERVE_HTTPS_PORT
    }
}
async fn enable_tailscale_serve(https_port: u16, port: u16) -> bool {
    let https = format!("--https={https_port}");
    let target = format!("http://127.0.0.1:{port}");
    tailscale(&["serve", "--bg", &https, &target])
        .await
        .is_some()
}
async fn disable_tailscale_serve(https_port: u16) {
    let https = format!("--https={https_port}");
    let _ = tailscale(&["serve", &https, "off"]).await;
}
fn serve_origin(name: &str, https_port: u16) -> String {
    if https_port == SERVE_STANDARD_PORT {
        format!("https://{name}")
    } else {
        format!("https://{name}:{https_port}")
    }
}
fn on_cloud_vm() -> bool {
    use std::net::TcpStream;
    CLOUD_METADATA
        .parse::<SocketAddr>()
        .is_ok_and(|address| TcpStream::connect_timeout(&address, CLOUD_METADATA_TIMEOUT).is_ok())
}

struct Running {
    port: u16,
    stop: CancellationToken,
    task: JoinHandle<anyhow::Result<()>>,
    app: BrowserApp,
    used_system_serve_port: Option<u16>,
}
/// Listeners that carry the browser app. Missing web files or a failed
/// certificate only cost browser access; paired apps keep working without them.
#[derive(Default)]
struct BrowserApp {
    https_port: Option<u16>,
    tailscale_target: Option<u16>,
    tasks: Vec<JoinHandle<anyhow::Result<()>>>,
}
#[derive(Default)]
struct State {
    running: Option<Running>,
    saved: Option<Saved>,
    tailscale: Tailscale,
    routes: Vec<Route>,
    error: Option<String>,
    serve_problem: Option<String>,
}
impl State {
    fn status(&self) -> Status {
        let browser = self.browser_origin();
        Status {
            running: self.running.is_some(),
            enabled: self.saved.as_ref().is_some_and(|saved| saved.enabled),
            port: self
                .running
                .as_ref()
                .map(|running| running.port)
                .or_else(|| self.saved.as_ref().map(|saved| saved.port)),
            tailscale_available: self.tailscale.running().is_some(),
            tailscale_state: self.tailscale.state,
            tailscale_login_url: self.tailscale.login_url.clone(),
            tailscale_name: self.tailscale.running().and_then(|me| me.dns_name.clone()),
            host_os: std::env::consts::OS,
            tailscale_serve: self
                .saved
                .as_ref()
                .is_some_and(|saved| saved.tailscale_serve),
            tailscale_serve_problem: self.serve_problem.clone(),
            lan: self.saved.as_ref().is_none_or(|saved| saved.lan),
            tailnet: self.saved.as_ref().is_none_or(|saved| saved.tailnet),
            routes: self.routes.clone(),
            browser_origin: browser.as_ref().map(|(origin, _)| origin.clone()),
            browser_self_signed: browser.is_some_and(|(_, self_signed)| self_signed),
            error: self.error.clone(),
        }
    }
    /// Where a browser can open this computer, and whether it will see a
    /// warning first. A trusted tailnet certificate wins over a generated one.
    fn browser_origin(&self) -> Option<(String, bool)> {
        let app = &self.running.as_ref()?.app;
        if app.tailscale_target.is_some()
            && let Some(route) = self.routes.iter().find(|route| {
                route.kind == RouteKind::Tailnet && route.origin.starts_with("https:")
            })
        {
            return Some((route.origin.clone(), false));
        }
        let port = app.https_port?;
        let route = self
            .routes
            .iter()
            .filter(|route| matches!(route.kind, RouteKind::Lan | RouteKind::Tailnet))
            .filter(|route| route.origin.starts_with("http:"))
            .min_by_key(|route| route.kind)?;
        let (host, _) = route.origin.strip_prefix("http://")?.rsplit_once(':')?;
        Some((format!("https://{host}:{port}"), true))
    }
}
/// Other reachable addresses of this host, supplied by their own owners.
#[derive(Clone, Default)]
pub struct OtherRoutes {
    pub relay: Option<crate::relay_access::RelayAccess>,
    pub browser: Option<crate::browser_access::BrowserAccess>,
    pub managed: Option<crate::managed_access::host::Host>,
    pub tailscale: Option<crate::tailscale_access::TailscaleAccess>,
}
struct Shared {
    services:
        std::sync::RwLock<Option<(Arc<dyn zuse_rpc::RpcService>, Arc<dyn zuse_rpc::RpcService>)>>,
    profile: PathBuf,
    device: String,
    pairings: zuse_remote::authority::Authority,
    slots: Arc<tokio::sync::Semaphore>,
    sessions: Arc<PairedSessions>,
    advertised: watch::Sender<Vec<Route>>,
    other: std::sync::Mutex<OtherRoutes>,
    closed: CancellationToken,
    refresh: Notify,
    cloud_vm: tokio::sync::OnceCell<bool>,
    /// Web files chosen by the host process; otherwise the installed ones.
    app_assets: std::sync::Mutex<Option<PathBuf>>,
    lifecycle: Mutex<()>,
    state: Mutex<State>,
    /// Devices on the tailnet asking to connect.
    requests: std::sync::Mutex<Vec<requests::Request>>,
    /// Live stream of waiting pair requests pushed to subscribed UI clients.
    waiting_tx: watch::Sender<Vec<requests::Waiting>>,
    /// Requests this host sent to other computers.
    outgoing: std::sync::Mutex<std::collections::HashMap<String, requests::Outgoing>>,
}
#[derive(Clone)]
pub struct DirectAccess(Arc<Shared>);
pub struct Owner(DirectAccess);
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
        browser: &crate::browser_access::BrowserAccess,
    ) -> Self {
        let state = match read_saved(&profile, &device) {
            Ok(saved) => State {
                saved,
                ..Default::default()
            },
            Err(_) => State {
                error: Some(
                    "Saved network settings could not be loaded. Turn access on again.".into(),
                ),
                ..Default::default()
            },
        };
        Self(DirectAccess(Arc::new(Shared {
            services: std::sync::RwLock::new(None),
            profile,
            device,
            pairings,
            slots: browser.pairing_slots(),
            sessions: browser.paired_sessions(),
            advertised: browser.advertised_routes(),
            other: Default::default(),
            closed: CancellationToken::new(),
            refresh: Notify::new(),
            cloud_vm: Default::default(),
            app_assets: Default::default(),
            lifecycle: Mutex::new(()),
            state: Mutex::new(state),
            requests: Default::default(),
            waiting_tx: watch::channel(Vec::new()).0,
            outgoing: Default::default(),
        })))
    }
    pub fn control(&self) -> DirectAccess {
        self.0.clone()
    }
    pub fn begin_close(&self) {
        self.0.0.closed.cancel();
        self.0.0.sessions.close();
    }
    pub async fn close(&self) {
        self.begin_close();
        self.0.halt().await;
    }
}
impl DirectAccess {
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

    pub fn set_other_routes(&self, other: OtherRoutes) {
        *self.0.other.lock().unwrap_or_else(|e| e.into_inner()) = other;
        self.0.refresh.notify_one();
    }

    pub fn watch_waiting_requests(&self) -> watch::Receiver<Vec<requests::Waiting>> {
        self.publish_waiting_now();
        self.0.waiting_tx.subscribe()
    }
    pub async fn status(&self) -> Status {
        if self.0.closed.is_cancelled() {
            return Status::default();
        }
        // Settings walk the user through installing and signing in to
        // Tailscale, so look again until it is up rather than waiting for the
        // next periodic refresh.
        let check = {
            let state = self.0.state.lock().await;
            state.running.is_none() || state.tailscale.state != TailscaleState::Running
        };
        if check {
            let found = self.read_active_tailscale().await;
            let mut state = self.0.state.lock().await;
            let came_up = state.running.is_some()
                && found.state == TailscaleState::Running
                && state.tailscale.state != TailscaleState::Running;
            state.tailscale = found;
            drop(state);
            if came_up {
                // Advertise the new tailnet address to paired devices now.
                self.refresh_routes().await;
            }
        }
        self.0.state.lock().await.status()
    }
    /// Where a browser can open this computer directly, if anywhere.
    pub async fn browser_origin(&self) -> Option<(String, bool)> {
        self.0.state.lock().await.browser_origin()
    }
    fn paired_server(
        &self,
        service: Arc<dyn zuse_rpc::RpcService>,
        stop: &CancellationToken,
    ) -> anyhow::Result<BrowserServer> {
        // A workspace runtime host lends a scoped service plus its gateway;
        // without one, the engine service serves both roles.
        let (service, gateway) = self
            .0
            .services
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
            .unwrap_or_else(|| (service.clone(), service));
        Ok(
            BrowserServer::new(service, BrowserServer::random_token(), None)?
                .with_gateway_service(gateway)
                .with_pairings(self.0.pairings.clone(), self.0.device.clone())
                .with_pairing_slots(self.0.slots.clone())
                .with_paired_sessions(self.0.sessions.clone())
                .with_advertised_routes(self.0.advertised.subscribe())
                .with_shutdown_token(stop.clone()),
        )
    }
    async fn start_browser_app(
        &self,
        service: &Arc<dyn zuse_rpc::RpcService>,
        stop: &CancellationToken,
        lan: bool,
        tailscale: bool,
    ) -> anyhow::Result<BrowserApp> {
        let mut app = BrowserApp::default();
        let chosen = self
            .0
            .app_assets
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let Some(assets) = chosen.or_else(crate::browser_access::discover_assets) else {
            return Ok(app);
        };
        if lan {
            let any = |port| SocketAddr::from(([0, 0, 0, 0], port));
            let tls =
                lan_certificate(&self.0.profile, &certificate_addresses(&local_interfaces()))?;
            let listener = match TcpListener::bind(any(LAN_HTTPS_PORT)).await {
                Ok(listener) => listener,
                Err(_) => TcpListener::bind(any(0)).await?,
            };
            app.https_port = Some(listener.local_addr()?.port());
            app.tasks.push(tokio::spawn(
                self.paired_server(service.clone(), stop)?.serve_paired_app(
                    listener,
                    assets.clone(),
                    Some(tls),
                    stop.clone().cancelled_owned(),
                ),
            ));
        }
        if tailscale {
            let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).await?;
            app.tailscale_target = Some(listener.local_addr()?.port());
            app.tasks.push(tokio::spawn(
                self.paired_server(service.clone(), stop)?.serve_paired_app(
                    listener,
                    assets,
                    None,
                    stop.clone().cancelled_owned(),
                ),
            ));
        }
        Ok(app)
    }
    /// Direct addresses to carry in an invitation beside its main one.
    pub async fn pairing_routes(&self) -> Vec<String> {
        let state = self.0.state.lock().await;
        if state.running.is_none() {
            return vec![];
        }
        let mut routes: Vec<&Route> = state
            .routes
            .iter()
            .filter(|route| matches!(route.kind, RouteKind::Lan | RouteKind::Tailnet))
            .collect();
        // Plain tailnet addresses first: they need no certificate setup.
        routes.sort_by_key(|route| (route.kind, route.origin.starts_with("https:")));
        routes
            .into_iter()
            .map(|route| route.origin.clone())
            .collect()
    }
    /// The address to put in an invitation when nothing public is available.
    pub async fn invitation_origin(&self) -> Option<String> {
        let state = self.0.state.lock().await;
        state.running.as_ref()?;
        state
            .routes
            .iter()
            .filter(|route| matches!(route.kind, RouteKind::Lan | RouteKind::Tailnet))
            .min_by_key(|route| route.kind)
            .map(|route| route.origin.clone())
    }
    async fn activate(
        &self,
        saved: Saved,
        persist: bool,
        service: Arc<dyn zuse_rpc::RpcService>,
    ) -> anyhow::Result<Status> {
        let mut state = self.0.state.lock().await;
        anyhow::ensure!(!self.0.closed.is_cancelled(), "The engine is shutting down");
        anyhow::ensure!(state.running.is_none(), "Network access is already on");
        // A busy port should not cost the feature: clients learn the new one.
        let any = |port| SocketAddr::from(([0, 0, 0, 0], port));
        let listener = match TcpListener::bind(any(saved.port)).await {
            Ok(listener) => listener,
            Err(_) => TcpListener::bind(any(0)).await?,
        };
        let port = listener.local_addr()?.port();
        let stop = self.0.closed.child_token();
        let server = self
            .paired_server(service.clone(), &stop)?
            .with_pair_requests(Arc::new(requests::Gate(self.clone())));
        let mut saved = saved;
        if saved.tailscale_serve {
            saved.serve_port = Some(choose_serve_port(saved.serve_port).await);
        }
        if persist || saved.tailscale_serve {
            write_saved(&self.0.profile, &saved)?;
        }
        let app = self
            .start_browser_app(
                &service,
                &stop,
                saved.lan,
                saved.tailnet && saved.tailscale_serve,
            )
            .await
            .unwrap_or_else(|error| {
                tracing::warn!("Browser access over the network is unavailable: {error:#}");
                BrowserApp::default()
            });
        let signal = stop.clone();
        let admitted = saved.clone();
        let task = tokio::spawn(server.serve_paired_only_from(
            listener,
            Arc::new(move |ip| admitted.admits(ip)),
            signal.cancelled_owned(),
        ));
        let embedded_tailscale = self.embedded_tailscale();
        // Record active ports on TailscaleAccess only when tailnet access is allowed.
        if let Some(ts) = &embedded_tailscale {
            ts.sync_exposed(
                saved.tailnet.then_some(port),
                (saved.tailnet && saved.tailscale_serve)
                    .then_some(app.tailscale_target.unwrap_or(port)),
            )
            .await;
        }
        let use_embedded = if let Some(ts) = &embedded_tailscale {
            !ts.use_system_tailscale().await && ts.embedded_self().await.is_some()
        } else {
            false
        };
        let mut used_system_serve_port = None;
        let serve_failed = if !saved.tailnet || !saved.tailscale_serve {
            false
        } else if use_embedded {
            if let Some(ts) = &embedded_tailscale {
                ts.status().await.error.is_some()
            } else {
                false
            }
        } else {
            match saved.serve_port {
                Some(https_port) => {
                    if enable_tailscale_serve(https_port, app.tailscale_target.unwrap_or(port))
                        .await
                    {
                        used_system_serve_port = Some(https_port);
                        false
                    } else {
                        true
                    }
                }
                None => false,
            }
        };
        state.running = Some(Running {
            port,
            stop,
            task,
            app,
            used_system_serve_port,
        });
        state.error = None;
        // Paired apps work without it, so this is a hint rather than an error.
        state.serve_problem = serve_failed.then(|| {
            "Turn on HTTPS certificates in your Tailscale admin console to open Zuse in a phone browser.".to_owned()
        });
        state.saved = Some(saved);
        drop(state);
        self.refresh_routes().await;
        Ok(self.0.state.lock().await.status())
    }
    /// Serve these web files on the browser listeners, matching the host's
    /// own listener instead of whatever installation discovery finds.
    pub fn use_app_assets(&self, assets: PathBuf) {
        *self.0.app_assets.lock().unwrap_or_else(|e| e.into_inner()) = Some(assets);
    }
    pub async fn start(
        &self,
        options: Start,
        service: Arc<dyn zuse_rpc::RpcService>,
    ) -> anyhow::Result<Status> {
        let _lifecycle = self.0.lifecycle.lock().await;
        let previous = self.0.state.lock().await.saved.clone();
        self.halt().await;
        let lan = options
            .lan
            .unwrap_or(previous.as_ref().is_none_or(|saved| saved.lan));
        let tailnet = options
            .tailnet
            .unwrap_or(previous.as_ref().is_none_or(|saved| saved.tailnet));
        anyhow::ensure!(lan || tailnet, "Choose at least one network to offer");
        let saved = Saved {
            version: 1,
            device_id: self.0.device.clone(),
            port: options.port.unwrap_or(DEFAULT_PORT),
            // Tailscale HTTPS is a tailnet route, on whenever the tailnet is.
            tailscale_serve: tailnet
                && options.tailscale_serve.unwrap_or(
                    previous
                        .as_ref()
                        .is_none_or(|saved| saved.tailscale_serve || !saved.tailnet),
                ),
            serve_port: previous.as_ref().and_then(|saved| saved.serve_port),
            enabled: true,
            lan,
            tailnet,
        };
        self.activate(saved, true, service).await
    }
    pub async fn notify_tailscale_changed(&self) {
        let _lifecycle = self.0.lifecycle.lock().await;
        let embedded_tailscale = self.embedded_tailscale();
        let use_embedded = if let Some(ts) = &embedded_tailscale {
            !ts.use_system_tailscale().await && ts.embedded_self().await.is_some()
        } else {
            false
        };

        let snapshot = {
            let state = self.0.state.lock().await;
            state.running.as_ref().map(|r| {
                (
                    r.port,
                    r.app.tailscale_target,
                    r.used_system_serve_port,
                    state.saved.clone(),
                )
            })
        };

        if let Some((port, tailscale_target, prev_system_port, Some(saved))) = snapshot {
            if let Some(ts) = &embedded_tailscale {
                ts.sync_exposed(
                    saved.tailnet.then_some(port),
                    (saved.tailnet && saved.tailscale_serve)
                        .then_some(tailscale_target.unwrap_or(port)),
                )
                .await;
            }
            let mut next_system_port = prev_system_port;
            let serve_failed = if !saved.tailnet || !saved.tailscale_serve {
                if let Some(old_port) = next_system_port.take() {
                    disable_tailscale_serve(old_port).await;
                }
                false
            } else if use_embedded {
                if let Some(old_port) = next_system_port.take() {
                    disable_tailscale_serve(old_port).await;
                }
                if let Some(ts) = &embedded_tailscale {
                    ts.status().await.error.is_some()
                } else {
                    false
                }
            } else {
                match saved.serve_port {
                    Some(https_port) => {
                        if next_system_port == Some(https_port) {
                            false
                        } else {
                            if let Some(old_port) = next_system_port.take() {
                                disable_tailscale_serve(old_port).await;
                            }
                            if enable_tailscale_serve(https_port, tailscale_target.unwrap_or(port))
                                .await
                            {
                                next_system_port = Some(https_port);
                                false
                            } else {
                                true
                            }
                        }
                    }
                    None => false,
                }
            };
            let mut state = self.0.state.lock().await;
            if let Some(running) = state.running.as_mut() {
                running.used_system_serve_port = next_system_port;
            }
            state.serve_problem = serve_failed.then(|| {
                "Turn on HTTPS certificates in your Tailscale admin console to open Zuse in a phone browser.".to_owned()
            });
        }
        self.refresh_routes().await;
    }
    async fn halt(&self) {
        let running = {
            let mut state = self.0.state.lock().await;
            state.serve_problem = None;
            state.running.take()
        };
        let Some(running) = running else { return };
        running.stop.cancel();
        for mut task in std::iter::once(running.task).chain(running.app.tasks) {
            if tokio::time::timeout(Duration::from_secs(5), &mut task)
                .await
                .is_err()
            {
                task.abort();
                let _ = task.await;
            }
        }
        if let Some(ts) = self.embedded_tailscale() {
            ts.sync_exposed(None, None).await;
        }
        if let Some(https_port) = running.used_system_serve_port {
            disable_tailscale_serve(https_port).await;
        }
    }
    pub async fn stop(&self) -> Status {
        let _lifecycle = self.0.lifecycle.lock().await;
        self.halt().await;
        {
            let mut state = self.0.state.lock().await;
            state.error = None;
            if let Some(mut saved) = state.saved.clone() {
                saved.enabled = false;
                if write_saved(&self.0.profile, &saved).is_ok() {
                    state.saved = Some(saved);
                }
            }
        }
        self.refresh_routes().await;
        self.status().await
    }
    /// Called once by runtime assembly, after the complete RPC service exists.
    pub async fn restore_on_startup(&self, service: Arc<dyn zuse_rpc::RpcService>) {
        zuse_sync::net_path::spawn_path_monitor();
        let saved = self.0.state.lock().await.saved.clone();
        if let Some(saved) = saved.filter(|saved| saved.enabled)
            && self.activate(saved, false, service).await.is_err()
        {
            self.0.state.lock().await.error =
                Some("Network access could not start. Turn it on again from Devices.".into());
        }
        let access = self.clone();
        tokio::spawn(async move { access.advertise().await });
    }
    async fn advertise(&self) {
        let mut network = zuse_sync::wake::subscribe_network_changed();
        loop {
            self.refresh_routes().await;
            tokio::select! {
                _ = self.0.closed.cancelled() => return,
                _ = self.0.refresh.notified() => {},
                _ = network.recv() => {},
                _ = tokio::time::sleep(REFRESH) => {},
            }
        }
    }
    async fn other_routes(&self) -> Vec<Route> {
        let other = self
            .0
            .other
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let mut routes = vec![];
        if let Some(relay) = &other.relay {
            let status = relay.status().await;
            if let Some(origin) = status.origin.filter(|_| status.running) {
                routes.push(Route {
                    kind: RouteKind::Relay,
                    origin,
                });
            }
        }
        if let Some(managed) = &other.managed {
            let status = managed.status();
            if status.enabled
                && status.account_matches
                && let Some(endpoint) = status.endpoint
            {
                routes.push(Route {
                    kind: RouteKind::Relay,
                    origin: endpoint.http_base_url.trim_end_matches('/').to_owned(),
                });
            }
        }
        if let Some(browser) = &other.browser
            && let Some(origin) = browser
                .status()
                .await
                .origin
                .filter(|o| o.starts_with("https:"))
        {
            routes.push(Route {
                kind: zuse_remote::routes::classify_origin(&origin),
                origin,
            });
        }
        routes
    }
    fn embedded_tailscale(&self) -> Option<crate::tailscale_access::TailscaleAccess> {
        self.0
            .other
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .tailscale
            .clone()
    }
    async fn read_active_tailscale(&self) -> Tailscale {
        if let Some(ts) = self.embedded_tailscale()
            && !ts.use_system_tailscale().await
            && let Some(emb) = ts.embedded_self().await
        {
            if emb.running {
                return Tailscale {
                    state: TailscaleState::Running,
                    me: Some(TailscaleSelf {
                        dns_name: emb.dns_name,
                        addresses: emb.addresses,
                    }),
                    login_url: None,
                };
            }
            let st = ts.status().await;
            return Tailscale {
                state: if st.state == "needs_approval" {
                    TailscaleState::NeedsApproval
                } else if st.auth_url.is_some() || st.state == "needs_login" {
                    TailscaleState::SignedOut
                } else {
                    TailscaleState::Stopped
                },
                me: None,
                login_url: st.auth_url,
            };
        }
        read_tailscale().await
    }
    async fn refresh_routes(&self) {
        let serving = self.0.state.lock().await.running.is_some();
        let embedded = if let Some(ts) = self.embedded_tailscale() {
            ts.embedded_self().await
        } else {
            None
        };
        let tailscale = if serving {
            self.read_active_tailscale().await
        } else {
            Tailscale::default()
        };
        let cloud = serving
            && *self
                .0
                .cloud_vm
                .get_or_init(|| async {
                    tokio::task::spawn_blocking(on_cloud_vm)
                        .await
                        .unwrap_or(false)
                })
                .await;
        let mut routes = {
            let state = self.0.state.lock().await;
            match &state.running {
                Some(running) => {
                    let addresses = tailscale
                        .running()
                        .map(|me| me.addresses.clone())
                        .unwrap_or_default();
                    let mut routes =
                        interface_routes(&local_interfaces(), &addresses, running.port, cloud);
                    // Embedded tsnet nodes do not create an OS interface, so advertise their IPs directly.
                    if let Some(emb) = embedded.as_ref().filter(|e| e.running) {
                        for ip in &emb.addresses {
                            let origin = match ip {
                                IpAddr::V4(v4) => format!("http://{v4}:{}", running.port),
                                IpAddr::V6(v6) => format!("http://[{v6}]:{}", running.port),
                            };
                            routes.push(Route {
                                kind: RouteKind::Tailnet,
                                origin,
                            });
                        }
                    }
                    if let Some(saved) = &state.saved {
                        routes.retain(|route| saved.offers(route.kind));
                    }
                    let serve = state
                        .saved
                        .as_ref()
                        .filter(|saved| saved.tailscale_serve)
                        .and_then(|saved| {
                            if embedded.as_ref().is_some_and(|e| e.running) {
                                Some(crate::tailscale_access::EMBEDDED_HTTPS_PORT)
                            } else {
                                saved.serve_port
                            }
                        });
                    if let Some(https_port) = serve
                        && state.serve_problem.is_none()
                        && let Some(name) = tailscale.running().and_then(|me| me.dns_name.as_ref())
                    {
                        routes.push(Route {
                            kind: RouteKind::Tailnet,
                            origin: serve_origin(name, https_port),
                        });
                    }
                    routes
                }
                None => vec![],
            }
        };
        routes.extend(self.other_routes().await);
        let mut seen = std::collections::HashSet::new();
        routes.retain(|route| seen.insert(route.origin.clone()));
        {
            let mut state = self.0.state.lock().await;
            if serving {
                state.tailscale = tailscale;
            }
            state.routes = routes.clone();
        }
        self.0.advertised.send_if_modified(|current| {
            let changed = *current != routes;
            *current = routes;
            changed
        });
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn saved_settings_from_before_network_choice_offer_both() {
        let old: Saved = serde_json::from_str(
            r#"{"version":1,"deviceId":"d","port":27660,"tailscaleServe":false,"enabled":true}"#,
        )
        .unwrap();
        assert!(old.lan && old.tailnet);
    }

    #[test]
    fn peers_are_admitted_only_over_offered_networks() {
        let saved = |lan, tailnet| Saved {
            version: 1,
            device_id: "d".into(),
            port: 1,
            tailscale_serve: false,
            enabled: true,
            lan,
            tailnet,
            serve_port: None,
        };
        let wifi: IpAddr = "192.168.1.20".parse().unwrap();
        let tailnet: IpAddr = "100.101.2.3".parse().unwrap();
        let loopback: IpAddr = "127.0.0.1".parse().unwrap();
        let only_tailnet = saved(false, true);
        assert!(!only_tailnet.admits(wifi));
        assert!(only_tailnet.admits(tailnet));
        assert!(only_tailnet.admits(loopback));
        assert!(!only_tailnet.offers(RouteKind::Lan));
        let only_wifi = saved(true, false);
        assert!(only_wifi.admits(wifi) && !only_wifi.admits(tailnet));
        assert!(only_wifi.offers(RouteKind::Relay));
    }

    use super::*;
    fn ip(text: &str) -> IpAddr {
        text.parse().unwrap()
    }
    fn interfaces(items: &[(&str, &str)]) -> Vec<(String, IpAddr)> {
        items.iter().map(|(n, a)| (n.to_string(), ip(a))).collect()
    }

    #[test]
    fn shared_address_space_needs_tailscale_evidence() {
        let other_vpn = interface_routes(&interfaces(&[("warp0", "100.96.0.2")]), &[], 1, false);
        assert!(other_vpn.is_empty());
        let by_name = interface_routes(&interfaces(&[("tailscale0", "100.96.0.2")]), &[], 1, false);
        assert_eq!(by_name[0].kind, RouteKind::Tailnet);
        let by_sibling = interface_routes(
            &interfaces(&[("utun4", "100.96.0.2"), ("utun4", "fd7a:115c:a1e0::1")]),
            &[],
            1,
            false,
        );
        assert_eq!(by_sibling[0].kind, RouteKind::Tailnet);
        let by_status = interface_routes(
            &interfaces(&[("utun4", "100.96.0.2")]),
            &[ip("100.96.0.2")],
            1,
            false,
        );
        assert_eq!(by_status[0].kind, RouteKind::Tailnet);
    }
}
