//! Archive object transport errors and bounded retries.
//!
//! Chunk and manifest uploads are content-addressed and idempotent on the
//! server, so a request that failed in transit, was throttled or hit a
//! server-side fault is safe to send again. Anything else the server rejected
//! (a revoked capability, a fenced operation, a malformed object) cannot
//! change by retrying and fails at once.
use super::{Objects, Result};
use async_trait::async_trait;
use std::time::Duration;

/// Why an archive object request did not succeed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransportError {
    /// The HTTP status, or `None` when no response arrived.
    pub status: Option<u16>,
    /// The server's short error code (`{"error": ...}`), when it sent one.
    pub server_code: Option<String>,
    /// A log-safe description of a request that never got a response.
    pub detail: Option<String>,
}
impl TransportError {
    pub fn status(status: u16, body: &[u8]) -> Self {
        Self {
            status: Some(status),
            server_code: server_code(body),
            detail: None,
        }
    }
    pub fn failed(detail: impl Into<String>) -> Self {
        Self {
            status: None,
            server_code: None,
            detail: Some(detail.into()),
        }
    }
    /// The machine-readable failure code.
    pub fn code(&self) -> String {
        match self.status {
            None => "recovery_transport_failed".into(),
            Some(401) => "recovery_capability_rejected".into(),
            Some(status) => format!("recovery_transport_rejected:{status}"),
        }
    }
    /// Whether sending the same request again can succeed.
    pub fn retryable(&self) -> bool {
        match self.status {
            None => true,
            Some(status) => matches!(status, 408 | 429) || (500..=599).contains(&status),
        }
    }
}
impl std::fmt::Display for TransportError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.code())?;
        if let Some(code) = &self.server_code {
            write!(f, " ({code})")?;
        }
        if let Some(detail) = &self.detail {
            write!(f, ": {detail}")?;
        }
        Ok(())
    }
}
impl std::error::Error for TransportError {}

/// The `error` field of a JSON error body, only when it is a short code.
fn server_code(body: &[u8]) -> Option<String> {
    let value: serde_json::Value = serde_json::from_slice(body).ok()?;
    let code = value.get("error")?.as_str()?;
    (!code.is_empty()
        && code.len() <= 64
        && code
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-'))
    .then(|| code.to_owned())
}

/// Whether a failed object request may be sent again.
pub fn retryable(error: &anyhow::Error) -> bool {
    error
        .chain()
        .find_map(|cause| cause.downcast_ref::<TransportError>())
        .is_some_and(TransportError::retryable)
}

/// Exponential backoff with jitter, bounded by attempts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RetryPolicy {
    /// Total tries per request, including the first.
    pub attempts: u32,
    pub base: Duration,
    pub cap: Duration,
}
impl Default for RetryPolicy {
    fn default() -> Self {
        Self {
            attempts: 6,
            base: Duration::from_secs(1),
            cap: Duration::from_secs(30),
        }
    }
}
impl RetryPolicy {
    /// The wait before retry number `retry` (0 for the first retry).
    /// `jitter` in `[0, 1)` picks a point in the upper half of the
    /// exponential step, so concurrent machines spread out but never
    /// retry sooner than half the step.
    pub fn delay(&self, retry: u32, jitter: f64) -> Duration {
        let step = self
            .base
            .saturating_mul(2u32.saturating_pow(retry.min(16)))
            .min(self.cap);
        step.mul_f64(0.5 + 0.5 * jitter.clamp(0.0, 1.0))
    }
}

/// Retries every get/put of `inner` under `policy`, logging each retry to
/// stderr (the helper log). The final error keeps its transport cause.
pub struct Retrying<'a> {
    pub inner: &'a dyn Objects,
    pub policy: RetryPolicy,
}
impl Retrying<'_> {
    async fn call<T, F, Fut>(&self, verb: &str, name: &str, mut request: F) -> Result<T>
    where
        F: FnMut() -> Fut,
        Fut: std::future::Future<Output = Result<T>>,
    {
        let attempts = self.policy.attempts.max(1);
        let mut attempt = 1;
        loop {
            match request().await {
                Ok(value) => return Ok(value),
                Err(error) if attempt < attempts && retryable(&error) => {
                    let wait = self.policy.delay(attempt - 1, rand::random::<f64>());
                    eprintln!(
                        "recovery: {verb} {} attempt {attempt}/{attempts} failed: {}; retrying in {}ms",
                        object_label(name),
                        super::failure::redact(&format!("{error:#}"), &[]),
                        wait.as_millis()
                    );
                    tokio::time::sleep(wait).await;
                    attempt += 1;
                }
                Err(error) => {
                    return Err(error.context(format!(
                        "{verb} {} failed after {attempt} attempt(s)",
                        object_label(name)
                    )));
                }
            }
        }
    }
}
/// Chunk names are digests of ciphertext; log only a short prefix.
fn object_label(name: &str) -> String {
    if name == "manifest" {
        "manifest".into()
    } else {
        format!("chunk {}", &name[..name.len().min(12)])
    }
}
#[async_trait]
impl Objects for Retrying<'_> {
    async fn get(&self, name: &str) -> Result<Vec<u8>> {
        self.call("GET", name, || self.inner.get(name)).await
    }
    async fn put(&self, name: &str, bytes: &[u8]) -> Result<()> {
        self.call("PUT", name, || self.inner.put(name, bytes)).await
    }
}
