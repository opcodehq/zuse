//! One bounded JSON client for every host's REST API.
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use reqwest::Method;
use serde_json::Value;
use zeroize::Zeroizing;

use crate::source_control::ChangeRequestError;

const TIMEOUT: Duration = Duration::from_secs(20);
const LIMIT: usize = 8 * 1024 * 1024;
/// A host that limits requests without saying for how long.
const DEFAULT_PAUSE: Duration = Duration::from_secs(60);
const MAX_PAUSE: Duration = Duration::from_secs(60 * 60);

pub(super) fn client() -> reqwest::Client {
    // A credential must not follow a redirect to another origin.
    let redirects = reqwest::redirect::Policy::custom(|attempt| {
        let same = attempt
            .previous()
            .last()
            .is_some_and(|from| from.origin() == attempt.url().origin());
        if same && attempt.previous().len() < 5 {
            attempt.follow()
        } else {
            attempt.stop()
        }
    });
    reqwest::Client::builder()
        .user_agent("Zuse")
        .redirect(redirects)
        .connect_timeout(Duration::from_secs(10))
        .timeout(TIMEOUT)
        .build()
        .unwrap_or_default()
}

#[derive(Clone)]
pub(super) enum Auth {
    Bearer(Zeroizing<String>),
    /// Gitea's scheme.
    Token(Zeroizing<String>),
    Basic(String, Zeroizing<String>),
}

impl Auth {
    fn secret(&self) -> &str {
        match self {
            Self::Bearer(secret) | Self::Token(secret) | Self::Basic(_, secret) => secret,
        }
    }
}

/// Until when a sign-in's requests wait after the host limited them.
pub(super) type Pause = Arc<Mutex<Option<Instant>>>;

#[derive(Clone)]
pub(super) struct Http {
    pub(super) client: reqwest::Client,
    pub(super) api: String,
    pub(super) auth: Auth,
    pub(super) pause: Pause,
}

pub(super) struct Reply {
    status: u16,
    pub(super) headers: reqwest::header::HeaderMap,
    body: Vec<u8>,
}

/// A failed request. A refusal carries the host's own words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Failure {
    Error(ChangeRequestError),
    /// The host answered, and said no.
    Refused(u16, String),
    /// The answer is on another origin, which must not get the credential.
    Elsewhere(String),
}

impl From<ChangeRequestError> for Failure {
    fn from(error: ChangeRequestError) -> Self {
        Self::Error(error)
    }
}

impl From<Failure> for ChangeRequestError {
    fn from(failure: Failure) -> Self {
        match failure {
            Failure::Error(error) => error,
            Failure::Refused(403, _) => Self::Authentication,
            Failure::Refused(404, _) => Self::RepositoryUnavailable,
            Failure::Refused(..) | Failure::Elsewhere(_) => Self::CommandFailed,
        }
    }
}

impl Http {
    /// `path` starts with a slash and is already encoded. A whole address is
    /// for the parts of a host's API that are elsewhere, never one it sent.
    pub(super) async fn send(
        &self,
        method: Method,
        path: &str,
        body: Option<&Value>,
    ) -> Result<Reply, Failure> {
        if self
            .pause
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_some_and(|until| Instant::now() < until)
        {
            return Err(ChangeRequestError::RateLimited.into());
        }
        let url = if path.starts_with('/') {
            format!("{}{path}", self.api)
        } else {
            path.to_owned()
        };
        let request = self.client.request(method, url);
        let mut request = match &self.auth {
            Auth::Bearer(token) => request.bearer_auth(token.as_str()),
            Auth::Token(token) => {
                request.header("Authorization", format!("token {}", token.as_str()))
            }
            Auth::Basic(user, secret) => request.basic_auth(user, Some(secret.as_str())),
        };
        if let Some(body) = body {
            request = request.json(body);
        }
        self.exchange(request).await
    }

    async fn exchange(&self, request: reqwest::RequestBuilder) -> Result<Reply, Failure> {
        // reqwest's own errors name the address, so only their class is kept.
        let mut response = request.send().await.map_err(|error| {
            if error.is_timeout() {
                ChangeRequestError::Timeout
            } else {
                ChangeRequestError::CommandFailed
            }
        })?;
        let status = response.status().as_u16();
        let headers = response.headers().clone();
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|error| {
            if error.is_timeout() {
                ChangeRequestError::Timeout
            } else {
                ChangeRequestError::CommandFailed
            }
        })? {
            if bytes.len() + chunk.len() > LIMIT {
                return Err(ChangeRequestError::Decode.into());
            }
            bytes.extend_from_slice(&chunk);
        }
        if status == 429 {
            *self.pause.lock().unwrap_or_else(PoisonError::into_inner) =
                Some(Instant::now() + pause(&headers));
            return Err(ChangeRequestError::RateLimited.into());
        }
        // Azure DevOps answers 203 with its sign-in page.
        if matches!(status, 203 | 401) {
            return Err(ChangeRequestError::Authentication.into());
        }
        if status >= 500 {
            return Err(ChangeRequestError::CommandFailed.into());
        }
        if (300..400).contains(&status)
            && let Some(location) = headers.get("location").and_then(|v| v.to_str().ok())
        {
            return Err(Failure::Elsewhere(location.to_owned()));
        }
        if status >= 300 {
            return Err(Failure::Refused(status, self.reason(&bytes)));
        }
        Ok(Reply {
            status,
            headers,
            body: bytes,
        })
    }

    pub(super) async fn get(&self, path: &str) -> Result<Value, Failure> {
        self.send(Method::GET, path, None).await?.json()
    }

    pub(super) async fn bytes(&self, path: &str) -> Result<Vec<u8>, Failure> {
        Ok(self.send(Method::GET, path, None).await?.body)
    }

    pub(super) async fn text(&self, path: &str) -> Result<String, Failure> {
        Ok(String::from_utf8_lossy(&self.bytes(path).await?).into_owned())
    }

    /// GitLab's GraphQL API, for what its REST API leaves out. `None` when the
    /// server doesn't know a field: servers are often years behind.
    pub(super) async fn graphql(
        &self,
        url: &str,
        query: &str,
        variables: Value,
    ) -> Result<Option<Value>, Failure> {
        let body = serde_json::json!({ "query": query, "variables": variables });
        match self.send(Method::POST, url, Some(&body)).await {
            Ok(reply) => {
                let mut answer = reply.json()?;
                Ok(Some(answer["data"].take()).filter(Value::is_object))
            }
            Err(Failure::Refused(..)) => Ok(None),
            Err(failure) => Err(failure),
        }
    }

    /// A job log, which hosts often keep with a storage service. That address
    /// carries its own access, so it is read without the credential.
    pub(super) async fn log(&self, path: &str) -> Result<String, Failure> {
        let reply = match self.send(Method::GET, path, None).await {
            Err(Failure::Elsewhere(location)) if location.starts_with("https://") => {
                self.exchange(self.client.get(location)).await?
            }
            reply => reply?,
        };
        Ok(String::from_utf8_lossy(&reply.body).into_owned())
    }

    /// Every item of a numbered list, up to `pages` pages of `size`.
    pub(super) async fn list(
        &self,
        path: &str,
        size_name: &str,
        size: usize,
        pages: usize,
    ) -> Result<Vec<Value>, Failure> {
        let join = if path.contains('?') { '&' } else { '?' };
        let mut items = Vec::new();
        for page in 1..=pages {
            let reply = self
                .send(
                    Method::GET,
                    &format!("{path}{join}{size_name}={size}&page={page}"),
                    None,
                )
                .await?;
            let Value::Array(page) = reply.json()? else {
                return Err(ChangeRequestError::Decode.into());
            };
            let last = !reply.more(page.len(), size);
            items.extend(page);
            if last {
                break;
            }
        }
        Ok(items)
    }

    /// The host's explanation, as one short line without the credential.
    fn reason(&self, body: &[u8]) -> String {
        let value: Value = serde_json::from_slice(body).unwrap_or_default();
        let text = [
            &value["error"]["message"],
            &value["message"],
            &value["error_description"],
            &value["error"],
        ]
        .into_iter()
        .find_map(plain)
        .unwrap_or_default();
        let secret = self.auth.secret();
        let text = if secret.is_empty() {
            text
        } else {
            text.replace(secret, "…")
        };
        text.split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .chars()
            .filter(|c| !c.is_control())
            .take(300)
            .collect()
    }
}

/// GitLab answers with a string, a list, or lists by field.
fn plain(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Array(items) => {
            let parts: Vec<_> = items.iter().filter_map(plain).collect();
            (!parts.is_empty()).then(|| parts.join(". "))
        }
        Value::Object(fields) => {
            let parts: Vec<_> = fields
                .iter()
                .filter_map(|(name, value)| Some(format!("{name}: {}", plain(value)?)))
                .collect();
            (!parts.is_empty()).then(|| parts.join(". "))
        }
        _ => None,
    }
}

impl Reply {
    pub(super) fn json(&self) -> Result<Value, Failure> {
        if self.body.is_empty() || self.status == 204 {
            return Ok(Value::Null);
        }
        serde_json::from_slice(&self.body).map_err(|_| ChangeRequestError::Decode.into())
    }

    /// Whether another page follows. A server may send fewer than asked for on
    /// every page, so its own word counts before the number of items.
    pub(super) fn more(&self, items: usize, size: usize) -> bool {
        let next = |links: &str| links.contains("rel=\"next\"") || links.contains("rel=next");
        match self.headers.get("link").map(|links| links.to_str()) {
            Some(Ok(links)) => items > 0 && next(links),
            _ => items >= size,
        }
    }

    pub(super) fn count(&self, header: &str) -> Option<u64> {
        self.headers.get(header)?.to_str().ok()?.trim().parse().ok()
    }
}

fn pause(headers: &reqwest::header::HeaderMap) -> Duration {
    let number = |name: &str| {
        headers
            .get(name)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.trim().parse::<u64>().ok())
    };
    let date = |name: &str| {
        let at = headers.get(name)?.to_str().ok()?;
        let at = chrono::DateTime::parse_from_rfc2822(at.trim()).ok()?;
        u64::try_from((at.to_utc() - chrono::Utc::now()).num_seconds()).ok()
    };
    let now = chrono::Utc::now().timestamp().max(0) as u64;
    number("retry-after")
        .or_else(|| date("retry-after"))
        .or_else(|| number("ratelimit-reset").map(|at| at.saturating_sub(now)))
        .or_else(|| number("x-ratelimit-reset").map(|at| at.saturating_sub(now)))
        .map_or(DEFAULT_PAUSE, Duration::from_secs)
        .clamp(Duration::from_secs(1), MAX_PAUSE)
}

/// One path segment or query value.
pub(super) fn encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.~".contains(&byte) {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}
