//! Hosted phones. A host either talks to a provider (Revyl or SimCloud) with the execution
//! host's own key, or asks Zuse cloud, which starts Revyl phones on the account's behalf and
//! bills Zuse credits.
//! Every phone remembers the host that started it, so a sign-out or account switch can
//! still stop it.
use anyhow::{Context, Result, anyhow, bail};
use async_trait::async_trait;
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};
use zuse_protocol::simulators::{Device, Platform};
pub use zuse_revyl::Target;

/// Who runs a hosted phone. Every phone's device id starts with its provider's key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Provider {
    Revyl,
    Simcloud,
}
impl Provider {
    const ALL: [Self; 2] = [Self::Revyl, Self::Simcloud];
    fn key(self) -> &'static str {
        match self {
            Self::Revyl => "revyl",
            Self::Simcloud => "simcloud",
        }
    }
    /// What to do when no host for this provider is set up.
    pub(crate) fn setup_hint(self) -> &'static str {
        match self {
            Self::Revyl => {
                "Sign in to Zuse cloud, or set REVYL_API_KEY on this execution host, to use cloud phones"
            }
            Self::Simcloud => "Set SIMCLOUD_API_KEY on this execution host to use this cloud phone",
        }
    }
}
const CLOUD_START_TIMEOUT: Duration = Duration::from_secs(420);

/// What a host needs to address a started phone again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Handle {
    pub id: String,
    pub session: String,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Opened {
    pub handle: Handle,
    /// Input space (iOS points, Android pixels) when the host knows it.
    pub screen: Option<(u32, u32)>,
}

#[async_trait]
pub trait PhoneHost: Send + Sync + 'static {
    fn provider(&self) -> Provider;
    async fn targets(&self) -> Result<Vec<Target>>;
    /// Starts a phone for a chat and returns once it accepts input.
    async fn start(&self, chat_id: &str, target: &Target) -> Result<Opened>;
    async fn screenshot(&self, phone: &Handle) -> Result<Vec<u8>>;
    async fn act(&self, phone: &Handle, action: &str, body: Option<Value>) -> Result<()>;
    async fn stop(&self, phone: &Handle) -> Result<()>;
}

/// Best effort for paths that cannot wait, such as shutdown and revoked consent.
pub(crate) fn stop_detached(host: Arc<dyn PhoneHost>, phone: Handle) {
    if let Ok(runtime) = tokio::runtime::Handle::try_current() {
        runtime.spawn(async move {
            let _ = host.stop(&phone).await;
        });
    }
}

#[async_trait]
impl PhoneHost for zuse_revyl::Client {
    fn provider(&self) -> Provider {
        Provider::Revyl
    }
    async fn targets(&self) -> Result<Vec<Target>> {
        zuse_revyl::Client::targets(self).await
    }
    async fn start(&self, _chat_id: &str, target: &Target) -> Result<Opened> {
        let started = zuse_revyl::Client::start(self, target).await?;
        Ok(Opened {
            handle: Handle {
                id: started.run,
                session: started.session,
            },
            screen: started.screen,
        })
    }
    async fn screenshot(&self, phone: &Handle) -> Result<Vec<u8>> {
        zuse_revyl::Client::screenshot(self, &phone.id).await
    }
    async fn act(&self, phone: &Handle, action: &str, body: Option<Value>) -> Result<()> {
        zuse_revyl::Client::act(self, &phone.id, action, body).await
    }
    async fn stop(&self, phone: &Handle) -> Result<()> {
        zuse_revyl::Client::stop(self, &phone.id, &phone.session).await
    }
}

/// Where and as whom to call Zuse cloud's phone API. Desktops use the signed-in account
/// (`/v1/cloud/phones`); cloud computers use their runtime credential
/// (`/v1/cloud/workspaces/{id}/runtime/phones`).
#[derive(Clone)]
pub struct Grant {
    pub base: reqwest::Url,
    pub token: String,
    pub organization: Option<String>,
}
#[async_trait]
pub trait Grants: Send + Sync + 'static {
    async fn grant(&self) -> Result<Grant>;
}

/// Zuse cloud phones are not offered here: nobody is signed in, or the service has
/// phones turned off. The catalog is then simply empty rather than an error.
#[derive(Debug)]
pub struct CloudUnavailable;
impl std::fmt::Display for CloudUnavailable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Sign in to Zuse cloud to use cloud phones")
    }
}
impl std::error::Error for CloudUnavailable {}

/// Phones started and billed by Zuse cloud.
#[derive(Clone)]
pub struct CloudPhones {
    http: reqwest::Client,
    grants: Arc<dyn Grants>,
    poll: Duration,
}
impl CloudPhones {
    pub fn new(grants: Arc<dyn Grants>) -> Self {
        Self {
            http: reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(Duration::from_secs(60))
                .build()
                .unwrap_or_default(),
            grants,
            poll: Duration::from_secs(2),
        }
    }
    #[cfg(test)]
    pub(crate) fn polling(mut self, poll: Duration) -> Self {
        self.poll = poll;
        self
    }
    async fn send(
        &self,
        method: reqwest::Method,
        path: &[&str],
        body: Option<Value>,
    ) -> Result<reqwest::Response> {
        let grant = self
            .grants
            .grant()
            .await
            .map_err(|_| anyhow::Error::new(CloudUnavailable))?;
        let mut url = grant.base.clone();
        url.path_segments_mut()
            .map_err(|_| anyhow!("Invalid Zuse cloud origin"))?
            .pop_if_empty()
            .extend(path);
        let mut request = self.http.request(method, url).bearer_auth(&grant.token);
        if let Some(organization) = &grant.organization {
            request = request.header("x-zuse-workspace", format!("organization:{organization}"));
        }
        if let Some(body) = body {
            request = request.json(&body);
        }
        let response = request.send().await.context("Could not reach Zuse cloud")?;
        if response.status().is_success() {
            return Ok(response);
        }
        // A service without cloud phones answers 404 for the whole API.
        if response.status() == reqwest::StatusCode::NOT_FOUND
            && (path.is_empty() || path == ["devices"])
        {
            return Err(anyhow::Error::new(CloudUnavailable));
        }
        let code = response
            .json::<Value>()
            .await
            .ok()
            .and_then(|v| v["error"].as_str().map(str::to_owned))
            .unwrap_or_default();
        Err(anyhow!(cloud_error(&code)))
    }
    async fn json(
        &self,
        method: reqwest::Method,
        path: &[&str],
        body: Option<Value>,
    ) -> Result<Value> {
        Ok(self.send(method, path, body).await?.json().await?)
    }
}
/// Plain-language reasons for the phone API's error codes.
pub(crate) fn cloud_error(code: &str) -> String {
    match code {
        "cloud_entitlement_required" | "cloud_phones_plan_required" => {
            "Cloud phones need a paid Zuse cloud plan".into()
        }
        "cloud_phones_disabled" => "An admin turned off cloud phones for this workspace".into(),
        "cloud_billing_hold" | "cloud_billing_period_missing" => {
            "Cloud phones are paused: this workspace is out of credit or reached its spending cap"
                .into()
        }
        "cloud_phones_limit" => {
            "This workspace already has the most cloud phones it can run at once; close one first"
                .into()
        }
        "cloud_phones_unavailable" => "Cloud phones are not available right now".into(),
        "cloud_phone_not_found" => "This cloud phone has stopped".into(),
        "" => "Zuse cloud refused the phone request".into(),
        other => format!("Zuse cloud refused the phone request ({other})"),
    }
}
#[async_trait]
impl PhoneHost for CloudPhones {
    fn provider(&self) -> Provider {
        Provider::Revyl
    }
    async fn targets(&self) -> Result<Vec<Target>> {
        let reply = match self.json(reqwest::Method::GET, &["devices"], None).await {
            Err(error) if error.is::<CloudUnavailable>() => return Ok(Vec::new()),
            reply => reply?,
        };
        let mut targets: Vec<Target> = reply["devices"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|d| {
                Some(Target {
                    platform: zuse_revyl::parse_platform(d["platform"].as_str()?)?,
                    model: d["model"].as_str()?.into(),
                    os_version: d["osVersion"].as_str()?.into(),
                })
            })
            .collect();
        zuse_revyl::sort_targets(&mut targets);
        Ok(targets)
    }
    async fn start(&self, chat_id: &str, target: &Target) -> Result<Opened> {
        let started = self
            .json(
                reqwest::Method::POST,
                &[],
                Some(json!({
                    "chatId": chat_id,
                    "platform": zuse_revyl::platform_key(target.platform),
                    "model": target.model,
                    "osVersion": target.os_version,
                })),
            )
            .await?;
        let id = started["phone"]["phoneId"]
            .as_str()
            .filter(zuse_revyl::safe_id)
            .context("Zuse cloud did not return a phone id")?
            .to_owned();
        let handle = Handle {
            id,
            session: String::new(),
        };
        let mut guard = StopOnDrop(Arc::new(self.clone()), Some(handle.clone()));
        let deadline = tokio::time::Instant::now() + CLOUD_START_TIMEOUT;
        loop {
            let phone = self.json(reqwest::Method::GET, &[&handle.id], None).await?;
            match phone["phone"]["state"].as_str() {
                Some("running") => {
                    let size = |key: &str| {
                        phone["phone"][key]
                            .as_u64()
                            .and_then(|v| u32::try_from(v).ok())
                            .filter(|v| (1..=8192).contains(v))
                    };
                    guard.1 = None;
                    return Ok(Opened {
                        handle,
                        screen: size("screenWidth").zip(size("screenHeight")),
                    });
                }
                Some("starting") => {}
                _ => bail!(
                    "{}",
                    phone["phone"]["error"]
                        .as_str()
                        .unwrap_or("The cloud phone stopped before it was ready")
                ),
            }
            if tokio::time::Instant::now() >= deadline {
                bail!("The cloud phone was not ready after 7 minutes");
            }
            tokio::time::sleep(self.poll).await;
        }
    }
    async fn screenshot(&self, phone: &Handle) -> Result<Vec<u8>> {
        Ok(self
            .send(reqwest::Method::GET, &[&phone.id, "screenshot"], None)
            .await?
            .bytes()
            .await?
            .to_vec())
    }
    async fn act(&self, phone: &Handle, action: &str, body: Option<Value>) -> Result<()> {
        self.send(
            reqwest::Method::POST,
            &[&phone.id, "actions", action],
            Some(body.unwrap_or_else(|| json!({}))),
        )
        .await?;
        Ok(())
    }
    async fn stop(&self, phone: &Handle) -> Result<()> {
        self.send(reqwest::Method::DELETE, &[&phone.id], None)
            .await?;
        Ok(())
    }
}
/// Stops a phone whose start fails or is cancelled.
pub(crate) struct StopOnDrop(pub Arc<dyn PhoneHost>, pub Option<Handle>);
impl Drop for StopOnDrop {
    fn drop(&mut self) {
        if let Some(phone) = self.1.take() {
            stop_detached(self.0.clone(), phone);
        }
    }
}

/// A phone running for one chat session.
#[derive(Clone)]
pub(crate) struct Phone {
    pub host: Arc<dyn PhoneHost>,
    pub handle: Handle,
    pub platform: Platform,
    pub screen: Option<(u32, u32)>,
    pub frame: Option<(u32, u32)>,
    pub last_tap: Option<(i64, i64)>,
}

pub(crate) fn is_cloud(id: &str) -> bool {
    provider(id).is_some()
}
fn provider(id: &str) -> Option<(Provider, &str)> {
    let (key, rest) = id.split_once(':')?;
    let provider = Provider::ALL.into_iter().find(|p| p.key() == key)?;
    Some((provider, rest))
}
/// The provider and target a cloud device id names.
pub(crate) fn parse_id(id: &str) -> Option<(Provider, Target)> {
    let (provider, rest) = provider(id)?;
    let (platform, rest) = rest.split_once(':')?;
    let (model, os_version) = rest.rsplit_once('@')?;
    let platform = zuse_revyl::parse_platform(platform)?;
    (!model.is_empty() && !os_version.is_empty()).then(|| {
        let target = Target {
            platform,
            model: model.into(),
            os_version: os_version.into(),
        };
        (provider, target)
    })
}
pub(crate) fn device(provider: Provider, target: &Target) -> Device {
    let Target {
        platform,
        model,
        os_version,
    } = target;
    let platform_key = zuse_revyl::platform_key(*platform);
    Device {
        id: format!("{}:{platform_key}:{model}@{os_version}", provider.key()),
        name: model.clone(),
        platform: *platform,
        runtime: format!("{os_version} · Cloud"),
        booted: false,
        serial: None,
        cloud: true,
    }
}
/// Maps a normalized tap to the phone's input space. iOS takes points, turned to match the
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
