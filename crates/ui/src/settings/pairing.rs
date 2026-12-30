//! Native Devices cards use the profile-owned browser and pairing authorities.
use super::access_widgets::{details, field};
use crate::{
    composer::ComposerInput,
    settings::widgets,
    state::{AppState, EngineHandle},
    theme::Theme,
};
use gpui::{prelude::*, *};
use serde_json::{Value, json};
use zuse_protocol::presentation::phone_relay::{Offer, Relay};
use zuse_rpc::methods;
use zuse_viewport::privacy::{self, SensitiveText};

pub struct PairingCard {
    state: Entity<AppState>,
    engine: Option<EngineHandle>,
    status: Value,
    relay_status: Value,
    direct_status: Value,
    tailscale_status: Value,
    /// Looks again while turning on or signing in settles.
    relay_poll: Option<Task<()>>,
    peers: Vec<zuse_remote::PeerMetadata>,
    invitation: Option<zuse_remote::PairedTarget>,
    browser_link: Option<String>,
    /// The pending device behind the code on screen, retired when a new code replaces it.
    code_peer: Option<String>,
    /// Refreshes the device list while the pairing dialog waits for a phone.
    poll: Option<Task<()>>,
    /// When the code on screen was made, for its countdown.
    code_created: Option<std::time::Instant>,
    /// 0 = phone or tablet (scan), 1 = another computer (link).
    pair_tab: usize,
    listen: Entity<ComposerInput>,
    origin: Entity<ComposerInput>,
    certificate: Entity<ComposerInput>,
    key: Entity<ComposerInput>,
    destination: Entity<ComposerInput>,
    error: Option<String>,
    busy: bool,
    advanced: bool,
    dialog: Option<Dialog>,
    dialog_focus: FocusHandle,
    dialog_root: FocusHandle,
    return_focus: Option<FocusHandle>,
    epoch: u64,
    load: Option<Task<()>>,
    action: Option<Task<()>>,
    tailscale_poll: Option<Task<()>>,
    /// True while the user is actively turning Tailscale on, so we auto-open
    /// the Tailscale sign-in page once if needed instead of making them click twice.
    tailscale_connecting: bool,
    /// Last Tailscale auth URL auto-opened in this session, so polling never opens it twice.
    tailscale_auto_opened_url: Option<String>,
    /// Devices on the tailnet waiting for this computer to allow them.
    requests: Vec<Value>,
    /// Other Zuse computers on the tailnet; null until the first look.
    tailnet_hosts: Value,
    /// This computer asking another one on the tailnet to connect.
    ask: Option<Ask>,
    ask_task: Option<Task<()>>,
    /// Keeps requests and the tailnet list fresh while Settings is open.
    watch: Option<Task<()>>,
    /// Connected external MCP apps returned by `ManageMcpConnections`.
    mcp_grants: Vec<Value>,
    /// Brief visual confirmation after copying the MCP URL.
    mcp_copied: bool,
    mcp_copied_reset: Option<Task<()>>,
    /// When true, the next `START_BROWSER_ACCESS` reply opens `mcpManagementUrl` in the browser.
    mcp_open_browser: bool,
    _state: Subscription,
}

#[derive(Clone, Default)]
struct Ask {
    address: String,
    id: Option<String>,
    code: Option<String>,
    error: Option<String>,
}
impl PairingCard {
    pub fn new(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let engine = state.read(cx).engine().cloned();
        let observe = cx.observe(&state, |this: &mut Self, _, cx| {
            let next = this.state.read(cx).engine().cloned();
            let same = match (&this.engine, &next) {
                (Some(old), Some(new)) => old.same_connection(new),
                (None, None) => true,
                _ => false,
            };
            if same {
                return;
            }
            this.engine = next;
            this.epoch = this.epoch.wrapping_add(1);
            this.load = None;
            this.action = None;
            this.tailscale_poll = None;
            this.tailscale_connecting = false;
            this.tailscale_auto_opened_url = None;
            this.ask = None;
            this.ask_task = None;
            this.requests.clear();
            this.tailnet_hosts = Value::Null;
            this.mcp_grants.clear();
            this.mcp_copied = false;
            this.mcp_copied_reset = None;
            this.mcp_open_browser = false;
            this.invitation = None;
            this.dialog = None;
            this.peers.clear();
            this.status = Value::Null;
            this.relay_status = Value::Null;
            this.direct_status = Value::Null;
            this.tailscale_status = Value::Null;
            this.relay_poll = None;
            this.busy = false;
            this.error = None;
            this.refresh(cx);
            this.start_watch(cx);
            cx.notify();
        });
        let listen = cx.new(|cx| ComposerInput::new("127.0.0.1:27656", cx));
        listen.update(cx, |input, cx| input.set_text("127.0.0.1:27656", cx));
        let origin = cx.new(|cx| ComposerInput::new("https://your-computer.example:27656", cx));
        let certificate = cx.new(|cx| ComposerInput::new("Certificate file path", cx));
        let key = cx.new(|cx| ComposerInput::new("Private key file path", cx));
        let destination = cx
            .new(|cx| ComposerInput::new("Paste a private pairing link", cx).with_sensitive_text());
        let mut card = Self {
            relay_status: Value::Null,
            direct_status: Value::Null,
            tailscale_status: Value::Null,
            relay_poll: None,
            state,
            engine,
            status: Value::Null,
            peers: vec![],
            invitation: None,
            browser_link: None,
            code_peer: None,
            poll: None,
            code_created: None,
            pair_tab: 0,
            listen,
            origin,
            certificate,
            key,
            destination,
            error: None,
            busy: false,
            advanced: false,
            dialog: None,
            dialog_focus: cx.focus_handle().tab_stop(true),
            dialog_root: cx.focus_handle(),
            return_focus: None,
            epoch: 0,
            load: None,
            action: None,
            tailscale_poll: None,
            tailscale_connecting: false,
            tailscale_auto_opened_url: None,
            requests: vec![],
            tailnet_hosts: Value::Null,
            ask: None,
            ask_task: None,
            watch: None,
            mcp_grants: vec![],
            mcp_copied: false,
            mcp_copied_reset: None,
            mcp_open_browser: false,
            _state: observe,
        };
        card.refresh(cx);
        card.start_watch(cx);
        card
    }
    pub(super) fn refresh(&mut self, cx: &mut Context<Self>) {
        let Some(engine) = self.engine.clone() else {
            return;
        };
        let epoch = self.epoch;
        self.load = Some(cx.spawn(async move |this, cx| {
            let (status, peers, relay, direct, tailscale, mcp_grants) = futures::join!(
                engine
                    .client()
                    .call(methods::BROWSER_ACCESS_STATUS, json!({})),
                engine.client().call(methods::LIST_PAIRINGS, json!({})),
                engine
                    .client()
                    .call(methods::RELAY_ACCESS_STATUS, json!({})),
                engine
                    .client()
                    .call(methods::DIRECT_ACCESS_STATUS, json!({})),
                engine.client().call(methods::TAILSCALE_STATUS, json!({})),
                engine
                    .client()
                    .call("ManageMcpConnections", json!({"action": "list"}))
            );
            let _ = this.update(cx, |card, cx| {
                if card.epoch != epoch {
                    return;
                }
                if let Ok(Value::Array(grants)) = mcp_grants {
                    card.mcp_grants = grants;
                }
                // Older hosts have no direct access or built-in Tailscale to report.
                if let Ok(status) = direct {
                    card.direct_status = status;
                }
                if let Ok(status) = tailscale {
                    let should_poll =
                        status["enabled"] == true && status["state"].as_str() != Some("running");
                    if status["state"].as_str() == Some("running") || status["enabled"] != true {
                        card.tailscale_connecting = false;
                        card.tailscale_auto_opened_url = None;
                    } else if card.tailscale_connecting
                        && let Some(url) = status["authUrl"].as_str().filter(|s| !s.is_empty())
                        && card.tailscale_auto_opened_url.as_deref() != Some(url)
                    {
                        card.tailscale_auto_opened_url = Some(url.to_owned());
                        cx.open_url(url);
                    }
                    card.tailscale_status = status;
                    if should_poll && card.tailscale_poll.is_none() {
                        card.schedule_tailscale_poll(cx);
                    } else if !should_poll {
                        card.tailscale_poll = None;
                    }
                }
                match relay {
                    Ok(status) => card.relay_status = status,
                    Err(error) => card.error = Some(error.to_string()),
                }
                match status {
                    Ok(status) => card.status = status,
                    Err(error) => card.error = Some(error.to_string()),
                }
                match peers.and_then(|peers| {
                    serde_json::from_value(peers).map_err(|_| {
                        zuse_rpc::RpcError::Failed("Invalid paired device list".into())
                    })
                }) {
                    Ok(peers) => card.peers = peers,
                    Err(error) => card.error = Some(error.to_string()),
                }
                cx.notify();
            });
        }));
    }
    fn relay(&self) -> Relay {
        serde_json::from_value(self.relay_status.clone()).unwrap_or_default()
    }
    fn relay_text(&self) -> String {
        self.relay().text(|until| {
            chrono::DateTime::from_timestamp_millis(until)
                .map(|at| at.with_timezone(&chrono::Local).format("%H:%M").to_string())
                .unwrap_or_default()
        })
    }
    /// Follows the relay for a few minutes after it was turned on or someone
    /// went to sign in, until it is connected.
    fn follow_relay(&mut self, cx: &mut Context<Self>) {
        let Some(engine) = self.engine.clone() else {
            return;
        };
        let epoch = self.epoch;
        self.relay_poll = Some(cx.spawn(async move |this, cx| {
            for _ in 0..90 {
                cx.background_executor()
                    .timer(std::time::Duration::from_secs(2))
                    .await;
                let Ok(status) = engine
                    .client()
                    .call(methods::RELAY_ACCESS_STATUS, json!({}))
                    .await
                else {
                    return;
                };
                let settled = this.update(cx, |card, cx| {
                    if card.epoch != epoch {
                        return true;
                    }
                    card.relay_status = status;
                    cx.notify();
                    let relay = card.relay();
                    (relay.connected && (!relay.apps_on || relay.apps.is_some()))
                        || relay.idle
                        || (!relay.running && relay.offer() != Offer::SignIn)
                });
                if settled.unwrap_or(true) {
                    return;
                }
            }
        }));
    }
    fn schedule_tailscale_poll(&mut self, cx: &mut Context<Self>) {
        let Some(engine) = self.engine.clone() else {
            return;
        };
        let epoch = self.epoch;
        self.tailscale_poll = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_secs(2))
                    .await;
                let Ok(status) = engine
                    .client()
                    .call(methods::TAILSCALE_STATUS, json!({}))
                    .await
                else {
                    break;
                };
                let keep_polling = this
                    .update(cx, |card, cx| {
                        if card.epoch != epoch {
                            return false;
                        }
                        let should_poll = status["enabled"] == true
                            && status["state"].as_str() != Some("running");
                        let became_running = status["state"].as_str() == Some("running")
                            && card.tailscale_status["state"].as_str() != Some("running");
                        if status["state"].as_str() == Some("running") || status["enabled"] != true
                        {
                            card.tailscale_connecting = false;
                            card.tailscale_auto_opened_url = None;
                        } else if card.tailscale_connecting
                            && let Some(url) = status["authUrl"].as_str().filter(|s| !s.is_empty())
                            && card.tailscale_auto_opened_url.as_deref() != Some(url)
                        {
                            card.tailscale_auto_opened_url = Some(url.to_owned());
                            cx.open_url(url);
                        }
                        card.tailscale_status = status;
                        if !should_poll {
                            card.tailscale_poll = None;
                        }
                        if became_running {
                            card.refresh(cx);
                        }
                        cx.notify();
                        should_poll
                    })
                    .unwrap_or(false);
                if !keep_polling {
                    break;
                }
            }
        }));
    }
    fn request(&mut self, method: &'static str, params: Value, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(engine) = self.engine.clone() else {
            return;
        };
        let params = if method == methods::CLOUD_ACCOUNT_SIGN_IN {
            engine.account_sign_in_params()
        } else {
            params
        };
        self.busy = true;
        self.error = None;
        let epoch = self.epoch;
        self.action=Some(cx.spawn(async move|this,cx|{
            let result=engine.client().call(method,params).await;
            let _=this.update(cx,|card,cx|{
                if card.epoch!=epoch{return;}
                card.busy=false;
                match result {
                    Ok(value)=>{
                        if method == methods::START_BROWSER_ACCESS {
                            let open_browser = std::mem::take(&mut card.mcp_open_browser);
                            if open_browser
                                && let Some(url) = value["mcpManagementUrl"].as_str()
                            {
                                cx.open_url(url);
                            }
                        }
                        if method==methods::CREATE_PAIRING {
                            card.code_peer=value["peer"]["id"].as_str().map(str::to_owned);
                            card.code_created=Some(std::time::Instant::now());
                            let alternates:Vec<String>=value["alternates"].as_array().into_iter().flatten().filter_map(|o|o.as_str().map(str::to_owned)).collect();
                            card.invitation=value["fragment"].as_str().and_then(|fragment|zuse_remote::Invitation::parse_fragment(fragment).ok())
                                .and_then(|invitation|value["origin"].as_str().and_then(|origin|zuse_remote::PairedTarget::for_route(origin,invitation).ok()))
                                .map(|target|target.with_alternates(alternates));
                            card.browser_link=value["browserOrigin"].as_str().filter(|origin|value["origin"].as_str()!=Some(*origin)).zip(value["fragment"].as_str()).map(|(origin,fragment)|format!("{origin}/{fragment}"));
                            if card.invitation.is_none(){card.error=Some("The code was created, but no address can reach this computer yet. Turn on access first.".into());}
                        }else if matches!(method, methods::REVOKE_PAIRING | methods::START_DIRECT_ACCESS | methods::STOP_DIRECT_ACCESS | methods::START_RELAY_ACCESS | methods::STOP_RELAY_ACCESS | methods::RESUME_RELAY_ACCESS | methods::SET_RELAY_AUTO_START){card.invitation=None;}
                        if method == methods::CLOUD_ACCOUNT_SIGN_IN {
                            if let Some(url) = zuse_viewport::onboarding::sign_in_url(&value) {
                                cx.open_url(url);
                            }
                            card.follow_relay(cx);
                        }
                        // The pair dialog turns the relay on for a computer nothing else can reach.
                        let for_code = method == methods::START_RELAY_ACCESS
                            && matches!(card.dialog, Some(Dialog::Pair));
                        if matches!(method, methods::START_RELAY_ACCESS | methods::SET_RELAY_APPS) {
                            card.relay_status = value;
                        }
                        if method == methods::START_RELAY_ACCESS {
                            card.follow_relay(cx);
                        }
                        if method == methods::SET_RELAY_APPS {
                            let local = card.status["running"] == true && card.status["managed"] == true;
                            if card.relay().apps_on {
                                card.follow_relay(cx);
                            } else if local {
                                // Off is off everywhere.
                                card.request(methods::STOP_BROWSER_ACCESS, json!({}), cx);
                            }
                        } else if for_code {
                            if card.relay().reachable() {
                                card.create(cx);
                            } else {
                                card.error = Some(card.relay_text());
                            }
                        } else if method != methods::CREATE_PAIRING && !matches!(card.dialog, Some(Dialog::Mcp)) {
                            card.dialog = None;
                        }
                        card.refresh(cx);
                    },
                    Err(error)=>{
                        card.mcp_open_browser = false;
                        card.error=Some(error.to_string());
                        card.refresh(cx);
                    },
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
    fn start(&mut self, cx: &mut Context<Self>) {
        let optional = |input: &Entity<ComposerInput>| {
            let text = input.read(cx).text().trim().to_owned();
            (!text.is_empty()).then_some(text)
        };
        let params = json!({"listen":self.listen.read(cx).text().trim(),"publicOrigin":optional(&self.origin),"tlsCert":optional(&self.certificate),"tlsKey":optional(&self.key)});
        self.request(methods::START_BROWSER_ACCESS, params, cx);
    }
    /// Polls waiting requests every few seconds and the tailnet now and then.
    fn start_watch(&mut self, cx: &mut Context<Self>) {
        let Some(engine) = self.engine.clone() else {
            self.watch = None;
            return;
        };
        let epoch = self.epoch;
        self.watch = Some(cx.spawn(async move |this, cx| {
            let mut tick = 0u32;
            loop {
                let requests = engine
                    .client()
                    .call(methods::LIST_PAIR_REQUESTS, json!({}))
                    .await;
                let hosts = if tick % 10 == 0 {
                    Some(
                        engine
                            .client()
                            .call(methods::DISCOVER_TAILNET_HOSTS, json!({}))
                            .await,
                    )
                } else {
                    None
                };
                let alive = this
                    .update(cx, |card, cx| {
                        if card.epoch != epoch {
                            return false;
                        }
                        // Older hosts have neither; leave the sections empty.
                        if let Ok(Value::Array(list)) = requests {
                            if list.len() != card.requests.len() {
                                cx.notify();
                            }
                            card.requests = list;
                        }
                        if let Some(Ok(hosts)) = hosts {
                            card.tailnet_hosts = hosts;
                            cx.notify();
                        }
                        cx.notify();
                        true
                    })
                    .unwrap_or(false);
                if !alive {
                    break;
                }
                tick = tick.wrapping_add(1);
                cx.background_executor()
                    .timer(std::time::Duration::from_secs(3))
                    .await;
            }
        }));
    }
    fn answer_request(&mut self, id: String, allow: bool, cx: &mut Context<Self>) {
        let Some(engine) = self.engine.clone() else {
            return;
        };
        self.requests
            .retain(|request| request["id"].as_str() != Some(id.as_str()));
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = engine
                .client()
                .call(
                    methods::ANSWER_PAIR_REQUEST,
                    json!({"id": id, "allow": allow}),
                )
                .await;
            let _ = this.update(cx, |card, cx| {
                match result {
                    Ok(Value::Array(list)) => card.requests = list,
                    Ok(_) => {}
                    Err(error) => card.error = Some(error.to_string()),
                }
                card.refresh(cx);
                cx.notify();
            });
        })
        .detach();
    }
    /// Asks another Zuse computer on the tailnet to let this one connect, then
    /// opens it once allowed.
    fn ask_host(&mut self, address: String, cx: &mut Context<Self>) {
        let Some(engine) = self.engine.clone() else {
            return;
        };
        self.ask = Some(Ask {
            address: address.clone(),
            ..Default::default()
        });
        cx.notify();
        self.ask_task = Some(cx.spawn(async move |this, cx| {
            let fail = |this: &gpui::WeakEntity<Self>, cx: &mut gpui::AsyncApp, error: String| {
                let _ = this.update(cx, |card, cx| {
                    if let Some(ask) = &mut card.ask {
                        ask.error = Some(error);
                        ask.id = None;
                    }
                    cx.notify();
                });
            };
            let reply = match engine
                .client()
                .call(methods::ASK_TAILNET_HOST, json!({"address": address}))
                .await
            {
                Ok(reply) => reply,
                Err(error) => return fail(&this, cx, error.to_string()),
            };
            let mut link = reply["link"].as_str().map(str::to_owned);
            let id = reply["id"].as_str().unwrap_or_default().to_owned();
            let _ = this.update(cx, |card, cx| {
                if let Some(ask) = &mut card.ask {
                    ask.id = Some(id.clone());
                    ask.code = reply["code"].as_str().map(str::to_owned);
                }
                cx.notify();
            });
            // The other computer's owner has five minutes to answer.
            let mut polls = 0;
            while link.is_none() && polls < 150 {
                polls += 1;
                cx.background_executor()
                    .timer(std::time::Duration::from_secs(2))
                    .await;
                let status = match engine
                    .client()
                    .call(methods::TAILNET_ASK_STATUS, json!({"id": id}))
                    .await
                {
                    Ok(status) => status,
                    Err(_) => continue,
                };
                match status["status"].as_str() {
                    Some("approved") => link = status["link"].as_str().map(str::to_owned),
                    Some("pending") => {}
                    Some("denied") => {
                        return fail(&this, cx, "The other computer declined.".into());
                    }
                    _ => return fail(&this, cx, "The request expired. Try again.".into()),
                }
            }
            let Some(target) =
                link.and_then(|link| zuse_remote::PairedTarget::parse_link(&link).ok())
            else {
                return fail(
                    &this,
                    cx,
                    "No answer from the other computer. Try again.".into(),
                );
            };
            let _ = this.update(cx, |card, cx| {
                card.ask = None;
                cx.emit(OpenPaired(target));
                cx.notify();
            });
        }));
    }
    fn cancel_ask(&mut self, cx: &mut Context<Self>) {
        self.ask_task = None;
        let id = self.ask.take().and_then(|ask| ask.id);
        if let (Some(id), Some(engine)) = (id, self.engine.clone()) {
            cx.spawn(async move |_, _| {
                let _ = engine
                    .client()
                    .call(methods::CANCEL_TAILNET_ASK, json!({"id": id}))
                    .await;
            })
            .detach();
        }
        cx.notify();
    }
    /// A fresh code for the next device. Devices are named after the day they joined; the
    /// list shows when each one connected, which is what tells them apart.
    fn create(&mut self, cx: &mut Context<Self>) {
        // An unused code leaves nothing behind when it is replaced.
        if let (Some(previous), Some(engine)) = (self.code_peer.take(), self.engine.clone()) {
            let unused = self
                .peers
                .iter()
                .any(|peer| peer.id == previous && peer.paired_at.is_none());
            if unused {
                cx.spawn(async move |_, _| {
                    let _ = engine
                        .client()
                        .call(methods::REVOKE_PAIRING, json!({"pairId": previous}))
                        .await;
                })
                .detach();
            }
        }
        let label = format!(
            "Device added {}",
            chrono::Local::now().format("%b %-d, %H:%M")
        );
        self.request(methods::CREATE_PAIRING, json!({"label":label}), cx);
    }
    fn open_destination(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let target = zuse_remote::PairedTarget::parse_link(self.destination.read(cx).text().trim());
        match target {
            Ok(target) => {
                self.destination
                    .update(cx, |input, cx| input.set_text("", cx));
                self.dialog = None;
                crate::open_remote_workspace(
                    crate::state::RemoteTarget::Paired(target),
                    window,
                    cx,
                );
            }
            Err(_) => {
                self.error =
                    Some("Enter a valid private pairing link from the other computer.".into())
            }
        }
        cx.notify();
    }
}
/// A computer this one was allowed to connect to; the page opens it in a window.
pub(super) struct OpenPaired(pub zuse_remote::PairedTarget);
impl EventEmitter<OpenPaired> for PairingCard {}

#[derive(Clone)]
enum Dialog {
    Network,
    Computer,
    Pair,
    Mcp,
}

pub(super) struct PairingParts {
    /// Whether this computer can be reached, the networks it offers and the Connect button.
    pub hero: AnyElement,
    /// Paired phones and computers, as rows for the Devices list.
    pub device_rows: Vec<AnyElement>,
    pub add_computer: AnyElement,
    /// The quiet link that shows or hides the advanced settings.
    pub advanced_toggle: AnyElement,
    /// Browser access with your own address and certificate, when the advanced settings are open.
    pub advanced: Option<AnyElement>,
    /// Devices on the tailnet asking to connect, when any are.
    pub requests: Option<AnyElement>,
    /// Other Zuse computers on the tailnet, when Tailscale is running.
    pub tailnet: Option<AnyElement>,
    pub dialog: Option<AnyElement>,
}

/// A scannable code on white: dot modules, rounded finder corners and the Zuse mark in the
/// middle. High error correction keeps it readable with the centre covered.
fn qr_code(link: &str, side: f32) -> AnyElement {
    let Ok(code) = qrcode::QrCode::with_error_correction_level(link.as_bytes(), qrcode::EcLevel::H)
    else {
        return div().into_any_element();
    };
    let width = code.width();
    let dark: Vec<bool> = code
        .to_colors()
        .into_iter()
        .map(|color| color == qrcode::Color::Dark)
        .collect();
    const QUIET: usize = 1;
    let cells = (width + QUIET * 2) as f32;
    // The centre block cleared for the mark: about a fifth of the code, kept odd so it centres.
    let logo = ((width as f32 * 0.22).round() as usize) | 1;
    let logo_start = (width - logo) / 2;
    let in_logo = move |x: usize, y: usize| {
        (logo_start..logo_start + logo).contains(&x) && (logo_start..logo_start + logo).contains(&y)
    };
    let in_finder = move |x: usize, y: usize| {
        (x < 7 && y < 7) || (x >= width - 7 && y < 7) || (x < 7 && y >= width - 7)
    };
    let pad = 14.;
    let inner = side - pad * 2.;
    let logo_px = inner * logo as f32 / cells;
    div()
        .size(px(side))
        .flex_none()
        .rounded(px(20.))
        .bg(gpui::white())
        .p(px(pad))
        .relative()
        .child(
            canvas(
                |_, _, _| (),
                move |bounds, _, window, _| {
                    let cell = f32::from(bounds.size.width) / cells;
                    let at = |x: f32, y: f32| {
                        bounds.origin
                            + point(px(cell * (x + QUIET as f32)), px(cell * (y + QUIET as f32)))
                    };
                    let ink = gpui::black();
                    for y in 0..width {
                        for x in 0..width {
                            if dark[y * width + x] && !in_finder(x, y) && !in_logo(x, y) {
                                let dot = cell * 0.82;
                                let inset = (cell - dot) / 2.;
                                window.paint_quad(
                                    gpui::fill(
                                        Bounds::new(
                                            at(x as f32, y as f32) + point(px(inset), px(inset)),
                                            size(px(dot), px(dot)),
                                        ),
                                        ink,
                                    )
                                    .corner_radii(px(dot / 2.)),
                                );
                            }
                        }
                    }
                    for (fx, fy) in [(0., 0.), ((width - 7) as f32, 0.), (0., (width - 7) as f32)] {
                        window.paint_quad(
                            gpui::fill(
                                Bounds::new(at(fx, fy), size(px(cell * 7.), px(cell * 7.))),
                                ink,
                            )
                            .corner_radii(px(cell * 2.)),
                        );
                        window.paint_quad(
                            gpui::fill(
                                Bounds::new(
                                    at(fx + 1., fy + 1.),
                                    size(px(cell * 5.), px(cell * 5.)),
                                ),
                                gpui::white(),
                            )
                            .corner_radii(px(cell * 1.4)),
                        );
                        window.paint_quad(
                            gpui::fill(
                                Bounds::new(
                                    at(fx + 2., fy + 2.),
                                    size(px(cell * 3.), px(cell * 3.)),
                                ),
                                ink,
                            )
                            .corner_radii(px(cell)),
                        );
                    }
                },
            )
            .size_full(),
        )
        .child(
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .size(px(logo_px * 0.92))
                        .rounded(px(logo_px * 0.26))
                        .bg(gpui::black())
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            crate::icons::icon(crate::icons::ZUSE_LOGO)
                                .size(px(logo_px * 0.55))
                                .text_color(gpui::white()),
                        ),
                ),
        )
        .into_any_element()
}

const TAILSCALE_MACHINES: &str = "https://login.tailscale.com/admin/machines";
const TAILSCALE_DNS: &str = "https://login.tailscale.com/admin/dns";

/// A small filled dot; a soft ring around it when live.
/// The leading column of a Remote access row, wide enough for a glyph or the status dot.
const ROW_GLYPH_WIDTH: f32 = 28.;

/// A row's glyph on a soft rounded tile, so it reads clearly beside the
/// row's title instead of fading into the card.
pub(super) fn row_glyph(theme: &Theme, glyph: &str) -> Div {
    div()
        .size(px(ROW_GLYPH_WIDTH))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(7.))
        .bg(crate::theme::wash(0.06))
        .child(
            zuse_viewport::remote_access_style::glyph(glyph)
                .size(px(15.))
                .text_color(theme.text),
        )
}

/// A row action in the Pull Requests Merge button's face and size.
pub(super) fn row_button(
    theme: &Theme,
    tone: widgets::ActionTone,
    id: impl Into<ElementId>,
) -> Stateful<Div> {
    widgets::action_button(theme, tone)
        .id(id)
        .role(Role::Button)
        .tab_index(0)
        .flex_none()
        .min_h(px(26.))
        .px(px(10.))
        .py_0()
}

fn status_dot(color: Hsla, live: bool) -> Div {
    div()
        .size(px(16.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .when(live, |v| v.bg(color.opacity(0.18)))
        .child(div().size(px(8.)).rounded_full().bg(color))
}

/// The addresses a host offers, as short "Local network 192.168.1.4" labels.
fn route_labels(status: &Value) -> Vec<String> {
    status["routes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|route| {
            let kind = match route["kind"].as_str()? {
                "lan" => "Wi-Fi",
                "tailnet" => "Tailscale",
                _ => return None,
            };
            let host = route["origin"]
                .as_str()
                .and_then(|origin| url::Url::parse(origin).ok())
                .and_then(|url| url.host_str().map(str::to_owned));
            Some((kind, host))
        })
        // One entry per network: the first address, with a count of the rest.
        .fold(
            Vec::<(&str, Vec<String>)>::new(),
            |mut acc, (kind, host)| {
                match acc.iter_mut().find(|(k, _)| *k == kind) {
                    Some((_, hosts)) => hosts.extend(host),
                    None => acc.push((kind, host.into_iter().collect())),
                }
                acc
            },
        )
        .into_iter()
        .map(|(kind, hosts)| match hosts.as_slice() {
            [] => kind.to_owned(),
            [one] => format!("{kind} {one}"),
            [first, rest @ ..] => format!("{kind} {first} +{}", rest.len()),
        })
        .collect()
}

impl PairingCard {
    fn open_dialog(&mut self, dialog: Dialog, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.return_focus = window.focused(cx);
        self.dialog = Some(dialog);
        self.error = None;
        window.focus(&self.dialog_focus, cx);
        cx.notify();
    }
    /// Where other apps find this computer's MCP server: from anywhere over
    /// Zuse Relay, or else only on this computer.
    fn mcp_url(&self) -> Option<String> {
        let local = || {
            let origin = self.status["origin"].as_str()?;
            (self.status["running"] == true).then(|| origin.to_owned())
        };
        let base = self.relay().apps.or_else(local)?;
        Some(format!("{base}/mcp"))
    }
    fn start_mcp(&mut self, cx: &mut Context<Self>) {
        self.mcp_open_browser = false;
        let relay = self.relay();
        if relay.offer() == Offer::Switch {
            self.request(methods::SET_RELAY_APPS, json!({"enabled": true}), cx);
        } else {
            self.request(methods::START_BROWSER_ACCESS, json!({"openMcp": true}), cx);
        }
    }
    fn stop_mcp(&mut self, cx: &mut Context<Self>) {
        if self.relay().apps_on {
            self.request(methods::SET_RELAY_APPS, json!({"enabled": false}), cx);
        } else {
            self.request(methods::STOP_BROWSER_ACCESS, json!({}), cx);
        }
    }
    /// Opens the MCP connections modal, turning access on if it isn't yet.
    fn open_mcp(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_dialog(Dialog::Mcp, window, cx);
        if self.mcp_url().is_none() && !self.relay().apps_on {
            self.start_mcp(cx);
        } else {
            self.refresh(cx);
        }
    }
    fn copy_mcp_url(&mut self, url: String, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(url));
        self.mcp_copied = true;
        cx.notify();
        self.mcp_copied_reset = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_secs(2))
                .await;
            let _ = this.update(cx, |card, cx| {
                card.mcp_copied = false;
                cx.notify();
            });
        }));
    }
    /// Whether another device can get to this computer at all.
    fn reachable(&self) -> bool {
        self.direct_status["running"] == true
            || self.relay().reachable()
            || self.status["running"] == true
    }
    /// Shows a fresh code and watches for the device that scans it. A computer
    /// nothing can reach yet turns on Zuse Relay for it.
    fn open_pair(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_dialog(Dialog::Pair, window, cx);
        if !self.reachable() {
            self.request(methods::START_RELAY_ACCESS, json!({}), cx);
        } else if self.invitation.is_none() || self.paired_code().is_some() {
            self.create(cx);
        }
        self.poll = Some(cx.spawn(async move |this, cx| {
            let mut tick = 0u32;
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_secs(1))
                    .await;
                tick += 1;
                let open = this
                    .update(cx, |card, cx| {
                        let open = matches!(card.dialog, Some(Dialog::Pair));
                        if open && card.paired_code().is_none() && tick % 2 == 0 {
                            card.refresh(cx);
                        }
                        cx.notify();
                        open
                    })
                    .unwrap_or(false);
                if !open {
                    break;
                }
            }
        }));
    }
    /// The device that used the code on screen, once it has.
    fn paired_code(&self) -> Option<&zuse_remote::PeerMetadata> {
        let id = self.code_peer.as_ref()?;
        self.peers
            .iter()
            .find(|peer| &peer.id == id && peer.paired_at.is_some())
    }
    fn close_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        if matches!(self.dialog, Some(Dialog::Pair)) {
            self.poll = None;
            // A used code is spent; the next dialog makes a new one.
            if self.paired_code().is_some() {
                self.invitation = None;
            }
        }
        self.dialog = None;
        if let Some(focus) = self.return_focus.take() {
            window.on_next_frame(move |window, cx| window.focus(&focus, cx));
        }
        cx.notify();
    }
    pub(super) fn dismiss_on_escape(&mut self, cx: &mut Context<Self>) -> bool {
        if self.dialog.is_none() {
            return false;
        }
        if !self.busy {
            self.dialog = None;
            cx.notify();
        }
        true
    }
    /// `account` is the Zuse account row, listed among the ways to connect.
    pub(super) fn parts(
        &mut self,
        account: Option<AnyElement>,
        cx: &mut Context<Self>,
    ) -> PairingParts {
        use zuse_viewport::remote_access_style as r;
        let theme = Theme::of(cx).for_settings_surface();
        let busy = self.busy;
        let browser_running = self.status["running"] == true;
        let managed = self.status["managed"] == true;
        let relay = self.relay();
        let relay_ready = relay.offer() == Offer::Switch && relay.problem.is_none();
        let direct_running = self.direct_status["running"] == true;
        let direct_serve = self.direct_status["tailscaleServe"] == true;
        let tailscale_available = self.direct_status["tailscaleAvailable"] == true;
        // Any listener another device can reach makes a pairing code useful.
        let reachable = self.reachable();
        let routes = route_labels(&self.direct_status);

        // ---- Status, and every way another device can reach this computer ----
        let lan_on = direct_running && self.direct_status["lan"] != false;
        let tailnet_on = direct_running && self.direct_status["tailnet"] != false;
        let address = |kind: &str| -> Option<String> {
            self.direct_status["routes"]
                .as_array()
                .into_iter()
                .flatten()
                .find_map(|route| {
                    (route["kind"] == kind)
                        .then(|| {
                            route["origin"]
                                .as_str()
                                .and_then(|o| url::Url::parse(o).ok())
                        })
                        .flatten()
                        .and_then(|url| url.host_str().map(str::to_owned))
                })
        };
        let connected_through = self
            .engine
            .as_ref()
            .and_then(|e| e.link_status())
            .map(|link| {
                let latency = link
                    .rtt_ms
                    .map(|ms| format!(" · {ms} ms"))
                    .unwrap_or_default();
                format!(
                    "This window is connected through {}{latency}",
                    link.route.kind.label()
                )
            });
        let (headline, detail) = match (lan_on, tailnet_on, reachable) {
            _ if relay.reachable() => (
                "Reachable from any network",
                routes
                    .iter()
                    .cloned()
                    .chain(["Zuse Relay".to_owned()])
                    .collect::<Vec<_>>()
                    .join("  ·  "),
            ),
            (_, true, _) => ("Reachable at home and away", routes.join("  ·  ")),
            (true, false, _) => ("Reachable on your Wi-Fi", routes.join("  ·  ")),
            (false, false, true) => ("Reachable", "Through browser access.".to_owned()),
            _ => (
                "Only this computer can use Zuse",
                "Turn on a way to connect below. Zuse picks the fastest one on its own, and everything stays end-to-end encrypted.".to_owned(),
            ),
        };
        let dot = if reachable {
            theme.success
        } else {
            theme.text_faint
        };
        // Turning one network on or off restarts the listener with the new choice.
        let choose = move |lan: bool, tailnet: bool| -> (&'static str, Value) {
            if !lan && !tailnet {
                (methods::STOP_DIRECT_ACCESS, json!({}))
            } else {
                (
                    methods::START_DIRECT_ACCESS,
                    // Tailscale HTTPS comes on with the tailnet, so browsers can open it too.
                    json!({"lan": lan, "tailnet": tailnet, "tailscaleServe": tailnet && (direct_serve || !tailnet_on)}),
                )
            }
        };
        let way = |glyph: &'static str, title: &str, description: String| {
            widgets::card_row(&theme, false)
                .flex_nowrap()
                .child(row_glyph(&theme, glyph))
                .child(widgets::row_copy(&theme, title, &description))
        };
        let switch = |key: &'static str, on: bool, label: &'static str, enabled: bool| {
            widgets::toggle_switch(&theme, on, key)
                .id(key)
                .role(Role::Switch)
                .aria_label(label)
                .aria_toggled(if on {
                    gpui::Toggled::True
                } else {
                    gpui::Toggled::False
                })
                .tab_index(0)
                .when(!enabled, |v| v.opacity(0.4).cursor_default())
        };
        let wifi = way(
            "wifi",
            "Wi-Fi",
            if lan_on {
                address("lan")
                    .map(|a| format!("On · {a}"))
                    .unwrap_or_else(|| "On · waiting for a network".into())
            } else {
                "Phones and computers on the same network.".into()
            },
        )
        .child(
            switch(
                "native-route-lan",
                lan_on,
                "Allow connections over Wi-Fi",
                !busy,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                let (method, params) = choose(!lan_on, tailnet_on);
                this.request(method, params, cx)
            })),
        );
        let ts_supported = self.tailscale_status["supported"] != false;
        let ts_enabled = self.tailscale_status["enabled"] == true;
        let ts_state = self.tailscale_status["state"].as_str().unwrap_or("stopped");
        let ts_auth_url = self.tailscale_status["authUrl"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let ts_dns = self.tailscale_status["dnsName"]
            .as_str()
            .filter(|s| !s.is_empty());
        let ts_ip = self.tailscale_status["ips"]
            .as_array()
            .and_then(|ips| ips.first())
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty());
        let ts_login = self.tailscale_status["loginName"]
            .as_str()
            .filter(|s| !s.is_empty());
        let ts_running = ts_enabled && ts_state == "running";
        let tailscale_running = ts_running || tailscale_available;
        let ts_summary = if !ts_supported {
            "Tailscale is unavailable in this build.".to_owned()
        } else if !ts_enabled {
            "Reach this computer from your devices anywhere on your tailnet.".to_owned()
        } else if ts_state == "running" {
            match (ts_login, ts_dns, ts_ip) {
                (Some(login), Some(dns), _) => format!("On · {dns} · {login}"),
                (None, Some(dns), _) => format!("On · {dns}"),
                (Some(login), None, Some(ip)) => format!("On · {ip} · {login}"),
                (None, None, Some(ip)) => format!("On · {ip}"),
                _ => address("tailnet")
                    .map(|a| format!("On · {a}"))
                    .unwrap_or_else(|| "On".to_owned()),
            }
        } else if ts_state == "needs_approval" {
            "Waiting for admin approval in your Tailscale console.".to_owned()
        } else if ts_auth_url.is_some() || ts_state == "needs_login" {
            "Finish connecting Tailscale in your browser…".to_owned()
        } else {
            "Connecting to Tailscale…".to_owned()
        };
        let tailscale = div()
            .flex()
            .flex_col()
            .child(
                way("globe", "Tailscale", ts_summary)
                    .when(ts_enabled && ts_state == "needs_approval", |row| {
                        row.child(
                            row_button(
                                &theme,
                                widgets::ActionTone::Outlined,
                                "native-tailscale-approve",
                            )
                            .child("Approve")
                            .on_click(|_, _, cx| cx.open_url(TAILSCALE_MACHINES)),
                        )
                    })
                    .when_some(
                        ts_enabled
                            .then_some(ts_auth_url)
                            .flatten()
                            .filter(|_| ts_state != "running"),
                        |row, url| {
                            row.child(
                                row_button(
                                    &theme,
                                    widgets::ActionTone::Quiet,
                                    "native-tailscale-login",
                                )
                                .child("Open browser")
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        cx.open_url(&url);
                                        this.refresh(cx);
                                    },
                                )),
                            )
                        },
                    )
                    .when(ts_running, |row| {
                        row.child(
                            row_button(
                                &theme,
                                widgets::ActionTone::Quiet,
                                "native-tailscale-logout",
                            )
                            .child("Sign out")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.tailscale_connecting = false;
                                this.tailscale_auto_opened_url = None;
                                this.request(methods::LOGOUT_TAILSCALE, json!({}), cx);
                            })),
                        )
                    })
                    .child(
                        switch(
                            "native-route-tailnet",
                            ts_enabled,
                            "Allow connections over Tailscale",
                            !busy && ts_supported,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if !ts_supported {
                                return;
                            }
                            if ts_enabled {
                                this.tailscale_connecting = false;
                                this.tailscale_auto_opened_url = None;
                                this.request(methods::STOP_TAILSCALE, json!({}), cx);
                            } else {
                                this.tailscale_connecting = true;
                                this.tailscale_auto_opened_url = None;
                                this.request(methods::START_TAILSCALE, json!({}), cx);
                            }
                        })),
                    ),
            )
            .when_some(
                self.tailscale_status["error"]
                    .as_str()
                    .filter(|error| self.error.as_deref() != Some(*error)),
                |v, error| v.child(widgets::error_strip(&theme, error.to_owned())),
            );
        // Once the tailnet is on: where a phone browser opens Zuse, and who may connect unasked.
        let tailnet_live = tailnet_on && tailscale_running;
        let trusted_browser = self.direct_status["browserOrigin"]
            .as_str()
            .filter(|origin| {
                origin.starts_with("https://") && self.direct_status["browserSelfSigned"] != true
            })
            .map(str::to_owned);
        let serve_problem = self.direct_status["tailscaleServeProblem"]
            .as_str()
            .map(str::to_owned);
        let browser_row = tailnet_live.then(|| {
            let row = way(
                "monitor",
                "Open in a browser",
                match (&trusted_browser, &serve_problem) {
                    (Some(origin), _) => format!("{origin} · from any device on your tailnet"),
                    (None, Some(problem)) => problem.clone(),
                    (None, None) => "Getting a certificate from Tailscale…".into(),
                },
            );
            match (trusted_browser.clone(), serve_problem.is_some()) {
                (Some(origin), _) => row.child(
                    row_button(
                        &theme,
                        widgets::ActionTone::Outlined,
                        "native-copy-tailnet-browser",
                    )
                    .child("Copy")
                    .on_click(move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(origin.clone()))
                    }),
                ),
                (None, true) => row.child(
                    row_button(
                        &theme,
                        widgets::ActionTone::Outlined,
                        "native-tailscale-https-setup",
                    )
                    .child("Turn on HTTPS")
                    .on_click(cx.listener(|this, _, _, cx| {
                        cx.open_url(TAILSCALE_DNS);
                        // Turning the tailnet on again retries the certificate.
                        this.request(
                            methods::START_DIRECT_ACCESS,
                            json!({"tailscaleServe": true}),
                            cx,
                        );
                    })),
                ),
                _ => row,
            }
        });
        let relay_on = relay.running;
        let relay_row = way("cloud", "Zuse Relay", self.relay_text());
        let relay_row = match relay.offer() {
            Offer::ComingSoon => relay_row
                .opacity(0.55)
                .child(widgets::badge(&theme, "Coming soon")),
            Offer::SignIn => relay_row.child(
                row_button(
                    &theme,
                    widgets::ActionTone::Outlined,
                    "native-relay-sign-in",
                )
                .child(crate::localization::text("settings-acp_agents_sign_in", cx))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.request(methods::CLOUD_ACCOUNT_SIGN_IN, json!({}), cx)
                })),
            ),
            Offer::Switch => relay_row,
        }
        // One that is on can always be turned off.
        .when(relay_on || relay.offer() == Offer::Switch, |row| {
            row.child(
                switch(
                    "native-route-relay",
                    relay_on,
                    "Allow connections through Zuse Relay",
                    !busy,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    let method = if relay_on {
                        methods::STOP_RELAY_ACCESS
                    } else {
                        methods::START_RELAY_ACCESS
                    };
                    this.request(method, json!({}), cx)
                })),
            )
        });
        let status = widgets::card_row(&theme, true)
            .flex_nowrap()
            .child(
                div()
                    .w(px(ROW_GLYPH_WIDTH))
                    .flex_none()
                    .flex()
                    .justify_center()
                    .child(status_dot(dot, reachable)),
            )
            .child(widgets::row_copy(&theme, headline, &detail))
            .child(
                row_button(&theme, widgets::ActionTone::Solid, "native-open-pairing")
                    .child(
                        crate::icons::icon(crate::icons::SMARTPHONE)
                            .size(px(13.))
                            .text_color(zuse_viewport::palette::on_solid(
                                crate::popover::action_fill(&theme),
                            )),
                    )
                    .child("Connect device")
                    .when(!(reachable || relay_ready) || busy, |v| {
                        v.opacity(0.5).cursor_default()
                    })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if (reachable || relay_ready) && !this.busy {
                            this.open_pair(window, cx)
                        }
                    })),
            );
        let mcp_url = self.mcp_url();
        let apps_on = relay.apps_on;
        let mcp_on = apps_on || browser_running;
        let mcp_summary = match &mcp_url {
            None if apps_on => "Connecting…".into(),
            Some(url) => match self.mcp_grants.len() {
                0 => url.clone(),
                1 => format!("{url} · 1 app"),
                n => format!("{url} · {n} apps"),
            },
            None => "Use Zuse from Claude, Cursor, or another MCP client.".into(),
        };
        let mut mcp_row = way("link", "Connect external apps", mcp_summary);
        if let Some(url) = mcp_url.clone() {
            let copy_label = if self.mcp_copied { "Copied" } else { "Copy" };
            mcp_row = mcp_row
                .child(
                    row_button(&theme, widgets::ActionTone::Outlined, "native-copy-mcp-url")
                        .child(copy_label)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.copy_mcp_url(url.clone(), cx);
                        })),
                )
                .child(
                    row_button(
                        &theme,
                        widgets::ActionTone::Quiet,
                        "native-open-mcp-connections",
                    )
                    .child("Manage")
                    .when(busy, |button| button.opacity(0.5).cursor_default())
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.open_mcp(window, cx);
                    })),
                );
        }
        if apps_on || !browser_running || managed {
            mcp_row = mcp_row.child(
                switch(
                    "native-toggle-mcp",
                    mcp_on,
                    "Allow external apps over MCP",
                    !busy,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    if this.busy {
                        return;
                    }
                    if mcp_on {
                        this.stop_mcp(cx);
                    } else {
                        this.start_mcp(cx);
                    }
                })),
            );
        }
        let hero = widgets::section_card(&theme)
            .mt_0()
            .child(status)
            .child(relay_row)
            .child(wifi)
            .child(tailscale)
            .children(browser_row)
            .children(account.map(|row| {
                div()
                    .border_t_1()
                    .border_color(widgets::row_divider(&theme))
                    .child(row)
            }))
            .child(mcp_row)
            .when_some(connected_through, |v, line| {
                v.child(
                    widgets::card_row(&theme, false).child(
                        div()
                            .text_size(crate::typography::text_xs())
                            .text_color(theme.text_muted)
                            .child(SharedString::from(line)),
                    ),
                )
            })
            .when_some(self.direct_status["error"].as_str(), |v, error| {
                v.child(widgets::error_strip(&theme, error.to_owned()))
            })
            .into_any_element();

        // ---- Devices that can use this computer ----
        // A code nobody scanned isn't a device; the list holds only what actually paired.
        let mut peers: Vec<_> = self
            .peers
            .iter()
            .filter(|peer| peer.paired_at.is_some())
            .cloned()
            .collect();
        peers.sort_by_key(|peer| std::cmp::Reverse(peer.paired_at));
        let device_rows: Vec<AnyElement> = peers
            .into_iter()
            .enumerate()
            .map(|(index, peer)| {
                let id = peer.id.clone();
                let paired = peer.paired_at.is_some();
                let when = peer
                    .paired_at
                    .and_then(|at| chrono::DateTime::from_timestamp(at as i64, 0))
                    .map(|at| {
                        at.with_timezone(&chrono::Local)
                            .format("%b %-d")
                            .to_string()
                    });
                widgets::card_row(&theme, index == 0)
                    .flex_nowrap()
                    .child(row_glyph(&theme, "smartphone"))
                    .child(widgets::row_copy(
                        &theme,
                        &peer.label,
                        &if paired {
                            when.map(|w| format!("Paired {w}"))
                                .unwrap_or_else(|| "Paired".into())
                        } else {
                            "Waiting for the device to scan the code".into()
                        },
                    ))
                    .child(
                        row_button(
                            &theme,
                            widgets::ActionTone::Quiet,
                            ("native-revoke-pairing", index),
                        )
                        .text_color(theme.danger)
                        .child(crate::localization::text(
                            "settings-organizations_revoke",
                            cx,
                        ))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.request(methods::REVOKE_PAIRING, json!({"pairId": id}), cx);
                            cx.notify();
                        })),
                    )
                    .into_any_element()
            })
            .collect();

        let add_computer = row_button(
            &theme,
            widgets::ActionTone::Quiet,
            "native-open-paired-workspace",
        )
        .child(
            crate::icons::icon(crate::icons::PLUS)
                .size(px(13.))
                .text_color(theme.text_muted),
        )
        .child(crate::localization::message(
            cx,
            zuse_i18n::messages::chat::computer_switcher_add_computer,
        ))
        .on_click(cx.listener(|this, _, window, cx| this.open_dialog(Dialog::Computer, window, cx)))
        .into_any_element();

        // ---- Advanced: browser access over HTTPS and Tailscale HTTPS, behind a quiet link ----
        let advanced_toggle = div()
            .id("advanced-connection-settings")
            .px(px(4.))
            .text_size(px(12.))
            .text_color(theme.text_muted)
            .cursor_pointer()
            .hover(|v| v.text_color(theme.text))
            .role(Role::Button)
            .child(if self.advanced {
                "Hide advanced settings"
            } else {
                "Advanced settings"
            })
            .on_click(cx.listener(|this, _, _, cx| {
                this.advanced = !this.advanced;
                cx.notify();
            }))
            .into_any_element();
        let advanced = self.advanced.then(|| {
            widgets::section_card(&theme)
                .mt_0()
                .child(
                    widgets::card_row(&theme, true)
                        .child(details(
                            &theme,
                            "Browser access",
                            &if browser_running {
                                format!(
                                    "On · {}",
                                    self.status["origin"].as_str().unwrap_or("running")
                                )
                            } else {
                                "Serve the Zuse web app at an address and certificate you choose."
                                    .to_owned()
                            },
                        ))
                        .child(
                            r::small_button(
                                "start-browser-access",
                                if busy {
                                    "Updating…"
                                } else if browser_running {
                                    "Turn off"
                                } else {
                                    "Set up"
                                },
                            )
                            .when(busy || browser_running && !managed, |b| {
                                b.opacity(0.5).cursor_default()
                            })
                            .on_click(cx.listener(
                                move |this, _, window, cx| {
                                    if busy || browser_running && !managed {
                                        return;
                                    }
                                    this.open_dialog(Dialog::Network, window, cx);
                                },
                            )),
                        ),
                )
                .into_any_element()
        });

        let pair_dialog =
            matches!(self.dialog, Some(Dialog::Pair)).then(|| self.pair_dialog(&theme, cx));
        let mcp_dialog =
            matches!(self.dialog, Some(Dialog::Mcp)).then(|| self.mcp_dialog(&theme, cx));
        let dialog = pair_dialog
            .or(mcp_dialog)
            .or_else(|| self.dialog.clone().filter(|d| !matches!(d, Dialog::Pair | Dialog::Mcp)).map(|dialog| {
            let (title, description) = match &dialog {
                Dialog::Network if browser_running => ("Turn off browser access?", "Browsers using this address will disconnect. You can turn it on again at any time."),
                Dialog::Network => ("Set up browser access", "Choose the address and optional HTTPS configuration browsers will use."),
                Dialog::Computer => ("Add computer", "Paste a pairing link from the other computer to open its workspace."),
                Dialog::Pair | Dialog::Mcp => unreachable!("rendered by dedicated dialog"),
            };
            let mut body = r::dialog_body();
            match &dialog {
                Dialog::Network if !browser_running => {
                    body = body
                        .child(r::details("Listen address", "Use localhost for this computer or a LAN address with trusted HTTPS."))
                        .child(field(&theme, self.listen.clone()))
                        .child(r::details("Public URL", "HTTPS URL used by your other devices. Optional for localhost."))
                        .child(field(&theme, self.origin.clone()))
                        .child(r::details("HTTPS certificate and key", "File paths on this computer. Leave blank for a local connection."))
                        .child(field(&theme, self.certificate.clone()))
                        .child(field(&theme, self.key.clone()));
                }
                Dialog::Computer => body = body.child(field(&theme, self.destination.clone())),
                _ => {}
            }
            body = body.when_some(self.error.clone(), |v, error| v.child(widgets::error_strip(&theme, error)));
            let caption = if busy {
                "Updating…"
            } else {
                match dialog {
                    Dialog::Network if browser_running => "Turn off",
                    Dialog::Network => "Turn on",
                    Dialog::Computer => "Connect",
                    Dialog::Pair | Dialog::Mcp => "Done",
                }
            };
            let footer = r::dialog_footer()
                .child(
                    row_button(&theme, widgets::ActionTone::Quiet, "close-remote-dialog")
                        .aria_label(crate::localization::text("settings-organizations_cancel", cx))
                        .child(crate::localization::text("settings-organizations_cancel", cx))
                        .track_focus(&self.dialog_focus)
                        .on_click(cx.listener(|this, _, window, cx| this.close_dialog(window, cx))),
                )
                .child(row_button(&theme, widgets::ActionTone::Solid, "confirm-remote-dialog").aria_label(caption).child(caption).when(busy, |v| v.opacity(0.5)).on_click(cx.listener(move |this, _, window, cx| {
                    if this.busy {
                        return;
                    }
                    match &dialog {
                        Dialog::Network if browser_running => this.request(methods::STOP_BROWSER_ACCESS, json!({}), cx),
                        Dialog::Network => this.start(cx),
                        Dialog::Computer => this.open_destination(window, cx),
                        Dialog::Pair | Dialog::Mcp => {}
                    }
                })));
            r::Modal(
                r::dialog_panel("native-remote-dialog", title, description)
                    .track_focus(&self.dialog_root)
                    .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                        if event.keystroke.key == "escape" {
                            this.close_dialog(window, cx);
                            cx.stop_propagation();
                        }
                    }))
                    .child(body)
                    .child(footer)
                    .into_any_element(),
            )
            .into_any_element()
        }));
        let hero = div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(hero)
            .when(self.dialog.is_none(), |v| {
                v.when_some(self.error.clone(), |v, error| {
                    v.child(widgets::error_strip(&theme, error))
                })
            })
            .into_any_element();
        // ---- Devices on the tailnet asking to connect ----
        let requests = (!self.requests.is_empty()).then(|| {
            widgets::section_card(&theme)
                .mt_0()
                .children(self.requests.iter().enumerate().map(|(index, request)| {
                    let id = request["id"].as_str().unwrap_or_default().to_owned();
                    let deny_id = id.clone();
                    let phone = matches!(request["platform"].as_str(), Some("ios" | "android"));
                    widgets::card_row(&theme, index == 0)
                        .flex_nowrap()
                        .child(row_glyph(
                            &theme,
                            if phone { "smartphone" } else { "laptop" },
                        ))
                        .child(widgets::row_copy(
                            &theme,
                            &crate::pair_alert::request_title(request),
                            &crate::pair_alert::request_detail(request),
                        ))
                        .child(
                            row_button(
                                &theme,
                                widgets::ActionTone::Quiet,
                                ("native-deny-request", index),
                            )
                            .child("Deny")
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    this.answer_request(deny_id.clone(), false, cx)
                                },
                            )),
                        )
                        .child(
                            row_button(
                                &theme,
                                widgets::ActionTone::Solid,
                                ("native-allow-request", index),
                            )
                            .child("Allow")
                            .on_click(cx.listener(
                                move |this, _, _, cx| this.answer_request(id.clone(), true, cx),
                            )),
                        )
                        .into_any_element()
                }))
                .into_any_element()
        });

        // ---- Other Zuse computers on the tailnet ----
        let hosts: Vec<Value> = self.tailnet_hosts["hosts"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let tailnet = (self.tailnet_hosts["tailscale"] == "running").then(|| {
            let ask = self.ask.clone();
            let card = widgets::section_card(&theme).mt_0();
            if hosts.is_empty() {
                return card
                    .child(widgets::card_row(&theme, true).child(
                        div()
                            .text_size(crate::typography::text_xs())
                            .text_color(theme.text_muted)
                            .child("No other computers with Zuse on your tailnet yet. Turn on Tailscale in Zuse on them and they show up here."),
                    ))
                    .into_any_element();
            }
            card.children(hosts.iter().enumerate().map(|(index, host)| {
                let address = host["address"].as_str().unwrap_or_default().to_owned();
                let name = host["name"].as_str().unwrap_or("Computer").to_owned();
                let place = host["dnsName"].as_str().unwrap_or(&address).to_owned();
                let mine = ask.as_ref().filter(|ask| ask.address == address);
                let description = match mine {
                    Some(Ask { error: Some(error), .. }) => error.clone(),
                    Some(Ask { code: Some(code), .. }) => {
                        format!("Allow this computer on {name}. The code there should say {code}.")
                    }
                    Some(_) => "Asking…".to_owned(),
                    None => place,
                };
                let row = widgets::card_row(&theme, index == 0)
                    .flex_nowrap()
                    .child(row_glyph(&theme, "monitor"))
                    .child(widgets::row_copy(&theme, &name, &description));
                let waiting = mine.is_some_and(|ask| ask.error.is_none());
                if waiting {
                    row.child(
                        row_button(&theme, widgets::ActionTone::Quiet, ("native-cancel-ask", index))
                            .child("Cancel")
                            .on_click(cx.listener(|this, _, _, cx| this.cancel_ask(cx))),
                    )
                } else {
                    row.child(
                        row_button(&theme, widgets::ActionTone::Outlined, ("native-ask-host", index))
                            .child(if mine.is_some() { "Try again" } else { "Connect" })
                            .when(ask.as_ref().is_some_and(|a| a.error.is_none()), |b| {
                                b.opacity(0.5).cursor_default()
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if this.ask.as_ref().is_some_and(|a| a.error.is_none()) {
                                    return;
                                }
                                this.ask_host(address.clone(), cx)
                            })),
                    )
                }
                .into_any_element()
            }))
            .into_any_element()
        });

        PairingParts {
            hero,
            device_rows,
            add_computer,
            advanced_toggle,
            advanced,
            requests,
            tailnet,
            dialog,
        }
    }

    /// The pairing dialog: a title, two quiet tabs, and the code with nothing boxed around it.
    fn pair_dialog(&mut self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        use zuse_viewport::{remote_access_style as r, settings_style as s};
        let link = self
            .invitation
            .as_ref()
            .and_then(|target| target.export_link().ok());
        // Opens straight in Zuse on a computer that has it installed.
        let app_link = self
            .invitation
            .as_ref()
            .and_then(crate::links::pair_app_link);
        let paired = self.paired_code().map(|peer| peer.label.clone());
        let remaining = self
            .code_created
            .map(|at| 600u64.saturating_sub(at.elapsed().as_secs()));
        let expired = remaining == Some(0);
        let code_hidden = privacy::is_hidden(cx);
        let tab = self.pair_tab;
        let muted = theme.text_muted;
        let tailnet_ready = self.direct_status["running"] == true
            && self.direct_status["tailnet"] != false
            && self.direct_status["tailscaleAvailable"] == true;

        // Text tabs with a thin underline on the active one.
        let tab_item = |index: usize, label: &'static str, cx: &mut Context<Self>| {
            let active = tab == index;
            div()
                .id(("pair-tab", index))
                .pb(px(8.))
                .border_b_2()
                .border_color(if active {
                    theme.text
                } else {
                    gpui::transparent_black()
                })
                .text_size(px(13.))
                .cursor_pointer()
                .role(Role::Tab)
                .text_color(if active { theme.text } else { muted })
                .when(active, |v| v.font_weight(FontWeight::MEDIUM))
                .when(!active, |v| v.hover(|v| v.text_color(theme.text)))
                .child(label)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.pair_tab = index;
                    cx.notify();
                }))
        };
        let tabs = div()
            .w_full()
            .flex()
            .gap(px(20.))
            .border_b_1()
            .border_color(s::card_border().opacity(0.5))
            .child(tab_item(0, "Phone", cx))
            .child(tab_item(1, "Computer", cx));

        let text_action = |id: &'static str, label: &'static str| {
            div()
                .id(id)
                .text_size(px(12.))
                .text_color(muted)
                .cursor_pointer()
                .role(Role::Button)
                .hover(|v| v.text_color(theme.text))
                .child(label)
        };
        let countdown =
            div()
                .text_size(px(12.))
                .text_color(theme.text_faint)
                .child(SharedString::from(match remaining {
                    Some(0) => "Code expired".to_owned(),
                    Some(left) => format!("Expires in {}:{:02}", left / 60, left % 60),
                    None => "Creating a code…".to_owned(),
                }));
        let copy = link.clone().filter(|_| !expired);
        let footer_row = div()
            .w_full()
            .flex()
            .items_center()
            .justify_between()
            .child(countdown)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(14.))
                    .when_some(app_link.filter(|_| tab == 1 && !expired), |v, link| {
                        v.child(
                            text_action("native-copy-app-invitation", "Copy Zuse link").on_click(
                                move |_, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(link.clone()))
                                },
                            ),
                        )
                    })
                    .when_some(copy, |v, link| {
                        v.child(text_action("native-copy-invitation", "Copy link").on_click(
                            move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(link.clone()))
                            },
                        ))
                    })
                    .child(
                        text_action("native-new-invitation", "New code")
                            .on_click(cx.listener(|this, _, _, cx| this.create(cx))),
                    ),
            );

        let content: AnyElement = if let Some(name) = paired.clone() {
            div()
                .h(px(300.))
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(10.))
                .child(
                    div()
                        .size(px(52.))
                        .rounded_full()
                        .bg(theme.success.opacity(0.15))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(r::glyph("check").size(px(24.)).text_color(theme.success)),
                )
                .child(
                    div()
                        .text_size(px(14.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.text)
                        .child(SharedString::from(format!("{name} is connected"))),
                )
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(muted)
                        .child("It reconnects on its own."),
                )
                .into_any_element()
        } else if tab == 0 {
            div()
                .flex()
                .flex_col()
                .items_center()
                .gap(px(16.))
                .child(match &link {
                    Some(link) if !expired && !code_hidden => qr_code(link, 232.),
                    _ => div()
                        .size(px(232.))
                        .rounded(px(20.))
                        .border_1()
                        .border_dashed()
                        .border_color(s::card_border())
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(12.))
                        .text_color(muted)
                        .child(if self.busy {
                            "Creating a code…"
                        } else if code_hidden && link.is_some() && !expired {
                            "Show sensitive text to scan the code"
                        } else {
                            "Press New code"
                        })
                        .into_any_element(),
                })
                .child(
                    div()
                        .text_size(px(13.))
                        .text_color(theme.text)
                        .text_center()
                        .child("Open Zuse on your phone, tap Add computer, and scan."),
                )
                .when(tailnet_ready && !self.relay().reachable(), |v| {
                    v.child(
                        div()
                            .text_size(px(12.))
                            .text_color(muted)
                            .text_center()
                            .child("To use it away from home, sign in to Tailscale on your phone with the same account."),
                    )
                })
                .child(footer_row)
                .into_any_element()
        } else {
            div()
                .flex()
                .flex_col()
                .gap(px(14.))
                .child(div().text_size(px(13.)).text_color(theme.text).child("On the other computer, open the Zuse link, or open Remote access, choose Add computer, and paste the link."))
                .child(
                    div()
                        .h(px(36.))
                        .px(px(12.))
                        .rounded(px(10.))
                        .bg(s::frame_bg())
                        .flex()
                        .items_center()
                        .truncate()
                        .text_size(px(12.))
                        .font_family("monospace")
                        .text_color(muted)
                        .child(match link.as_deref() {
                            Some(l) => SensitiveText::value(
                                l.split('#').next().unwrap_or(l).to_owned() + "#pair=•••••",
                            ),
                            None => SensitiveText::new("Creating a link…"),
                        }),
                )
                .child(footer_row)
                .into_any_element()
        };

        let close = div()
            .id("close-remote-dialog")
            .track_focus(&self.dialog_focus)
            .size(px(26.))
            .rounded_full()
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .role(Role::Button)
            .aria_label("Close")
            .hover(|v| v.bg(s::frame_bg()))
            .child(
                crate::icons::icon(crate::icons::CLOSE)
                    .size(px(13.))
                    .text_color(muted),
            )
            .on_click(cx.listener(|this, _, window, cx| this.close_dialog(window, cx)));

        let panel = div()
            .id("native-pair-dialog")
            .role(Role::Dialog)
            .aria_label("Pair a device")
            .tab_group()
            .w(px(420.))
            .max_w(relative(1.))
            .max_h(relative(0.92))
            .overflow_y_scroll()
            .relative()
            .rounded(px(18.))
            .border_1()
            .border_color(s::card_border())
            .bg(s::card_bg())
            .flex()
            .flex_col()
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .track_focus(&self.dialog_root)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    this.close_dialog(window, cx);
                    cx.stop_propagation();
                }
            }))
            .child(phone_peek(theme))
            .child(
                div()
                    .px(px(22.))
                    .pb(px(22.))
                    .flex()
                    .flex_col()
                    .gap(px(18.))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .items_center()
                            .gap(px(4.))
                            .child(
                                div()
                                    .text_size(px(16.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.text)
                                    .child("Pair a device"),
                            )
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(muted)
                                    .child("End-to-end encrypted. The code works once."),
                            ),
                    )
                    .child(tabs)
                    .child(content)
                    .when_some(self.error.clone(), |v, error| {
                        v.child(widgets::error_strip(theme, error))
                    }),
            )
            .child(div().absolute().top(px(12.)).right(px(12.)).child(close));
        r::Modal(panel.into_any_element()).into_any_element()
    }

    fn mcp_dialog(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        use zuse_viewport::{remote_access_style as r, settings_style as s};
        let muted = theme.text_muted;
        let relay = self.relay();
        let running = self.status["running"] == true;
        let origin = self.status["origin"].as_str().map(str::to_owned);
        let mcp_url = self.mcp_url();
        let is_local = origin
            .as_deref()
            .and_then(|o| url::Url::parse(o).ok())
            .is_some_and(|u| matches!(u.host_str(), Some("localhost" | "127.0.0.1" | "[::1]")));
        let busy = self.busy;

        let close = div()
            .id("close-mcp-dialog")
            .track_focus(&self.dialog_focus)
            .size(px(26.))
            .rounded_full()
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .role(Role::Button)
            .aria_label("Close")
            .hover(|v| v.bg(s::frame_bg()))
            .child(
                crate::icons::icon(crate::icons::CLOSE)
                    .size(px(13.))
                    .text_color(muted),
            )
            .on_click(cx.listener(|this, _, window, cx| this.close_dialog(window, cx)));

        let url_pill = div()
            .h(px(40.))
            .pl(px(12.))
            .pr(px(5.))
            .rounded(px(12.))
            .bg(s::frame_bg())
            .border_1()
            .border_color(s::card_border())
            .flex()
            .items_center()
            .gap(px(8.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(12.5))
                    .font_family("monospace")
                    .text_color(if mcp_url.is_some() { theme.text } else { muted })
                    .child(SensitiveText::new(mcp_url.clone().unwrap_or_else(|| {
                        if busy || relay.apps_on {
                            "Connecting…".into()
                        } else {
                            "Off".into()
                        }
                    }))),
            )
            .child(match mcp_url.clone() {
                Some(url) => row_button(theme, widgets::ActionTone::Solid, "native-modal-copy-mcp")
                    .child(if self.mcp_copied { "Copied" } else { "Copy" })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.copy_mcp_url(url.clone(), cx);
                    }))
                    .into_any_element(),
                None => row_button(theme, widgets::ActionTone::Solid, "native-modal-start-mcp")
                    .child(if busy { "Starting…" } else { "Turn on" })
                    .when(busy, |b| b.opacity(0.5).cursor_default())
                    .on_click(cx.listener(|this, _, _, cx| this.start_mcp(cx)))
                    .into_any_element(),
            });

        // A local address can become one that works from anywhere.
        let widen = !relay.apps_on && running && is_local && relay.offer() == Offer::Switch;
        let scope_note = if relay.apps_on {
            "Works in apps anywhere, also in the cloud, while this computer is on. You approve each app here."
        } else if running && is_local {
            "Only for apps on this computer."
        } else if running {
            "Reachable from external apps over HTTPS."
        } else {
            "Turn it on to get a URL for your other apps."
        };

        let grants_header = div()
            .flex()
            .items_center()
            .justify_between()
            .child(
                div()
                    .text_size(px(12.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.text)
                    .child("Connected apps"),
            )
            .when(running && !relay.apps_on, |v| {
                v.child(
                    div()
                        .id("native-open-mcp-browser")
                        .text_size(px(12.))
                        .text_color(muted)
                        .cursor_pointer()
                        .hover(|h| h.text_color(theme.text))
                        .role(Role::Button)
                        .child("Open in browser")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.mcp_open_browser = true;
                            this.request(
                                methods::START_BROWSER_ACCESS,
                                json!({"openMcp": true}),
                                cx,
                            );
                        })),
                )
            });

        let grants_body = if self.mcp_grants.is_empty() {
            div()
                .py(px(12.))
                .rounded(px(10.))
                .bg(s::frame_bg())
                .flex()
                .justify_center()
                .text_size(px(12.))
                .text_color(muted)
                .child("No apps connected yet.")
                .into_any_element()
        } else {
            div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .children(self.mcp_grants.iter().enumerate().map(|(index, grant)| {
                    let id = grant["id"].as_str().unwrap_or_default().to_owned();
                    let name = grant["name"].as_str().unwrap_or("External app").to_owned();
                    let projects = grant["projects"].as_array().map_or(0, Vec::len);
                    let access_label = if grant["execute"] == true {
                        "Read & execute"
                    } else {
                        "Read-only"
                    };
                    let project_label = if projects == 1 {
                        "1 project".to_owned()
                    } else {
                        format!("{projects} projects")
                    };
                    div()
                        .px(px(12.))
                        .py(px(9.))
                        .rounded(px(10.))
                        .bg(s::frame_bg())
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(10.))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap(px(2.))
                                .child(
                                    div()
                                        .text_size(px(13.))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme.text)
                                        .truncate()
                                        .child(SharedString::from(name)),
                                )
                                .child(div().text_size(px(11.5)).text_color(muted).child(
                                    SharedString::from(format!("{access_label} · {project_label}")),
                                )),
                        )
                        .child(
                            row_button(
                                theme,
                                widgets::ActionTone::Quiet,
                                ("native-revoke-mcp", index),
                            )
                            .text_color(theme.danger)
                            .child("Revoke")
                            .when(busy, |b| b.opacity(0.5).cursor_default())
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    this.request(
                                        "ManageMcpConnections",
                                        json!({"action": "revoke", "id": id}),
                                        cx,
                                    );
                                },
                            )),
                        )
                }))
                .into_any_element()
        };

        let panel = div()
            .id("native-mcp-dialog")
            .role(Role::Dialog)
            .aria_label("Connect external apps")
            .tab_group()
            .w(px(420.))
            .max_w(relative(1.))
            .max_h(relative(0.92))
            .overflow_y_scroll()
            .relative()
            .rounded(px(18.))
            .border_1()
            .border_color(s::card_border())
            .bg(s::card_bg())
            .p(px(22.))
            .flex()
            .flex_col()
            .gap(px(18.))
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .track_focus(&self.dialog_root)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    this.close_dialog(window, cx);
                    cx.stop_propagation();
                }
            }))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .size(px(44.))
                            .rounded_full()
                            .bg(s::frame_bg())
                            .border_1()
                            .border_color(s::card_border())
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(r::glyph("link").size(px(18.)).text_color(theme.text)),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .items_center()
                            .gap(px(3.))
                            .child(
                                div()
                                    .text_size(px(16.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.text)
                                    .child("Connect external apps"),
                            )
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(muted)
                                    .text_center()
                                    .child("Paste this URL in Claude or Cursor and choose OAuth."),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(url_pill)
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(muted)
                            .text_center()
                            .child(scope_note),
                    )
                    .when(widen, |v| {
                        v.child(
                            div().flex().justify_center().child(
                                row_button(
                                    theme,
                                    widgets::ActionTone::Outlined,
                                    "native-mcp-anywhere",
                                )
                                .child("Use from anywhere")
                                .when(busy, |b| b.opacity(0.5).cursor_default())
                                .on_click(cx.listener(|this, _, _, cx| this.start_mcp(cx))),
                            ),
                        )
                    }),
            )
            .child(
                div()
                    .pt(px(14.))
                    .border_t_1()
                    .border_color(widgets::row_divider(theme))
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .child(grants_header)
                    .child(grants_body),
            )
            .when_some(self.error.clone(), |v, error| {
                v.child(widgets::error_strip(theme, error))
            })
            .child(div().absolute().top(px(12.)).right(px(12.)).child(close));

        r::Modal(panel.into_any_element()).into_any_element()
    }
}

/// The top of a phone showing the Add computer screen, fading into the dialog. Drawn like a real
/// handset: dark frame with a lit edge, slim bezel, island, status bar and side buttons.
fn phone_peek(theme: &Theme) -> Div {
    use zuse_viewport::settings_style as s;
    let body = gpui::rgb(0x0b0b0c);
    let edge = gpui::white().opacity(0.10);
    let screen = s::card_bg();
    let ink = theme.text;
    let faint = theme.text_muted;
    let bracket = |v: Div| v.absolute().size(px(10.)).border_color(ink.opacity(0.8));
    let side_button = |left: bool, top: f32, height: f32| {
        div()
            .absolute()
            .top(px(top))
            .when(left, |v| v.left(px(-3.)))
            .when(!left, |v| v.right(px(-3.)))
            .w(px(3.))
            .h(px(height))
            .rounded(px(2.))
            .bg(gpui::rgb(0x1a1a1c))
    };
    let phone = div()
        .relative()
        .w(px(184.))
        .h(px(300.))
        .rounded(px(38.))
        .bg(body)
        .border_1()
        .border_color(edge)
        .p(px(6.))
        .shadow_lg()
        .child(side_button(true, 64., 18.))
        .child(side_button(true, 92., 32.))
        .child(side_button(false, 84., 44.))
        .child(
            div()
                .relative()
                .size_full()
                .rounded(px(32.))
                .bg(screen)
                .overflow_hidden()
                .flex()
                .flex_col()
                // Status bar with the island between the time and the battery.
                .child(
                    div()
                        .h(px(30.))
                        .px(px(18.))
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_size(px(9.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(ink)
                                .child("9:41"),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(3.))
                                .children(
                                    [4., 6., 8.]
                                        .map(|h| div().w(px(2.)).h(px(h)).rounded(px(1.)).bg(ink)),
                                )
                                .child(
                                    div()
                                        .ml(px(3.))
                                        .w(px(16.))
                                        .h(px(8.))
                                        .rounded(px(2.5))
                                        .border_1()
                                        .border_color(ink.opacity(0.5))
                                        .p(px(1.))
                                        .child(div().w(px(10.)).h_full().rounded(px(1.)).bg(ink)),
                                ),
                        ),
                )
                .child(
                    div()
                        .absolute()
                        .top(px(8.))
                        .left_0()
                        .right_0()
                        .flex()
                        .justify_center()
                        .child(div().w(px(54.)).h(px(16.)).rounded_full().bg(body)),
                )
                // The Add computer screen.
                .child(
                    div()
                        .px(px(14.))
                        .pt(px(8.))
                        .flex()
                        .flex_col()
                        .gap(px(10.))
                        .child(
                            div()
                                .text_size(px(15.))
                                .font_weight(FontWeight::BOLD)
                                .text_color(ink)
                                .child("Add computer"),
                        )
                        .child(
                            div()
                                .h(px(96.))
                                .rounded(px(14.))
                                .bg(s::frame_bg())
                                .flex()
                                .flex_col()
                                .items_center()
                                .justify_center()
                                .gap(px(8.))
                                .child(
                                    div()
                                        .size(px(36.))
                                        .relative()
                                        .child(bracket(
                                            div()
                                                .top_0()
                                                .left_0()
                                                .border_t_2()
                                                .border_l_2()
                                                .rounded_tl(px(3.)),
                                        ))
                                        .child(bracket(
                                            div()
                                                .top_0()
                                                .right_0()
                                                .border_t_2()
                                                .border_r_2()
                                                .rounded_tr(px(3.)),
                                        ))
                                        .child(bracket(
                                            div()
                                                .bottom_0()
                                                .left_0()
                                                .border_b_2()
                                                .border_l_2()
                                                .rounded_bl(px(3.)),
                                        ))
                                        .child(bracket(
                                            div()
                                                .bottom_0()
                                                .right_0()
                                                .border_b_2()
                                                .border_r_2()
                                                .rounded_br(px(3.)),
                                        ))
                                        .child(
                                            div()
                                                .absolute()
                                                .inset_0()
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .child(
                                                    crate::icons::icon(crate::icons::QR)
                                                        .size(px(16.))
                                                        .text_color(ink),
                                                ),
                                        ),
                                )
                                .child(
                                    div()
                                        .text_size(px(10.))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(ink)
                                        .child("Scan QR code"),
                                ),
                        )
                        .child(
                            div()
                                .text_size(px(8.))
                                .text_color(faint)
                                .child("Or paste a link"),
                        ),
                ),
        );
    div()
        .relative()
        .h(px(172.))
        .w_full()
        .overflow_hidden()
        .rounded_t(px(18.))
        .bg(gpui::linear_gradient(
            180.,
            gpui::linear_color_stop(theme.accent.opacity(0.12), 0.),
            gpui::linear_color_stop(theme.accent.opacity(0.0), 1.),
        ))
        .child(
            div()
                .absolute()
                .top(px(26.))
                .left_0()
                .right_0()
                .flex()
                .justify_center()
                .child(phone),
        )
        .child(
            div()
                .absolute()
                .left_0()
                .right_0()
                .bottom_0()
                .h(px(64.))
                .bg(gpui::linear_gradient(
                    180.,
                    gpui::linear_color_stop(s::card_bg().opacity(0.), 0.),
                    gpui::linear_color_stop(s::card_bg(), 1.),
                )),
        )
}
