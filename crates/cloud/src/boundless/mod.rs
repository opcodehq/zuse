//! Boundless Provisioning API client (Draft v2) and per-account managed key lifecycle.
//!
//! One Boundless team (`sk-prov-...`) owns virtual users keyed by Zuse's
//! `account_id`. Both the provisioning key and minted per-user inference keys
//! remain strictly server-side; user keys are encrypted at rest with
//! [`crate::crypto::MasterKey`].
pub mod coverage;
pub mod store;
pub mod sync;
#[cfg(test)]
mod tests;

pub use store::BoundlessControl;

use crate::error::ApiError;
use axum::http::StatusCode;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::BTreeMap, time::Duration};
use zeroize::Zeroizing;

pub const MIGRATION: &str = include_str!("../../migrations/0111_boundless_provisioning.sql");

pub const DEFAULT_API_URL: &str = "https://api.inference.boundless.network";
pub const PROVISIONING_KEY_ENV: &str = "BOUNDLESS_PROVISIONING_KEY";
pub const API_URL_ENV: &str = "BOUNDLESS_API_URL";
pub const INFERENCE_URL_ENV: &str = "BOUNDLESS_INFERENCE_URL";
/// Team inference key (`sk-…`): runs the credit models and reads the live
/// model list.
pub const INFERENCE_KEY_ENV: &str = "BOUNDLESS_INFERENCE_KEY";
pub const PLAN_MAP_ENV: &str = "ZUSE_BOUNDLESS_PLAN_MAP";

/// Where the add-on's API is.
pub(crate) fn api_url() -> anyhow::Result<String> {
    match std::env::var(API_URL_ENV) {
        Ok(raw) if !raw.trim().is_empty() => validate_origin_url(&raw, API_URL_ENV),
        _ => Ok(DEFAULT_API_URL.to_owned()),
    }
}
/// Where model requests go, on an account's plan and on credits alike.
pub(crate) fn inference_url() -> anyhow::Result<String> {
    match std::env::var(INFERENCE_URL_ENV) {
        Ok(url) if !url.trim().is_empty() => validate_origin_url(&url, INFERENCE_URL_ENV),
        _ => Ok(format!("{}/v1/responses", api_url()?)),
    }
}

/// Default Boundless add-on offer -> Boundless plan mapping.
/// Currently sells one $209/mo add-on (`boundless-max-v1` -> `max`).
pub fn default_plan_map() -> BTreeMap<String, String> {
    BTreeMap::from([(
        zuse_protocol::cloud_billing::plans::BOUNDLESS_MAX_OFFER.into(),
        "max".into(),
    )])
}

/// Parse `ZUSE_BOUNDLESS_PLAN_MAP` JSON (`{"cloud":"starter","cloud-max":"pro"}`).
pub fn parse_plan_map(raw: &str) -> anyhow::Result<BTreeMap<String, String>> {
    let map: BTreeMap<String, String> = serde_json::from_str(raw).map_err(|_| {
        anyhow::anyhow!("Invalid {PLAN_MAP_ENV}: expected JSON object of string->string")
    })?;
    for (zuse_plan, boundless_plan) in &map {
        anyhow::ensure!(
            !zuse_plan.trim().is_empty()
                && !boundless_plan.trim().is_empty()
                && boundless_plan.len() <= 64,
            "Invalid plan mapping entry in {PLAN_MAP_ENV}"
        );
    }
    Ok(map)
}

/// Validate an HTTP(S) base URL: HTTPS required, except loopback HTTP for tests.
pub(crate) fn validate_origin_url(raw: &str, name: &str) -> anyhow::Result<String> {
    let url = reqwest::Url::parse(raw.trim()).map_err(|_| anyhow::anyhow!("Invalid {name} URL"))?;
    let loopback = url.host_str().is_some_and(|host| {
        host == "localhost"
            || host
                .parse::<std::net::IpAddr>()
                .is_ok_and(|ip| ip.is_loopback())
    });
    anyhow::ensure!(
        (url.scheme() == "https" || (url.scheme() == "http" && loopback))
            && url.host_str().is_some()
            && url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none(),
        "{name} must be an HTTPS URL (or loopback HTTP for tests)"
    );
    Ok(raw.trim().trim_end_matches('/').to_owned())
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct PingStatus {
    pub enabled: bool,
    #[serde(default)]
    pub cap: Option<u64>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct VirtualUser {
    pub id: String,
    pub external_id: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub subscription: Option<Subscription>,
    #[serde(default)]
    pub created_at: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Subscription {
    #[serde(default)]
    pub user_id: Option<String>,
    pub plan: String,
    pub status: String,
    #[serde(default)]
    pub current_period_end: Option<String>,
    #[serde(default)]
    pub limits: Option<SubscriptionLimits>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct SubscriptionLimits {
    #[serde(default)]
    pub concurrency: Option<i32>,
}

/// Returned once by `POST /v1/provisioning/users/{id}/keys`.
/// Never implements `Debug` or `Serialize` to prevent accidental secret logging.
pub struct MintedKey {
    pub id: String,
    pub user_id: String,
    pub key: Zeroizing<String>,
    pub name: Option<String>,
    pub expires_at: Option<String>,
}

#[derive(Deserialize)]
struct MintedKeyWire {
    id: String,
    user_id: String,
    key: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    expires_at: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct KeySummary {
    pub id: String,
    #[serde(default)]
    pub user_id: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub expires_at: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct UsageReport {
    pub user_id: String,
    #[serde(default)]
    pub from: Option<String>,
    #[serde(default)]
    pub to: Option<String>,
    #[serde(default)]
    pub requests: u64,
    #[serde(default)]
    pub input_tokens: u64,
    #[serde(default)]
    pub output_tokens: u64,
    #[serde(default)]
    pub by_model: Vec<Value>,
    #[serde(default)]
    pub by_key: Vec<Value>,
}

#[derive(Debug)]
pub enum BoundlessError {
    /// 401: Missing or revoked provisioning key, or wrong environment.
    Unauthorized,
    /// 402 (`payment_failed`): Zuse's card was declined or needs auth.
    PaymentRequired,
    /// 403 (`virtual_users_disabled`): Provisioning API not enabled for this team.
    Disabled,
    /// 404: User or key not in team.
    NotFound,
    /// 409: `virtual_user_limit_reached`, `key_limit_reached`, `plan_required`,
    /// `plan_change_pending`, `idempotency_key_in_use`, or `external_id_conflict`.
    Conflict(Option<String>),
    /// 422: Unknown plan, `plan_not_allowed`, `idempotency_key_reused`, `invalid_cursor`, or bad param.
    Unprocessable(Option<String>),
    /// 429: Over 60 provisioning requests/min (or 1 user create/sec); retry after `Retry-After` seconds.
    RateLimited { retry_after_secs: Option<u64> },
    /// Network or 5xx error (e.g. `503 usage_unavailable`).
    Unavailable(String),
}

impl BoundlessError {
    /// Map to an external-safe `ApiError` without leaking Zuse's upstream billing state.
    pub fn into_api_error(self) -> ApiError {
        match self {
            Self::Unauthorized => {
                tracing::error!("Boundless provisioning key rejected (401)");
                ApiError::unavailable("boundless_provisioning_unavailable")
            }
            Self::Disabled => {
                tracing::error!("Boundless virtual_users_disabled for team (403)");
                ApiError::unavailable("boundless_provisioning_disabled")
            }
            Self::PaymentRequired => {
                tracing::error!("Boundless team billing payment_failed (402)");
                ApiError::unavailable("boundless_provider_unavailable")
            }
            Self::NotFound => ApiError::not_found("boundless_resource_not_found"),
            Self::Conflict(detail) => {
                if let Some(code) = &detail {
                    tracing::warn!(detail = %code, "Boundless provisioning conflict (409)");
                }
                match detail.as_deref() {
                    Some("virtual_user_limit_reached" | "plan_change_pending") => {
                        ApiError::unavailable("boundless_capacity_reached")
                    }
                    Some("idempotency_key_in_use") => {
                        ApiError::unavailable("boundless_provisioning_in_progress")
                    }
                    _ => ApiError::conflict("boundless_account_conflict"),
                }
            }
            Self::Unprocessable(detail) => {
                if let Some(code) = &detail {
                    tracing::warn!(detail = %code, "Boundless provisioning rejected (422)");
                }
                ApiError::bad_request("boundless_invalid_request")
            }
            Self::RateLimited { retry_after_secs } => {
                tracing::warn!(
                    ?retry_after_secs,
                    "Boundless provisioning rate limited (429)"
                );
                ApiError::new(StatusCode::TOO_MANY_REQUESTS, "boundless_rate_limited")
            }
            Self::Unavailable(reason) => {
                tracing::warn!(reason = %reason, "Boundless provisioning request failed");
                ApiError::unavailable("boundless_provisioning_unavailable")
            }
        }
    }

    pub fn code(&self) -> &'static str {
        match self {
            Self::Unauthorized => "boundless_unauthorized",
            Self::Disabled => "boundless_disabled",
            Self::PaymentRequired => "boundless_payment_required",
            Self::NotFound => "boundless_not_found",
            Self::Conflict(_) => "boundless_conflict",
            Self::Unprocessable(_) => "boundless_unprocessable",
            Self::RateLimited { .. } => "boundless_rate_limited",
            Self::Unavailable(_) => "boundless_unavailable",
        }
    }
}

fn extract_error_code(body: &str) -> Option<String> {
    let value: Value = serde_json::from_str(body).ok()?;
    value
        .pointer("/error/code")
        .or_else(|| value.get("code"))
        .or_else(|| value.get("error"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty() && s.len() <= 64)
        .map(str::to_owned)
}

/// Internal provisioning seam: `BoundlessClient` in production, in-memory fake in tests.
#[async_trait::async_trait]
pub trait ProvisioningBackend: Send + Sync {
    async fn ping(&self) -> Result<PingStatus, BoundlessError>;
    async fn create_or_get_user(
        &self,
        external_id: &str,
        name: Option<&str>,
        metadata: Option<&BTreeMap<String, String>>,
        idempotency_key: Option<&str>,
    ) -> Result<VirtualUser, BoundlessError>;
    async fn delete_user(
        &self,
        user_id: &str,
        idempotency_key: Option<&str>,
    ) -> Result<(), BoundlessError>;
    async fn set_subscription(
        &self,
        user_id: &str,
        plan: &str,
        cancel_at_period_end: bool,
        idempotency_key: Option<&str>,
    ) -> Result<Subscription, BoundlessError>;
    async fn cancel_subscription(
        &self,
        user_id: &str,
        idempotency_key: Option<&str>,
    ) -> Result<(), BoundlessError>;
    async fn mint_key(
        &self,
        user_id: &str,
        name: Option<&str>,
        expires_at: Option<&str>,
        models: Option<&[String]>,
        idempotency_key: Option<&str>,
    ) -> Result<MintedKey, BoundlessError>;
    async fn revoke_key(
        &self,
        user_id: &str,
        key_id: &str,
        idempotency_key: Option<&str>,
    ) -> Result<(), BoundlessError>;
    async fn get_usage(
        &self,
        user_id: &str,
        from: Option<&str>,
        to: Option<&str>,
        group_by: Option<&str>,
    ) -> Result<UsageReport, BoundlessError>;
    async fn get_team_usage(
        &self,
        from: Option<&str>,
        to: Option<&str>,
        group_by: Option<&str>,
        limit: Option<u32>,
        cursor: Option<&str>,
    ) -> Result<Value, BoundlessError>;
}

#[async_trait::async_trait]
impl ProvisioningBackend for BoundlessClient {
    async fn ping(&self) -> Result<PingStatus, BoundlessError> {
        BoundlessClient::ping(self).await
    }
    async fn create_or_get_user(
        &self,
        external_id: &str,
        name: Option<&str>,
        metadata: Option<&BTreeMap<String, String>>,
        idempotency_key: Option<&str>,
    ) -> Result<VirtualUser, BoundlessError> {
        BoundlessClient::create_or_get_user(self, external_id, name, metadata, idempotency_key)
            .await
    }
    async fn delete_user(
        &self,
        user_id: &str,
        idempotency_key: Option<&str>,
    ) -> Result<(), BoundlessError> {
        BoundlessClient::delete_user(self, user_id, idempotency_key).await
    }
    async fn set_subscription(
        &self,
        user_id: &str,
        plan: &str,
        cancel_at_period_end: bool,
        idempotency_key: Option<&str>,
    ) -> Result<Subscription, BoundlessError> {
        BoundlessClient::set_subscription(
            self,
            user_id,
            plan,
            cancel_at_period_end,
            idempotency_key,
        )
        .await
    }
    async fn cancel_subscription(
        &self,
        user_id: &str,
        idempotency_key: Option<&str>,
    ) -> Result<(), BoundlessError> {
        BoundlessClient::cancel_subscription(self, user_id, idempotency_key).await
    }
    async fn mint_key(
        &self,
        user_id: &str,
        name: Option<&str>,
        expires_at: Option<&str>,
        models: Option<&[String]>,
        idempotency_key: Option<&str>,
    ) -> Result<MintedKey, BoundlessError> {
        BoundlessClient::mint_key(self, user_id, name, expires_at, models, idempotency_key).await
    }
    async fn revoke_key(
        &self,
        user_id: &str,
        key_id: &str,
        idempotency_key: Option<&str>,
    ) -> Result<(), BoundlessError> {
        BoundlessClient::revoke_key(self, user_id, key_id, idempotency_key).await
    }
    async fn get_usage(
        &self,
        user_id: &str,
        from: Option<&str>,
        to: Option<&str>,
        group_by: Option<&str>,
    ) -> Result<UsageReport, BoundlessError> {
        BoundlessClient::get_usage(self, user_id, from, to, group_by).await
    }
    async fn get_team_usage(
        &self,
        from: Option<&str>,
        to: Option<&str>,
        group_by: Option<&str>,
        limit: Option<u32>,
        cursor: Option<&str>,
    ) -> Result<Value, BoundlessError> {
        BoundlessClient::get_team_usage(self, from, to, group_by, limit, cursor).await
    }
}

/// Team key mode: no provisioning key, so nothing is provisioned upstream.
pub(crate) struct NoProvisioning;

#[async_trait::async_trait]
impl ProvisioningBackend for NoProvisioning {
    async fn ping(&self) -> Result<PingStatus, BoundlessError> {
        Err(BoundlessError::Disabled)
    }
    async fn create_or_get_user(
        &self,
        _: &str,
        _: Option<&str>,
        _: Option<&BTreeMap<String, String>>,
        _: Option<&str>,
    ) -> Result<VirtualUser, BoundlessError> {
        Err(BoundlessError::Disabled)
    }
    async fn delete_user(&self, _: &str, _: Option<&str>) -> Result<(), BoundlessError> {
        Err(BoundlessError::Disabled)
    }
    async fn set_subscription(
        &self,
        _: &str,
        _: &str,
        _: bool,
        _: Option<&str>,
    ) -> Result<Subscription, BoundlessError> {
        Err(BoundlessError::Disabled)
    }
    async fn cancel_subscription(&self, _: &str, _: Option<&str>) -> Result<(), BoundlessError> {
        Err(BoundlessError::Disabled)
    }
    async fn mint_key(
        &self,
        _: &str,
        _: Option<&str>,
        _: Option<&str>,
        _: Option<&[String]>,
        _: Option<&str>,
    ) -> Result<MintedKey, BoundlessError> {
        Err(BoundlessError::Disabled)
    }
    async fn revoke_key(&self, _: &str, _: &str, _: Option<&str>) -> Result<(), BoundlessError> {
        Err(BoundlessError::Disabled)
    }
    async fn get_usage(
        &self,
        _: &str,
        _: Option<&str>,
        _: Option<&str>,
        _: Option<&str>,
    ) -> Result<UsageReport, BoundlessError> {
        Err(BoundlessError::Disabled)
    }
    async fn get_team_usage(
        &self,
        _: Option<&str>,
        _: Option<&str>,
        _: Option<&str>,
        _: Option<u32>,
        _: Option<&str>,
    ) -> Result<Value, BoundlessError> {
        Err(BoundlessError::Disabled)
    }
}

pub(crate) async fn schema_present(
    connection: &mut sqlx::PgConnection,
    table: &str,
) -> Result<bool, ApiError> {
    let query = match table {
        "zuse_boundless_accounts" => "SELECT to_regclass('zuse_boundless_accounts') IS NOT NULL",
        "zuse_boundless_sync_jobs" => "SELECT to_regclass('zuse_boundless_sync_jobs') IS NOT NULL",
        _ => return Ok(false),
    };
    Ok(crate::db::schema::present_in(connection, query).await?)
}

/// Delete `account` on Boundless when configured, or fail closed if an active
/// Boundless row exists in Postgres while Boundless is not configured.
pub(crate) async fn delete_or_guard(
    boundless: Option<&BoundlessControl>,
    pool: &sqlx::PgPool,
    account: &str,
) -> Result<(), ApiError> {
    if let Some(boundless) = boundless {
        return boundless.delete_account(account).await;
    }
    let mut conn = pool.acquire().await?;
    if !schema_present(&mut conn, "zuse_boundless_accounts").await? {
        return Ok(());
    }
    let active: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM zuse_boundless_accounts WHERE account_id = $1 AND status <> 'deleted')",
    )
    .bind(account)
    .fetch_one(&mut *conn)
    .await?;
    if active {
        return Err(ApiError::unavailable("boundless_provider_unavailable"));
    }
    Ok(())
}

#[derive(Clone)]
pub struct BoundlessClient {
    base_url: String,
    provisioning_key: Zeroizing<String>,
    http: reqwest::Client,
}

impl BoundlessClient {
    pub fn new(base_url: String, provisioning_key: String) -> anyhow::Result<Self> {
        let base_url = validate_origin_url(&base_url, API_URL_ENV)?;
        anyhow::ensure!(
            !provisioning_key.trim().is_empty(),
            "{PROVISIONING_KEY_ENV} must not be empty"
        );
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(30))
            .build()?;
        Ok(Self {
            base_url,
            provisioning_key: Zeroizing::new(provisioning_key.trim().to_owned()),
            http,
        })
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    fn url(&self, path: &str) -> String {
        format!("{}{}", self.base_url, path)
    }

    async fn check_response(
        response: reqwest::Response,
    ) -> Result<reqwest::Response, BoundlessError> {
        let status = response.status();
        if status.is_success() {
            return Ok(response);
        }
        let retry_after = response
            .headers()
            .get("retry-after")
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.trim().parse::<u64>().ok());
        let body = response.text().await.unwrap_or_default();
        let detail = extract_error_code(&body);
        Err(match status.as_u16() {
            401 => BoundlessError::Unauthorized,
            402 => BoundlessError::PaymentRequired,
            403 => BoundlessError::Disabled,
            404 => BoundlessError::NotFound,
            409 => BoundlessError::Conflict(detail),
            422 | 400 => BoundlessError::Unprocessable(detail),
            429 => BoundlessError::RateLimited {
                retry_after_secs: retry_after,
            },
            code => BoundlessError::Unavailable(detail.unwrap_or_else(|| format!("http_{code}"))),
        })
    }

    /// `GET /v1/provisioning/ping` — check key validity, enabled flag, and virtual-user cap.
    pub async fn ping(&self) -> Result<PingStatus, BoundlessError> {
        let response = self
            .http
            .get(self.url("/v1/provisioning/ping"))
            .bearer_auth(self.provisioning_key.as_str())
            .send()
            .await
            .map_err(|_| BoundlessError::Unavailable("network_error".into()))?;
        let response = Self::check_response(response).await?;
        response
            .json::<PingStatus>()
            .await
            .map_err(|_| BoundlessError::Unavailable("invalid_json".into()))
    }

    /// `POST /v1/provisioning/users` — idempotent on `external_id` and `Idempotency-Key`.
    pub async fn create_or_get_user(
        &self,
        external_id: &str,
        name: Option<&str>,
        metadata: Option<&BTreeMap<String, String>>,
        idempotency_key: Option<&str>,
    ) -> Result<VirtualUser, BoundlessError> {
        let mut body = serde_json::Map::new();
        body.insert("external_id".into(), json!(external_id));
        if let Some(name) = name {
            body.insert("name".into(), json!(name));
        }
        if let Some(metadata) = metadata {
            body.insert("metadata".into(), json!(metadata));
        }
        let mut req = self
            .http
            .post(self.url("/v1/provisioning/users"))
            .bearer_auth(self.provisioning_key.as_str())
            .json(&body);
        if let Some(key) = idempotency_key {
            req = req.header("idempotency-key", key);
        }
        let response = req
            .send()
            .await
            .map_err(|_| BoundlessError::Unavailable("network_error".into()))?;
        let response = Self::check_response(response).await?;
        response
            .json::<VirtualUser>()
            .await
            .map_err(|_| BoundlessError::Unavailable("invalid_json".into()))
    }

    /// `GET /v1/provisioning/users` — list virtual users, optionally filtered by `external_id`.
    pub async fn list_users(
        &self,
        external_id: Option<&str>,
    ) -> Result<Vec<VirtualUser>, BoundlessError> {
        let mut req = self
            .http
            .get(self.url("/v1/provisioning/users"))
            .bearer_auth(self.provisioning_key.as_str());
        if let Some(ext) = external_id {
            req = req.query(&[("external_id", ext)]);
        }
        let response = req
            .send()
            .await
            .map_err(|_| BoundlessError::Unavailable("network_error".into()))?;
        let response = Self::check_response(response).await?;
        let value = response
            .json::<Value>()
            .await
            .map_err(|_| BoundlessError::Unavailable("invalid_json".into()))?;
        let list = if value.is_array() {
            value
        } else if let Some(data) = value.get("data").filter(|v| v.is_array()) {
            data.clone()
        } else if let Some(users) = value.get("users").filter(|v| v.is_array()) {
            users.clone()
        } else {
            return Err(BoundlessError::Unavailable("invalid_json".into()));
        };
        serde_json::from_value(list).map_err(|_| BoundlessError::Unavailable("invalid_json".into()))
    }

    /// `GET /v1/provisioning/users/{id}`
    pub async fn get_user(&self, user_id: &str) -> Result<VirtualUser, BoundlessError> {
        let response = self
            .http
            .get(self.url(&format!("/v1/provisioning/users/{user_id}")))
            .bearer_auth(self.provisioning_key.as_str())
            .send()
            .await
            .map_err(|_| BoundlessError::Unavailable("network_error".into()))?;
        let response = Self::check_response(response).await?;
        response
            .json::<VirtualUser>()
            .await
            .map_err(|_| BoundlessError::Unavailable("invalid_json".into()))
    }

    /// `DELETE /v1/provisioning/users/{id}` — cancels plan at period end and revokes every key.
    /// Treats 404 as already deleted for idempotency.
    pub async fn delete_user(
        &self,
        user_id: &str,
        idempotency_key: Option<&str>,
    ) -> Result<(), BoundlessError> {
        let mut req = self
            .http
            .delete(self.url(&format!("/v1/provisioning/users/{user_id}")))
            .bearer_auth(self.provisioning_key.as_str());
        if let Some(key) = idempotency_key {
            req = req.header("idempotency-key", key);
        }
        let response = req
            .send()
            .await
            .map_err(|_| BoundlessError::Unavailable("network_error".into()))?;
        if response.status() == StatusCode::NOT_FOUND {
            return Ok(());
        }
        Self::check_response(response).await.map(drop)
    }

    /// `PUT /v1/provisioning/users/{id}/subscription`
    pub async fn set_subscription(
        &self,
        user_id: &str,
        plan: &str,
        cancel_at_period_end: bool,
        idempotency_key: Option<&str>,
    ) -> Result<Subscription, BoundlessError> {
        let mut req = self
            .http
            .put(self.url(&format!("/v1/provisioning/users/{user_id}/subscription")))
            .bearer_auth(self.provisioning_key.as_str())
            .json(&json!({
                "plan": plan,
                "cancel_at_period_end": cancel_at_period_end,
            }));
        if let Some(key) = idempotency_key {
            req = req.header("idempotency-key", key);
        }
        let response = req
            .send()
            .await
            .map_err(|_| BoundlessError::Unavailable("network_error".into()))?;
        let response = Self::check_response(response).await?;
        response
            .json::<Subscription>()
            .await
            .map_err(|_| BoundlessError::Unavailable("invalid_json".into()))
    }

    /// `DELETE /v1/provisioning/users/{id}/subscription` — cancels at period end.
    pub async fn cancel_subscription(
        &self,
        user_id: &str,
        idempotency_key: Option<&str>,
    ) -> Result<(), BoundlessError> {
        let mut req = self
            .http
            .delete(self.url(&format!("/v1/provisioning/users/{user_id}/subscription")))
            .bearer_auth(self.provisioning_key.as_str());
        if let Some(key) = idempotency_key {
            req = req.header("idempotency-key", key);
        }
        let response = req
            .send()
            .await
            .map_err(|_| BoundlessError::Unavailable("network_error".into()))?;
        if response.status() == StatusCode::NOT_FOUND {
            return Ok(());
        }
        Self::check_response(response).await.map(drop)
    }

    /// `POST /v1/provisioning/users/{id}/keys` — secret is returned once (up to 10 keys/user).
    pub async fn mint_key(
        &self,
        user_id: &str,
        name: Option<&str>,
        expires_at: Option<&str>,
        models: Option<&[String]>,
        idempotency_key: Option<&str>,
    ) -> Result<MintedKey, BoundlessError> {
        let mut body = serde_json::Map::new();
        if let Some(name) = name {
            body.insert("name".into(), json!(name));
        }
        if let Some(expires_at) = expires_at {
            body.insert("expires_at".into(), json!(expires_at));
        }
        if let Some(models) = models {
            body.insert("models".into(), json!(models));
        }
        let mut req = self
            .http
            .post(self.url(&format!("/v1/provisioning/users/{user_id}/keys")))
            .bearer_auth(self.provisioning_key.as_str())
            .json(&body);
        if let Some(key) = idempotency_key {
            req = req.header("idempotency-key", key);
        }
        let response = req
            .send()
            .await
            .map_err(|_| BoundlessError::Unavailable("network_error".into()))?;
        let response = Self::check_response(response).await?;
        let wire = response
            .json::<MintedKeyWire>()
            .await
            .map_err(|_| BoundlessError::Unavailable("invalid_json".into()))?;
        Ok(MintedKey {
            id: wire.id,
            user_id: wire.user_id,
            key: Zeroizing::new(wire.key),
            name: wire.name,
            expires_at: wire.expires_at,
        })
    }

    /// `GET /v1/provisioning/users/{id}/keys`
    pub async fn list_keys(&self, user_id: &str) -> Result<Vec<KeySummary>, BoundlessError> {
        let response = self
            .http
            .get(self.url(&format!("/v1/provisioning/users/{user_id}/keys")))
            .bearer_auth(self.provisioning_key.as_str())
            .send()
            .await
            .map_err(|_| BoundlessError::Unavailable("network_error".into()))?;
        let response = Self::check_response(response).await?;
        let value = response
            .json::<Value>()
            .await
            .map_err(|_| BoundlessError::Unavailable("invalid_json".into()))?;
        let list = if value.is_array() {
            value
        } else if let Some(data) = value.get("data").filter(|v| v.is_array()) {
            data.clone()
        } else if let Some(keys) = value.get("keys").filter(|v| v.is_array()) {
            keys.clone()
        } else {
            return Err(BoundlessError::Unavailable("invalid_json".into()));
        };
        serde_json::from_value(list).map_err(|_| BoundlessError::Unavailable("invalid_json".into()))
    }

    /// `DELETE /v1/provisioning/users/{id}/keys/{key_id}` — revokes immediately.
    pub async fn revoke_key(
        &self,
        user_id: &str,
        key_id: &str,
        idempotency_key: Option<&str>,
    ) -> Result<(), BoundlessError> {
        let mut req = self
            .http
            .delete(self.url(&format!("/v1/provisioning/users/{user_id}/keys/{key_id}")))
            .bearer_auth(self.provisioning_key.as_str());
        if let Some(key) = idempotency_key {
            req = req.header("idempotency-key", key);
        }
        let response = req
            .send()
            .await
            .map_err(|_| BoundlessError::Unavailable("network_error".into()))?;
        if response.status() == StatusCode::NOT_FOUND {
            return Ok(());
        }
        Self::check_response(response).await.map(drop)
    }

    /// `GET /v1/provisioning/users/{id}/usage` — `group_by` is `"model"` (default) or `"key"`.
    pub async fn get_usage(
        &self,
        user_id: &str,
        from: Option<&str>,
        to: Option<&str>,
        group_by: Option<&str>,
    ) -> Result<UsageReport, BoundlessError> {
        let mut req = self
            .http
            .get(self.url(&format!("/v1/provisioning/users/{user_id}/usage")))
            .bearer_auth(self.provisioning_key.as_str());
        let mut params = Vec::new();
        if let Some(from) = from {
            params.push(("from", from));
        }
        if let Some(to) = to {
            params.push(("to", to));
        }
        if let Some(group_by) = group_by {
            params.push(("group_by", group_by));
        }
        if !params.is_empty() {
            req = req.query(&params);
        }
        let response = req
            .send()
            .await
            .map_err(|_| BoundlessError::Unavailable("network_error".into()))?;
        let response = Self::check_response(response).await?;
        response
            .json::<UsageReport>()
            .await
            .map_err(|_| BoundlessError::Unavailable("invalid_json".into()))
    }

    /// `GET /v1/provisioning/usage` — paginated team-wide usage across all virtual users.
    pub async fn get_team_usage(
        &self,
        from: Option<&str>,
        to: Option<&str>,
        group_by: Option<&str>,
        limit: Option<u32>,
        cursor: Option<&str>,
    ) -> Result<Value, BoundlessError> {
        let mut req = self
            .http
            .get(self.url("/v1/provisioning/usage"))
            .bearer_auth(self.provisioning_key.as_str());
        let mut params: Vec<(&str, String)> = Vec::new();
        if let Some(from) = from {
            params.push(("from", from.to_owned()));
        }
        if let Some(to) = to {
            params.push(("to", to.to_owned()));
        }
        if let Some(group_by) = group_by {
            params.push(("group_by", group_by.to_owned()));
        }
        if let Some(limit) = limit {
            params.push(("limit", limit.to_string()));
        }
        if let Some(cursor) = cursor {
            params.push(("cursor", cursor.to_owned()));
        }
        if !params.is_empty() {
            req = req.query(&params);
        }
        let response = req
            .send()
            .await
            .map_err(|_| BoundlessError::Unavailable("network_error".into()))?;
        let response = Self::check_response(response).await?;
        response
            .json::<Value>()
            .await
            .map_err(|_| BoundlessError::Unavailable("invalid_json".into()))
    }
}
