//! Optional cloud-only browser entry on the API service. Disabled unless
//! `ZUSE_CLOUD_BROWSER_ORIGIN` is configured. Static assets are optional when an
//! edge host (such as Cloudflare Workers at `https://code.zuse.sh`) serves the
//! client and proxies `/api/*` and `/v1/*` to this service.
use crate::config::Config;
use anyhow::{Context, Result, ensure};
use std::{path::PathBuf, sync::Arc, time::Duration};
use tokio_util::sync::CancellationToken;

const DEFAULT_MAX_SESSIONS: usize = 128;

pub struct Extension {
    router: axum::Router,
    browser: zuse_serve::hosted::HostedBrowser,
    shutdown: CancellationToken,
}
impl Extension {
    pub fn router(&self) -> axum::Router {
        self.router.clone()
    }
    /// Who is signed in to the web app a request comes from.
    pub fn session(&self) -> crate::shared_chats::Session {
        let browser = self.browser.clone();
        Arc::new(move |headers| browser.account(headers))
    }
}
impl Drop for Extension {
    fn drop(&mut self) {
        self.shutdown.cancel();
    }
}
fn non_empty_env(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}
pub fn from_env(config: &Config) -> Result<Option<Extension>> {
    let origin = non_empty_env("ZUSE_CLOUD_BROWSER_ORIGIN");
    let assets = non_empty_env("ZUSE_CLOUD_BROWSER_ASSETS");
    match (origin, assets) {
        (None, None) => Ok(None),
        (None, Some(_)) => {
            anyhow::bail!("Hosted browser assets require ZUSE_CLOUD_BROWSER_ORIGIN")
        }
        (Some(origin), assets) => {
            let api_origin = non_empty_env("API_ISSUER")
                .or_else(|| non_empty_env("CLOUD_PUBLIC_API_URL"))
                .unwrap_or_else(|| origin.clone());
            configured(
                &origin,
                &api_origin,
                assets.map(PathBuf::from),
                &config.workos_client_id,
                crate::slack::Config::from_env()?
                    .as_ref()
                    .map(crate::slack::Config::public_base),
            )
            .map(Some)
        }
    }
}
fn validate_https_origin(value: &str, label: &str) -> Result<String> {
    let parsed = reqwest::Url::parse(value).with_context(|| format!("Invalid {label}"))?;
    ensure!(
        parsed.scheme() == "https"
            && matches!(parsed.path(), "" | "/")
            && parsed.query().is_none()
            && parsed.fragment().is_none()
            && parsed.username().is_empty()
            && parsed.password().is_none()
            && !value.ends_with('/'),
        "{label} must be an exact HTTPS origin"
    );
    Ok(parsed.origin().ascii_serialization())
}
fn configured(
    origin: &str,
    public_api: &str,
    assets: Option<PathBuf>,
    public_client: &str,
    slack: Option<&str>,
) -> Result<Extension> {
    let browser_origin = validate_https_origin(origin, "hosted browser origin")?;
    let api_origin = validate_https_origin(public_api, "hosted public API origin")?;
    let mut factory = zuse_engine::hosted_cloud::Factory::new(&api_origin, public_client)?
        .with_browser_origin(&browser_origin)?;
    if let Some(slack) = slack {
        factory = factory.with_slack_origin(slack)?;
    }
    let shutdown = CancellationToken::new();
    let browser = zuse_serve::hosted::HostedBrowser::new(
        &browser_origin,
        Arc::new(factory),
        DEFAULT_MAX_SESSIONS,
        Duration::from_secs(8 * 3600),
    )?
    .with_shutdown(shutdown.clone());
    let sessions = browser.clone();
    let router = match assets {
        Some(assets) => {
            let assets = assets
                .canonicalize()
                .context("Hosted browser assets are unavailable")?;
            ensure!(
                assets.is_dir() && assets.join("index.html").is_file(),
                "Hosted browser requires a compiled client directory"
            );
            browser.router_with_assets(assets)?
        }
        None => browser.router_with_entry_redirect(),
    };
    Ok(Extension {
        router,
        browser: sessions,
        shutdown,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        body::Body,
        http::{HeaderValue, Request, StatusCode, header},
    };
    use tower::ServiceExt;

    #[tokio::test]
    async fn edge_served_split_origin_bootstraps_and_redirects_root() {
        let ext = configured(
            "https://code.zuse.sh",
            "https://api-rust.zuse.sh",
            None,
            "client_test",
            None,
        )
        .unwrap();
        let mut check = Request::builder()
            .method("POST")
            .uri("/api/session/check")
            .body(Body::empty())
            .unwrap();
        check.headers_mut().insert(
            header::ORIGIN,
            HeaderValue::from_static("https://code.zuse.sh"),
        );
        check
            .headers_mut()
            .insert("sec-fetch-site", HeaderValue::from_static("same-origin"));
        let response = ext.router().oneshot(check).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert!(response.headers().contains_key(header::SET_COOKIE));

        let root = Request::builder()
            .method("GET")
            .uri("/?plugin_ticket=t1&plugin_tenant=organization:org_1")
            .body(Body::empty())
            .unwrap();
        let redirected = ext.router().oneshot(root).await.unwrap();
        assert_eq!(redirected.status(), StatusCode::TEMPORARY_REDIRECT);
        assert_eq!(
            redirected.headers()[header::LOCATION],
            "https://code.zuse.sh/app/?plugin_ticket=t1&plugin_tenant=organization:org_1"
        );
    }

    #[test]
    fn rejects_non_https_or_trailing_slash_origins() {
        assert!(
            configured(
                "http://code.zuse.sh",
                "https://api-rust.zuse.sh",
                None,
                "client_test",
                None
            )
            .is_err()
        );
        assert!(
            configured(
                "https://code.zuse.sh/",
                "https://api-rust.zuse.sh",
                None,
                "client_test",
                None
            )
            .is_err()
        );
    }
}
