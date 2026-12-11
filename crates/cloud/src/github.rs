//! Read-through migration adapter. Existing GitHub OAuth/installation authority stays upstream.
pub mod native;

/// GitHub behavior/test migration pin; separate from the older read-only API catalogue baseline.
pub const GITHUB_REFERENCE_COMMIT: &str = "a0155d2dd11f07495a99d3737c9bd40a5c8b4508";

use crate::{access::Access, error::ApiError};
use zuse_protocol::cloud_projects::GithubCatalog;
pub struct LegacyGithub {
    url: reqwest::Url,
    http: reqwest::Client,
}
impl LegacyGithub {
    pub fn new(origin: &str) -> anyhow::Result<Self> {
        let mut url = reqwest::Url::parse(origin)?;
        anyhow::ensure!(
            url.scheme() == "https"
                && url.username().is_empty()
                && url.password().is_none()
                && url.query().is_none()
                && url.fragment().is_none(),
            "GitHub authority must be an HTTPS origin"
        );
        url.set_path("/v1/cloud/github");
        Ok(Self {
            url,
            http: reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(std::time::Duration::from_secs(20))
                .build()?,
        })
    }
    #[cfg(test)]
    pub(crate) fn test_url(&mut self, url: reqwest::Url) {
        self.url = url;
    }
    pub async fn catalog(&self, access: &Access, bearer: &str) -> Result<GithubCatalog, ApiError> {
        let mut request = self.http.get(self.url.clone()).bearer_auth(bearer);
        let scope = match &access.scope {
            crate::access::Scope::Personal => "personal".into(),
            crate::access::Scope::Organization { organization_id } => {
                format!("organization:{organization_id}")
            }
        };
        request = request.header("x-zuse-workspace", scope);
        let mut response = request.send().await.map_err(|_| unavailable())?;
        if !response.status().is_success() {
            return Err(unavailable());
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| unavailable())? {
            if bytes.len() + chunk.len() > 8 * 1024 * 1024 {
                return Err(unavailable());
            }
            bytes.extend_from_slice(&chunk);
        }
        let mut result: GithubCatalog =
            serde_json::from_slice(&bytes).map_err(|_| unavailable())?;
        // Permissions come from the freshly verified local scope, never upstream response hints.
        result.can_manage_installations = Some(
            access
                .membership
                .as_ref()
                .is_none_or(|m| matches!(m.role.slug.as_str(), "owner" | "admin")),
        );
        Ok(result)
    }

    /// Keep OAuth state, callbacks and installation ownership with the existing
    /// authority. The browser receives only its short-lived authorization URL.
    pub async fn install(
        &self,
        access: &Access,
        bearer: &str,
    ) -> Result<serde_json::Value, ApiError> {
        let mut url = self.url.clone();
        url.set_path("/v1/cloud/github/install");
        let scope = match &access.scope {
            crate::access::Scope::Personal => "personal".into(),
            crate::access::Scope::Organization { organization_id } => {
                format!("organization:{organization_id}")
            }
        };
        let mut response = self
            .http
            .post(url)
            .bearer_auth(bearer)
            .header("x-zuse-workspace", scope)
            .send()
            .await
            .map_err(|_| unavailable())?;
        if !response.status().is_success() {
            return Err(unavailable());
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| unavailable())? {
            if bytes.len() + chunk.len() > 16 * 1024 {
                return Err(unavailable());
            }
            bytes.extend_from_slice(&chunk);
        }
        let value: serde_json::Value = serde_json::from_slice(&bytes).map_err(|_| unavailable())?;
        install_destination(&self.url, &value)
    }
}
fn install_destination(
    origin: &reqwest::Url,
    value: &serde_json::Value,
) -> Result<serde_json::Value, ApiError> {
    let destination = value["url"].as_str().ok_or_else(unavailable)?;
    let destination = reqwest::Url::parse(destination).map_err(|_| unavailable())?;
    if destination.scheme() != "https"
        || !destination.username().is_empty()
        || destination.password().is_some()
        || destination.fragment().is_some()
        || destination.origin() != origin.origin()
        || destination.path() != "/v1/cloud/github/callback"
    {
        return Err(unavailable());
    }
    Ok(serde_json::json!({"url":destination.as_str()}))
}
fn unavailable() -> ApiError {
    ApiError::unavailable("cloud_github_unavailable")
}
