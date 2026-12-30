//! Revyl's device API: hosted iOS simulators and Android emulators, billed while running.
//! Used directly by an execution host with its own Revyl key, and by Zuse cloud with the
//! key of the account a phone bills to. A start that fails or is cancelled stops its phone;
//! Revyl's idle timeout is the backstop when the caller dies first.
use anyhow::{Context, Result, anyhow, bail};
use reqwest::Method;
use serde_json::{Value, json};
use std::time::{Duration, Instant};
pub use zuse_protocol::simulators::Platform;

const DEFAULT_URL: &str = "https://backend.revyl.ai";
const READY_TIMEOUT: Duration = Duration::from_secs(300);
/// Revyl stops a phone nobody has touched for this long.
pub const IDLE_TIMEOUT_SECONDS: u64 = 600;

#[derive(Clone)]
pub struct Client {
    http: reqwest::Client,
    base: String,
    key: String,
    poll: Duration,
}

/// A model and OS version Revyl can start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub platform: Platform,
    pub model: String,
    pub os_version: String,
}

/// A running phone. `screen` is Revyl's input space (iOS points, Android pixels).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Started {
    pub run: String,
    pub session: String,
    pub screen: Option<(u32, u32)>,
}

impl Client {
    /// The execution host's own key (`REVYL_API_KEY`, optional `REVYL_API_URL`).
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
    pub fn with_key(key: &str) -> Self {
        Self::new(DEFAULT_URL, key)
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
    /// Readiness poll interval; tests shorten it.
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
            .map_err(reqwest::Error::without_url)
            .context("Could not reach the cloud phone service")?;
        let status = response.status();
        if !status.is_success() {
            let text = response.text().await.unwrap_or_default();
            bail!(
                "The cloud phone service returned HTTP {status}: {}",
                detail(&text)
            );
        }
        Ok(response)
    }
    async fn json(&self, method: Method, path: &str, body: Option<Value>) -> Result<Value> {
        let text = self.send(method, path, body).await?.text().await?;
        if text.trim().is_empty() {
            return Ok(Value::Null);
        }
        serde_json::from_str(&text).context("The cloud phone service returned invalid JSON")
    }

    /// Every model and OS pair this account can start.
    pub async fn targets(&self) -> Result<Vec<Target>> {
        let targets = self
            .json(Method::GET, "/api/v1/execution/device-targets", None)
            .await?;
        Ok(parse_targets(&targets))
    }

    /// Starts a phone and returns once it accepts input.
    pub async fn start(&self, target: &Target) -> Result<Started> {
        let begun = self.begin(target).await?;
        let mut guard = StopOnDrop(self.clone(), Some(begun));
        let screen = self.ready(&guard.1.as_ref().unwrap().run).await?;
        let mut phone = guard.1.take().unwrap();
        if target.platform == Platform::Ios && screen.is_none() {
            self.stop_detached(phone);
            bail!(
                "The cloud phone service did not report this iPhone's screen size, which taps need"
            );
        }
        phone.screen = screen;
        Ok(phone)
    }
    /// Requests a phone without waiting for it. The caller owns stopping it, including
    /// when [`Client::ready`] fails.
    pub async fn begin(&self, target: &Target) -> Result<Started> {
        let started = self
            .json(
                Method::POST,
                "/api/v1/execution/start_device",
                Some(json!({
                    "platform": platform_key(target.platform),
                    "device_model": target.model,
                    "os_version": target.os_version,
                    "idle_timeout_seconds": IDLE_TIMEOUT_SECONDS,
                })),
            )
            .await?;
        if let Some(error) = started["error"].as_str().filter(|e| !e.trim().is_empty()) {
            let billing = started["billing_url"]
                .as_str()
                .map(|url| format!(" Billing: {url}"))
                .unwrap_or_default();
            bail!("The cloud phone service could not start the phone: {error}.{billing}");
        }
        let run = started["workflow_run_id"]
            .as_str()
            .filter(safe_id)
            .context("The cloud phone service did not return a phone run id")?
            .to_owned();
        let session = started["session_id"]
            .as_str()
            .filter(safe_id)
            .unwrap_or_default()
            .to_owned();
        Ok(Started {
            run,
            session,
            screen: None,
        })
    }
    /// Waits until a begun phone accepts input and returns its input space.
    pub async fn ready(&self, run: &str) -> Result<Option<(u32, u32)>> {
        anyhow::ensure!(safe_id(&run), "Invalid phone run id");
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
                                "Cloud phone {status}: {}",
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
            "Cloud phone was not ready after {} seconds ({last})",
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
        anyhow::ensure!(safe_id(&run), "Invalid phone run id");
        let response = self
            .send(Method::GET, &Self::proxy(run, "screenshot"), None)
            .await?;
        Ok(response.bytes().await?.to_vec())
    }
    /// Runs a device action; Revyl reports refused actions as `success: false`.
    pub async fn act(&self, run: &str, action: &str, body: Option<Value>) -> Result<()> {
        anyhow::ensure!(safe_id(&run), "Invalid phone run id");
        anyhow::ensure!(ACTIONS.contains(&action), "Unsupported phone action");
        let reply = self.proxy_json(run, action, body).await?;
        if reply["success"] == false {
            bail!(
                "Cloud phone {action} failed: {}",
                reply["error"].as_str().unwrap_or("no detail")
            );
        }
        Ok(())
    }
    pub async fn stop(&self, run: &str, session: &str) -> Result<()> {
        let path = if safe_id(&session) {
            format!("/api/v1/execution/device/sessions/{session}/stop")
        } else {
            anyhow::ensure!(safe_id(&run), "Invalid phone run id");
            format!("/api/v1/execution/device/status/cancel/{run}")
        };
        self.send(Method::POST, &path, None).await?;
        Ok(())
    }
    /// Best effort for paths that cannot wait, such as shutdown and revoked consent.
    pub fn stop_detached(&self, phone: Started) {
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            let client = self.clone();
            runtime.spawn(async move {
                let _ = client.stop(&phone.run, &phone.session).await;
            });
        }
    }
}

/// Device actions a caller may proxy. Everything else (logs, app data, scripts) stays closed.
pub const ACTIONS: [&str; 7] = [
    "tap", "input", "go_home", "back", "swipe", "install", "launch",
];

struct StopOnDrop(Client, Option<Started>);
impl Drop for StopOnDrop {
    fn drop(&mut self) {
        if let Some(phone) = self.1.take() {
            self.0.stop_detached(phone);
        }
    }
}

pub fn platform_key(platform: Platform) -> &'static str {
    match platform {
        Platform::Ios => "ios",
        Platform::Android => "android",
    }
}
pub fn parse_platform(key: &str) -> Option<Platform> {
    match key {
        "ios" => Some(Platform::Ios),
        "android" => Some(Platform::Android),
        _ => None,
    }
}
/// Run and session ids are path segments, so only plain ids are accepted.
pub fn safe_id(id: &&str) -> bool {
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
    let message: String = message.chars().take(300).collect();
    if message.is_empty() {
        "no detail".into()
    } else {
        message
    }
}
pub fn parse_targets(targets: &Value) -> Vec<Target> {
    let mut found = Vec::new();
    for platform in [Platform::Ios, Platform::Android] {
        let entry = &targets["platforms"][platform_key(platform)];
        let models = entry["available_models"].as_array().into_iter().flatten();
        for model in models.filter_map(Value::as_str) {
            let runtimes = entry["compatible_runtimes"][model].as_array();
            for runtime in runtimes.into_iter().flatten().filter_map(Value::as_str) {
                found.push(Target {
                    platform,
                    model: model.into(),
                    os_version: runtime.into(),
                });
            }
        }
    }
    sort_targets(&mut found);
    found
}
/// iOS first, then newest OS version, then phones before tablets, then model name.
pub fn sort_targets(targets: &mut [Target]) {
    let version = |s: &str| {
        s.split(|c: char| !c.is_ascii_digit())
            .filter_map(|n| n.parse::<u32>().ok())
            .collect::<Vec<_>>()
    };
    let tablet = |t: &Target| t.model.contains("iPad") || t.model.to_lowercase().contains("tablet");
    targets.sort_by(|a, b| {
        (a.platform != Platform::Ios)
            .cmp(&(b.platform != Platform::Ios))
            .then_with(|| version(&b.os_version).cmp(&version(&a.os_version)))
            .then_with(|| tablet(a).cmp(&tablet(b)))
            .then_with(|| a.model.cmp(&b.model))
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn targets_sort_newest_first_and_ids_stay_plain() {
        let targets = parse_targets(&json!({"platforms":{
            "ios":{"available_models":["iPhone 16","iPhone 18 Pro"],"compatible_runtimes":{"iPhone 16":["iOS 26.2","iOS 18.5"],"iPhone 18 Pro":["iOS 27.0"]}},
            "android":{"available_models":["Pixel 7"],"compatible_runtimes":{"Pixel 7":["Android 14"]}}}}));
        let labels: Vec<_> = targets
            .iter()
            .map(|t| format!("{} {}", t.model, t.os_version))
            .collect();
        assert_eq!(
            labels,
            [
                "iPhone 18 Pro iOS 27.0",
                "iPhone 16 iOS 26.2",
                "iPhone 16 iOS 18.5",
                "Pixel 7 Android 14"
            ]
        );
        assert!(safe_id(&"run-1_a"));
        assert!(!safe_id(&"../stop"));
        assert!(!safe_id(&""));
    }
}
