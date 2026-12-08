//! Revyl cloud phones: hosted iOS simulators and Android emulators, billed while running.
//! Every phone started here is stopped when its chat session ends; Revyl's idle timeout
//! is the backstop when the host dies before it can stop one.
use anyhow::{Context, Result, anyhow, bail, ensure};
use reqwest::Method;
use serde_json::{Value, json};
use std::time::{Duration, Instant};
use zuse_protocol::simulators::{Device, Platform};

const PREFIX: &str = "revyl:";
const DEFAULT_URL: &str = "https://backend.revyl.ai";
const READY_TIMEOUT: Duration = Duration::from_secs(300);
const IDLE_TIMEOUT_SECONDS: u64 = 600;
pub(crate) const RUNTIME_SUFFIX: &str = " · Revyl cloud";

#[derive(Clone)]
pub(crate) struct Revyl {
    http: reqwest::Client,
    base: String,
    key: String,
    poll: Duration,
}

/// A started phone. `screen` is the input space Revyl reports (iOS points, Android pixels).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Phone {
    pub run: String,
    pub session: String,
    pub platform: Platform,
    pub screen: Option<(u32, u32)>,
    pub frame: Option<(u32, u32)>,
    pub last_tap: Option<(i64, i64)>,
}

impl Revyl {
    pub fn from_env() -> Option<Self> {
        let key = std::env::var("REVYL_API_KEY")
            .ok()
            .filter(|k| !k.trim().is_empty())?;
        let base = std::env::var("REVYL_API_URL")
            .ok()
            .filter(|u| !u.trim().is_empty())
            .unwrap_or_else(|| DEFAULT_URL.into());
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
            poll: Duration::from_secs(1),
        }
    }
    #[cfg(test)]
    pub fn polling(mut self, poll: Duration) -> Self {
        self.poll = poll;
        self
    }
    async fn send(
        &self,
        method: Method,
        path: &str,
        body: Option<Value>,
    ) -> Result<reqwest::Response> {
        let mut request = self
            .http
            .request(method, format!("{}{path}", self.base))
            .bearer_auth(&self.key);
        if let Some(body) = body {
            request = request.json(&body);
        }
        let response = request
            .send()
            .await
            .with_context(|| format!("Could not reach Revyl ({path})"))?;
        let status = response.status();
        if !status.is_success() {
            let text = response.text().await.unwrap_or_default();
            bail!("Revyl returned HTTP {status}: {}", detail(&text));
        }
        Ok(response)
    }
    async fn json(&self, method: Method, path: &str, body: Option<Value>) -> Result<Value> {
        let text = self.send(method, path, body).await?.text().await?;
        if text.trim().is_empty() {
            return Ok(Value::Null);
        }
        serde_json::from_str(&text).context("Revyl returned invalid JSON")
    }

    /// Every model and OS pair Revyl can start, as picker devices.
    pub async fn devices(&self) -> Result<Vec<Device>> {
        let targets = self
            .json(Method::GET, "/api/v1/execution/device-targets", None)
            .await?;
        Ok(parse_targets(&targets))
    }

    /// Starts a phone and returns once it accepts input. A phone that never becomes ready,
    /// or whose start is cancelled, is stopped rather than left running.
    pub async fn start(&self, platform: Platform, model: &str, runtime: &str) -> Result<Phone> {
        let started = self
            .json(
                Method::POST,
                "/api/v1/execution/start_device",
                Some(json!({
                    "platform": platform_key(platform),
                    "device_model": model,
                    "os_version": runtime,
                    "idle_timeout_seconds": IDLE_TIMEOUT_SECONDS,
                })),
            )
            .await?;
        if let Some(error) = started["error"].as_str().filter(|e| !e.trim().is_empty()) {
            let billing = started["billing_url"]
                .as_str()
                .map(|url| format!(" Billing: {url}"))
                .unwrap_or_default();
            bail!("Revyl could not start the phone: {error}.{billing}");
        }
        let run = started["workflow_run_id"]
            .as_str()
            .filter(safe_id)
            .context("Revyl did not return a phone run id")?
            .to_owned();
        let session = started["session_id"]
            .as_str()
            .filter(safe_id)
            .unwrap_or_default()
            .to_owned();
        let mut guard = StopOnDrop(
            self.clone(),
            Some(Phone {
                run,
                session,
                platform,
                screen: None,
                frame: None,
                last_tap: None,
            }),
        );
        let screen = self.wait_ready(&guard.1.as_ref().unwrap().run).await?;
        let mut phone = guard.1.take().unwrap();
        ensure!(
            platform != Platform::Ios || screen.is_some(),
            "Revyl did not report this iPhone's screen size, which taps need"
        );
        phone.screen = screen;
        Ok(phone)
    }
    async fn wait_ready(&self, run: &str) -> Result<Option<(u32, u32)>> {
        let deadline = Instant::now() + READY_TIMEOUT;
        let mut worker = false;
        let mut last = String::from("waiting for a phone");
        while Instant::now() < deadline {
            if !worker {
                match self
                    .json(
                        Method::GET,
                        &format!("/api/v1/execution/streaming/worker-connection/{run}"),
                        None,
                    )
                    .await
                {
                    Ok(connection) => {
                        let status = connection["status"]
                            .as_str()
                            .unwrap_or_default()
                            .to_ascii_lowercase();
                        if matches!(status.as_str(), "failed" | "stopped" | "cancelled") {
                            bail!(
                                "Revyl phone {status}: {}",
                                connection["message"]
                                    .as_str()
                                    .or(connection["error"].as_str())
                                    .unwrap_or("the worker ended before it was ready")
                            );
                        }
                        worker = status == "ready"
                            || connection["worker_ws_url"]
                                .as_str()
                                .is_some_and(|url| !url.is_empty());
                        last = format!("worker {status}");
                    }
                    Err(error) => last = format!("{error:#}"),
                }
            }
            if worker {
                // The worker exists before it binds the device; health says when input works.
                match self.proxy_json(run, "health", None).await {
                    Ok(health) if health["device_connected"] == true => {
                        let size = |key: &str| {
                            health[key]
                                .as_u64()
                                .and_then(|v| u32::try_from(v).ok())
                                .filter(|v| (1..=8192).contains(v))
                        };
                        return Ok(size("screen_width").zip(size("screen_height")));
                    }
                    Ok(_) => last = "device not connected yet".into(),
                    Err(error) => last = format!("{error:#}"),
                }
            }
            tokio::time::sleep(self.poll).await;
        }
        Err(anyhow!(
            "Revyl phone was not ready after {} seconds ({last})",
            READY_TIMEOUT.as_secs()
        ))
    }
    fn proxy(run: &str, action: &str) -> String {
        format!("/api/v1/execution/device-proxy/{run}/{action}")
    }
    async fn proxy_json(&self, run: &str, action: &str, body: Option<Value>) -> Result<Value> {
        let method = if action == "health" {
            Method::GET
        } else {
            Method::POST
        };
        self.json(method, &Self::proxy(run, action), body).await
    }
    pub async fn screenshot(&self, run: &str) -> Result<Vec<u8>> {
        let response = self
            .send(Method::GET, &Self::proxy(run, "screenshot"), None)
            .await?;
        Ok(response.bytes().await?.to_vec())
    }
    /// Runs a device action; Revyl reports refused actions as `success: false`.
    pub async fn act(&self, run: &str, action: &str, body: Option<Value>) -> Result<()> {
        let reply = self.proxy_json(run, action, body).await?;
        if reply["success"] == false {
            bail!(
                "Revyl {action} failed: {}",
                reply["error"].as_str().unwrap_or("no detail")
            );
        }
        Ok(())
    }
    pub async fn stop(&self, phone: &Phone) -> Result<()> {
        let path = if phone.session.is_empty() {
            format!("/api/v1/execution/device/status/cancel/{}", phone.run)
        } else {
            format!("/api/v1/execution/device/sessions/{}/stop", phone.session)
        };
        self.send(Method::POST, &path, None).await?;
        Ok(())
    }
    /// Best effort for paths that cannot wait, such as shutdown and revoked consent.
    pub fn stop_detached(&self, phone: Phone) {
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            let revyl = self.clone();
            runtime.spawn(async move {
                let _ = revyl.stop(&phone).await;
            });
        }
    }
}

struct StopOnDrop(Revyl, Option<Phone>);
impl Drop for StopOnDrop {
    fn drop(&mut self) {
        if let Some(phone) = self.1.take() {
            self.0.stop_detached(phone);
        }
    }
}

pub(crate) fn is_cloud(id: &str) -> bool {
    id.starts_with(PREFIX)
}
pub(crate) fn device_id(platform: Platform, model: &str, runtime: &str) -> String {
    format!("{PREFIX}{}:{model}@{runtime}", platform_key(platform))
}
/// Returns the platform, model, and OS version encoded in a cloud device id.
pub(crate) fn parse_id(id: &str) -> Option<(Platform, &str, &str)> {
    let (platform, rest) = id.strip_prefix(PREFIX)?.split_once(':')?;
    let platform = match platform {
        "ios" => Platform::Ios,
        "android" => Platform::Android,
        _ => return None,
    };
    let (model, runtime) = rest.rsplit_once('@')?;
    (!model.is_empty() && !runtime.is_empty()).then_some((platform, model, runtime))
}
fn platform_key(platform: Platform) -> &'static str {
    match platform {
        Platform::Ios => "ios",
        Platform::Android => "android",
    }
}
fn safe_id(id: &&str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}
fn detail(text: &str) -> String {
    let parsed = serde_json::from_str::<Value>(text).ok();
    let message = parsed
        .as_ref()
        .and_then(|v| {
            ["detail", "message", "error"]
                .iter()
                .find_map(|key| v[key].as_str().map(str::to_owned))
        })
        .unwrap_or_else(|| text.trim().to_owned());
    let mut message: String = message.chars().take(300).collect();
    if message.is_empty() {
        message = "no detail".into();
    }
    message
}
pub(crate) fn parse_targets(targets: &Value) -> Vec<Device> {
    let mut devices = Vec::new();
    for platform in [Platform::Ios, Platform::Android] {
        let entry = &targets["platforms"][platform_key(platform)];
        let models = entry["available_models"].as_array().into_iter().flatten();
        for model in models.filter_map(Value::as_str) {
            let runtimes = entry["compatible_runtimes"][model].as_array();
            for runtime in runtimes.into_iter().flatten().filter_map(Value::as_str) {
                devices.push(Device {
                    id: device_id(platform, model, runtime),
                    name: model.into(),
                    platform,
                    runtime: format!("{runtime}{RUNTIME_SUFFIX}"),
                    booted: false,
                    serial: None,
                    cloud: true,
                });
            }
        }
    }
    devices
}
/// Maps a normalized tap to Revyl's input space. iOS takes points, turned to match the
/// frame after a rotation; Android takes screenshot pixels.
pub(crate) fn tap_point(phone: &Phone, frame: (u32, u32), x: f64, y: f64) -> (i64, i64) {
    let (width, height) = match (phone.platform, phone.screen) {
        (Platform::Ios, Some((w, h))) if (w > h) != (frame.0 > frame.1) && frame.0 != frame.1 => {
            (h, w)
        }
        (Platform::Ios, Some(screen)) => screen,
        _ => frame,
    };
    let scale = |v: f64, size: u32| (v * (f64::from(size) - 1.).max(0.)).round() as i64;
    (scale(x, width), scale(y, height))
}
