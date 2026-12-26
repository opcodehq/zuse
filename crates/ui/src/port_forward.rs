//! Ports of other computers, forwarded to this one.
//!
//! A chat on another computer names that computer's `localhost`: the dev
//! server its agent started, a link in a reply, a detected preview. Opening
//! one here listens on this computer's loopback and carries each connection
//! over the computer's own connection ([`zuse_preview::tunnel`]), so Zuse's
//! browser and the system browser both reach it.
//!
//! The app owns the forwards, not a tab: a page keeps working in the system
//! browser after its tab closes. They end when the user stops them, when
//! their computer goes away, or when the app quits.
use crate::state::{AppState, Controller, EngineHandle};
use futures::StreamExt;
use gpui::{App, Global, Task};
use gpui_tokio::Tokio;
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    sync::Arc,
    time::Duration,
};
use tokio::io::AsyncWriteExt;
use zuse_preview::{
    forward::{Carry, PortForward},
    tunnel::RemotePort,
};
use zuse_protocol::PreviewSnapshot;
use zuse_rpc::{RpcClient, RpcError, methods};

/// How long to wait for the computer's list of running servers. The page
/// opens without them when it does not come.
const DISCOVERY_TIMEOUT: Duration = Duration::from_secs(3);
const PROBE_TIMEOUT: Duration = Duration::from_secs(3);

/// One port as shown to the user.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Forwarded {
    pub(crate) remote: u16,
    pub(crate) local: u16,
}

struct Computer {
    controller: Controller,
    link: Arc<Link>,
    ports: BTreeMap<u16, PortForward>,
    /// The ports opened as pages, with the project's other servers beside
    /// them. One forwarded by hand has not brought those yet.
    opened: BTreeSet<u16>,
}

impl Computer {
    fn new(controller: &Controller) -> Self {
        Self {
            controller: controller.clone(),
            link: Link::new(controller.clone()),
            ports: BTreeMap::new(),
            opened: BTreeSet::new(),
        }
    }
}

/// Every forward, by the device id of the computer it reaches.
#[derive(Default)]
struct PortForwards(HashMap<String, Computer>);
impl Global for PortForwards {}

/// The connection a computer's forwards share. It is separate from the one
/// its chats use, so a heavy page never delays a reply.
pub(crate) struct Link {
    controller: Controller,
    client: tokio::sync::Mutex<Option<Arc<RpcClient>>>,
    /// Whether its loopback is this computer's (a WSL distribution can share
    /// it). Forwarding there would send a port back to itself.
    shares_loopback: tokio::sync::OnceCell<bool>,
}

impl Link {
    pub(crate) fn new(controller: Controller) -> Arc<Self> {
        Arc::new(Self {
            controller,
            client: Default::default(),
            shares_loopback: Default::default(),
        })
    }

    async fn client(&self) -> Result<Arc<RpcClient>, RpcError> {
        let mut current = self.client.lock().await;
        if let Some(client) = &*current {
            return Ok(client.clone());
        }
        let client = Arc::new(self.controller.engine().media_client().await?);
        *current = Some(client.clone());
        Ok(client)
    }

    async fn open(&self, port: u16) -> Result<RemotePort, RpcError> {
        let client = self.client().await?;
        match RemotePort::open(client.clone(), port).await {
            // The connection was lost since it was last used: dial once more.
            Err(RpcError::Closed | RpcError::Transport(_)) => {
                {
                    let mut current = self.client.lock().await;
                    if current.as_ref().is_some_and(|c| Arc::ptr_eq(c, &client)) {
                        *current = None;
                    }
                }
                RemotePort::open(self.client().await?, port).await
            }
            result => result,
        }
    }

    /// Ask the computer to connect to a port only this process listens on.
    pub(crate) async fn shares_loopback(&self) -> Result<bool, RpcError> {
        self.shares_loopback
            .get_or_try_init(|| async {
                let io = |error: std::io::Error| RpcError::Failed(error.to_string());
                let nonce = *uuid::Uuid::new_v4().as_bytes();
                let probe = tokio::net::TcpListener::bind(("127.0.0.1", 0))
                    .await
                    .map_err(io)?;
                let port = probe.local_addr().map_err(io)?.port();
                let answer = tokio::spawn(async move {
                    while let Ok((mut socket, _)) = probe.accept().await {
                        let _ = socket.write_all(&nonce).await;
                    }
                });
                let result = match self.open(port).await {
                    Ok(mut remote) => Ok(tokio::time::timeout(PROBE_TIMEOUT, remote.first_bytes())
                        .await
                        .ok()
                        .flatten()
                        .is_some_and(|bytes| bytes == nonce)),
                    // It was reached, and nothing listens there.
                    Err(RpcError::Failed(_)) => Ok(false),
                    Err(error) => Err(error),
                };
                answer.abort();
                result
            })
            .await
            .copied()
    }

    fn carry(self: &Arc<Self>, port: u16) -> Carry {
        let link = self.clone();
        Arc::new(move |socket| {
            let link = link.clone();
            Box::pin(async move {
                match link.open(port).await {
                    Ok(remote) => remote.pipe(socket).await,
                    Err(error) => tracing::debug!(port, %error, "forwarded port refused"),
                }
            })
        })
    }

    pub(crate) async fn forward(self: &Arc<Self>, port: u16) -> std::io::Result<PortForward> {
        PortForward::bind(port, self.carry(port)).await
    }

    /// The servers running in `chat`'s project on that computer.
    async fn servers(&self, chat: &str) -> Option<PreviewSnapshot> {
        let first = async {
            let mut updates = self
                .controller
                .client()
                .subscribe_scoped(methods::WATCH_PREVIEWS, serde_json::json!({"chatId": chat}))
                .await
                .ok()?;
            serde_json::from_value(updates.recv().await?).ok()
        };
        tokio::time::timeout(DISCOVERY_TIMEOUT, first)
            .await
            .ok()
            .flatten()
    }
}

/// Whether `engine` runs on another computer whose ports are forwarded here.
/// Cloud computers share pages through private preview links instead, and
/// Windows already forwards the ports of its own WSL engine.
pub(crate) fn applies(engine: &EngineHandle) -> bool {
    !engine.on_this_machine() && engine.cloud_target().is_none() && engine.wsl_only().is_none()
}

pub(crate) fn computer_name(engine: &EngineHandle) -> String {
    engine
        .engine_info()
        .device_name
        .clone()
        .filter(|name| !name.trim().is_empty())
        .unwrap_or_else(|| "the other computer".into())
}

/// The port of a web address on a computer's own loopback. Servers also
/// print the address they listen on (`0.0.0.0`), which means the same.
fn loopback_port(address: &str) -> Option<(url::Url, u16)> {
    let url = url::Url::parse(address).ok()?;
    if !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    let unspecified = match url.host()? {
        url::Host::Ipv4(ip) => ip.is_unspecified(),
        url::Host::Ipv6(ip) => ip.is_unspecified(),
        url::Host::Domain(_) => false,
    };
    let port = url.port_or_known_default()?;
    (unspecified || crate::browser::model::loopback(&url)).then_some((url, port))
}

/// `url` with a host that opens: `0.0.0.0` only means "every address".
fn openable(mut url: url::Url) -> url::Url {
    let unspecified = matches!(url.host(), Some(url::Host::Ipv4(ip)) if ip.is_unspecified())
        || matches!(url.host(), Some(url::Host::Ipv6(ip)) if ip.is_unspecified());
    if unspecified {
        let _ = url.set_host(Some("localhost"));
    }
    url
}

/// `url` at the forward listening on `port` here. Forwards listen on
/// `127.0.0.1` and `::1` alone, not on the rest of `127.0.0.0/8`.
fn at_port(url: url::Url, port: u16) -> String {
    let mut url = openable(url);
    if matches!(url.host(), Some(url::Host::Ipv4(_))) {
        let _ = url.set_host(Some("127.0.0.1"));
    }
    let _ = url.set_port(Some(port));
    url.into()
}

/// A preview hostname belongs to that computer's own preview proxy, so it
/// means the server behind it.
fn behind_preview(url: url::Url, port: u16, servers: &PreviewSnapshot) -> (url::Url, u16) {
    let service = (port == servers.proxy_port)
        .then(|| {
            servers
                .services
                .iter()
                .find(|service| url.host_str() == Some(service.hostname.as_str()))
        })
        .flatten();
    match service {
        Some(service) => {
            let mut url = url;
            let _ = url.set_host(Some("localhost"));
            (url, service.port)
        }
        None => (url, port),
    }
}

fn explain(error: RpcError, engine: &EngineHandle) -> String {
    match error {
        RpcError::UnknownMethod(_) => format!(
            "Update Zuse on {} to open its local pages here.",
            computer_name(engine)
        ),
        RpcError::Failed(message) => message,
        _ => format!(
            "Couldn’t reach {}. Try again once it is connected.",
            computer_name(engine)
        ),
    }
}

/// The address that opens `address`, as `chat` on `engine` names it, on this
/// computer. `None` when it already does: a public page, or a chat here.
///
/// The project's other running servers are forwarded with it, because a page
/// often calls an API on a second local port. `address` always names the
/// computer's own port, even when a forward here has the same number.
pub(crate) fn local_address(
    controller: &Controller,
    chat: &str,
    address: &str,
    cx: &mut App,
) -> Option<Task<Result<String, String>>> {
    let engine = controller.engine();
    if !applies(&engine) {
        return None;
    }
    let (url, port) = loopback_port(address)?;
    prune(cx);
    let device = engine.engine_info().device_id.clone();
    let computer = cx
        .default_global::<PortForwards>()
        .0
        .entry(device.clone())
        .or_insert_with(|| Computer::new(controller));
    if let Some(forward) = computer.ports.get(&port)
        && computer.opened.contains(&port)
    {
        return Some(Task::ready(Ok(at_port(url, forward.local_port()))));
    }
    let link = computer.link.clone();
    let taken: Vec<u16> = computer.ports.keys().copied().collect();
    let chat = chat.to_owned();
    let work = Tokio::spawn(cx, async move {
        let servers = link.servers(&chat).await.unwrap_or_default();
        let (url, port) = behind_preview(url, port, &servers);
        let explain = |error| explain(error, &link.controller.engine());
        if link.shares_loopback().await.map_err(explain)? {
            let mut url = openable(url);
            let _ = url.set_port(Some(port));
            return Ok((String::from(url), None, Vec::new()));
        }
        // Say that nothing runs there instead of opening a page that can't load.
        drop(link.open(port).await.map_err(explain)?);
        let ports: BTreeSet<u16> = servers
            .services
            .iter()
            .filter(|service| service.url.is_none())
            .map(|service| service.port)
            .chain([port])
            .filter(|port| !taken.contains(port))
            .collect();
        let forwards: Vec<_> = futures::stream::iter(ports)
            .then(|port| {
                let link = link.clone();
                async move { (port, link.forward(port).await) }
            })
            .collect()
            .await;
        Ok::<_, String>((String::from(url), Some(port), forwards))
    });
    Some(cx.spawn(async move |cx| {
        let (address, port, forwards) = work.await.map_err(|error| error.to_string())??;
        let Some(port) = port else {
            return Ok(address);
        };
        cx.update(|cx| {
            let mut failure = None;
            // The computer may have been removed while this ran.
            if let Some(computer) = cx.global_mut::<PortForwards>().0.get_mut(&device) {
                computer.opened.insert(port);
                for (remote, forward) in forwards {
                    match forward {
                        // Two tabs can open one port at once; the first stays.
                        Ok(forward) => {
                            computer.ports.entry(remote).or_insert(forward);
                        }
                        Err(error) if remote == port => failure = Some(error.to_string()),
                        Err(error) => tracing::debug!(remote, %error, "port not forwarded"),
                    }
                }
            }
            let local = forwards_of(&engine, cx)
                .into_iter()
                .find(|forward| forward.remote == port)
                .map(|forward| forward.local);
            let (url, _) = loopback_port(&address).ok_or("This address can’t be opened.")?;
            match local {
                Some(local) => Ok(at_port(url, local)),
                None => Err(failure
                    .map(|error| format!("Couldn’t listen for port {port} here: {error}"))
                    .unwrap_or_else(|| format!("{} disconnected.", computer_name(&engine)))),
            }
        })
    }))
}

/// A port as typed: a number, or an address that names one.
pub(crate) fn typed_port(text: &str) -> Option<u16> {
    let text = text.trim();
    text.parse()
        .ok()
        .or_else(|| loopback_port(text).map(|(_, port)| port))
        .or_else(|| loopback_port(&format!("http://{text}")).map(|(_, port)| port))
        .filter(|port| *port != 0)
}

/// Forward `remote` on `engine`'s computer to the port the user chose here,
/// or to its own number when they left that open. A port that is already
/// forwarded moves. Unlike opening a page, a taken port is an error: the user
/// asked for that number.
pub(crate) fn forward_to(
    controller: &Controller,
    remote: u16,
    local: Option<u16>,
    cx: &mut App,
) -> Task<Result<(), String>> {
    let local = local.unwrap_or(remote);
    let engine = controller.engine();
    prune(cx);
    let device = engine.engine_info().device_id.clone();
    let computers = &mut cx.default_global::<PortForwards>().0;
    let computer = computers
        .entry(device.clone())
        .or_insert_with(|| Computer::new(controller));
    if computer
        .ports
        .get(&remote)
        .is_some_and(|forward| forward.local_port() == local)
    {
        return Task::ready(Ok(()));
    }
    let link = computer.link.clone();
    let work = Tokio::spawn(cx, async move {
        let explain = |error| explain(error, &link.controller.engine());
        if local == remote && link.shares_loopback().await.map_err(explain)? {
            return Err(format!("localhost:{remote} already opens here."));
        }
        drop(link.open(remote).await.map_err(explain)?);
        PortForward::bind_at(local, link.carry(remote))
            .await
            .map_err(|error| match error.kind() {
                std::io::ErrorKind::AddrInUse => {
                    format!("Port {local} is already used on this computer. Choose another.")
                }
                std::io::ErrorKind::PermissionDenied => {
                    format!("This computer doesn’t allow port {local}. Choose one above 1023.")
                }
                _ => format!("Couldn’t listen on port {local} here: {error}"),
            })
    });
    cx.spawn(async move |cx| {
        let forward = work.await.map_err(|error| error.to_string())??;
        cx.update(|cx| {
            // The computer may have been removed while this ran.
            let computers = &mut cx.global_mut::<PortForwards>().0;
            let computer = computers
                .get_mut(&device)
                .ok_or_else(|| format!("{} disconnected.", computer_name(&engine)))?;
            computer.ports.insert(remote, forward);
            Ok(())
        })
    })
}

/// Open a link from `chat` in the system browser. `false` when the link needs
/// no forward and the caller opens it as usual.
pub(crate) fn open_in_system_browser(
    controller: Option<&Controller>,
    chat: &str,
    address: &str,
    cx: &mut App,
) -> bool {
    let Some(local) =
        controller.and_then(|controller| local_address(controller, chat, address, cx))
    else {
        return false;
    };
    cx.spawn(async move |cx| {
        let local = local.await;
        cx.update(|cx| match local {
            Ok(address) => cx.open_url(&address),
            Err(error) => crate::toast::error(cx, error),
        });
    })
    .detach();
    true
}

/// The ports of `engine`'s computer that are forwarded here.
pub(crate) fn forwards_of(engine: &EngineHandle, cx: &App) -> Vec<Forwarded> {
    cx.try_global::<PortForwards>()
        .and_then(|forwards| forwards.0.get(&engine.engine_info().device_id))
        .map(|computer| {
            computer
                .ports
                .iter()
                .map(|(remote, forward)| Forwarded {
                    remote: *remote,
                    local: forward.local_port(),
                })
                .collect()
        })
        .unwrap_or_default()
}

/// An address the user typed or pasted, as `engine`'s computer names it. Its
/// own port comes first. A number that only a forward has here is that
/// forward's: Copy and the address bar show those. Links from the computer
/// never go through this, they already name its ports.
pub(crate) fn typed_address(engine: &EngineHandle, address: &str, cx: &App) -> String {
    renamed(address, &forwards_of(engine, cx))
}

fn renamed(address: &str, forwards: &[Forwarded]) -> String {
    loopback_port(address)
        .filter(|(_, port)| !forwards.iter().any(|forward| forward.remote == *port))
        .and_then(|(url, port)| {
            let forward = forwards.iter().find(|forward| forward.local == port)?;
            Some(at_port(url, forward.remote))
        })
        .unwrap_or_else(|| address.to_owned())
}

/// How one tab's page addresses map to its computer's. The tab keeps this
/// itself: a forward can move or stop while its page stays open.
#[derive(Default)]
pub(crate) struct PagePorts {
    /// The computer's port, by the port it had here.
    remote: HashMap<u16, u16>,
    waiting: bool,
}

impl PagePorts {
    /// The tab's address is now one its computer named, not yet forwarded.
    pub(crate) fn wait(&mut self) {
        self.waiting = true;
    }

    /// The tab's address is now the page's own.
    pub(crate) fn settle(&mut self, forwards: Vec<Forwarded>) {
        self.waiting = false;
        self.remote.extend(
            forwards
                .into_iter()
                .map(|forward| (forward.local, forward.remote)),
        );
    }

    /// Whether the tab asked for an address its page has not loaded. The
    /// page still there is the previous one.
    pub(crate) fn waiting(&self) -> bool {
        self.waiting
    }

    /// The tab's `address`, as its computer names it.
    pub(crate) fn remote_address(&self, address: &str) -> String {
        if self.waiting {
            address.to_owned()
        } else {
            self.linked(address)
        }
    }

    /// An address the loaded page gave, as its computer names it.
    pub(crate) fn linked(&self, address: &str) -> String {
        loopback_port(address)
            .and_then(|(url, port)| Some(at_port(url, *self.remote.get(&port)?)))
            .unwrap_or_else(|| address.to_owned())
    }
}

/// Whether two addresses name the same local port.
pub(crate) fn same_port(a: &str, b: &str) -> bool {
    let port = |address| loopback_port(address).map(|(_, port)| port);
    port(a).is_some() && port(a) == port(b)
}

pub(crate) fn stop(engine: &EngineHandle, port: u16, cx: &mut App) {
    if let Some(computer) = cx
        .default_global::<PortForwards>()
        .0
        .get_mut(&engine.engine_info().device_id)
    {
        computer.ports.remove(&port);
        computer.opened.remove(&port);
    }
}

/// The window let go of the computer `state` keeps: stop listening for it.
/// Matched by its controller, which outlives the engines it was reached by.
pub(crate) fn forget(state: &gpui::Entity<AppState>, cx: &mut App) {
    let own = state.read(cx).own_controller().cloned();
    let own = own.as_ref();
    if cx.has_global::<PortForwards>() {
        cx.global_mut::<PortForwards>()
            .0
            .retain(|_, computer| !own.is_some_and(|own| own.same(&computer.controller)));
    }
}

/// Stop listening for computers whose connection has ended for good.
fn prune(cx: &mut App) {
    if cx.has_global::<PortForwards>() {
        cx.global_mut::<PortForwards>()
            .0
            .retain(|_, computer| !computer.controller.engine().connection_stopped());
    }
}

/// Forward a port nothing serves, without asking `engine`'s computer.
#[cfg(test)]
pub(crate) async fn listening(controller: &Controller, remote: u16) -> PortForward {
    let carry = Link::new(controller.clone()).carry(remote);
    PortForward::bind(0, carry).await.unwrap()
}

#[cfg(test)]
pub(crate) fn hold(controller: &Controller, remote: u16, forward: PortForward, cx: &mut App) {
    cx.default_global::<PortForwards>()
        .0
        .entry(controller.engine().engine_info().device_id.clone())
        .or_insert_with(|| Computer::new(controller))
        .ports
        .insert(remote, forward);
}

/// Tell `view` when a forward starts or stops.
pub(crate) fn observe<V: 'static>(cx: &mut gpui::Context<V>) -> gpui::Subscription {
    cx.default_global::<PortForwards>();
    cx.observe_global::<PortForwards>(|_, cx| cx.notify())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn moved(address: &str, port: u16) -> Option<String> {
        loopback_port(address).map(|(url, _)| at_port(url, port))
    }

    #[test]
    fn only_a_computers_own_addresses_are_forwarded() {
        for (address, port) in [
            ("http://localhost:3000/a?b=1#c", 3000),
            ("http://127.0.0.1:8080", 8080),
            ("https://[::1]:8443/", 8443),
            ("http://0.0.0.0:5173/", 5173),
            ("http://[::]:4000/", 4000),
            ("http://app.localhost:3000/", 3000),
            ("http://localhost/", 80),
            ("https://localhost/", 443),
        ] {
            assert_eq!(loopback_port(address).unwrap().1, port, "{address}");
        }
        for address in [
            "https://example.com:3000",
            "http://192.168.1.4:3000",
            "ftp://localhost:21",
            "localhost:3000",
        ] {
            assert!(loopback_port(address).is_none(), "{address}");
        }
    }

    #[test]
    fn a_port_can_be_typed_as_a_number_or_an_address() {
        for text in [
            "5173",
            " 5173 ",
            "localhost:5173",
            "http://localhost:5173/docs",
        ] {
            assert_eq!(typed_port(text), Some(5173), "{text}");
        }
        for text in ["", "0", "70000", "web", "example.com:5173"] {
            assert_eq!(typed_port(text), None, "{text}");
        }
    }

    #[test]
    fn a_moved_address_keeps_everything_but_its_port() {
        assert_eq!(
            moved("http://localhost:3000/a?b=1#c", 49152).unwrap(),
            "http://localhost:49152/a?b=1#c"
        );
        // An address that only means "every interface" does not open.
        for address in ["http://0.0.0.0:5173/x", "http://[::]:5173/x"] {
            assert_eq!(moved(address, 5173).unwrap(), "http://localhost:5173/x");
        }
        // Forwards do not listen on the rest of 127.0.0.0/8.
        assert_eq!(
            moved("http://127.0.0.2:3000/x", 4000).unwrap(),
            "http://127.0.0.1:4000/x"
        );
        assert_eq!(
            moved("http://app.localhost:3000/", 4000).unwrap(),
            "http://app.localhost:4000/"
        );
    }

    #[test]
    fn a_typed_address_means_the_computers_own_port_first() {
        let forward = |remote, local| Forwarded { remote, local };
        let copied = "http://localhost:4000/x";
        assert_eq!(
            renamed(copied, &[forward(3000, 4000)]),
            "http://localhost:3000/x"
        );
        assert_eq!(
            renamed(copied, &[forward(3000, 4000), forward(4000, 5000)]),
            copied
        );
    }

    #[test]
    fn a_page_keeps_its_computers_address_when_its_forward_changes() {
        let mut page = PagePorts::default();
        page.wait();
        // Requested as the computer names it, so nothing to translate.
        assert_eq!(
            page.remote_address("http://localhost:3000/"),
            "http://localhost:3000/"
        );
        page.settle(vec![Forwarded {
            remote: 3000,
            local: 4000,
        }]);
        assert_eq!(
            page.remote_address("http://localhost:4000/a"),
            "http://localhost:3000/a"
        );
        // The forward moved and another page settled in this tab.
        page.settle(vec![Forwarded {
            remote: 3000,
            local: 5000,
        }]);
        for port in [4000, 5000] {
            let address = format!("http://localhost:{port}/a");
            assert_eq!(page.remote_address(&address), "http://localhost:3000/a");
        }
        // The new address is waiting; the page still there keeps its own.
        page.wait();
        assert_eq!(
            page.remote_address("http://localhost:4000/"),
            "http://localhost:4000/"
        );
        assert_eq!(
            page.linked("http://localhost:4000/"),
            "http://localhost:3000/"
        );
    }

    #[test]
    fn a_preview_hostname_means_the_server_behind_it() {
        let servers = PreviewSnapshot {
            services: vec![zuse_protocol::PreviewService {
                id: "web".into(),
                project_id: "project".into(),
                project_name: "Project".into(),
                project_cwd: "/project".into(),
                device_id: "devbox".into(),
                device_name: "Devbox".into(),
                hostname: "devbox.project.localhost".into(),
                name: "Vite".into(),
                port: 5173,
                pid: 1,
                cwd: "/project".into(),
                started_at: 1,
                zuse_owned: true,
                url: None,
            }],
            ..Default::default()
        };
        let behind = |address: &str| {
            let (url, port) = loopback_port(address).unwrap();
            let (url, port) = behind_preview(url, port, &servers);
            (url.to_string(), port)
        };
        let (url, port) = behind("http://devbox.project.localhost:7331/docs");
        assert_eq!((url.as_str(), port), ("http://localhost:7331/docs", 5173));
        assert_eq!(behind("http://other.localhost:7331/").1, 7331);
        assert_eq!(behind("http://devbox.project.localhost:3000/").1, 3000);
    }
}
