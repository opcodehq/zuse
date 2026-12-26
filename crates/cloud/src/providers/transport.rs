//! Bounded provider transport. Never retries mutations or follows credential redirects.
use super::ProviderError;
use reqwest::{Method, Url};
use serde_json::Value;
use std::time::Duration;
use zeroize::Zeroizing;

pub(super) struct Rest {
    pub http: reqwest::Client,
    base: Url,
    secret: Zeroizing<String>,
    header: &'static str,
    bearer: bool,
}
impl Rest {
    pub fn trusted_request(
        &self,
        method: Method,
        url: Url,
        allowed_origins: &[&str],
    ) -> Result<reqwest::RequestBuilder, ProviderError> {
        let secure = url.scheme() == "https";
        #[cfg(test)]
        let secure = secure || (url.scheme() == "http" && url.host_str() == Some("127.0.0.1"));
        if !secure
            || !url.username().is_empty()
            || url.password().is_some()
            || url.fragment().is_some()
            || !allowed_origins
                .iter()
                .any(|origin| *origin == url.origin().ascii_serialization())
        {
            return Err(ProviderError::Rejected);
        }
        let auth = Zeroizing::new(if self.bearer {
            format!("Bearer {}", self.secret.as_str())
        } else {
            self.secret.to_string()
        });
        Ok(self
            .http
            .request(method, url)
            .header(self.header, auth.as_str()))
    }
    pub fn new(
        base: &str,
        secret: String,
        header: &'static str,
        bearer: bool,
    ) -> Result<Self, ProviderError> {
        let url = Url::parse(base).map_err(|_| ProviderError::Rejected)?;
        if url.scheme() != "https"
            || url.host_str().is_none()
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
            || secret.is_empty()
            || secret.len() > 8192
            || secret.contains(['\r', '\n', '\0'])
        {
            return Err(ProviderError::Rejected);
        }
        Ok(Self {
            http: reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .connect_timeout(Duration::from_secs(8))
                .timeout(Duration::from_secs(45))
                .build()
                .map_err(|_| ProviderError::Unavailable)?,
            base: url,
            secret: Zeroizing::new(secret),
            header,
            bearer,
        })
    }
    pub fn route(&self, segments: &[&str]) -> Result<Url, ProviderError> {
        if segments.iter().any(|s| {
            s.is_empty()
                || s.len() > 512
                || *s == "."
                || *s == ".."
                || s.chars().any(char::is_control)
        }) {
            return Err(ProviderError::Rejected);
        }
        let mut url = self.base.clone();
        url.path_segments_mut()
            .map_err(|_| ProviderError::Rejected)?
            .pop_if_empty()
            .extend(segments);
        Ok(url)
    }
    pub async fn request(
        &self,
        method: Method,
        url: Url,
        body: Option<&Value>,
        idempotency: Option<&str>,
        delete_confirmation: Option<&str>,
    ) -> Result<Value, ProviderError> {
        let mut headers = Vec::new();
        if let Some(key) = idempotency {
            headers.push(("Idempotency-Key", key));
        }
        if let Some(id) = delete_confirmation {
            headers.push(("X-Ascii-Confirm-Delete", id));
        }
        self.request_headers(method, url, body, &headers).await
    }
    pub async fn request_headers(
        &self,
        method: Method,
        url: Url,
        body: Option<&Value>,
        extra_headers: &[(&str, &str)],
    ) -> Result<Value, ProviderError> {
        self.request_within(method, url, body, extra_headers, None)
            .await
    }
    /// [`Self::request_headers`] with its own time limit, for a call that
    /// answers only once a command has run.
    pub async fn request_within(
        &self,
        method: Method,
        url: Url,
        body: Option<&Value>,
        extra_headers: &[(&str, &str)],
        timeout: Option<Duration>,
    ) -> Result<Value, ProviderError> {
        let mutation = method != Method::GET;
        let bytes = self.send(method, url, body, extra_headers, timeout).await?;
        if bytes.is_empty() {
            return Ok(Value::Null);
        }
        serde_json::from_slice(&bytes).map_err(|_| unreadable(mutation))
    }
    /// A request answered with one JSON value per line, read to its end.
    pub async fn request_lines(
        &self,
        method: Method,
        url: Url,
        body: Option<&Value>,
        extra_headers: &[(&str, &str)],
        timeout: Duration,
    ) -> Result<Vec<Value>, ProviderError> {
        let mutation = method != Method::GET;
        self.send(method, url, body, extra_headers, Some(timeout))
            .await?
            .split(|byte| *byte == b'\n')
            .filter(|line| !line.trim_ascii().is_empty())
            .map(|line| serde_json::from_slice(line).map_err(|_| unreadable(mutation)))
            .collect()
    }
    /// The body of a successful answer; empty when it has none.
    async fn send(
        &self,
        method: Method,
        url: Url,
        body: Option<&Value>,
        extra_headers: &[(&str, &str)],
        timeout: Option<Duration>,
    ) -> Result<Vec<u8>, ProviderError> {
        // Only the configured control-plane origin receives infrastructure keys.
        if url.origin() != self.base.origin() {
            return Err(ProviderError::Rejected);
        }
        let mutation = method != Method::GET;
        let auth = Zeroizing::new(if self.bearer {
            format!("Bearer {}", self.secret.as_str())
        } else {
            self.secret.to_string()
        });
        let mut request = self
            .http
            .request(method, url)
            .header(self.header, auth.as_str());
        if let Some(body) = body {
            request = request.json(body);
        }
        for (name, value) in extra_headers {
            request = request.header(*name, *value);
        }
        if let Some(timeout) = timeout {
            request = request.timeout(timeout);
        }
        let response = request.send().await.map_err(|_| {
            if mutation {
                ProviderError::OutcomeUnknown
            } else {
                ProviderError::Unavailable
            }
        })?;
        let status = response.status();
        if !status.is_success() {
            if status.as_u16() == 429 {
                let said = beginning(response).await;
                tracing::warn!(status = 429, said = %refusal(&said), "Provider refuses for now");
                return Err(ProviderError::RateLimited);
            }
            return Err(match status.as_u16() {
                404 => ProviderError::NotFound,
                409 => ProviderError::Conflict,
                400..=499 => ProviderError::Rejected,
                _ if mutation => ProviderError::OutcomeUnknown,
                _ => ProviderError::Unavailable,
            });
        }
        if status.as_u16() == 204 {
            return Ok(vec![]);
        }
        read(response, 8 * 1024 * 1024).await.map_err(|error| {
            if mutation {
                ProviderError::OutcomeUnknown
            } else {
                error
            }
        })
    }
    #[cfg(test)]
    pub fn test_endpoint(&mut self, base: String) {
        self.base = Url::parse(&base).unwrap();
    }
}
/// A successful answer that does not parse: a mutation may have happened.
fn unreadable(mutation: bool) -> ProviderError {
    if mutation {
        ProviderError::OutcomeUnknown
    } else {
        ProviderError::InvalidResponse
    }
}
/// The start of an answer that is only logged.
pub(super) async fn beginning(mut response: reqwest::Response) -> String {
    let mut bytes = vec![];
    while bytes.len() < 1024
        && let Ok(Some(chunk)) = response.chunk().await
    {
        bytes.extend_from_slice(&chunk[..chunk.len().min(1024)]);
    }
    String::from_utf8_lossy(&bytes).into_owned()
}
/// The provider's own words for a refusal, fit for the log: short, on one
/// line, and without anything that could be a token.
pub(super) fn refusal(said: &str) -> String {
    let said = percent_encoding::percent_decode_str(said).decode_utf8_lossy();
    let part = |c: char| c.is_ascii_alphanumeric() || "-_.+/=".contains(c);
    let mut safe = String::new();
    let mut rest = said.as_ref();
    while let Some(first) = rest.chars().next() {
        let end = rest.find(|c| part(c) != part(first)).unwrap_or(rest.len());
        let (run, after) = rest.split_at(end);
        if part(first) && run.len() >= 20 && run.bytes().any(|b| b.is_ascii_digit()) {
            safe.push_str("[removed]");
        } else {
            safe.extend(run.chars().map(|c| if c.is_control() { ' ' } else { c }));
        }
        rest = after;
    }
    safe.trim().chars().take(200).collect()
}
#[cfg(test)]
#[test]
fn a_refusal_is_logged_short_and_without_tokens() {
    assert_eq!(
        refusal("machine limit reached for max_concurrent_machines_per_org: 96 of 96"),
        "machine limit reached for max_concurrent_machines_per_org: 96 of 96"
    );
    assert_eq!(
        refusal("too%20many%20requests\r\nx: y"),
        "too many requests  x: y"
    );
    let token = "eyJhbGciOiJFZERTQSJ9.eyJzdWIiOiIxIn0.c2lnbmF0dXJl";
    assert_eq!(
        refusal(&format!("Bearer {token} is over its limit")),
        "Bearer [removed] is over its limit"
    );
    assert_eq!(refusal(&"no room ".repeat(100)).chars().count(), 200);
}
pub(super) async fn read(
    mut response: reqwest::Response,
    limit: usize,
) -> Result<Vec<u8>, ProviderError> {
    let mut bytes = vec![];
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| ProviderError::Unavailable)?
    {
        if bytes.len() + chunk.len() > limit {
            return Err(ProviderError::InvalidResponse);
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}
pub(super) fn text<'a>(value: &'a Value, name: &str) -> Result<&'a str, ProviderError> {
    value[name]
        .as_str()
        .filter(|s| !s.is_empty() && s.len() <= 512 && !s.chars().any(char::is_control))
        .ok_or(ProviderError::InvalidResponse)
}
