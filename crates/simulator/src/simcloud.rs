//! SimCloud's hosted iOS simulators and Android emulators, started with the execution
//! host's own key and billed to that account while running. Phones start and stop over
//! HTTP; screenshots, input and installs go over each phone's command WebSocket.
use crate::phones::{Handle, Opened, PhoneHost, Provider, StopOnDrop, Target};
use anyhow::{Context, Result, anyhow, bail, ensure};
use async_trait::async_trait;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use futures::{SinkExt as _, StreamExt as _};
use reqwest::Method;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::net::TcpStream;
use tokio_tungstenite::{
    MaybeTlsStream, WebSocketStream,
    tungstenite::{Message, client::IntoClientRequest},
};
use zuse_protocol::simulators::Platform;

const DEFAULT_URL: &str = "https://sims.usemaui.ai";
/// A phone usually starts in a second, but a model nobody kept warm has to boot first.
const READY_TIMEOUT: Duration = Duration::from_secs(300);
/// How long one status request may wait on the server for a phone to become ready.
const READY_WAIT_MS: u64 = 20_000;
const COMMAND_TIMEOUT: Duration = Duration::from_secs(30);
const INSTALL_TIMEOUT: Duration = Duration::from_secs(150);
/// The server closes command sockets that go quiet. A command on a closed one may or may
/// not have run, so an idle socket is replaced instead of a command being repeated.
const SOCKET_IDLE: Duration = Duration::from_secs(60);

/// SimCloud's model keys and the names people pick from. Watches are left out: they rarely
/// start, and taps and Home don't fit them. A model missing here shows under its key.
const MODELS: [(&str, &str); 8] = [
    ("iphone", "iPhone"),
    ("iphone-se", "iPhone SE"),
    ("iphone-17e", "iPhone 17e"),
    ("iphone-16-pro-max", "iPhone 16 Pro Max"),
    ("ipad", "iPad"),
    ("ipad-pro-13", "iPad Pro 13-inch"),
    ("phone", "Android phone"),
    ("tablet", "Android tablet"),
];

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

/// A started phone's own address and the token that controls only that phone.
struct Live {
    platform: Platform,
    api_url: String,
    token: String,
    socket: tokio::sync::Mutex<Option<(Socket, Instant)>>,
}

#[derive(Clone)]
pub struct Client {
    http: reqwest::Client,
    base: String,
    key: String,
    live: Arc<Mutex<HashMap<String, Arc<Live>>>>,
}

impl Client {
    /// The execution host's own key (`SIMCLOUD_API_KEY`, optional `SIMCLOUD_API_URL`).
    pub fn from_env() -> Option<Self> {
        let set = |name: &str| std::env::var(name).ok().filter(|v| !v.trim().is_empty());
        let key = set("SIMCLOUD_API_KEY")?;
        let base = set("SIMCLOUD_API_URL").unwrap_or_else(|| DEFAULT_URL.into());
        Some(Self::new(&base, key.trim()))
    }
    pub fn new(base: &str, key: &str) -> Self {
        Self {
            http: reqwest::Client::builder()
                .timeout(Duration::from_secs(60))
                .build()
                .unwrap_or_default(),
            base: base.trim_end_matches('/').into(),
            key: key.into(),
            live: Arc::default(),
        }
    }
    async fn json(&self, method: Method, path: &str, body: Option<Value>) -> Result<Value> {
        let mut request = self
            .http
            .request(method, format!("{}{path}", self.base))
            .bearer_auth(&self.key)
            .header("x-simcloud-wait-ms", READY_WAIT_MS);
        if let Some(body) = body {
            request = request.json(&body);
        }
        let response = request
            .send()
            .await
            .map_err(reqwest::Error::without_url)
            .context("Could not reach the cloud phone service")?;
        let status = response.status();
        let text = response.text().await?;
        if !status.is_success() {
            let reply = serde_json::from_str(&text).unwrap_or(Value::Null);
            bail!(
                "The cloud phone service returned HTTP {status}: {}",
                detail(&reply)
            );
        }
        if text.trim().is_empty() {
            return Ok(Value::Null);
        }
        serde_json::from_str(&text).context("The cloud phone service returned invalid JSON")
    }
    fn live(&self, phone: &Handle) -> Result<Arc<Live>> {
        self.lives()
            .get(&phone.id)
            .cloned()
            .context("This cloud phone has stopped")
    }
    fn lives(&self) -> std::sync::MutexGuard<'_, HashMap<String, Arc<Live>>> {
        self.live.lock().unwrap_or_else(|e| e.into_inner())
    }
    /// Waits for a requested phone, then connects and reads its input space.
    async fn ready(&self, platform: Platform, id: &str) -> Result<Option<(u32, u32)>> {
        let path = instance(platform, id);
        let deadline = Instant::now() + READY_TIMEOUT;
        let status = loop {
            let asked = Instant::now();
            let status = self.json(Method::GET, &path, None).await?["status"].take();
            match status["state"].as_str() {
                Some("ready") => break status,
                Some("creating" | "assigned") => {}
                state => bail!(
                    "The cloud phone service could not start the phone: {}",
                    status["errorMessage"]
                        .as_str()
                        .or(status["terminationReason"].as_str())
                        .or(state)
                        .unwrap_or("no detail")
                ),
            }
            ensure!(
                Instant::now() < deadline,
                "The cloud phone was not ready after {} seconds",
                READY_TIMEOUT.as_secs()
            );
            // The server normally holds the request open; pace ourselves if it doesn't.
            tokio::time::sleep_until((asked + Duration::from_secs(1)).into()).await;
        };
        let field = |key: &str| {
            status[key]
                .as_str()
                .filter(|v| !v.is_empty())
                .map(str::to_owned)
                .with_context(|| {
                    format!("The cloud phone service did not return the phone's {key}")
                })
        };
        let live = Arc::new(Live {
            platform,
            api_url: field("apiUrl")?,
            token: field("token")?,
            socket: tokio::sync::Mutex::new(None),
        });
        let screen = match platform {
            Platform::Android => None,
            Platform::Ios => {
                let info = live.call("deviceInfo", json!({}), COMMAND_TIMEOUT).await?;
                let size = |key: &str| {
                    info[key]
                        .as_f64()
                        .map(|v| v.round() as u32)
                        .filter(|v| (1..=8192).contains(v))
                };
                Some(size("screenWidth").zip(size("screenHeight")).context(
                    "The cloud phone service did not report the screen size, which taps need",
                )?)
            }
        };
        self.lives().insert(id.to_owned(), live);
        Ok(screen)
    }
    /// Phones download builds themselves and refuse addresses that redirect, which most
    /// release links do.
    async fn direct_url(&self, url: &str) -> Result<String> {
        let response = self
            .http
            .get(url)
            .send()
            .await
            .context("Could not reach the build's address")?;
        ensure!(
            response.status().is_success(),
            "The build's address returned HTTP {}",
            response.status()
        );
        ensure!(
            response.url().scheme() == "https",
            "The build's address redirects to one without https"
        );
        Ok(response.url().to_string())
    }
}

impl Live {
    async fn connect(&self) -> Result<Socket> {
        let path = match self.platform {
            Platform::Ios => "signaling",
            Platform::Android => "ws",
        };
        let rest = self
            .api_url
            .strip_prefix("http")
            .context("The cloud phone service returned an invalid phone address")?;
        let mut request = format!("ws{rest}/{path}").into_client_request()?;
        request
            .headers_mut()
            .insert("authorization", format!("Bearer {}", self.token).parse()?);
        let (socket, _) = tokio_tungstenite::connect_async(request)
            .await
            .context("Could not connect to the cloud phone")?;
        Ok(socket)
    }
    /// Runs one command. The socket is kept only after a full reply, so a failed, timed out
    /// or cancelled command never leaves a half-read one behind.
    async fn call(&self, kind: &str, mut command: Value, timeout: Duration) -> Result<Value> {
        let mut kept = self.socket.lock().await;
        let reply = async {
            let mut socket = match kept.take() {
                Some((socket, used)) if used.elapsed() < SOCKET_IDLE => socket,
                _ => self.connect().await?,
            };
            command["type"] = kind.into();
            command["id"] = kind.into();
            socket.send(Message::Text(command.to_string())).await?;
            while let Some(message) = socket.next().await {
                let Message::Text(text) = message? else {
                    continue;
                };
                let reply: Value = serde_json::from_str(&text)?;
                if reply["id"] == kind {
                    return Ok((socket, reply));
                }
            }
            Err(anyhow!("the connection closed before it answered"))
        };
        let (socket, reply) = tokio::time::timeout(timeout, reply)
            .await
            .map_err(|_| anyhow!("no answer after {} seconds", timeout.as_secs()))
            .and_then(|reply| reply)
            .with_context(|| format!("Cloud phone {kind} failed"))?;
        *kept = Some((socket, Instant::now()));
        let failed =
            !reply["error"].is_null() || reply["result"].as_str().is_some_and(|r| r != "success");
        ensure!(!failed, "Cloud phone {kind} failed: {}", detail(&reply));
        Ok(reply)
    }
}

#[async_trait]
impl PhoneHost for Client {
    fn provider(&self) -> Provider {
        Provider::Simcloud
    }
    async fn targets(&self) -> Result<Vec<Target>> {
        let profiles = self
            .json(Method::GET, "/api/v1/device_profiles", None)
            .await?;
        Ok(parse_targets(&profiles))
    }
    async fn start(&self, _chat_id: &str, target: &Target) -> Result<Opened> {
        let model = MODELS
            .iter()
            .find(|(_, name)| *name == target.model)
            .map_or(target.model.as_str(), |(key, _)| key);
        let version = target
            .os_version
            .rsplit(' ')
            .next()
            .unwrap_or(&target.os_version);
        let created = self
            .json(
                Method::POST,
                collection(target.platform),
                Some(json!({"spec": {
                    "model": model,
                    "clues": [{"kind": "OSVersion", "osVersion": version}],
                    "inactivityTimeout": "10m",
                    "hardTimeout": "60m",
                }})),
            )
            .await?;
        let id = created["metadata"]["id"]
            .as_str()
            .filter(zuse_revyl::safe_id)
            .context("The cloud phone service did not return a phone id")?;
        let handle = Handle {
            id: id.into(),
            // Stopping needs the platform even when the phone never became ready.
            session: zuse_revyl::platform_key(target.platform).into(),
        };
        let mut guard = StopOnDrop(Arc::new(self.clone()), Some(handle.clone()));
        let screen = self.ready(target.platform, &handle.id).await?;
        guard.1 = None;
        Ok(Opened { handle, screen })
    }
    async fn screenshot(&self, phone: &Handle) -> Result<Vec<u8>> {
        let live = self.live(phone)?;
        let options = match live.platform {
            Platform::Ios => json!({"format": "png", "size": "full"}),
            Platform::Android => json!({"format": "png"}),
        };
        let reply = live.call("screenshot", options, COMMAND_TIMEOUT).await?;
        let data = match live.platform {
            Platform::Ios => reply["base64"].as_str(),
            Platform::Android => reply["payload"]["dataUri"]
                .as_str()
                .and_then(|uri| uri.strip_prefix("data:image/png;base64,")),
        };
        STANDARD
            .decode(data.context("The cloud phone service returned no screenshot")?)
            .context("The cloud phone service returned an invalid screenshot")
    }
    async fn act(&self, phone: &Handle, action: &str, body: Option<Value>) -> Result<()> {
        let live = self.live(phone)?;
        let body = body.unwrap_or_default();
        let ios = live.platform == Platform::Ios;
        let (kind, command) = match action {
            "tap" => ("tap", json!({"x": body["x"], "y": body["y"]})),
            // The field was tapped already, and typing goes to whatever has the focus.
            "input" if ios => ("typeText", json!({"text": body["text"]})),
            "input" => ("setText", json!({"text": body["text"]})),
            "go_home" if ios => (
                "performActions",
                json!({"actions": [
                    {"type": "buttonDown", "button": "home"},
                    {"type": "buttonUp", "button": "home"},
                ]}),
            ),
            "go_home" => ("pressKey", json!({"keyName": "home"})),
            "back" if !ios => ("pressKey", json!({"keyName": "back"})),
            "install" => {
                let url = body["app_url"].as_str().context("A build needs a URL")?;
                let url = self.direct_url(url).await?;
                let kind = if ios { "appInstallation" } else { "asset" };
                live.call(kind, json!({"url": url}), INSTALL_TIMEOUT)
                    .await?;
                return Ok(());
            }
            "launch" => {
                let field = if ios { "bundleId" } else { "packageName" };
                ("launchApp", json!({field: body["bundle_id"]}))
            }
            _ => bail!("Unsupported phone action"),
        };
        live.call(kind, command, COMMAND_TIMEOUT).await?;
        Ok(())
    }
    async fn stop(&self, phone: &Handle) -> Result<()> {
        let platform = zuse_revyl::parse_platform(&phone.session).context("Invalid phone")?;
        self.json(Method::DELETE, &instance(platform, &phone.id), None)
            .await?;
        self.lives().remove(&phone.id);
        Ok(())
    }
}

fn collection(platform: Platform) -> &'static str {
    match platform {
        Platform::Ios => "/v1/ios_instances",
        Platform::Android => "/v1/android_instances",
    }
}
fn instance(platform: Platform, id: &str) -> String {
    format!("{}/{id}", collection(platform))
}
fn detail(reply: &Value) -> String {
    let message = [
        &reply["error"],
        &reply["error"]["message"],
        &reply["message"],
    ]
    .into_iter()
    .find_map(Value::as_str)
    .unwrap_or("no detail");
    message.chars().take(300).collect()
}
fn parse_targets(profiles: &Value) -> Vec<Target> {
    let mut targets = Vec::new();
    for (platform, os) in [(Platform::Ios, "iOS"), (Platform::Android, "Android")] {
        let served = &profiles[zuse_revyl::platform_key(platform)];
        let list = |key: &str| {
            let values = served[key].as_array().into_iter().flatten();
            values.filter_map(Value::as_str).collect::<Vec<_>>()
        };
        for version in list("osVersions") {
            for key in list("models").into_iter().filter(|key| *key != "watch") {
                let name = MODELS.iter().find(|(k, _)| *k == key);
                targets.push(Target {
                    platform,
                    model: name.map_or(key, |(_, name)| name).into(),
                    os_version: format!("{os} {version}"),
                });
            }
        }
    }
    zuse_revyl::sort_targets(&mut targets);
    targets
}
