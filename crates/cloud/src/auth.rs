use crate::{config::Config, error::ApiError};
use async_trait::async_trait;
use futures::StreamExt;
use jsonwebtoken::{Algorithm, DecodingKey, Validation, decode, decode_header, jwk::JwkSet};
use serde::Deserialize;
use std::{
    collections::HashMap,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::sync::Mutex;

#[derive(Clone, Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Principal {
    pub account_id: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Membership {
    pub id: String,
    pub user_id: String,
    pub organization_id: String,
    pub status: String,
    pub role: MembershipRole,
}
#[derive(Clone, Debug, Deserialize)]
pub struct MembershipRole {
    pub slug: String,
}

#[async_trait]
pub trait Identity: Send + Sync {
    async fn verify(&self, token: &str) -> Result<Principal, ApiError>;
    /// The session of an already verified `token`, when it was started by
    /// single sign-on, and when that was. It does not say through which workspace: that comes
    /// from the sign-in itself ([`crate::sso::signed_in_through`]).
    async fn sso_session(
        &self,
        _account: &str,
        _token: &str,
    ) -> Result<Option<(String, i64)>, ApiError> {
        Ok(None)
    }
    async fn membership(&self, account: &str, organization: &str) -> Result<Membership, ApiError>;
    async fn organization_members(&self, _organization: &str) -> Result<Vec<Membership>, ApiError> {
        Err(ApiError::unavailable("organization_members_unavailable"))
    }
    /// Every organization membership of one account, any status.
    async fn account_memberships(&self, _account: &str) -> Result<Vec<Membership>, ApiError> {
        Err(ApiError::unavailable("organization_members_unavailable"))
    }
    async fn organization_name(&self, organization: &str) -> Result<String, ApiError> {
        Ok(organization.to_owned())
    }
    /// Human-readable account (name and email) for confirmation pages.
    async fn account_label(&self, _account: &str) -> Result<Option<String>, ApiError> {
        Ok(None)
    }
    /// Refuses the account's tokens from now on: it asked to be deleted.
    fn refuse(&self, _account: &str) {}
    /// Deletes the person's sign-in. Deleting one that is gone succeeds.
    async fn delete_account(&self, _account: &str) -> Result<(), ApiError> {
        Err(ApiError::unavailable("workos_auth_not_configured"))
    }
}

struct KeyCache {
    keys: HashMap<String, DecodingKey>,
    fetched: Instant,
}
/// Key sets older than this are refreshed before signing keys are trusted.
const KEY_TTL: Duration = Duration::from_secs(300);
/// An unknown `kid` triggers at most one refresh attempt per floor interval.
const UNKNOWN_KID_REFETCH_FLOOR: Duration = Duration::from_secs(30);

fn parse_jwks(set: JwkSet) -> HashMap<String, DecodingKey> {
    let mut keys = HashMap::with_capacity(set.keys.len());
    for jwk in &set.keys {
        if let Some(kid) = &jwk.common.key_id
            && let Ok(key) = DecodingKey::from_jwk(jwk)
        {
            keys.insert(kid.clone(), key);
        }
    }
    keys
}

pub struct WorkosIdentity {
    http: reqwest::Client,
    directory_origin: reqwest::Url,
    issuer: String,
    client_id: String,
    jwks_url: reqwest::Url,
    api_key: Option<String>,
    /// Read on every request; never held across an await.
    keys: std::sync::RwLock<Option<KeyCache>>,
    /// Single-flight refresh. Holds the time of the last attempt (success or not).
    refresh: Mutex<Option<Instant>>,
    /// Accounts being deleted; read on every request, never across an await.
    refused: std::sync::RwLock<std::collections::HashSet<String>>,
    /// When each session was started by single sign-on, by session id; `None`
    /// for the others.
    sso_sessions: std::sync::Mutex<HashMap<String, Option<i64>>>,
}

impl WorkosIdentity {
    pub fn new(config: &Config) -> anyhow::Result<Arc<Self>> {
        Ok(Arc::new(Self {
            http: reqwest::Client::builder()
                .timeout(Duration::from_secs(15))
                .redirect(reqwest::redirect::Policy::none())
                .build()?,
            directory_origin: {
                #[cfg(feature = "local-acceptance")]
                {
                    crate::local_acceptance::directory_origin()?
                }
                #[cfg(not(feature = "local-acceptance"))]
                {
                    reqwest::Url::parse("https://api.workos.com/").unwrap()
                }
            },
            issuer: config.workos_issuer.clone(),
            client_id: config.workos_client_id.clone(),
            jwks_url: config.workos_jwks_url.clone(),
            api_key: config.workos_api_key.clone(),
            keys: std::sync::RwLock::new(None),
            refresh: Mutex::new(None),
            refused: Default::default(),
            sso_sessions: Default::default(),
        }))
    }

    fn cached(&self, kid: &str) -> (Option<DecodingKey>, bool) {
        let cache = self.keys.read().unwrap_or_else(|e| e.into_inner());
        let Some(cache) = cache.as_ref() else {
            return (None, false);
        };
        let key = cache.keys.get(kid).cloned();
        (key, cache.fetched.elapsed() < KEY_TTL)
    }

    /// Requests whose `kid` is cached never wait on the network while another
    /// request refreshes. Unknown kids share one refresh, at most once per floor.
    async fn key(&self, kid: &str) -> Result<DecodingKey, ApiError> {
        let invalid = || ApiError::unauthorized("invalid_workos_token");
        let (cached, fresh) = self.cached(kid);
        if let (Some(key), true) = (&cached, fresh) {
            return Ok(key.clone());
        }
        let mut last_attempt = match self.refresh.try_lock() {
            Ok(guard) => guard,
            // Another request is already refreshing. A known (stale) key keeps
            // working meanwhile; an unknown kid waits for that single fetch.
            Err(_) => {
                if let Some(key) = cached {
                    return Ok(key);
                }
                let guard = self.refresh.lock().await;
                if let (Some(key), _) = self.cached(kid) {
                    return Ok(key);
                }
                guard
            }
        };
        // Re-check after winning the lock: a refresh may have just completed.
        let (cached, fresh) = self.cached(kid);
        if let (Some(key), true) = (&cached, fresh) {
            return Ok(key.clone());
        }
        let has_cache = self
            .keys
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .is_some();
        if cached.is_none()
            && has_cache
            && last_attempt.is_some_and(|at| at.elapsed() < UNKNOWN_KID_REFETCH_FLOOR)
        {
            return Err(invalid());
        }
        *last_attempt = Some(Instant::now());
        let keys = parse_jwks(self.fetch_keys().await?);
        let key = keys.get(kid).cloned().ok_or_else(invalid);
        *self.keys.write().unwrap_or_else(|e| e.into_inner()) = Some(KeyCache {
            keys,
            fetched: Instant::now(),
        });
        drop(last_attempt);
        key
    }

    async fn fetch_keys(&self) -> Result<JwkSet, ApiError> {
        let response = self
            .http
            .get(self.jwks_url.clone())
            .send()
            .await
            .map_err(|_| ApiError::unavailable("workos_keys_unavailable"))?;
        if !response.status().is_success() {
            return Err(ApiError::unavailable("workos_keys_unavailable"));
        }
        let bytes = bounded_body(response).await?;
        serde_json::from_slice(&bytes).map_err(|_| ApiError::unavailable("workos_keys_invalid"))
    }
}

#[derive(Deserialize)]
struct Claims {
    sub: String,
    iss: String,
    client_id: String,
}

/// The session an access token belongs to. Reads a token `verify` accepted.
fn session_id(token: &str) -> Option<String> {
    use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
    let payload = URL_SAFE_NO_PAD.decode(token.split('.').nth(1)?).ok()?;
    let claims: serde_json::Value = serde_json::from_slice(&payload).ok()?;
    claims["sid"]
        .as_str()
        .filter(|id| !id.is_empty() && id.len() <= 256)
        .map(str::to_owned)
}

/// WorkOS permits its base issuer, a trailing slash, and user-management issuers.
fn issuer_matches(issuer: &str, configured: &str) -> bool {
    let base = configured.trim_end_matches('/');
    issuer == base
        || issuer == format!("{base}/")
        || issuer.starts_with(&format!("{base}/user_management/"))
}

#[async_trait]
impl Identity for WorkosIdentity {
    async fn verify(&self, token: &str) -> Result<Principal, ApiError> {
        if token.len() > 16384 {
            return Err(ApiError::unauthorized("invalid_workos_token"));
        }
        let invalid = || ApiError::unauthorized("invalid_workos_token");
        let header = decode_header(token).map_err(|_| invalid())?;
        if header.alg != Algorithm::RS256 {
            return Err(invalid());
        }
        let kid = header
            .kid
            .filter(|s| !s.is_empty() && s.len() <= 256)
            .ok_or_else(invalid)?;
        let key = self.key(&kid).await?;
        let mut validation = Validation::new(Algorithm::RS256);
        validation.set_required_spec_claims(&["exp", "iss", "sub"]);
        // WorkOS binds these access tokens with client_id rather than aud.
        validation.validate_aud = false;
        validation.validate_nbf = true;
        validation.leeway = 0;
        let claims = decode::<Claims>(token, &key, &validation)
            .map_err(|_| invalid())?
            .claims;
        if !issuer_matches(&claims.iss, &self.issuer)
            || claims.client_id != self.client_id
            || claims.sub.is_empty()
            || claims.sub.len() > 128
            || claims.sub.starts_with("organization:")
        {
            return Err(invalid());
        }
        if self
            .refused
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .contains(&claims.sub)
        {
            return Err(ApiError::unauthorized(crate::account_deletion::DELETED));
        }
        Ok(Principal {
            account_id: claims.sub,
        })
    }

    async fn sso_session(
        &self,
        account: &str,
        token: &str,
    ) -> Result<Option<(String, i64)>, ApiError> {
        let Some(id) = session_id(token) else {
            return Ok(None);
        };
        let known = self
            .sso_sessions
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&id)
            .copied();
        let sso = match known {
            Some(sso) => sso,
            None => {
                let Some(session) = self.session(account, &id).await? else {
                    return Ok(None);
                };
                // The session's organization is left alone: switching
                // workspaces may change it.
                let sso = (session["auth_method"] == "sso").then(|| {
                    crate::routes::workspace_security::event_time(&session)
                        .unwrap_or_else(|| chrono::Utc::now().timestamp_millis())
                });
                let mut known = self.sso_sessions.lock().unwrap_or_else(|e| e.into_inner());
                if known.len() > 10_000 {
                    known.clear();
                }
                known.insert(id.clone(), sso);
                sso
            }
        };
        Ok(sso.map(|began| (id, began)))
    }

    fn refuse(&self, account: &str) {
        self.refused
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .insert(account.to_owned());
    }

    async fn delete_account(&self, account: &str) -> Result<(), ApiError> {
        let key = self
            .api_key
            .as_ref()
            .ok_or_else(|| ApiError::unavailable("workos_auth_not_configured"))?;
        let mut url = self
            .directory_origin
            .join("user_management/users/")
            .map_err(|_| ApiError::unavailable("workos_auth_unavailable"))?;
        url.path_segments_mut()
            .map_err(|_| ApiError::unavailable("workos_auth_unavailable"))?
            .pop_if_empty()
            .push(account);
        let status = self
            .http
            .delete(url)
            .bearer_auth(key)
            .send()
            .await
            .map_err(|_| ApiError::unavailable("workos_auth_unavailable"))?
            .status();
        if status.is_success() || status == reqwest::StatusCode::NOT_FOUND {
            return Ok(());
        }
        Err(ApiError::unavailable("workos_auth_unavailable"))
    }

    async fn organization_name(&self, organization: &str) -> Result<String, ApiError> {
        let key = self
            .api_key
            .as_ref()
            .ok_or_else(|| ApiError::unavailable("workos_auth_not_configured"))?;
        let mut url = self
            .directory_origin
            .join("organizations/")
            .map_err(|_| ApiError::unavailable("workos_auth_unavailable"))?;
        url.path_segments_mut()
            .map_err(|_| ApiError::unavailable("workos_auth_unavailable"))?
            .pop_if_empty()
            .push(organization);
        let response = self
            .http
            .get(url)
            .bearer_auth(key)
            .send()
            .await
            .map_err(|_| ApiError::unavailable("workos_auth_unavailable"))?;
        if !response.status().is_success() {
            return Err(ApiError::unavailable("workos_auth_unavailable"));
        }
        let value: serde_json::Value = serde_json::from_slice(&bounded_body(response).await?)
            .map_err(|_| ApiError::unavailable("workos_auth_invalid_response"))?;
        if value["id"] != organization {
            return Err(ApiError::unavailable("workos_auth_invalid_response"));
        }
        value["name"]
            .as_str()
            .filter(|v| !v.trim().is_empty())
            .map(str::to_owned)
            .ok_or_else(|| ApiError::unavailable("workos_auth_invalid_response"))
    }
    async fn account_label(&self, account: &str) -> Result<Option<String>, ApiError> {
        let Some(key) = self.api_key.as_ref() else {
            return Ok(None);
        };
        let mut url = self
            .directory_origin
            .join("user_management/users/")
            .map_err(|_| ApiError::unavailable("workos_auth_unavailable"))?;
        url.path_segments_mut()
            .map_err(|_| ApiError::unavailable("workos_auth_unavailable"))?
            .pop_if_empty()
            .push(account);
        let response = self
            .http
            .get(url)
            .bearer_auth(key)
            .send()
            .await
            .map_err(|_| ApiError::unavailable("workos_auth_unavailable"))?;
        if !response.status().is_success() {
            return Err(ApiError::unavailable("workos_auth_unavailable"));
        }
        let value: serde_json::Value = serde_json::from_slice(&bounded_body(response).await?)
            .map_err(|_| ApiError::unavailable("workos_auth_invalid_response"))?;
        if value["id"] != account {
            return Err(ApiError::unavailable("workos_auth_invalid_response"));
        }
        Ok(account_label(&value))
    }
    async fn organization_members(&self, organization: &str) -> Result<Vec<Membership>, ApiError> {
        self.memberships("organization_id", organization, |m| {
            m.organization_id == organization
        })
        .await
    }
    async fn account_memberships(&self, account: &str) -> Result<Vec<Membership>, ApiError> {
        self.memberships("user_id", account, |m| m.user_id == account)
            .await
    }
    async fn membership(&self, account: &str, organization: &str) -> Result<Membership, ApiError> {
        let key = self
            .api_key
            .as_ref()
            .ok_or_else(|| ApiError::unavailable("workos_auth_not_configured"))?;
        let response = self
            .http
            .get(
                self.directory_origin
                    .join("user_management/organization_memberships")
                    .map_err(|_| ApiError::unavailable("workos_auth_unavailable"))?,
            )
            .query(&[
                ("user_id", account),
                ("organization_id", organization),
                ("limit", "100"),
            ])
            .bearer_auth(key)
            .send()
            .await
            .map_err(|_| ApiError::unavailable("workos_auth_unavailable"))?;
        if !response.status().is_success() {
            return Err(ApiError::unavailable("workos_auth_unavailable"));
        }
        #[derive(Deserialize)]
        struct Members {
            data: Vec<Membership>,
        }
        let body: Members = serde_json::from_slice(&bounded_body(response).await?)
            .map_err(|_| ApiError::unavailable("workos_auth_invalid_response"))?;
        body.data
            .into_iter()
            .find(|m| {
                m.user_id == account && m.organization_id == organization && m.status == "active"
            })
            .ok_or_else(|| ApiError::forbidden("organization_access_denied"))
    }
}

impl WorkosIdentity {
    /// Session lookups only, against a fake directory.
    #[cfg(test)]
    pub(crate) fn fixture(directory_origin: reqwest::Url) -> Self {
        Self {
            jwks_url: directory_origin.clone(),
            directory_origin,
            http: reqwest::Client::new(),
            issuer: "https://api.workos.com".into(),
            client_id: "client_fixture".into(),
            api_key: Some("fixture".into()),
            keys: std::sync::RwLock::new(None),
            refresh: Mutex::new(None),
            refused: Default::default(),
            sso_sessions: Default::default(),
        }
    }

    /// One session of `account`, newest first through its list.
    async fn session(
        &self,
        account: &str,
        id: &str,
    ) -> Result<Option<serde_json::Value>, ApiError> {
        let unavailable = || ApiError::unavailable("workos_auth_unavailable");
        let key = self
            .api_key
            .as_ref()
            .ok_or_else(|| ApiError::unavailable("workos_auth_not_configured"))?;
        let mut url = self
            .directory_origin
            .join("user_management/users/")
            .map_err(|_| unavailable())?;
        url.path_segments_mut()
            .map_err(|_| unavailable())?
            .pop_if_empty()
            .extend([account, "sessions"]);
        let mut cursor: Option<String> = None;
        for _ in 0..10 {
            let mut request = self
                .http
                .get(url.clone())
                .query(&[("limit", "100")])
                .bearer_auth(key);
            if let Some(cursor) = &cursor {
                request = request.query(&[("after", cursor)]);
            }
            let response = request.send().await.map_err(|_| unavailable())?;
            if !response.status().is_success() {
                return Err(unavailable());
            }
            let body: serde_json::Value = serde_json::from_slice(&bounded_body(response).await?)
                .map_err(|_| ApiError::unavailable("workos_auth_invalid_response"))?;
            let rows = body["data"]
                .as_array()
                .ok_or_else(|| ApiError::unavailable("workos_auth_invalid_response"))?;
            if let Some(row) = rows
                .iter()
                .find(|row| row["id"] == id && row["user_id"] == account)
            {
                return Ok(Some(row.clone()));
            }
            match body["list_metadata"]["after"]
                .as_str()
                .filter(|next| !next.is_empty() && next.len() <= 256)
            {
                Some(next) => cursor = Some(next.to_owned()),
                None => return Ok(None),
            }
        }
        Ok(None)
    }

    /// Every membership matching one filter, all pages. A row that does not
    /// match the filter makes the whole answer invalid.
    async fn memberships(
        &self,
        filter: &str,
        value: &str,
        matches: impl Fn(&Membership) -> bool,
    ) -> Result<Vec<Membership>, ApiError> {
        let key = self
            .api_key
            .as_ref()
            .ok_or_else(|| ApiError::unavailable("workos_auth_not_configured"))?;
        let url = self
            .directory_origin
            .join("user_management/organization_memberships")
            .map_err(|_| ApiError::unavailable("workos_auth_unavailable"))?;
        let mut result = Vec::new();
        let mut cursor: Option<String> = None;
        for _ in 0..10 {
            let mut request = self
                .http
                .get(url.clone())
                .query(&[(filter, value), ("limit", "100")])
                .bearer_auth(key);
            if let Some(cursor) = &cursor {
                request = request.query(&[("after", cursor)]);
            }
            let response = request
                .send()
                .await
                .map_err(|_| ApiError::unavailable("workos_auth_unavailable"))?;
            if !response.status().is_success() {
                return Err(ApiError::unavailable("workos_auth_unavailable"));
            }
            let body: serde_json::Value = serde_json::from_slice(&bounded_body(response).await?)
                .map_err(|_| ApiError::unavailable("workos_auth_invalid_response"))?;
            let rows: Vec<Membership> = serde_json::from_value(body["data"].clone())
                .map_err(|_| ApiError::unavailable("workos_auth_invalid_response"))?;
            if rows.len() > 100 || !rows.iter().all(&matches) {
                return Err(ApiError::unavailable("workos_auth_invalid_response"));
            }
            result.extend(rows);
            match body["list_metadata"]["after"]
                .as_str()
                .filter(|s| !s.is_empty())
            {
                None => return Ok(result),
                Some(next) if next.len() <= 256 => cursor = Some(next.into()),
                _ => return Err(ApiError::unavailable("workos_auth_invalid_response")),
            }
        }
        Err(ApiError::unavailable("organization_members_limit"))
    }
}

/// "First Last <email>", or whichever part exists.
fn account_label(user: &serde_json::Value) -> Option<String> {
    let text = |key: &str| {
        user[key]
            .as_str()
            .map(str::trim)
            .filter(|v| !v.is_empty() && v.len() <= 256 && !v.chars().any(char::is_control))
    };
    let name = [text("first_name"), text("last_name")]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" ");
    match (name.is_empty(), text("email")) {
        (false, Some(email)) => Some(format!("{name} <{email}>")),
        (true, Some(email)) => Some(email.to_owned()),
        (false, None) => Some(name),
        (true, None) => None,
    }
}

pub(crate) async fn bounded_body(response: reqwest::Response) -> Result<Vec<u8>, ApiError> {
    let mut body = Vec::new();
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|_| ApiError::unavailable("workos_auth_unavailable"))?;
        if body.len() + chunk.len() > 256 * 1024 {
            return Err(ApiError::unavailable("workos_auth_invalid_response"));
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};

    #[tokio::test]
    async fn a_session_says_whether_single_sign_on_started_it() {
        let asked = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counted = asked.clone();
        let app = axum::Router::new().route(
            "/user_management/users/ada/sessions",
            axum::routing::get(
                move |axum::extract::Query(q): axum::extract::Query<HashMap<String, String>>| {
                    counted.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    async move {
                        // Two pages; the session of interest is on the second.
                        axum::Json(if q.contains_key("after") {
                            serde_json::json!({"data":[
                                {"id":"s-sso","user_id":"ada","created_at":"1970-01-01T00:00:07.000Z","auth_method":"sso","organization_id":"team"},
                                {"id":"s-pass","user_id":"ada","auth_method":"password","organization_id":"team"}],
                                "list_metadata":{"after":null}})
                        } else {
                            serde_json::json!({"data":[{"id":"s-other","user_id":"ada","auth_method":"oauth"}],
                                "list_metadata":{"after":"s-other"}})
                        })
                    }
                },
            ),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}/", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let identity = WorkosIdentity::fixture(origin.parse().unwrap());
        let token = |sid: &str| {
            let claims = serde_json::json!({"sub":"ada","sid":sid}).to_string();
            format!("e30.{}.sig", URL_SAFE_NO_PAD.encode(claims))
        };
        let of = |sid: &str| {
            let token = token(sid);
            let identity = &identity;
            async move { identity.sso_session("ada", &token).await.unwrap() }
        };
        let started = Some(("s-sso".to_owned(), 7_000));
        assert_eq!(of("s-sso").await, started);
        assert_eq!(asked.load(std::sync::atomic::Ordering::Relaxed), 2);
        assert_eq!(of("s-sso").await, started, "remembered");
        assert_eq!(asked.load(std::sync::atomic::Ordering::Relaxed), 2);
        assert_eq!(of("s-pass").await, None);
        assert_eq!(of("unknown").await, None);
        assert_eq!(
            identity.sso_session("ada", "e30.e30.sig").await.unwrap(),
            None
        );
        server.abort();
    }
    use rsa::{pkcs1::EncodeRsaPrivateKey, traits::PublicKeyParts};

    #[tokio::test]
    async fn verifies_signed_workos_identity_and_rejects_wrong_client_issuer_and_expiry() {
        let private = rsa::RsaPrivateKey::new(&mut rand::thread_rng(), 2048).unwrap();
        let der = private.to_pkcs1_der().unwrap();
        let encoding = jsonwebtoken::EncodingKey::from_rsa_der(der.as_bytes());
        let public = private.to_public_key();
        let keys = serde_json::json!({"keys":[{"kty":"RSA","kid":"fixture-key","alg":"RS256","use":"sig",
            "n":URL_SAFE_NO_PAD.encode(public.n().to_bytes_be()),"e":URL_SAFE_NO_PAD.encode(public.e().to_bytes_be())}]});
        let requests = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counted = requests.clone();
        let app = axum::Router::new().route(
            "/jwks",
            axum::routing::get(move || {
                let keys = keys.clone();
                counted.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                async move { axum::Json(keys) }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        let identity = WorkosIdentity {
            directory_origin: reqwest::Url::parse("https://api.workos.com/").unwrap(),
            http: reqwest::Client::new(),
            issuer: "https://api.workos.com".into(),
            client_id: "client_fixture".into(),
            jwks_url: format!("http://{address}/jwks").parse().unwrap(),
            api_key: None,
            keys: std::sync::RwLock::new(None),
            refresh: Mutex::new(None),
            refused: Default::default(),
            sso_sessions: Default::default(),
        };
        let now = chrono::Utc::now().timestamp();
        let valid = serde_json::json!({"sub":"user_existing","iss":"https://api.workos.com/user_management/client_fixture",
            "client_id":"client_fixture","exp":now+3600});
        let mut header = jsonwebtoken::Header::new(Algorithm::RS256);
        header.kid = Some("fixture-key".into());
        let token = jsonwebtoken::encode(&header, &valid, &encoding).unwrap();
        assert_eq!(
            identity.verify(&token).await.unwrap().account_id,
            "user_existing"
        );
        for (claim, replacement) in [
            ("client_id", serde_json::json!("other-client")),
            ("iss", serde_json::json!("https://api.workos.com.evil.test")),
            ("exp", serde_json::json!(now - 3600)),
            ("sub", serde_json::json!("organization:other")),
        ] {
            let mut invalid = valid.clone();
            invalid[claim] = replacement;
            let token = jsonwebtoken::encode(&header, &invalid, &encoding).unwrap();
            assert_eq!(
                identity.verify(&token).await.unwrap_err().status,
                axum::http::StatusCode::UNAUTHORIZED
            );
        }
        let hs = jsonwebtoken::encode(
            &jsonwebtoken::Header::new(Algorithm::HS256),
            &valid,
            &jsonwebtoken::EncodingKey::from_secret(b"fixture-only"),
        )
        .unwrap();
        assert!(identity.verify(&hs).await.is_err());
        assert_eq!(requests.load(std::sync::atomic::Ordering::Relaxed), 1);
        server.abort();
    }

    #[test]
    fn issuer_is_bound_to_configured_workos_origin() {
        for issuer in [
            "https://api.workos.com",
            "https://api.workos.com/",
            "https://api.workos.com/user_management/client_x",
        ] {
            assert!(issuer_matches(issuer, "https://api.workos.com"));
        }
        for issuer in [
            "https://api.workos.com.evil.test",
            "https://api.workos.com/user_management",
            "https://evil.test",
        ] {
            assert!(!issuer_matches(issuer, "https://api.workos.com"));
        }
    }
}
