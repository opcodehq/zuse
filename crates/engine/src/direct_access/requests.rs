//! Connecting over a tailnet without a code: this host lists the Zuse computers
//! on its tailnet and asks one to connect, and answers such requests itself.
//!
//! Only tailnet peers may ask. The tailnet already authenticates and encrypts
//! every packet, so the request and the link it returns travel over plain
//! HTTP. Being on the tailnet is not permission: the host owner allows every
//! request, and the app alerts them wherever they are.
use super::{DEFAULT_PORT, DirectAccess, TailscaleState, read_tailscale, tailscale};
use axum::http::StatusCode;
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    net::IpAddr,
    time::{Duration, Instant},
};
use subtle::ConstantTimeEq;
use zuse_remote::{RouteKind, routes::is_tailnet_host};

const REQUEST_LIFETIME: Duration = Duration::from_secs(5 * 60);
const MAX_WAITING: usize = 8;
const PROBE_TIMEOUT: Duration = Duration::from_millis(1500);
const ASK_TIMEOUT: Duration = Duration::from_secs(6);
const MAX_PEERS: usize = 64;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Answer {
    Waiting,
    Allowed(String),
    Denied,
}
#[derive(Clone, Debug)]
pub(super) struct Request {
    id: String,
    secret: String,
    code: String,
    peer: IpAddr,
    name: String,
    platform: String,
    /// The Tailscale account the asking device is signed in to.
    account: Option<String>,
    /// Whether that is this computer's own Tailscale account.
    same_account: bool,
    created: Instant,
    answer: Answer,
}
/// A request this host sent to another computer.
#[derive(Clone, Debug)]
pub(super) struct Outgoing {
    base: String,
    secret: String,
    created: Instant,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Waiting {
    pub id: String,
    pub name: String,
    pub platform: String,
    pub address: String,
    pub code: String,
    pub account: Option<String>,
    pub same_account: bool,
}

fn random_hex(bytes: usize) -> String {
    use rand_core::RngCore;
    let mut buffer = vec![0u8; bytes];
    rand_core::OsRng.fill_bytes(&mut buffer);
    buffer.iter().map(|b| format!("{b:02x}")).collect()
}
/// Six digits both screens show, so the owner allows the device in their hand.
fn confirmation_code() -> String {
    use rand_core::RngCore;
    let n = rand_core::OsRng.next_u32() % 1_000_000;
    format!("{:03} {:03}", n / 1000, n % 1000)
}
/// A device's own description of itself, made safe to show.
fn clean(value: &Value, limit: usize, fallback: &str) -> String {
    let text: String = value
        .as_str()
        .unwrap_or_default()
        .chars()
        .filter(|c| !c.is_control())
        .take(limit)
        .collect();
    let text = text.trim();
    if text.is_empty() {
        fallback.to_owned()
    } else {
        text.to_owned()
    }
}
fn this_computer() -> String {
    gethostname::gethostname()
        .to_string_lossy()
        .split('.')
        .next()
        .unwrap_or_default()
        .to_owned()
}

/// The Tailscale user behind a tailnet address, for the owner to read before
/// allowing it. Tagged machines belong to no person.
fn person(whois: &Value) -> Option<(u64, String)> {
    let profile = &whois["UserProfile"];
    let tagged = profile["LoginName"] == "tagged-devices"
        || whois["Node"]["Tags"]
            .as_array()
            .is_some_and(|tags| !tags.is_empty());
    if tagged {
        return None;
    }
    let login = profile["LoginName"].as_str()?.chars().take(128).collect();
    Some((profile["ID"].as_u64()?, login))
}
fn own_person(status: &Value) -> Option<u64> {
    let me = &status["Self"];
    let id = me["UserID"].as_u64()?;
    let tagged = me["Tags"].as_array().is_some_and(|tags| !tags.is_empty())
        || status["User"][id.to_string()]["LoginName"] == "tagged-devices";
    (!tagged).then_some(id)
}
/// Who is asking, and whether it is this computer's own Tailscale account.
async fn asking_account_system(peer: IpAddr) -> (Option<String>, bool) {
    let peer = peer.to_string();
    let whois_args = ["whois", "--json", peer.as_str()];
    let (whois, status) = futures::join!(tailscale(&whois_args), tailscale(&["status", "--json"]));
    let parse = |bytes: Option<Vec<u8>>| {
        bytes.and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
    };
    let mine = parse(status).as_ref().and_then(own_person);
    match parse(whois).as_ref().and_then(person) {
        Some((id, login)) => (Some(login), mine == Some(id)),
        None => (None, false),
    }
}

impl DirectAccess {
    async fn asking_account(&self, peer: IpAddr) -> (Option<String>, bool) {
        if let Some(ts) = self.embedded_tailscale()
            && let Some(whois) = ts.whois(peer).await
        {
            let mine = ts.own_person_id().await;
            return match person(&whois) {
                Some((id, login)) => (Some(login), mine == Some(id)),
                None => (None, false),
            };
        }
        asking_account_system(peer).await
    }
    fn prune(requests: &mut Vec<Request>) {
        requests.retain(|request| request.created.elapsed() < REQUEST_LIFETIME);
    }

    fn collect_waiting(requests: &[Request]) -> Vec<Waiting> {
        requests
            .iter()
            .filter(|r| r.answer == Answer::Waiting)
            .map(|r| Waiting {
                id: r.id.clone(),
                name: r.name.clone(),
                platform: r.platform.clone(),
                address: r.peer.to_string(),
                code: r.code.clone(),
                account: r.account.clone(),
                same_account: r.same_account,
            })
            .collect()
    }

    fn publish_waiting_locked(&self, requests: &[Request]) {
        let next = Self::collect_waiting(requests);
        self.0.waiting_tx.send_if_modified(|current| {
            if *current == next {
                false
            } else {
                *current = next;
                true
            }
        });
    }

    pub(super) fn publish_waiting_now(&self) {
        let mut requests = self.0.requests.lock().unwrap_or_else(|e| e.into_inner());
        Self::prune(&mut requests);
        self.publish_waiting_locked(&requests);
    }
    /// The link an allowed device receives: the tailnet address it asked
    /// through first, then this host's other addresses.
    async fn link_for(&self, name: &str) -> Result<String, String> {
        let routes = self.0.state.lock().await.routes.clone();
        let direct = |kind: RouteKind| {
            routes
                .iter()
                .filter(move |route| route.kind == kind)
                .map(|route| route.origin.clone())
        };
        let mut origins: Vec<String> = direct(RouteKind::Tailnet)
            .filter(|origin| origin.starts_with("http:"))
            .chain(direct(RouteKind::Tailnet).filter(|origin| origin.starts_with("https:")))
            .chain(direct(RouteKind::Lan))
            .collect();
        if origins.is_empty() {
            return Err("This computer has no tailnet address right now.".into());
        }
        let primary = origins.remove(0);
        let (_, invitation) = self
            .0
            .pairings
            .create(&format!("{name} · Tailscale"))
            .map_err(|_| "Could not create a connection for this device.".to_owned())?;
        zuse_remote::PairedTarget::for_route(&primary, invitation)
            .map(|target| target.with_alternates(origins))
            .and_then(|target| target.export_link())
            .map_err(|_| "Could not create a connection for this device.".to_owned())
    }

    pub(super) fn host_info(&self) -> Value {
        json!({
            "v": 1,
            "service": "zuse",
            "name": this_computer(),
            "deviceId": self.0.device,
            "requests": true,
        })
    }

    pub(super) async fn receive_request(&self, peer: IpAddr, body: Value) -> (StatusCode, Value) {
        if !is_tailnet_host(&peer.to_string()) {
            return (
                StatusCode::FORBIDDEN,
                json!({"error": "Ask over Tailscale, or scan a code from this computer instead."}),
            );
        }
        if self
            .0
            .state
            .lock()
            .await
            .saved
            .as_ref()
            .is_none_or(|saved| !saved.tailnet)
        {
            return (
                StatusCode::FORBIDDEN,
                json!({"error": "Tailscale is turned off in Zuse on this computer."}),
            );
        }
        let name = clean(&body["name"], 64, "A device");
        let platform = clean(&body["platform"], 16, "");
        let (account, same_account) = self.asking_account(peer).await;
        // Same-person tailnet peers are cryptographically verified by Tailscale
        // WhoIs (never tagged or shared nodes), so admit them directly without
        // requiring a manual confirmation popup.
        if same_account && let Ok(link) = self.link_for(&name).await {
            return (
                StatusCode::OK,
                json!({
                    "id": random_hex(16),
                    "secret": random_hex(32),
                    "code": confirmation_code(),
                    "status": "approved",
                    "link": link,
                }),
            );
        }
        let request = {
            let mut requests = self.0.requests.lock().unwrap_or_else(|e| e.into_inner());
            Self::prune(&mut requests);
            // One open request per device: asking again replaces it.
            requests.retain(|request| request.peer != peer || request.answer != Answer::Waiting);
            if requests
                .iter()
                .filter(|r| r.answer == Answer::Waiting)
                .count()
                >= MAX_WAITING
            {
                self.publish_waiting_locked(&requests);
                return (
                    StatusCode::TOO_MANY_REQUESTS,
                    json!({"error": "Too many devices are waiting. Try again in a few minutes."}),
                );
            }
            let request = Request {
                id: random_hex(16),
                secret: random_hex(32),
                code: confirmation_code(),
                peer,
                name,
                platform,
                account,
                same_account,
                created: Instant::now(),
                answer: Answer::Waiting,
            };
            requests.push(request.clone());
            self.publish_waiting_locked(&requests);
            request
        };
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            let this = self.clone();
            handle.spawn(async move {
                tokio::select! {
                    _ = this.0.closed.cancelled() => {}
                    _ = tokio::time::sleep(REQUEST_LIFETIME + Duration::from_millis(50)) => {
                        this.publish_waiting_now();
                    }
                }
            });
        }
        (
            StatusCode::ACCEPTED,
            json!({
                "id": request.id,
                "secret": request.secret,
                "code": request.code,
                "status": "pending",
            }),
        )
    }

    pub(super) async fn request_status(
        &self,
        peer: IpAddr,
        id: &str,
        secret: &str,
    ) -> (StatusCode, Value) {
        let mut requests = self.0.requests.lock().unwrap_or_else(|e| e.into_inner());
        Self::prune(&mut requests);
        let Some(index) = requests.iter().position(|r| {
            r.id == id && r.peer == peer && bool::from(r.secret.as_bytes().ct_eq(secret.as_bytes()))
        }) else {
            self.publish_waiting_locked(&requests);
            return (StatusCode::NOT_FOUND, json!({"status": "expired"}));
        };
        match requests[index].answer.clone() {
            Answer::Waiting => {
                self.publish_waiting_locked(&requests);
                (StatusCode::OK, json!({"status": "pending"}))
            }
            Answer::Denied => {
                requests.remove(index);
                self.publish_waiting_locked(&requests);
                (StatusCode::OK, json!({"status": "denied"}))
            }
            Answer::Allowed(link) => {
                // The link is a credential: hand it over once.
                requests.remove(index);
                self.publish_waiting_locked(&requests);
                (StatusCode::OK, json!({"status": "approved", "link": link}))
            }
        }
    }

    /// The asking device gave up; forget its request.
    pub(super) fn withdraw(&self, peer: IpAddr, id: &str, secret: &str) -> (StatusCode, Value) {
        let mut requests = self.0.requests.lock().unwrap_or_else(|e| e.into_inner());
        Self::prune(&mut requests);
        requests.retain(|r| {
            !(r.id == id
                && r.peer == peer
                && bool::from(r.secret.as_bytes().ct_eq(secret.as_bytes())))
        });
        self.publish_waiting_locked(&requests);
        (StatusCode::OK, json!({"status": "withdrawn"}))
    }
    /// Devices waiting for the owner to allow them.
    pub fn waiting_requests(&self) -> Vec<Waiting> {
        let mut requests = self.0.requests.lock().unwrap_or_else(|e| e.into_inner());
        Self::prune(&mut requests);
        self.publish_waiting_locked(&requests);
        Self::collect_waiting(&requests)
    }

    pub async fn answer(&self, id: &str, allow: bool) -> Result<(), String> {
        let name = {
            let mut requests = self.0.requests.lock().unwrap_or_else(|e| e.into_inner());
            Self::prune(&mut requests);
            let Some(request) = requests
                .iter_mut()
                .find(|r| r.id == id && r.answer == Answer::Waiting)
            else {
                self.publish_waiting_locked(&requests);
                return Err("This request has expired.".to_owned());
            };
            if !allow {
                request.answer = Answer::Denied;
                self.publish_waiting_locked(&requests);
                return Ok(());
            }
            let name = request.name.clone();
            self.publish_waiting_locked(&requests);
            name
        };
        let link = self.link_for(&name).await?;
        let mut requests = self.0.requests.lock().unwrap_or_else(|e| e.into_inner());
        Self::prune(&mut requests);
        let result = match requests
            .iter_mut()
            .find(|r| r.id == id && r.answer == Answer::Waiting)
        {
            Some(request) => {
                request.answer = Answer::Allowed(link);
                Ok(())
            }
            None => Err("This request has expired.".into()),
        };
        self.publish_waiting_locked(&requests);
        result
    }

    // ---- This host asking another computer ----

    fn client() -> reqwest::Client {
        reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(ASK_TIMEOUT)
            .build()
            .unwrap_or_default()
    }

    /// Zuse computers on this tailnet that answer on the usual port.
    pub async fn discover_tailnet(&self) -> Value {
        let tailscale_state = read_tailscale().await;
        if tailscale_state.state != TailscaleState::Running {
            return json!({"tailscale": tailscale_state.state, "hosts": []});
        }
        let status = tailscale(&["status", "--json"])
            .await
            .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
            .unwrap_or_default();
        let peers: Vec<(IpAddr, Value)> = status["Peer"]
            .as_object()
            .into_iter()
            .flat_map(|peers| peers.values())
            .filter(|peer| peer["Online"] == true)
            .filter_map(|peer| {
                let ip = peer["TailscaleIPs"]
                    .as_array()?
                    .iter()
                    .filter_map(|ip| ip.as_str()?.parse::<IpAddr>().ok())
                    .find(IpAddr::is_ipv4)?;
                Some((ip, peer.clone()))
            })
            .take(MAX_PEERS)
            .collect();
        let client = Self::client();
        let probes = peers.into_iter().map(|(ip, peer)| {
            let client = client.clone();
            async move {
                let url = format!("http://{ip}:{DEFAULT_PORT}/.well-known/zuse/host");
                let info: Value = client
                    .get(url)
                    .timeout(PROBE_TIMEOUT)
                    .send()
                    .await
                    .ok()?
                    .json()
                    .await
                    .ok()?;
                (info["service"] == "zuse").then(|| {
                    json!({
                        "name": clean(&info["name"], 64, peer["HostName"].as_str().unwrap_or("Computer")),
                        "address": ip.to_string(),
                        "dnsName": peer["DNSName"].as_str().map(|n| n.trim_end_matches('.')),
                        "os": peer["OS"],
                        "deviceId": info["deviceId"],
                    })
                })
            }
        });
        let own = self.0.device.clone();
        let hosts: Vec<Value> = futures::future::join_all(probes)
            .await
            .into_iter()
            .flatten()
            .filter(|host| host["deviceId"].as_str() != Some(own.as_str()))
            .collect();
        json!({"tailscale": TailscaleState::Running, "hosts": hosts})
    }

    /// Ask a computer at a tailnet address or name to let this one connect.
    pub async fn ask_to_connect(&self, address: &str) -> Result<Value, String> {
        let base = tailnet_base(address).ok_or_else(|| {
            "Enter a Tailscale name or address, like my-mac or 100.101.102.103.".to_owned()
        })?;
        let reply = Self::client()
            .post(format!("{base}/api/pair-requests"))
            .json(&json!({"name": this_computer(), "platform": std::env::consts::OS}))
            .send()
            .await
            .map_err(|_| "Could not reach that computer over Tailscale. Check that Zuse is running there with Tailscale on.".to_owned())?;
        let status = reply.status();
        let body: Value = reply.json().await.unwrap_or_default();
        if !status.is_success() {
            return Err(body["error"]
                .as_str()
                .unwrap_or("That computer did not accept the request.")
                .to_owned());
        }
        let (Some(id), Some(secret)) = (body["id"].as_str(), body["secret"].as_str()) else {
            return Err("That computer sent an unexpected reply.".into());
        };
        if body["status"] != "approved" {
            let mut outgoing = self.0.outgoing.lock().unwrap_or_else(|e| e.into_inner());
            outgoing.retain(|_, o| o.created.elapsed() < REQUEST_LIFETIME);
            outgoing.insert(
                id.to_owned(),
                Outgoing {
                    base,
                    secret: secret.to_owned(),
                    created: Instant::now(),
                },
            );
        }
        Ok(json!({
            "id": id,
            "code": body["code"],
            "status": body["status"],
            "link": body["link"],
        }))
    }

    /// Stop waiting for a request this host sent, and tell the other computer.
    pub async fn cancel_ask(&self, id: &str) {
        let outgoing = self
            .0
            .outgoing
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(id);
        if let Some(outgoing) = outgoing {
            let _ = Self::client()
                .delete(format!("{}/api/pair-requests/{id}", outgoing.base))
                .bearer_auth(&outgoing.secret)
                .send()
                .await;
        }
    }
    /// Whether the other computer has answered a request this one sent.
    pub async fn asked_status(&self, id: &str) -> Result<Value, String> {
        let Some(outgoing) = self
            .0
            .outgoing
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(id)
            .cloned()
        else {
            return Ok(json!({"status": "expired"}));
        };
        let reply = Self::client()
            .get(format!("{}/api/pair-requests/{id}", outgoing.base))
            .bearer_auth(&outgoing.secret)
            .send()
            .await
            .map_err(|_| "Lost contact with that computer.".to_owned())?;
        let body: Value = reply
            .json()
            .await
            .unwrap_or_else(|_| json!({"status": "expired"}));
        if body["status"] != "pending" {
            self.0
                .outgoing
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(id);
        }
        Ok(body)
    }
}

/// `http://host:port` for a tailnet IP, a MagicDNS name or a bare machine name.
fn tailnet_base(address: &str) -> Option<String> {
    let address = address
        .trim()
        .trim_start_matches("http://")
        .trim_end_matches('/');
    if address.is_empty() || address.len() > 253 {
        return None;
    }
    let (host, port) = match address.rsplit_once(':') {
        Some((host, port)) if !host.contains(':') => (host, port.parse::<u16>().ok()?),
        _ => (address, DEFAULT_PORT),
    };
    let ip = host.parse::<IpAddr>().ok();
    let valid = match ip {
        Some(ip) => is_tailnet_host(&ip.to_string()),
        None => {
            host.split('.').all(|label| {
                !label.is_empty()
                    && label.len() <= 63
                    && label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
            }) && (!host.contains('.') || host.to_ascii_lowercase().ends_with(".ts.net"))
        }
    };
    valid.then(|| format!("http://{host}:{port}"))
}

/// Connects the request endpoints of the main listener to this host.
pub(super) struct Gate(pub DirectAccess);
#[async_trait::async_trait]
impl zuse_serve::pair_requests::PairRequests for Gate {
    fn host(&self) -> Value {
        self.0.host_info()
    }
    async fn request(&self, peer: IpAddr, body: Value) -> (StatusCode, Value) {
        self.0.receive_request(peer, body).await
    }
    async fn status(&self, peer: IpAddr, id: &str, secret: &str) -> (StatusCode, Value) {
        self.0.request_status(peer, id, secret).await
    }
    async fn withdraw(&self, peer: IpAddr, id: &str, secret: &str) -> (StatusCode, Value) {
        self.0.withdraw(peer, id, secret)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_people_count_as_the_same_tailscale_user() {
        let mine = json!({"Self":{"UserID":7},"User":{"7":{"LoginName":"me@example.com"}}});
        assert_eq!(own_person(&mine), Some(7));
        assert_eq!(
            person(&json!({"UserProfile":{"ID":7,"LoginName":"me@example.com"},"Node":{}})),
            Some((7, "me@example.com".to_owned()))
        );
        assert_eq!(
            person(&json!({"UserProfile":{"ID":9,"LoginName":"tagged-devices"},"Node":{}})),
            None
        );
        assert_eq!(
            person(&json!({"UserProfile":{"ID":7,"LoginName":"x"},"Node":{"Tags":["tag:server"]}})),
            None
        );
        let tagged_host = json!({"Self":{"UserID":9,"Tags":["tag:server"]}});
        assert_eq!(own_person(&tagged_host), None);
    }

    fn host_with_tailnet(root: &std::path::Path) -> (super::super::Owner, DirectAccess) {
        let pairings = zuse_remote::authority::Authority::open(root).unwrap();
        let browser = crate::browser_access::Owner::new(root, "host".into(), pairings.clone());
        let owner = super::super::Owner::new(
            root.to_path_buf(),
            "host".into(),
            pairings,
            &browser.control(),
        );
        let access = owner.control();
        (owner, access)
    }
    async fn offer(access: &DirectAccess) {
        let mut state = access.0.state.lock().await;
        state.saved = Some(super::super::Saved {
            version: 1,
            device_id: "host".into(),
            port: DEFAULT_PORT,
            tailscale_serve: false,
            enabled: true,
            lan: true,
            tailnet: true,
            serve_port: None,
        });
        state.routes = vec![
            zuse_remote::Route {
                kind: RouteKind::Lan,
                origin: "http://192.168.1.4:27657".into(),
            },
            zuse_remote::Route {
                kind: RouteKind::Tailnet,
                origin: "http://100.100.1.1:27657".into(),
            },
        ];
    }

    #[tokio::test]
    async fn only_tailnet_peers_may_ask_and_the_owner_can_decline() {
        let root = tempfile::tempdir().unwrap();
        let (_owner, access) = host_with_tailnet(root.path());
        offer(&access).await;
        let wifi: IpAddr = "192.168.1.20".parse().unwrap();
        assert_eq!(
            access.receive_request(wifi, json!({})).await.0,
            StatusCode::FORBIDDEN
        );
        let loopback: IpAddr = "127.0.0.1".parse().unwrap();
        assert_eq!(
            access.receive_request(loopback, json!({})).await.0,
            StatusCode::FORBIDDEN
        );
        let phone: IpAddr = "100.64.1.2".parse().unwrap();
        let (_, opened) = access.receive_request(phone, json!({"name": "iPad"})).await;
        let (id, secret) = (
            opened["id"].as_str().unwrap(),
            opened["secret"].as_str().unwrap(),
        );
        access.answer(id, false).await.unwrap();
        assert_eq!(
            access.request_status(phone, id, secret).await.1["status"],
            "denied"
        );
        assert!(access.0.pairings.list().unwrap().is_empty());

        // Asking again replaces the device's earlier request, and withdrawing clears it.
        let (_, first) = access.receive_request(phone, json!({})).await;
        let (_, second) = access.receive_request(phone, json!({})).await;
        assert_eq!(access.waiting_requests().len(), 1);
        assert_ne!(first["id"], second["id"]);
        access.withdraw(
            phone,
            second["id"].as_str().unwrap(),
            second["secret"].as_str().unwrap(),
        );
        assert!(access.waiting_requests().is_empty());
    }

    #[tokio::test]
    async fn watch_waiting_requests_pushes_on_receive_answer_and_withdraw() {
        let root = tempfile::tempdir().unwrap();
        let (_owner, access) = host_with_tailnet(root.path());
        offer(&access).await;
        let mut rx = access.watch_waiting_requests();
        assert!(rx.borrow().is_empty());

        let phone: IpAddr = "100.64.1.9".parse().unwrap();
        let (_, opened) = access
            .receive_request(phone, json!({"name": "Phone", "platform": "ios"}))
            .await;
        rx.changed().await.unwrap();
        assert_eq!(rx.borrow().len(), 1);
        let id = opened["id"].as_str().unwrap().to_owned();
        assert_eq!(rx.borrow()[0].id, id);

        access.answer(&id, false).await.unwrap();
        rx.changed().await.unwrap();
        assert!(rx.borrow().is_empty());

        let (_, second) = access
            .receive_request(phone, json!({"name": "Phone"}))
            .await;
        rx.changed().await.unwrap();
        assert_eq!(rx.borrow().len(), 1);
        access.withdraw(
            phone,
            second["id"].as_str().unwrap(),
            second["secret"].as_str().unwrap(),
        );
        rx.changed().await.unwrap();
        assert!(rx.borrow().is_empty());
    }
}
