//! Built-in userspace Tailscale (`tsnet`) node owned by the connected profile.
//!
//! Runs an independent Tailscale node inside the Zuse process so users do not
//! need the standalone Tailscale app and can keep their normal VPN active.
//! When enabled, the node both serves this host's paired RPC over the tailnet
//! and provides an authenticated loopback CONNECT proxy so this computer's
//! Zuse client can dial other tailnet hosts.

use serde::{Deserialize, Serialize};
use std::{
    net::IpAddr,
    path::{Path, PathBuf},
    sync::Arc,
};
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;
use zuse_tailnet::{TailnetConfig, TailnetNode, TailnetStatus};

const FILE: &str = "tailscale-access.json";
const STATE_DIR: &str = "tailscale";
pub const EMBEDDED_HTTPS_PORT: u16 = 27658;

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Start {
    #[serde(default)]
    pub hostname: Option<String>,
    #[serde(default)]
    pub auth_key: Option<String>,
    #[serde(default)]
    pub use_system_tailscale: Option<bool>,
}

/// Public status returned over RPC. Never includes proxy credentials or auth keys.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    pub supported: bool,
    pub enabled: bool,
    pub use_system_tailscale: bool,
    pub state: String,
    pub auth_url: Option<String>,
    pub dns_name: Option<String>,
    pub ips: Vec<String>,
    pub login_name: Option<String>,
    pub tailnet_name: Option<String>,
    pub error: Option<String>,
}

impl Default for Status {
    fn default() -> Self {
        Self {
            supported: zuse_tailnet::is_supported(),
            enabled: false,
            use_system_tailscale: false,
            state: "stopped".to_owned(),
            auth_url: None,
            dns_name: None,
            ips: Vec::new(),
            login_name: None,
            tailnet_name: None,
            error: None,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct EmbeddedSelf {
    pub running: bool,
    pub dns_name: Option<String>,
    pub addresses: Vec<IpAddr>,
    pub https_exposed: bool,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Saved {
    version: u32,
    device_id: String,
    enabled: bool,
    #[serde(default)]
    use_system_tailscale: bool,
    #[serde(default)]
    hostname: Option<String>,
}

fn read_saved(profile: &Path, device: &str) -> anyhow::Result<Option<Saved>> {
    let bytes = match std::fs::read(profile.join(FILE)) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    anyhow::ensure!(bytes.len() <= 16_384, "Tailscale settings are too large");
    let saved: Saved = serde_json::from_slice(&bytes)?;
    anyhow::ensure!(
        saved.version == 1 && saved.device_id == device,
        "Tailscale settings belong to another profile"
    );
    Ok(Some(saved))
}

fn write_saved(profile: &Path, saved: &Saved) -> anyhow::Result<()> {
    use std::io::Write;
    std::fs::create_dir_all(profile)?;
    let mut file = tempfile::NamedTempFile::new_in(profile)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.as_file()
            .set_permissions(std::fs::Permissions::from_mode(0o600))?;
    }
    file.write_all(&serde_json::to_vec_pretty(saved)?)?;
    file.as_file().sync_all()?;
    file.persist(profile.join(FILE))?;
    Ok(())
}

#[derive(Clone, Copy, Default)]
struct ExposedPorts {
    tcp_port: Option<u16>,
    https_local_port: Option<u16>,
}

#[derive(Default)]
struct State {
    node: Option<TailnetNode>,
    saved: Option<Saved>,
    exposed: ExposedPorts,
    error: Option<String>,
}

impl State {
    fn status(&self) -> Status {
        let supported = zuse_tailnet::is_supported();
        let enabled = self.saved.as_ref().is_some_and(|s| s.enabled);
        let use_system = self.saved.as_ref().is_some_and(|s| s.use_system_tailscale);
        if let Some(node) = &self.node {
            let raw: TailnetStatus = node.status();
            Status {
                supported,
                enabled,
                use_system_tailscale: use_system,
                state: raw.state,
                auth_url: raw.auth_url.filter(|s| !s.is_empty()),
                dns_name: raw.dns_name.filter(|s| !s.is_empty()),
                ips: raw.ips,
                login_name: raw.login_name.filter(|s| !s.is_empty()),
                tailnet_name: raw.tailnet_name.filter(|s| !s.is_empty()),
                error: self.error.clone().or(raw.error.filter(|s| !s.is_empty())),
            }
        } else {
            Status {
                supported,
                enabled,
                use_system_tailscale: use_system,
                state: "stopped".to_owned(),
                error: self.error.clone(),
                ..Default::default()
            }
        }
    }
}

struct Shared {
    profile: PathBuf,
    device: String,
    closed: CancellationToken,
    state: Mutex<State>,
}

#[derive(Clone)]
pub struct TailscaleAccess(Arc<Shared>);

pub struct Owner(TailscaleAccess);

impl Drop for Owner {
    fn drop(&mut self) {
        self.begin_close();
    }
}

impl Owner {
    pub fn new(profile: PathBuf, device: String) -> Self {
        let state = match read_saved(&profile, &device) {
            Ok(saved) => State {
                saved,
                ..Default::default()
            },
            Err(_) => State {
                error: Some(
                    "Saved Tailscale settings could not be loaded. Turn Tailscale on again.".into(),
                ),
                ..Default::default()
            },
        };
        Self(TailscaleAccess(Arc::new(Shared {
            profile,
            device,
            closed: CancellationToken::new(),
            state: Mutex::new(state),
        })))
    }

    pub fn control(&self) -> TailscaleAccess {
        self.0.clone()
    }

    pub fn begin_close(&self) {
        self.0.0.closed.cancel();
        zuse_sync::dial::set_profile_tailnet_proxy(&self.0.0.device, None);
    }

    pub async fn close(&self) {
        self.begin_close();
        let mut state = self.0.0.state.lock().await;
        if let Some(node) = state.node.take() {
            node.stop();
        }
        zuse_sync::dial::set_profile_tailnet_proxy(&self.0.0.device, None);
    }
}

fn sync_proxy_for_status(profile_id: &str, st: &TailnetStatus, use_system: bool) {
    if use_system || !st.is_running() {
        zuse_sync::dial::set_profile_tailnet_proxy(profile_id, None);
        return;
    }
    if let (Some(addr), Some(user), Some(pass)) = (&st.proxy_addr, &st.proxy_user, &st.proxy_pass)
        && !addr.is_empty()
        && !user.is_empty()
        && !pass.is_empty()
    {
        zuse_sync::dial::set_profile_tailnet_proxy(
            profile_id,
            Some(zuse_sync::dial::TailnetProxyConfig {
                addr: addr.clone(),
                user: user.clone(),
                pass: pass.clone(),
            }),
        );
    } else {
        zuse_sync::dial::set_profile_tailnet_proxy(profile_id, None);
    }
}

fn apply_exposed(node: &TailnetNode, exposed: ExposedPorts) -> Option<String> {
    node.stop_expose();
    if let Some(port) = exposed.tcp_port {
        let target = format!("127.0.0.1:{port}");
        if let Err(err) = node.expose_tcp(port, &target) {
            tracing::warn!(%err, port, "embedded tsnet TCP expose failed");
            return Some(format!(
                "Built-in Tailscale could not listen on port {port}."
            ));
        }
    }
    if let Some(local_port) = exposed.https_local_port {
        let target = format!("127.0.0.1:{local_port}");
        if let Err(err) = node.expose_https(EMBEDDED_HTTPS_PORT, &target) {
            tracing::warn!(%err, "embedded tsnet HTTPS expose failed");
            return Some(
                "Built-in Tailscale HTTPS could not start. Check that HTTPS is enabled in your tailnet admin settings.".to_owned(),
            );
        }
    }
    None
}

impl TailscaleAccess {
    pub async fn status(&self) -> Status {
        if self.0.closed.is_cancelled() {
            return Status::default();
        }
        let state = self.0.state.lock().await;
        let use_system = state.saved.as_ref().is_some_and(|s| s.use_system_tailscale);
        if let Some(node) = &state.node {
            let raw = node.status();
            sync_proxy_for_status(&self.0.device, &raw, use_system);
        }
        state.status()
    }

    pub async fn proxy_config(&self) -> Option<zuse_sync::dial::TailnetProxyConfig> {
        let state = self.0.state.lock().await;
        if state.saved.as_ref().is_some_and(|s| s.use_system_tailscale) {
            return None;
        }
        let st = state.node.as_ref()?.status();
        if !st.is_running() {
            return None;
        }
        Some(zuse_sync::dial::TailnetProxyConfig {
            addr: st.proxy_addr.filter(|s| !s.is_empty())?,
            user: st.proxy_user.filter(|s| !s.is_empty())?,
            pass: st.proxy_pass.filter(|s| !s.is_empty())?,
        })
    }

    pub async fn use_system_tailscale(&self) -> bool {
        self.0
            .state
            .lock()
            .await
            .saved
            .as_ref()
            .is_some_and(|s| s.use_system_tailscale)
    }

    pub async fn embedded_self(&self) -> Option<EmbeddedSelf> {
        let state = self.0.state.lock().await;
        if state.saved.as_ref().is_some_and(|s| s.use_system_tailscale) {
            return None;
        }
        let node = state.node.as_ref()?;
        let st = node.status();
        sync_proxy_for_status(&self.0.device, &st, false);
        let addresses = st
            .ips
            .iter()
            .filter_map(|ip| ip.parse::<IpAddr>().ok())
            .collect();
        Some(EmbeddedSelf {
            running: st.is_running(),
            dns_name: st.dns_name.filter(|s| !s.is_empty()),
            addresses,
            https_exposed: st.https_port.is_some(),
        })
    }

    /// Queries the embedded `tsnet` node's `WhoIs` for a tailnet peer IP.
    pub async fn whois(&self, peer_ip: std::net::IpAddr) -> Option<serde_json::Value> {
        let state = self.0.state.lock().await;
        if state.saved.as_ref().is_some_and(|s| s.use_system_tailscale) {
            return None;
        }
        let node = state.node.as_ref()?;
        node.whois_json(&peer_ip.to_string()).ok()
    }

    /// Returns this embedded node's Tailscale person `UserID` (None if tagged or stopped).
    pub async fn own_person_id(&self) -> Option<u64> {
        let state = self.0.state.lock().await;
        if state.saved.as_ref().is_some_and(|s| s.use_system_tailscale) {
            return None;
        }
        let st = state.node.as_ref()?.status();
        if !st.is_running() || st.tagged {
            return None;
        }
        st.user_id.filter(|&id| id != 0)
    }

    /// Called by `DirectAccess` whenever the local paired RPC / browser
    /// listeners start or stop, so the embedded `tsnet` node mirrors them.
    pub async fn sync_exposed(&self, tcp_port: Option<u16>, https_local_port: Option<u16>) {
        let mut state = self.0.state.lock().await;
        state.exposed = ExposedPorts {
            tcp_port,
            https_local_port,
        };
        if let Some(node) = &state.node {
            state.error = apply_exposed(node, state.exposed);
        }
    }

    pub async fn start(&self, options: Start) -> anyhow::Result<Status> {
        let mut state = self.0.state.lock().await;
        anyhow::ensure!(!self.0.closed.is_cancelled(), "The engine is shutting down");

        let use_system = options
            .use_system_tailscale
            .unwrap_or_else(|| state.saved.as_ref().is_some_and(|s| s.use_system_tailscale));
        let hostname = options
            .hostname
            .or_else(|| state.saved.as_ref().and_then(|s| s.hostname.clone()));
        let saved = Saved {
            version: 1,
            device_id: self.0.device.clone(),
            enabled: true,
            use_system_tailscale: use_system,
            hostname: hostname.clone(),
        };
        write_saved(&self.0.profile, &saved)?;
        state.saved = Some(saved);
        state.error = None;

        if use_system {
            if let Some(node) = state.node.take() {
                node.stop();
            }
            zuse_sync::dial::set_profile_tailnet_proxy(&self.0.device, None);
            return Ok(state.status());
        }

        if let Some(node) = state.node.take() {
            node.stop();
        }
        zuse_sync::dial::set_profile_tailnet_proxy(&self.0.device, None);

        let cfg = TailnetConfig {
            state_dir: self.0.profile.join(STATE_DIR),
            hostname: hostname.unwrap_or_default(),
            auth_key: options.auth_key,
            control_url: None,
            ephemeral: false,
        };
        match TailnetNode::start(cfg) {
            Ok(node) => {
                let raw = node.status();
                sync_proxy_for_status(&self.0.device, &raw, false);
                state.error = apply_exposed(&node, state.exposed);
                state.node = Some(node);
            }
            Err(err) => {
                state.error = Some(err.to_string());
                return Err(err);
            }
        }
        Ok(state.status())
    }

    pub async fn stop(&self) -> Status {
        let mut state = self.0.state.lock().await;
        if let Some(node) = state.node.take() {
            node.stop();
        }
        zuse_sync::dial::set_profile_tailnet_proxy(&self.0.device, None);
        state.error = None;
        if let Some(mut saved) = state.saved.clone() {
            saved.enabled = false;
            match write_saved(&self.0.profile, &saved) {
                Ok(()) => state.saved = Some(saved),
                Err(err) => {
                    state.error = Some(format!(
                        "Built-in Tailscale stopped, but settings could not be saved: {err}"
                    ));
                }
            }
        }
        state.status()
    }

    pub async fn logout(&self) -> anyhow::Result<Status> {
        let mut state = self.0.state.lock().await;
        zuse_sync::dial::set_profile_tailnet_proxy(&self.0.device, None);
        let result = if let Some(node) = state.node.take() {
            node.logout()
        } else {
            Ok(())
        };
        state.error = None;
        let _ = std::fs::remove_dir_all(self.0.profile.join(STATE_DIR));
        if let Some(mut saved) = state.saved.clone() {
            saved.enabled = false;
            if let Err(err) = write_saved(&self.0.profile, &saved) {
                state.error = Some(format!(
                    "Signed out, but Tailscale settings could not be saved: {err}"
                ));
                return Err(err);
            }
            state.saved = Some(saved);
        }
        result?;
        Ok(state.status())
    }

    pub async fn restore_on_startup(&self) {
        let saved = self.0.state.lock().await.saved.clone();
        let Some(saved) = saved.filter(|s| s.enabled && !s.use_system_tailscale) else {
            return;
        };
        if !zuse_tailnet::is_supported() {
            return;
        }
        let options = Start {
            hostname: saved.hostname,
            auth_key: None,
            use_system_tailscale: Some(false),
        };
        if let Err(err) = self.start(options).await {
            tracing::warn!(%err, "failed to restore built-in Tailscale on startup");
        }
    }
}
