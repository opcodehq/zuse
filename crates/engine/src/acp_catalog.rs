//! Public ACP catalogue metadata is resolved on the selected computer.
use std::{
    collections::HashMap,
    sync::OnceLock,
    time::{Duration, Instant},
};
use tokio::sync::Mutex;
use zuse_protocol::custom_acp::catalog::{self, Catalog, RegistryAgent};

#[derive(Default)]
struct Cache {
    checked: Option<Instant>,
    error: Option<String>,
    icons: HashMap<String, String>,
    agents: Option<Vec<RegistryAgent>>,
}

impl Cache {
    fn accept(&mut self, result: Result<Vec<RegistryAgent>, String>) -> Catalog {
        let error = match result {
            Ok(agents) => {
                if self.agents.as_ref() != Some(&agents) {
                    self.icons.clear();
                }
                self.agents = Some(agents);
                None
            }
            Err(error) => Some(error),
        };
        self.checked = Some(Instant::now());
        self.error = error.clone();
        Catalog {
            platform: catalog::platform(),
            agents: self.agents.clone().unwrap_or_else(catalog::fallback),
            error,
        }
    }
}

async fn fetch(client: &reqwest::Client, url: &str) -> Result<Vec<RegistryAgent>, String> {
    let mut response = client
        .get(url)
        .send()
        .await
        .map_err(|_| "The ACP registry is unavailable.")?
        .error_for_status()
        .map_err(|_| "The ACP registry is unavailable.")?;
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| "The ACP registry download failed.")?
    {
        if bytes.len().saturating_add(chunk.len()) > catalog::MAX_REGISTRY_BYTES {
            return Err("The ACP registry exceeds the download limit.".into());
        }
        bytes.extend_from_slice(&chunk);
    }
    catalog::parse(&bytes).map_err(|_| "The ACP registry returned an invalid catalogue.".into())
}

static CACHE: OnceLock<Mutex<Cache>> = OnceLock::new();

pub(crate) async fn get(force: bool) -> Catalog {
    let mut cache = CACHE.get_or_init(Default::default).lock().await;
    if !force
        && cache.checked.is_some_and(|checked| {
            checked.elapsed()
                < Duration::from_secs(if cache.error.is_some() { 30 } else { 15 * 60 })
        })
    {
        return Catalog {
            platform: catalog::platform(),
            agents: cache.agents.clone().unwrap_or_else(catalog::fallback),
            error: cache.error.clone(),
        };
    }
    let result = match reqwest::Client::builder()
        .user_agent("Zuse/desktop")
        .timeout(Duration::from_secs(10))
        .build()
    {
        Ok(client) => fetch(&client, catalog::REGISTRY_URL).await,
        Err(_) => Err("The ACP registry is unavailable.".into()),
    };
    cache.accept(result)
}

pub(crate) async fn icon(id: &str) -> Option<String> {
    let catalogue = get(false).await;
    let url = catalogue
        .agents
        .iter()
        .find(|agent| agent.id == id)?
        .icon
        .as_ref()?;
    if !url.starts_with("https://cdn.agentclientprotocol.com/registry/") {
        return None;
    }
    if let Some(svg) = CACHE
        .get_or_init(Default::default)
        .lock()
        .await
        .icons
        .get(url)
        .cloned()
    {
        return Some(svg);
    }
    let client = reqwest::Client::builder()
        .user_agent("Zuse/desktop")
        .timeout(Duration::from_secs(5))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .ok()?;
    let mut response = client.get(url).send().await.ok()?.error_for_status().ok()?;
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.ok()? {
        if bytes.len().saturating_add(chunk.len()) > catalog::MAX_ICON_BYTES {
            return None;
        }
        bytes.extend_from_slice(&chunk);
    }
    let svg = String::from_utf8(bytes)
        .ok()
        .filter(|svg| svg.contains("<svg"))?;
    CACHE
        .get_or_init(Default::default)
        .lock()
        .await
        .icons
        .insert(url.clone(), svg.clone());
    Some(svg)
}
